//! Optional shared gamepad input (`LARP_SHARED_PAD_INPUT=1`).
//! Keep every connected device, but give each its own readings of the same
//! combined input. F10 and trainer chords are handled before this step.
use super::{PADS, PadState};

pub(super) fn apply(pads: [Option<PadState>; PADS], enabled: bool) -> [Option<PadState>; PADS] {
    if !enabled {
        return pads;
    }
    let mut combined = PadState::default();
    for pad in pads.iter().flatten() {
        combined.buttons |= pad.buttons;
        combined.left_trigger = combined.left_trigger.max(pad.left_trigger);
        combined.right_trigger = combined.right_trigger.max(pad.right_trigger);
        // Choose a whole stick, not x and y from different controllers.
        // Idle noise cannot replace a more deliberate movement; ties keep
        // the earlier host slot instead of alternating between devices.
        if strength(pad.left_x, pad.left_y) > strength(combined.left_x, combined.left_y) {
            combined.left_x = pad.left_x;
            combined.left_y = pad.left_y;
        }
        if strength(pad.right_x, pad.right_y) > strength(combined.right_x, combined.right_y) {
            combined.right_x = pad.right_x;
            combined.right_y = pad.right_y;
        }
    }
    pads.map(|pad| pad.map(|_| combined))
}

fn strength(x: f32, y: f32) -> f32 {
    x * x + y * y
}

#[cfg(test)]
mod tests {
    use super::super::{A, B};
    use super::*;

    #[test]
    fn disabled_preserves_individual_readings_and_disconnected_slots() {
        let first = PadState { buttons: A, left_x: 0.5, ..Default::default() };
        let second = PadState { buttons: B, right_trigger: 0.75, ..Default::default() };
        let pads = [Some(first), None, Some(second), None];
        assert_eq!(apply(pads, false), pads);
    }

    #[test]
    fn combines_buttons_and_max_triggers_without_connecting_empty_slots() {
        let first = PadState {
            buttons: A,
            left_trigger: 0.25,
            right_trigger: 0.75,
            ..Default::default()
        };
        let second = PadState {
            buttons: B,
            left_trigger: 0.5,
            right_trigger: 0.25,
            ..Default::default()
        };
        let expected = PadState {
            buttons: A | B,
            left_trigger: 0.5,
            right_trigger: 0.75,
            ..Default::default()
        };
        assert_eq!(
            apply([Some(first), None, Some(second), None], true),
            [Some(expected), None, Some(expected), None],
        );
        assert_eq!(apply([None; PADS], true), [None; PADS]);
    }

    #[test]
    fn chooses_stronger_whole_sticks_independently() {
        let first = PadState {
            left_x: -0.75,
            right_x: 0.5,
            right_y: 0.5,
            ..Default::default()
        };
        let second = PadState {
            left_x: 0.5,
            left_y: 0.5,
            right_y: -0.75,
            ..Default::default()
        };
        let expected = PadState { left_x: -0.75, right_y: -0.75, ..Default::default() };
        assert_eq!(
            apply([Some(first), Some(second), None, None], true),
            [Some(expected), Some(expected), None, None],
        );
    }

    #[test]
    fn equal_stick_strength_keeps_the_earlier_connected_slot() {
        let first = PadState {
            left_x: 0.5,
            left_y: 0.5,
            right_x: -0.5,
            ..Default::default()
        };
        let second = PadState {
            left_x: 0.5,
            left_y: -0.5,
            right_y: 0.5,
            ..Default::default()
        };
        assert_eq!(
            apply([None, Some(first), Some(second), None], true),
            [None, Some(first), Some(first), None],
        );
    }
}
