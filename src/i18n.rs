//! The interface language. Every user-facing English string serves as its own
//! translation key: when the UI language is not Chinese, `tr` returns the key
//! unchanged, so call sites stay readable. The Chinese translations live in
//! the tables below.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use windows::core::w;

use crate::config::Language;

// The `examples` crate includes this file through `#[path]`, which resolves
// child modules against the physical directory; the explicit paths keep the
// tables working in both the binary and the example.
#[path = "i18n/dock.rs"]
mod dock;
#[path = "i18n/launcher.rs"]
mod launcher;
#[path = "i18n/settings.rs"]
mod settings;
#[path = "i18n/system.rs"]
mod system;

/// The language the user chose. `u8::MAX` means "not set yet": the launcher
/// sets it at startup and on every config reload, and Settings sets it when
/// it opens and on every save. Until then `system` is assumed.
static OVERRIDE: AtomicU8 = AtomicU8::new(u8::MAX);

/// Windows' display language, detected once per process when the choice is
/// `system`.
static DETECTED: OnceLock<Language> = OnceLock::new();

/// Sets the interface language for this process.
pub fn set_language(language: Language) {
    OVERRIDE.store(language as u8, Ordering::Relaxed);
}

/// The interface language in effect: the user's choice, with `system`
/// resolved to Windows' display language.
pub fn current() -> Language {
    let chosen = match OVERRIDE.load(Ordering::Relaxed) {
        1 => Language::En,
        2 => Language::Zh,
        _ => Language::System,
    };
    if chosen == Language::System {
        *DETECTED.get_or_init(system_language)
    } else {
        chosen
    }
}

/// Whether the interface shows Chinese.
pub fn is_chinese() -> bool {
    current() == Language::Zh
}

/// The DirectWrite locale text is laid out with, so Chinese text shapes and
/// wraps the way its language does.
pub fn dwrite_locale() -> windows::core::PCWSTR {
    if is_chinese() {
        w!("zh-cn")
    } else {
        w!("en-us")
    }
}

/// Translates `key` — a user-facing English string used verbatim as the key —
/// into the interface language. Returns the key itself when the language is
/// English or no translation exists.
pub fn tr(key: &str) -> &str {
    if !is_chinese() {
        return key;
    }
    translate(key)
}

fn translate(key: &str) -> &str {
    settings::translate(key)
        .or_else(|| launcher::translate(key))
        .or_else(|| dock::translate(key))
        .or_else(|| system::translate(key))
        .unwrap_or(key)
}

/// Translates a pattern and substitutes its `{name}` placeholders, so a
/// translated sentence keeps the values the English one carries.
pub fn fmt(pattern: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut text = tr(pattern).to_owned();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), &value.to_string());
    }
    text
}

/// Like `fmt`, substituting positional `{}` placeholders in order.
pub fn fmt_ordered(pattern: &str, values: &[&dyn std::fmt::Display]) -> String {
    let mut text = tr(pattern).to_owned();
    for value in values {
        match text.find("{}") {
            Some(at) => {
                let value = value.to_string();
                text = format!("{}{}{}", &text[..at], value, &text[at + 2..]);
            }
            None => break,
        }
    }
    text
}

/// Windows' first preferred display language, such as "zh-Hans".
fn preferred_language() -> Option<String> {
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let mut size = 0u32;
    // With no buffer, the call reports the size the second one needs.
    let _ = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut 0, None, &mut size) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; size as usize + 1];
    let mut copied = size;
    let _ = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut 0,
            Some(windows::core::PWSTR(buffer.as_mut_ptr())),
            &mut copied,
        )
    };
    let names = String::from_utf16_lossy(&buffer[..(copied as usize).min(buffer.len())]);
    names
        .split('\0')
        .find(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The language Windows displays in, resolved once per process. Anything that
/// is not Chinese gets English.
fn system_language() -> Language {
    let name = preferred_language().unwrap_or_default();
    if name.starts_with("zh") {
        Language::Zh
    } else {
        Language::En
    }
}