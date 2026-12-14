use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, GetLogicalDriveStringsW, QueryDosDeviceW,
    VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct IconGuard(HICON);
impl Drop for IconGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

struct DcGuard(HDC);
impl Drop for DcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

/// Cache of extracted base64 PNG icons and friendly app names keyed by lowercase exe path.
pub struct IconCache {
    icons: HashMap<String, Option<String>>,
    names: HashMap<String, String>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            icons: HashMap::new(),
            names: HashMap::new(),
        }
    }

    pub fn get_or_extract(&mut self, exe_path: &str) -> Option<String> {
        let key = normalize_path_key(exe_path);
        if key.is_empty() {
            return None;
        }
        if let Some(existing) = self.icons.get(&key) {
            return existing.clone();
        }
        let extracted = extract_exe_icon_base64(exe_path);
        self.icons.insert(key, extracted.clone());
        extracted
    }

    pub fn get_or_resolve_name(&mut self, exe_path: &str) -> String {
        let key = normalize_path_key(exe_path);
        if key.is_empty() {
            return "Unknown App".to_string();
        }
        if let Some(existing) = self.names.get(&key) {
            return existing.clone();
        }
        let resolved = resolve_app_display_name(exe_path);
        self.names.insert(key, resolved.clone());
        resolved
    }
}

pub fn normalize_path_key(path: &str) -> String {
    path.trim().to_ascii_lowercase()
}

pub fn get_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
    let _guard = HandleGuard(handle);

    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Enumerates PID -> executable filename (e.g. `"steam.exe"`) via ToolHelp32 snapshot,
/// which works even for elevated/protected processes where `OpenProcess` returns `ACCESS_DENIED`.
pub fn build_pid_exe_map() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return map;
    };
    let _guard = HandleGuard(snap);

    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_err() {
        return map;
    }
    loop {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len])
            .trim()
            .to_string();
        if entry.th32ProcessID != 0 && !name.is_empty() {
            map.insert(entry.th32ProcessID, name);
        }
        if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
            break;
        }
    }
    map
}

/// Strips repetitive Windows virtual driver tails while keeping the informative endpoint label.
pub fn clean_device_display_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(open_idx) = trimmed.rfind('(') {
        if let Some(close_idx) = trimmed.rfind(')') {
            if close_idx > open_idx && close_idx == trimmed.len() - 1 {
                let prefix = trimmed[..open_idx].trim();
                let inner = trimmed[open_idx + 1..close_idx].trim();
                let inner_lower = inner.to_ascii_lowercase();
                let redundant_driver = inner_lower.contains("virtual audio device")
                    || inner_lower.contains("high definition audio")
                    || inner_lower.contains("usb audio")
                    || (!prefix.is_empty()
                        && inner_lower.starts_with(
                            &prefix
                                .split_whitespace()
                                .next()
                                .unwrap_or("")
                                .to_ascii_lowercase(),
                        ));
                if !prefix.is_empty() && redundant_driver && prefix.chars().count() >= 6 {
                    return prefix.to_string();
                }
            }
        }
    }
    trimmed.to_string()
}

/// Parses an NT device path (e.g. `\Device\HarddiskVolume7\Windows\foo.exe`) into a DOS drive path
/// (`C:\Windows\foo.exe`) using `GetLogicalDriveStringsW` + `QueryDosDeviceW`.
pub fn nt_device_path_to_dos_path(nt_path: &str) -> Option<String> {
    let trimmed = nt_path.trim();
    if trimmed.len() >= 3 && trimmed.as_bytes()[1] == b':' {
        return Some(trimmed.to_string());
    }
    if !trimmed.starts_with("\\Device\\") {
        return None;
    }

    let mut drives_buf = [0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut drives_buf)) };
    if len == 0 {
        return None;
    }
    let slice = &drives_buf[..(len as usize).min(drives_buf.len())];
    for drive_slice in slice.split(|&c| c == 0) {
        if drive_slice.len() < 2 {
            continue;
        }
        // QueryDosDeviceW expects "C:" without trailing backslash
        let drive_name = [drive_slice[0], drive_slice[1], 0];
        let mut target_buf = [0u16; 512];
        let tlen = unsafe { QueryDosDeviceW(PCWSTR(drive_name.as_ptr()), Some(&mut target_buf)) };
        if tlen == 0 {
            continue;
        }
        let nul_pos = target_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(tlen as usize);
        let dev_prefix = String::from_utf16_lossy(&target_buf[..nul_pos]);
        if !dev_prefix.is_empty() && trimmed.to_ascii_lowercase().starts_with(&dev_prefix.to_ascii_lowercase())
        {
            let rest = &trimmed[dev_prefix.len()..];
            let drive_letter = String::from_utf16_lossy(&drive_name[..2]);
            return Some(format!("{drive_letter}{rest}"));
        }
    }
    None
}

