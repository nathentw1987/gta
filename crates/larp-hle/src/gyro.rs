//! Controller gyroscope aiming state, player-space orientation math, and
//! lock-free radian accumulation.
//!
//! Any sensor backend ([`SensorBackend`], currently SDL3 in
//! `modules::gameinput::sdl` and extensible to native HID backends such as
//! PlayStation DualSense/DS4) reads angular velocity (`rad/s`) and optional
//! proper acceleration (`m/s^2`), feeds samples through [`GyroProcessor`], and
//! accumulates radian deltas via [`add_radians_from`]. The camera hook
//! (`mousehook::look_returned`) drains those deltas into the title's
//! `LookInputBlock` whenever the shared aiming predicate holds.
//!
//! Sign convention (right-handed gamepad frame vs. title `LookInputBlock`):
//! - `+X` is right -> rotation around `+X` pitches UP (`+dPitch`).
//! - `+Y` is up -> rotation around `+Y` yaws LEFT (`+dHeading`, CCW).
//! - `+Z` is out toward the player -> roll CCW (left side down).
//! - Proper acceleration points UP (anti-gravity) when stationary, so
//!   projecting angular velocity onto the smoothed unit gravity direction
//!   `dot(gyro, g_hat)` yields player-space yaw (`+dHeading` = turn left) at
//!   any controller tilt angle, from upright to flat on a lap.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

/// Fixed-point scale for atomic radian accumulation (1 unit = 1 micro-radian).
const RAD_SCALE: f64 = 1_000_000.0;
/// Maximum single-sample integration step (50 ms) to prevent huge jumps after stalls.
const MAX_DT_S: f32 = 0.05;
/// Maximum radian delta accepted from a single sensor step (~43 deg).
const MAX_STEP_RAD: f32 = 0.75;
/// Maximum buffered radians per axis (~86 deg) to clamp stale accumulation.
const MAX_ACCUM_URAD: i64 = 1_500_000;
/// Stillness angular speed deadband (rad/s, ~0.86 deg/s) to suppress sensor noise drift.
const NOISE_FLOOR_RAD_S: f32 = 0.015;
/// Gravity low-pass filter time constant (seconds).
const GRAVITY_TAU_S: f32 = 0.20;
/// Nominal Earth gravity (m/s^2).
const EARTH_G: f32 = 9.80665;
/// Valid accelerometer magnitude band (0.5 g .. 1.5 g) for updating the gravity estimate.
const MIN_GRAVITY_MAG: f32 = 0.5 * EARTH_G;
const MAX_GRAVITY_MAG: f32 = 1.5 * EARTH_G;

/// Default gyro sensitivity multiplier (1.0 = natural 1:1 radian scale, 2.0 = comfortable aiming default).
pub const DEFAULT_SENSITIVITY: f32 = 2.0;
/// Allowed sensitivity multiplier bounds.
pub const MIN_SENSITIVITY: f32 = 0.25;
pub const MAX_SENSITIVITY: f32 = 5.0;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SENS_BITS: AtomicU32 = AtomicU32::new(DEFAULT_SENSITIVITY.to_bits());
static FREE_AIM: AtomicBool = AtomicBool::new(true);
static INVERT_Y_ENV: LazyLock<bool> = LazyLock::new(|| {
    std::env::var("LARP_GYRO_INVERT_Y").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        )
    })
});

/// Accumulated heading and pitch deltas in micro-radians.
static ACCUM_HEADING: AtomicI64 = AtomicI64::new(0);
static ACCUM_PITCH: AtomicI64 = AtomicI64::new(0);

/// Sensor provider feeding gyroscope/accelerometer data into [`add_radians_from`].
///
/// Ordered by priority (lower discriminant wins): when a higher-priority
/// native backend (e.g. PlayStation HID) has active sensors, lower-priority
/// fallback backends (e.g. SDL3) are automatically superseded so the same
/// controller is never double-integrated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SensorBackend {
    /// Native controller HID sensor stream (e.g. DualSense / DualShock 4 HID).
    NativeHid = 0,
    /// SDL3 gamepad sensor backend (`SDL3.dll`).
    Sdl3 = 1,
}

impl SensorBackend {
    const COUNT: usize = 2;

    const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::NativeHid),
            1 => Some(Self::Sdl3),
            _ => None,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }

    const fn label(self) -> &'static str {
        match self {
            Self::NativeHid => "native HID",
            Self::Sdl3 => "SDL3",
        }
    }
}

