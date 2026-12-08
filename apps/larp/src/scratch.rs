//! The title's scratch drive and larp's crash files, out of the save folder
//! (#3443): `T:` lives in the cache (`cache\<id>\temp`, which may be deleted
//! at any time), crash dumps go to `logs\dumps` (the newest [`KEEP_DUMPS`]
//! kept), `crashes.log` and `stalls.log` to `logs\`. `data\` keeps only what
//! the title saves.
//!
//! Older larp put all of them in `data\`: [`tidy`] moves what it left there,
//! once, and sweeps the dumps the title's crash handler wrote into `T:`
//! since the last start.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;

/// How many crash dumps `logs\dumps` keeps, the newest.
pub const KEEP_DUMPS: usize = 3;

/// The title's `T:` folder, `<cache>\<id>\temp`, created.
pub fn scratch_dir(cfg: &larp_core::Config, title_id: u32) -> Result<PathBuf> {
    cfg.cache_subdir(&format!("{title_id:08X}/temp"))
}

/// The folder for this run's logs: `logs` beside the data folder, created.
/// When that cannot be made (no right to create a folder in the data
/// folder's parent, e.g. `LARP_DATA_DIR=C:\larpdata`), `<cache>\logs` for
/// this run, with a warning to say: a start never fails for it. With a
/// warning, [`tidy`] must not run, so the old files stay where they are
/// rather than move into the cache.
pub fn logs_dir(cfg: &larp_core::Config) -> Result<(PathBuf, Option<String>)> {
    match cfg.logs_dir_made() {
        Ok(dir) => Ok((dir, None)),
        Err(e) => {
            let dir = cfg.cache_subdir("logs")?;
            let why = format!(
                "cannot use {} ({e:#}); this run's crash and stall logs go to {}, and older files stay in the data folder",
                cfg.logs_dir().display(),
                dir.display()
            );
            Ok((dir, Some(why)))
        }
    }
}

/// Run once at start, before `T:` is mounted: moves what an older larp left
/// in `data\` (`data\<id>\temp`, `data\<id>\crashes.log`, `data\stalls.log`)
/// to the new places, then moves the crash dumps in `temp` to `logs\dumps`
/// and keeps the newest [`KEEP_DUMPS`]. `title_data` is `data\<id>`. Returns
/// one line per thing moved or removed, for `play.log`. Nothing here is
/// fatal: what cannot be moved stays and is tried again next start.
pub fn tidy(data_dir: &Path, title_data: &Path, temp: &Path, logs: &Path) -> Vec<String> {
    let dumps = logs.join("dumps");
    let mut said = Vec::new();
    said.extend(move_old_temp(&title_data.join("temp"), temp, &dumps));
    said.extend(collect_dumps(temp, &dumps, KEEP_DUMPS));
    for (old, new) in [
        (title_data.join("crashes.log"), logs.join("crashes.log")),
        (data_dir.join("stalls.log"), logs.join("stalls.log")),
    ] {
        match move_log(&old, &new) {
            Ok(Some(line)) => said.push(line),
            Ok(None) => {}
            Err(e) => said.push(format!("could not move {} to {}: {e}", old.display(), new.display())),
        }
    }
    said
}

/// Moves an older larp's `old` (`data\<id>\temp`) into `temp`, its crash
/// dumps into `dumps`, then removes the emptied folder. A file that is in
/// `temp` already wins over the old one (both are scratch).
fn move_old_temp(old: &Path, temp: &Path, dumps: &Path) -> Vec<String> {
    // The cache and the data folder the same: there is nothing to move.
    if !old.is_dir() || same_place(old, temp) {
        return Vec::new();
    }
    let mut said = Vec::new();
    for src in dumps_in(old) {
        said.push(move_dump(&src, dumps));
    }
    let mut failed = Vec::new();
    move_tree(old, temp, &mut failed);
    said.extend(failed);
    match remove_empty_tree(old) {
        Ok(()) => said.push(format!("moved {} to {}", old.display(), temp.display())),
        Err(e) => said.push(format!("{} not removed, tried again next start: {e}", old.display())),
    }
    said
}

/// Moves the crash dumps (`*.dmp`, at any depth) in `from` into `dumps`,
/// then keeps the newest `keep` there.
fn collect_dumps(from: &Path, dumps: &Path, keep: usize) -> Vec<String> {
    let mut said: Vec<String> = dumps_in(from).iter().map(|src| move_dump(src, dumps)).collect();
    said.extend(keep_newest_dumps(dumps, keep));
    said
}

