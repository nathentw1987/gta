//! In-process display language. Protocol text and saved option values are kept in English.

use std::borrow::Cow;
use std::fmt::Display;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const LANGUAGE: &str = "LARP_LANGUAGE";

struct Catalog {
    tag: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    messages: &'static [(&'static str, &'static str)],
}

impl Catalog {
    fn message(&self, key: &str) -> Option<&'static str> {
        let index = self.messages.binary_search_by_key(&key, |&(key, _)| key).ok()?;
        Some(self.messages[index].1)
    }
}

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

const UNSET: usize = usize::MAX;
static SELECTED: AtomicUsize = AtomicUsize::new(UNSET);

fn find_index(tag: &str) -> Option<usize> {
    let tag = tag.trim().split(['.', '@']).next().unwrap_or_default();
    let tag = if tag.contains('_') { Cow::Owned(tag.replace('_', "-")) } else { Cow::Borrowed(tag) };
    let mut candidate = tag.as_ref();
    loop {
        if let Some(index) = CATALOGS
            .iter()
            .position(|locale| {
                locale.tag.eq_ignore_ascii_case(candidate)
                    || locale.aliases.iter().any(|alias| alias.eq_ignore_ascii_case(candidate))
            })
        {
            return Some(index);
        }
        (candidate, _) = candidate.rsplit_once('-')?;
    }
}

pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    CATALOGS.iter().map(|locale| (locale.tag, locale.name))
}

pub fn language_tag(tag: &str) -> Option<&'static str> {
    find_index(tag).map(|idx| CATALOGS[idx].tag)
}

pub fn language_name(tag: &str) -> Option<&'static str> {
    find_index(tag).map(|idx| CATALOGS[idx].name)
}

fn select_index<T: AsRef<str>>(
    explicit: Option<&str>,
    env: Option<&str>,
    system: impl IntoIterator<Item = T>,
) -> usize {
    fn non_empty(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|tag| !tag.is_empty())
    }
    let idx = match non_empty(explicit).or_else(|| non_empty(env)) {
        Some(tag) if !tag.eq_ignore_ascii_case("auto") && !tag.eq_ignore_ascii_case("system") => find_index(tag),
        _ => system.into_iter().find_map(|tag| find_index(tag.as_ref())),
    };
    idx.unwrap_or(ENGLISH)
}

pub fn initialize(explicit: Option<&str>) {
    let specified = explicit.map(str::trim).filter(|tag| !tag.is_empty());
    let env = specified.is_none().then(|| std::env::var(LANGUAGE).ok()).flatten();
    let system = std::iter::once_with(system_languages).flatten();
    let idx = select_index(specified, env.as_deref(), system);
    SELECTED.store(idx, Ordering::Release);
}

/// Switches the active language at runtime (for example from the F10 settings menu).
/// Passing `None`, `"auto"`, or `"system"` falls back to the OS language.
pub fn set_language(tag: Option<&str>) {
    let idx = match tag.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) if !t.eq_ignore_ascii_case("auto") && !t.eq_ignore_ascii_case("system") => {
            find_index(t).unwrap_or(ENGLISH)
        }
        _ => system_languages().into_iter().find_map(|t| find_index(&t)).unwrap_or(ENGLISH),
    };
    SELECTED.store(idx, Ordering::Release);
}

#[cfg(windows)]
fn system_languages() -> Vec<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, names: *mut u16, size: *mut u32) -> i32;
    }

    const MUI_LANGUAGE_NAME: u32 = 8;
    let (mut count, mut size) = (0, 0);
    // SAFETY: a null buffer queries the required count of UTF-16 units.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut size) } == 0 {
        return Vec::new();
    }
    let mut names = vec![0; size as usize];
    // SAFETY: the UTF-16 output buffer contains size units.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, names.as_mut_ptr(), &mut size) } == 0 {
        return Vec::new();
    }
    names
        .split(|&unit| unit == 0)
        .take_while(|tag| !tag.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(not(windows))]
fn system_languages() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|tag| !tag.is_empty()))
        .into_iter()
        .collect()
}

fn current_catalog() -> &'static Catalog {
    let idx = SELECTED.load(Ordering::Acquire);
    if idx < CATALOGS.len() {
        &CATALOGS[idx]
    } else {
        &CATALOGS[ENGLISH]
    }
}