/// Extracts an executable path/name embedded inside a WASAPI `SessionInstanceIdentifier` string.
pub fn extract_exe_from_session_instance(instance_id: &str) -> Option<String> {
    let after_pipe = instance_id.split('|').nth(1)?;
    let before_sep = after_pipe.split("%b").next().unwrap_or(after_pipe).trim();
    if before_sep.is_empty() || before_sep.starts_with('#') {
        return None;
    }
    if let Some(dos) = nt_device_path_to_dos_path(before_sep) {
        return Some(dos);
    }
    if before_sep.to_ascii_lowercase().ends_with(".exe") {
        return Some(before_sep.to_string());
    }
    None
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Extracts the primary 32x32 application icon using `ExtractIconExW` (safe on COM MTA threads)
/// and encodes it as a `data:image/png;base64,...` URI.
pub fn extract_exe_icon_base64(exe_path: &str) -> Option<String> {
    if exe_path.is_empty() || !Path::new(exe_path).exists() {
        return None;
    }

    let wide = to_wide_null(exe_path);
    let mut hicon_large = HICON::default();
    let count = unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut hicon_large), None, 1) };
    if count == 0 || count == u32::MAX || hicon_large.is_invalid() {
        return None;
    }
    let _icon_guard = IconGuard(hicon_large);

    let mut icon_info = ICONINFO::default();
    unsafe {
        GetIconInfo(hicon_large, &mut icon_info).ok()?;
    }
    let _color_guard = BitmapGuard(icon_info.hbmColor);
    let _mask_guard = BitmapGuard(icon_info.hbmMask);

    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    let _dc_guard = DcGuard(dc);

    let (width, height, mut rgba) = if !icon_info.hbmColor.is_invalid() {
        let mut bmp = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(icon_info.hbmColor.0),
                size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut _ as *mut c_void),
            )
        };
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
            return None;
        }
        let w = bmp.bmWidth as usize;
        let h = bmp.bmHeight as usize;
        let mut pixels = read_dib_32bpp(dc, icon_info.hbmColor, w, h)?;

        // Legacy icons sometimes store 0 in every alpha byte; restore alpha from hbmMask.
        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_alpha && !icon_info.hbmMask.is_invalid() {
            if let Some(mask_pixels) = read_dib_32bpp(dc, icon_info.hbmMask, w, h) {
                for (dst, mask) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(mask_pixels.as_chunks::<4>().0.iter()) {
                    let is_transparent = mask[0] > 127 && mask[1] > 127 && mask[2] > 127;
                    dst[3] = if is_transparent { 0 } else { 255 };
                }
            } else {
                for dst in pixels.as_chunks_mut::<4>().0 {
                    dst[3] = 255;
                }
            }
        }
        (w, h, pixels)
    } else if !icon_info.hbmMask.is_invalid() {
        // Monochrome fallback: mask contains AND (top half) + XOR (bottom half).
        let mut bmp = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(icon_info.hbmMask.0),
                size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut _ as *mut c_void),
            )
        };
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 1 {
            return None;
        }
        let w = bmp.bmWidth as usize;
        let h = (bmp.bmHeight as usize) / 2;
        let full = read_dib_32bpp(dc, icon_info.hbmMask, w, h * 2)?;
        let half_bytes = w * h * 4;
        let and_plane = &full[..half_bytes];
        let xor_plane = &full[half_bytes..];
        let mut pixels = vec![0u8; half_bytes];
        for i in 0..(w * h) {
            let idx = i * 4;
            let transparent = and_plane[idx] > 127 && xor_plane[idx] == 0;
            pixels[idx] = xor_plane[idx];
            pixels[idx + 1] = xor_plane[idx + 1];
            pixels[idx + 2] = xor_plane[idx + 2];
            pixels[idx + 3] = if transparent { 0 } else { 255 };
        }
        (w, h, pixels)
    } else {
        return None;
    };

    // Swizzle BGRA -> RGBA for PNG encoding.
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }

    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
    }

    Some(format!("data:image/png;base64,{}", BASE64.encode(png_bytes)))
}

