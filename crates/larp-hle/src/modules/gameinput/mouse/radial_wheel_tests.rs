//! Regression tests for vehicle modifiers, lean, menus and selection wheels.
use super::*;

fn ks(vk: u8) -> KeyState {
    KeyState { virtual_key: vk, ..Default::default() }
}

fn default_bindings() -> Bindings {
    build_bindings(&HashMap::new())
}

#[test]
fn driving_radial_wheel_restores_normal_shift_ctrl_space_actions() {
    let cfg = default_bindings();
    for (vk, expected) in [(0x10, A), (0xA0, A), (0xA1, A), (0x11, LEFT_STICK), (0x20, X)] {
        assert_eq!(eval_buttons_with_radial(&cfg, &[ks(vk)], 0, true, false, true, true), expected);
    }
}

#[test]
fn driving_radial_wheel_preserves_dedicated_vehicle_shortcuts() {
    let mut cfg = default_bindings();
    cfg.horn_vks = vec![b'G'];
    cfg.radio_vks = vec![b'Q'];
    cfg.headlights_vks = vec![b'H'];
    for (vk, expected) in [(b'G', LEFT_STICK), (b'Q', LEFT), (b'H', B)] {
        let keys = [ks(vk), ks(0x10)];
        assert_eq!(eval_buttons_with_radial(&cfg, &keys, 0, true, false, true, true), expected | A);
    }
    // A mouse-bound radio key keeps holding its wheel, rather than falling back to R3.
    cfg.radio_vks = vec![0x04];
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_MIDDLE, true, false, true, true), LEFT);
}

#[test]
fn driving_radial_wheel_restores_classic_profile_without_vehicle_lean() {
    let preset = Profile::Classic.preset().iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect();
    let cfg = build_bindings(&preset);
    for (vk, expected) in [(0x10, LEFT_STICK), (0xA0, LEFT_STICK), (0x20, A), (0x11, B)] {
        let keys = [ks(vk)];
        let mut buttons = eval_buttons_with_radial(&cfg, &keys, 0, true, false, true, true);
        assert_eq!(buttons, expected);
        let (mut lt, mut rt, mut ly) = (0.0, 0.0, 1.0);
        apply_driving_overrides(
            &cfg, &keys, 0, true, false, &mut buttons, &mut lt, &mut rt, &mut ly,
        );
        assert_eq!((buttons, ly), (expected, 0.0));
    }
}

#[test]
fn driving_radial_wheel_honors_custom_binding_and_handbrake() {
    let mut cfg = build_bindings(&parse_ini_text("sprint = RSHIFT\njump = SPACE\n"));
    cfg.handbrake_vk = 0xA1;
    assert_eq!(eval_buttons_with_radial(&cfg, &[ks(0xA1)], 0, true, false, true, true), A);
    cfg.handbrake_vk = 0x05;
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_X1, true, false, true, false), A);
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_X1, true, false, true, true), LEFT_SHOULDER);
}

#[test]
fn driving_radial_wheel_keeps_gas_brake_without_shift_ctrl_lean() {
    let cfg = default_bindings();
    for cinematic in [false, true] {
        for (movement, modifier, expected_lt, expected_rt) in [
            (b'W', 0xA0, 0.0, 1.0),
            (b'S', 0xA2, 1.0, 0.0),
        ] {
            let keys = [ks(movement), ks(modifier)];
            let mut buttons = eval_buttons_with_radial(&cfg, &keys, 0, true, cinematic, true, true);
            let (mut lt, mut rt, mut ly) = (0.0, 0.0, 1.0);
            apply_driving_overrides(&cfg, &keys, 0, true, cinematic, &mut buttons, &mut lt, &mut rt, &mut ly);
            assert_eq!((lt, rt, ly), (expected_lt, expected_rt, 0.0));
        }
    }
}

#[test]
fn radial_state_preserves_on_foot_and_cinematic_controls() {
    let cfg = default_bindings();
    for vk in [0xA0, 0xA2, 0x20, b'W', b'S'] {
        let keys = [ks(vk)];
        assert_eq!(
            eval_buttons_with_radial(&cfg, &keys, 0, false, false, true, true),
            eval_buttons_with_radial(&cfg, &keys, 0, false, false, true, false)
        );
    }
    assert_eq!(eval_buttons_with_radial(&cfg, &[ks(0x20)], 0, true, true, true, false), X);
    assert_eq!(eval_buttons_with_radial(&cfg, &[ks(0x20)], 0, true, false, true, false), A);
}