const NO_ACTIVE_BACKEND: u8 = u8::MAX;

#[derive(Clone, Default)]
struct BackendSensorStatus {
    available: bool,
    unavailable_reason: Option<&'static str>,
    pad_name: Option<String>,
    has_accel: bool,
    sensors_active: bool,
    /// Backend refused to turn the pad's gyro on.
    refused: bool,
}

const EMPTY_BACKEND_STATUS: BackendSensorStatus = BackendSensorStatus {
    available: false,
    unavailable_reason: None,
    pad_name: None,
    has_accel: false,
    sensors_active: false,
    refused: false,
};

static SENSOR_STATUS: Mutex<[BackendSensorStatus; SensorBackend::COUNT]> =
    Mutex::new([EMPTY_BACKEND_STATUS; SensorBackend::COUNT]);
/// Highest-priority [`SensorBackend`] currently reporting `sensors_active = true`,
/// or [`NO_ACTIVE_BACKEND`] when none is active.
static ACTIVE_BACKEND: AtomicU8 = AtomicU8::new(NO_ACTIVE_BACKEND);

/// Whether gyro aiming is currently enabled.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Enables or disables gyro aiming at runtime.
pub fn set_enabled(on: bool) {
    let mut was = false;
    reask_if_override_changes(|| {
        was = ENABLED.swap(on, Ordering::AcqRel);
        if !on {
            clear_motion();
            AIMING_ACTIVE.store(false, Ordering::Release);
        }
    });
    if was != on {
        tracing::info!(enabled = on, "gyro aim: {}", if on { "on" } else { "off" });
    }
}

/// Current gyro sensitivity multiplier.
pub fn sensitivity() -> f32 {
    f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
}

