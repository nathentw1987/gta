//! Where the user's files live: each from its environment variable, else
//! the default.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::policy::ensure_outside_repo;

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`LARP_GAME_DIR`).
    pub game_dir: Option<PathBuf>,
    /// Root for all derived data (`LARP_CACHE_DIR`). Always outside the
    /// repository.
    pub cache_dir: PathBuf,
    /// What titles write and must keep, persistent local storage
    /// (`LARP_DATA_DIR`). Never inside the cache, which may be deleted at
    /// any time.
    pub data_dir: PathBuf,
}

impl Config {
    /// Loads configuration from the environment.
    pub fn load() -> Result<Self> {
        let env_path = |k: &str| std::env::var_os(k).and_then(|v| env_path_value(&v));
        let local_appdata = windows_local_appdata();
        let xdg_cache = std::env::var_os("XDG_CACHE_HOME");
        let xdg_data = std::env::var_os("XDG_DATA_HOME");
        let home = std::env::var_os("HOME");
        let cache_dir = match env_path("LARP_CACHE_DIR") {
            Some(dir) => dir,
            None => default_dir_from(
                local_appdata.as_deref(),
                xdg_cache.as_deref(),
                home.as_deref(),
                Path::new(".cache"),
                "cache",
                "LARP_CACHE_DIR",
            )?,
        };
        let data_dir = match env_path("LARP_DATA_DIR") {
            Some(dir) => dir,
            None => default_data_dir(
                local_appdata.as_deref(),
                xdg_data.as_deref(),
                xdg_cache.as_deref(),
                home.as_deref(),
            )?,
        };
        Ok(Config { game_dir: env_path("LARP_GAME_DIR"), cache_dir, data_dir })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// What asked for a pipelines folder other than `<cache>/pipelines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelinesFrom {
    /// `LARP_PIPELINE_CACHE_DIR`.
    Env,
    /// `pipeline_cache_dir` in the title's settings file.
    Settings,
}

/// The pipelines folder asked for and what asked: the environment's
/// (`LARP_PIPELINE_CACHE_DIR`) before the settings file's
/// (`pipeline_cache_dir`). An empty value, or `default` in the file, asks
/// for none: `<cache>/pipelines` is then the folder.
pub fn pipelines_override(env: Option<&OsStr>, setting: Option<&str>) -> Option<(PathBuf, PipelinesFrom)> {
    // Surrounding spaces and quotes go, as cmd keeps them (`set X="D:\a b"`);
    // a value that is no Unicode is taken as it is.
    let env = env.map(|v| v.to_str().map_or(v, |s| OsStr::new(unquoted(s))));
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return Some((PathBuf::from(dir), PipelinesFrom::Env));
    }
    let dir = setting
        .map(unquoted)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"))?;
    Some((PathBuf::from(dir), PipelinesFrom::Settings))
}

fn unquoted(value: &str) -> &str {
    value.trim().trim_matches('"').trim()
}

/// An environment value as a path: surrounding spaces and quotes go, as cmd
/// keeps them (`set LARP_CACHE_DIR="D:\my cache"`); a value that is no
/// Unicode is taken as it is. Empty after that, as unset.
fn env_path_value(v: &OsStr) -> Option<PathBuf> {
    let v = v.to_str().map_or(v, |s| OsStr::new(unquoted(s)));
    if v.is_empty() { None } else { Some(PathBuf::from(v)) }
}