pub fn language() -> &'static str {
    current_catalog().tag
}

pub fn lookup(key: &str) -> Option<&'static str> {
    lookup_in(current_catalog(), key)
}

pub fn text(key: &str) -> &str {
    lookup(key).unwrap_or(key)
}

fn lookup_in(selected: &'static Catalog, key: &str) -> Option<&'static str> {
    selected.message(key).or_else(|| CATALOGS[ENGLISH].message(key))
}

fn format_template(mut message: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(message.len());
    while let Some((before, rest)) = message.split_once('{') {
        out.push_str(before);
        if let Some((index, after)) = rest.split_once('}')
            && let Ok(index) = index.parse::<usize>()
            && let Some(value) = args.get(index)
        {
            write!(out, "{value}").unwrap();
            message = after;
        } else {
            out.push('{');
            message = rest;
        }
    }
    out.push_str(message);
    out
}

pub fn format(key: &str, args: &[&dyn Display]) -> String {
    format_template(text(key), args)
}

/// Terminal / overlay column width of a single Unicode scalar value:
/// 2 for CJK / full-width characters, 1 for ASCII and European Latin.
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
    ) {
        2
    } else {
        1
    }
}

/// Total overlay column width of `text`.
pub fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Whether `c` needs whole-string shaping (a joining script, or a
/// right-to-left one): drawing it one character at a time can only ever
/// give its isolated form, in left-to-right order. Only the order within a
/// span is handled; the panel's own direction is not.
pub fn needs_shaping(c: char) -> bool {
    let cp = c as u32;
    matches!(
        cp,
        0x0590..=0x05FF   // Hebrew (RTL; no joining, but needs bidi order)
            | 0x0600..=0x06FF   // Arabic
            | 0x0750..=0x077F   // Arabic Supplement
            | 0x0870..=0x089F   // Arabic Extended-B
            | 0x08A0..=0x08FF   // Arabic Extended-A
            | 0xFB50..=0xFDFF   // Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF   // Arabic Presentation Forms-B
    )
}

/// Whether `text` contains any character that needs whole-string shaping.
pub fn needs_shaping_str(text: &str) -> bool {
    text.chars().any(needs_shaping)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn tags_normalise_separators_encodings_aliases_and_subtags() {
        assert_eq!(language_tag("en"), Some("en"));
        assert_eq!(language_tag("en-GB"), Some("en"));
        assert_eq!(language_tag("en_US.UTF-8"), Some("en"));
        assert_eq!(language_tag("de-AT"), Some("de"));
        assert_eq!(language_tag("fr-CA"), Some("fr"));
        assert_eq!(language_tag("es-ES"), Some("es"));
        assert_eq!(language_tag("es_MX.UTF-8"), Some("es"));
        assert_eq!(language_tag("pl-PL"), Some("pl"));
        assert_eq!(language_tag("pt"), Some("pt-BR"));
        assert_eq!(language_tag("pt-BR"), Some("pt-BR"));
        assert_eq!(language_tag("pt_BR.UTF-8"), Some("pt-BR"));
        assert_eq!(language_tag("ru"), Some("ru"));
        assert_eq!(language_tag("ru-RU"), Some("ru"));
        assert_eq!(language_tag("ru_RU.UTF-8"), Some("ru"));
        assert_eq!(language_tag("tr-TR"), Some("tr"));
        assert_eq!(language_tag("ZH_cn.UTF-8@Hans"), Some("zh-CN"));
        assert_eq!(language_tag("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(language_tag("zh-HK"), Some("zh-TW"));
        assert_eq!(language_tag("  zh-CN  "), Some("zh-CN"));
        assert_eq!(language_tag(""), None);
        assert_eq!(language_tag("xx-YY"), None);
    }

    #[test]
    fn explicit_overrides_environment_and_system_while_auto_uses_system() {
        let tag = |idx: usize| CATALOGS[idx].tag;

        assert_eq!(tag(select_index(Some("en"), Some("zh-CN"), ["zh-CN"])), "en");
        assert_eq!(tag(select_index(Some("   "), Some("zh-CN"), ["en"])), "zh-CN");
        assert_eq!(
            tag(select_index(Some("auto"), Some("en"), ["xx_YY.UTF-8", "zh_CN.UTF-8"])),
            "zh-CN"
        );
        assert_eq!(tag(select_index(None, Some("SYSTEM"), ["de-DE"])), "de");
        // An unknown explicit tag falls back to English rather than picking a different language.
        assert_eq!(tag(select_index(Some("xx-YY"), Some("zh-CN"), ["zh-CN"])), "en");
    }

    #[test]
    fn templates_replace_numbered_arguments_and_keep_other_braces_literal() {
        assert_eq!(
            format_template("{1} of {0} ({0} again)", &[&"two", &1]),
            "1 of two (two again)"
        );
        assert_eq!(
            format_template("missing {2}, named {name}, trailing {", &[&"a"]),
            "missing {2}, named {name}, trailing {"
        );
    }

    #[test]
    fn display_width_counts_cjk_double_and_latin_single() {
        assert_eq!(display_width("Settings"), 8);
        assert_eq!(display_width("Français / Türkçe / Łódź"), 24);
        assert_eq!(display_width("设置 Settings"), 13);
        assert_eq!(display_width("繁體中文"), 8);
    }

    #[test]
    fn needs_shaping_detects_arabic_hebrew_persian_and_presentation_forms() {
        assert!(needs_shaping('ع')); // Arabic letter
        assert!(needs_shaping('ا'));
        assert!(needs_shaping('\u{06CC}')); // Farsi yeh (Persian)
        assert!(needs_shaping('\u{06AF}')); // gaf (Persian/Urdu)
        assert!(needs_shaping('\u{05D0}')); // Hebrew alef
        assert!(needs_shaping('\u{FE8D}')); // Arabic presentation form
        assert!(!needs_shaping('a'));
        assert!(!needs_shaping('5'));
        assert!(!needs_shaping(' '));
        assert!(!needs_shaping('é')); // Latin, no joining
        assert!(!needs_shaping('设')); // CJK stays per-character
    }

    #[test]
    fn needs_shaping_str_fires_on_mixed_text_only() {
        assert!(needs_shaping_str("السرعة 60"));
        assert!(needs_shaping_str("{0} الآن، {1} في الانتظار"));
        assert!(!needs_shaping_str("Settings"));
        assert!(!needs_shaping_str("123"));
        assert!(!needs_shaping_str(""));
    }

    #[test]
    fn display_width_still_counts_characters_for_arabic() {
        // Pinning the deliberate non-change: display_width keeps counting
        // characters; span_columns (larp-gpu) is the one that measures.
        assert_eq!(display_width("العربية"), 7);
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        let mut set = BTreeSet::new();
        let mut rest = text;
        while let Some((_, after_open)) = rest.split_once('{') {
            if let Some((token, after_close)) = after_open.split_once('}') {
                set.insert(token);
                rest = after_close;
            } else {
                break;
            }
        }
        set
    }

    #[test]
    fn every_catalog_is_sorted_unique_complete_and_keeps_english_placeholders() {
        let english = &CATALOGS[ENGLISH];
        assert_eq!(CATALOGS.len(), 12, "expected 12 bundled languages");
        let mut seen_names = Vec::<&str>::new();
        for locale in CATALOGS {
            for id in std::iter::once(locale.tag).chain(locale.aliases.iter().copied()) {
                assert!(
                    !seen_names.iter().any(|prev| prev.eq_ignore_ascii_case(id)),
                    "duplicate locale tag or alias {id:?}"
                );
                seen_names.push(id);
            }
            for pair in locale.messages.windows(2) {
                assert!(
                    pair[0].0 < pair[1].0,
                    "{}: unsorted keys {:?} >= {:?}",
                    locale.tag,
                    pair[0].0,
                    pair[1].0
                );
            }
            assert_eq!(
                locale.messages.len(),
                english.messages.len(),
                "{}: must translate every English key (got {} of {})",
                locale.tag,
                locale.messages.len(),
                english.messages.len()
            );
            for &(key, translated) in locale.messages {
                let base = english
                    .message(key)
                    .unwrap_or_else(|| panic!("{}: key {key:?} missing in English", locale.tag));
                assert_eq!(
                    placeholders(translated),
                    placeholders(base),
                    "{}: placeholder mismatch on {key:?}",
                    locale.tag
                );
            }
        }
    }
}