fn read_dib_32bpp(dc: HDC, hbm: HBITMAP, width: usize, height: usize) -> Option<Vec<u8>> {
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down scanlines
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut buf = vec![0u8; width * height * 4];
    let lines = unsafe {
        GetDIBits(
            dc,
            hbm,
            0,
            height as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        None
    } else {
        Some(buf)
    }
}

pub fn resolve_app_display_name(exe_path: &str) -> String {
    let stem = Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("App");

    let known = match stem.to_ascii_lowercase().as_str() {
        "chrome" => Some("Google Chrome"),
        "msedge" => Some("Microsoft Edge"),
        "firefox" => Some("Firefox"),
        "opera" => Some("Opera"),
        "brave" => Some("Brave"),
        "discord" => Some("Discord"),
        "telegram" => Some("Telegram"),
        "spotify" => Some("Spotify"),
        "steam" | "steamwebhelper" => Some("Steam"),
        "valorant-win64-shipping" | "valorant" => Some("VALORANT"),
        "deadlock" => Some("Deadlock"),
        "cs2" => Some("Counter-Strike 2"),
        "obs64" => Some("OBS Studio"),
        "vlc" => Some("VLC Media Player"),
        "foobar2000" => Some("foobar2000"),
        "aimp" => Some("AIMP"),
        "code" => Some("VS Code"),
        _ => None,
    };
    if let Some(name) = known {
        return name.to_string();
    }

    if let Some(pe_name) = read_pe_version_string(exe_path) {
        let cleaned = pe_name
            .replace("®", "")
            .replace("™", "")
            .trim()
            .to_string();
        if !cleaned.is_empty() && cleaned.len() <= 36 {
            return cleaned;
        }
    }

    prettify_stem(stem)
}

fn prettify_stem(stem: &str) -> String {
    let stripped = stem
        .trim_end_matches("-Win64-Shipping")
        .trim_end_matches("-win64-shipping")
        .trim_end_matches("_x64")
        .trim_end_matches("64");
    let base = if stripped.is_empty() { stem } else { stripped };
    let mut chars = base.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => base.to_string(),
    }
}

fn read_pe_version_string(exe_path: &str) -> Option<String> {
    if !Path::new(exe_path).exists() {
        return None;
    }
    let wide = to_wide_null(exe_path);
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            None,
            size,
            buffer.as_mut_ptr() as *mut c_void,
        )
        .ok()?;
    }

    #[repr(C)]
    struct LangCodePage {
        language: u16,
        code_page: u16,
    }

    let mut trans_ptr: *mut c_void = std::ptr::null_mut();
    let mut trans_len: u32 = 0;
    let trans_query = to_wide_null("\\VarFileInfo\\Translation");
    let ok = unsafe {
        VerQueryValueW(
            buffer.as_ptr() as *const c_void,
            PCWSTR(trans_query.as_ptr()),
            &mut trans_ptr,
            &mut trans_len,
        )
    };

    let (lang, cp) = if ok.as_bool() && trans_len >= size_of::<LangCodePage>() as u32 {
        let entry = unsafe { &*(trans_ptr as *const LangCodePage) };
        (entry.language, entry.code_page)
    } else {
        (0x0409, 0x04B0)
    };

    for field in ["FileDescription", "ProductName"] {
        let subblock = to_wide_null(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}"));
        let mut val_ptr: *mut c_void = std::ptr::null_mut();
        let mut val_len: u32 = 0;
        let found = unsafe {
            VerQueryValueW(
                buffer.as_ptr() as *const c_void,
                PCWSTR(subblock.as_ptr()),
                &mut val_ptr,
                &mut val_len,
            )
        };
        if found.as_bool() && !val_ptr.is_null() && val_len > 1 {
            let slice = unsafe { std::slice::from_raw_parts(val_ptr as *const u16, val_len as usize) };
            let text = String::from_utf16_lossy(slice)
                .trim_end_matches('\0')
                .trim()
                .to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }

    None
}

