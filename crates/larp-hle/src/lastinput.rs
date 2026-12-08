//! The title's "last input" (the device in use) follows the keyboard and
//! mouse again, as the engine's PC version's `IS_USING_KEYBOARD_AND_MOUSE`: the last device
//! with real input wins (build
//! 1.0.2.1, RVAs from the preferred base `0x140000000`). On with the engine's
//! keyboard+mouse device (`LARP_NATIVE_KBM=1`, `crate::nativekbm`);
//! `LARP_LAST_INPUT=0` leaves the title's alone.
//!
//! Read from the 1.0.2.1 binary for this module:
//! - `[0x9ab14c0]` is the input system's last input `{param << 8 | device}`.
//!   The console build writes it once (`0x439e080`: `0xf000ff`, no source,
//!   no device) and never again: no code stores to it per event (all the
//!   other references read it: `0x2232ff0`, `0x41c5af0`, `0xee8e30`...). The
//!   PC branch that kept it up to date is gone.
//! - Every frame `0x2232ff0` (the mapper's update, under its lock) copies the
//!   device in use `[0xab7b114]` to `[0xab7b118]`, then `[0x9ab14c0]` to
//!   `[0xab7b114]`, and `0x4a90f0` puts the previous one back when the new
//!   one is not valid (`0x52b36c0`: device byte < 0x20 with an entry in the
//!   device list `0x9ab14c8`, and a source other than `0xf000`).
//! - The only other writer: `0x2232bb0` (attaching the user's pad) calls
//!   `0x5935350`, which sets `[0xab7b114]` to `{PAD_LUP << 8 | pad}` when it
//!   is not valid. So the device in use is the pad from the start, for good:
//!   `0x85ea30` (the title's icon set, the "controller" event), the
//!   keyboard picture of the Controls screen and the mouse rows all read it.
//!
//! What this module does (the code bytes of 1.0.2.1 compared first; another
//! build gets no hook and a warning):
//! - A detour on the mapper's listener `0x41c94d0(mapper, event)` (every
//!   device's events, `{u32 param << 8 | device, u32 flags (4 pressed),
//!   u32, f32 value}`): after the title's own handling, a real input (a key
//!   or button pressed, the mouse moved or turned, a stick or trigger past
//!   half way) from a device of the list writes its `{param << 8 | device}`
//!   to `[0x9ab14c0]`, which the title's next update makes the device in use
//!   (as the PC build's own update did). A pad input counts only when it can
//!   only be a real pad: the keyboard's stand-in pad presses nothing for the
//!   keyboard and the mouse any more (step N5, `crate::keymap::pad_keys_off`,
//!   the device's own mouse, the camera's mouse branch), or a host pad
//!   pressed something in the last 0.3 s (`gameinput::host_pad_recent`).
//!   The pad stays attached (the player's identity), nothing else changes.
//! - Two mouse events are not input (07/12, `play-v123-sessao1314`): the
//!   cursor events `crate::nativekbm` sends on the update the mouse is let go
//!   (the capture's centring moved the cursor, not the user:
//!   `nativekbm::cursor_sync_now`), and, while the pad is in use, `MOUSE_X/Y`
//!   with fewer raw counts than `LARP_LAST_INPUT_MOUSE_COUNTS` (3) in 100 ms
//!   (the sensor's jitter; [`mouse_gate`]).
//! - No host pad at start (XInput or PlayStation): once the keyboard+mouse
//!   device is attached, `[0x9ab14c0]` is set to it (`{CURSOR_X << 8 |
//!   device}`) while it still holds the title's "none": the game starts on
//!   the keyboard and mouse, as the engine's PC version without a pad.
//!
//! Only the title's own `u32` at `0x9ab14c0` (in `.data`; its initialiser
//! and the copy that reads it are compared) is written; the event is read.
//! GPL-3.0, like the other input modules (Darner's mouse handling, TrustNo1).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::LazyLock;

