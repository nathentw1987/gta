//! Direct 1:1 camera injection (`look_pull`, build 1.0.2.1, RVAs from preferred
//! base `0x140000000`) shared by direct mouse camera (`LARP_MOUSE_CAMERA=direct`,
//! default on when MnK is active; set `LARP_MOUSE_CAMERA=stick|0|off` to restore
//! emulated right-stick camera) and controller gyroscope aiming (`gyro_aim` /
//! `LARP_GYRO_AIM`).
//!
//! Ported from Darner (`crates/darner-hle/src/mousehook.rs`, GPL-3.0,
//! TrustNo1, git.gtahub.st/trustno1/Darner): the look hook and the radial
//! wheel check.
//!
//! Hooks `look_pull` (`0x140e4e3d0`), the one consumer that fills the
//! `LookInputBlock` `(dHeading, dPitch)` radian deltas for both of the
//! title's look cameras. When it returns:
//! - If `LARP_MOUSE_CAMERA=direct` is active and the mouse is captured, raw
//!   mouse counts scaled by sensitivity and the title's zoom (`[block+0x30]`,
//!   `[block+0x34]`) are added to `[block+0x00]` (heading) and `[block+0x04]`
//!   (pitch). `active()` / `camera_live()` report the direct mouse camera
//!   only; the hook is also placed for gyro aiming when it is not on.
//! - Independently, if gyro aiming is enabled (`crate::gyro::enabled()`),
//!   accumulated gyro radians are injected whenever the shared aiming
//!   predicate holds (on-foot reticle / scope / zoomed camera or armed
//!   vehicle drive-by under the gameplay camera), composing cleanly with
//!   right-stick input while suppressing gyro in menus, pause, map, cutscenes,
//!   and radial wheels.
//!
//! Nothing is hooked unless the hook's prologue matches build 1.0.2.1's bytes.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use larp_loader::callhook::{self, Regs};

use crate::modules::gameinput::mouse;

const PREFERRED: usize = 0x1_4000_0000;
const LOOK_PULL: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

const ENGINE_TIME_MS: usize = 0x0abb_ef40;
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;

/// Verified build 1.0.2.1 reticle & aiming state globals (`ReticleDataModel::Update` at `0x140bbb140`).
const RETICLE_DATA_MODEL: usize = 0x074f_8aa8;
const HUD_VISIBILITY_MGR: usize = 0x0a02_d008;
const RETICLE_IS_AIMING_AT: usize = 0x71;
const RETICLE_TYPE_HASH_AT: usize = 0x38;
const RETICLE_HUD_SLOT_AT: usize = 0x19c;
const SNIPER_RETICLE_HASH: u32 = 0x9463_8209; // joaat("sniper")

const HUD_QUICK_SELECT: u32 = 0x2c79_0e9c; // joaat("hud_quick_select"): weapon / equipment / radio wheel
const HUD_PAUSE_MENU: u32 = 0x01c4_6ad2; // joaat("pause_menu")
const HUD_SHOP_MENU: u32 = 0x4ce0_2008; // joaat("shop_menu")

/// Radians per mouse count at `sensitivity = 1.0` (Darner's default).
const DEFAULT_CAMERA_SENS: f32 = 0.0015;
/// The camera counts as live while the title asked for it this recently.
const LIVE_US: u64 = 100_000;
/// Hitch-tolerant liveness window for the shared gyro aiming predicate so a
/// single >100 ms frame stutter while aiming does not drop gyro or toggle
/// Assisted Aim back on. Menu/pause/map/wheel transitions still clear on the
/// first frame via their explicit state flags.
const GYRO_LIVE_US: u64 = 500_000;
/// A second look camera that asks within this time gets the same motion.
const BLEND_US: u64 = 1_500;
/// Maximum age of the cached radial-wheel hint before falling back to a live HUD check.
const RADIAL_HINT_MAX_AGE_US: u64 = 50_000;

/// The image, once the look hook is in (0: not hooked).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Whether direct 1:1 mouse camera injection is active (`*WANTED` and `look_pull` hooked).
static DIRECT_MOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
static AFTER: AtomicUsize = AtomicUsize::new(0);
/// Cached radial-wheel flag refreshed on the 8 ms poll so `look_returned` avoids
/// walking the HUD table on the camera thread.
static RADIAL_WHEEL_CACHED: AtomicBool = AtomicBool::new(false);
static RADIAL_WHEEL_CACHED_US: AtomicU64 = AtomicU64::new(0);
/// Mouse counts not yet given to the camera.
static CAM_DX: AtomicI32 = AtomicI32::new(0);
static CAM_DY: AtomicI32 = AtomicI32::new(0);
/// When the title last asked for the camera for direct mouse (µs since [`START`]; 0: never).
static LAST_LOOK_US: AtomicU64 = AtomicU64::new(0);
/// When the title last ran `look_pull` at all (µs since [`START`]; 0: never),
/// plus its last zoom scale, so the shared aiming predicate knows whether the
/// gyro camera path is live without altering direct-mouse [`camera_live`].
static LAST_ANY_LOOK_US: AtomicU64 = AtomicU64::new(0);
static LAST_ZOOM_X_BITS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static LAST_ZOOM_Y_BITS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
/// `(block, when, dx, dy)` of the last hand-out, for the second camera.
static BLEND_LATCH: Mutex<(usize, u64, i32, i32)> = Mutex::new((0, 0, 0, 0));
/// When gyro last injected into a look camera (µs since [`START`]; 0: never).
static LAST_GYRO_LOOK_US: AtomicU64 = AtomicU64::new(0);
/// `(block, when, d_heading, d_pitch)` of the last gyro hand-out, for dual look cameras.
static GYRO_BLEND_LATCH: Mutex<(usize, u64, f32, f32)> = Mutex::new((0, 0, 0.0, 0.0));
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

fn parse_direct_camera(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => true,
        Some(v) if v.is_empty() => true,
        Some(v) => !matches!(v.as_str(), "0" | "off" | "false" | "no" | "stick" | "emulated"),
    }
}

/// Direct 1:1 mouse camera is on by default when mouse and keyboard are active,
/// unless opted out via `LARP_MOUSE_CAMERA=stick|0|off|false|emulated`.
static WANTED: LazyLock<bool> = LazyLock::new(|| {
    mouse::mnk_enabled() && parse_direct_camera(std::env::var("LARP_MOUSE_CAMERA").ok().as_deref())
});
/// Radians per count at `sensitivity = 1.0` (`LARP_MOUSE_CAMERA_SENS`).
static CAMERA_SENS: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("LARP_MOUSE_CAMERA_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.00005..=0.05).contains(v))
        .unwrap_or(DEFAULT_CAMERA_SENS)
});

