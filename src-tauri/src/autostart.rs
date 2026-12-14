use windows::core::{PCWSTR, w};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("FlowMix");

struct RegKeyGuard(HKEY);
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

pub fn format_autostart_command(exe_path: &str) -> String {
    let cleaned = exe_path.trim().trim_matches('"');
    format!("\"{cleaned}\" --minimized")
}

pub fn is_autostart_enabled() -> bool {
    let mut hkey = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS {
        return false;
    }
    let _guard = RegKeyGuard(hkey);

    let query = unsafe { RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None) };
    query == ERROR_SUCCESS
}

pub fn set_autostart_enabled(enabled: bool) -> Result<bool, String> {
    let mut hkey = HKEY::default();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_SET_VALUE, &mut hkey) };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "Failed to open Windows Run registry key (code {})",
            status.0
        ));
    }
    let _guard = RegKeyGuard(hkey);

    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate executable path: {e}"))?;
        let cmd = format_autostart_command(&exe.to_string_lossy());
        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe {
            std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2)
        };
        let write_status =
            unsafe { RegSetValueExW(hkey, VALUE_NAME, Some(0), REG_SZ, Some(bytes)) };
        if write_status != ERROR_SUCCESS {
            return Err(format!(
                "Failed to write autostart registry entry (code {})",
                write_status.0
            ));
        }
        Ok(true)
    } else {
        let del_status = unsafe { RegDeleteValueW(hkey, VALUE_NAME) };
        if del_status != ERROR_SUCCESS && del_status != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "Failed to remove autostart registry entry (code {})",
                del_status.0
            ));
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_command_quotes_paths_with_spaces_and_appends_minimized() {
        let cmd = format_autostart_command(r"C:\Program Files\FlowMix\flowmix.exe");
        assert_eq!(cmd, "\"C:\\Program Files\\FlowMix\\flowmix.exe\" --minimized");
    }
}