/// Sets the gyro sensitivity multiplier at runtime.
pub fn set_sensitivity(sens: f32) {
    let clamped = if sens.is_finite() {
        sens.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
    } else {
        DEFAULT_SENSITIVITY
    };
    SENS_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Whether console auto-aim / lock-on should be disabled (Free Aim forced) while gyro aim is on.
pub fn free_aim() -> bool {
    FREE_AIM.load(Ordering::Acquire)
}

/// Sets whether Free Aim is forced while gyro aim is enabled.
pub fn set_free_aim(on: bool) {
    reask_if_override_changes(|| {
        FREE_AIM.store(on, Ordering::Release);
    });
}

/// A gyro pad's sensors are on (gyro aiming enabled and a pad with a gyro
/// found): mirrored from [`SENSOR_STATUS`] for the settings thread.
static SENSORS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// The look hook's supported-aiming predicate (`mousehook`) holds: the gyro
/// camera path is live and the player is aiming on foot or from a vehicle,
/// with no menu, map, pause or wheel open. Written by `mousehook` only.
static AIMING_ACTIVE: AtomicBool = AtomicBool::new(false);

/// The override rule, kept pure for tests: Free Aim is forced only while gyro
/// aiming is on, asked for, a gyro pad's sensors are on, the look hook is
/// installed, and the gyro is actually moving the camera (the look hook's
/// aiming predicate).
fn free_aim_override_should_be_active(
    enabled: bool,
    free_aim: bool,
    sensors_active: bool,
    hook_installed: bool,
    aiming_active: bool,
) -> bool {
    enabled && free_aim && sensors_active && hook_installed && aiming_active
}

/// Whether the Free Aim / auto-aim-off override should currently be active in
/// the title: gyro aiming on, Free Aim asked for, a gyro pad's sensors on, the
/// look hook installed, and the player aiming where the gyro moves the camera
/// ([`set_aiming_active`]). Otherwise the player keeps their own targeting and
/// aim assist.
pub fn free_aim_override_active() -> bool {
    free_aim_override_should_be_active(
        enabled(),
        free_aim(),
        SENSORS_ACTIVE.load(Ordering::Acquire),
        crate::mousehook::look_hook_installed(),
        AIMING_ACTIVE.load(Ordering::Acquire),
    )
}

/// Runs `change`; when it flips [`free_aim_override_active`], asks the
/// settings hook to apply the override (or restore the player's targeting).
fn reask_if_override_changes(change: impl FnOnce()) {
    let before = free_aim_override_active();
    change();
    if free_aim_override_active() != before {
        crate::settings::queue_reask();
    }
}

/// Records the look hook's supported-aiming predicate (`mousehook`); the
/// player's targeting is restored as soon as it turns false.
pub fn set_aiming_active(active: bool) {
    let active = active && enabled();
    if AIMING_ACTIVE.load(Ordering::Acquire) == active {
        return;
    }
    reask_if_override_changes(|| {
        AIMING_ACTIVE.store(active, Ordering::Release);
    });
}

/// Whether the look hook last saw the player aiming where gyro applies.
pub fn aiming_active() -> bool {
    AIMING_ACTIVE.load(Ordering::Acquire)
}

/// Whether gyro vertical pitch is inverted (`LARP_GYRO_INVERT_Y=1`).
pub fn invert_y() -> bool {
    *INVERT_Y_ENV
}

fn recompute_active_backend(backends: &[BackendSensorStatus; SensorBackend::COUNT]) -> u8 {
    for (idx, state) in backends.iter().enumerate() {
        if state.available && state.sensors_active {
            return idx as u8;
        }
    }
    NO_ACTIVE_BACKEND
}

/// Applies `mutate` to `SENSOR_STATUS` and atomically publishes `ACTIVE_BACKEND`
/// and `SENSORS_ACTIVE` while holding the lock so concurrent backend threads
/// cannot publish stale ownership, then notifies `settings::queue_reask()`
/// outside the lock if `free_aim_override_active()` flipped.
fn update_backend_status(mutate: impl FnOnce(&mut [BackendSensorStatus; SensorBackend::COUNT])) {
    let reask = {
        let mut all = SENSOR_STATUS.lock().unwrap_or_else(|e| e.into_inner());
        let before = free_aim_override_active();
        mutate(&mut all);
        let active = recompute_active_backend(&all);
        let prev = ACTIVE_BACKEND.swap(active, Ordering::AcqRel);
        if prev != active {
            clear_motion();
        }
        SENSORS_ACTIVE.store(active != NO_ACTIVE_BACKEND, Ordering::Release);
        free_aim_override_active() != before
    };
    if reask {
        crate::settings::queue_reask();
    }
}

/// Returns the highest-priority sensor backend currently supplying live gyro samples.
pub fn active_backend() -> Option<SensorBackend> {
    SensorBackend::from_u8(ACTIVE_BACKEND.load(Ordering::Acquire))
}

/// Returns `true` when a strictly higher-priority backend currently has active
/// sensors, allowing fallback backends (e.g. SDL3) to stand down and avoid
/// duplicate sensor polling or double-feeding.
pub fn is_backend_superseded(backend: SensorBackend) -> bool {
    let active = ACTIVE_BACKEND.load(Ordering::Acquire);
    active != NO_ACTIVE_BACKEND && active < backend as u8
}

/// Records whether `backend` initialized and can supply gyro sensors.
pub fn set_backend_available(
    backend: SensorBackend,
    available: bool,
    unavailable_reason: Option<&'static str>,
) {
    update_backend_status(|all| {
        let s = &mut all[backend.index()];
        s.available = available;
        s.unavailable_reason = unavailable_reason;
        if !available {
            s.pad_name = None;
            s.has_accel = false;
            s.sensors_active = false;
            s.refused = false;
        }
    });
}

/// Updates the active gyro-capable controller status reported by `backend`.
pub fn set_backend_sensor_state(
    backend: SensorBackend,
    pad_name: Option<String>,
    has_accel: bool,
    sensors_active: bool,
    refused: bool,
) {
    update_backend_status(|all| {
        let s = &mut all[backend.index()];
        s.pad_name = pad_name;
        s.has_accel = has_accel;
        s.sensors_active = sensors_active;
        s.refused = refused;
    });
}

/// Live status line shown in the F10 settings menu for `gyro_aim`.
pub fn status() -> String {
    let all = SENSOR_STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if !enabled() {
        for s in all.iter() {
            if let Some(name) = &s.pad_name {
                return format!("off — gyro ready on {name}");
            }
        }
        return String::new();
    }
    if !crate::mousehook::look_hook_installed() {
        return "unavailable: this game build's camera is not supported (1.0.2.1 only)".to_owned();
    }
    // 1. Highest-priority backend with active sensors.
    for (idx, s) in all.iter().enumerate() {
        if s.available && s.sensors_active {
            let name = s.pad_name.as_deref().unwrap_or("controller");
            let mode = if s.has_accel {
                "player-space yaw"
            } else {
                "local yaw"
            };
            return match SensorBackend::from_u8(idx as u8) {
                Some(SensorBackend::NativeHid) => format!("active on {name} ({mode}, native HID)"),
                _ => format!("active on {name} ({mode})"),
            };
        }
    }
    // 2. Any available backend that detected a gyro-capable pad (enabling or refused).
    for (idx, s) in all.iter().enumerate() {
        if !s.available {
            continue;
        }
        let Some(name) = &s.pad_name else {
            continue;
        };
        if s.refused {
            let label = SensorBackend::from_u8(idx as u8).map_or("backend", SensorBackend::label);
            return format!(
                "{label} refused to turn on the gyro of {name} (see the log); switch gyro off and on to retry"
            );
        }
        return format!("detected {name}, enabling gyro sensor...");
    }
    // 3. Any available backend waiting for a gyro-capable pad.
    if let Some((idx, _)) = all.iter().enumerate().find(|(_, s)| s.available) {
        let label = SensorBackend::from_u8(idx as u8).map_or("gyro", SensorBackend::label);
        return format!("no {label} gyro sensor detected");
    }
    // 4. First reported backend unavailability reason, if any.
    for s in all.iter() {
        if let Some(reason) = s.unavailable_reason {
            return reason.to_owned();
        }
    }
    "no gyro sensor backend active".to_owned()
}

/// Live status line shown in the F10 settings menu for `gyro_free_aim`.
pub fn free_aim_status() -> String {
    if !free_aim() {
        "keeping the title's targeting mode and aim assist".to_owned()
    } else if !crate::mousehook::look_hook_installed() {
        "unavailable: this game build's camera is not supported (1.0.2.1 only)".to_owned()
    } else if free_aim_override_active() {
        "active: Free Aim forced and aim assist disabled while gyro aims".to_owned()
    } else if enabled() && SENSORS_ACTIVE.load(Ordering::Acquire) {
        "standby: activates while aiming (on foot or from a vehicle) with the gyro".to_owned()
    } else if enabled() {
        "standby: activates when a controller with a gyroscope is aiming".to_owned()
    } else {
        "standby: activates automatically when Gyro aim is turned on".to_owned()
    }
}

/// Adds integrated `(d_heading, d_pitch)` radians from `backend` only when
/// `backend` is the currently active sensor source, preventing duplicate
/// accumulation when multiple controller backends see the same device.
pub fn add_radians_from(backend: SensorBackend, d_heading: f32, d_pitch: f32) {
    if ACTIVE_BACKEND.load(Ordering::Relaxed) != backend as u8 {
        return;
    }
    add_radians(d_heading, d_pitch);
}

/// Adds integrated `(d_heading, d_pitch)` radians into the lock-free accumulator,
/// clamping both the incoming step and the total buffered magnitude.
pub fn add_radians(d_heading: f32, d_pitch: f32) {
    if !d_heading.is_finite() || !d_pitch.is_finite() {
        return;
    }
    let dh = (f64::from(d_heading.clamp(-MAX_STEP_RAD, MAX_STEP_RAD)) * RAD_SCALE).round() as i64;
    let dp = (f64::from(d_pitch.clamp(-MAX_STEP_RAD, MAX_STEP_RAD)) * RAD_SCALE).round() as i64;
    if dh != 0 {
        accum_clamped(&ACCUM_HEADING, dh);
    }
    if dp != 0 {
        accum_clamped(&ACCUM_PITCH, dp);
    }
}

fn accum_clamped(slot: &AtomicI64, delta: i64) {
    let _ = slot.fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
        Some(cur.saturating_add(delta).clamp(-MAX_ACCUM_URAD, MAX_ACCUM_URAD))
    });
}

