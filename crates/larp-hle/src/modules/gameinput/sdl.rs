//! Host pads through SDL3's gamepad API: XInput's pads, and those XInput
//! does not see, the DualShock 4 and the DualSense over USB and Bluetooth.
//! `SDL3.dll` is loaded at run time from the folder `LARP_SDL_PATH` names,
//! else from beside the executable; without it, or when SDL's gamepads do
//! not start, the pads come from XInput (`super::host`). The keyboard is
//! read as with XInput (`host::keys`).
//!
//! One thread owns SDL. It starts it, then every [`TICK`] updates the pads,
//! opens those that came and closes those that went, writes each slot's
//! state into a snapshot, and applies the motor speeds the title asked for.
//! [`Sdl::pad`] reads the snapshot and never calls SDL. Pads take the lowest
//! free slot in the order SDL lists them (the order they connected); a slot
//! is free again when its pad goes. A pad beyond the slots gets one when
//! one is free.
//!
//! SDL has no packet number: the thread counts the changes of each pad's
//! state it sees, and that count stands in for XInput's in the counters and
//! the edge lines ([`super::Packets`]): it rises by more than one between
//! two polls when the pad changed more than once between them.
//!
//! SDL's video subsystem is not started, so SDL makes no window to show;
//! its joystick code makes message-only windows, which no enumeration of
//! windows lists.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use super::{
    A, B, DOWN, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, Packets, PadState, RIGHT,
    RIGHT_SHOULDER, RIGHT_STICK, Rumbler, Source, UP, VIEW, X, Y, host, lock, xbox_triggers,
};

/// The thread's period. XInput is read at each poll (`super::POLL`, 8 ms);
/// a snapshot is at most this much older than SDL's state when a poll
/// reads it.
const TICK: Duration = Duration::from_millis(1);
const SDL_GAMEPAD_TYPE_XBOXONE: c_int = 3;
/// How long the hub's start waits for SDL to start before it gives up on it.
const START_WAIT: Duration = Duration::from_secs(10);
/// SDL runs a rumble for a duration; the title, as XInput, sets a speed
/// that holds until the next. A speed is sent for this long and sent again
/// after [`RUMBLE_RESEND`] (SDL then only moves its end), so it holds until
/// the title changes it, and ends by itself should this thread stop.
const RUMBLE_HOLD_MS: u32 = 2000;
const RUMBLE_RESEND: Duration = Duration::from_secs(1);
// Keep SDL's rumble timeout short in case an explicit stop fails.
const TRIGGER_RUMBLE_HOLD_MS: u32 = 250;
const TRIGGER_RUMBLE_RESEND: Duration = Duration::from_millis(125);
const TRIGGER_RUMBLE_RETRY: Duration = Duration::from_millis(16);
/// A trigger at least this far down (of 32767) counts as down in the edge
/// lines: half way, as XInput's 128 of 255.
const TRIGGER_DOWN: i16 = 16384;

const SDL_INIT_GAMEPAD: u32 = 0x2000;

/// `SDL_GamepadButton` by position (south: Xbox A, PlayStation cross), and
/// our bit for it. Touchpad click (20) maps to `VIEW` alongside Back (4),
/// matching native PlayStation HID (`super::playstation`). Not given to the
/// title: guide, paddles, misc.
const BUTTONS: [(c_int, u32); 15] = [
    (0, A), // south
    (1, B), // east
    (2, X), // west
    (3, Y), // north
    (4, VIEW),
    (6, MENU), // start
    (7, LEFT_STICK),
    (8, RIGHT_STICK),
    (9, LEFT_SHOULDER),
    (10, RIGHT_SHOULDER),
    (11, UP),
    (12, DOWN),
    (13, LEFT),
    (14, RIGHT),
    (20, VIEW), // touchpad click
];
/// `SDL_GamepadAxis`: left x and y, right x and y, left and right trigger.
const AXES: usize = 6;