#[test]
fn driving_forwards_shift_confirm_and_ctrl_boost_with_gas_or_brake() {
    let cfg = default_bindings();
    for cinematic in [false, true] {
        for (modifier, expected) in [(0x10, A), (0xA0, A), (0xA1, A),
            (0x11, LEFT_STICK), (0xA2, LEFT_STICK), (0xA3, LEFT_STICK)] {
            for (movement, expected_lt, expected_rt) in [(b'W', 0.0, 1.0), (b'S', 1.0, 0.0)] {
                let keys = [ks(movement), ks(modifier)];
                let mut buttons = eval_buttons(&cfg, &keys, 0, true, cinematic, true);
                let (mut lt, mut rt, mut ly) = (0.0, 0.0, 0.0);
                apply_driving_overrides(&cfg, &keys, 0, false, cinematic,
                    &mut buttons, &mut lt, &mut rt, &mut ly);
                assert_eq!((buttons, lt, rt, ly), (expected, expected_lt, expected_rt, 0.0));
            }
        }
    }
}

#[test]
fn dedicated_lean_works_in_both_directions_without_button_or_wheel_side_effects() {
    let cfg = default_bindings();
    for (vk, expected_y) in [(0x68, 1.0), (0x62, -1.0)] {
        let keys = [ks(b'W'), ks(vk)];
        for wheel in [false, true] {
            let mut buttons = eval_buttons_with_radial(&cfg, &keys, 0, true, false, true, wheel);
            let (mut lt, mut rt, mut ly) = (0.0, 0.0, 0.0);
            apply_driving_overrides(&cfg, &keys, 0, wheel, false,
                &mut buttons, &mut lt, &mut rt, &mut ly);
            assert_eq!((buttons, lt, rt, ly), (0, 0.0, 1.0, if wheel { 0.0 } else { expected_y }));
        }
    }
}

#[test]
fn custom_and_disabled_lean_bindings_respect_mouse_ownership_and_profiles() {
    let cfg = build_bindings(&parse_ini_text("lean_forward = Mouse4\nlean_backward = none\n"));
    assert!(cfg.lean_backward_vks.is_empty());
    assert_eq!(eval_buttons(&cfg, &[], MB_X1, false, false, true), LEFT_SHOULDER);
    assert_eq!(eval_buttons(&cfg, &[], MB_X1, true, false, true), 0);
    let (mut buttons, mut lt, mut rt, mut ly) = (0, 0.0, 0.0, 0.0);
    apply_driving_overrides(&cfg, &[], MB_X1, false, false,
        &mut buttons, &mut lt, &mut rt, &mut ly);
    assert_eq!(ly, 1.0);
    assert_eq!(eval_buttons_with_radial(&cfg, &[], MB_X1, true, false, true, true), LEFT_SHOULDER);

    let classic = Profile::Classic.preset().iter().map(|&(k,v)| (k.to_owned(),v.to_owned())).collect();
    let cfg = build_bindings(&classic);
    assert_eq!(eval_buttons(&cfg, &[ks(0x10)], 0, true, false, true), LEFT_STICK);
    assert_eq!(eval_buttons(&cfg, &[ks(0x11)], 0, true, false, true), B);
}

#[test]
fn workshop_input_restores_custom_shift_ctrl_and_handbrake_bindings() {
    // The live caller disables driving when HUD_SHOP_MENU is visible.
    let mut cfg = build_bindings(&parse_ini_text("sprint = RSHIFT\ncrouch = LCTRL\n"));
    cfg.handbrake_vk = 0xA1;
    cfg.horn_vks = vec![0xA2];
    cfg.buttons.push((0xA1, X));
    assert_eq!(eval_buttons(&cfg, &[ks(0xA1)], 0, false, false, true), A | X);
    assert_eq!(eval_buttons(&cfg, &[ks(0xA2)], 0, false, false, true), LEFT_STICK);
    assert_eq!(eval_buttons(&cfg, &[ks(0xA1)], 0, true, false, true), A);
}
