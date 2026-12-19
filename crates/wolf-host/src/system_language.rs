//! The operating system's language, which the engine's pad button names follow
//! ([`wolf_core::SystemLanguage`]).

use wolf_core::SystemLanguage;

/// The language of the system default locale: the system locale on Windows, not the user's
/// interface language; `LC_ALL`, `LC_CTYPE` or `LANG` elsewhere. Japanese when none is known
/// (the web and Android front ends ask their own platform).
pub fn system_default_language() -> SystemLanguage {
    system_locale_name().map_or_else(SystemLanguage::default, |name| {
        SystemLanguage::from_locale_name(&name)
    })
}

#[cfg(windows)]
#[allow(unsafe_code)] // The system locale has no safe binding among the dependencies.
fn system_locale_name() -> Option<String> {
    use windows_sys::Win32::Globalization::GetSystemDefaultLocaleName;
    // `LOCALE_NAME_MAX_LENGTH`.
    let mut name = [0_u16; 85];
    // SAFETY: the buffer is writable for the 85 characters passed as its length.
    let written = unsafe { GetSystemDefaultLocaleName(name.as_mut_ptr(), 85) };
    // The count includes the terminating zero; 0 is a failure.
    let length = usize::try_from(written).ok()?.checked_sub(1)?;
    String::from_utf16(name.get(..length)?).ok()
}

#[cfg(not(windows))]
fn system_locale_name() -> Option<String> {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn locale_names_map_to_japanese_or_english() {
        for name in [
            "Japanese",
            "ja-JP",
            "ja",
            "ja_JP.UTF-8",
            "Japanese_Japan.932",
            "",
            "C",
            "POSIX",
            "C.UTF-8",
        ] {
            assert_eq!(
                SystemLanguage::from_locale_name(name),
                SystemLanguage::Japanese,
                "{name:?}"
            );
        }
        for name in ["English", "en-US", "en_GB.UTF-8", "fr-FR", "zh-CN"] {
            assert_eq!(
                SystemLanguage::from_locale_name(name),
                SystemLanguage::English,
                "{name:?}"
            );
        }
    }
}