fn move_dump(src: &Path, dumps: &Path) -> String {
    let moved = fs::create_dir_all(dumps).and_then(|()| {
        let dst = free_name(dumps, src.file_name().unwrap_or(OsStr::new("crash.dmp")));
        move_file(src, &dst).map(|()| dst)
    });
    match moved {
        Ok(dst) => format!("crash dump {} moved to {}", src.display(), dst.display()),
        Err(e) => format!("could not move crash dump {}: {e}", src.display()),
    }
}

/// Removes all but the newest `keep` dumps in `dumps` (by time written,
/// then name).
fn keep_newest_dumps(dumps: &Path, keep: usize) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dumps) else { return Vec::new() };
    let mut found: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && is_dump(&e.path()))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), e.path()))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found
        .iter()
        .skip(keep)
        .map(|(_, p)| match fs::remove_file(p) {
            Ok(()) => format!("old crash dump {} removed (the newest {keep} are kept)", p.display()),
            Err(e) => format!("could not remove old crash dump {}: {e}", p.display()),
        })
        .collect()
}

/// Moves `old` to `new`. When `new` exists, it gets `old`'s lines first and
/// its own after, so the file stays oldest first. `None` when there is no
/// `old`, or when `old` is `new` (the logs folder is the data folder).
fn move_log(old: &Path, new: &Path) -> io::Result<Option<String>> {
    if !old.is_file() || same_place(old, new) {
        return Ok(None);
    }
    if let Some(dir) = new.parent() {
        fs::create_dir_all(dir)?;
    }
    if new.exists() {
        let mut both = fs::read(old)?;
        both.extend(fs::read(new)?);
        let tmp = new.with_extension("log.tmp");
        fs::write(&tmp, &both)?;
        fs::rename(&tmp, new)?;
        fs::remove_file(old)?;
        Ok(Some(format!("{} added to the start of {}", old.display(), new.display())))
    } else {
        move_file(old, new)?;
        Ok(Some(format!("moved {} to {}", old.display(), new.display())))
    }
}

/// Whether `a` and `b` name the same file or folder, however written
/// (`data` and `data\.`, a relative and an absolute path, letter case on
/// Windows). Only what exists is resolved; two paths of which one does not
/// exist are not the same.
fn same_place(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn is_dump(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dmp"))
}

/// Every `*.dmp` file under `dir`, at any depth.
fn dumps_in(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => todo.push(e.path()),
                Ok(t) if t.is_file() && is_dump(&e.path()) => found.push(e.path()),
                _ => {}
            }
        }
    }
    found
}

/// `dir\name`, or `dir\<stem>-<n>.<ext>` when that is taken.
fn free_name(dir: &Path, name: &OsStr) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let name = Path::new(name);
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ext = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..)
        .map(|n| dir.join(format!("{stem}-{n}{ext}")))
        .find(|p| !p.exists())
        .expect("an unused name")
}

/// Renames, else copies and removes (the cache and the logs may be on
/// another drive than the data).
fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    fs::copy(src, dst)?;
    fs::remove_file(src)
}

/// Moves everything in `from` into `to`; what is in `to` already stays and
/// the old copy is removed. What fails is said in `failed`.
fn move_tree(from: &Path, to: &Path, failed: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(from) else { return };
    if let Err(e) = fs::create_dir_all(to) {
        failed.push(format!("could not create {}: {e}", to.display()));
        return;
    }
    for e in rd.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        let result = if is_dir {
            if !dst.exists() && fs::rename(&src, &dst).is_ok() {
                continue;
            }
            move_tree(&src, &dst, failed);
            continue;
        } else if dst.exists() {
            fs::remove_file(&src)
        } else {
            move_file(&src, &dst)
        };
        if let Err(e) = result {
            failed.push(format!("could not move {}: {e}", src.display()));
        }
    }
}

