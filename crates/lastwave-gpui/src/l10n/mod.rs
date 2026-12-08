//! Localization scaffolding.
//!
//! Every user-facing string can go through [`t`] / [`t_fmt`] with an English
//! catalog today; adding a language is then a catalog file plus a
//! [`Language`] variant, with no call-site churn. The language tag comes from
//! the same `app_language` pref the Tauri frontend reads.

use std::sync::atomic::{AtomicU8, Ordering};

mod en;

/// Supported UI languages. Only English ships today; the enum is the slot new
/// catalogs plug into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
}

impl Language {
    /// Maps a BCP-47-ish preference tag (`en`, `tr`, `zh-CN`, `system`, ...)
    /// to a catalog. Unknown tags fall back to English.
    pub fn from_tag(tag: &str) -> Self {
        let _ = tag;
        Language::English
    }

    fn index(self) -> u8 {
        match self {
            Language::English => 0,
        }
    }

    fn from_index(index: u8) -> Self {
        match index {
            0 => Language::English,
            _ => Language::English,
        }
    }

    /// Looks a key up in this language's catalog.
    pub fn lookup(self, key: &str) -> Option<&'static str> {
        match self {
            Language::English => en::lookup(key),
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_language(language: Language) {
    CURRENT.store(language.index(), Ordering::Relaxed);
}

pub fn language() -> Language {
    Language::from_index(CURRENT.load(Ordering::Relaxed))
}

/// Reads the persisted language preference into the process-wide setting.
pub fn sync_from_prefs(prefs: &lastwave_core::storage::prefs::Prefs) {
    set_language(Language::from_tag(&prefs.app_language_tag()));
}

/// Translate `key`, falling back to the original English text when the
/// catalog has no entry yet.
pub fn t(key: &'static str, fallback: &'static str) -> &'static str {
    language().lookup(key).unwrap_or(fallback)
}

/// Translate a template and substitute `{name}` placeholders.
pub fn t_fmt(key: &'static str, fallback: &str, args: &[(&str, &str)]) -> String {
    let template = language().lookup(key).unwrap_or(fallback);
    let mut out = template.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}