thread_local! {
    /// Calls of `look_pull` under way on this thread: `(real_ret, block)`.
    static LOOK_CALLS: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

fn now_us() -> u64 {
    START.elapsed().as_micros() as u64 + 1
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// The mapped image's size, from its headers.
fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes(base: usize, rva: usize, n: usize) -> Vec<u8> {
    if rva.saturating_add(n) > image_size(base) {
        return Vec::new();
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) }.to_vec()
}

/// Whether the direct 1:1 mouse camera hook is installed (`LARP_MOUSE_CAMERA=direct`).
pub fn active() -> bool {
    DIRECT_MOUSE_ACTIVE.load(Ordering::Acquire)
}

/// Whether the underlying `look_pull` camera hook is installed (for direct mouse or gyro).
pub fn look_hook_installed() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

/// Refreshes the cached radial-wheel state from the 8 ms input poll thread.
pub fn refresh_radial_wheel_cache() -> bool {
    let open = is_radial_wheel_active();
    RADIAL_WHEEL_CACHED.store(open, Ordering::Relaxed);
    RADIAL_WHEEL_CACHED_US.store(now_us(), Ordering::Release);
    open
}

fn cached_radial_wheel_active() -> bool {
    let last = RADIAL_WHEEL_CACHED_US.load(Ordering::Acquire);
    if last != 0 && now_us().saturating_sub(last) <= RADIAL_HINT_MAX_AGE_US {
        RADIAL_WHEEL_CACHED.load(Ordering::Relaxed)
    } else {
        is_radial_wheel_active()
    }
}

/// Raw mouse motion (counts), from `WM_INPUT` while the mouse is captured.
pub fn add_motion(dx: i32, dy: i32) {
    if DIRECT_MOUSE_ACTIVE.load(Ordering::Relaxed) {
        CAM_DX.fetch_add(dx, Ordering::Relaxed);
        CAM_DY.fetch_add(dy, Ordering::Relaxed);
    }
}

/// Drops motion not yet given to the camera (the mouse was let go).
pub fn clear_motion() {
    CAM_DX.store(0, Ordering::Relaxed);
    CAM_DY.store(0, Ordering::Relaxed);
}

/// Whether the mouse turns the camera directly now: the hook is in, the
/// title asked for the camera lately, and no weapon / radio wheel is open.
/// Otherwise the mouse goes to the right stick.
pub fn camera_live() -> bool {
    if !DIRECT_MOUSE_ACTIVE.load(Ordering::Relaxed) || mouse::right_stick_mouse_active() {
        return false;
    }
    let last = LAST_LOOK_US.load(Ordering::Relaxed);
    last != 0 && now_us().saturating_sub(last) < LIVE_US && !cached_radial_wheel_active()
}

/// The motion since the last hand-out; repeated for the second camera that
/// asks within [`BLEND_US`]. Motion gathered while the camera was not asked
/// for (menus, the map) is dropped, so the view does not jump afterwards.
fn take_motion(block: usize) -> (i32, i32) {
    let now = now_us();
    let last = LAST_LOOK_US.swap(now, Ordering::Relaxed);
    let mut latch = BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner());
    let (last_block, last_us, last_dx, last_dy) = *latch;
    if block != last_block && last_block != 0 && now.saturating_sub(last_us) < BLEND_US {
        return (last_dx, last_dy);
    }
    let dx = CAM_DX.swap(0, Ordering::AcqRel);
    let dy = CAM_DY.swap(0, Ordering::AcqRel);
    let (dx, dy) = if last == 0 || now.saturating_sub(last) >= LIVE_US { (0, 0) } else { (dx, dy) };
    *latch = (block, now, dx, dy);
    (dx, dy)
}

/// Drains buffered gyro radians for `block`, repeating the same delta to a
/// second look camera blending within [`BLEND_US`], and dropping stale motion
/// accumulated before aiming started.
fn take_gyro_motion(block: usize) -> (f32, f32) {
    let now = now_us();
    let last = LAST_GYRO_LOOK_US.swap(now, Ordering::Relaxed);
    let mut latch = GYRO_BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner());
    let (last_block, last_us, last_dh, last_dp) = *latch;
    if block != last_block && last_block != 0 && now.saturating_sub(last_us) < BLEND_US {
        return (last_dh, last_dp);
    }
    let (dh, dp) = crate::gyro::take_radians();
    let (dh, dp) = if last == 0 || now.saturating_sub(last) >= LIVE_US {
        (0.0, 0.0)
    } else {
        (dh, dp)
    };
    *latch = (block, now, dh, dp);
    (dh, dp)
}

fn clear_gyro_latch() {
    crate::gyro::clear_motion();
    if LAST_GYRO_LOOK_US.load(Ordering::Relaxed) != 0 {
        LAST_GYRO_LOOK_US.store(0, Ordering::Relaxed);
        let mut latch = GYRO_BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner());
        *latch = (0, 0, 0.0, 0.0);
    }
}

