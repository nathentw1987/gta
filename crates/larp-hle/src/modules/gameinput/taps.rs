//! Preserve sampled digital input edges until the title has observed them.
//!
//! The host polls keyboard/mouse input faster than the title reads its pad.
//! Keep press and release edges independently so a short tap survives a slow
//! frame and repeated taps are delivered as distinct press/release transitions.
use super::PadState;

#[derive(Default)]
pub(super) struct Taps {
    previous: u16,
    last_read: u16,
    visible: u16,
    presses: [u16; 16],
    releases: [u16; 16],
}

fn bits(p: PadState) -> u16 {
    (p.buttons & 0x3fff) as u16
        | (u16::from(p.left_trigger > 0.5) << 14)
        | (u16::from(p.right_trigger > 0.5) << 15)
}

impl Taps {
    pub(super) fn poll(&mut self, mut keys: PadState, active: bool, _now: u64) -> PadState {
        if !active {
            self.previous = bits(keys);
            self.last_read = 0;
            self.visible = 0;
            self.presses = [0; 16];
            self.releases = [0; 16];
            return keys;
        }

        let down = bits(keys);
        let rising = down & !self.previous;
        let falling = self.previous & !down;
        for i in 0..16 {
            let bit = 1u16 << i;
            if rising & bit != 0 {
                self.presses[i] = self.presses[i].saturating_add(1);
            }
            if falling & bit != 0
                && (self.last_read & bit != 0 || self.presses[i] > self.releases[i])
            {
                self.releases[i] = self.releases[i].saturating_add(1);
            }
        }
        self.previous = down;

        // Return the next edge after the last state the title actually read.
        // If a release and another press both arrived between reads, expose the
        // release first; the following read will receive the queued press.
        let mut visible = down;
        for i in 0..16 {
            let bit = 1u16 << i;
            if self.last_read & bit != 0 {
                if self.releases[i] != 0 {
                    visible &= !bit;
                }
            } else if self.presses[i] != 0 {
                visible |= bit;
            }
        }
        self.visible = visible;

        keys.buttons = (keys.buttons & !0x3fff) | u32::from(visible & 0x3fff);
        if visible & (1 << 14) != down & (1 << 14) {
            keys.left_trigger = if visible & (1 << 14) != 0 { 1.0 } else { 0.0 };
        }
        if visible & (1 << 15) != down & (1 << 15) {
            keys.right_trigger = if visible & (1 << 15) != 0 { 1.0 } else { 0.0 };
        }
        keys
    }

    /// Account for an edge only when the merged pad reading delivered the
    /// state this queue exposed. A physical controller may otherwise mask a
    /// keyboard release (or supply the same press independently).
    pub(super) fn read(&mut self, pad: PadState) {
        let seen = bits(pad);
        for i in 0..16 {
            let bit = 1u16 << i;
            let was = self.last_read & bit != 0;
            let next = self.visible & bit != 0;
            if was == next || (seen & bit != 0) != next {
                continue;
            }
            if next {
                self.presses[i] = self.presses[i].saturating_sub(1);
                self.last_read |= bit;
            } else {
                self.releases[i] = self.releases[i].saturating_sub(1);
                self.last_read &= !bit;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::A;
    use super::*;

    fn pad(buttons: u32) -> PadState {
        PadState {
            buttons,
            ..PadState::default()
        }
    }

    #[test]
    fn a_16ms_press_reaches_a_30fps_reader_once_on_its_own_device() {
        let neutral = PadState::default();
        let held = PadState {
            buttons: A,
            right_trigger: 1.0,
            ..neutral
        };
        let mut slots: [Taps; 2] = Default::default();
        for slot in &mut slots {
            slot.poll(held, true, 8_000);
            assert_eq!(slot.poll(neutral, true, 24_000), held);
        }
        slots[1].read(held);
        let release = slots[1].poll(neutral, true, 32_000);
        assert_eq!(release, neutral);
        slots[1].read(release);

        let read = slots[0].poll(neutral, true, 32_000);
        assert_eq!(read, held);
        slots[0].read(read);
        let release = slots[0].poll(neutral, true, 40_000);
        assert_eq!(release, neutral);
        slots[0].read(release);
    }

    #[test]
    fn a_tap_survives_an_800ms_frame_hitch() {
        let neutral = PadState::default();
        let held = pad(A);
        let mut taps = Taps::default();
        taps.poll(held, true, 8_000);
        taps.poll(neutral, true, 16_000);

        let press = taps.poll(neutral, true, 808_000);
        assert_eq!(press.buttons & A, A);
        taps.read(press);
        let release = taps.poll(neutral, true, 841_000);
        assert_eq!(release.buttons & A, 0);
        taps.read(release);
    }

    #[test]
    fn presses_between_two_reads_are_delivered_one_by_one() {
        let neutral = PadState::default();
        let held = pad(A);
        let mut taps = Taps::default();
        for start in [8_000, 40_000, 72_000] {
            taps.poll(held, true, start);
            taps.poll(neutral, true, start + 8_000);
        }

        let mut sequence = Vec::new();
        for now in [808_000, 841_000, 874_000, 907_000, 940_000, 973_000] {
            let reading = taps.poll(neutral, true, now);
            sequence.push(reading.buttons & A != 0);
            taps.read(reading);
        }
        assert_eq!(sequence.as_slice(), &[true, false, true, false, true, false]);
    }

    #[test]
    fn a_press_after_a_read_hold_shows_the_release_first() {
        let neutral = PadState::default();
        let held = pad(A);
        let mut taps = Taps::default();
        taps.poll(held, true, 8_000);
        let first = taps.poll(held, true, 16_000);
        assert_eq!(first.buttons & A, A);
        taps.read(first);

        taps.poll(neutral, true, 24_000);
        taps.poll(held, true, 32_000);
        let release = taps.poll(held, true, 40_000);
        assert_eq!(release.buttons & A, 0);
        taps.read(release);
        let press = taps.poll(held, true, 48_000);
        assert_eq!(press.buttons & A, A);
        taps.read(press);
    }

    #[test]
    fn a_physical_pad_does_not_hide_a_queued_keyboard_release() {
        let neutral = PadState::default();
        let held = pad(A);
        let mut taps = Taps::default();
        taps.poll(held, true, 8_000);
        let press = taps.poll(held, true, 16_000);
        taps.read(press);

        taps.poll(neutral, true, 24_000);
        let release = taps.poll(neutral, true, 32_000);
        assert_eq!(release.buttons & A, 0);
        taps.read(held); // The physical pad still holds A, so the release was not observed.
        let release = taps.poll(neutral, true, 40_000);
        assert_eq!(release.buttons & A, 0);
        taps.read(release);
    }

    #[test]
    fn changing_capture_discards_unread_edges() {
        let neutral = PadState::default();
        let held = pad(A);
        let mut taps = Taps::default();
        taps.poll(held, true, 8_000);
        taps.poll(neutral, true, 16_000);
        taps.poll(neutral, false, 24_000);
        assert_eq!(taps.poll(neutral, true, 32_000), neutral);
    }
}
