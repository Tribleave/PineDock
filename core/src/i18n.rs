// SPDX-License-Identifier: MIT
//! Desktop, daemon and terminal use the same explicit message catalog.
//! Never translate paths, user content or strings returned by the NAS.
use serde::{Deserialize, Serialize};
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

// Independent tests can run several simulated user sessions in parallel.
#[cfg(test)]
thread_local! {static TEST_ENGLISH:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
#[cfg(not(test))]
static ENGLISH: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    Chinese,
}
pub fn system() -> Language {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if locale.to_ascii_lowercase().starts_with("zh") {
        Language::Chinese
    } else {
        Language::English
    }
}
pub fn apply(lang: Language) {
    let lang = if matches!(lang, Language::System) {
        system()
    } else {
        lang
    };
    #[cfg(test)]
    TEST_ENGLISH.set(matches!(lang, Language::English));
    #[cfg(not(test))]
    ENGLISH.store(matches!(lang, Language::English), Ordering::Relaxed);
}
pub fn english() -> bool {
    #[cfg(test)]
    {
        TEST_ENGLISH.get()
    }
    #[cfg(not(test))]
    {
        ENGLISH.load(Ordering::Relaxed)
    }
}
pub fn tr(message: &'static str) -> &'static str {
    if english() {
        lookup(message).unwrap_or(message)
    } else {
        message
    }
}
pub(crate) fn error(message: String) -> String {
    if english()
        && let Some(s) = lookup(&message)
    {
        return s.to_owned();
    }
    message
}
include!(concat!(env!("OUT_DIR"), "/catalog.rs"));
