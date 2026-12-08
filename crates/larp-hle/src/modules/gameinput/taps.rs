//! Keep a sampled digital KB/M tap visible to one current-reading request
//! for this pad. With an 8 ms poll, a short press and release can both
//! precede the next title frame. Never replay taps on a later device or
//! after a long stall; analog stick motion follows its own rules.
use super::PadState;

const RIGHT_TRIGGER: u16 = 1 << 15;

#[derive(Default)]
pub(super) struct Taps {
    previous: u16,
    pending: u16,
    expires: [u64; 16],
}

fn bits(p: PadState) -> u16 {
    (p.buttons & 0x3fff) as u16 | (u16::from(p.left_trigger > 0.5) << 14) | (u16::from(p.right_trigger > 0.5) << 15)
}

impl Taps {
    pub(super) fn poll(
        &mut self,
        mut keys: PadState,
        active: bool,
        now: u64,
        live_right_trigger: bool,
    ) -> PadState {
        if !active {
            self.previous = 0;
            self.pending = 0;
            return keys;
        }
        let mut down = bits(keys);
        if live_right_trigger {
            // Gas must keep its analog level and go idle as soon as the key is released.
            down &= !RIGHT_TRIGGER;
            self.pending &= !RIGHT_TRIGGER;
        }
        let rising = down & !std::mem::replace(&mut self.previous, down);
        self.pending |= rising;
        let mut check = self.pending;
        while check != 0 {
            let i = check.trailing_zeros() as usize;
            let bit = 1u16 << i;
            check &= !bit;
            if rising & bit != 0 {
                self.expires[i] = now.saturating_add(100_000);
            } else if now >= self.expires[i] {
                self.pending &= !bit;
            }
        }
        keys.buttons |= u32::from(self.pending & 0x3fff);
        if self.pending & (1 << 14) != 0 { keys.left_trigger = 1.0; }
        if self.pending & RIGHT_TRIGGER != 0 { keys.right_trigger = 1.0; }
        keys
    }

    pub(super) fn read(&mut self, pad: PadState) { self.pending &= !bits(pad); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gameinput::A;

    #[test]
    fn a_16ms_press_reaches_a_30fps_reader_once_on_its_own_device() {
        let neutral = PadState::default();
        let held = PadState { buttons: A, right_trigger: 1., ..neutral };
        let mut slots: [Taps; 2] = Default::default();
        for slot in &mut slots {
            slot.poll(held, true, 8_000, false);
            assert_eq!(slot.poll(neutral, true, 24_000, false), held);
        }
        slots[1].read(held);
        assert_eq!(slots[1].poll(neutral, true, 32_000, false), neutral);
        let read = slots[0].poll(neutral, true, 32_000, false);
        assert_eq!(read, held);
        slots[0].read(read);
        assert_eq!(slots[0].poll(neutral, true, 40_000, false), neutral);
    }

    #[test]
    fn unread_edges_expire_independently_and_capture_changes_discard_them() {
        let mut t = Taps::default();
        let rest = PadState::default();
        t.poll(PadState { left_trigger: 1., right_x: 0.8, ..rest }, true, 5, false);
        let second = PadState { buttons: A, ..rest };
        t.poll(second, true, 80_005, false);
        assert_eq!(t.poll(rest, true, 100_005, false), second);
        assert_eq!(t.poll(rest, false, 105_005, false), rest);
        assert_eq!(t.poll(rest, true, 115_005, false), rest);
    }

    #[test]
    fn analog_gas_bypasses_replay_without_changing_other_taps() {
        let mut taps = Taps::default();
        let rest = PadState::default();
        let digital = PadState { buttons: A, left_trigger: 1.0, right_trigger: 1.0, ..rest };
        taps.poll(digital, true, 8_000, false);

        let analog = PadState { right_trigger: 0.7, ..rest };
        let sampled = taps.poll(analog, true, 16_000, true);
        assert_eq!(sampled, PadState { right_trigger: 0.7, ..digital });
        taps.read(sampled);
        assert_eq!(taps.poll(rest, true, 24_000, true), rest);
    }
}
