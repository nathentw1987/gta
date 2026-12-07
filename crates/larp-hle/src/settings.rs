//! The layer's settings for the title (`larp_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`larp_game::settings::When::Reset`).

mod extra;
mod file;
mod look;
mod menu;
mod share;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};

use larp_game::hooks::SettingsManager;
use larp_game::settings::{BLOCK_SIZE, Kind, SETTINGS, Setting, Target, When, size, size_of};

pub use menu::{
    BACK, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, TOGGLE, UP, from_pad,
    input_with_state, is_open,
};
#[cfg(test)]
pub(crate) use menu::{SWALLOW_MAX, Swallow};

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
}

impl Opt {
    /// The number this run writes, if any.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        match self.def.when {
            _ if matches!(self.def.target, Target::HudPlacement | Target::HudScale)
                && larp_gpu::hud_layout::virtual_hud() =>
            {
                if larp_gpu::hud_layout::live() {
                    When::Reset
                } else {
                    When::Start("the experimental HUD frame reset is unavailable")
                }
            }
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset if matches!(self.def.target, Target::Upscaler | Target::UpscalerScale) && !larp_gpu::dlss::live() => {
                When::Start("neither DLSS nor FSR is there, or no hook of the title's frame reset")
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// Display text for the F10 overlay menu (localised, unlike [`Self::text`]).
    fn display_text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => display_choice(self.def.target, self.def.choices[i].text),
            None if let Some(ours) = self.def.target.layer_default() => {
                let default_word = larp_core::i18n::text("menu.value.default");
                let ours_label = match self.def.target {
                    Target::Upscaler | Target::FrameGenerator => {
                        larp_core::i18n::text("menu.default.dlss_or_fsr").to_owned()
                    }
                    _ => display_choice(self.def.target, ours),
                };
                format!("{default_word} ({ours_label})")
            }
            None => {
                let title_word = larp_core::i18n::text("menu.value.title");
                match self.title {
                    Some(v) => format!("{title_word} ({})", self.number(v)),
                    None => title_word.to_owned(),
                }
            }
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Title `0x6F8` settings block offsets for console targeting / aim-assist
/// (verified in retail build `1.0.2.1` via callback `0x1419c6160` registered on
/// `SettingsManager`, copying the `+0x238` `TargetingSettings` sub-struct into
/// the engine's live targeting globals on every `frame_settings_mgr_apply`):
/// - `+0x248` (`u32`): targeting mode (`0` = Assisted Full, `1` = Assisted
///   Partial, `2` = Free Aim).
/// - `+0x24C` (`u32`): aim-assist strength (`0..=4` -> `0.0..=1.0`).
/// - `+0x254` (`u8`): soft-lock / free-aim assist enable (`0` = off, `1` = on).
const TARGETING_MODE_AT: usize = 0x248;
const AIM_ASSIST_STRENGTH_AT: usize = 0x24C;
const SOFT_LOCK_ASSIST_AT: usize = 0x254;
const TARGETING_MODE_FREE_AIM: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TargetingValues {
    mode: u32,
    strength: u32,
    soft_lock: u8,
}

const FREE_AIM_VALUES: TargetingValues = TargetingValues {
    mode: TARGETING_MODE_FREE_AIM,
    strength: 0,
    soft_lock: 0,
};

fn read_targeting(block: &[u8]) -> Option<TargetingValues> {
    if block.len() <= SOFT_LOCK_ASSIST_AT {
        return None;
    }
    let mode = u32::from_le_bytes(block[TARGETING_MODE_AT..TARGETING_MODE_AT + 4].try_into().ok()?);
    let strength = u32::from_le_bytes(
        block[AIM_ASSIST_STRENGTH_AT..AIM_ASSIST_STRENGTH_AT + 4]
            .try_into()
            .ok()?,
    );
    let soft_lock = block[SOFT_LOCK_ASSIST_AT];
    Some(TargetingValues {
        mode,
        strength,
        soft_lock,
    })
}

fn write_targeting(block: &mut [u8], v: TargetingValues) {
    if block.len() <= SOFT_LOCK_ASSIST_AT {
        return;
    }
    block[TARGETING_MODE_AT..TARGETING_MODE_AT + 4].copy_from_slice(&v.mode.to_le_bytes());
    block[AIM_ASSIST_STRENGTH_AT..AIM_ASSIST_STRENGTH_AT + 4]
        .copy_from_slice(&v.strength.to_le_bytes());
    block[SOFT_LOCK_ASSIST_AT] = v.soft_lock;
}

/// The player's own targeting values while the Free Aim override holds the
/// title's block: kept in [`Targeting::saved`] and, so a restart or a crash
/// cannot lose them (the title may save its profile with Free Aim in it), in
/// a file beside larp's settings ([`restore_path`]) that exists while the
/// override is applied or its end has not yet been seen in the title's block.
#[derive(Debug, Default)]
struct Targeting {
    /// The player's values: restored when the override ends.
    saved: Option<TargetingValues>,
    /// The override is in the title's block.
    applied: bool,
    /// The block may still hold our Free Aim rather than the player's
    /// values, which `saved` holds: a previous run ended with the override
    /// applied (the restore file was found), or a restore was submitted
    /// (`asking`) and no apply has shown it taken yet.
    pending: bool,
    /// What the restore file holds, once known (`None` inside: no file), so
    /// it is written or removed only when that changes.
    on_disk: Option<Option<TargetingValues>>,
}

impl Targeting {
    /// Before the override is applied: the player's values are the block's,
    /// unless the block may still hold our Free Aim (`pending`).
    fn capture(&mut self, current: TargetingValues) {
        if !self.pending {
            self.saved = Some(current);
        }
        self.pending = false;
    }

    /// While applied, a value other than Free Aim in the block is the
    /// player's own change (the pause menu): it is what to restore later.
    fn note_player_change(&mut self, current: TargetingValues) {
        if current != FREE_AIM_VALUES {
            self.saved = Some(current);
        }
    }

    /// Ends the override (or a previous run's), putting the player's values
    /// back; whether the block changed. A restore written into the block the
    /// title applies (`committed`) has taken; one submitted from `asking`
    /// stays pending until an apply shows the player's values.
    fn restore(&mut self, block: &mut [u8], current: TargetingValues, committed: bool) -> bool {
        self.applied = false;
        match self.saved {
            Some(orig) if current != orig => {
                write_targeting(block, orig);
                self.pending = !committed;
                true
            }
            _ => {
                self.pending = false;
                false
            }
        }
    }
}

/// Applies or clears the Free Aim targeting override inside `frame_settings_mgr_apply`.
/// Returns `true` when the block's targeting fields were modified.
fn apply_targeting_on_apply(block: &mut [u8], t: &mut Targeting, active: bool) -> bool {
    let Some(current) = read_targeting(block) else {
        return false;
    };
    if active {
        if t.applied {
            t.note_player_change(current);
        } else {
            t.capture(current);
        }
        if current == FREE_AIM_VALUES && t.saved == Some(FREE_AIM_VALUES) {
            // Player's own targeting is already Free Aim: nothing to override or restore.
            t.applied = false;
            return false;
        }
        write_targeting(block, FREE_AIM_VALUES);
        t.applied = true;
        current != FREE_AIM_VALUES
    } else if t.applied || t.pending {
        t.restore(block, current, true)
    } else {
        t.saved = Some(current);
        false
    }
}

/// Applies or restores the Free Aim targeting override inside `frame_settings_mgr_needs_update`
/// (`asking`), submitting a changed copy to `SettingsManager::set` only when needed.
fn apply_targeting_on_ask(block: &mut [u8], t: &mut Targeting, active: bool) -> bool {
    let Some(current) = read_targeting(block) else {
        return false;
    };
    if active {
        if t.applied {
            t.note_player_change(current);
        } else {
            t.capture(current);
        }
        if current == FREE_AIM_VALUES && t.saved == Some(FREE_AIM_VALUES) {
            t.applied = false;
            return false;
        }
        t.applied = true;
        if current != FREE_AIM_VALUES {
            write_targeting(block, FREE_AIM_VALUES);
            return true;
        }
        false
    } else if t.applied || t.pending {
        t.restore(block, current, false)
    } else {
        false
    }
}

/// The restore file for `settings` (larp's settings file).
fn restore_path(settings: &std::path::Path) -> PathBuf {
    settings.with_file_name("gyro_targeting_restore.txt")
}

/// `mode strength soft_lock`, as [`restore_text`] writes it.
fn parse_restore(text: &str) -> Option<TargetingValues> {
    let mut it = text.split_whitespace().map(str::parse::<u32>);
    let (mode, strength, soft_lock) = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
    (it.next().is_none() && mode <= TARGETING_MODE_FREE_AIM && strength <= 4 && soft_lock <= 1).then_some(
        TargetingValues {
            mode,
            strength,
            soft_lock: soft_lock as u8,
        },
    )
}

fn restore_text(v: TargetingValues) -> String {
    format!("{} {} {}\n", v.mode, v.strength, v.soft_lock)
}

/// The targeting state a run starts with: a previous run's restore file, if any.
fn load_targeting(settings: &std::path::Path) -> Targeting {
    let path = restore_path(settings);
    let saved = std::fs::read_to_string(&path).ok().and_then(|t| parse_restore(&t));
    if let Some(v) = saved {
        println!(
            "settings       {} says the last run ended with gyro Free Aim applied: the player's targeting ({}) is restored unless gyro Free Aim is still on",
            path.display(),
            restore_text(v).trim()
        );
    }
    Targeting {
        saved,
        applied: false,
        pending: saved.is_some(),
        on_disk: Some(saved),
    }
}

fn write_or_remove_restore_file(path: &Path, want: Option<TargetingValues>) -> std::io::Result<()> {
    match want {
        Some(v) => std::fs::write(path, restore_text(v)),
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        },
    }
}

/// Synchronous restore-file sync, used by unit tests.
#[cfg(test)]
fn sync_restore_file(settings: &std::path::Path, t: &mut Targeting) {
    let want = if t.applied || t.pending { t.saved } else { None };
    if t.on_disk == Some(want) {
        return;
    }
    let path = restore_path(settings);
    match write_or_remove_restore_file(&path, want) {
        Ok(()) => t.on_disk = Some(want),
        Err(e) => tracing::warn!(
            error = %e,
            path = %path.display(),
            "settings: the gyro Free Aim restore file could not be updated"
        ),
    }
}

/// Lazily spawned background worker that writes/removes `gyro_targeting_restore.txt`
/// off the title's main thread so ADS enter/exit never stalls on disk I/O.
fn restore_file_worker() -> &'static std::sync::mpsc::Sender<(PathBuf, Option<TargetingValues>)> {
    static TX: OnceLock<std::sync::mpsc::Sender<(PathBuf, Option<TargetingValues>)>> =
        OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(PathBuf, Option<TargetingValues>)>();
        let _ = std::thread::Builder::new()
            .name("larp-gyro-restore".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    // Coalesce rapid ADS enter/exit bursts so only the latest state hits disk.
                    while let Ok(next) = rx.try_recv() {
                        latest = next;
                    }
                    let (path, want) = latest;
                    if let Err(e) = write_or_remove_restore_file(&path, want) {
                        tracing::warn!(
                            error = %e,
                            path = %path.display(),
                            "settings: the gyro Free Aim restore file could not be updated"
                        );
                    }
                }
            });
        tx
    })
}