unsafe extern "C" fn look_entered(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved volatile registers and stack return slot.
    let regs = unsafe { &mut *regs };
    let block = regs.rcx;
    if !ptr_ok(block) {
        return;
    }
    LOOK_CALLS.with(|c| c.borrow_mut().push((regs.ret, block)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

/// Adds `(dh, dp)` radians to `LookInputBlock` and updates its "looked lately" fields.
///
/// # Safety
/// `block` is a live `LookInputBlock` whose callee just filled `+0x00..+0x98`,
/// and `base + ENGINE_TIME_MS` lies inside mapped `.data`.
unsafe fn inject_look_delta(base: usize, block: u64, dh: f32, dp: f32) {
    if !dh.is_finite() || !dp.is_finite() || (dh == 0.0 && dp == 0.0) {
        return;
    }
    // SAFETY: caller guarantees `block` and `base + ENGINE_TIME_MS` are valid.
    unsafe {
        let heading_ptr = (block as *mut u8).cast::<f32>();
        let pitch_ptr = (block as *mut u8).add(0x04).cast::<f32>();
        let cur_h = heading_ptr.read_unaligned();
        let cur_p = pitch_ptr.read_unaligned();
        heading_ptr.write_unaligned(if cur_h.is_finite() { cur_h + dh } else { dh });
        pitch_ptr.write_unaligned(if cur_p.is_finite() { cur_p + dp } else { dp });
        // The block's "looked lately" fields, as a stick that moved.
        let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
        (block as *mut u8).add(0x8c).cast::<f32>().write_unaligned(1.0);
        (block as *mut u8).add(0x90).cast::<u32>().write_unaligned(now_ms);
        (block as *mut u8).add(0x94).write(1);
    }
}

fn look_camera_live_at(last_any_look_us: u64, now: u64) -> bool {
    last_any_look_us != 0 && now.saturating_sub(last_any_look_us) < GYRO_LIVE_US
}

/// Reads the `(zoom_x, zoom_y)` scale factors filled by `look_pull` at
/// `LookInputBlock+0x30/+0x34`.
///
/// # Safety
/// `block` is a live `LookInputBlock` whose callee just filled `+0x00..+0x38`.
unsafe fn read_block_zoom(block: u64) -> (f32, f32) {
    // SAFETY: caller guarantees `block` is a live `LookInputBlock`.
    unsafe {
        (
            (block as *const u8).add(0x30).cast::<f32>().read_unaligned(),
            (block as *const u8).add(0x34).cast::<f32>().read_unaligned(),
        )
    }
}

/// Core per-frame `look_pull` return handler, factored out so the gyro-off and
/// gyro-on paths can be unit-tested directly against synthetic `LookInputBlock`
/// memory on Windows.
///
/// # Safety
/// `block` is a live `LookInputBlock` (`+0x00..+0x98`), and `base + ENGINE_TIME_MS`
/// lies in readable mapped memory.
#[allow(clippy::too_many_arguments)]
unsafe fn apply_look_returned(
    base: usize,
    block: u64,
    zoom_x: f32,
    zoom_y: f32,
    direct_mouse: bool,
    mouse_captured: bool,
    radial_or_rs_mouse: bool,
    mouse_sens: f32,
    mouse_invert_y: bool,
    gyro_enabled: bool,
    gyro_aiming: bool,
    gyro_sens: f32,
) -> bool {
    let sx = if zoom_x.is_finite() && (0.02..=2.0).contains(&zoom_x) { zoom_x } else { 1.0 };
    let sy = if zoom_y.is_finite() && (0.02..=2.0).contains(&zoom_y) { zoom_y } else { 1.0 };

    let mut total_dh = 0.0f32;
    let mut total_dp = 0.0f32;
    let mut gyro_moved = false;

    // Direct 1:1 mouse camera (`LARP_MOUSE_CAMERA=direct`), unchanged behavior for M&K.
    if direct_mouse {
        if !mouse_captured {
            clear_motion();
            LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        } else if radial_or_rs_mouse {
            clear_motion();
        } else {
            let (dx, dy) = take_motion(block as usize);
            if dx != 0 || dy != 0 {
                // Z up, right handed: mouse right (+dx) turns clockwise (-heading),
                // mouse up (-dy) raises pitch.
                total_dh += -(dx as f32) * mouse_sens * sx;
                total_dp += if mouse_invert_y { dy as f32 } else { -(dy as f32) } * mouse_sens * sy;
            }
        }
    }

    // SDL3 gyro aiming: active whenever the shared supported-aiming predicate holds.
    if gyro_enabled {
        if gyro_aiming {
            let (gh, gp) = take_gyro_motion(block as usize);
            if gh != 0.0 || gp != 0.0 {
                total_dh += gh * gyro_sens * sx;
                total_dp += gp * gyro_sens * sy;
                gyro_moved = true;
            }
        } else {
            clear_gyro_latch();
        }
    }

    if total_dh != 0.0 || total_dp != 0.0 {
        // SAFETY: `block` and `base + ENGINE_TIME_MS` are valid for this live call.
        unsafe { inject_look_delta(base, block, total_dh, total_dp) };
    }
    gyro_moved
}

unsafe extern "C" fn look_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, block)) = LOOK_CALLS.with(|c| c.borrow_mut().pop()) else {
        crate::hook_return_lost("the mouse look hook (mousehook)");
    };
    // SAFETY: `after_code`'s return-address slot on the stack.
    unsafe { *slot = ret };

    let base = BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }

    let direct_mouse = DIRECT_MOUSE_ACTIVE.load(Ordering::Relaxed);
    let gyro_enabled = crate::gyro::enabled();
    if !direct_mouse && !gyro_enabled {
        return;
    }

    let _ = std::panic::catch_unwind(|| {
        // SAFETY: `block` is the live `LookInputBlock` whose callee just filled `+0x00..+0x38`.
        let (zoom_x, zoom_y) = unsafe { read_block_zoom(block) };

        let mouse_captured = direct_mouse && mouse::mouse_captured();
        let radial_or_rs_mouse =
            mouse_captured && (cached_radial_wheel_active() || mouse::right_stick_mouse_active());
        let gyro_aiming = if gyro_enabled {
            LAST_ANY_LOOK_US.store(now_us(), Ordering::Relaxed);
            LAST_ZOOM_X_BITS.store(zoom_x.to_bits(), Ordering::Relaxed);
            LAST_ZOOM_Y_BITS.store(zoom_y.to_bits(), Ordering::Relaxed);
            let aiming = is_supported_gyro_aim_active(base, zoom_x, zoom_y, true);
            crate::gyro::set_aiming_active(aiming);
            aiming
        } else {
            false
        };

        // SAFETY: `block` and `base + ENGINE_TIME_MS` are valid for this live call.
        let gyro_moved = unsafe {
            apply_look_returned(
                base,
                block,
                zoom_x,
                zoom_y,
                direct_mouse,
                mouse_captured,
                radial_or_rs_mouse,
                *CAMERA_SENS * mouse::camera_look_sensitivity(),
                mouse::look_invert_y(),
                gyro_enabled,
                gyro_aiming,
                crate::gyro::sensitivity(),
            )
        };
        if gyro_moved {
            crate::vehicle::note_mouse_motion();
        }
    });
}

/// Whether the HUD component `hash` is shown, from the HUD manager's sorted
/// table (`count` entries at `entries`).
unsafe fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + (mid * 16) as u64;
        // SAFETY: the caller checked `entries` points at a table of `count` entries.
        let entry_hash = unsafe { (entry as *const u32).read_unaligned() };
        match entry_hash.cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                // SAFETY: each pointer is checked before it is read through.
                unsafe {
                    let comp = ((entry + 8) as *const u64).read_unaligned();
                    if !ptr_ok(comp) {
                        return false;
                    }
                    let vtbl = (comp as *const u64).read_unaligned();
                    if !ptr_ok(vtbl)
                        || ((vtbl + 0x28) as *const u64).read_unaligned()
                            != (base + HUD_STD_STATE_VFN) as u64
                    {
                        return false;
                    }
                    if ((comp + 0x3a) as *const u8).read() != 2
                        || ((comp + 0x38) as *const u16).read_unaligned() != 0
                    {
                        return false;
                    }
                    let vis = ((comp + 0x34) as *const u32).read_unaligned();
                    return (vis & 2) != 0 || (vis & 1) == 0;
                }
            }
        }
    }
    false
}

/// The HUD table, when it is there: `(entries, count)`.
unsafe fn hud_table(base: usize) -> Option<(u64, usize)> {
    // SAFETY: `base + UI_HUD_MGR` lies in the known build's `.data`; the
    // manager is checked before it is read through.
    unsafe {
        let mgr = ((base + UI_HUD_MGR) as *const u64).read_unaligned();
        if !ptr_ok(mgr) {
            return None;
        }
        let entries = ((mgr + 0x20) as *const u64).read_unaligned();
        let count = ((mgr + 0x28) as *const u16).read_unaligned() as usize;
        ((1..=4096).contains(&count) && ptr_ok(entries)).then_some((entries, count))
    }
}

