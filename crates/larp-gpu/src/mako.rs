//! MAKO as a frame generator of the menu: MAKO Renderer
//! (github.com/eugeniosegala/MAKO), a Vulkan layer between vkd3d-proton and
//! the screen that generates pictures from the finished frames. The game is
//! started through MAKO's `mako-launch`; the layer only sets the rate of the
//! profile [`PROFILE`] in MAKO's file (MAKO's own `MAKO_CONFIG`, on drive Z:),
//! which MAKO reads again within a quarter of a second, and shows what MAKO's
//! own record of this run says ([`state`], [`Said`]). While MAKO is the
//! generator asked for, none of the layer's own generates ([`crate::dlssfg`]).

mod state;
mod toml;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// When MAKO was first asked in this run: as the settings are read, before
/// the title has a swap chain for MAKO to write a record of. A record last
/// written before that is an earlier run's.
static FIRST_ASKED: OnceLock<SystemTime> = OnceLock::new();

/// The profile of MAKO's file whose rate the layer sets, by its `name`: the
/// one the launcher names to MAKO (`MAKO_PROFILE`).
const PROFILE: &str = "Larp MAKO FG";

/// The most frames asked of MAKO to one of the title's: its own most, a
/// `multiplier` of 5 (5x). The menu's 6x asks it for that.
const MOST: u32 = 4;

/// MAKO's record is read again this long after it was last read, and a rate
/// written less than this long ago may not be in it yet.
const READ_AGAIN: Duration = Duration::from_secs(1);

/// What MAKO does with the frames asked of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Said {
    /// Its record of this run says it generates this many to each frame.
    Generates(u32),
    /// This many were asked for less than a second ago.
    Asked(u32),
    /// It generates none: why, short enough for the performance panel.
    Not(String),
}

/// What was asked of MAKO, and how that went.
struct Asked {
    /// The count last asked for (0: none, MAKO's 0x).
    count: u32,
    /// When the file was last changed for it.
    changed: Option<Instant>,
    /// The count the file was last given, and why the last write failed.
    written: Option<u32>,
    failed: Option<String>,
    /// MAKO's record as last read, and when.
    said: Option<(Instant, Said)>,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked {
    count: 0,
    changed: None,
    written: None,
    failed: None,
    said: None,
});

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The path as the process sees it of a file `MAKO_CONFIG` names: a Linux
/// path is on Wine's drive `Z:`; anything else is taken as it is.
fn as_seen(named: &str) -> PathBuf {
    match named.strip_prefix('/') {
        Some(rest) => PathBuf::from(format!("Z:\\{}", rest.replace('/', "\\"))),
        None => PathBuf::from(named),
    }
}

/// What `MAKO_CONFIG` names, if it is set.
fn named() -> Option<PathBuf> {
    std::env::var("MAKO_CONFIG")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|v| as_seen(&v))
}

/// MAKO's file, or why MAKO is not there.
fn config() -> Result<PathBuf, String> {
    if !crate::host::on_wine() {
        return Err(
            "needs Linux for now (a Vulkan layer under Proton); the default generator runs instead"
                .to_owned(),
        );
    }
    let path = named().ok_or(
        "not started through mako-launch (linux/run.sh does that when MAKO's settings file is there)",
    )?;
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("MAKO_CONFIG names no file: {}", path.display()))
    }
}

/// The line for the run's summary, where a launcher named MAKO's file: none
/// in a run without MAKO.
pub(crate) fn prepared() -> Option<String> {
    named()?;
    Some(match config() {
        Ok(path) => format!(
            "frame generation by MAKO available: outside the layer, on the finished frames, at most {MOST} generated to each frame of the title ({}x); its rate is set in {}, profile \"{PROFILE}\"",
            MOST + 1,
            path.display()
        ),
        Err(why) => format!("frame generation by MAKO not there: {why}"),
    })
}

/// Sets MAKO's rate: `count` frames generated to each of the title's (0:
/// MAKO's 0x, the title's frames as they are). From any thread at any time;
/// MAKO takes it within a quarter of a second. Nothing is written where the
/// file already says so, or where MAKO is not there.
pub(crate) fn ask(count: u32) {
    FIRST_ASKED.get_or_init(SystemTime::now);
    let count = count.min(MOST);
    let mut asked = held(&ASKED);
    if asked.count != count {
        (asked.count, asked.said) = (count, None);
    }
    if asked.written == Some(count) {
        return;
    }
    let Ok(path) = config() else {
        (asked.written, asked.failed, asked.changed) = (None, None, None);
        return;
    };
    match write(&path, count) {
        Ok(changed) => {
            // Only a file that changed leaves MAKO something to take.
            (asked.written, asked.failed, asked.changed) =
                (Some(count), None, changed.then(Instant::now));
            tracing::info!(path = %path.display(), generated_each = count, changed, "MAKO: the profile's rate is set");
        }
        Err(why) => {
            tracing::warn!(path = %path.display(), generated_each = count, why = %why, "MAKO: the profile's rate could not be set");
            (asked.written, asked.failed, asked.changed) = (None, Some(why), None);
        }
    }
}