/// Keeps the restore file in step asynchronously on a background worker thread,
/// touching disk only when the desired restore state changes (falling back to a
/// synchronous write if the worker thread could not be spawned).
fn sync_restore_file_bg(settings: &std::path::Path, t: &mut Targeting) {
    let want = if t.applied || t.pending { t.saved } else { None };
    if t.on_disk == Some(want) {
        return;
    }
    let path = restore_path(settings);
    if restore_file_worker().send((path.clone(), want)).is_ok() {
        t.on_disk = Some(want);
    } else if let Err(e) = write_or_remove_restore_file(&path, want) {
        tracing::warn!(
            error = %e,
            path = %path.display(),
            "settings: the gyro Free Aim restore file could not be updated"
        );
    } else {
        t.on_disk = Some(want);
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
    /// The gyro Free Aim override of the title's targeting, and the
    /// player's own values to restore ([`Targeting`]).
    targeting: Targeting,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);
/// Lock-free mirror of `targeting.applied || targeting.pending` so `asking()`
/// knows when to refresh the gyro aiming predicate to restore player targeting
/// without taking the settings mutex on idle frames.
static TARGETING_OVERRIDE_LIVE: AtomicBool = AtomicBool::new(false);

/// Asks for the settings to be submitted to the title again at its next
/// update (a gyro pad's sensors came on or went off, changing the Free Aim
/// override).
pub(crate) fn queue_reask() {
    QUEUED.store(true, Ordering::SeqCst);
}

/// Whether the F10 settings menu overlay is currently open (lock-free read).
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

pub(super) fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

pub(super) fn set_menu_open(open: bool) {
    MENU_OPEN.store(open, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn set_menu_open_for_test(open: bool) {
    set_menu_open(open);
}

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn output_size_alias(text: &str) -> &str {
    let t = text.trim();
    if t.eq_ignore_ascii_case("4k") || t.eq_ignore_ascii_case("2160p") {
        "3840x2160"
    } else if t.eq_ignore_ascii_case("1440p") {
        "2560x1440"
    } else if t.eq_ignore_ascii_case("1080p") {
        "1920x1080"
    } else if t.eq_ignore_ascii_case("936p") {
        "1664x936"
    } else if t.eq_ignore_ascii_case("720p") {
        "1280x720"
    } else {
        t
    }
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    let lookup = if matches!(s.target, Target::OutputSize { .. }) {
        output_size_alias(value)
    } else {
        value
    };
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(lookup))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    let var = s.env?;
    let text = if matches!(s.target, Target::OutputSize { .. }) {
        ["LARP_NATIVE_OUTPUT", "LARP_NATIVE_SIZE", var]
            .into_iter()
            .find_map(|name| std::env::var(name).ok())?
    } else {
        std::env::var(var).ok()?
    };
    let value = match s.target {
        // One of the option's own values, by its text (as `settings.ini`
        // takes it), or a part of the output's size.
        Target::UpscalerScale => {
            let t = text.trim();
            s.choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value)
                .or_else(|| t.parse::<f64>().ok().filter(|v| (0.33..=1.0).contains(v)))
        }
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|r| (1..=1000).contains(r))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // (`off` or `0`) also leaves the title's upscaler unhooked
        // (`larp_gpu::dlss::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "1" => Some(1.0),
            "2" => Some(2.0),
            "3" => Some(3.0),
            "4" if s.target == Target::FrameGenerator => Some(4.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        Target::Exposure => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (-2.0..=2.0).contains(v)),
        },
        // One of the option's own values, by its text.
        Target::HudPlacement | Target::HudScale | Target::Reflex => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
        // The same, or the variable's numbers: 0 none, 1 or 2 one picture
        // to each frame, 3 two, 4 three, 5 four, 6 five.
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" => Some(1.0),
            "3" => Some(2.0),
            "4" => Some(3.0),
            "5" => Some(4.0),
            "6" => Some(5.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // One of the title's sizes, by its text (`2560x1440`) or shorthand (`1440p`).
        Target::OutputSize { .. } => {
            let key = output_size_alias(&text);
            s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(key)).map(|c| c.value)
        }
        // The levels down, 0 to 2 (0 or 1 for a switch), or one of the
        // option's own values.
        Target::TextureDetail | Target::FirstPerson => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        Target::NvapiCvv | Target::GyroAim | Target::GyroFreeAim => {
            match text.trim().to_ascii_lowercase().as_str() {
                "0" | "off" | "false" | "no" => Some(0.0),
                "1" | "on" | "true" | "yes" => Some(1.0),
                _ => None,
            }
        }
        Target::GyroSensitivity => {
            let trimmed = text.trim();
            s.choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(trimmed))
                .map(|c| c.value)
                .or_else(|| {
                    trimmed.parse::<f64>().ok().filter(|v| {
                        (f64::from(crate::gyro::MIN_SENSITIVITY)
                            ..=f64::from(crate::gyro::MAX_SENSITIVITY))
                            .contains(v)
                    })
                })
        }
        Target::Language => {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("system") {
                Some(-1.0)
            } else {
                larp_core::i18n::language_tag(trimmed)
                    .and_then(|tag| s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(tag)))
                    .map(|c| c.value)
            }
        }
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use larp_gpu::reflex::{self, Mode};
    match target {
        Target::Reflex => reflex::set(match value {
            Some(0.0) => Mode::Off,
            Some(2.0) => Mode::Boost,
            _ => Mode::On,
        }),
        Target::FrameGeneration => {
            larp_gpu::dlssfg::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => larp_gpu::dlss::ask_upscaler(value.map(|v| v as u32)),
        Target::UpscalerScale => larp_gpu::dlss::ask_scale(value.unwrap_or(0.5)),
        Target::Sharpening => larp_gpu::sharpen::ask(value.unwrap_or(0.0)),
        Target::Exposure => larp_gpu::planes::ask_exposure(value.unwrap_or(0.0)),
        Target::HudPlacement => larp_gpu::hud_layout::ask_placement(value.unwrap_or(0.0)),
        Target::HudScale => larp_gpu::hud_layout::ask_scale(value.unwrap_or(1.0)),
        Target::FrameGenerator => larp_gpu::dlssfg::ask_generator(value.map(|v| v as u32)),
        Target::TextureDetail => larp_gpu::cardmem::ask_texture_drop(value.unwrap_or(0.0) as u32),
        Target::NvapiCvv => larp_gpu::nvapi::ask(value.is_some_and(|v| v >= 0.5)),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        Target::GyroAim => crate::gyro::set_enabled(value == Some(1.0)),
        Target::GyroSensitivity => crate::gyro::set_sensitivity(
            value.unwrap_or(f64::from(crate::gyro::DEFAULT_SENSITIVITY)) as f32,
        ),
        Target::GyroFreeAim => crate::gyro::set_free_aim(value != Some(0.0)),
        Target::Language => {
            const LANG_TAGS: [&str; 11] =
                ["en", "de", "fr", "pl", "tr", "zh-CN", "zh-TW", "es", "pt-BR", "ru", "it"];
            let tag = match value {
                Some(v) if v >= 0.0 => LANG_TAGS.get(v as usize).copied(),
                _ => None,
            };
            larp_core::i18n::set_language(tag);
        }
        Target::Field { .. } | Target::OutputSize { .. } => {}
    }
}