/// Drains and returns the accumulated `(d_heading, d_pitch)` radians.
pub fn take_radians() -> (f32, f32) {
    let dh = ACCUM_HEADING.swap(0, Ordering::AcqRel);
    let dp = ACCUM_PITCH.swap(0, Ordering::AcqRel);
    (
        (dh as f64 / RAD_SCALE) as f32,
        (dp as f64 / RAD_SCALE) as f32,
    )
}

/// Discards buffered gyro motion only when `backend` owns the active sensor
/// stream so an idle fallback backend cannot wipe a higher-priority source.
pub fn clear_motion_from(backend: SensorBackend) {
    if ACTIVE_BACKEND.load(Ordering::Relaxed) == backend as u8 {
        clear_motion();
    }
}

/// Discards any buffered gyro motion so idle movement never snaps the camera
/// when aiming starts or resumes.
pub fn clear_motion() {
    if ACCUM_HEADING.load(Ordering::Relaxed) != 0 {
        ACCUM_HEADING.store(0, Ordering::Relaxed);
    }
    if ACCUM_PITCH.load(Ordering::Relaxed) != 0 {
        ACCUM_PITCH.store(0, Ordering::Relaxed);
    }
}

/// Per-pad gyroscope processor that tracks the gravity vector for player-space
/// yaw projection, applies a stillness noise floor, and integrates angular rates
/// into camera radian deltas.
#[derive(Debug, Default, Clone)]
pub struct GyroProcessor {
    /// Low-pass filtered unit up-vector (proper acceleration direction) in pad space.
    up: Option<[f32; 3]>,
}

