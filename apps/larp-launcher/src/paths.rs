//! Path detection, UTF-16/UTF-8 text decoding, `game-dir.txt` persistence,
//! and per-title `data/*/settings.ini` discovery for `LarpLauncher`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Default title ID directory under `data/`.
pub const DEFAULT_TITLE_ID: &str = "7952987A";

/// Decodes raw bytes from Windows text files: UTF-16 LE BOM, UTF-16 BE BOM,
/// UTF-8 BOM, or lossy UTF-8.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{FEFF}')
        .to_owned()
}

/// Resolved filesystem layout for a LarpCity runtime folder.
#[derive(Clone, Debug)]
pub struct LarpPaths {
    pub root: PathBuf,
    pub bin_dir: PathBuf,
    pub launch_ps1: PathBuf,
    pub larp_exe: PathBuf,
    pub options_ini: PathBuf,
    pub game_dir_txt: PathBuf,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
}

/// Validation result for the configured game dump directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameDirStatus {
    Valid { has_ttdb_graphics: bool },
    MissingGameExe,
    NotFound,
    Unset,
}

/// A discovered per-title `data/<title_id>/settings.ini` profile.
#[derive(Clone, Debug)]
pub struct TitleSettingsFile {
    pub title_id: String,
    pub path: PathBuf,
    pub exists: bool,
}

fn looks_like_larp_root(dir: &Path) -> bool {
    dir.join("bin").join("launch.ps1").is_file()
        || dir.join("bin").join("larp.exe").is_file()
        || dir.join("options.ini").is_file()
        || dir.join("game-dir.txt").is_file()
        || dir.join("series-s.cmd").is_file()
        || dir.join("series-x.cmd").is_file()
}

fn is_bin_subdir(dir: &Path) -> bool {
    let is_named_bin = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"));
    is_named_bin && (dir.join("larp.exe").is_file() || dir.join("launch.ps1").is_file())
}

impl LarpPaths {
    /// Constructs a `LarpPaths` anchored at `root`.
    pub fn from_root(root: PathBuf) -> Self {
        let bin_dir = root.join("bin");
        let launch_ps1 = bin_dir.join("launch.ps1");
        let larp_exe = if bin_dir.join("larp.exe").is_file() {
            bin_dir.join("larp.exe")
        } else if root.join("larp.exe").is_file() {
            root.join("larp.exe")
        } else {
            bin_dir.join("larp.exe")
        };
        Self {
            options_ini: root.join("options.ini"),
            game_dir_txt: root.join("game-dir.txt"),
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            logs_dir: root.join("logs"),
            root,
            bin_dir,
            launch_ps1,
            larp_exe,
        }
    }

    /// Detects the active LarpCity root directory from the executable location
    /// (supporting `Larp\LarpLauncher.exe`, `Larp\bin\LarpLauncher.exe`,
    /// working-directory launches, and `target\release\` source builds).
    pub fn detect() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let cwd = std::env::current_dir().ok();

        let root = if let Some(ref ed) = exe_dir {
            if looks_like_larp_root(ed) {
                ed.clone()
            } else if is_bin_subdir(ed) {
                ed.parent().map(Path::to_path_buf).unwrap_or_else(|| ed.clone())
            } else if let Some(ref c) = cwd {
                if looks_like_larp_root(c) {
                    c.clone()
                } else {
                    ed.clone()
                }
            } else {
                ed.clone()
            }
        } else {
            cwd.unwrap_or_else(|| PathBuf::from("."))
        };

        Self::from_root(root)
    }

    /// Reads the configured game folder path from `game-dir.txt`, decoding
    /// UTF-16/UTF-8 BOMs and stripping surrounding quotes.
    pub fn read_game_dir(&self) -> Option<PathBuf> {
        let bytes = std::fs::read(&self.game_dir_txt).ok()?;
        let text = decode_text(&bytes);
        let first_line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())?;
        let unquoted = first_line
            .trim_matches('"')
            .trim_matches('\'')
            .trim();
        if unquoted.is_empty() {
            return None;
        }
        let cleaned = trim_trailing_sep(unquoted);
        Some(PathBuf::from(cleaned))
    }

    /// Saves `dir` to `game-dir.txt` as UTF-8 without BOM using an atomic write.
    pub fn write_game_dir(&self, dir: &Path) -> Result<()> {
        if let Some(parent) = self.game_dir_txt.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }
        let raw = dir.to_string_lossy();
        let cleaned = trim_trailing_sep(raw.trim().trim_matches('"'));
        let content = format!("{cleaned}\r\n");
        let tmp = self.game_dir_txt.with_extension("txt.new");
        std::fs::write(&tmp, content.as_bytes())
            .with_context(|| format!("failed to write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.game_dir_txt).with_context(|| {
            let _ = std::fs::remove_file(&tmp);
            format!(
                "failed to replace {} from {}",
                self.game_dir_txt.display(),
                tmp.display()
            )
        })
    }

    /// Discovers all per-title `data/<title_id>/settings.ini` files.
    /// If none exist yet, returns the default `7952987A` target path with `exists: false`.
    pub fn discover_settings_files(&self) -> Vec<TitleSettingsFile> {
        let mut found = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.data_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(title_id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let settings_path = path.join("settings.ini");
                let exists = settings_path.is_file();
                let looks_like_title_dir = exists
                    || path.join("saves").is_dir()
                    || path.join("storage").is_dir()
                    || title_id.eq_ignore_ascii_case(DEFAULT_TITLE_ID);
                if looks_like_title_dir {
                    found.push(TitleSettingsFile {
                        title_id,
                        path: settings_path,
                        exists,
                    });
                }
            }
        }

        found.sort_by(|a, b| {
            let a_default = a.title_id.eq_ignore_ascii_case(DEFAULT_TITLE_ID);
            let b_default = b.title_id.eq_ignore_ascii_case(DEFAULT_TITLE_ID);
            b_default.cmp(&a_default).then_with(|| a.title_id.cmp(&b.title_id))
        });

        if found.is_empty() {
            let default_path = self.default_settings_path();
            found.push(TitleSettingsFile {
                title_id: DEFAULT_TITLE_ID.to_owned(),
                exists: default_path.is_file(),
                path: default_path,
            });
        }

        found
    }

    /// Default path for the title settings file: `data/7952987A/settings.ini`.
    pub fn default_settings_path(&self) -> PathBuf {
        self.data_dir.join(DEFAULT_TITLE_ID).join("settings.ini")
    }
}

