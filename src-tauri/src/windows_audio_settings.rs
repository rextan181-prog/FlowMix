//! Windows' own sound settings that fight with FlowMix features.
//!
//! "Communications activity" ducking (Sound control panel > Communications tab) lowers every
//! other sound by 80% by default whenever an app opens a communications stream (Discord, Teams,
//! a game's voice chat). On top of FlowMix Auto-Ducking this ducks twice and makes music and games
//! "randomly" quiet during calls.

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};

const AUDIO_KEY: &str = r"Software\Microsoft\Multimedia\Audio";
const DUCKING_VALUE: &str = "UserDuckingPreference";

/// The four choices of the Communications tab, stored as `UserDuckingPreference`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommsDucking {
    MuteOthers,
    Reduce80,
    Reduce50,
    Off,
}

impl CommsDucking {
    /// Value as stored by Windows; a missing value means the default (reduce by 80%).
    fn from_raw(raw: Option<u32>) -> Self {
        match raw {
            Some(0) => Self::MuteOthers,
            Some(2) => Self::Reduce50,
            Some(3) => Self::Off,
            _ => Self::Reduce80,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MuteOthers => "mute",
            Self::Reduce80 => "reduce80",
            Self::Reduce50 => "reduce50",
            Self::Off => "off",
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn communications_ducking() -> CommsDucking {
    let (key, value) = (wide(AUDIO_KEY), wide(DUCKING_VALUE));
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    CommsDucking::from_raw(res.is_ok().then_some(data))
}

/// Sets "Do nothing" on the Communications tab (per user, no admin rights needed).
pub fn disable_communications_ducking() -> Result<CommsDucking, String> {
    let (key, value) = (wide(AUDIO_KEY), wide(DUCKING_VALUE));
    let data: u32 = 3;
    let res = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            REG_DWORD.0,
            Some(&data as *const u32 as *const _),
            std::mem::size_of::<u32>() as u32,
        )
    };
    res.ok()
        .map_err(|e| format!("Could not change the Windows communications setting: {e}"))?;
    tracing::info!("Windows communications ducking set to 'Do nothing'");
    Ok(communications_ducking())
}

#[cfg(test)]
mod tests {
    use super::CommsDucking;

    #[test]
    fn missing_value_means_windows_default_reduce_by_80() {
        assert_eq!(CommsDucking::from_raw(None), CommsDucking::Reduce80);
        assert_eq!(CommsDucking::from_raw(Some(0)), CommsDucking::MuteOthers);
        assert_eq!(CommsDucking::from_raw(Some(2)), CommsDucking::Reduce50);
        assert_eq!(CommsDucking::from_raw(Some(3)), CommsDucking::Off);
    }
}