use crate::inputnames::param_label;

const PREFERRED: usize = 0x1_4000_0000;

/// The mapper's listener (`rcx` = mapper, `rdx` = event), detoured.
const LISTENER: usize = 0x041c_94d0;
/// `push rsi; push rdi; push rbx; sub rsp, 0x20`.
const LISTENER_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20];
const LISTENER_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x08, 0x48, 0x89, 0xcb, 0x48, 0x89,
    0xd7, 0x48, 0x89, 0xf1, 0xe8, 0x57, 0xb6, 0xe3, 0xfb, 0x8b, 0x83, 0xc0, 0x26, 0x00, 0x00, 0x85,
];
/// The input system's last input (written once by the title).
const LAST_INPUT: usize = 0x09ab_14c0;
/// `mov [rip -> 0x9ab14c0], edi` in `0x439e080` (the only write: `0xf000ff`).
const LAST_INPUT_INIT: usize = 0x0439_e0ba;
const LAST_INPUT_INIT_CODE: [u8; 6] = [0x89, 0x3d, 0x00, 0x34, 0x71, 0x05];
/// `0x2232ff0`: `mov ecx, [0x9ab14c0]; mov [0xab7b118], eax; mov [0xab7b114], ecx`.
const COPY: usize = 0x0223_3021;
const COPY_CODE: [u8; 0x12] = [
    0x8b, 0x0d, 0x99, 0xe4, 0x87, 0x07, 0x89, 0x05, 0xeb, 0x80, 0x94, 0x08, 0x89, 0x0d, 0xe1, 0x80, 0x94, 0x08,
];
/// The device in use the title copies it to.
const IN_USE: usize = 0x0ab7_b114;
/// The device list (32 pointers) and the keyboard+mouse device.
const DEVICES: usize = 0x09ab_14c8;
const KBM_DEVICE: usize = 0x09ab_1bc0;
/// The title's "no input": no source, no device.
const NONE: u32 = 0x00f0_00ff;
const PRESSED: u32 = 4;
const CURSOR_X: u32 = 0x2000;
const PAST_HALF: f32 = 0.5;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The host had a pad (XInput or PlayStation) when the hook was placed.
static HOST_PAD: AtomicBool = AtomicBool::new(false);
/// The keyboard start is done (or not wanted).
static STARTED: AtomicBool = AtomicBool::new(false);
/// What we wrote last, and counts for the log.
static WRITTEN: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static ECHOES: AtomicU64 = AtomicU64::new(0);

static WANTED: LazyLock<bool> = LazyLock::new(|| {
    // Upstream's Input mode Gamepad: the pad is the only device (`crate::input_gates::pad_only`).
    !crate::input_gates::pad_only()
        && larp_core::switch::tri("LARP_LAST_INPUT").unwrap_or_else(crate::nativekbm::requested)
});

/// The title's device in use follows real input again (the hook is in).
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn base() -> usize {
    BASE.load(Ordering::Acquire)
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: an RVA inside the mapped image (checked at install).
    unsafe { ((base() + rva) as *const u32).read_volatile() }
}

/// The device list holds an entry at `device` (as `0x52b36c0` checks).
fn listed(device: u32) -> bool {
    if device >= 0x20 {
        return false;
    }
    // SAFETY: the 32 pointers of the device list, inside the image.
    unsafe { ((base() + DEVICES + device as usize * 8) as *const usize).read_volatile() != 0 }
}

static KBM_AS_PAD: LazyLock<bool> =
    LazyLock::new(|| larp_core::switch::on("LARP_NATIVE_KBM_AS_PAD"));
/// The keyboard+mouse device's place once found (`u32::MAX`: not yet).
static KBM_INDEX: AtomicU32 = AtomicU32::new(u32::MAX);