/// Whether the title shows its weapon / equipment / radio wheel
/// (`hud_quick_select`), and no pause or shop menu. Only with the direct
/// mouse camera, as before the look hook was also placed for gyro aiming:
/// for everyone else the mouse input path sees no wheel, as it did.
pub fn is_radial_wheel_active() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !DIRECT_MOUSE_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    // SAFETY: `BASE` is set only for the known build; the RVAs lie in its `.data`.
    unsafe {
        if *((base + UI_FRONTEND_ACTIVE) as *const u8) != 0
            || *((base + USER_PAUSE) as *const u8) != 0
            || *((base + MENU_PAUSE) as *const u8) != 0
            || *((base + SYS_PAUSE) as *const u8) != 0
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return false;
        }
        if let Some((entries, count)) = hud_table(base) {
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU)
                || hud_comp_visible(base, entries, count, HUD_SHOP_MENU)
            {
                return false;
            }
            return hud_comp_visible(base, entries, count, HUD_QUICK_SELECT);
        }
    }
    false
}

/// Whether `len` bytes at `at` are committed, readable memory (`VirtualQuery`):
/// for reads indexed by the title's own data, whose bounds are not known.
fn readable(at: u64, len: u64) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
        PAGE_WRITECOPY, VirtualQuery,
    };
    const READABLE_PROTECT: u32 = PAGE_READONLY
        | PAGE_READWRITE
        | PAGE_WRITECOPY
        | PAGE_EXECUTE_READ
        | PAGE_EXECUTE_READWRITE
        | PAGE_EXECUTE_WRITECOPY;

    if at < 0x1_0000 || (at >> 47) != 0 {
        return false;
    }
    // SAFETY: a plain C struct, all-zero valid.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of our own address space into a local of the right size.
    let got = unsafe {
        VirtualQuery(
            at as *const std::ffi::c_void,
            &mut info,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    let end = (info.BaseAddress as u64).saturating_add(info.RegionSize as u64);
    got != 0
        && info.State == MEM_COMMIT
        && (info.Protect & (PAGE_NOACCESS | PAGE_GUARD)) == 0
        && (info.Protect & READABLE_PROTECT) != 0
        && at.checked_add(len).is_some_and(|e| e <= end)
}

fn is_camera_zoomed(zoom_x: f32, zoom_y: f32) -> bool {
    (zoom_x.is_finite() && zoom_x > 0.02 && zoom_x < 0.99)
        || (zoom_y.is_finite() && zoom_y > 0.02 && zoom_y < 0.99)
}

/// Checks whether the reticle HUD slot is suppressed (cutscene / hidden HUD)
/// via `HUD_VISIBILITY_MGR+0x08` indexed by `ReticleDataModel+0x19c`
/// (`0x140bbb2ac..0x140bbb2d4`). Only called when an unzoomed aiming signal is
/// already active so idle non-aiming frames perform zero `VirtualQuery` syscalls.
///
/// # Safety
/// `reticle_model` must have passed [`ptr_ok`] and point to a live
/// `ReticleDataModel`; `hud_vis_mgr` must either fail [`ptr_ok`] or point to
/// the title's HUD visibility manager.
unsafe fn reticle_hud_suppressed(reticle_model: u64, hud_vis_mgr: u64) -> bool {
    if !ptr_ok(hud_vis_mgr) {
        return false;
    }
    // SAFETY: pointers validated with `ptr_ok`; indexed flag verified with `readable`.
    unsafe {
        let slots = ((hud_vis_mgr + 0x08) as *const u64).read_unaligned();
        let slot_idx =
            ((reticle_model + RETICLE_HUD_SLOT_AT as u64) as *const u32).read_unaligned() as u64;
        let flag = slots.wrapping_add(slot_idx * 8 + 4);
        ptr_ok(slots)
            && slot_idx < 4096
            && readable(flag, 4)
            && (flag as *const u32).read_unaligned() != 0
    }
}

/// Validates and reads the title's reticle / aiming state from `ReticleDataModel*`,
/// HUD visibility table (`HUD_VISIBILITY_MGR`), camera zoom scale, and the
/// vehicle drive-by aiming signal (`vehicle::ped_vehicle_driveby_aiming_in`).
///
/// # Safety
/// Every non-zero pointer passed in must either fail [`ptr_ok`] or point to valid
/// memory with the title's build 1.0.2.1 `ReticleDataModel` / HUD visibility layout.
#[cfg(test)]
unsafe fn reticle_aiming_from_ptrs(
    reticle_model: u64,
    hud_vis_mgr: u64,
    zoom_x: f32,
    zoom_y: f32,
    vehicle_driveby_aiming: bool,
) -> bool {
    // Any zoomed camera (sniper scope, binoculars, camera viewfinder, zoomed ADS)
    // activates gyro even if the standard weapon reticle HUD slot is hidden.
    if is_camera_zoomed(zoom_x, zoom_y) {
        return true;
    }

    if !ptr_ok(reticle_model) {
        return false;
    }

    // SAFETY: `reticle_model` passed `ptr_ok` and points to the title's
    // `ReticleDataModel` (updated every frame by `0x140bbb140`).
    unsafe {
        let aiming = vehicle_driveby_aiming
            || ((reticle_model + RETICLE_IS_AIMING_AT as u64) as *const u8).read() != 0
            || ((reticle_model + RETICLE_TYPE_HASH_AT as u64) as *const u32).read_unaligned()
                == SNIPER_RETICLE_HASH;
        aiming && !reticle_hud_suppressed(reticle_model, hud_vis_mgr)
    }
}

/// Shared supported-aiming predicate used by both the `look_pull` camera hook
/// and the Free Aim targeting override (`gyro::free_aim_override_active`).
///
/// Requires the look camera path to be live (`camera_live`), active gameplay
/// (no F10 menu, pipeline hold, map, frontend, pause, shop, or radial wheel),
/// and an active aiming state (zoomed camera, on-foot reticle aiming, mounted
/// turret aiming, or vehicle drive-by aiming). Any unsupported camera that
/// does not run `look_pull` makes `camera_live` false, disabling both gyro
/// injection and the Free Aim override.
///
/// Ordered cheapest-first so idle non-aiming frames perform zero HUD table
/// binary searches and zero `VirtualQuery` syscalls.
///
/// # Safety
/// `base` must be 0 or point to a validated build 1.0.2.1 image (or a
/// synthetic test arena covering the `.data` slots read here).
unsafe fn is_supported_gyro_aim_active_in(
    base: usize,
    zoom_x: f32,
    zoom_y: f32,
    camera_live: bool,
    menu_open: bool,
    holding_input: bool,
    map_active: bool,
) -> bool {
    if base == 0 || !camera_live || menu_open || holding_input || map_active {
        return false;
    }
    // SAFETY: `base` is validated for build 1.0.2.1 (or a test arena); RVAs lie in `.data`.
    unsafe {
        if *((base + UI_FRONTEND_ACTIVE) as *const u8) != 0
            || *((base + USER_PAUSE) as *const u8) != 0
            || *((base + MENU_PAUSE) as *const u8) != 0
            || *((base + SYS_PAUSE) as *const u8) != 0
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return false;
        }

        let zoomed = is_camera_zoomed(zoom_x, zoom_y);
        let reticle_model = if zoomed {
            0
        } else {
            let model = ((base + RETICLE_DATA_MODEL) as *const u64).read_unaligned();
            if !ptr_ok(model) {
                return false;
            }
            // `+0x71` (`sfIsAiming`): ped targeting (`0x14520f7a0`), on-foot aiming
            // (`0x144edd090`), mounted turrets (`0x140c92020`).
            // `+0x38` (`sfSetReticleType`): sniper scope reticle (`0x94638209`) during bolt/reload.
            // Fallback: armed in vehicle under gameplay camera (`ped_vehicle_driveby_aiming_in`).
            let aiming = ((model + RETICLE_IS_AIMING_AT as u64) as *const u8).read() != 0
                || ((model + RETICLE_TYPE_HASH_AT as u64) as *const u32).read_unaligned()
                    == SNIPER_RETICLE_HASH
                || crate::vehicle::ped_vehicle_driveby_aiming_in(base);
            if !aiming {
                return false;
            }
            model
        };

        // Only walk the HUD table / query HUD suppression once an aiming signal is live.
        if let Some((entries, count)) = hud_table(base)
            && (hud_comp_visible(base, entries, count, HUD_PAUSE_MENU)
                || hud_comp_visible(base, entries, count, HUD_SHOP_MENU)
                || hud_comp_visible(base, entries, count, HUD_QUICK_SELECT))
        {
            return false;
        }
        if !zoomed {
            let hud_vis_mgr = ((base + HUD_VISIBILITY_MGR) as *const u64).read_unaligned();
            if reticle_hud_suppressed(reticle_model, hud_vis_mgr) {
                return false;
            }
        }
        true
    }
}

