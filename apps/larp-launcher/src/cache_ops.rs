//! Live cache size scanning and guarded cache cleanup operations.
//!
//! Safety invariant: `data/` (user saves, storage, and `settings.ini`) and the
//! Larp root folder itself are strictly protected from any deletion operation.

use std::path::{Component, Path, PathBuf, Prefix};

use anyhow::{Context, Result, bail};
use walkdir::WalkDir;

use crate::paths::decode_text;

/// Pipeline history / warm-list files removed by `clear_pipeline_history_only`
/// without touching translated shaders or compiled driver PSO blobs (`blobs*`).
const PIPELINE_HISTORY_FILES: &[&str] = &[
    "drawn-pipelines.txt",
    "quad-pipelines.txt",
    "created-pipelines.bin",
    "created-shaders.bin",
    "warm-bad.txt",
];

/// Disk usage breakdown for `Larp\cache` (and optional custom pipeline dir).
#[derive(Clone, Debug, Default)]
pub struct CacheStats {
    pub total_bytes: u64,
    pub total_files: usize,
    pub shaders_bytes: u64,
    pub shaders_files: usize,
    pub pipelines_bytes: u64,
    pub pipelines_files: usize,
    pub drawn_pipelines_count: usize,
    pub drawn_pipelines_exists: bool,
    pub other_bytes: u64,
    pub other_files: usize,
    pub custom_pipeline_dir: Option<PathBuf>,
}

/// Result summary returned after a cache cleanup action.
#[derive(Clone, Debug, Default)]
pub struct ClearReport {
    pub files_removed: usize,
    pub bytes_freed: u64,
    pub summary: String,
}

/// Formats a byte count into a compact human-readable size string.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else if (bytes as f64) < GB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{:.2} GB", bytes as f64 / GB)
    }
}

fn strip_verbatim(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.to_owned()
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let cleaned = strip_verbatim(&resolved.to_string_lossy());
    #[cfg(windows)]
    {
        PathBuf::from(cleaned.to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(cleaned)
    }
}

fn is_same_or_inside(candidate: &Path, base: &Path) -> bool {
    let cand = normalize_path(candidate);
    let base = normalize_path(base);
    cand == base || cand.starts_with(&base)
}

fn reject_unsafe_path_syntax(target: &Path) -> Result<()> {
    let raw = target.to_string_lossy();
    if raw.trim().is_empty() {
        bail!("refusing to clear an empty directory path");
    }
    if !target.is_absolute() {
        bail!("refusing relative path '{}': must be absolute inside Larp\\cache", target.display());
    }
    let after_drive = if raw.len() >= 2 && raw.as_bytes()[1] == b':' { &raw[2..] } else { raw.as_ref() };
    if after_drive.contains(':') {
        bail!("refusing path '{}' with alternate data stream colon", target.display());
    }
    for comp in target.components() {
        match comp {
            Component::ParentDir => bail!("refusing path '{}' containing '..' traversal", target.display()),
            Component::Prefix(p) if matches!(p.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) | Prefix::DeviceNS(_)) => {
                bail!("refusing UNC/device path '{}'", target.display());
            }
            _ => {}
        }
    }
    Ok(())
}

fn canonicalize_with_existing_ancestor(path: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return PathBuf::from(strip_verbatim(&c.to_string_lossy()));
    }
    let mut tail = Vec::new();
    let mut cur = path.to_path_buf();
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        if !cur.pop() { break; }
        if let Ok(c) = std::fs::canonicalize(&cur) {
            let mut res = PathBuf::from(strip_verbatim(&c.to_string_lossy()));
            for part in tail.iter().rev() { res.push(part); }
            return res;
        }
    }
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    PathBuf::from(strip_verbatim(&abs.to_string_lossy()))
}