impl GyroProcessor {
    pub fn new() -> Self {
        Self { up: None }
    }

    /// Resets the gravity filter (called when sensors are re-enabled).
    pub fn reset(&mut self) {
        self.up = None;
    }

    /// Updates the gravity estimate and converts a raw SDL3 gyro sample `(rad/s)`
    /// over `dt_s` seconds into `(d_heading, d_pitch)` camera radians.
    pub fn process(
        &mut self,
        gyro_rad_s: [f32; 3],
        accel_m_s2: Option<[f32; 3]>,
        dt_s: f32,
        invert_y: bool,
    ) -> (f32, f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return (0.0, 0.0);
        }
        if !gyro_rad_s.iter().all(|v| v.is_finite()) {
            return (0.0, 0.0);
        }
        let dt = dt_s.min(MAX_DT_S);

        if let Some(accel) = accel_m_s2 {
            self.update_gravity(accel, dt);
        }

        // Player-space yaw: project angular velocity onto the smoothed proper-up
        // vector so turning left around world-up always produces +heading
        // regardless of whether the controller is upright or laid flat.
        let yaw_rate = match self.up {
            Some(u) => gyro_rad_s[0] * u[0] + gyro_rad_s[1] * u[1] + gyro_rad_s[2] * u[2],
            None => gyro_rad_s[1],
        };
        let pitch_rate = if invert_y {
            -gyro_rad_s[0]
        } else {
            gyro_rad_s[0]
        };