fn is_supported_gyro_aim_active(base: usize, zoom_x: f32, zoom_y: f32, camera_live: bool) -> bool {
    // SAFETY: `base` is set only for build 1.0.2.1 after prologue validation.
    unsafe {
        is_supported_gyro_aim_active_in(
            base,
            zoom_x,
            zoom_y,
            camera_live,
            crate::settings::is_open(),
            larp_gpu::pipeline::holding_input(),
            crate::mapmouse::is_map_active(),
        )
    }
}

/// Re-evaluates the shared supported-aiming predicate from the title's live
/// state (including `look_pull` liveness) and updates `gyro::set_aiming_active`.
///
/// Called from `settings::asking` each frame while gyro Free Aim is enabled or
/// restoring, so transitions to pause/menus/map/wheel/cutscenes/unsupported
/// cameras (where `look_pull` stops running) immediately clear the override
/// and restore the player's targeting.
pub fn refresh_gyro_aim_state() -> bool {
    let base = BASE.load(Ordering::Acquire);
    let gyro_on = crate::gyro::enabled();
    let aiming = if base != 0 && gyro_on {
        let camera_live = look_camera_live_at(LAST_ANY_LOOK_US.load(Ordering::Relaxed), now_us());
        if camera_live {
            let zoom_x = f32::from_bits(LAST_ZOOM_X_BITS.load(Ordering::Relaxed));
            let zoom_y = f32::from_bits(LAST_ZOOM_Y_BITS.load(Ordering::Relaxed));
            is_supported_gyro_aim_active(base, zoom_x, zoom_y, true)
        } else {
            false
        }
    } else {
        false
    };
    crate::gyro::set_aiming_active(aiming);
    if gyro_on && !aiming {
        clear_gyro_latch();
    }
    aiming
}