fn ensure_not_system_or_profile_root(resolved: &Path) -> Result<()> {
    let norm = normalize_path(resolved);
    if norm.parent().is_none() {
        bail!("refusing to clear filesystem root {}", resolved.display());
    }
    let mut blocked = Vec::new();
    #[cfg(windows)]
    for d in [r"C:\Windows", r"C:\Program Files", r"C:\Program Files (x86)", r"C:\ProgramData", r"C:\Users"] {
        blocked.push(normalize_path(Path::new(d)));
    }
    for v in ["WINDIR", "SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "HOME"] {
        if let Ok(val) = std::env::var(v) && !val.trim().is_empty() {
            blocked.push(normalize_path(Path::new(&val)));
        }
    }
    for f in blocked {
        if norm == f || f.starts_with(&norm) {
            bail!("refusing protected system or user-profile directory {}", resolved.display());
        }
    }
    Ok(())
}

fn ensure_safe_delete_target(target: &Path, root: &Path, data_dir: &Path) -> Result<()> {
    if target.as_os_str().is_empty() {
        bail!("refusing to clear an empty directory path");
    }
    if let Ok(meta) = std::fs::symlink_metadata(target) && meta.file_type().is_symlink() {
        bail!("refusing to clear symlink target {}", target.display());
    }
    let resolved = canonicalize_with_existing_ancestor(target);
    ensure_not_system_or_profile_root(&resolved)?;
    let norm_target = normalize_path(&resolved);
    let norm_root = normalize_path(root);
    let norm_data = normalize_path(data_dir);
    if norm_target == norm_root || norm_root.starts_with(&norm_target) {
        bail!("refusing to clear {} because it is or contains the Larp root folder", resolved.display());
    }
    if norm_target == norm_data || norm_target.starts_with(&norm_data) || norm_data.starts_with(&norm_target) {
        bail!("refusing to clear {} because it overlaps protected data/", resolved.display());
    }
    Ok(())
}

pub fn resolve_safe_custom_pipeline_dir(custom: &Path, root: &Path, cache_dir: &Path, data_dir: &Path) -> Result<PathBuf> {
    reject_unsafe_path_syntax(custom)?;
    if let Ok(meta) = std::fs::symlink_metadata(custom) && meta.file_type().is_symlink() {
        bail!("refusing symlink custom pipeline_cache_dir '{}'", custom.display());
    }
    let resolved_custom = canonicalize_with_existing_ancestor(custom);
    ensure_safe_delete_target(&resolved_custom, root, data_dir)?;
    let resolved_cache = canonicalize_with_existing_ancestor(cache_dir);
    let norm_custom = normalize_path(&resolved_custom);
    let norm_cache = normalize_path(&resolved_cache);
    if norm_custom == norm_cache || !norm_custom.starts_with(&norm_cache) {
        bail!("refusing custom pipeline_cache_dir '{}' outside {}", resolved_custom.display(), resolved_cache.display());
    }
    Ok(resolved_custom)
}

pub fn preview_rebuild_targets(root: &Path, cache_dir: &Path, data_dir: &Path, custom_pipeline_dir: Option<&Path>) -> (Vec<PathBuf>, Option<String>) {
    let mut paths = vec![canonicalize_with_existing_ancestor(cache_dir)];
    let mut warning = None;
    if let Some(custom) = custom_pipeline_dir {
        match resolve_safe_custom_pipeline_dir(custom, root, cache_dir, data_dir) {
            Ok(rc) if normalize_path(&rc) != normalize_path(&paths[0]) => paths.push(rc),
            Ok(_) => {}
            Err(err) => warning = Some(format!("Configured pipeline_cache_dir rejected (will NOT be touched): {err}")),
        }
    }
    (paths, warning)
}

fn count_drawn_pipelines(path: &Path) -> Option<usize> {
    if !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let text = decode_text(&bytes);
    let count = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', ';']))
        .count();
    Some(count)
}

