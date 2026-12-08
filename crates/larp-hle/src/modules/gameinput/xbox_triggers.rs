//! The title's vibration effects for the sole SDL pad with trigger rumble.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

use super::{PADS, ps5_trigger::Trigger};

const ENV: &str = "LARP_XBOX_TRIGGER_EFFECTS";
// The usual brake profile observed while driving, before the title sends one for LT.
const BRAKE_PROFILE: [u8; 10] = [0, 0, 0, 0, 0, 0, 0, 2, 1, 1];
const THROTTLE_RELEASED: i16 = i16::MAX / 20; // Same 5% dead band as resistance.

static START_ENABLED: LazyLock<bool> = LazyLock::new(|| super::playstation::env_flag(ENV));
pub(super) static HOOK_READY: AtomicBool = AtomicBool::new(false);

/// A launcher override can disable the capture hook. Without it the menu can enable output live.
#[cfg(windows)]
pub(super) fn can_install() -> bool {
    *START_ENABLED || std::env::var_os(ENV).is_none_or(|v| v.is_empty())
}

pub(super) fn hook_ready() -> bool {
    HOOK_READY.load(Ordering::Acquire)
}

pub(super) fn log_enabled() -> bool {
    static LOG: LazyLock<bool> =
        LazyLock::new(|| super::playstation::env_flag("LARP_PAD_EFFECTS_LOG"));
    *LOG
}

pub(super) static EFFECTS: LazyLock<Mutex<Effects>> = LazyLock::new(|| {
    Mutex::new(Effects {
        enabled: *START_ENABLED,
        ..Effects::default()
    })
});

#[derive(Default)]
pub(super) struct Effects {
    enabled: bool,
    /// SDL joystick ID and the corresponding GameInput slot.
    pad: Option<(u32, usize)>,
    topology: u64,
    queried_slots: [bool; PADS],
    effects: [Option<Trigger>; 2],
    logged: [bool; 2],
    last_captured: [Option<Trigger>; 2],
    driving: bool,
    throttle_armed: bool,
    throttle_active: bool,
}

