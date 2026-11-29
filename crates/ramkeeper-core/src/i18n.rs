//! Interface language. English is the fallback; Vietnamese is selected explicitly or, with
//! the "auto" setting, when the user's Windows display language or regional format is Vietnamese.

use windows_sys::Win32::Globalization::{GetUserDefaultLCID, GetUserDefaultUILanguage};

const PRIMARY_LANGUAGE_MASK: u32 = 0x3FF;
const LANG_VIETNAMESE: u32 = 0x2A;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Vi,
}

impl Lang {
    /// "en", "vi" or anything else (including "auto") which asks the system.
    pub fn from_setting(setting: &str) -> Lang {
        match setting.trim().to_ascii_lowercase().as_str() {
            "vi" | "vietnamese" | "tieng viet" | "tiếng việt" => Lang::Vi,
            "en" | "english" => Lang::En,
            _ => detect_system(),
        }
    }

    /// Value stored in the settings file.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Vi => "vi",
        }
    }

    /// Picks the text for this language.
    pub fn pick<'a>(self, en: &'a str, vi: &'a str) -> &'a str {
        match self {
            Lang::En => en,
            Lang::Vi => vi,
        }
    }
}

/// Vietnamese when either the Windows display language or the regional format is Vietnamese.
pub fn detect_system() -> Lang {
    // SAFETY: both calls take no arguments and cannot fail.
    let (ui, region) = unsafe { (u32::from(GetUserDefaultUILanguage()), GetUserDefaultLCID()) };
    if ui & PRIMARY_LANGUAGE_MASK == LANG_VIETNAMESE || region & PRIMARY_LANGUAGE_MASK == LANG_VIETNAMESE {
        Lang::Vi
    } else {
        Lang::En
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_settings_win_over_the_system() {
        assert_eq!(Lang::from_setting("vi"), Lang::Vi);
        assert_eq!(Lang::from_setting(" VI "), Lang::Vi);
        assert_eq!(Lang::from_setting("Tiếng Việt"), Lang::Vi);
        assert_eq!(Lang::from_setting("en"), Lang::En);
        assert_eq!(Lang::from_setting("English"), Lang::En);
    }

    #[test]
    fn auto_and_garbage_fall_back_to_detection() {
        assert_eq!(Lang::from_setting("auto"), detect_system());
        assert_eq!(Lang::from_setting("klingon"), detect_system());
    }

    #[test]
    fn codes_round_trip_and_pick_selects_text() {
        for l in [Lang::En, Lang::Vi] {
            assert_eq!(Lang::from_setting(l.code()), l);
        }
        assert_eq!(Lang::Vi.pick("hello", "xin chào"), "xin chào");
        assert_eq!(Lang::En.pick("hello", "xin chào"), "hello");
    }
}