/// Places the `look_pull` hook on build 1.0.2.1 (when its prologue matches) so
/// direct mouse (`LARP_MOUSE_CAMERA=direct`) and live-toggleable SDL3 gyro
/// aiming both work without requiring a restart.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    let want_mouse = *WANTED;
    let found = bytes(base, LOOK_PULL, LOOK_PULL_PROLOGUE.len());
    if found != LOOK_PULL_PROLOGUE {
        if want_mouse {
            tracing::warn!(
                ?found,
                "mouse camera: the title's look function differs (another build?): the mouse stays on the right stick"
            );
        } else {
            tracing::debug!(
                ?found,
                "look hook: the title's look function differs (another build?); gyro camera injection unavailable"
            );
        }
        return;
    }
    let stub = match callhook::after_stub(look_returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "look hook: after_stub failed; direct mouse / gyro camera unavailable");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` checks the 8-byte prologue again.
    match unsafe { callhook::hook_entry(base + LOOK_PULL, &LOOK_PULL_PROLOGUE, look_entered) } {
        Ok(()) => {
            if want_mouse {
                DIRECT_MOUSE_ACTIVE.store(true, Ordering::Release);
                tracing::info!(
                    at = format_args!("{:#x}", PREFERRED + LOOK_PULL),
                    radians_per_count = *CAMERA_SENS,
                    "mouse camera: direct 1:1 camera hook installed (LARP_MOUSE_CAMERA=direct)"
                );
            } else {
                tracing::info!(
                    at = format_args!("{:#x}", PREFERRED + LOOK_PULL),
                    "look hook: installed for live gyro aiming (mouse camera unchanged)"
                );
            }
        }
        Err(e) => {
            BASE.store(0, Ordering::Release);
            DIRECT_MOUSE_ACTIVE.store(false, Ordering::Release);
            tracing::warn!(error = %e, "look hook: hook not placed; direct mouse / gyro camera unavailable");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_camera_defaults_on_with_stick_opt_out() {
        assert!(parse_direct_camera(None));
        assert!(parse_direct_camera(Some("")));
        assert!(parse_direct_camera(Some("direct")));
        assert!(parse_direct_camera(Some("1")));
        assert!(parse_direct_camera(Some("native")));
        assert!(!parse_direct_camera(Some("stick")));
        assert!(!parse_direct_camera(Some("emulated")));
        assert!(!parse_direct_camera(Some("0")));
        assert!(!parse_direct_camera(Some("off")));
        assert!(!parse_direct_camera(Some("false")));
        assert!(!parse_direct_camera(Some(" OFF ")));
    }

    #[test]
    fn reticle_memory_validation_and_gating() {
        // Synthetic ReticleDataModel (0x200 bytes) and HUD visibility manager
        // (+0x08 -> 8 slots of (id, suppressed)), written only through raw pointers.
        let model: *mut u8 = Box::into_raw(Box::new([0u64; 0x200 / 8])).cast();
        let slots: *mut u32 = Box::into_raw(Box::new([0u32; 16])).cast();
        let vis: *mut u64 = Box::into_raw(Box::new([0u64; 4])).cast();
        let (model_ptr, vis_ptr) = (model as u64, vis as u64);
        // SAFETY: our own boxed buffers, in bounds; freed at the end.
        unsafe {
            vis.add(1).write(slots as u64);
            model.add(RETICLE_HUD_SLOT_AT).cast::<u32>().write_unaligned(3);
            let aiming = |on: bool| model.add(RETICLE_IS_AIMING_AT).write(u8::from(on));
            let suppressed = |on: bool| slots.add(3 * 2 + 1).write(u32::from(on));

            // 1. Idle (not aiming, zoom 1.0) -> false.
            assert!(!reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, false));
            // 2. Aiming (sfIsAiming=1, not suppressed) -> true.
            aiming(true);
            assert!(reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, false));
            // 3. Reticle HUD slot suppressed (cutscene / hidden HUD) blocks an
            //    unzoomed reticle (both on-foot and vehicle drive-by) -> false.
            suppressed(true);
            assert!(!reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, false));
            assert!(!reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, true));
            // 4. A zoomed camera (scope / binoculars / viewfinder) aims even when
            //    the reticle HUD slot is hidden.
            assert!(reticle_aiming_from_ptrs(model_ptr, vis_ptr, 0.35, 0.35, false));
            assert!(reticle_aiming_from_ptrs(0, 0, 0.50, 0.50, false));
            // 5. Vehicle drive-by aiming engages when HUD is not suppressed even
            //    if `sfIsAiming` (`+0x71`) stays 0.
            suppressed(false);
            aiming(false);
            assert!(reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, true));
            // 6. The sniper reticle keeps gyro on while `sfIsAiming` clears
            //    (bolt / reload), when the HUD is not suppressed.
            model.add(RETICLE_TYPE_HASH_AT).cast::<u32>().write_unaligned(SNIPER_RETICLE_HASH);
            assert!(reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, false));
            // 7. Not aiming, no sniper reticle, not zoomed -> false.
            model.add(RETICLE_TYPE_HASH_AT).cast::<u32>().write_unaligned(0);
            assert!(!reticle_aiming_from_ptrs(model_ptr, vis_ptr, 1.0, 1.0, false));
            // The suppression flag is read only from committed, readable memory.
            assert!(readable(slots as u64 + 3 * 8 + 4, 4));
            assert!(readable(slots as u64 + 1, 1));
            // `PAGE_NOACCESS` pages are rejected even though they are committed.
            {
                use windows_sys::Win32::System::Memory::{
                    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
                };
                let noaccess =
                    VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_NOACCESS);
                assert!(!noaccess.is_null());
                assert!(!readable(noaccess as u64, 4));
                VirtualFree(noaccess, 0, MEM_RELEASE);
            }
            // 8. Null / unaligned / kernel-space pointers are rejected without dereferencing.
            assert!(!reticle_aiming_from_ptrs(0, vis_ptr, 1.0, 1.0, false));
            assert!(!reticle_aiming_from_ptrs(0, vis_ptr, 1.0, 1.0, true));
            assert!(!reticle_aiming_from_ptrs(0x123, vis_ptr, 1.0, 1.0, false));
            assert!(!reticle_aiming_from_ptrs(model_ptr + 1, vis_ptr, 1.0, 1.0, false));
            assert!(!reticle_aiming_from_ptrs(u64::MAX, u64::MAX, 1.0, 1.0, false));
            assert!(!readable(0, 4) && !readable(u64::MAX - 2, 4));

            drop(Box::from_raw(model.cast::<[u64; 0x200 / 8]>()));
            drop(Box::from_raw(slots.cast::<[u32; 16]>()));
            drop(Box::from_raw(vis.cast::<[u64; 4]>()));
        }
    }

    struct TestArena {
        ptr: *mut u8,
    }

    impl TestArena {
        fn new(size: usize) -> Self {
            use windows_sys::Win32::System::Memory::{
                MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc,
            };
            // SAFETY: OS virtual memory allocation of zeroed demand-paged pages.
            let ptr = unsafe {
                VirtualAlloc(std::ptr::null(), size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE)
            }
            .cast::<u8>();
            assert!(!ptr.is_null(), "VirtualAlloc failed for synthetic test arena");
            Self { ptr }
        }

        fn base(&self) -> usize {
            self.ptr as usize
        }

        unsafe fn write_u8(&self, off: usize, val: u8) {
            unsafe { self.ptr.add(off).write(val) };
        }

        unsafe fn write_u32(&self, off: usize, val: u32) {
            unsafe { self.ptr.add(off).cast::<u32>().write_unaligned(val) };
        }

        unsafe fn write_u64(&self, off: usize, val: u64) {
            unsafe { self.ptr.add(off).cast::<u64>().write_unaligned(val) };
        }
    }

    impl Drop for TestArena {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
            // SAFETY: paired with `VirtualAlloc` above.
            unsafe {
                VirtualFree(self.ptr.cast(), 0, MEM_RELEASE);
            }
        }
    }

    #[test]
    fn supported_gyro_aim_predicate_covers_vehicle_menu_and_non_aiming_transitions() {
        const PED_COMP_STRIDE: usize = 0x0abb_eecc;
        const PED_COMP_MAP: usize = 0x0abb_eed8;
        const PED_COMP_POOLS: usize = 0x0abb_eee8;
        const COMP_STRIDE: usize = 0x50;
        const PED_HANDLE: u32 = 0x0006_0001; // type=3 (ped), ent_idx=1
        const PISTOL_HASH: u32 = 0x1b06_d571;
        const UNARMED_HASH: u32 = 0xa271_9263;

        let arena = TestArena::new(0x0abc_0000);
        let base = arena.base();

        // Synthetic entities, reticle, HUD visibility, HUD manager, and ECS tables.
        let mut player = vec![0u8; 0x100];
        player[0x30] = 3; // ENTITY_TYPE_PED
        player[0x9c..0xa0].copy_from_slice(&PED_HANDLE.to_ne_bytes());

        let mut veh = vec![0u8; 0x100];
        veh[0x30] = 2; // ENTITY_TYPE_VEHICLE

        let mut comp_47 = vec![0u8; 0x900];
        let mut comp_4b = vec![0u8; 0x1720];
        comp_4b[0x1714..0x1718].copy_from_slice(&UNARMED_HASH.to_ne_bytes());

        // ECS map: ent_idx=1 -> slots 0 for components 0x47, 0x4b; 0xffff elsewhere.
        let mut comp_map = vec![0xffffu16; COMP_STRIDE * 2];
        comp_map[COMP_STRIDE + 0x47] = 0;
        comp_map[COMP_STRIDE + 0x4b] = 0;

        let mut comp_pools = vec![0u64; COMP_STRIDE * 2];
        comp_pools[0x47 * 2] = comp_47.as_ptr() as u64;
        comp_pools[0x47 * 2 + 1] = comp_47.len() as u64;
        comp_pools[0x4b * 2] = comp_4b.as_ptr() as u64;
        comp_pools[0x4b * 2 + 1] = comp_4b.len() as u64;

        let mut reticle_model = vec![0u8; 0x200];
        reticle_model[RETICLE_HUD_SLOT_AT..RETICLE_HUD_SLOT_AT + 4]
            .copy_from_slice(&2u32.to_ne_bytes());
        let mut vis_slots = vec![0u32; 16];
        let mut vis_mgr = vec![0u64; 4];
        vis_mgr[1] = vis_slots.as_ptr() as u64;

        // HUD table with sorted entries: HUD_PAUSE_MENU < HUD_QUICK_SELECT < HUD_SHOP_MENU.
        let mut vtbl = vec![0u64; 8];
        vtbl[5] = (base + HUD_STD_STATE_VFN) as u64; // +0x28
        let make_hud_comp = |visible: bool| {
            let mut c = vec![0u8; 0x40];
            c[0..8].copy_from_slice(&(vtbl.as_ptr() as u64).to_ne_bytes());
            c[0x34..0x38].copy_from_slice(&(if visible { 2u32 } else { 1u32 }).to_ne_bytes());
            c[0x38..0x3a].copy_from_slice(&0u16.to_ne_bytes());
            c[0x3a] = 2;
            c
        };
        let mut hud_pause = make_hud_comp(false);
        let mut hud_wheel = make_hud_comp(false);
        let mut hud_shop = make_hud_comp(false);
        let mut hud_entries = [0u8; 3 * 16];
        let write_entry = |buf: &mut [u8], idx: usize, hash: u32, ptr: u64| {
            let off = idx * 16;
            buf[off..off + 4].copy_from_slice(&hash.to_ne_bytes());
            buf[off + 8..off + 16].copy_from_slice(&ptr.to_ne_bytes());
        };
        write_entry(&mut hud_entries, 0, HUD_PAUSE_MENU, hud_pause.as_ptr() as u64);
        write_entry(&mut hud_entries, 1, HUD_QUICK_SELECT, hud_wheel.as_ptr() as u64);
        write_entry(&mut hud_entries, 2, HUD_SHOP_MENU, hud_shop.as_ptr() as u64);
        let mut hud_mgr = vec![0u8; 0x40];
        hud_mgr[0x20..0x28].copy_from_slice(&(hud_entries.as_ptr() as u64).to_ne_bytes());
        hud_mgr[0x28..0x2a].copy_from_slice(&3u16.to_ne_bytes());

        // SAFETY: all buffers live until the end of this function and match 1.0.2.1 layout.
        unsafe {
            arena.write_u64(LOCAL_PLAYER, player.as_ptr() as u64);
            arena.write_u64(RETICLE_DATA_MODEL, reticle_model.as_ptr() as u64);
            arena.write_u64(HUD_VISIBILITY_MGR, vis_mgr.as_ptr() as u64);
            arena.write_u64(UI_HUD_MGR, hud_mgr.as_ptr() as u64);
            arena.write_u32(PED_COMP_STRIDE, COMP_STRIDE as u32);
            arena.write_u64(PED_COMP_MAP, comp_map.as_ptr() as u64);
            arena.write_u64(PED_COMP_POOLS, comp_pools.as_ptr() as u64);

            let eval = |cam_live: bool, menu: bool, hold: bool, map: bool| {
                is_supported_gyro_aim_active_in(base, 1.0, 1.0, cam_live, menu, hold, map)
            };

            // 1. On foot idle -> false.
            assert!(!eval(true, false, false, false));

            // 2. On foot aiming (`sfIsAiming=1`) -> true.
            reticle_model[RETICLE_IS_AIMING_AT] = 1;
            assert!(eval(true, false, false, false));

            // 3. Menu / pause / map / wheel / shop / F10 / missing-player transitions immediately return false.
            assert!(!eval(true, true, false, false)); // F10 menu
            assert!(!eval(true, false, true, false)); // pipeline holding input
            assert!(!eval(true, false, false, true)); // pause map
            assert!(!eval(false, false, false, false)); // look_pull camera not live

            arena.write_u8(USER_PAUSE, 1);
            assert!(!eval(true, false, false, false));
            arena.write_u8(USER_PAUSE, 0);

            arena.write_u8(MENU_PAUSE, 1);
            assert!(!eval(true, false, false, false));
            arena.write_u8(MENU_PAUSE, 0);

            arena.write_u8(SYS_PAUSE, 1);
            assert!(!eval(true, false, false, false));
            arena.write_u8(SYS_PAUSE, 0);

            arena.write_u8(UI_FRONTEND_ACTIVE, 1);
            assert!(!eval(true, false, false, false));
            arena.write_u8(UI_FRONTEND_ACTIVE, 0);

            arena.write_u64(LOCAL_PLAYER, 0);
            assert!(!eval(true, false, false, false));
            arena.write_u64(LOCAL_PLAYER, player.as_ptr() as u64);

            hud_pause[0x34..0x38].copy_from_slice(&2u32.to_ne_bytes());
            assert!(!eval(true, false, false, false));
            hud_pause[0x34..0x38].copy_from_slice(&1u32.to_ne_bytes());

            hud_shop[0x34..0x38].copy_from_slice(&2u32.to_ne_bytes());
            assert!(!eval(true, false, false, false));
            hud_shop[0x34..0x38].copy_from_slice(&1u32.to_ne_bytes());

            hud_wheel[0x34..0x38].copy_from_slice(&2u32.to_ne_bytes());
            assert!(!eval(true, false, false, false));
            hud_wheel[0x34..0x38].copy_from_slice(&1u32.to_ne_bytes());

            // 4. Release aim on foot -> false.
            reticle_model[RETICLE_IS_AIMING_AT] = 0;
            assert!(!eval(true, false, false, false));

            // 5. Enter vehicle (driving normally, unarmed) -> false.
            comp_47[0x10..0x14].copy_from_slice(&0x20u32.to_ne_bytes());
            comp_47[0x898..0x8a0].copy_from_slice(&(veh.as_ptr() as u64).to_ne_bytes());
            assert!(!eval(true, false, false, false));

            // 6. Vehicle drive-by aiming (gun drawn in vehicle) -> true
            //    even though `ReticleDataModel+0x71` (`sfIsAiming`) stays 0!
            comp_4b[0x1714..0x1718].copy_from_slice(&PISTOL_HASH.to_ne_bytes());
            assert!(eval(true, false, false, false));

            // 7. Unsupported vehicle camera (look_pull not live) -> false.
            assert!(!eval(false, false, false, false));

            // 8. Cutscene / suppressed reticle HUD in vehicle -> false.
            vis_slots[2 * 2 + 1] = 1;
            assert!(!eval(true, false, false, false));
            vis_slots[2 * 2 + 1] = 0;
            assert!(eval(true, false, false, false));

            // 9. Pause / radial wheel / stow or timeout back to unarmed -> false.
            hud_wheel[0x34..0x38].copy_from_slice(&2u32.to_ne_bytes());
            assert!(!eval(true, false, false, false));
            hud_wheel[0x34..0x38].copy_from_slice(&1u32.to_ne_bytes());
            comp_4b[0x1714..0x1718].copy_from_slice(&UNARMED_HASH.to_ne_bytes());
            assert!(!eval(true, false, false, false));
        }

        // Hitch-tolerant liveness helper boundary check.
        assert!(!look_camera_live_at(0, 50_000));
        assert!(look_camera_live_at(100_000, 100_000 + LIVE_US + 50_000));
        assert!(look_camera_live_at(100_000, 100_000 + GYRO_LIVE_US - 1));
        assert!(!look_camera_live_at(100_000, 100_000 + GYRO_LIVE_US));
    }

    #[test]
    fn look_hook_gyro_off_path_preserves_windows_behavior() {
        let _guard = crate::gyro::TEST_GYRO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let arena = TestArena::new(ENGINE_TIME_MS + 16);
        let base = arena.base();
        let mut block = [0u8; 0x98];
        let block_ptr = block.as_mut_ptr() as u64;

        let init_block = |blk: &mut [u8; 0x98], h: f32, p: f32, zx: f32, zy: f32| {
            blk.fill(0);
            blk[0x00..0x04].copy_from_slice(&h.to_ne_bytes());
            blk[0x04..0x08].copy_from_slice(&p.to_ne_bytes());
            blk[0x30..0x34].copy_from_slice(&zx.to_ne_bytes());
            blk[0x34..0x38].copy_from_slice(&zy.to_ne_bytes());
        };
        let read_f32 = |blk: &[u8; 0x98], off: usize| {
            f32::from_ne_bytes(blk[off..off + 4].try_into().unwrap())
        };
        let read_u32 = |blk: &[u8; 0x98], off: usize| {
            u32::from_ne_bytes(blk[off..off + 4].try_into().unwrap())
        };

        // SAFETY: `arena` covers `ENGINE_TIME_MS` and `block` is 0x98 bytes.
        unsafe {
            arena.write_u32(ENGINE_TIME_MS, 42_000);

            // 1. Gyro off + direct mouse off (e.g. stick mouse or controller-only on Windows):
            //    even if gyro radians were queued, LookInputBlock is completely untouched,
            //    and `camera_live()` / `is_radial_wheel_active()` stay false.
            DIRECT_MOUSE_ACTIVE.store(false, Ordering::SeqCst);
            BASE.store(0, Ordering::SeqCst);
            assert!(!camera_live());
            assert!(!is_radial_wheel_active());

            init_block(&mut block, 0.25, -0.10, 1.0, 1.0);
            let (zx, zy) = read_block_zoom(block_ptr);
            crate::gyro::clear_motion();
            crate::gyro::add_radians(0.3, -0.2);
            let gyro_moved = apply_look_returned(
                base, block_ptr, zx, zy, false, false, false, 0.0015, false, false, true, 2.0,
            );
            assert!(!gyro_moved);
            assert!((read_f32(&block, 0x00) - 0.25).abs() < 1e-6);
            assert!((read_f32(&block, 0x04) + 0.10).abs() < 1e-6);
            assert_eq!(read_f32(&block, 0x8c), 0.0);
            assert_eq!(read_u32(&block, 0x90), 0);
            assert_eq!(block[0x94], 0);
            // Gyro buffer wasn't even drained when gyro is off.
            let (left_h, left_p) = crate::gyro::take_radians();
            assert!((left_h - 0.3).abs() < 1e-4 && (left_p + 0.2).abs() < 1e-4);

            // 2. Gyro off + direct mouse on: injects ONLY scaled mouse deltas and
            //    updates "looked lately" fields, ignoring any buffered gyro radians.
            clear_motion();
            LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
            *BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0, 0, 0);
            CAM_DX.store(100, Ordering::Relaxed);
            CAM_DY.store(-50, Ordering::Relaxed);
            crate::gyro::add_radians(0.4, 0.4);
            init_block(&mut block, 0.1, 0.2, 0.5, 0.5);
            let (zx, zy) = read_block_zoom(block_ptr);
            let gyro_moved = apply_look_returned(
                base, block_ptr, zx, zy, true, true, false, 0.002, false, false, true, 2.0,
            );
            assert!(!gyro_moved);
            // dh = -100 * 0.002 * 0.5 = -0.1 -> 0.1 + (-0.1) = 0.0
            // dp = -(-50) * 0.002 * 0.5 = +0.05 -> 0.2 + 0.05 = 0.25
            assert!((read_f32(&block, 0x00) - 0.0).abs() < 1e-5);
            assert!((read_f32(&block, 0x04) - 0.25).abs() < 1e-5);
            assert_eq!(read_f32(&block, 0x8c), 1.0);
            assert_eq!(read_u32(&block, 0x90), 42_000);
            assert_eq!(block[0x94], 1);
            // Buffered gyro motion remained untouched on the gyro-off path.
            let (left_h, left_p) = crate::gyro::take_radians();
            assert!((left_h - 0.4).abs() < 1e-4 && (left_p - 0.4).abs() < 1e-4);

            // 3. Gyro on + not aiming -> LookInputBlock untouched and gyro latch cleared.
            crate::gyro::add_radians(0.2, -0.1);
            init_block(&mut block, 0.5, -0.2, 1.0, 1.0);
            let (zx, zy) = read_block_zoom(block_ptr);
            let gyro_moved = apply_look_returned(
                base, block_ptr, zx, zy, false, false, false, 0.0015, false, true, false, 2.0,
            );
            assert!(!gyro_moved);
            assert!((read_f32(&block, 0x00) - 0.5).abs() < 1e-6);
            assert!((read_f32(&block, 0x04) + 0.2).abs() < 1e-6);
            assert_eq!(crate::gyro::take_radians(), (0.0, 0.0));

            // 4. Gyro on + aiming (warmed latch) -> injects scaled gyro delta.
            LAST_GYRO_LOOK_US.store(now_us(), Ordering::Relaxed);
            *GYRO_BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0, 0.0, 0.0);
            crate::gyro::add_radians(0.05, -0.02);
            init_block(&mut block, 0.1, 0.1, 0.5, 0.5);
            let (zx, zy) = read_block_zoom(block_ptr);
            let gyro_moved = apply_look_returned(
                base, block_ptr, zx, zy, false, false, false, 0.0015, false, true, true, 2.0,
            );
            assert!(gyro_moved);
            // dh = 0.05 * 2.0 * 0.5 = +0.05 -> 0.15
            // dp = -0.02 * 2.0 * 0.5 = -0.02 -> 0.08
            assert!((read_f32(&block, 0x00) - 0.15).abs() < 1e-4);
            assert!((read_f32(&block, 0x04) - 0.08).abs() < 1e-4);
            assert_eq!(read_u32(&block, 0x90), 42_000);
            assert_eq!(block[0x94], 1);

            clear_gyro_latch();
            clear_motion();
        }
    }
}