/// Writes the rate into the profile named [`PROFILE`]: whether the text
/// changed. The new text goes to a file beside it that then takes its name,
/// so MAKO never reads half of it.
fn write(path: &Path, count: u32) -> Result<bool, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("not read: {e}"))?;
    let rate = (count != 0).then_some(count + 1);
    let new = toml::with_frame_generation(&text, PROFILE, count != 0, rate)
        .ok_or_else(|| format!("it has no profile named \"{PROFILE}\""))?;
    if new == text {
        return Ok(false);
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".larp-new");
    let part = PathBuf::from(part);
    std::fs::write(&part, new).map_err(|e| format!("{} not written: {e}", part.display()))?;
    std::fs::rename(&part, path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("not replaced: {e}")
    })?;
    Ok(true)
}

/// What MAKO does now, while frames are asked of it ([`Said`]); `None` while
/// nothing is asked of it. Its record is read once a second at most, and not
/// within a second of a rate written for it: until then the rate is asked.
pub(crate) fn generating() -> Option<Said> {
    let mut asked = held(&ASKED);
    if asked.count == 0 {
        return None;
    }
    if asked.failed.is_some() {
        return Some(Said::Not("its file is not written".to_owned()));
    }
    if asked.changed.is_some_and(|at| at.elapsed() < READ_AGAIN) {
        return Some(Said::Asked(asked.count));
    }
    if let Some((at, said)) = &asked.said
        && at.elapsed() < READ_AGAIN
    {
        return Some(said.clone());
    }
    let said = match config().map(|path| record(&path)) {
        Ok(Ok(text)) => match state::profile(&text) {
            // The launcher named MAKO another profile than the one set here.
            Some(runs) if runs != PROFILE => Said::Not("runs another profile".to_owned()),
            _ => state::generated_each(&text).map_or_else(Said::Not, Said::Generates),
        },
        Ok(Err(why)) => Said::Not(why),
        Err(_) => Said::Not("not there".to_owned()),
    };
    asked.said = Some((Instant::now(), said.clone()));
    Some(said)
}

/// The text of the newest record MAKO keeps for a context of this file's in
/// this run: `runtime-state\<pid>-<ticks>-frame-generation-<context>.json`
/// beside it. One an earlier run left behind says nothing of this one.
fn record(config: &Path) -> Result<String, String> {
    let folder = config
        .parent()
        .map(|d| d.join("runtime-state"))
        .ok_or("no record")?;
    let since = FIRST_ASKED.get().copied();
    let newest = std::fs::read_dir(&folder)
        .map_err(|_| "no record (not loaded?)".to_owned())?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.contains("-frame-generation-") && name.ends_with(".json")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(modified, _)| since.is_none_or(|since| *modified >= since))
        .max_by_key(|(modified, _)| *modified)
        .ok_or("no record (not loaded?)")?;
    std::fs::read_to_string(&newest.1).map_err(|_| "record not read".to_owned())
}

/// For the settings menu, while MAKO is the generator asked for and `count`
/// frames are asked for to each of the title's.
pub(crate) fn status(count: u32) -> String {
    if count == 0 {
        return String::new();
    }
    if let Err(why) = config() {
        return larp_core::i18n::format("status.not_there", &[&format!("MAKO: {why}")]);
    }
    if let Some(why) = &held(&ASKED).failed {
        return larp_core::i18n::format("status.not_there", &[&format!("MAKO's file: {why}")]);
    }
    let mut said = match generating() {
        Some(Said::Generates(each)) => {
            larp_core::i18n::format("status.fg_mako_active", &[&each, &(each + 1)])
        }
        // As the layer's own generators say until theirs is taken.
        Some(Said::Asked(_)) => {
            return larp_core::i18n::format("status.fg_next_present", &[&"MAKO"]);
        }
        Some(Said::Not(why)) => {
            return larp_core::i18n::format("status.not_there", &[&format!("MAKO: {why}")]);
        }
        None => return String::new(),
    };
    // More was asked for than MAKO makes (the menu's 6x).
    if count > MOST {
        said.push(' ');
        said.push_str(&larp_core::i18n::format("status.fg_most", &[&(MOST + 1)]));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::as_seen;
    use std::path::PathBuf;

    #[test]
    fn a_linux_path_is_on_drive_z_and_a_windows_path_stays() {
        assert_eq!(
            as_seen("/home/me/mako.toml"),
            PathBuf::from("Z:\\home\\me\\mako.toml")
        );
        assert_eq!(as_seen("Z:\\mako.toml"), PathBuf::from("Z:\\mako.toml"));
    }
}