/// Removes `dir` and its folders, failing if any file is left.
fn remove_empty_tree(dir: &Path) -> io::Result<()> {
    for e in fs::read_dir(dir)?.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty_tree(&e.path())?;
        }
    }
    fs::remove_dir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A fresh scratch folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-scratch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn write_aged(path: &Path, secs_ago: u64) {
        write(path, "dump");
        let f = fs::File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago)).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// `T:` is in the cache, never in the save folder.
    #[test]
    fn the_scratch_drive_is_in_the_cache() {
        let root = scratch("mount");
        let cfg = larp_core::Config {
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            ..Default::default()
        };
        let temp = scratch_dir(&cfg, 0x7952_987A).unwrap();
        assert_eq!(temp, root.join("cache").join("7952987A").join("temp"));
        assert!(temp.is_dir());
        assert!(!root.join("data").exists());
        assert_eq!(cfg.logs_dir(), root.join("logs"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// Four dumps in, the newest three stay.
    #[test]
    fn the_newest_three_dumps_are_kept() {
        let root = scratch("rotate");
        let (temp, dumps) = (root.join("temp"), root.join("logs").join("dumps"));
        write_aged(&dumps.join("a.dmp"), 400);
        write_aged(&dumps.join("b.dmp"), 300);
        write_aged(&temp.join("c.dmp"), 200);
        write_aged(&temp.join("sub").join("d.dmp"), 100);
        write(&temp.join("keep.bin"), "scratch");
        let said = collect_dumps(&temp, &dumps, KEEP_DUMPS);
        assert_eq!(names(&dumps), ["b.dmp", "c.dmp", "d.dmp"]);
        assert_eq!(names(&temp), ["keep.bin", "sub"]);
        assert_eq!(said.iter().filter(|l| l.contains("moved to")).count(), 2, "{said:?}");
        assert!(said.iter().any(|l| l.contains("a.dmp") && l.contains("removed")), "{said:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// A dump whose name is taken in `logs\dumps` gets a new one.
    #[test]
    fn a_dump_with_a_taken_name_is_renamed() {
        let root = scratch("taken");
        let (temp, dumps) = (root.join("temp"), root.join("dumps"));
        write(&dumps.join("crash.dmp"), "old");
        write(&temp.join("crash.dmp"), "new");
        collect_dumps(&temp, &dumps, KEEP_DUMPS);
        assert_eq!(names(&dumps), ["crash-1.dmp", "crash.dmp"]);
        assert_eq!(fs::read_to_string(dumps.join("crash-1.dmp")).unwrap(), "new");
        fs::remove_dir_all(&root).unwrap();
    }

    /// What an older larp left in `data\` moves, and `data\` keeps the saves.
    #[test]
    fn the_old_files_move_out_of_the_data_folder() {
        let root = scratch("move");
        let data = root.join("data");
        let title = data.join("7952987A");
        let (temp, logs) = (root.join("cache").join("7952987A").join("temp"), root.join("logs"));
        write(&title.join("temp").join("a.dmp"), "dump");
        write(&title.join("temp").join("x").join("work.bin"), "scratch");
        write(&title.join("crashes.log"), "old crash\n");
        write(&title.join("storage").join("save.dat"), "save");
        write(&data.join("stalls.log"), "old stall\n");
        fs::create_dir_all(&temp).unwrap();

        let said = tidy(&data, &title, &temp, &logs);
        assert!(!title.join("temp").exists(), "{said:?}");
        assert_eq!(fs::read_to_string(temp.join("x").join("work.bin")).unwrap(), "scratch");
        assert_eq!(names(&logs.join("dumps")), ["a.dmp"]);
        assert_eq!(fs::read_to_string(logs.join("crashes.log")).unwrap(), "old crash\n");
        assert_eq!(fs::read_to_string(logs.join("stalls.log")).unwrap(), "old stall\n");
        assert_eq!(names(&title), ["storage"]);
        assert_eq!(names(&data), ["7952987A"]);

        // A second start finds nothing to do.
        assert_eq!(tidy(&data, &title, &temp, &logs), Vec::<String>::new());
        fs::remove_dir_all(&root).unwrap();
    }

    /// New files that exist already: the logs keep both, oldest first, and a
    /// scratch file already in the new `T:` wins.
    #[test]
    fn the_old_files_join_existing_new_ones() {
        let root = scratch("join");
        let data = root.join("data");
        let title = data.join("7952987A");
        let (temp, logs) = (root.join("temp"), root.join("logs"));
        write(&title.join("temp").join("work.bin"), "old");
        write(&title.join("temp").join("x").join("y.bin"), "old y");
        write(&temp.join("work.bin"), "new");
        write(&temp.join("x").join("z.bin"), "new z");
        write(&title.join("crashes.log"), "old crash\n");
        write(&logs.join("crashes.log"), "new crash\n");

        tidy(&data, &title, &temp, &logs);
        assert!(!title.join("temp").exists());
        assert_eq!(fs::read_to_string(temp.join("work.bin")).unwrap(), "new");
        assert_eq!(names(&temp.join("x")), ["y.bin", "z.bin"]);
        assert_eq!(fs::read_to_string(logs.join("crashes.log")).unwrap(), "old crash\nnew crash\n");
        assert!(!title.join("crashes.log").exists());
        assert_eq!(names(&logs), ["crashes.log"]);
        fs::remove_dir_all(&root).unwrap();
    }

    /// The usual logs folder beside the data folder, made.
    #[test]
    fn the_logs_go_beside_the_data_folder() {
        let root = scratch("logsdir");
        let cfg = larp_core::Config {
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            ..Default::default()
        };
        let (dir, warning) = logs_dir(&cfg).unwrap();
        assert_eq!((dir.clone(), warning), (root.join("logs"), None));
        assert!(dir.is_dir());
        fs::remove_dir_all(&root).unwrap();
    }

    /// A logs folder that cannot be made does not stop the start: the
    /// cache's is used for the run, with a warning.
    #[test]
    fn a_logs_folder_that_cannot_be_made_falls_back_to_the_cache() {
        let root = scratch("logsfallback");
        // A file where the folder would go: creating it fails on every system.
        write(&root.join("logs"), "not a folder");
        let cfg = larp_core::Config {
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            ..Default::default()
        };
        let (dir, warning) = logs_dir(&cfg).unwrap();
        assert_eq!(dir, root.join("cache").join("logs"));
        assert!(dir.is_dir());
        let warning = warning.expect("a warning");
        assert!(warning.contains("cannot use") && warning.contains("older files stay"), "{warning}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// `LARP_DATA_DIR=data` (no parent): the logs folder is the data folder,
    /// so the old and new `stalls.log` are one file. It stays as it is.
    #[test]
    fn a_log_already_in_its_place_is_left_alone() {
        let root = scratch("samelog");
        let data = root.join("data");
        let title = data.join("7952987A");
        write(&data.join("stalls.log"), "stall history\n");
        let said = tidy(&data, &title, &root.join("temp"), &data);
        assert_eq!(fs::read_to_string(data.join("stalls.log")).unwrap(), "stall history\n", "{said:?}");
        // The same file named another way (`data\.\stalls.log`) is still one.
        let said = tidy(&data, &title, &root.join("temp"), &data.join("."));
        assert_eq!(fs::read_to_string(data.join("stalls.log")).unwrap(), "stall history\n", "{said:?}");
        assert!(said.is_empty(), "{said:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// `LARP_CACHE_DIR` and `LARP_DATA_DIR` the same folder: the old `T:`
    /// folder is the new one. Nothing in it is removed.
    #[test]
    fn a_scratch_folder_already_in_its_place_is_left_alone() {
        let root = scratch("sametemp");
        let title = root.join("7952987A");
        let temp = title.join("temp");
        write(&temp.join("work.bin"), "scratch");
        let said = tidy(&root, &title, &temp, &root.join("logs"));
        assert_eq!(fs::read_to_string(temp.join("work.bin")).unwrap(), "scratch", "{said:?}");
        assert!(said.is_empty(), "{said:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// A file that cannot be moved leaves the old folder in place, said, for
    /// the next start.
    #[cfg(windows)]
    #[test]
    fn a_locked_old_file_is_said_and_left() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = scratch("locked");
        let data = root.join("data");
        let title = data.join("7952987A");
        let locked = title.join("temp").join("busy.bin");
        write(&locked, "busy");
        // No sharing: neither rename nor delete can take it while open.
        let hold = fs::File::options().read(true).share_mode(0).open(&locked).unwrap();
        let said = tidy(&data, &title, &root.join("temp"), &root.join("logs"));
        assert!(said.iter().any(|l| l.contains("could not move")), "{said:?}");
        assert!(said.iter().any(|l| l.contains("tried again next start")), "{said:?}");
        drop(hold);
        let said = tidy(&data, &title, &root.join("temp"), &root.join("logs"));
        assert!(!title.join("temp").exists(), "{said:?}");
        fs::remove_dir_all(&root).unwrap();
    }
}