impl Effects {
    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.set_driving(false);
        }
    }

    pub(super) fn pad(&self) -> Option<u32> {
        self.pad.map(|(id, _)| id)
    }

    pub(super) fn slot(&self) -> Option<usize> {
        self.pad.map(|(_, slot)| slot)
    }

    pub(super) fn select(&mut self, pad: Option<(u32, usize)>) -> bool {
        if self.pad == pad {
            return false;
        }
        self.pad = pad;
        self.effects = [None; 2];
        self.last_captured = [None; 2];
        self.set_driving(false);
        true
    }

    pub(super) fn set_driving(&mut self, driving: bool) {
        self.driving = driving;
        if !driving {
            self.throttle_armed = false;
            self.throttle_active = false;
        }
    }

    pub(super) fn throttle_level(&mut self, rt: i16) -> u16 {
        if !self.driving {
            return 0;
        }
        if rt <= THROTTLE_RELEASED {
            self.throttle_armed = true;
        }
        let profile = match self.effects[0] {
            Some(Trigger::MultiFeedback(strengths)) => strengths,
            _ => BRAKE_PROFILE,
        };
        let level = if self.throttle_armed && self.effects[1].is_none() {
            Self::motor_level(rt, Some(Trigger::MultiFeedback(profile)))
        } else {
            0
        };
        if level != 0 && !self.throttle_active && log_enabled() {
            tracing::info!(
                rt,
                level,
                ?profile,
                "Xbox Impulse Triggers: RT throttle feedback"
            );
        }
        self.throttle_active = level != 0;
        level
    }

    pub(super) fn publish_topology(&mut self, pads: [Option<u32>; PADS]) {
        self.topology += 1;
        self.queried_slots = [false; PADS];
        if log_enabled() {
            tracing::info!(
                topology = self.topology,
                ?pads,
                selected_slot = ?self.slot(),
                "Xbox Impulse Triggers: SDL pad topology published"
            );
        }
    }

    /// One query per slot and publication shows whether the title asked again.
    pub(super) fn first_info_query(&mut self, slot: usize) -> Option<u64> {
        let already_queried = std::mem::replace(&mut self.queried_slots[slot], true);
        (!already_queried).then_some(self.topology)
    }

    pub(super) fn capture(&mut self, id: u32, side: usize, effect: Trigger, log: bool) {
        if self.pad() != Some(id) {
            return;
        }
        let previous = self.last_captured[side].replace(effect);
        if log && previous != Some(effect) {
            tracing::info!(
                trigger = ["LT", "RT"][side],
                ?previous,
                ?effect,
                "Xbox Impulse Triggers: effect changed"
            );
        }
        self.effects[side] = match effect {
            // The native encoding treats zero frequency as Off.
            Trigger::Vibration {
                amplitude,
                frequency,
                ..
            } if amplitude != 0 && frequency != 0 => Some(effect),
            Trigger::MultiVibration {
                frequency,
                amplitudes,
            } if frequency != 0 && amplitudes != [0; 10] => Some(effect),
            Trigger::Feedback { position, strength } if strength != 0 => {
                let mut strengths = [0; 10];
                strengths[usize::from(position.min(9))..].fill(strength.min(8));
                Some(Trigger::MultiFeedback(strengths))
            }
            Trigger::Slope {
                start,
                end,
                start_strength,
                end_strength,
            } if start_strength != 0 || end_strength != 0 => {
                let start = start.min(8);
                let end = end.clamp(start + 1, 9);
                let slope =
                    (f32::from(end_strength) - f32::from(start_strength)) / f32::from(end - start);
                let strengths = std::array::from_fn(|zone| {
                    let zone = zone as u8;
                    if zone < start {
                        0
                    } else if zone > end {
                        end_strength.min(8)
                    } else {
                        (f32::from(start_strength) + slope * f32::from(zone - start))
                            .round()
                            .clamp(0.0, 8.0) as u8
                    }
                });
                Some(Trigger::MultiFeedback(strengths))
            }
            Trigger::MultiFeedback(strengths) if strengths != [0; 10] => Some(effect),
            Trigger::Weapon { strength, .. } if strength != 0 => Some(effect),
            _ => None,
        };
        if side == 1 && self.effects[side].is_none() && previous != Some(effect) {
            // A title stop takes effect for the rest of this pull.
            self.throttle_armed = false;
        }
        if self.enabled && self.effects[side].is_some() && !self.logged[side] {
            self.logged[side] = true;
            tracing::info!(
                trigger = ["LT", "RT"][side],
                ?effect,
                "Xbox Impulse Triggers: first vibration effect"
            );
        }
    }

    pub(super) fn levels(&self, axes: [i16; 2]) -> [u16; 2] {
        if !self.enabled {
            return [0; 2];
        }
        std::array::from_fn(|side| Self::motor_level(axes[side], self.effects[side]))
    }

    fn motor_level(axis: i16, effect: Option<Trigger>) -> u16 {
        let axis = axis.max(0);
        let zone = (i32::from(axis) * 10 / i32::from(i16::MAX)).min(9) as usize;
        let position = f32::from(axis) * 10.0 / f32::from(i16::MAX);
        let amplitude = match effect {
            Some(Trigger::Vibration {
                position,
                amplitude,
                ..
            }) if zone >= usize::from(position.min(9)) => f32::from(amplitude),
            Some(Trigger::MultiVibration { amplitudes, .. }) => f32::from(amplitudes[zone]),
            Some(Trigger::MultiFeedback(strengths)) => {
                // Profiles can apply resistance at rest, so fade in only once pulled.
                let pull = (position - 0.5).max(0.0);
                let lower = pull as usize;
                let from = f32::from(strengths[lower].min(8));
                let to = f32::from(strengths[(lower + 1).min(9)].min(8));
                (from + (to - from) * pull.fract()) * (pull * 2.0).min(1.0)
            }
            Some(Trigger::Weapon {
                start,
                end,
                strength,
            }) => {
                let start = start.clamp(2, 7);
                let end = f32::from(end.clamp(start + 1, 8));
                let distance = (position - f32::from(start)).min(end - position);
                f32::from(strength.min(8)) * (distance * 2.0).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };
        (amplitude.min(8.0) * f32::from(u16::MAX) / 8.0) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::super::ps5_trigger::{decode, encode};
    use super::*;

    #[test]
    fn throttle_uses_the_brake_curve_only_while_driving_and_without_a_title_rt_effect() {
        let mut effects = Effects::default();
        effects.set_enabled(true);
        effects.select(Some((10, 0)));
        let axis = 23_000;
        assert_eq!(effects.throttle_level(axis), 0);

        effects.set_driving(true);
        assert_eq!(effects.throttle_level(axis), 0);
        assert_eq!(effects.throttle_level(0), 0);
        assert_eq!(effects.throttle_level(16_000), 0);
        let default_level = effects.throttle_level(axis);
        assert!(default_level > 0);
        effects.capture(10, 0, Trigger::MultiFeedback([3; 10]), false);
        for axis in [0, 2500, 10_000, axis, i16::MAX] {
            assert_eq!(effects.throttle_level(axis), effects.levels([axis, 0])[0]);
        }
        effects.capture(10, 1, Trigger::MultiFeedback([1; 10]), false);
        assert!(effects.levels([0, axis])[1] > 0);
        assert_eq!(effects.throttle_level(axis), 0);
        effects.capture(10, 1, Trigger::Off, false);
        assert_eq!(effects.levels([0, axis])[1], 0);
        assert_eq!(effects.throttle_level(axis), 0);
        effects.capture(10, 0, Trigger::Off, false);
        assert_eq!(effects.throttle_level(0), 0);
        assert_eq!(effects.throttle_level(axis), default_level);

        effects.set_driving(false);
        assert_eq!(effects.throttle_level(axis), 0);
        effects.set_driving(true);
        effects.throttle_level(0);
        assert_eq!(effects.throttle_level(axis), default_level);
        effects.select(None);
        assert_eq!(effects.throttle_level(axis), 0);

        effects.select(Some((11, 0)));
        effects.set_driving(true);
        effects.throttle_level(0);
        assert_eq!(effects.throttle_level(axis), default_level);
        effects.set_enabled(false);
        effects.set_enabled(true);
        assert_eq!(effects.throttle_level(axis), 0);
    }

    #[test]
    fn slope_uses_the_resistance_curve_and_clears_independently() {
        let mut effects = Effects::default();
        effects.set_enabled(true);
        effects.select(Some((10, 0)));
        for (start, end, start_strength, end_strength, zones) in [
            (2, 6, 2, 6, [0, 0, 2, 3, 4, 5, 6, 6, 6, 6]),
            (2, 6, 6, 2, [0, 0, 6, 5, 4, 3, 2, 2, 2, 2]),
            (255, 0, 255, 0, [0, 0, 0, 0, 0, 0, 0, 0, 8, 0]),
            (0, 9, 0, 0, [0; 10]),
        ] {
            effects.capture(10, 0, Trigger::MultiFeedback(zones), false);
            effects.capture(
                10,
                1,
                Trigger::Slope {
                    start,
                    end,
                    start_strength,
                    end_strength,
                },
                false,
            );
            for axis in [0, 2500, 8192, 13107, 22937, 31129, i16::MAX] {
                let [left, right] = effects.levels([axis; 2]);
                assert_eq!(left, right);
            }
        }
        effects.capture(10, 0, Trigger::MultiFeedback([4; 10]), false);
        effects.capture(10, 1, Trigger::Off, false);
        assert_eq!(effects.levels([i16::MAX; 2]), [u16::MAX / 2, 0]);
    }

    #[test]
    fn vibration_follows_each_axis_and_clears_on_off_or_pad_change() {
        let mut effects = Effects {
            enabled: true,
            ..Effects::default()
        };
        let vibration = Trigger::Vibration {
            position: 4,
            amplitude: 8,
            frequency: 30,
        };
        let multi = Trigger::MultiVibration {
            frequency: 45,
            amplitudes: [0, 0, 0, 0, 0, 4, 0, 0, 0, 8],
        };

        effects.select(Some((10, 0)));
        effects.capture(10, 0, vibration, false);
        effects.capture(10, 1, multi, false);
        assert_eq!(effects.levels([13106, 16384]), [0, u16::MAX / 2]);
        assert_eq!(effects.levels([13107, i16::MAX]), [u16::MAX; 2]);
        assert_eq!(effects.levels([13107, 19661]), [u16::MAX, 0]);

        effects.capture(10, 0, Trigger::Off, false);
        assert_eq!(effects.levels([i16::MAX; 2]), [0, u16::MAX]);
        effects.capture(10, 1, Trigger::Off, false);
        assert_eq!(effects.levels([i16::MAX; 2]), [0; 2]);

        effects.capture(10, 0, vibration, false);
        effects.select(None);
        effects.select(Some((11, 0)));
        effects.capture(10, 0, vibration, false);
        assert_eq!(effects.levels([i16::MAX; 2]), [0; 2]);
    }

    #[test]
    fn feedback_maps_from_its_start_zone_and_zero_strength_clears_one_motor() {
        let mut effects = Effects {
            enabled: true,
            pad: Some((10, 0)),
            ..Effects::default()
        };
        let mut values = [0; 16];
        values[..2].copy_from_slice(&[4, 4]);
        effects.capture(10, 0, decode(3, &values).unwrap(), false);
        effects.capture(
            10,
            1,
            Trigger::Feedback {
                position: u8::MAX,
                strength: u8::MAX,
            },
            false,
        );

        assert_eq!(effects.levels([9830, 26213]), [0; 2]);
        assert!((1..u16::MAX / 2).contains(&effects.levels([13107, 0])[0]));
        assert_eq!(effects.levels([16384, i16::MAX]), [u16::MAX / 2, u16::MAX]);

        values[1] = 0;
        effects.capture(10, 0, decode(3, &values).unwrap(), false);
        assert_eq!(effects.levels([i16::MAX; 2]), [0, u16::MAX]);
    }

    #[test]
    fn resistance_drives_each_motor_in_its_zones_until_off() {
        let mut effects = Effects {
            enabled: true,
            pad: Some((10, 0)),
            ..Effects::default()
        };
        let mut feedback = [0; 16];
        feedback[3] = 4;
        feedback[4] = 4;
        feedback[6] = 8;
        feedback[7] = 8;
        let mut weapon = [0; 16];
        weapon[..3].copy_from_slice(&[2, 6, 6]);
        effects.capture(10, 0, decode(7, &feedback).unwrap(), false);
        effects.capture(10, 1, decode(4, &weapon).unwrap(), false);

        assert_eq!(effects.levels([7800, 6553]), [0; 2]);
        let [left, right] = effects.levels([9831, 7000]);
        assert!((1..32767).contains(&left));
        assert!((1..49151).contains(&right));
        assert_eq!(effects.levels([13107, 8192]), [32767, 49151]);
        assert!((1..49151).contains(&effects.levels([22937, 19000])[1]));
        assert_eq!(effects.levels([22937, 19661]), [u16::MAX, 0]);

        let off = decode(2, &[0; 16]).unwrap();
        effects.capture(10, 1, off, false);
        assert_eq!(effects.levels([22937, 8192]), [u16::MAX, 0]);
        effects.capture(10, 0, off, false);
        assert_eq!(effects.levels([22937, 8192]), [0; 2]);
    }

    #[test]
    fn multi_feedback_does_not_vibrate_at_rest() {
        let mut effects = Effects {
            enabled: true,
            pad: Some((10, 0)),
            ..Effects::default()
        };
        effects.capture(10, 0, Trigger::MultiFeedback([1; 10]), false);
        assert_eq!(effects.levels([0, 0]), [0; 2]);
        assert_eq!(effects.levels([1600, 0]), [0; 2]);
        assert!((1..8191).contains(&effects.levels([2600, 0])[0]));
        assert_eq!(effects.levels([3277, 0]), [8191, 0]);
    }

    #[test]
    fn live_switch_mutes_output_and_tracks_off_while_muted() {
        let mut effects = Effects {
            pad: Some((10, 0)),
            ..Effects::default()
        };
        let weapon = Trigger::Weapon {
            start: 2,
            end: 6,
            strength: 8,
        };
        let axes = [i16::MAX / 3; 2];
        effects.capture(10, 0, Trigger::MultiFeedback([8; 10]), false);
        effects.capture(10, 1, weapon, false);
        assert_eq!(effects.levels(axes), [0; 2]);
        effects.set_enabled(true);
        assert_eq!(effects.levels(axes), [u16::MAX; 2]);
        effects.set_enabled(false);
        assert_eq!(effects.levels(axes), [0; 2]);
        effects.capture(10, 1, Trigger::Off, false);
        effects.set_enabled(true);
        assert_eq!(effects.levels(axes), [u16::MAX, 0]);
    }

    #[test]
    fn zero_frequency_is_silent() {
        let mut effects = Effects {
            enabled: true,
            pad: Some((10, 0)),
            ..Effects::default()
        };
        let zero_frequency = [
            Trigger::Vibration {
                position: 0,
                amplitude: 8,
                frequency: 0,
            },
            Trigger::MultiVibration {
                frequency: 0,
                amplitudes: [8; 10],
            },
        ];
        for (side, effect) in zero_frequency.into_iter().enumerate() {
            effects.capture(10, side, Trigger::MultiFeedback([8; 10]), false);
            assert_eq!(effects.levels([i16::MAX; 2])[side], u16::MAX);
            assert_eq!(encode(effect), encode(Trigger::Off));
            effects.capture(10, side, effect, false);
        }
        assert_eq!(effects.levels([i16::MAX; 2]), [0; 2]);
    }
}