/// The keyboard+mouse device's place in the device list.
fn keyboard_device() -> Option<u32> {
    let known = KBM_INDEX.load(Ordering::Relaxed);
    if known != u32::MAX {
        return Some(known);
    }
    let kbm = base() + KBM_DEVICE;
    let found = (0..0x20u32).find(|&i| {
        // SAFETY: as in `listed`.
        unsafe { ((base() + DEVICES + i as usize * 8) as *const usize).read_volatile() == kbm }
    })?;
    KBM_INDEX.store(found, Ordering::Relaxed);
    Some(found)
}

/// Whether the keyboard's stand-in pad can still press something for the
/// keyboard or the mouse: its key binds (until N5), the mouse buttons and
/// wheel (unless the engine's device sends them), the mouse look on the
/// right stick (unless the camera's mouse branch is on).
pub(crate) fn stand_in_echoes() -> bool {
    !crate::keymap::pad_keys_off() || !crate::input_state::delivers_mouse() || !crate::mouselook::active()
}

/// A real input: a key or button pressed, the mouse moved or turned, a
/// stick or trigger past half way. `None`: not one (released, at rest, the
/// cursor's accept/valid states).
fn real(param: u32, flags: u32, value: f32) -> Option<&'static str> {
    match param {
        0..=0xff => (flags & PRESSED != 0).then_some("keyboard+mouse"),
        0x1000..=0x1007 => (flags & PRESSED != 0).then_some("keyboard+mouse"),
        0x1008..=0x100b => (value != 0.0).then_some("keyboard+mouse"),
        0x2000 | 0x2001 => Some("keyboard+mouse"),
        0x3000..=0x3013 => (flags & PRESSED != 0 || value.abs() >= PAST_HALF).then_some("pad"),
        _ => None,
    }
}

/// Counts in [`WINDOW_US`] that take the device in use from the pad to the
/// mouse by `MOUSE_X/Y` (`LARP_LAST_INPUT_MOUSE_COUNTS`, default 3; 0 = any).
///
/// Measured 07/12 (log `play-v123-sessao1314`, frames 11763-13625): with the
/// hands on the pad the device went to the mouse every 10-20 frames on
/// windows of 78 and 61 `MOUSE_X/Y` events summing -21/-20 and -77/0 counts
/// in 5 s, about one count per event and one or two events per 100 ms: the
/// sensor's jitter or a touch. A deliberate move gives far more (1 mm at 800
/// DPI is about 31 counts), so 3 counts in 100 ms leaves the jitter out and
/// any real move in.
static MOUSE_COUNTS: LazyLock<u32> = LazyLock::new(|| {
    std::env::var("LARP_LAST_INPUT_MOUSE_COUNTS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(3)
});
const WINDOW_US: u64 = 100_000;
static WINDOW_START_US: AtomicU64 = AtomicU64::new(0);
static WINDOW_COUNTS: AtomicU32 = AtomicU32::new(0);
static SYNCS_IGNORED: AtomicU64 = AtomicU64::new(0);
static UNDER_IGNORED: AtomicU64 = AtomicU64::new(0);
static UNDER_LINES: AtomicU64 = AtomicU64::new(0);
static CLOCK: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);

fn now_us() -> u64 {
    CLOCK.elapsed().as_micros() as u64
}

/// Every raw relative motion of the mouse (`crate::nativekbm::add_motion`):
/// the counts of the current window.
pub(crate) fn note_raw_motion(dx: i32, dy: i32) {
    let counts = dx.unsigned_abs().saturating_add(dy.unsigned_abs());
    let now = now_us();
    let start = WINDOW_START_US.load(Ordering::Relaxed);
    if now.saturating_sub(start) > WINDOW_US {
        WINDOW_START_US.store(now, Ordering::Relaxed);
        WINDOW_COUNTS.store(counts, Ordering::Relaxed);
    } else {
        WINDOW_COUNTS.fetch_add(counts, Ordering::Relaxed);
    }
}