/// Maps executable paths (including multi-process helper binaries like `steamwebhelper.exe`)
/// to a single canonical app key and friendly display name so sessions unify across outputs.
pub fn canonical_app_identity(exe_path: &str, resolved_name: &str) -> (String, String) {
    let base = Path::new(exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match base.as_str() {
        "" => ("unknown".to_string(), resolved_name.to_string()),
        "steam.exe" | "steamwebhelper.exe" | "gameoverlayui.exe" => {
            ("steam.exe".to_string(), "Steam".to_string())
        }
        "epicgameslauncher.exe" | "epicwebhelper.exe" => {
            ("epicgameslauncher.exe".to_string(), "Epic Games".to_string())
        }
        "battle.net.exe" | "battle.net helper.exe" => {
            ("battle.net.exe".to_string(), "Battle.net".to_string())
        }
        "riotclientservices.exe" | "riotclientux.exe" | "riotclientuxrender.exe" => {
            ("riotclientservices.exe".to_string(), "Riot Client".to_string())
        }
        "discord.exe" | "discordptb.exe" | "discordcanary.exe" => {
            (base, "Discord".to_string())
        }
        _ => (base, resolved_name.to_string()),
    }
}

pub fn canonicalize_saved_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("__")
        || trimmed.starts_with("output::")
        || trimmed.starts_with("input::")
        || trimmed.starts_with("pid:")
    {
        return trimmed.to_string();
    }
    let base = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    match base.as_str() {
        "steamwebhelper.exe" | "gameoverlayui.exe" => "steam.exe".to_string(),
        "epicwebhelper.exe" => "epicgameslauncher.exe".to_string(),
        "battle.net helper.exe" => "battle.net.exe".to_string(),
        "riotclientux.exe" | "riotclientuxrender.exe" => "riotclientservices.exe".to_string(),
        _ => base,
    }
}

pub fn is_background_service_exe(app_key: &str) -> bool {
    let base = Path::new(app_key)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(app_key)
        .to_ascii_lowercase();

    matches!(
        base.as_str(),
        "audiodg.exe"
            | "nvcontainer.exe"
            | "nvdisplay.container.exe"
            | "nvidia web helper.exe"
            | "nvidia share.exe"
            | "steelseriessonar.exe"
            | "steelseriesggclient.exe"
            | "steelseriesgg.exe"
            | "steelseriesengine.exe"
            | "steelseriesengine3.exe"
            | "svchost.exe"
            | "rzsdkservice.exe"
            | "razercentralservice.exe"
            | "razer synapse 3.exe"
            | "icue.exe"
            | "lghub_agent.exe"
            | "lghub_updater.exe"
            | "nahimicsvc64.exe"
            | "nahimicsvc32.exe"
            | "rtkauduservice64.exe"
            | "rtkngui64.exe"
            | "wavesmaxxaudiopro.exe"
            | "backgroundtaskhost.exe"
            | "runtimebroker.exe"
            | "searchhost.exe"
            | "shellexperiencehost.exe"
            | "applicationframehost.exe"
            | "sihost.exe"
            | "taskhostw.exe"
            | "ctfmon.exe"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_device_display_name_strips_redundant_driver_tags() {
        assert_eq!(
            clean_device_display_name(
                "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)"
            ),
            "SteelSeries Sonar - Gaming"
        );
        assert_eq!(
            clean_device_display_name("Наушники гарнитуры (G435 Wireless Gaming Headset)"),
            "Наушники гарнитуры (G435 Wireless Gaming Headset)"
        );
        assert_eq!(
            clean_device_display_name("Динамики (Realtek High Definition Audio)"),
            "Динамики"
        );
    }
}
