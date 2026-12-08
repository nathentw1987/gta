//! The folders of the F10 menu's Storage tab: the shader / pipeline cache
//! folder and the save data folder.
//!
//! Each folder is read before the title starts (`apps/larp` `run.rs`). This is
//! the menu's way to inspect and reset the active folders; it takes effect at
//! the next start without moving, copying, or deleting existing files.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::OnceLock;

use larp_core::config::{PipelinesFrom, pipelines_override};

/// Which folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The compiled pipelines (`pipeline_cache_dir`).
    Cache,
    /// The game saves (`saves_dir`).
    Saves,
}

impl Kind {
    /// The key in the settings file's `[layer]` section.
    pub(super) fn key(self) -> &'static str {
        match self {
            Kind::Cache => "pipeline_cache_dir",
            Kind::Saves => "saves_dir",
        }
    }

    /// The variable that wins over the file, if one exists.
    pub(super) fn env(self) -> Option<&'static str> {
        match self {
            Kind::Cache => Some("LARP_PIPELINE_CACHE_DIR"),
            Kind::Saves => None,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Kind::Cache => "Shader cache folder",
            Kind::Saves => "Save data folder",
        }
    }

    /// What the default folder is called in the menu.
    pub(super) fn default_name(self) -> &'static str {
        match self {
            Kind::Cache => "the pipelines folder of the cache",
            Kind::Saves => "the saves folder beside settings.ini",
        }
    }

    /// The folder in use this run.
    pub(super) fn in_use(self) -> Option<PathBuf> {
        match self {
            Kind::Cache => IN_USE.get().cloned(),
            Kind::Saves => {
                let title = crate::runtime::title();
                (!title.storage.as_os_str().is_empty()).then(|| title.saves())
            }
        }
    }
}

/// What the folder of the next start comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    /// Neither is set: the `pipelines` folder of the cache or default saves folder.
    Default,
    /// `pipeline_cache_dir` or `saves_dir` in `settings.ini`.
    Settings,
    /// `LARP_PIPELINE_CACHE_DIR`: fixed, the menu does not change it.
    Env,
}

impl Source {
    pub(super) fn label(self) -> &'static str {
        match self {
            Source::Default => "default",
            Source::Settings => "settings.ini",
            Source::Env => "env variable",
        }
    }
}

/// The folder the next start asks for (`None`: the default) and what asks.
pub(super) fn wanted(env: Option<&OsStr>, setting: Option<&str>) -> (Option<PathBuf>, Source) {
    match pipelines_override(env, setting) {
        Some((dir, PipelinesFrom::Env)) => (Some(dir), Source::Env),
        Some((dir, PipelinesFrom::Settings)) => (Some(dir), Source::Settings),
        None => (None, Source::Default),
    }
}

/// The saves folder when none is chosen.
pub(super) fn default_saves() -> Option<PathBuf> {
    let title = crate::runtime::title();
    (!title.storage.as_os_str().is_empty()).then(|| title.default_saves())
}

/// The folder the pipelines are kept in this run, set by `use_shader_cache`.
static IN_USE: OnceLock<PathBuf> = OnceLock::new();

/// The run's pipelines folder is `dir`.
pub(crate) fn in_use_is(dir: PathBuf) {
    let _ = IN_USE.set(dir);
}

/// `text` in at most `width` characters, its end kept (`...` before it).
pub(super) fn shorten(text: &str, width: usize) -> String {
    let n = text.chars().count();
    if n <= width {
        return text.to_owned();
    }
    let keep = width.saturating_sub(3);
    let tail: String = text.chars().skip(n - keep).collect();
    format!("...{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_says_what_asks_and_the_environment_wins() {
        assert_eq!(wanted(None, None), (None, Source::Default));
        assert_eq!(wanted(None, Some("default")), (None, Source::Default));
        assert_eq!(
            wanted(None, Some(r"E:\pso")),
            (Some(PathBuf::from(r"E:\pso")), Source::Settings)
        );
        assert_eq!(
            wanted(Some(OsStr::new(r"D:\env")), Some(r"E:\pso")),
            (Some(PathBuf::from(r"D:\env")), Source::Env)
        );
        assert_eq!(wanted(Some(OsStr::new("")), None), (None, Source::Default));
    }

    #[test]
    fn each_folder_has_its_own_key_and_variable() {
        assert_eq!((Kind::Cache.key(), Kind::Cache.env()), ("pipeline_cache_dir", Some("LARP_PIPELINE_CACHE_DIR")));
        assert_eq!((Kind::Saves.key(), Kind::Saves.env()), ("saves_dir", None));
        assert!(crate::settings::LAYER_KEYS.contains(&Kind::Saves.key()));
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(shorten("D:\\pso", 10), "D:\\pso");
        assert_eq!(shorten("D:\\games\\cache\\pipelines", 12), "...pipelines");
        assert_eq!(shorten("abcdef", 6), "abcdef");
    }
}