        // Smooth stillness noise floor: suppress micro-jitter without a step jump.
        let speed = yaw_rate.hypot(pitch_rate);
        if speed <= NOISE_FLOOR_RAD_S {
            return (0.0, 0.0);
        }
        let scale = (speed - NOISE_FLOOR_RAD_S) / speed;
        let d_heading = (yaw_rate * scale * dt).clamp(-MAX_STEP_RAD, MAX_STEP_RAD);
        let d_pitch = (pitch_rate * scale * dt).clamp(-MAX_STEP_RAD, MAX_STEP_RAD);
        (d_heading, d_pitch)
    }

    fn update_gravity(&mut self, accel: [f32; 3], dt: f32) {
        if !accel.iter().all(|v| v.is_finite()) {
            return;
        }
        let mag = (accel[0] * accel[0] + accel[1] * accel[1] + accel[2] * accel[2]).sqrt();
        if !(MIN_GRAVITY_MAG..=MAX_GRAVITY_MAG).contains(&mag) {
            return;
        }
        let sample = [accel[0] / mag, accel[1] / mag, accel[2] / mag];
        match self.up {
            None => self.up = Some(sample),
            Some(prev) => {
                let alpha = 1.0 - (-dt / GRAVITY_TAU_S).exp();
                let blended = [
                    prev[0] + (sample[0] - prev[0]) * alpha,
                    prev[1] + (sample[1] - prev[1]) * alpha,
                    prev[2] + (sample[2] - prev[2]) * alpha,
                ];
                let bmag =
                    (blended[0] * blended[0] + blended[1] * blended[1] + blended[2] * blended[2])
                        .sqrt();
                if bmag > 1e-4 {
                    self.up = Some([blended[0] / bmag, blended[1] / bmag, blended[2] / bmag]);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) static TEST_GYRO_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_space_yaw_upright_and_flat() {
        // Upright controller: proper acceleration points along +Y.
        let mut proc = GyroProcessor::new();
        let (dh, dp) = proc.process([0.0, 1.0, 0.0], Some([0.0, EARTH_G, 0.0]), 0.01, false);
        assert!(dh > 0.009 && dh < 0.010, "upright +Y gyro -> +heading, got {dh}");
        assert!(dp.abs() < 1e-6);

        // Controller laid flat on lap: proper acceleration points along +Z.
        // Turning left around world-up now spins around pad +Z.
        let mut flat = GyroProcessor::new();
        let (dh, dp) = flat.process([0.0, 0.0, 1.0], Some([0.0, 0.0, EARTH_G]), 0.01, false);
        assert!(dh > 0.009 && dh < 0.010, "flat +Z gyro -> +heading, got {dh}");
        assert!(dp.abs() < 1e-6);

        // Tilted 45 deg between upright (+Y) and flat (+Z): world-up turn has equal Y and Z.
        let mut tilted = GyroProcessor::new();
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let (dh, dp) = tilted.process(
            [0.0, s, s],
            Some([0.0, EARTH_G * s, EARTH_G * s]),
            0.01,
            false,
        );
        assert!(dh > 0.009 && dh < 0.010, "tilted 45 deg -> +heading, got {dh}");
        assert!(dp.abs() < 1e-6);
    }

    #[test]
    fn fallback_local_yaw_without_accel() {
        let mut proc = GyroProcessor::new();
        let (dh, dp) = proc.process([0.0, -1.0, 0.5], None, 0.01, false);
        // Without accel, yaw comes solely from local Y (-1.0), ignoring Z roll.
        assert!(dh < -0.009 && dh > -0.010, "expected negative heading, got {dh}");
        assert!(dp.abs() < 1e-6);
    }

    #[test]
    fn pitch_sign_and_y_invert() {
        let mut proc = GyroProcessor::new();
        let (_, dp_normal) = proc.process([1.0, 0.0, 0.0], Some([0.0, EARTH_G, 0.0]), 0.01, false);
        let (_, dp_invert) = proc.process([1.0, 0.0, 0.0], Some([0.0, EARTH_G, 0.0]), 0.01, true);
        assert!(dp_normal > 0.009, "positive X gyro pitches up (+pitch), got {dp_normal}");
        assert!((dp_normal + dp_invert).abs() < 1e-6, "invert_y negates pitch");
    }

    #[test]
    fn stillness_noise_floor_suppresses_micro_drift() {
        let mut proc = GyroProcessor::new();
        let (dh, dp) = proc.process([0.008, -0.008, 0.0], Some([0.0, EARTH_G, 0.0]), 0.01, false);
        assert_eq!((dh, dp), (0.0, 0.0));

        // Just above the floor should produce a tiny smooth delta (no step jump).
        let (dh2, dp2) = proc.process(
            [NOISE_FLOOR_RAD_S + 0.002, 0.0, 0.0],
            Some([0.0, EARTH_G, 0.0]),
            0.01,
            false,
        );
        assert_eq!(dh2, 0.0);
        assert!(dp2 > 0.0 && dp2 < 0.0001, "smooth exit from noise floor, got {dp2}");
    }

    #[test]
    fn rejects_high_g_shakes_from_gravity_filter() {
        let mut proc = GyroProcessor::new();
        // Establish upright gravity first.
        let _ = proc.process([0.0, 0.0, 0.0], Some([0.0, EARTH_G, 0.0]), 0.01, false);
        // Feed a 4g sideways shake — should be ignored by the gravity filter.
        let (dh, _) = proc.process([0.0, 1.0, 0.0], Some([4.0 * EARTH_G, 0.0, 0.0]), 0.01, false);
        assert!(dh > 0.009, "upright gravity preserved across shake, got {dh}");
    }

    #[test]
    fn accumulator_clamps_and_clears() {
        let _guard = TEST_GYRO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_motion();
        add_radians(0.1, -0.2);
        add_radians(0.05, 0.05);
        let (dh, dp) = take_radians();
        assert!((dh - 0.15).abs() < 1e-5);
        assert!((dp + 0.15).abs() < 1e-5);
        assert_eq!(take_radians(), (0.0, 0.0));

        // Repeated extreme inputs clamp at MAX_ACCUM_URAD / RAD_SCALE (1.5 rad).
        for _ in 0..10 {
            add_radians(10.0, -10.0);
        }
        let (dh, dp) = take_radians();
        assert!((dh - 1.5).abs() < 1e-4, "heading clamped to 1.5 rad, got {dh}");
        assert!((dp + 1.5).abs() < 1e-4, "pitch clamped to -1.5 rad, got {dp}");

        // Non-finite inputs are ignored.
        add_radians(f32::NAN, f32::INFINITY);
        assert_eq!(take_radians(), (0.0, 0.0));

        add_radians(0.25, 0.25);
        clear_motion();
        assert_eq!(take_radians(), (0.0, 0.0));
    }

    #[test]
    fn free_aim_override_requires_hook_sensors_and_active_aiming() {
        // Only active when every prerequisite holds, including the look hook's
        // live aiming predicate (`aiming_active`).
        assert!(free_aim_override_should_be_active(true, true, true, true, true));
        // Any missing prerequisite (gyro off, free_aim off, no gyro sensors,
        // unsupported build / no look hook, or non-aiming / menu / unsupported
        // vehicle camera) keeps the player's own targeting active.
        assert!(!free_aim_override_should_be_active(false, true, true, true, true));
        assert!(!free_aim_override_should_be_active(true, false, true, true, true));
        assert!(!free_aim_override_should_be_active(true, true, false, true, true));
        assert!(!free_aim_override_should_be_active(true, true, true, false, true));
        assert!(!free_aim_override_should_be_active(true, true, true, true, false));

        // Disabling gyro immediately clears `aiming_active` and buffered motion,
        // and `set_aiming_active(true)` is ignored while gyro is disabled.
        let _guard = TEST_GYRO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_enabled(true);
        set_aiming_active(true);
        assert!(aiming_active());
        add_radians(0.2, 0.1);
        set_enabled(false);
        assert!(!aiming_active());
        assert_eq!(take_radians(), (0.0, 0.0));
        set_aiming_active(true);
        assert!(!aiming_active());
    }

    #[test]
    fn multi_backend_priority_and_deduplication() {
        let _guard = TEST_GYRO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_backend_available(SensorBackend::NativeHid, false, None);
        set_backend_available(SensorBackend::Sdl3, false, None);
        clear_motion();

        // 1. SDL3 active alone owns the accumulator.
        set_backend_available(SensorBackend::Sdl3, true, None);
        set_backend_sensor_state(
            SensorBackend::Sdl3,
            Some("DualSense".to_owned()),
            true,
            true,
            false,
        );
        assert_eq!(active_backend(), Some(SensorBackend::Sdl3));
        assert!(!is_backend_superseded(SensorBackend::Sdl3));
        add_radians_from(SensorBackend::Sdl3, 0.1, -0.05);
        add_radians_from(SensorBackend::NativeHid, 0.5, 0.5);
        let (dh, dp) = take_radians();
        assert!((dh - 0.1).abs() < 1e-4 && (dp + 0.05).abs() < 1e-4);

        // 2. NativeHid comes online: takes priority, supersedes SDL3, prevents
        //    double-feeding, and protects its motion from SDL3 clears.
        set_backend_available(SensorBackend::NativeHid, true, None);
        set_backend_sensor_state(
            SensorBackend::NativeHid,
            Some("DualSense".to_owned()),
            true,
            true,
            false,
        );
        assert_eq!(active_backend(), Some(SensorBackend::NativeHid));
        assert!(is_backend_superseded(SensorBackend::Sdl3));
        assert!(!is_backend_superseded(SensorBackend::NativeHid));
        add_radians_from(SensorBackend::NativeHid, 0.2, 0.1);
        add_radians_from(SensorBackend::Sdl3, 0.4, 0.4);
        clear_motion_from(SensorBackend::Sdl3);
        let (dh, dp) = take_radians();
        assert!((dh - 0.2).abs() < 1e-4 && (dp - 0.1).abs() < 1e-4);

        // 3. NativeHid disconnects: seamlessly falls back to SDL3.
        set_backend_sensor_state(SensorBackend::NativeHid, None, false, false, false);
        assert_eq!(active_backend(), Some(SensorBackend::Sdl3));
        assert!(!is_backend_superseded(SensorBackend::Sdl3));

        // Clean up global test state.
        set_backend_available(SensorBackend::NativeHid, false, None);
        set_backend_available(SensorBackend::Sdl3, false, None);
        assert_eq!(active_backend(), None);
        clear_motion();
    }
}