/// SDL's hints for a process that is not SDL's app, set before it starts
/// (`SDL_hints.h`).
const HINTS: [(&CStr, &CStr); 3] = [
    // SDL would set the system timer to 1 ms for the process: the title's
    // timing would then differ with SDL3.dll there or not.
    (c"SDL_TIMER_RESOLUTION", c"0"),
    // SDL would turn SIGINT and SIGTERM into a quit event nobody here reads
    // (documented for POSIX; set wherever).
    (c"SDL_NO_SIGNAL_HANDLERS", c"1"),
    // The pads are read whatever window has focus, as XInput reads them;
    // focus is the layer's to judge (the keyboard's).
    (c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"),
];

type Gamepad = *mut c_void;
type Export = unsafe extern "system" fn() -> isize;

/// The SDL functions used, with their signatures from SDL 3.4's headers.
macro_rules! api {
    ($($field:ident: $name:literal => $ty:ty,)*) => {
        struct Api {
            $($field: $ty,)*
        }

        impl Api {
            fn bind(find: impl Fn(&CStr) -> Result<Export, String>) -> Result<Api, String> {
                Ok(Api {
                    $($field: {
                        let f = find($name)?;
                        // SAFETY: SDL's export of that name, of that signature.
                        unsafe { std::mem::transmute::<Export, $ty>(f) }
                    },)*
                })
            }
        }
    };
}

api! {
    get_version: c"SDL_GetVersion" => unsafe extern "C" fn() -> c_int,
    set_main_ready: c"SDL_SetMainReady" => unsafe extern "C" fn(),
    set_hint: c"SDL_SetHint" => unsafe extern "C" fn(*const c_char, *const c_char) -> bool,
    init: c"SDL_Init" => unsafe extern "C" fn(u32) -> bool,
    quit: c"SDL_Quit" => unsafe extern "C" fn(),
    get_error: c"SDL_GetError" => unsafe extern "C" fn() -> *const c_char,
    free: c"SDL_free" => unsafe extern "C" fn(*mut c_void),
    set_joystick_events_enabled: c"SDL_SetJoystickEventsEnabled" => unsafe extern "C" fn(bool),
    set_gamepad_events_enabled: c"SDL_SetGamepadEventsEnabled" => unsafe extern "C" fn(bool),
    update_gamepads: c"SDL_UpdateGamepads" => unsafe extern "C" fn(),
    get_gamepads: c"SDL_GetGamepads" => unsafe extern "C" fn(*mut c_int) -> *mut u32,
    open_gamepad: c"SDL_OpenGamepad" => unsafe extern "C" fn(u32) -> Gamepad,
    close_gamepad: c"SDL_CloseGamepad" => unsafe extern "C" fn(Gamepad),
    gamepad_connected: c"SDL_GamepadConnected" => unsafe extern "C" fn(Gamepad) -> bool,
    get_gamepad_name: c"SDL_GetGamepadName" => unsafe extern "C" fn(Gamepad) -> *const c_char,
    get_real_gamepad_type: c"SDL_GetRealGamepadType" => unsafe extern "C" fn(Gamepad) -> c_int,
    get_gamepad_button: c"SDL_GetGamepadButton" => unsafe extern "C" fn(Gamepad, c_int) -> bool,
    get_gamepad_axis: c"SDL_GetGamepadAxis" => unsafe extern "C" fn(Gamepad, c_int) -> i16,
    rumble_gamepad: c"SDL_RumbleGamepad" => unsafe extern "C" fn(Gamepad, u16, u16, u32) -> bool,
    get_gamepad_properties: c"SDL_GetGamepadProperties" => unsafe extern "C" fn(Gamepad) -> u32,
    get_boolean_property: c"SDL_GetBooleanProperty" => unsafe extern "C" fn(u32, *const c_char, bool) -> bool,
    rumble_gamepad_triggers: c"SDL_RumbleGamepadTriggers" => unsafe extern "C" fn(Gamepad, u16, u16, u32) -> bool,
}

impl Api {
    /// `SDL3.dll` from `LARP_SDL_PATH`'s folder or the executable's, and its
    /// path.
    fn load() -> Result<(Api, PathBuf), String> {
        let folder = match std::env::var_os("LARP_SDL_PATH").filter(|p| !p.is_empty()) {
            Some(folder) => PathBuf::from(folder),
            None => std::env::current_exe()
                .map_err(|e| format!("no SDL3.dll: the executable's folder is not known ({e})"))?
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default(),
        };
        let path = folder.join("SDL3.dll");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return Err(format!(
                "SDL3.dll not loaded from {} ({}; LARP_SDL_PATH names its folder)",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let api = Api::bind(|name| {
            // SAFETY: a loaded module and a terminated name.
            unsafe { GetProcAddress(module, name.as_ptr().cast()) }
                .ok_or_else(|| format!("{} has no {}", path.display(), name.to_string_lossy()))
        })?;
        Ok((api, path))
    }

    /// SDL's message for the last error on this thread.
    fn error(&self) -> String {
        // SAFETY: SDL's own string, valid until its next call on this thread.
        unsafe { text((self.get_error)()) }
    }

    /// The pads SDL lists now, in the order they connected; `None` when SDL
    /// fails to say.
    fn gamepads(&self) -> Option<Vec<u32>> {
        let mut count = 0;
        // SAFETY: room for the count.
        let list = unsafe { (self.get_gamepads)(&mut count) };
        if list.is_null() {
            return None;
        }
        // SAFETY: SDL's array of `count` ids, freed with SDL_free.
        let ids = unsafe { std::slice::from_raw_parts(list, count.max(0) as usize) }.to_vec();
        // SAFETY: as above.
        unsafe { (self.free)(list.cast()) };
        Some(ids)
    }
}

/// A C string of SDL's, or "" for none.
///
/// # Safety
/// `s` is null or a terminated string.
unsafe fn text(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's.
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}

/// A slot's pad as the poll reads it.
#[derive(Clone, Copy)]
struct Snapshot {
    state: PadState,
    /// What is down, in [`Packets`]' layout.
    down: u32,
    /// The changes of the slot's state the thread has seen.
    changes: u32,
}

/// Between the thread and the source.
struct Shared {
    pads: Mutex<[Option<Snapshot>; PADS]>,
    /// The motor speeds the title asked for last per slot (low, high) that
    /// the thread has not sent yet.
    rumble: Mutex<[Option<(u16, u16)>; PADS]>,
}

/// The source: SDL's pads, the keyboard as with XInput.
pub(super) struct Sdl {
    shared: Arc<Shared>,
    packets: Packets,
}

impl Source for Sdl {
    fn pad(&mut self, slot: usize) -> Option<PadState> {
        let Some(pad) = lock(&self.shared.pads)[slot] else {
            self.packets.gone(slot);
            return None;
        };
        self.packets.read(slot, pad.changes, pad.down, &pad.state);
        Some(pad.state)
    }

    fn keys(&mut self) -> Vec<KeyState> {
        host::keys()
    }

    /// Leaves the speeds for the thread, which owns SDL.
    fn rumbler(&self) -> Rumbler {
        let shared = self.shared.clone();
        Box::new(move |slot, low, high| lock(&shared.rumble)[slot] = Some((low, high)))
    }
}

/// Starts SDL on a thread of its own and, once its gamepads run and the pads
/// there are open, the source over them; why not, when it does not start.
pub(super) fn start() -> Result<Box<dyn Source>, String> {
    let shared = Arc::new(Shared {
        pads: Mutex::new([None; PADS]),
        rumble: Mutex::new([None; PADS]),
    });
    // Unbuffered: a thread that starts after the wait gave up finds no one
    // to tell, and stops SDL.
    let (ready, started) = std::sync::mpsc::sync_channel(0);
    let theirs = shared.clone();
    std::thread::spawn(move || {
        larp_tracy::thread_name("gameinput: sdl");
        run(ready, &theirs);
    });
    match started.recv_timeout(START_WAIT) {
        Ok(Ok(what)) => {
            tracing::info!("host pads: from {what}");
            Ok(Box::new(Sdl {
                shared,
                packets: Packets::default(),
            }))
        }
        Ok(Err(why)) => Err(why),
        Err(RecvTimeoutError::Timeout) => Err(format!(
            "SDL's gamepads did not start within {} s",
            START_WAIT.as_secs()
        )),
        Err(RecvTimeoutError::Disconnected) => Err("SDL's thread ended before SDL started".into()),
    }
}

/// SDL loaded, its hints set and its gamepads started.
fn sdl() -> Result<(Api, String), String> {
    let (api, path) = Api::load()?;
    // SAFETY: SDL's functions, called on the one thread that calls SDL, with
    // terminated strings.
    unsafe {
        // SDL_Init refuses a process whose entry point is not SDL's without it.
        (api.set_main_ready)();
        for (name, value) in HINTS {
            (api.set_hint)(name.as_ptr(), value.as_ptr());
        }
        if !(api.init)(SDL_INIT_GAMEPAD) {
            let why = api.error();
            (api.quit)();
            return Err(format!("SDL's gamepads did not start: {why}"));
        }
        // Nothing reads SDL's events here: the state is read from the pads.
        (api.set_joystick_events_enabled)(false);
        (api.set_gamepad_events_enabled)(false);
    }
    // SAFETY: as above.
    let version = unsafe { (api.get_version)() };
    let what = format!(
        "SDL {}.{}.{} ({})",
        version / 1_000_000,
        version / 1000 % 1000,
        version % 1000,
        path.display()
    );
    Ok((api, what))
}

/// A pad SDL opened, in a slot.
struct Pad {
    id: u32,
    gamepad: Gamepad,
    name: String,
    xbox: bool,
    raw: Raw,
    /// The speeds being held, and when they were last sent.
    rumble: Option<((u16, u16), Instant)>,
    trigger_support: Option<bool>,
    trigger_rumble: Option<([u16; 2], Instant)>,
    trigger_rumble_refused: bool,
    trigger_retry: Option<([u16; 2], Instant)>,
}

impl Pad {
    fn check_trigger_support(&mut self, api: &Api) -> bool {
        // SAFETY: an open gamepad and SDL's gamepad trigger-rumble property name.
        let supported = unsafe {
            let properties = (api.get_gamepad_properties)(self.gamepad);
            (api.get_boolean_property)(
                properties,
                c"SDL.joystick.cap.trigger_rumble".as_ptr(),
                false,
            )
        };
        if self.trigger_support.replace(supported) != Some(supported) {
            tracing::info!(pad = %self.name, supported, "Xbox Impulse Triggers: SDL trigger rumble support");
        }
        supported
    }

    fn rumble_triggers(&mut self, api: &Api, speeds @ [left, right]: [u16; 2]) {
        let stop = speeds == [0; 2];
        if self
            .trigger_retry
            .is_some_and(|(failed, at)| failed == speeds && at.elapsed() < TRIGGER_RUMBLE_RETRY)
        {
            return;
        }
        let previous = self.trigger_rumble.map_or([0; 2], |(speeds, _)| speeds);
        let send = match self.trigger_rumble {
            Some((last, sent)) => speeds != last || sent.elapsed() >= TRIGGER_RUMBLE_RESEND,
            None => !stop || self.trigger_retry.is_some(),
        };
        if !send {
            return;
        }
        // SAFETY: an open gamepad, called from the SDL thread.
        let sent = unsafe {
            (api.rumble_gamepad_triggers)(
                self.gamepad,
                left,
                right,
                if stop { 0 } else { TRIGGER_RUMBLE_HOLD_MS },
            )
        };
        if !sent {
            self.trigger_retry = Some((speeds, Instant::now()));
            if !self.trigger_rumble_refused {
                self.trigger_rumble_refused = true;
                tracing::warn!(pad = %self.name, "Xbox Impulse Triggers: SDL refused trigger rumble: {}", api.error());
            }
            return;
        }
        self.trigger_retry = None;
        if xbox_triggers::log_enabled()
            && (previous[0] == 0, previous[1] == 0) != (left == 0, right == 0)
        {
            tracing::info!(
                left,
                right,
                "Xbox Impulse Triggers: SDL motor state changed"
            );
        }
        self.trigger_rumble = (!stop).then(|| (speeds, Instant::now()));
    }

    fn close(mut self, api: &Api) {
        // Bypass throttling for the final stop attempt.
        if let Some((_, at)) = &mut self.trigger_retry {
            *at = Instant::now() - TRIGGER_RUMBLE_RETRY;
        }
        self.rumble_triggers(api, [0; 2]);
        // SAFETY: an open gamepad, closed once.
        unsafe {
            if self.rumble.is_some() {
                (api.rumble_gamepad)(self.gamepad, 0, 0, 0);
            }
            (api.close_gamepad)(self.gamepad);
        }
    }
}

/// A pad's state as SDL gives it: our button bits, the axes.
#[derive(Clone, Copy, Default, PartialEq)]
struct Raw {
    buttons: u32,
    axes: [i16; AXES],
}

fn buttons_from(mut pressed: impl FnMut(c_int) -> bool) -> u32 {
    BUTTONS
        .iter()
        .filter(|&&(button, _)| pressed(button))
        .fold(0, |all, (_, bit)| all | bit)
}

impl Raw {
    fn read(api: &Api, gamepad: Gamepad) -> Raw {
        // SAFETY: an open gamepad and SDL's button and axis numbers.
        unsafe {
            Raw {
                buttons: buttons_from(|button| (api.get_gamepad_button)(gamepad, button)),
                axes: std::array::from_fn(|axis| (api.get_gamepad_axis)(gamepad, axis as c_int)),
            }
        }
    }

    /// Raw values, no dead zone, as XInput's (`host::convert`): sticks -1
    /// to 1 with up positive (SDL's y is positive down), triggers 0 to 1.
    fn state(&self) -> PadState {
        let [
            left_x,
            left_y,
            right_x,
            right_y,
            left_trigger,
            right_trigger,
        ] = self.axes.map(f32::from);
        let stick = |v: f32| (v / 32767.0).clamp(-1.0, 1.0);
        let trigger = |v: f32| (v / 32767.0).clamp(0.0, 1.0);
        PadState {
            buttons: self.buttons,
            left_trigger: trigger(left_trigger),
            right_trigger: trigger(right_trigger),
            left_x: stick(left_x),
            left_y: stick(-left_y),
            right_x: stick(right_x),
            right_y: stick(-right_y),
        }
    }

    /// What is down, in [`Packets`]' layout: XInput's button bits, the
    /// triggers past half way above them.
    fn down(&self) -> u32 {
        u32::from(host::xinput_buttons(self.buttons))
            | u32::from(self.axes[4] >= TRIGGER_DOWN) << 16
            | u32::from(self.axes[5] >= TRIGGER_DOWN) << 17
    }
}

/// What the thread keeps across ticks.
struct Thread<'a> {
    api: Api,
    shared: &'a Shared,
    effects: Option<&'a Mutex<xbox_triggers::Effects>>,
    pads: [Option<Pad>; PADS],
    /// Per slot, the changes of its state seen, a pad coming counting as
    /// one: it only rises, whichever pad is in the slot.
    changes: [u32; PADS],
    /// Pads SDL did not open, not tried again while it lists them.
    refused: Vec<u32>,
    /// SDL refused a rumble (said once).
    rumble_refused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunState {
    Idle,
    Running,
    Stopping,
    Stopped,
}

static RUN_STATE: Mutex<RunState> = Mutex::new(RunState::Idle);
static STOPPED: Condvar = Condvar::new();

/// Lets SDL stop its motors on its own thread before the process exits.
pub(super) fn shutdown() {
    let mut state = lock(&RUN_STATE);
    match *state {
        RunState::Idle => *state = RunState::Stopped,
        RunState::Running => *state = RunState::Stopping,
        RunState::Stopping | RunState::Stopped => {}
    }
    let (_state, _) = STOPPED
        .wait_timeout_while(state, Duration::from_millis(250), |state| {
            *state == RunState::Stopping
        })
        .unwrap_or_else(PoisonError::into_inner);
}

/// The thread that owns SDL: starts it, tells `ready` how it went, then
/// ticks until shutdown.
fn run(ready: SyncSender<Result<String, String>>, shared: &Shared) {
    let (api, what) = match sdl() {
        Ok(started) => started,
        Err(why) => {
            let _ = ready.send(Err(why));
            return;
        }
    };
    let mut thread = Thread {
        api,
        shared,
        effects: xbox_triggers::hook_ready().then(|| &*xbox_triggers::EFFECTS),
        pads: [const { None }; PADS],
        changes: [0; PADS],
        refused: Vec::new(),
        rumble_refused: false,
    };
    let started = {
        let mut state = lock(&RUN_STATE);
        if *state == RunState::Idle {
            *state = RunState::Running;
            true
        } else {
            false
        }
    };
    if started {
        // The first poll sees the pads there are.
        thread.tick();
        if ready.send(Ok(what)).is_ok() {
            while *lock(&RUN_STATE) == RunState::Running {
                std::thread::sleep(TICK);
                thread.tick();
            }
        }
    } else {
        let _ = ready.send(Err("SDL stopped during startup".into()));
    }
    thread.stop();
    *lock(&RUN_STATE) = RunState::Stopped;
    STOPPED.notify_all();
}

impl Thread<'_> {
    fn tick(&mut self) {
        pump();
        // SAFETY: SDL's call, on its thread.
        unsafe { (self.api.update_gamepads)() };
        let (only_pad, connection_changed) = self.plug();
        let input_changed = self.read();
        let selection_changed = self.rumble_triggers(only_pad);
        let topology_changed = connection_changed || selection_changed;
        if topology_changed || input_changed {
            self.publish_pads(topology_changed);
        }
        self.rumble();
    }

    /// Updates open pads and returns the sole listed gamepad's ID and any connection change.
    fn plug(&mut self) -> (Option<u32>, bool) {
        let Some(listed) = self.api.gamepads() else {
            return (None, false);
        };
        let only_pad = match listed.as_slice() {
            [id] => Some(*id),
            _ => None,
        };
        let mut changed = false;
        for slot in 0..PADS {
            let Some(pad) = &self.pads[slot] else {
                continue;
            };
            // SAFETY: an open gamepad.
            if listed.contains(&pad.id) && unsafe { (self.api.gamepad_connected)(pad.gamepad) } {
                continue;
            }
            tracing::info!(slot, "host pads: disconnected: {}", pad.name);
            if let Some(pad) = self.pads[slot].take() {
                pad.close(&self.api);
            }
            changed = true;
        }
        self.refused.retain(|id| listed.contains(id));
        for id in listed {
            if self.refused.contains(&id) || self.pads.iter().flatten().any(|p| p.id == id) {
                continue;
            }
            let Some(slot) = self.pads.iter().position(Option::is_none) else {
                break;
            };
            // SAFETY: an id SDL listed.
            let gamepad = unsafe { (self.api.open_gamepad)(id) };
            if gamepad.is_null() {
                tracing::warn!(
                    id,
                    "host pads: SDL did not open a pad, it is left out: {}",
                    self.api.error()
                );
                self.refused.push(id);
                continue;
            }
            // SAFETY: an open gamepad; its name or null.
            let name = unsafe { text((self.api.get_gamepad_name)(gamepad)) };
            // SAFETY: an open gamepad. SDL classifies Xbox Series pads as Xbox One.
            let xbox =
                unsafe { (self.api.get_real_gamepad_type)(gamepad) == SDL_GAMEPAD_TYPE_XBOXONE };
            tracing::info!(slot, "host pads: connected: {name}");
            let raw = Raw::read(&self.api, gamepad);
            let mut pad = Pad {
                id,
                gamepad,
                name,
                xbox,
                raw,
                rumble: None,
                trigger_support: None,
                trigger_rumble: None,
                trigger_rumble_refused: false,
                trigger_retry: None,
            };
            if self.effects.is_some() {
                pad.check_trigger_support(&self.api);
            }
            self.pads[slot] = Some(pad);
            self.changes[slot] = self.changes[slot].wrapping_add(1);
            changed = true;
        }
        (only_pad, changed)
    }

    /// Reads the current inputs of the open pads.
    fn read(&mut self) -> bool {
        let mut changed = false;
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let raw = Raw::read(&self.api, pad.gamepad);
            if raw != pad.raw {
                pad.raw = raw;
                self.changes[slot] = self.changes[slot].wrapping_add(1);
                changed = true;
            }
        }
        changed
    }

    fn publish_pads(&self, topology_changed: bool) {
        // A query after publication should see the same topology number as the SDL trace.
        let mut effects = self.effects.filter(|_| topology_changed).map(lock);
        *lock(&self.shared.pads) = std::array::from_fn(|slot| {
            self.pads[slot].as_ref().map(|pad| Snapshot {
                state: pad.raw.state(),
                down: pad.raw.down(),
                changes: self.changes[slot],
            })
        });
        if let Some(effects) = &mut effects {
            effects.publish_topology(self.pads.each_ref().map(|pad| pad.as_ref().map(|pad| pad.id)));
        }
    }

    /// Sends the speeds the title asked for, and again those held (a request
    /// for an empty slot is dropped, as XInput's fails); 0, 0 stops.
    fn rumble(&mut self) {
        let asked = std::mem::take(&mut *lock(&self.shared.rumble));
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let held = pad
                .rumble
                .filter(|(_, sent)| sent.elapsed() >= RUMBLE_RESEND)
                .map(|(speeds, _)| speeds);
            let Some(speeds @ (low, high)) = asked[slot].or(held) else {
                continue;
            };
            let stop = speeds == (0, 0);
            // SAFETY: an open gamepad.
            let sent = unsafe {
                (self.api.rumble_gamepad)(
                    pad.gamepad,
                    low,
                    high,
                    if stop { 0 } else { RUMBLE_HOLD_MS },
                )
            };
            if !sent && !self.rumble_refused {
                self.rumble_refused = true;
                tracing::warn!(
                    slot,
                    "host pads: SDL refused a rumble, the pad stays still: {}",
                    self.api.error()
                );
            }
            pad.rumble = (!stop).then(|| (speeds, Instant::now()));
        }
    }

    fn rumble_triggers(&mut self, only_pad: Option<u32>) -> bool {
        let Some(effects) = self.effects else {
            return false;
        };
        // shortcut: one SDL gamepad, until the title's pad pointer can be matched to an SDL ID.
        let target = self
            .pads
            .iter_mut()
            .enumerate()
            .filter_map(|(slot, pad)| pad.as_mut().map(|pad| (slot, pad)))
            .find(|(_, pad)| Some(pad.id) == only_pad)
            .and_then(|(slot, pad)| {
                pad.check_trigger_support(&self.api).then_some((
                    (pad.id, slot),
                    [pad.raw.axes[4], pad.raw.axes[5]],
                    pad.xbox,
                ))
            });
        let (selection_changed, wanted) = {
            let mut effects = lock(effects);
            let changed = effects.select(target.map(|(pad, _, _)| pad));
            let wanted = target.map(|((id, _), axes, xbox)| {
                let mut speeds = effects.levels(axes);
                if xbox {
                    speeds[1] = speeds[1].max(effects.throttle_level(axes[1]));
                }
                (id, speeds)
            });
            (changed, wanted)
        };
        for pad in self.pads.iter_mut().flatten() {
            let speeds = wanted
                .filter(|&(id, _)| id == pad.id)
                .map_or([0; 2], |(_, speeds)| speeds);
            pad.rumble_triggers(&self.api, speeds);
        }
        selection_changed
    }

    /// Closes the pads and stops SDL.
    fn stop(&mut self) {
        if let Some(effects) = self.effects {
            lock(effects).select(None);
        }
        for pad in self.pads.iter_mut().filter_map(Option::take) {
            pad.close(&self.api);
        }
        self.publish_pads(true);
        // SAFETY: SDL's call, on the thread that started it.
        unsafe { (self.api.quit)() };
    }
}