/// Returns `dir` as an absolute path, creating it, after checking that it is
/// outside the source tree: a cache folder kept elsewhere than under the
/// cache's root.
pub fn cache_dir_at(dir: &Path) -> Result<PathBuf> {
    let dir = std::path::absolute(dir).with_context(|| format!("resolving {}", dir.display()))?;
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// `LOCALAPPDATA` is a Windows variable: on Unix (notably Wine/Proton
/// prefixes, which may export it) it must never capture the XDG/`$HOME`
/// default, so only Windows consults it.
#[cfg(windows)]
fn windows_local_appdata() -> Option<std::ffi::OsString> {
    std::env::var_os("LOCALAPPDATA")
}

#[cfg(not(windows))]
fn windows_local_appdata() -> Option<std::ffi::OsString> {
    None
}

/// `%LOCALAPPDATA%/larp/<name>` on Windows; elsewhere the absolute XDG base
/// directory (or `$HOME/<home_suffix>`), then `larp/<name>`.
fn default_dir_from(
    local_appdata: Option<&OsStr>,
    xdg_home: Option<&OsStr>,
    home: Option<&OsStr>,
    home_suffix: &Path,
    name: &str,
    env_var: &str,
) -> Result<PathBuf> {
    let base = local_appdata
        .map(PathBuf::from)
        .or_else(|| xdg_home.filter(|v| Path::new(v).has_root()).map(PathBuf::from))
        .or_else(|| home.map(|h| PathBuf::from(h).join(home_suffix)))
        .with_context(|| format!("cannot determine a user directory; set {env_var}"))?;
    Ok(base.join("larp").join(name))
}

/// `%LOCALAPPDATA%/larp/data` on Windows; on Unix defaults to the XDG data
/// home (`$XDG_DATA_HOME/larp/data` or `$HOME/.local/share/larp/data`). If
/// that path does not yet exist on disk and a legacy cache-based data folder
/// (`$XDG_CACHE_HOME/larp/data` or `$HOME/.cache/larp/data`) already exists,
/// keep reading the legacy folder so existing saves and settings are preserved.
fn default_data_dir(
    local_appdata: Option<&OsStr>,
    xdg_data_home: Option<&OsStr>,
    xdg_cache_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf> {
    let preferred = default_dir_from(
        local_appdata,
        xdg_data_home,
        home,
        &PathBuf::from(".local").join("share"),
        "data",
        "LARP_DATA_DIR",
    )?;
    if local_appdata.is_none() && !preferred.exists() {
        if let Ok(legacy) = default_dir_from(
            None,
            xdg_cache_home,
            home,
            Path::new(".cache"),
            "data",
            "LARP_DATA_DIR",
        ) {
            if legacy.exists() {
                return Ok(legacy);
            }
        }
    }
    Ok(preferred)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(v: &str) -> Option<&OsStr> {
        Some(OsStr::new(v))
    }

    #[test]
    fn neither_asks_for_no_pipelines_folder() {
        assert_eq!(pipelines_override(None, None), None);
    }

    #[test]
    fn the_environment_names_the_pipelines_folder() {
        assert_eq!(
            pipelines_override(env(r"D:\pso"), None),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn the_settings_file_names_the_pipelines_folder() {
        assert_eq!(
            pipelines_override(None, Some(r"E:\larp\pipelines")),
            Some((PathBuf::from(r"E:\larp\pipelines"), PipelinesFrom::Settings))
        );
    }

    #[test]
    fn the_environment_wins_over_the_settings_file() {
        assert_eq!(
            pipelines_override(env(r"D:\pso"), Some(r"E:\larp\pipelines")),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn an_empty_environment_value_is_as_unset() {
        assert_eq!(pipelines_override(env(""), None), None);
        assert_eq!(
            pipelines_override(env(""), Some(r"E:\larp\pipelines")),
            Some((PathBuf::from(r"E:\larp\pipelines"), PipelinesFrom::Settings))
        );
    }

    #[test]
    fn default_or_nothing_in_the_settings_file_is_as_unset() {
        for nothing in ["", "   ", "default", "Default", " default ", "\"\""] {
            assert_eq!(pipelines_override(None, Some(nothing)), None, "{nothing:?}");
        }
        assert_eq!(
            pipelines_override(env(r"D:\pso"), Some("default")),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn the_settings_file_value_is_trimmed_and_unquoted() {
        assert_eq!(
            pipelines_override(None, Some("  \"E:\\my cache\\pipelines\" ")),
            Some((PathBuf::from(r"E:\my cache\pipelines"), PipelinesFrom::Settings))
        );
    }

    /// cmd keeps the quotes of `set LARP_PIPELINE_CACHE_DIR="D:\my pso"` and
    /// the space before `&&`; the variable is read as the file's value is.
    #[test]
    fn the_environment_value_is_trimmed_and_unquoted() {
        for value in ["\"D:\\my pso\"", "D:\\my pso ", " \"D:\\my pso\" "] {
            assert_eq!(
                pipelines_override(env(value), None),
                Some((PathBuf::from(r"D:\my pso"), PipelinesFrom::Env)),
                "{value:?}"
            );
        }
        // Quotes alone are as unset.
        assert_eq!(pipelines_override(env("\"\""), None), None);
    }

    /// A plain, unquoted value passes through byte-identical.
    #[test]
    fn a_plain_environment_value_is_taken_as_it_is() {
        assert_eq!(env_path_value(OsStr::new(r"D:\pso")), Some(PathBuf::from(r"D:\pso")));
    }

    /// cmd keeps the quotes of `set LARP_CACHE_DIR="D:\my pso"`; the value is
    /// read as `pipelines_override` reads it, and quotes alone are as unset.
    #[test]
    fn an_environment_path_value_is_trimmed_and_unquoted() {
        assert_eq!(
            env_path_value(OsStr::new("\"D:\\my pso\"")),
            Some(PathBuf::from(r"D:\my pso"))
        );
        assert_eq!(env_path_value(OsStr::new("\"\"")), None);
    }

    /// A folder of this test's own under the system's temporary folder.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-core-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_cache_folder_elsewhere_is_created_and_absolute() {
        let root = scratch("made");
        let made = cache_dir_at(&root.join("a").join("pipelines")).expect("a folder under the temporary folder");
        assert!(made.is_absolute());
        assert!(made.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_folder_that_cannot_be_made_is_refused() {
        let root = scratch("refused");
        std::fs::create_dir_all(&root).expect("the scratch folder");
        let file = root.join("a-file");
        std::fs::write(&file, b"").expect("the scratch file");
        assert!(cache_dir_at(&file.join("pipelines")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_folder_inside_the_source_tree_is_refused() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("pipelines-never-made");
        assert!(cache_dir_at(&inside).is_err());
        assert!(!inside.exists());
    }

    #[test]
    fn windows_defaults_are_unchanged() {
        let local_appdata = OsStr::new("AppData/Local");
        let cache = default_dir_from(
            Some(local_appdata),
            Some(OsStr::new("/home/alice/.cache")),
            Some(OsStr::new("/home/alice")),
            Path::new(".cache"),
            "cache",
            "LARP_CACHE_DIR",
        )
        .expect("LOCALAPPDATA is set");
        let data = default_data_dir(
            Some(local_appdata),
            Some(OsStr::new("/home/alice/.local/share")),
            Some(OsStr::new("/home/alice/.cache")),
            Some(OsStr::new("/home/alice")),
        )
        .expect("LOCALAPPDATA is set");
        assert_eq!(cache, PathBuf::from(local_appdata).join("larp").join("cache"));
        assert_eq!(data, PathBuf::from(local_appdata).join("larp").join("data"));
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_never_consults_local_appdata() {
        assert_eq!(windows_local_appdata(), None);
    }

    #[test]
    fn a_relative_xdg_value_falls_back_to_the_home() {
        let cache = default_dir_from(
            None,
            Some(OsStr::new("relative/cache")),
            Some(OsStr::new("/home/alice")),
            Path::new(".cache"),
            "cache",
            "LARP_CACHE_DIR",
        )
        .expect("HOME is set");
        let data = default_data_dir(
            None,
            Some(OsStr::new("relative/data")),
            None,
            Some(OsStr::new("/home/alice")),
        )
        .expect("HOME is set");
        assert_eq!(cache, PathBuf::from("/home/alice/.cache/larp/cache"));
        assert_eq!(data, PathBuf::from("/home/alice/.local/share/larp/data"));
    }

    #[test]
    fn a_one_sided_override_needs_only_its_own_base() {
        let cache = default_dir_from(
            None,
            Some(OsStr::new("/home/alice/.cache")),
            None,
            Path::new(".cache"),
            "cache",
            "LARP_CACHE_DIR",
        )
        .expect("XDG_CACHE_HOME is set");
        let data = default_data_dir(None, Some(OsStr::new("/home/alice/.local/share")), None, None)
            .expect("XDG_DATA_HOME is set");
        assert_eq!(cache, PathBuf::from("/home/alice/.cache/larp/cache"));
        assert_eq!(data, PathBuf::from("/home/alice/.local/share/larp/data"));
    }

    #[test]
    fn existing_legacy_unix_data_dir_is_preserved() {
        let root = scratch("legacy-data");
        let home = root.join("home");
        let legacy = home.join(".cache").join("larp").join("data");
        std::fs::create_dir_all(&legacy).expect("create legacy data dir");

        let resolved = default_data_dir(None, None, None, Some(home.as_os_str()))
            .expect("HOME is set");
        assert_eq!(resolved, legacy);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preferred_xdg_data_dir_wins_when_both_exist() {
        let root = scratch("both-data");
        let home = root.join("home");
        let legacy = home.join(".cache").join("larp").join("data");
        let preferred = home.join(".local").join("share").join("larp").join("data");
        std::fs::create_dir_all(&legacy).expect("create legacy data dir");
        std::fs::create_dir_all(&preferred).expect("create preferred data dir");

        let resolved = default_data_dir(None, None, None, Some(home.as_os_str()))
            .expect("HOME is set");
        assert_eq!(resolved, preferred);

        let _ = std::fs::remove_dir_all(&root);
    }
}