/// Scans `cache_dir` (and an optional custom pipeline directory) and returns a
/// structured breakdown of shader/pipeline disk usage and `drawn-pipelines.txt`.
pub fn scan_cache_stats(cache_dir: &Path, custom_pipeline_dir: Option<&Path>) -> CacheStats {
    let mut stats = CacheStats {
        custom_pipeline_dir: custom_pipeline_dir.map(Path::to_path_buf),
        ..CacheStats::default()
    };

    if cache_dir.is_dir() {
        for entry in WalkDir::new(cache_dir).into_iter().flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let rel = entry.path().strip_prefix(cache_dir).unwrap_or(entry.path());
            let first = rel
                .components()
                .next()
                .and_then(|c| c.as_os_str().to_str())
                .unwrap_or("");

            if first.eq_ignore_ascii_case("shaders") {
                stats.shaders_bytes = stats.shaders_bytes.saturating_add(len);
                stats.shaders_files += 1;
            } else if first.eq_ignore_ascii_case("pipelines") {
                stats.pipelines_bytes = stats.pipelines_bytes.saturating_add(len);
                stats.pipelines_files += 1;
            } else {
                stats.other_bytes = stats.other_bytes.saturating_add(len);
                stats.other_files += 1;
            }
            stats.total_bytes = stats.total_bytes.saturating_add(len);
            stats.total_files += 1;
        }
    }

    if let Some(custom) = custom_pipeline_dir
        && custom.is_dir()
        && !is_same_or_inside(custom, cache_dir)
    {
        for entry in WalkDir::new(custom).into_iter().flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            stats.pipelines_bytes = stats.pipelines_bytes.saturating_add(len);
            stats.pipelines_files += 1;
            stats.total_bytes = stats.total_bytes.saturating_add(len);
            stats.total_files += 1;
        }
    }

    // Check `drawn-pipelines.txt` in custom pipeline dir first, then default `cache/pipelines`.
    let default_drawn = cache_dir.join("pipelines").join("drawn-pipelines.txt");
    let custom_drawn = custom_pipeline_dir.map(|d| d.join("drawn-pipelines.txt"));
    if let Some(ref cp) = custom_drawn
        && let Some(count) = count_drawn_pipelines(cp)
    {
        stats.drawn_pipelines_exists = true;
        stats.drawn_pipelines_count = count;
    } else if let Some(count) = count_drawn_pipelines(&default_drawn) {
        stats.drawn_pipelines_exists = true;
        stats.drawn_pipelines_count = count;
    }

    stats
}

fn wipe_directory_contents(dir: &Path) -> Result<(usize, u64)> {
    if !dir.exists() {
        return Ok((0, 0));
    }
    let mut files_removed = 0usize;
    let mut bytes_freed = 0u64;

    // Count files first so we report accurate stats before removal.
    for entry in WalkDir::new(dir).into_iter().flatten() {
        if entry.file_type().is_file() {
            files_removed += 1;
            bytes_freed = bytes_freed.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
        }
    }

    let entries = std::fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            std::fs::remove_dir_all(&path)
                .with_context(|| format!("failed to remove directory {}", path.display()))?;
        } else {
            std::fs::remove_file(&path)
                .with_context(|| format!("failed to remove file {}", path.display()))?;
        }
    }

    Ok((files_removed, bytes_freed))
}

/// Wipes `cache_dir` (and a safe custom pipeline cache directory, if configured)
/// while strictly guarding against touching `data_dir` or `root`.
pub fn rebuild_all_shaders(
    root: &Path,
    cache_dir: &Path,
    data_dir: &Path,
    custom_pipeline_dir: Option<&Path>,
) -> Result<ClearReport> {
    ensure_safe_delete_target(cache_dir, root, data_dir)?;
    let validated_custom = match custom_pipeline_dir {
        Some(custom) => Some(resolve_safe_custom_pipeline_dir(
            custom, root, cache_dir, data_dir,
        )?),
        None => None,
    };

    let (mut files_removed, mut bytes_freed) = wipe_directory_contents(cache_dir)?;

    if let Some(ref custom) = validated_custom
        && !is_same_or_inside(custom, cache_dir)
    {
        let (cf, cb) = wipe_directory_contents(custom)?;
        files_removed += cf;
        bytes_freed = bytes_freed.saturating_add(cb);
    }

    let summary = format!(
        "Cleared {} files ({}) from shader & pipeline cache. Your data/ saves and settings.ini were untouched.",
        files_removed,
        format_bytes(bytes_freed)
    );
    Ok(ClearReport {
        files_removed,
        bytes_freed,
        summary,
    })
}