fn display_choice(target: Target, text: &str) -> String {
    if target == Target::Language {
        return larp_core::i18n::language_name(text).unwrap_or(text).to_owned();
    }
    let key = match text {
        "off" => Some("menu.choice.off"),
        "on" => Some("menu.choice.on"),
        "low" => Some("menu.choice.low"),
        "medium" => Some("menu.choice.medium"),
        "high" => Some("menu.choice.high"),
        "ultra" => Some("menu.choice.ultra"),
        "native" => Some("menu.choice.native"),
        "ultra quality" => Some("menu.choice.ultra_quality"),
        "quality" => Some("menu.choice.quality"),
        "balanced" => Some("menu.choice.balanced"),
        "performance" => Some("menu.choice.performance"),
        "ultra performance" => Some("menu.choice.ultra_performance"),
        "boost" => Some("menu.choice.boost"),
        "full" => Some("menu.choice.full"),
        "1 level down" => Some("menu.choice.1_level_down"),
        "2 levels down" => Some("menu.choice.2_levels_down"),
        "auto" => Some("menu.choice.auto"),
        _ => None,
    };
    key.map_or_else(|| text.to_owned(), |k| larp_core::i18n::text(k).to_owned())
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    match target {
        Target::Reflex => larp_gpu::reflex::status(),
        Target::FrameGeneration => larp_gpu::dlssfg::status(),
        Target::Upscaler | Target::UpscalerScale => larp_gpu::dlss::status(),
        Target::Sharpening => larp_gpu::sharpen::status(),
        Target::Exposure => larp_gpu::planes::exposure_status(),
        Target::HudPlacement | Target::HudScale => String::new(),
        Target::FrameGenerator => larp_gpu::dlssfg::status(),
        Target::TextureDetail => larp_gpu::cardmem::texture_drop_status(),
        Target::NvapiCvv => larp_gpu::nvapi::status(),
        Target::GyroAim => crate::gyro::status(),
        Target::GyroFreeAim => crate::gyro::free_aim_status(),
        Target::GyroSensitivity
        | Target::Language
        | Target::FirstPerson
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

pub use extra::{set_by_menu, shader_heap_is};

/// The menu's own file beside the settings file (`menu::menu_file`).
fn menu_path(settings: &Path) -> PathBuf {
    settings.with_file_name("menu_style.ini")
}

/// A settings file's text, decoded as `controls.ini` is
/// (`mouse::decode_controls`): UTF-16 by its byte order mark, else UTF-8
/// with any byte that is not (a code page's accented letter in a comment)
/// replaced, and without a leading byte order mark. Read as strict UTF-8,
/// such a file was refused whole: none of its values was used, and the
/// menu's next change wrote it anew from what it had, nothing.
fn read_text(path: &Path) -> std::io::Result<String> {
    let text = crate::modules::gameinput::mouse::decode_controls(&std::fs::read(path)?);
    Ok(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// The menu's own file as key and value.
fn menu_values(settings: &Path) -> std::collections::BTreeMap<String, String> {
    let text = read_text(&menu_path(settings)).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

/// A value of the menu's own file beside `settings`.
pub fn menu_value(settings: &Path, key: &str) -> Option<String> {
    menu_values(settings).remove(key)
}

/// The settings file's keys that are the layer's own and no option of the
/// menu: `larp run` reads them before the title starts ([`layer_value`]).
pub const LAYER_KEYS: &[&str] = &["pipeline_cache_dir", "keep_graphics_pipelines"];

/// The value of one of the layer's own keys ([`LAYER_KEYS`]) in the
/// settings file at `settings`, as written (its last line); none without
/// the file or the key.
pub fn layer_value(settings: &Path, key: &str) -> Option<String> {
    let text = read_text(settings).ok()?;
    // A value with a replaced byte (a folder named in a code page) names
    // no folder that is there: as if the key were not written.
    let value = layer_value_in(&text, key)?;
    if value.contains('\u{FFFD}') {
        tracing::warn!(
            "settings: {} `{key}` has a byte that is not text in UTF-8 or UTF-16, so it is not used",
            settings.display()
        );
        return None;
    }
    Some(value)
}

fn layer_value_in(text: &str, key: &str) -> Option<String> {
    let file = file::File::parse(text);
    let mut value = None;
    for e in file.entries() {
        if e.key == key {
            value = Some(e.value.to_owned());
        }
    }
    value
}

#[cfg(test)]
mod layer_tests {
    use super::{LAYER_KEYS, SETTINGS, file, layer_value, layer_value_in, menu_value};

    #[test]
    fn a_layer_key_is_read_as_written_whatever_its_section() {
        let text = "[picture]\nresolution = default\n\n[layer]\npipeline_cache_dir = D:\\larp cache\\pipelines ; mine\n";
        assert_eq!(layer_value_in(text, "pipeline_cache_dir").as_deref(), Some(r"D:\larp cache\pipelines"));
    }

    #[test]
    fn the_last_line_of_a_layer_key_counts_and_a_missing_key_is_none() {
        let text = "pipeline_cache_dir = D:\\a\npipeline_cache_dir = default\n";
        assert_eq!(layer_value_in(text, "pipeline_cache_dir").as_deref(), Some("default"));
        assert_eq!(layer_value_in("[picture]\n", "pipeline_cache_dir"), None);
    }

    /// A settings file saved as UTF-16 (PowerShell 5's `>` and `Out-File`,
    /// Notepad's "Unicode") or with one code-page byte (an accented comment
    /// saved as ANSI) is read, as `controls.ini` is; a value with a byte
    /// that is not UTF-8 is taken as not written.
    #[test]
    fn a_settings_file_that_is_not_utf8_is_read() {
        let dir = std::env::temp_dir().join(format!("larp-settings-text-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let settings = dir.join("settings.ini");
        let utf16 = |text: &str| {
            let mut bytes = vec![0xFF, 0xFE];
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            bytes
        };

        let text = "keep_graphics_pipelines = 0\r\npipeline_cache_dir = D:\\cache\r\n";
        std::fs::write(&settings, utf16(text)).unwrap();
        let from_utf16 = (
            layer_value(&settings, "keep_graphics_pipelines"),
            layer_value(&settings, "pipeline_cache_dir"),
        );

        std::fs::write(&settings, b"; r\xE9glages\npipeline_cache_dir = D:\\cache\n").unwrap();
        let beside_a_code_page_comment = layer_value(&settings, "pipeline_cache_dir");

        std::fs::write(&settings, b"pipeline_cache_dir = D:\\cach\xE9\n").unwrap();
        let a_code_page_path = layer_value(&settings, "pipeline_cache_dir");

        std::fs::write(dir.join("menu_style.ini"), utf16("console = series-s\n")).unwrap();
        let menu = menu_value(&settings, "console");

        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(from_utf16, (Some("0".to_owned()), Some(r"D:\cache".to_owned())));
        assert_eq!(beside_a_code_page_comment.as_deref(), Some(r"D:\cache"));
        assert_eq!(a_code_page_path, None);
        assert_eq!(menu.as_deref(), Some("series-s"));
    }

    #[test]
    fn layer_keys_are_no_menu_options_and_the_default_file_has_each() {
        let text = file::default_text();
        for key in LAYER_KEYS {
            assert!(SETTINGS.iter().all(|s| s.key != *key), "{key} is also an option");
            assert_eq!(layer_value_in(&text, key).as_deref(), Some("default"), "{key}");
        }
    }
}

/// The console chosen in the settings menu for the next start: true for
/// Series S, false for Series X, none if not chosen.
pub fn chosen_console(settings: &Path) -> Option<bool> {
    match menu_value(settings, "console")?.as_str() {
        "series-s" => Some(true),
        "series-x" => Some(false),
        _ => None,
    }
}

static CONSOLE_FROM_COMMAND_LINE: AtomicBool = AtomicBool::new(false);

/// Whether the command line chose the console (the menu's choice is then
/// not used).
pub fn console_from_command_line(given: bool) {
    CONSOLE_FROM_COMMAND_LINE.store(given, Ordering::Relaxed);
}

/// Writes the file's text, through a new file put in its place.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("ini.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs.
/// Returns the explicitly requested output resolution `(width, height)` from
/// `LARP_RESOLUTION` or `settings.ini`, or `None` when left at default.
pub fn requested_resolution() -> Option<(u32, u32)> {
    let guard = state();
    let s = guard.as_ref()?;
    for o in &s.opts {
        if matches!(o.def.target, Target::OutputSize { .. }) {
            let val = o
                .env
                .as_ref()
                .map(|(_, v)| *v)
                .or_else(|| o.running.map(|i| o.def.choices[i].value));
            if let Some(v) = val {
                return Some(size_of(v));
            }
        }
    }
    None
}

pub fn load(path: PathBuf) {
    let text = match read_text(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = file::default_text();
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    // Read lossily: a menu change saves the file as UTF-8, and such a byte
    // stays U+FFFD from then on, so say where it is while it can be fixed.
    for (i, line) in text.lines().enumerate() {
        if line.contains('\u{FFFD}') {
            tracing::warn!(
                "settings: {} line {}: a byte that is not text in UTF-8 or UTF-16, read as U+FFFD (a change in the menu saves it that way)",
                path.display(),
                i + 1
            );
        }
    }
    let file = file::File::parse(&text);
    let mut opts: Vec<Opt> = SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: env(def),
        })
        .collect();
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    for e in file.entries() {
        // Read by `larp run` before the title starts.
        if LAYER_KEYS.contains(&e.key) {
            continue;
        }
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    for o in &mut opts {
        o.running = o.wanted;
        if o.def.target != Target::Language || o.written().is_some() {
            ours(o.def.target, o.written());
        }
    }
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, o.def.env.unwrap_or_default()))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.len(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts.iter().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        if let Some(value) = o.written() {
            let (width, height) = size_of(value);
            larp_gpu::set_present_size(width, height);
        }
        let given = match (&o.env, o.running) {
            (Some((_, v)), _) => format!("{} from {}", o.number(*v), o.def.env.unwrap_or_default()),
            (None, Some(i)) => format!("{} from {}", o.def.choices[i].text, path.display()),
            (None, None) => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    let targeting = load_targeting(&path);
    TARGETING_OVERRIDE_LIVE.store(targeting.applied || targeting.pending, Ordering::Release);
    *state() = Some(State {
        path,
        file,
        opts,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
        targeting,
    });
    larp_gpu::on_alt_enter(alt_enter_switched);
    #[cfg(windows)]
    {
        larp_gpu::on_presenter_message(Some(
            crate::modules::gameinput::mouse::handle_window_message,
        ));
    }
}

/// Alt+Enter switched the window, on the window's thread (`larp_gpu::on_alt_enter`).
fn alt_enter_switched(borderless: bool) {
    if let Some(s) = state().as_mut() {
        extra::alt_enter_switched(s, borderless);
    }
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        larp_gpu::on_report(count::report);
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use larp_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize { width_at, height_at } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
            Target::UpscalerScale
            | Target::Reflex
            | Target::Upscaler
            | Target::Sharpening
            | Target::HudPlacement
            | Target::HudScale
            | Target::Exposure
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::NvapiCvv
            | Target::FirstPerson
            | Target::GyroAim
            | Target::GyroSensitivity
            | Target::GyroFreeAim
            | Target::Language => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize { width_at, height_at } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
                // When rendering below 4K (e.g. 2560x1440 or 1920x1080 on Series X), enable
                // the title's legacy 4K UI layout flag (+0x638) and size (+0x63C/+0x640) so
                // HUD/menus scale properly and match the patched UI memory pool (Issues #7, #14).
                if (w, h) != (3840, 2160) {
                    write(block, 0x638, Kind::Bool, 1.0);
                    let active = if larp_gpu::hud_layout::virtual_hud() {
                        larp_gpu::hud_layout::active_virtual_size()
                    } else {
                        None
                    };
                    let legacy = legacy_ui_size(active);
                    write(block, 0x63C, Kind::U32, f64::from(legacy.0));
                    write(block, 0x640, Kind::U32, f64::from(legacy.1));
                }
            }
            Target::UpscalerScale
            | Target::Reflex
            | Target::Upscaler
            | Target::Sharpening
            | Target::HudPlacement
            | Target::HudScale
            | Target::Exposure
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::NvapiCvv
            | Target::FirstPerson
            | Target::GyroAim
            | Target::GyroSensitivity
            | Target::GyroFreeAim
            | Target::Language => {}
        }
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    let mut ours = Vec::new();
    for o in &mut s.opts {
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        match o.written() {
            None => o.title = Some(was),
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("LARP_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (LARP_FRAME_RATE)"
                    );
                }
            }
        }
    }
    // Enforce or clear the Free Aim targeting override in the profile block
    // (`+0x248` mode, `+0x24C` aim-assist strength, `+0x254` soft-lock assist).
    let free_aim_active = crate::gyro::free_aim_override_active();
    // SAFETY: `block` is a writable `BLOCK_SIZE`-byte title settings block.
    let block_slice = unsafe { std::slice::from_raw_parts_mut(block, BLOCK_SIZE) };
    let changed = apply_targeting_on_apply(block_slice, &mut s.targeting, free_aim_active);
    sync_restore_file_bg(&s.path, &mut s.targeting);
    TARGETING_OVERRIDE_LIVE.store(s.targeting.applied || s.targeting.pending, Ordering::Release);
    if changed && first {
        ours.push(if free_aim_active {
            "targeting free_aim (gyro_free_aim)".to_owned()
        } else {
            "targeting restored (gyro_free_aim)".to_owned()
        });
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
    }
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`larp_game::settings::When::Reset`).
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    #[cfg(feature = "diagnostics")]
    count::asked();
    // Refresh the shared gyro aiming predicate every frame whenever gyro is
    // enabled or a Free Aim restore is still live/pending, so pause, menu,
    // map, radial wheel, non-aiming, or unsupported-camera transitions (where
    // `look_pull` stops running) immediately clear aiming and restore the
    // player's targeting.
    if crate::gyro::enabled() || TARGETING_OVERRIDE_LIVE.load(Ordering::Acquire) {
        crate::mousehook::refresh_gyro_aim_state();
    }
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Taken now with SeqCst before anything is read: a request made while this
    // runs (a gyro pad coming or going, from the SDL thread) cannot be lost.
    QUEUED.swap(false, Ordering::SeqCst);
    // Stack-allocated and 16-byte aligned as the title's own blocks; a copy
    // the title only reads.
    let mut copy = [0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
        }
    }
    let menu_changed = !given.is_empty();
    let free_aim_active = crate::gyro::free_aim_override_active();
    // SAFETY: `block` is our writable `BLOCK_SIZE`-byte copy.
    let block_slice = unsafe { std::slice::from_raw_parts_mut(block, BLOCK_SIZE) };
    let targeting_changed = apply_targeting_on_ask(block_slice, &mut s.targeting, free_aim_active);
    sync_restore_file_bg(&s.path, &mut s.targeting);
    TARGETING_OVERRIDE_LIVE.store(s.targeting.applied || s.targeting.pending, Ordering::Release);
    drop(guard);
    if !menu_changed && !targeting_changed {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    let accepted = changed & 1 != 0;
    #[cfg(feature = "diagnostics")]
    count::given(accepted);
    // If a restore submission was rejected by `SettingsManager::set` (e.g.
    // because the title's live block already matched the player's saved values),
    // clear `pending` so the restore file and live flag do not stay stuck.
    if !accepted && targeting_changed && !free_aim_active {
        // SAFETY: `manager + m.current_at` is the title's live `BLOCK_SIZE`-byte block.
        let live_slice =
            unsafe { std::slice::from_raw_parts((manager + m.current_at) as *const u8, BLOCK_SIZE) };
        if let Some(current) = read_targeting(live_slice)
            && let Some(s) = state().as_mut()
            && !s.targeting.applied
            && s.targeting.saved == Some(current)
        {
            s.targeting.pending = false;
            sync_restore_file_bg(&s.path, &mut s.targeting);
            TARGETING_OVERRIDE_LIVE.store(false, Ordering::Release);
        }
    }
    if menu_changed {
        if targeting_changed {
            given.push(if free_aim_active {
                "targeting=free_aim".to_owned()
            } else {
                "targeting=title".to_owned()
            });
        }
        println!(
            "settings       given at once to the title's settings manager ({}): {}{}",
            thread(),
            given.join(", "),
            if accepted { "" } else { "; it took no change" }
        );
    } else if tracing::enabled!(tracing::Level::DEBUG) {
        let target = if free_aim_active {
            "targeting=free_aim"
        } else {
            "targeting=title"
        };
        tracing::debug!(
            thread = %thread(),
            given = target,
            accepted,
            "settings: updated gyro Free Aim targeting override"
        );
    }
}

/// Resolves the legacy UI surface size (`+0x63C/+0x640`) for sub-4K outputs.
/// Only uses a virtual HUD layout when `ultrawide_output` actually installed one;
/// standard sub-4K Series X/S outputs (`2560x1440`, `1920x1080`, `1664x936`, `1280x720`)
/// use `(3840, 2160)` to match the patched UI memory pool.
fn legacy_ui_size(active_virtual: Option<(u32, u32)>) -> (u32, u32) {
    active_virtual.unwrap_or((3840, 2160))
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use larp_game::settings::{BLOCK_SIZE, SETTINGS, Setting, Target, size_of};

    use super::*;

    #[test]
    fn output_size_parses_exact_and_shorthand_presets() {
        let res = SETTINGS
            .iter()
            .find(|s| matches!(s.target, Target::OutputSize { .. }))
            .expect("resolution setting exists");
        let parsed_dims = |raw: &str| {
            parse(res, raw)
                .flatten()
                .map(|idx| size_of(res.choices[idx].value))
        };
        assert_eq!(parsed_dims("2560x1440"), Some((2560, 1440)));
        assert_eq!(parsed_dims("1440p"), Some((2560, 1440)));
        assert_eq!(parsed_dims("1080P"), Some((1920, 1080)));
        assert_eq!(parsed_dims("936p"), Some((1664, 936)));
        assert_eq!(parsed_dims("720p"), Some((1280, 720)));
        assert_eq!(parsed_dims("4k"), Some((3840, 2160)));
        assert_eq!(parsed_dims("2160p"), Some((3840, 2160)));
        assert_eq!(parse(res, "default"), Some(None));
        assert_eq!(parse(res, "800x600"), None);
    }

    #[test]
    fn legacy_ui_size_only_uses_active_virtual_hud() {
        assert_eq!(legacy_ui_size(None), (3840, 2160));
        assert_eq!(legacy_ui_size(Some((5160, 2160))), (5160, 2160));
    }

    /// The title's first [`applying`] of a block holding its own `taa`:
    /// with `taa` at default the block keeps the title's value (nothing of
    /// ours goes in); an explicit 0, 1 or 2 is written over it. Either way
    /// the title's value is read first. The only test of this module that
    /// sets [`super::STATE`].
    #[test]
    fn taa_at_default_leaves_the_titles_value_untouched() {
        let taa = SETTINGS
            .iter()
            .find(|s| s.key == "taa")
            .expect("setting exists");
        let values: Vec<f64> = taa.choices.iter().map(|c| c.value).collect();
        assert_eq!(values, [0.0, 1.0, 2.0]);
        // Non-zero title value (`1` or `2` depending on profile).
        const TITLE: f64 = 2.0;
        // With `taa` at `pick`: the block's `taa` after the apply, and the
        // title's value as read.
        let apply = |pick: Pick| {
            *state() = Some(State {
                path: PathBuf::new(),
                file: file::File::parse(""),
                opts: vec![Opt {
                    def: taa,
                    wanted: pick,
                    running: pick,
                    queued: None,
                    title: None,
                    env: None,
                }],
                menu: menu::Menu::default(),
                manager: None,
                live: false,
                applied: false,
                targeting: Default::default(),
            });
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            let block = copy.as_mut_ptr().cast::<u8>();
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            let after = unsafe {
                put(block, taa.target, TITLE);
                applying(block);
                get(block, taa.target)
            };
            let title = state().take().and_then(|s| s.opts[0].title);
            (after, title)
        };
        assert_eq!(apply(None), (Some(TITLE), Some(TITLE)));
        for (i, c) in taa.choices.iter().enumerate() {
            assert_eq!(apply(Some(i)), (Some(c.value), Some(TITLE)), "taa {}", c.text);
        }
    }

    /// `upscaler_mode` read from a variable of its own, so no other test
    /// or the user's environment can race it.
    fn scale_from_env(value: &str) -> Option<(String, f64)> {
        const VAR: &str = "LARP_TEST_663_UPSCALER_SCALE";
        let def = SETTINGS
            .iter()
            .find(|s| s.target == Target::UpscalerScale)
            .unwrap();
        let s = Setting {
            env: Some(VAR),
            ..*def
        };
        // SAFETY: only this test reads or writes this variable.
        unsafe { std::env::set_var(VAR, value) };
        let got = env(&s);
        // SAFETY: as above.
        unsafe { std::env::remove_var(VAR) };
        got
    }

    #[test]
    fn upscaler_scale_env_takes_the_choice_names() {
        assert_eq!(
            scale_from_env("quality"),
            Some(("quality".to_owned(), 2.0 / 3.0))
        );
        assert_eq!(
            scale_from_env(" Ultra Performance "),
            Some(("Ultra Performance".to_owned(), 1.0 / 3.0))
        );
        assert_eq!(scale_from_env("NATIVE"), Some(("NATIVE".to_owned(), 1.0)));
        // A number still works, in range only.
        assert_eq!(scale_from_env("0.75"), Some(("0.75".to_owned(), 0.75)));
        assert_eq!(scale_from_env("0.2"), None);
        assert_eq!(scale_from_env("junk"), None);
    }

    fn make_block(mode: u32, strength: u32, soft_lock: u8) -> Vec<u8> {
        let mut block = vec![0u8; BLOCK_SIZE];
        write_targeting(
            &mut block,
            TargetingValues {
                mode,
                strength,
                soft_lock,
            },
        );
        block
    }

    const PARTIAL: TargetingValues = TargetingValues { mode: 1, strength: 4, soft_lock: 1 };
    const FULL: TargetingValues = TargetingValues { mode: 0, strength: 2, soft_lock: 0 };

    #[test]
    fn targeting_override_saves_forces_free_aim_and_restores_title_values() {
        let mut block = make_block(1, 4, 1);
        let mut t = Targeting::default();

        // Gyro off: the block is the player's and is left alone.
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        assert_eq!((t.saved, t.applied), (Some(PARTIAL), false));

        // Gyro on live (F10): `asking` submits Free Aim; `applying` then agrees.
        assert!(apply_targeting_on_ask(&mut block, &mut t, true));
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert!(!apply_targeting_on_apply(&mut block, &mut t, true));
        assert!(!apply_targeting_on_ask(&mut block, &mut t, true));
        assert_eq!(t.saved, Some(PARTIAL));

        // The player picks another mode in the pause menu while forced: it is
        // what gets restored, and Free Aim is forced again.
        write_targeting(&mut block, FULL);
        assert!(apply_targeting_on_apply(&mut block, &mut t, true));
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert_eq!(t.saved, Some(FULL));

        // Gyro off: the player's values are submitted; pending until an apply
        // shows them taken, then done.
        assert!(apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(FULL));
        assert!(!t.applied && t.pending);
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        assert!(!t.pending);
    }

    #[test]
    fn a_restore_the_title_did_not_take_is_not_recorded_as_the_players_own() {
        // Forced, then gyro off: `asking` submits the player's values...
        let mut t = Targeting { saved: Some(PARTIAL), applied: true, ..Default::default() };
        let mut submitted = make_block(2, 0, 0);
        assert!(apply_targeting_on_ask(&mut submitted, &mut t, false));
        assert!(t.pending);
        // ...but the title applies a block still holding Free Aim (the set took
        // no change, or the game is closing). The apply restores theirs rather
        // than taking Free Aim for the player's own.
        let mut applied = make_block(2, 0, 0);
        assert!(apply_targeting_on_apply(&mut applied, &mut t, false));
        assert_eq!(read_targeting(&applied), Some(PARTIAL));
        assert_eq!(t.saved, Some(PARTIAL));
        assert!(!t.pending);
    }

    #[test]
    fn the_restore_file_follows_the_override_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("larp-targeting-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.ini");
        let file = restore_path(&settings);
        let _ = std::fs::remove_file(&file);

        // No file: nothing pending.
        let mut t = load_targeting(&settings);
        assert!(t.saved.is_none() && !t.pending);

        // Override applied: the player's values are on disk.
        let mut block = make_block(1, 4, 1);
        assert!(apply_targeting_on_apply(&mut block, &mut t, true));
        sync_restore_file(&settings, &mut t);
        assert_eq!(std::fs::read_to_string(&file).ok().and_then(|s| parse_restore(&s)), Some(PARTIAL));

        // "Restart" with the block saved holding Free Aim: the file brings theirs back.
        let mut t = load_targeting(&settings);
        assert!(t.pending && t.saved == Some(PARTIAL));
        let mut block = make_block(2, 0, 0);
        assert!(apply_targeting_on_apply(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));
        sync_restore_file(&settings, &mut t);
        assert!(!file.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn free_aim_is_never_taken_for_the_players_own_after_a_restart() {
        // The previous run ended (or crashed) with the override applied and the
        // title saved Free Aim into its profile; the restore file kept theirs.
        let restored = parse_restore(&restore_text(PARTIAL));
        assert_eq!(restored, Some(PARTIAL));

        // Gyro now off: the first apply puts the player's values back.
        let mut block = make_block(2, 0, 0);
        let mut t = Targeting { saved: restored, pending: true, ..Default::default() };
        assert!(apply_targeting_on_apply(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));
        assert!(!t.pending && !t.applied);

        // Gyro still on: Free Aim stays, but the original is still theirs.
        let mut block = make_block(2, 0, 0);
        let mut t = Targeting { saved: restored, pending: true, ..Default::default() };
        assert!(!apply_targeting_on_apply(&mut block, &mut t, true));
        assert_eq!(t.saved, Some(PARTIAL));
        assert!(apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));

        // Same through `asking` first.
        let mut block = make_block(2, 0, 0);
        let mut t = Targeting { saved: restored, pending: true, ..Default::default() };
        assert!(apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));

        // No restore file and the block holds Free Aim: that is the player's own.
        let mut block = make_block(2, 0, 0);
        let mut t = Targeting::default();
        assert!(!apply_targeting_on_apply(&mut block, &mut t, true));
        assert_eq!(t.saved, Some(FREE_AIM_VALUES));
    }

    #[test]
    fn restore_file_round_trips_and_rejects_junk() {
        for v in [PARTIAL, FULL, FREE_AIM_VALUES] {
            assert_eq!(parse_restore(&restore_text(v)), Some(v));
        }
        for junk in ["", "1 4", "1 4 1 9", "3 0 0", "1 5 0", "1 4 2", "a b c"] {
            assert_eq!(parse_restore(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn targeting_override_boot_enabled_and_short_buffer_safety() {
        // Boot with gyro already on and no restore file: the block is the player's.
        let mut block = make_block(0, 4, 1);
        let mut t = Targeting::default();
        assert!(apply_targeting_on_apply(&mut block, &mut t, true));
        assert!(t.applied);
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert_eq!(t.saved, Some(TargetingValues { mode: 0, strength: 4, soft_lock: 1 }));

        // A short buffer is left alone, without panicking.
        let mut short = vec![0u8; 0x100];
        let mut t2 = Targeting::default();
        assert!(!apply_targeting_on_apply(&mut short, &mut t2, true));
        assert!(!apply_targeting_on_ask(&mut short, &mut t2, true));
    }

    #[test]
    fn gyro_settings_parse_and_ini_round_trip() {
        let find = |key: &str| {
            SETTINGS
                .iter()
                .find(|s| s.key == key)
                .unwrap_or_else(|| panic!("missing setting {key}"))
        };
        let gyro_aim = find("gyro_aim");
        let gyro_sens = find("gyro_sensitivity");
        let gyro_free = find("gyro_free_aim");

        assert_eq!(parse(gyro_aim, "default"), Some(None));
        assert_eq!(parse(gyro_aim, "on"), Some(Some(1)));
        assert_eq!(parse(gyro_aim, "off"), Some(Some(0)));
        assert_eq!(parse(gyro_aim, "1"), Some(Some(1)));
        assert_eq!(parse(gyro_aim, "invalid"), None);

        assert_eq!(parse(gyro_sens, "2.0"), Some(Some(5)));
        assert_eq!(parse(gyro_sens, "0.5"), Some(Some(0)));
        assert_eq!(parse(gyro_sens, "5.0"), Some(Some(9)));
        assert_eq!(parse(gyro_sens, "default"), Some(None));
        assert_eq!(parse(gyro_sens, "99.0"), None);

        assert_eq!(parse(gyro_free, "off"), Some(Some(0)));
        assert_eq!(parse(gyro_free, "on"), Some(Some(1)));
        assert_eq!(parse(gyro_free, "default"), Some(None));

        // Round-trip through settings.ini File parser and writer.
        let mut f = file::File::parse(&file::default_text());
        f.set("gyro_aim", "on", gyro_aim.page);
        f.set("gyro_sensitivity", "2.5", gyro_sens.page);
        f.set("gyro_free_aim", "off", gyro_free.page);
        let serialized = f.text();
        let reparsed = file::File::parse(&serialized);
        let mut map = std::collections::HashMap::new();
        for e in reparsed.entries() {
            map.insert(e.key, e.value);
        }
        assert_eq!(map.get("gyro_aim").copied(), Some("on"));
        assert_eq!(map.get("gyro_sensitivity").copied(), Some("2.5"));
        assert_eq!(map.get("gyro_free_aim").copied(), Some("off"));
    }

    #[test]
    fn targeting_override_restores_across_non_aiming_vehicle_and_menu_transitions() {
        let dir = std::env::temp_dir().join(format!(
            "larp-targeting-transitions-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.ini");
        let file = restore_path(&settings);
        let _ = std::fs::remove_file(&file);

        let mut block = make_block(1, 4, 1);
        let mut t = load_targeting(&settings);

        // 1. On foot idle (predicate false): player keeps Partial Assist; no restore file.
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        assert!(!apply_targeting_on_ask(&mut block, &mut t, false));
        sync_restore_file(&settings, &mut t);
        assert_eq!(read_targeting(&block), Some(PARTIAL));
        assert!(!file.exists());

        // 2. Begin on-foot ADS (predicate true): Free Aim forced, restore file created.
        assert!(apply_targeting_on_ask(&mut block, &mut t, true));
        sync_restore_file(&settings, &mut t);
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert!(!apply_targeting_on_apply(&mut block, &mut t, true));
        assert!(file.exists());

        // 3. Release ADS -> non-aiming (predicate false): immediately restores Partial Assist.
        assert!(apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        sync_restore_file(&settings, &mut t);
        assert!(!file.exists());

        // 4. Driving idle in vehicle (predicate false): Partial Assist untouched.
        assert!(!apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));

        // 5. Vehicle drive-by aiming (predicate true): Free Aim forced while aiming.
        assert!(apply_targeting_on_ask(&mut block, &mut t, true));
        sync_restore_file(&settings, &mut t);
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert!(!apply_targeting_on_apply(&mut block, &mut t, true));
        assert!(file.exists());

        // 6. Pause menu / unsupported vehicle camera (predicate false): immediately
        //    restores Partial Assist and clears the restore file once applied.
        assert!(apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(PARTIAL));
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        sync_restore_file(&settings, &mut t);
        assert!(!file.exists());

        // 7. Player changes targeting to Full Assist in the pause menu while not aiming:
        //    next aim cycle captures Full Assist and restores Full Assist afterwards.
        write_targeting(&mut block, FULL);
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        assert!(apply_targeting_on_ask(&mut block, &mut t, true));
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert!(apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(FULL));
        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        sync_restore_file(&settings, &mut t);
        assert!(!file.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_free_aim_never_marks_applied_or_creates_restore_file() {
        let dir = std::env::temp_dir().join(format!(
            "larp-targeting-native-free-aim-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.ini");
        let file = restore_path(&settings);
        let _ = std::fs::remove_file(&file);

        let mut block = make_block(2, 0, 0);
        let mut t = load_targeting(&settings);

        assert!(!apply_targeting_on_apply(&mut block, &mut t, false));
        assert!(!apply_targeting_on_ask(&mut block, &mut t, true));
        assert!(!t.applied && !t.pending);
        assert_eq!(t.saved, Some(FREE_AIM_VALUES));
        sync_restore_file(&settings, &mut t);
        assert!(!file.exists());

        assert!(!apply_targeting_on_apply(&mut block, &mut t, true));
        assert!(!t.applied && !t.pending);
        sync_restore_file(&settings, &mut t);
        assert!(!file.exists());

        assert!(!apply_targeting_on_ask(&mut block, &mut t, false));
        assert_eq!(read_targeting(&block), Some(FREE_AIM_VALUES));
        assert!(!file.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