fn trim_trailing_sep(s: &str) -> &str {
    // Keep bare drive roots like `C:\` or `/` intact.
    if s.len() <= 3 && s.as_bytes().get(1) == Some(&b':') {
        return s;
    }
    if s == "/" || s == "\\" {
        return s;
    }
    s.trim_end_matches(['\\', '/'])
}

/// Validates that `dir` exists, contains `game_scarlett_master.exe`, and checks
/// whether `data/ttdb/graphics/ttdb_graphics.ttpf` is present.
pub fn validate_game_dir(dir: Option<&Path>) -> GameDirStatus {
    let Some(path) = dir else {
        return GameDirStatus::Unset;
    };
    if path.as_os_str().is_empty() {
        return GameDirStatus::Unset;
    }
    if !path.is_dir() {
        return GameDirStatus::NotFound;
    }
    if !path.join("game_scarlett_master.exe").is_file() {
        return GameDirStatus::MissingGameExe;
    }
    let has_ttdb_graphics = path
        .join("data")
        .join("ttdb")
        .join("graphics")
        .join("ttdb_graphics.ttpf")
        .is_file();
    GameDirStatus::Valid { has_ttdb_graphics }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-launcher-paths-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decode_text_handles_utf16_le_be_and_utf8_boms() {
        // UTF-8 with BOM
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice("C:\\Games\\Larp\r\n".as_bytes());
        assert_eq!(decode_text(&utf8_bom), "C:\\Games\\Larp\r\n");

        // UTF-16 LE with BOM
        let mut utf16_le = vec![0xFF, 0xFE];
        for unit in "D:\\Игра\\Dump".encode_utf16() {
            utf16_le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&utf16_le), "D:\\Игра\\Dump");

        // UTF-16 BE with BOM
        let mut utf16_be = vec![0xFE, 0xFF];
        for unit in "E:\\Dump".encode_utf16() {
            utf16_be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_text(&utf16_be), "E:\\Dump");

        // Plain UTF-8
        assert_eq!(decode_text(b"hello = world"), "hello = world");
    }

    #[test]
    fn read_write_game_dir_and_validation() {
        let root = temp_dir("gamedir");
        let paths = LarpPaths::from_root(root.clone());

        assert_eq!(paths.read_game_dir(), None);
        assert_eq!(validate_game_dir(None), GameDirStatus::Unset);

        let game = root.join("MyGame");
        std::fs::create_dir_all(&game).unwrap();
        paths.write_game_dir(&game).unwrap();
        assert_eq!(paths.read_game_dir().as_deref(), Some(game.as_path()));
        assert_eq!(validate_game_dir(Some(&game)), GameDirStatus::MissingGameExe);

        // Verify game-dir.txt has no UTF-8 BOM
        let raw = std::fs::read(&paths.game_dir_txt).unwrap();
        assert!(!raw.starts_with(&[0xEF, 0xBB, 0xBF]));

        std::fs::write(game.join("game_scarlett_master.exe"), b"").unwrap();
        assert_eq!(
            validate_game_dir(Some(&game)),
            GameDirStatus::Valid {
                has_ttdb_graphics: false
            }
        );

        let ttdb_dir = game.join("data").join("ttdb").join("graphics");
        std::fs::create_dir_all(&ttdb_dir).unwrap();
        std::fs::write(ttdb_dir.join("ttdb_graphics.ttpf"), b"ok").unwrap();
        assert_eq!(
            validate_game_dir(Some(&game)),
            GameDirStatus::Valid {
                has_ttdb_graphics: true
            }
        );

        let missing = root.join("DoesNotExist");
        assert_eq!(validate_game_dir(Some(&missing)), GameDirStatus::NotFound);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_settings_files_fallback_and_multi_title() {
        let root = temp_dir("discover");
        let paths = LarpPaths::from_root(root.clone());

        let initial = paths.discover_settings_files();
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].title_id, DEFAULT_TITLE_ID);
        assert!(!initial[0].exists);

        let d1 = paths.data_dir.join("7952987A");
        let d2 = paths.data_dir.join("11223344");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();
        std::fs::write(d1.join("settings.ini"), "[picture]\n").unwrap();
        std::fs::write(d2.join("settings.ini"), "[picture]\n").unwrap();

        let discovered = paths.discover_settings_files();
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].title_id, "7952987A");
        assert!(discovered[0].exists);
        assert_eq!(discovered[1].title_id, "11223344");
        assert!(discovered[1].exists);

        let _ = std::fs::remove_dir_all(&root);
    }
}