/// The messages of this thread's windows: any window SDL made on it gets
/// them here, as an app's event loop would give them.
fn pump() {
    // SAFETY: room for a message; a message taken is handed on as is.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gameinput::{DEVICES, Device, ps5_trigger::Trigger};
    use std::cell::RefCell;

    #[derive(Debug, PartialEq, Eq)]
    enum Output {
        Triggers(u32, u16, u16, u32),
        Close(u32),
        Quit,
    }

    thread_local! {
        static CONNECTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        static OUTPUT: RefCell<Vec<Output>> = const { RefCell::new(Vec::new()) };
        static TRIGGER_RESULTS: RefCell<std::collections::VecDeque<bool>> = const { RefCell::new(std::collections::VecDeque::new()) };
    }

    unsafe extern "C" fn gamepads(count: *mut c_int) -> *mut u32 {
        CONNECTED.with_borrow_mut(|ids| {
            // SAFETY: the SDL wrapper passes a valid pointer for the count.
            unsafe { *count = ids.len() as c_int };
            ids.as_mut_ptr()
        })
    }

    unsafe extern "C" fn open(id: u32) -> Gamepad {
        // The fake SDL functions use the address as an ID and never dereference it.
        std::ptr::without_provenance_mut(id as usize)
    }

    unsafe extern "C" fn connected(pad: Gamepad) -> bool {
        CONNECTED.with_borrow(|ids| ids.contains(&(pad.addr() as u32)))
    }

    unsafe extern "C" fn close(pad: Gamepad) {
        OUTPUT.with_borrow_mut(|commands| commands.push(Output::Close(pad.addr() as u32)));
    }

    unsafe extern "C" fn quit() {
        OUTPUT.with_borrow_mut(|commands| commands.push(Output::Quit));
    }

    unsafe extern "C" fn rumble(pad: Gamepad, left: u16, right: u16, duration: u32) -> bool {
        OUTPUT.with_borrow_mut(|commands| {
            commands.push(Output::Triggers(pad.addr() as u32, left, right, duration));
        });
        TRIGGER_RESULTS.with_borrow_mut(|results| results.pop_front().unwrap_or(true))
    }

    unsafe extern "C" fn version() -> c_int {
        3_004_022
    }
    unsafe extern "C" fn noop() {}
    unsafe extern "C" fn hint(_: *const c_char, _: *const c_char) -> bool {
        true
    }
    unsafe extern "C" fn init(_: u32) -> bool {
        true
    }
    unsafe extern "C" fn error() -> *const c_char {
        std::ptr::null()
    }
    unsafe extern "C" fn free(_: *mut c_void) {}
    unsafe extern "C" fn events(_: bool) {}
    unsafe extern "C" fn name(_: Gamepad) -> *const c_char {
        std::ptr::null()
    }
    unsafe extern "C" fn gamepad_type(_: Gamepad) -> c_int {
        SDL_GAMEPAD_TYPE_XBOXONE
    }
    unsafe extern "C" fn button(_: Gamepad, _: c_int) -> bool {
        false
    }
    unsafe extern "C" fn axis(_: Gamepad, _: c_int) -> i16 {
        i16::MAX
    }
    unsafe extern "C" fn body_rumble(_: Gamepad, _: u16, _: u16, _: u32) -> bool {
        true
    }
    unsafe extern "C" fn properties(pad: Gamepad) -> u32 {
        pad.addr() as u32
    }
    unsafe extern "C" fn property(id: u32, _: *const c_char, _: bool) -> bool {
        id != 1
    }

    fn fake_api() -> Api {
        Api {
            get_version: version,
            set_main_ready: noop,
            set_hint: hint,
            init,
            quit,
            get_error: error,
            free,
            set_joystick_events_enabled: events,
            set_gamepad_events_enabled: events,
            update_gamepads: noop,
            get_gamepads: gamepads,
            open_gamepad: open,
            close_gamepad: close,
            gamepad_connected: connected,
            get_gamepad_name: name,
            get_real_gamepad_type: gamepad_type,
            get_gamepad_button: button,
            get_gamepad_axis: axis,
            rumble_gamepad: body_rumble,
            get_gamepad_properties: properties,
            get_boolean_property: property,
            rumble_gamepad_triggers: rumble,
        }
    }

    #[test]
    fn failed_trigger_start_and_stop_retry_and_shutdown_attempts_a_final_stop() {
        let api = fake_api();
        let mut pad = Pad {
            id: 10,
            gamepad: std::ptr::without_provenance_mut(10),
            name: "test".into(),
            xbox: true,
            raw: Raw::default(),
            rumble: None,
            trigger_support: Some(true),
            trigger_rumble: None,
            trigger_rumble_refused: false,
            trigger_retry: None,
        };
        let take = || OUTPUT.with_borrow_mut(std::mem::take);
        TRIGGER_RESULTS.with_borrow_mut(|results| results.extend([false, true, false, true]));
        let speeds = [100, 200];
        pad.rumble_triggers(&api, speeds);
        assert!(pad.trigger_rumble.is_none());
        assert_eq!(
            take(),
            [Output::Triggers(10, 100, 200, TRIGGER_RUMBLE_HOLD_MS)]
        );
        pad.trigger_retry.as_mut().unwrap().1 = Instant::now() + TRIGGER_RUMBLE_RETRY;
        pad.rumble_triggers(&api, speeds);
        assert!(take().is_empty());
        pad.trigger_retry.as_mut().unwrap().1 = Instant::now() - TRIGGER_RUMBLE_RETRY;
        pad.rumble_triggers(&api, speeds);
        assert_eq!(pad.trigger_rumble.unwrap().0, speeds);

        pad.rumble_triggers(&api, [0; 2]);
        assert_eq!(pad.trigger_rumble.unwrap().0, speeds);
        take();
        pad.trigger_retry.as_mut().unwrap().1 = Instant::now() + TRIGGER_RUMBLE_RETRY;
        pad.rumble_triggers(&api, [0; 2]);
        assert!(take().is_empty());
        pad.close(&api);
        assert_eq!(take(), [Output::Triggers(10, 0, 0, 0), Output::Close(10)]);
    }

    #[test]
    fn trigger_capability_and_motor_output_follow_hotplug_and_shutdown() {
        let api = fake_api();
        let shared = Shared {
            pads: Mutex::new([None; PADS]),
            rumble: Mutex::new([None; PADS]),
        };
        let effects = Mutex::new(xbox_triggers::Effects::default());
        lock(&effects).set_enabled(true);
        let mut thread = Thread {
            api,
            shared: &shared,
            effects: Some(&effects),
            pads: [const { None }; PADS],
            changes: [0; PADS],
            refused: Vec::new(),
            rumble_refused: false,
        };
        let devices: [Device; DEVICES] = std::array::from_fn(|slot| Device::new(slot, false));
        let motors = || {
            let slot = lock(&effects).slot();
            devices
                .each_ref()
                .map(|device| device.info_for_trigger_slot(slot).rumble_motors)
        };
        let query = |slot: usize| {
            let mut effects = lock(&effects);
            let info = devices[slot].info_for_trigger_slot(effects.slot());
            (effects.first_info_query(slot), info.rumble_motors)
        };
        let tick = |thread: &mut Thread<'_>, ids: &[u32]| {
            CONNECTED.with_borrow_mut(|connected| {
                connected.clear();
                connected.extend_from_slice(ids);
            });
            thread.tick();
            OUTPUT.with_borrow_mut(std::mem::take)
        };
        let activate = |id| {
            let mut effects = lock(&effects);
            let effect = Trigger::Vibration {
                position: 0,
                amplitude: 8,
                frequency: 30,
            };
            effects.capture(id, 0, effect, false);
            effects.capture(id, 1, effect, false);
        };
        let body_only = [3, 3, 3, 3, 0, 0];

        assert!(tick(&mut thread, &[]).is_empty());
        assert_eq!(motors(), body_only);
        let cached = devices[1].info_for_trigger_slot(lock(&effects).slot());
        assert_eq!(query(1), (Some(0), 3));
        assert!(tick(&mut thread, &[1]).is_empty());
        assert_eq!(motors(), body_only);
        assert_eq!(query(0), (Some(1), 3));
        assert!(tick(&mut thread, &[1, 10]).is_empty());
        assert_eq!(motors(), body_only);
        assert_eq!(query(1), (Some(2), 3));

        assert_eq!(tick(&mut thread, &[10]), [Output::Close(1)]);
        assert!(lock(&shared.pads)[1].is_some());
        assert_eq!(motors(), [3, 0xF, 3, 3, 0, 0]);
        assert_eq!(query(1), (Some(3), 0xF));
        assert_eq!(cached.rumble_motors, 3);
        let active = |id| Output::Triggers(id, u16::MAX, u16::MAX, TRIGGER_RUMBLE_HOLD_MS);
        let stopped = |id| Output::Triggers(id, 0, 0, 0);
        activate(10);
        assert_eq!(tick(&mut thread, &[10]), [active(10)]);
        assert_eq!(query(1), (None, 0xF));

        assert_eq!(tick(&mut thread, &[10, 11]), [stopped(10)]);
        assert_eq!(motors(), body_only);
        assert_eq!(query(1), (Some(4), 3));
        assert_eq!(tick(&mut thread, &[10]), [Output::Close(11)]);
        assert_eq!(motors(), [3, 0xF, 3, 3, 0, 0]);
        assert_eq!(query(1), (Some(5), 0xF));
        activate(10);
        assert_eq!(tick(&mut thread, &[10]), [active(10)]);
        assert_eq!(tick(&mut thread, &[]), [stopped(10), Output::Close(10)]);
        assert_eq!(motors(), body_only);
        assert_eq!(query(1), (Some(6), 3));

        assert!(tick(&mut thread, &[12]).is_empty());
        assert_eq!(motors(), [0xF, 3, 3, 3, 0, 0]);
        assert_eq!(query(0), (Some(7), 0xF));
        activate(12);
        assert_eq!(tick(&mut thread, &[12]), [active(12)]);
        thread.stop();
        assert_eq!(
            OUTPUT.with_borrow_mut(std::mem::take),
            [stopped(12), Output::Close(12), Output::Quit]
        );
        assert_eq!(motors(), body_only);
        assert_eq!(query(0), (Some(8), 3));
        assert!(lock(&shared.pads).iter().all(Option::is_none));
    }

    #[test]
    fn touchpad_click_and_back_both_map_to_view() {
        const SDL_GAMEPAD_BUTTON_BACK: c_int = 4;
        const SDL_GAMEPAD_BUTTON_TOUCHPAD: c_int = 20;

        assert_eq!(buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD), VIEW);
        assert_eq!(buttons_from(|b| b == SDL_GAMEPAD_BUTTON_BACK), VIEW);
        assert_eq!(
            buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD || b == SDL_GAMEPAD_BUTTON_BACK),
            VIEW
        );

        let raw = Raw {
            buttons: buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD),
            axes: [0; AXES],
        };
        assert_eq!(raw.state().buttons, VIEW);
        // XINPUT_GAMEPAD_BACK (0x0020) is reflected in edge-line `down()`.
        assert_eq!(raw.down(), 0x0020);
    }

    #[test]
    fn unmapped_sdl_buttons_do_not_leak_bits() {
        // Guide (5), Misc1 (15), Paddles (16..=19), Misc2+ (21..=25).
        assert_eq!(buttons_from(|b| matches!(b, 5 | 15..=19 | 21..=25)), 0);
        assert_eq!(buttons_from(|b| b == 0 || b == 6 || b == 20), A | MENU | VIEW);
    }
}