/// Removes ONLY pipeline history & warm-list files (`drawn-pipelines.txt`,
/// `quad-pipelines.txt`, `created-pipelines.bin`, `created-shaders.bin`,
/// `warm-bad.txt`) without touching `cache/shaders/` or any `blobs*` folders.
pub fn clear_pipeline_history_only(
    root: &Path,
    cache_dir: &Path,
    data_dir: &Path,
    custom_pipeline_dir: Option<&Path>,
) -> Result<ClearReport> {
    let default_pipelines = cache_dir.join("pipelines");
    ensure_safe_delete_target(&default_pipelines, root, data_dir)?;

    let mut targets = vec![default_pipelines.clone()];
    if let Some(custom) = custom_pipeline_dir {
        ensure_safe_delete_target(custom, root, data_dir)?;
        if normalize_path(custom) != normalize_path(&default_pipelines) {
            targets.push(custom.to_path_buf());
        }
    }

    let mut files_removed = 0usize;
    let mut bytes_freed = 0u64;
    let mut removed_names: Vec<&str> = Vec::new();

    for dir in targets {
        if !dir.is_dir() {
            continue;
        }
        for &filename in PIPELINE_HISTORY_FILES {
            let file_path = dir.join(filename);
            let Ok(meta) = std::fs::symlink_metadata(&file_path) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let size = meta.len();
            std::fs::remove_file(&file_path)
                .with_context(|| format!("failed to remove {}", file_path.display()))?;
            files_removed += 1;
            bytes_freed = bytes_freed.saturating_add(size);
            if !removed_names.contains(&filename) {
                removed_names.push(filename);
            }
        }
    }

    let summary = if files_removed == 0 {
        "No pipeline history files were present; translated shaders and PSO blobs were preserved."
            .to_owned()
    } else {
        format!(
            "Removed {} history file(s) ({}: {}). Translated shaders and PSO blobs were preserved.",
            files_removed,
            removed_names.join(", "),
            format_bytes(bytes_freed)
        )
    };

    Ok(ClearReport {
        files_removed,
        bytes_freed,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_workspace(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-launcher-cache-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn format_bytes_formats_all_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    fn rebuild_all_shaders_strictly_protects_data_and_root() {
        let root = temp_workspace("protect");
        let cache = root.join("cache");
        let data = root.join("data");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(data.join("7952987A").join("saves")).unwrap();
        std::fs::write(data.join("7952987A").join("settings.ini"), "keep me").unwrap();

        // Refuses root
        assert!(rebuild_all_shaders(&root, &root, &data, None).is_err());
        // Refuses data/ itself
        assert!(rebuild_all_shaders(&root, &data, &data, None).is_err());
        // Refuses subdirectory inside data/
        assert!(rebuild_all_shaders(&root, &data.join("7952987A"), &data, None).is_err());
        // Refuses custom pipeline dir pointing inside data/
        assert!(rebuild_all_shaders(&root, &cache, &data, Some(&data.join("7952987A"))).is_err());
        // Data file must still exist
        assert!(data.join("7952987A").join("settings.ini").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn history_only_clear_preserves_shaders_and_pso_blobs() {
        let root = temp_workspace("history");
        let cache = root.join("cache");
        let data = root.join("data");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        let blobs = pipelines.join("blobs-windows-v1-nvidia-572-plain");

        std::fs::create_dir_all(&shaders).unwrap();
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::create_dir_all(&data).unwrap();

        std::fs::write(shaders.join("abc123.dxil"), vec![1u8; 4096]).unwrap();
        std::fs::write(blobs.join("pso_001.blob"), vec![2u8; 8192]).unwrap();
        std::fs::write(blobs.join("warm-manifest-v1.bin"), vec![3u8; 256]).unwrap();
        std::fs::write(
            pipelines.join("drawn-pipelines.txt"),
            "# comment\nhash1\nhash2\nhash3\n",
        )
        .unwrap();
        std::fs::write(pipelines.join("quad-pipelines.txt"), "q1\n").unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), b"cp").unwrap();
        std::fs::write(pipelines.join("created-shaders.bin"), b"cs").unwrap();
        std::fs::write(pipelines.join("warm-bad.txt"), b"wb").unwrap();
        std::fs::write(data.join("save.dat"), b"precious").unwrap();

        let stats = scan_cache_stats(&cache, None);
        assert_eq!(stats.shaders_files, 1);
        assert_eq!(stats.shaders_bytes, 4096);
        assert!(stats.drawn_pipelines_exists);
        assert_eq!(stats.drawn_pipelines_count, 3);
        assert_eq!(stats.pipelines_files, 7);

        let report = clear_pipeline_history_only(&root, &cache, &data, None).unwrap();
        assert_eq!(report.files_removed, 5);

        // History files removed
        for name in PIPELINE_HISTORY_FILES {
            assert!(!pipelines.join(name).exists(), "{name} should be removed");
        }
        // Translated shaders, PSO blobs, warm manifest, and data/ remain intact
        assert!(shaders.join("abc123.dxil").is_file());
        assert!(blobs.join("pso_001.blob").is_file());
        assert!(blobs.join("warm-manifest-v1.bin").is_file());
        assert!(data.join("save.dat").is_file());

        // Full rebuild clears cache/ but leaves data/ intact
        let full = rebuild_all_shaders(&root, &cache, &data, None).unwrap();
        assert_eq!(full.files_removed, 3);
        assert!(!shaders.join("abc123.dxil").exists());
        assert!(!blobs.join("pso_001.blob").exists());
        assert!(data.join("save.dat").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_external_relative_unc_and_system_pipeline_cache_dirs() {
        let root = temp_workspace("sec-guard");
        let cache = root.join("cache");
        let data = root.join("data");
        let outside = root.join("outside_docs");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("important.txt"), b"keep").unwrap();

        assert!(rebuild_all_shaders(&root, &cache, &data, Some(Path::new(r"C:\Windows"))).is_err());
        if let Ok(profile) = std::env::var("USERPROFILE") {
            assert!(rebuild_all_shaders(&root, &cache, &data, Some(Path::new(&profile))).is_err());
        }
        assert!(rebuild_all_shaders(&root, &cache, &data, Some(Path::new(r"..\outside_docs"))).is_err());
        let traversal = cache.join("..").join("outside_docs");
        assert!(rebuild_all_shaders(&root, &cache, &data, Some(&traversal)).is_err());
        assert!(outside.join("important.txt").is_file());
        assert!(rebuild_all_shaders(&root, &cache, &data, Some(Path::new(r"\\server\share\cache"))).is_err());
        let ads = cache.join("pipelines:stream");
        assert!(rebuild_all_shaders(&root, &cache, &data, Some(&ads)).is_err());

        let valid_custom = cache.join("custom_pipelines");
        std::fs::create_dir_all(&valid_custom).unwrap();
        std::fs::write(valid_custom.join("pso.blob"), b"1234").unwrap();
        let report = rebuild_all_shaders(&root, &cache, &data, Some(&valid_custom)).unwrap();
        assert_eq!(report.files_removed, 1);
        assert!(!valid_custom.join("pso.blob").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