/// The raw counts of the window, 0 once it is over.
fn recent_counts() -> u32 {
    let start = WINDOW_START_US.load(Ordering::Relaxed);
    if now_us().saturating_sub(start) > WINDOW_US { 0 } else { WINDOW_COUNTS.load(Ordering::Relaxed) }
}

/// `{param << 8 | device}` names a `PAD_*` source.
fn is_pad(last: u32) -> bool {
    (last >> 8) & 0xf000 == 0x3000
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseGate {
    /// A real input as before.
    Pass,
    /// A cursor event of `crate::nativekbm`'s sync (the mouse just let go): not input.
    CursorSync,
    /// `MOUSE_X/Y` while the pad is in use, with fewer counts than asked (the counts).
    UnderThreshold(u32),
}

/// The mouse's share of the decision: `syncing` = `nativekbm::cursor_sync_now`,
/// `pad_now` = the last input is the pad, `counts` = the raw counts of the
/// window, `needed` = [`MOUSE_COUNTS`].
fn mouse_gate(param: u32, syncing: bool, pad_now: bool, counts: u32, needed: u32) -> MouseGate {
    match param {
        0x2000 | 0x2001 if syncing => MouseGate::CursorSync,
        0x100a | 0x100b if pad_now && counts < needed => MouseGate::UnderThreshold(counts),
        _ => MouseGate::Pass,
    }
}

fn write(value: u32, why: &'static str) {
    // SAFETY: the title's own `u32` (its initialiser and its reader compared
    // at install); a plain aligned store, as the PC build's update made.
    unsafe { ((base() + LAST_INPUT) as *mut u32).write_volatile(value) };
    WRITES.fetch_add(1, Ordering::Relaxed);
    if WRITTEN.swap(value, Ordering::Relaxed) & 0xf0_00ff != value & 0xf0_00ff {
        tracing::info!(
            last_input = format_args!("{value:#010x}"),
            source = %param_label(value >> 8),
            device = value & 0xff,
            why,
            in_use_before = format_args!("{:#010x}", read_u32(IN_USE)),
            echoes_ignored = ECHOES.load(Ordering::Relaxed),
            cursor_syncs_ignored = SYNCS_IGNORED.load(Ordering::Relaxed),
            mouse_under_threshold = UNDER_IGNORED.load(Ordering::Relaxed),
            frame = larp_gpu::frame::current(),
            "last input: the title's device in use follows real input ([0x9ab14c0] -> [0xab7b114] next update)"
        );
    }
}

/// The start: the keyboard+mouse device once attached, while the title's
/// last input is still its "none", unless a host pad has just been used.
/// A host pad merely connected (an idle XInput pad, a receiver, a virtual
/// pad) does not keep the pad: the title draws the first screen's prompts
/// once, at its build, and does not ask again when the device in use changes
/// on that screen. A real press of the pad switches to it as before
/// ([`listener_hook`]).
pub(crate) fn start_on_keyboard() {
    if !ACTIVE.load(Ordering::Relaxed) || STARTED.load(Ordering::Relaxed) {
        return;
    }
    if start_keeps_pad(HOST_PAD.load(Ordering::Relaxed), crate::modules::gameinput::host_pad_recent()) {
        STARTED.store(true, Ordering::Relaxed);
        tracing::info!(
            frame = larp_gpu::frame::current(),
            "last input: the start stays the title's pad (a host pad pressed something in the last 0.3 s)"
        );
        return;
    }
    if !crate::input_state::keyboard_attached() {
        return;
    }
    let Some(device) = keyboard_device() else {
        return;
    };
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    if read_u32(LAST_INPUT) == NONE {
        let why = if HOST_PAD.load(Ordering::Relaxed) {
            "a host pad is connected but not in use at start: the keyboard and mouse (as the engine's PC version until the pad is pressed)"
        } else {
            "no host pad at start: the keyboard and mouse (as the engine's PC version without a pad)"
        };
        write((CURSOR_X << 8) | device, why);
    }
}

/// The start keeps the title's pad only when a host pad is connected and
/// pressed something in the last 0.3 s (connected alone is not "in use").
fn start_keeps_pad(host_pad_connected: bool, host_pad_recent: bool) -> bool {
    host_pad_connected && host_pad_recent
}

type ListenerFn = unsafe extern "C" fn(usize, *const u32);

/// In place of `0x41c94d0`: the title's, then the last input.
unsafe extern "C" fn listener_hook(mapper: usize, event: *const u32) {
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    unsafe { std::mem::transmute::<usize, ListenerFn>(ORIGINAL.load(Ordering::Acquire))(mapper, event) };
    if event.is_null() {
        return;
    }
    let _timed = crate::memcheck::timed(crate::memcheck::Hook::LastInput);
    // SAFETY: the event the senders build (`0x43a1890`, `0xa75a50`): four
    // `u32`s, read only.
    let (source, flags, value) = unsafe { (event.read_unaligned(), event.add(1).read_unaligned(), f32::from_bits(event.add(3).read_unaligned())) };
    let param = source >> 8;
    start_on_keyboard();
    let Some(kind) = real(param, flags, value) else {
        return;
    };
    // A key or the mouse is the keyboard+mouse device's input, whichever
    // device byte its sender stamped (`crate::menumappings` sends the mouse
    // with the pad's), unless `LARP_NATIVE_KBM_AS_PAD=1` asks the pad's.
    let source = match (kind, keyboard_device()) {
        ("keyboard+mouse", Some(kbm)) if !*KBM_AS_PAD => (param << 8) | kbm,
        _ => source,
    };
    if !listed(source & 0xff) || read_u32(LAST_INPUT) == source {
        return;
    }
    let pad_now = is_pad(read_u32(LAST_INPUT));
    match mouse_gate(param, crate::nativekbm::cursor_sync_now(), pad_now, recent_counts(), *MOUSE_COUNTS) {
        MouseGate::Pass => {}
        MouseGate::CursorSync => {
            SYNCS_IGNORED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        MouseGate::UnderThreshold(counts) => {
            if UNDER_LINES.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::info!(
                    source = %param_label(param),
                    counts,
                    needed = *MOUSE_COUNTS,
                    window_ms = WINDOW_US / 1000,
                    frame = larp_gpu::frame::current(),
                    "last input: mouse motion under the threshold kept the pad (the sensor's jitter or a touch, not a move)"
                );
            }
            UNDER_IGNORED.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    if kind == "pad" && stand_in_echoes() && !crate::modules::gameinput::host_pad_recent() {
        ECHOES.fetch_add(1, Ordering::Relaxed);
        return;
    }
    write(source, if kind == "pad" { "a pad button or stick" } else { "a key, a mouse button, the wheel or the mouse moved" });
}

fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes_match(base: usize, rva: usize, expected: &[u8]) -> bool {
    if rva.saturating_add(expected.len()) > image_size(base) {
        return false;
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

/// Places the hook (with `LARP_NATIVE_KBM=1`, unless `LARP_LAST_INPUT=0`)
/// when the code is build 1.0.2.1's. After `crate::menumappings` and
/// `crate::nativekbm` (which compare the listener's bytes).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*WANTED {
        return;
    }
    let checks: [(&str, usize, &[u8]); 3] = [
        ("41c94d0 (mapper listener)", LISTENER, &LISTENER_CODE),
        ("439e0ba (the last input's initialiser)", LAST_INPUT_INIT, &LAST_INPUT_INIT_CODE),
        ("2233021 (the copy to the device in use)", COPY, &COPY_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "last input: not build 1.0.2.1's code: the device in use stays the title's"
        );
        return;
    }
    if [LAST_INPUT + 4, IN_USE + 4, DEVICES + 0x100, KBM_DEVICE + 8].iter().any(|&end| end > image_size(base)) {
        tracing::warn!("last input: the image is too small for build 1.0.2.1: no hook");
        return;
    }
    BASE.store(base, Ordering::Release);
    let host_pad = crate::modules::gameinput::xinput_pad_present() || crate::modules::gameinput::playstation_pad_present();
    HOST_PAD.store(host_pad, Ordering::Relaxed);
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands, at the function's entry.
    if let Err(e) = unsafe { larp_loader::detour(base + LISTENER, &LISTENER_PROLOGUE, &[], listener_hook as *const () as usize, &ORIGINAL) } {
        tracing::warn!(error = %e, "last input: hook not placed: the device in use stays the title's");
        return;
    }
    ACTIVE.store(true, Ordering::Release);
    tracing::info!(
        listener = format_args!("{:#x}", PREFERRED + LISTENER),
        host_pad,
        start = if host_pad { "the keyboard and mouse once the device is attached, unless the host pad is pressed by then (a host pad is connected)" } else { "the keyboard and mouse once the device is attached" },
        "last input: hook placed: the last device with real input becomes the title's device in use ([0x9ab14c0])"
    );
}

#[cfg(test)]
mod tests {
    use super::{MouseGate, is_pad, mouse_gate, real, start_keeps_pad};

    /// A connected host pad keeps the pad at start only if it was just used.
    #[test]
    fn a_connected_idle_host_pad_starts_on_the_keyboard() {
        assert!(!start_keeps_pad(false, false));
        assert!(!start_keeps_pad(true, false));
        assert!(start_keeps_pad(true, true));
        assert!(!start_keeps_pad(false, true));
    }

    /// The cursor events of a sync are not input; `MOUSE_X/Y` take the pad's
    /// place only with enough counts; nothing else changes.
    #[test]
    fn the_mouse_gate_leaves_out_syncs_and_jitter_only() {
        assert_eq!(mouse_gate(0x2000, true, false, 0, 3), MouseGate::CursorSync);
        assert_eq!(mouse_gate(0x2001, true, true, 0, 3), MouseGate::CursorSync);
        assert_eq!(mouse_gate(0x2000, false, true, 0, 3), MouseGate::Pass);
        assert_eq!(mouse_gate(0x100a, false, true, 2, 3), MouseGate::UnderThreshold(2));
        assert_eq!(mouse_gate(0x100b, false, true, 3, 3), MouseGate::Pass);
        assert_eq!(mouse_gate(0x100a, false, false, 1, 3), MouseGate::Pass);
        assert_eq!(mouse_gate(0x100a, false, true, 0, 0), MouseGate::Pass);
        assert_eq!(mouse_gate(0x1000, false, true, 0, 3), MouseGate::Pass);
        assert_eq!(mouse_gate(0x0d, true, true, 0, 3), MouseGate::Pass);
        assert_eq!(mouse_gate(0x3002, true, false, 0, 3), MouseGate::Pass);
    }

    #[test]
    fn pad_sources_are_the_pad() {
        assert!(is_pad(0x0030_0201));
        assert!(!is_pad(0x0010_0b00));
        assert!(!is_pad(0x00f0_00ff));
    }

    #[test]
    fn presses_moves_and_sticks_past_half_way_are_real_input() {
        assert_eq!(real(0x52, 7, 1.0), Some("keyboard+mouse"));
        assert_eq!(real(0x52, 11, 0.0), None);
        assert_eq!(real(0x1001, 7, 1.0), Some("keyboard+mouse"));
        assert_eq!(real(0x100a, 3, 0.0), None);
        assert_eq!(real(0x100a, 3, 0.01), Some("keyboard+mouse"));
        assert_eq!(real(0x2000, 3, 0.4), Some("keyboard+mouse"));
        assert_eq!(real(0x2003, 3, 1.0), None);
        assert_eq!(real(0x3006, 7, 1.0), Some("pad"));
        assert_eq!(real(0x3011, 3, 0.2), None);
        assert_eq!(real(0x3011, 3, -0.8), Some("pad"));
        assert_eq!(real(0xf000, 7, 1.0), None);
    }
}
