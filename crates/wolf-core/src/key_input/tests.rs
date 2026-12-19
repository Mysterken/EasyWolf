//! Unit tests of the `key_input` module.

use super::*;
use crate::input::{DirectionRepeat, DirectionState, HeldFrames, RepeatSettings};
use pretty_assertions::assert_eq;

/// Decodes with variable references reading as themselves.
fn decode(int_args: &[i32]) -> Option<KeyInput> {
    KeyInput::decode(int_args, |raw| raw)
}

impl KeyInput {
    /// A poll of `keys`, held since the frame before.
    fn code(&self, keys: &InputSnapshot) -> i32 {
        self.poll(&ControlInput::between(keys, keys))
    }
}

fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
    let mut keys = InputSnapshot::default();
    f(&mut keys);
    keys
}

#[test]
fn only_device_0_reads_the_basic_keys() {
    let reads = |flags| decode(&[1_600_010, flags]).unwrap().reads_basic_keys();
    assert!(reads(0x01));
    assert!(reads(0xB0));
    assert!(!reads(0x101), "keyboard");
    assert!(!reads(0x201), "pad");
    assert!(!reads(0x20310), "mouse");
}

#[test]
fn the_analog_stick_device_decodes_modes_1_to_14() {
    for mode in 1..=14 {
        let input = decode(&[1_600_010, 0x400 | mode]).unwrap();
        assert_eq!(
            input.device,
            KeyDevice::Stick {
                mode: u8::try_from(mode).unwrap()
            }
        );
        // The low nibble is the mode, not a set of directions.
        assert_eq!(input.directions, DirectionKeys::None);
        assert!(!input.reads_basic_keys());
        assert!(!input.reads_mouse());
    }
    assert!(decode(&[1_600_010, 0x400]).is_none(), "mode 0");
    assert!(decode(&[1_600_010, 0x40F]).is_none(), "mode 15");
}

#[test]
fn the_analog_stick_reads_a_centered_stick() {
    let stick = decode(&[1_600_010, 0x405]).unwrap();
    let pressed = keys(|keys| keys.action = true);
    assert_eq!(stick.code(&pressed), 0);
    assert_eq!(stick.code(&InputSnapshot::default()), 0);
    assert_eq!(stick.frames_held(&HeldFrames::default()), 0);
    // The frames-held read (read 4) gives 0 too.
    let held = decode(&[1_600_010, 0x4_0405]).unwrap();
    assert_eq!(held.frames_held(&HeldFrames::default()), 0);
    assert_eq!(held.code(&pressed), 0);
}

#[test]
fn the_pov_hat_device_decodes_every_mode() {
    for mode in 0..=15 {
        let input = decode(&[1_600_015, 0x500 | mode]).unwrap();
        assert_eq!(
            input.device,
            KeyDevice::Pov {
                mode: u8::try_from(mode).unwrap()
            }
        );
        // The low nibble is the mode, not a set of directions.
        assert_eq!(input.directions, DirectionKeys::None);
        assert!(!input.wait);
    }
}

#[test]
fn the_pov_hat_reads_a_centered_hat() {
    let hat = decode(&[1_600_015, 0x501]).unwrap();
    let pressed = keys(|keys| keys.up = true);
    assert_eq!(hat.code(&pressed), 0);
    assert_eq!(hat.code(&InputSnapshot::default()), 0);
    assert_eq!(hat.frames_held(&HeldFrames::default()), 0);
    for flags in [0x2_0501, 0x4_0501] {
        let read = decode(&[1_600_015, flags]).unwrap();
        assert_eq!(read.code(&pressed), 0, "{flags:#x}");
        assert_eq!(read.frames_held(&HeldFrames::default()), 0, "{flags:#x}");
    }
}

#[test]
fn a_pov_hat_wait_decodes_as_a_wait() {
    assert!(decode(&[1, 0x581]).unwrap().wait);
}

#[test]
fn a_wait_is_kept_over_a_poll_of_the_same_tick() {
    let mut reads = BasicKeyReads::default();
    reads.record(false, BasicKeyRead::Polled);
    reads.record(false, BasicKeyRead::Waiting);
    reads.record(false, BasicKeyRead::Polled);
    reads.record(true, BasicKeyRead::Polled);
    assert_eq!(
        reads,
        BasicKeyReads {
            main: Some(BasicKeyRead::Waiting),
            parallel: Some(BasicKeyRead::Polled),
        }
    );
}

#[test]
fn decodes_the_sample_game_forms() {
    // "Pausing Message": wait for confirm or cancel.
    let pause = decode(&[1_600_010, 176]).unwrap();
    assert_eq!(
        pause,
        KeyInput {
            dest: 1_600_010,
            directions: DirectionKeys::None,
            confirm: true,
            cancel: true,
            sub: false,
            wait: true,
            read: KeyRead::Held,
            device: KeyDevice::Basic,
        }
    );
    // "Check the up and down keys" / "the left and right keys".
    let up_down = decode(&[1_600_020, 7]).unwrap();
    assert_eq!(
        (up_down.directions, up_down.wait),
        (DirectionKeys::UpDown, false)
    );
    let left_right = decode(&[1_600_021, 8]).unwrap();
    assert_eq!(left_right.directions, DirectionKeys::LeftRight);
    // U-Window "End with Sub Key": 4 directions and all three buttons.
    let select = decode(&[1_600_020, 241]).unwrap();
    assert!(select.confirm && select.cancel && select.sub && select.wait);
    assert_eq!(select.directions, DirectionKeys::Four);
    // The key-config screens (CE 132 lines 432 and 508): any keyboard
    // key, any pad button; the basic keys' bits are not read.
    let keyboard = decode(&[1_600_021, 257, 100]).unwrap();
    assert_eq!(keyboard.device, KeyDevice::Keyboard { key: None });
    let pad = decode(&[1_600_021, 512, 100]).unwrap();
    assert_eq!(pad.device, KeyDevice::Pad { key: None });
    // CE 131 line 31: is Left Ctrl (100 + DIK_LCONTROL) held? The code
    // is a variable reference, resolved once.
    let ctrl = KeyInput::decode(&[1_600_004, 4352, 1_600_001], |_| 129).unwrap();
    assert_eq!(ctrl.device, KeyDevice::Keyboard { key: Some(129) });
    // Read 4 counts frames.
    assert_eq!(
        decode(&[1, 0x4_0100]).map(|input| input.read),
        Some(KeyRead::FramesHeld)
    );
    // A wait with read 4.
    assert_eq!(
        decode(&[1, 0x4_0090]).map(|key| (key.wait, key.read)),
        Some((true, KeyRead::FramesHeld))
    );
    // Not supported: the touch device, a single basic key, the reads
    // past 4, unknown bits; bad directions; too few arguments.
    for args in [
        &[1, 0x400][..],
        &[1, 0x600],
        &[1, 0x700],
        &[1, 0x1000, 10],
        &[1, 0x5_0010],
        &[1, 0x2000],
        &[1, 9],
        &[1],
    ] {
        assert_eq!(decode(args), None, "{args:?}");
    }
}

#[test]
fn decodes_mouse_left_click_pressed() {
    // Woditor v3 common event 40: 0x20310, the left button, pressed.
    let click = decode(&[1_600_010, 131_856]).unwrap();
    assert_eq!(
        (click.device, click.read),
        (
            KeyDevice::Mouse {
                mode: MouseReadMode::Buttons {
                    left: true,
                    right: false,
                    middle: false,
                },
            },
            KeyRead::Pressed
        )
    );
    // Without mouse telemetry nothing is clicked.
    assert_eq!(click.code(&InputSnapshot::default()), 0);
}

#[test]
fn the_mouse_buttons_read_20_21_and_22_when_pressed() {
    use crate::input::MouseState;
    let mouse = |left, right, middle| InputSnapshot {
        mouse: MouseState {
            x: 40,
            y: 50,
            left,
            right,
            middle,
            wheel: 0,
            ..MouseState::NONE
        },
        ..InputSnapshot::default()
    };
    // The frame a button goes down (nothing was held before).
    let press = |input: &KeyInput, now: InputSnapshot| input.poll(&ControlInput::press(now));
    // CE 40's `0x20310`: the left button, read 2 (pressed this frame).
    let left = decode(&[1_600_010, 131_856]).unwrap();
    assert_eq!(press(&left, mouse(true, false, false)), 20);
    assert_eq!(press(&left, mouse(false, true, true)), 0, "other buttons");
    // The right (`0x20320`) and the middle (`0x20340`) button.
    let right = decode(&[1_600_010, 0x2_0320]).unwrap();
    let middle = decode(&[1_600_010, 0x2_0340]).unwrap();
    assert_eq!(press(&right, mouse(false, true, false)), 21);
    assert_eq!(press(&middle, mouse(false, false, true)), 22);
    // A button read together answers with the first one down.
    let any = decode(&[1_600_010, 0x2_0370]).unwrap();
    assert_eq!(press(&any, mouse(false, true, true)), 21);
    assert_eq!(press(&any, mouse(true, true, true)), 20);
}

#[test]
fn a_held_button_is_pressed_once_and_released_once() {
    use crate::input::MouseState;
    let down = InputSnapshot {
        mouse: MouseState {
            left: true,
            ..MouseState::default()
        },
        ..InputSnapshot::default()
    };
    let up = InputSnapshot::default();
    let step = |before: InputSnapshot, now: InputSnapshot| ControlInput {
        held: now,
        previous: before,
        pressed: now.pressed_since(&before),
        ..ControlInput::press(now)
    };
    let pressed = decode(&[0, 0x2_0310]).unwrap();
    let held = decode(&[0, 0x1_0310]).unwrap();
    let released = decode(&[0, 0x3_0310]).unwrap();
    assert_eq!(pressed.poll(&step(up, down)), 20, "the frame it goes down");
    assert_eq!(pressed.poll(&step(down, down)), 0, "not again while held");
    assert_eq!(held.poll(&step(down, down)), 20);
    assert_eq!(released.poll(&step(down, up)), 20);
    assert_eq!(released.poll(&step(up, up)), 0);
}

#[test]
fn without_presses_hides_the_mouse_click_edge_but_not_the_held_button() {
    use crate::input::MouseState;
    let down = InputSnapshot {
        mouse: MouseState {
            left: true,
            ..MouseState::default()
        },
        ..InputSnapshot::default()
    };
    let click = ControlInput::between(&down, &InputSnapshot::default());
    let pressed = decode(&[0, 0x2_0310]).unwrap();
    let held = decode(&[0, 0x1_0310]).unwrap();
    let held_wait = decode(&[0, 0x1_0390]).unwrap();
    assert_eq!(pressed.poll(&click), 20, "the click is seen");
    assert_eq!(
        held_wait.wait_code(&click, false),
        20,
        "a wait sees the new press"
    );
    let taken = click.without_presses();
    assert_eq!(pressed.poll(&taken), 0, "pressed edge taken");
    assert_eq!(held_wait.wait_code(&taken, false), 0, "wait edge taken");
    assert_eq!(held.poll(&taken), 20, "a plain held read still sees it");
}

#[test]
fn the_mouse_position_reads_the_pointer_and_the_wheel_the_notches() {
    use crate::input::MouseState;
    let at = |wheel| InputSnapshot {
        mouse: MouseState {
            x: 123,
            y: -4,
            wheel,
            ..MouseState::default()
        },
        ..InputSnapshot::default()
    };
    assert_eq!(decode(&[0, 0x301]).unwrap().code(&at(0)), 123);
    assert_eq!(decode(&[0, 0x302]).unwrap().code(&at(0)), -4);
    // The wheel: positive up, negative down, 0 when it did not turn.
    let wheel = decode(&[0, 0x303]).unwrap();
    assert_eq!(wheel.code(&at(3)), 3, "up");
    assert_eq!(wheel.code(&at(-2)), -2, "down");
    assert_eq!(wheel.code(&at(0)), 0, "still");
    // The position modes ignore the wheel.
    assert_eq!(decode(&[0, 0x301]).unwrap().code(&at(5)), 123);
}

#[test]
fn decodes_the_mouse_position_and_wheel_modes() {
    let mode = |flags| match decode(&[1_600_010, flags]).unwrap().device {
        KeyDevice::Mouse { mode } => mode,
        device => panic!("not the mouse: {device:?}"),
    };
    assert_eq!(mode(0x301), MouseReadMode::PositionX);
    assert_eq!(mode(0x302), MouseReadMode::PositionY);
    assert_eq!(mode(0x303), MouseReadMode::Wheel);
    assert_eq!(decode(&[1_600_010, 0x304]), None);
    // Every read of the mouse gives 0 without telemetry, a wait included.
    for flags in [0x301, 0x302, 0x303, 0x370, 0x4_0370, 0x3_0350] {
        let input = decode(&[1_600_010, flags]).unwrap();
        assert_eq!(input.code(&InputSnapshot::default()), 0, "{flags:#x}");
    }
}

#[test]
fn keyboard_reads_give_100_plus_the_key_code() {
    let held = |codes: &[u8]| {
        keys(|k| {
            for &code in codes {
                k.keys.set(code, true);
            }
        })
    };
    let any = decode(&[0, 0x101, 100]).unwrap();
    assert_eq!(any.code(&held(&[])), 0);
    assert_eq!(any.code(&held(&[0x2C])), 144, "Z");
    assert_eq!(any.code(&held(&[0x2D, 0x2C])), 144, "the lowest code");
    // Escape, Enter, Shift, Space... are passed over, and codes past
    // 0x92 (the arrows, right Ctrl) are not read.
    assert_eq!(any.code(&held(&[0x01, 0x1C, 0x2A, 0x39, 0xC8, 0x9D])), 0);
    assert_eq!(any.code(&held(&[0x92])), 246);
    // One key: its code when held, else 0, whatever else is held.
    let ctrl = decode(&[0, 0x1100, 129]).unwrap();
    assert_eq!(ctrl.code(&held(&[0x1D])), 129);
    assert_eq!(ctrl.code(&held(&[0x2C])), 0);
    let up = decode(&[0, 0x1100, 100 + 0xC8]).unwrap();
    assert_eq!(up.code(&held(&[0xC8])), 300, "single keys reach every code");
    // A code outside 100..=355 reads any key.
    let outside = decode(&[0, 0x1100, 99]).unwrap();
    assert_eq!(outside.code(&held(&[0x2C])), 144);
    // Read 1 is read 0.
    let read_one = decode(&[0, 0x1_1100, 129]).unwrap();
    assert_eq!(read_one.code(&held(&[0x1D])), 129);
}

#[test]
fn pad_reads_give_300_plus_the_button() {
    let buttons = |bits: u16| keys(|k| k.pad_buttons = bits);
    let any = decode(&[0, 0x200, 100]).unwrap();
    assert_eq!(any.code(&buttons(0)), 0);
    assert_eq!(any.code(&buttons(0b1)), 301);
    assert_eq!(any.code(&buttons(0b110)), 302, "the lowest button");
    assert_eq!(any.code(&buttons(1 << 14)), 315);
    assert_eq!(any.code(&buttons(1 << 15)), 0, "no button 16");
    let third = decode(&[0, 0x1200, 303]).unwrap();
    assert_eq!(third.code(&buttons(0b100)), 303);
    assert_eq!(third.code(&buttons(0b1)), 0);
    let none = decode(&[0, 0x1200, 318]).unwrap();
    assert_eq!(none.code(&buttons(u16::MAX)), 0);
}

#[test]
fn idle_keys_read_zero() {
    for flags in [1, 2, 7, 8, 16, 48, 176, 241] {
        let input = decode(&[0, flags]).unwrap();
        assert_eq!(input.code(&InputSnapshot::default()), 0, "{flags}");
    }
}

#[test]
fn each_key_reads_its_code() {
    let all = decode(&[0, 0x72]).unwrap(); // 8 directions + buttons
    assert_eq!(all.code(&keys(|k| k.action = true)), KEY_CONFIRM);
    assert_eq!(all.code(&keys(|k| k.cancel = true)), KEY_CANCEL);
    assert_eq!(all.code(&keys(|k| k.sub = true)), KEY_SUB);
    assert_eq!(all.code(&keys(|k| k.up = true)), 8);
    assert_eq!(all.code(&keys(|k| k.down = true)), 2);
    assert_eq!(all.code(&keys(|k| k.left = true)), 4);
    assert_eq!(all.code(&keys(|k| k.right = true)), 6);
    assert_eq!(
        all.code(&keys(|k| (k.down, k.right) = (true, true))),
        3,
        "8 directions read diagonals"
    );
    // Keys outside the mask read 0: Town Exit's confirm/cancel poll.
    let town_exit = decode(&[0, 48]).unwrap();
    assert_eq!(town_exit.code(&keys(|k| k.sub = true)), 0);
    assert_eq!(town_exit.code(&keys(|k| k.up = true)), 0);
    assert!(town_exit.code(&keys(|k| k.cancel = true)) >= 10);
}

#[test]
fn direction_modes_filter_axes() {
    let read = |flags: i32, f: fn(&mut InputSnapshot)| decode(&[0, flags]).unwrap().code(&keys(f));
    let down_right = |k: &mut InputSnapshot| (k.down, k.right) = (true, true);
    // Down and right pressed together: right, gone through later,
    // counts for 4 directions.
    assert_eq!(read(1, down_right), 6);
    assert_eq!(read(7, down_right), 2);
    assert_eq!(read(8, down_right), 6);
    assert_eq!(read(7, |k| k.left = true), 0, "up/down ignores left");
    assert_eq!(read(8, |k| k.up = true), 0);
    assert_eq!(read(3, |k| k.up = true), 8);
    assert_eq!(read(3, |k| k.down = true), 0);
    assert_eq!(read(4, |k| k.down = true), 2);
    assert_eq!(read(5, |k| k.left = true), 4);
    assert_eq!(read(6, |k| k.right = true), 6);
    assert_eq!(read(6, |k| k.left = true), 0);
    // Buttons come before directions.
    assert_eq!(read(0x31, |k| (k.up, k.action) = (true, true)), KEY_CONFIRM);
}

/// The frame holding `now` after one holding `before`.
fn frame(before: InputSnapshot, now: InputSnapshot) -> ControlInput {
    ControlInput::between(&now, &before)
}

/// The direction codes of each frame holding `frames` in turn, from
/// rest.
fn settle(frames: &[InputSnapshot]) -> Vec<DirectionCodes> {
    let mut state = DirectionState::NONE;
    let mut before = InputSnapshot::NONE;
    frames
        .iter()
        .map(|now| {
            state = state.next(now, &before);
            before = *now;
            state.codes()
        })
        .collect()
}

/// The last frame of `frames` held in turn from rest, as the event
/// runner hands it to command 123.
fn last_frame(frames: &[InputSnapshot]) -> ControlInput {
    let codes = settle(frames);
    let at = |index: Option<usize>| index.and_then(|i| frames.get(i)).copied();
    let last = frames.len().checked_sub(1);
    let now = at(last).unwrap_or_default();
    let before = at(last.and_then(|i| i.checked_sub(1))).unwrap_or_default();
    ControlInput {
        directions: codes.last().copied().unwrap_or_default(),
        previous_directions: codes.iter().rev().nth(1).copied().unwrap_or_default(),
        ..ControlInput::between(&now, &before)
    }
}

/// The last frame of `frames` held in turn from rest, with its wait
/// codes and frames counted, as the event runner makes it with the
/// key repeat `settings`.
fn wait_frame(frames: &[InputSnapshot], settings: &RepeatSettings) -> ControlInput {
    let mut state = DirectionState::NONE;
    let mut repeat = DirectionRepeat::NONE;
    let mut held = HeldFrames::NONE;
    let mut before = InputSnapshot::NONE;
    let mut control = ControlInput::NONE;
    for now in frames {
        let previous = state.codes();
        state = state.next(now, &before);
        let codes = state.codes();
        repeat = repeat.next(&codes, &previous);
        held.update(now, &codes);
        control = ControlInput {
            held_frames: held,
            directions: codes,
            previous_directions: previous,
            wait: WaitCodes::pressed(now, &before, &codes, &previous)
                .repeated(&codes, repeat, &held, settings),
            ..ControlInput::between(now, &before)
        };
        before = *now;
    }
    control
}

#[test]
fn direction_waits_read_the_wait_codes() {
    // The held read of a wait.
    let up = keys(|k| k.up = true);
    let down = keys(|k| k.down = true);
    let up_down = keys(|k| (k.up, k.down) = (true, true));
    let up_left = keys(|k| (k.up, k.left) = (true, true));
    let wait = |mode: i32, frames: &[InputSnapshot]| {
        decode(&[0, 0x80 | mode])
            .unwrap()
            .wait_code(&wait_frame(frames, &RepeatSettings::DEFAULT), false)
    };
    // 4-Dir: this frame's press; a key held on does not answer.
    assert_eq!(wait(1, &[up]), 8);
    assert_eq!(wait(1, &[up, up]), 0);
    assert_eq!(wait(1, &[up, up_left]), 4);
    assert_eq!(wait(1, &[up_left, up]), 0, "a release presses nothing");
    // 8-Dir: a changed code; a diagonal held on does not answer.
    assert_eq!(wait(2, &[up_left, up_left]), 0);
    assert_eq!(wait(2, &[up, up_left]), 7);
    assert_eq!(wait(2, &[up_left, up]), 8);
    // Up/Down: the axis code when its key was pressed.
    assert_eq!(wait(7, &[up, up_down]), 2);
    assert_eq!(wait(7, &[up, up_down, up]), 0);
    assert_eq!(wait(7, &[up, up_left]), 0);
    // Up Only: its press, or held on a frame 4-Dir's wait code reads one.
    assert_eq!(wait(3, &[up]), 8);
    assert_eq!(wait(3, &[up, up]), 0);
    assert_eq!(wait(3, &[up, up_left]), 8);
    assert_eq!(wait(3, &[down, up_down]), 8);
    assert_eq!(wait(4, &[up, up_left]), 0);
    // Held, the direction repeats on the 17th frame (system variables
    // 15 / 16 at 16 / 5), and every 5th after.
    assert_eq!(wait(1, &[down; 16]), 0);
    assert_eq!(wait(1, &[down; 17]), 2);
    assert_eq!(wait(1, &[down; 22]), 2);
    assert_eq!(
        wait(4, &[down; 17]),
        2,
        "single keys repeat through 4-Dir's"
    );
    assert_eq!(wait(3, &[up_left; 17]), 8);
    assert_eq!(wait(2, &[up_left; 17]), 7);
}

#[test]
fn repeating_confirm_and_cancel_answer_and_hold_the_directions() {
    // System variable 59 at 1: confirm held answers a wait on its
    // repeat frames.
    let confirm = keys(|k| k.action = true);
    let confirm_down = keys(|k| (k.action, k.down) = (true, true));
    let cancel = keys(|k| k.cancel = true);
    let cancel_down = keys(|k| (k.cancel, k.down) = (true, true));
    let on = RepeatSettings {
        confirm: 1,
        cancel: 1,
        ..RepeatSettings::DEFAULT
    };
    let wait = |flags: i32, frames: &[InputSnapshot], settings: &RepeatSettings| {
        decode(&[0, 0x80 | flags])
            .unwrap()
            .wait_code(&wait_frame(frames, settings), false)
    };
    assert_eq!(wait(0x10, &[confirm; 15], &on), 0);
    assert_eq!(wait(0x10, &[confirm; 16], &on), KEY_CONFIRM);
    assert_eq!(wait(0x10, &[confirm; 16], &RepeatSettings::DEFAULT), 0);
    // Held with the variable odd, confirm keeps a wait that reads it
    // from the directions (`edx`)...
    assert_eq!(wait(0x11, &[confirm, confirm_down], &on), 0);
    assert_eq!(
        wait(0x11, &[confirm, confirm_down], &RepeatSettings::DEFAULT),
        2
    );
    // ... but not a wait that does not read confirm, and not a single
    // key's press.
    assert_eq!(wait(0x21, &[confirm, confirm_down], &on), 2);
    assert_eq!(wait(0x14, &[confirm, confirm_down], &on), 2);
    // 3 is odd: the directions are held, but confirm does not repeat.
    let three = RepeatSettings {
        confirm: 3,
        ..RepeatSettings::DEFAULT
    };
    assert_eq!(wait(0x11, &[confirm, confirm_down], &three), 0);
    assert_eq!(wait(0x10, &[confirm; 16], &three), 0);
    // Cancel alike.
    assert_eq!(wait(0x21, &[cancel, cancel_down], &on), 0);
    assert_eq!(
        wait(0x21, &[cancel, cancel_down], &RepeatSettings::DEFAULT),
        2
    );
}

#[test]
fn opposite_keys_read_the_last_one_pressed() {
    // The multi-key modes read the frame's settled codes.
    let up = keys(|k| k.up = true);
    let down = keys(|k| k.down = true);
    let both = keys(|k| (k.up, k.down) = (true, true));
    let up_left = keys(|k| (k.up, k.left) = (true, true));
    let poll = |flags: i32, frames: &[InputSnapshot]| {
        decode(&[0, flags]).unwrap().poll(&last_frame(frames))
    };
    // Up/Down: down pressed while up is held reads 2; let go, 8 again.
    assert_eq!(poll(7, &[up, both]), 2);
    assert_eq!(poll(7, &[up, both, up]), 8);
    assert_eq!(poll(7, &[down, both]), 8);
    // 8 directions: the axes settled first, then combined.
    let all = keys(|k| (k.up, k.down, k.left) = (true, true, true));
    assert_eq!(poll(2, &[up, all]), 1);
    // 4 directions: left pressed while up is held takes over; let go,
    // up comes back; the other way round.
    assert_eq!(poll(1, &[up, up_left]), 4);
    assert_eq!(poll(1, &[up, up_left, up]), 8);
    assert_eq!(poll(1, &[keys(|k| k.left = true), up_left]), 8);
    // "Up Only" reads its own key whatever else is held.
    assert_eq!(poll(3, &[down, both]), 8);
    assert_eq!(poll(4, &[up, both]), 2);
    // Read 2: the code when it changed, here from 8 to 2.
    assert_eq!(poll(0x2_0007, &[up, both]), 2);
    assert_eq!(poll(0x2_0007, &[up, both, both]), 0);
    // Read 3: the code let go when none counts any more.
    assert_eq!(poll(0x3_0007, &[up, both, InputSnapshot::NONE]), 2);
}

#[test]
fn reads_two_and_three_take_presses_and_releases() {
    // confirm pressed, then released.
    let up = keys(|k| k.up = true);
    let confirm = keys(|k| k.action = true);
    let none = InputSnapshot::NONE;
    let pressed = decode(&[0, 0x2_0010]).unwrap();
    let released = decode(&[0, 0x3_0010]).unwrap();
    assert_eq!(pressed.read, KeyRead::Pressed);
    assert_eq!(pressed.poll(&frame(none, confirm)), KEY_CONFIRM);
    assert_eq!(pressed.poll(&frame(confirm, confirm)), 0, "held on");
    assert_eq!(released.poll(&frame(confirm, confirm)), 0);
    assert_eq!(released.poll(&frame(confirm, none)), KEY_CONFIRM);
    // Four directions read their code when it changes, and
    // the code let go when none is held.
    let right = keys(|k| k.right = true);
    let four_pressed = decode(&[0, 0x2_0001]).unwrap();
    assert_eq!(four_pressed.poll(&frame(none, up)), 8);
    assert_eq!(four_pressed.poll(&frame(up, up)), 0);
    assert_eq!(four_pressed.poll(&frame(up, right)), 6, "changed");
    let four_released = decode(&[0, 0x3_0001]).unwrap();
    assert_eq!(four_released.poll(&frame(up, none)), 8);
    assert_eq!(four_released.poll(&frame(up, right)), 0, "one still held");
    // A single direction reads its own key's press or release.
    let up_only = decode(&[0, 0x3_0003]).unwrap();
    assert_eq!(up_only.poll(&frame(up, none)), 8);
    assert_eq!(up_only.poll(&frame(right, none)), 0);
    // Keyboard and pad reads alike.
    let z = keys(|k| k.keys.set(0x2C, true));
    let any_key_pressed = decode(&[0, 0x2_0100]).unwrap();
    assert_eq!(any_key_pressed.poll(&frame(none, z)), 144);
    assert_eq!(any_key_pressed.poll(&frame(z, z)), 0);
    let ctrl_released = decode(&[0, 0x3_1100, 129]).unwrap();
    let ctrl = keys(|k| k.keys.set(0x1D, true));
    assert_eq!(ctrl_released.poll(&frame(ctrl, none)), 129);
    assert_eq!(ctrl_released.poll(&frame(none, ctrl)), 0);
    let button = keys(|k| k.pad_buttons = 0b10);
    let any_button_released = decode(&[0, 0x3_0200]).unwrap();
    assert_eq!(any_button_released.poll(&frame(button, none)), 302);
    assert_eq!(any_button_released.poll(&frame(none, button)), 0);
}

#[test]
fn read_four_gives_the_frames_held() {
    let input = |counted: &[InputSnapshot]| {
        let mut frames = HeldFrames::NONE;
        for (keys, codes) in counted.iter().zip(settle(counted)) {
            frames.update(keys, &codes);
        }
        let now = counted.last().copied().unwrap_or_default();
        ControlInput {
            held_frames: frames,
            ..ControlInput::between(&now, &now)
        }
    };
    let read =
        |args: &[i32], counted: &[InputSnapshot]| decode(args).unwrap().poll(&input(counted));
    let confirm = keys(|k| k.action = true);
    let cancel_up = keys(|k| (k.cancel, k.up) = (true, true));
    let none = InputSnapshot::NONE;
    // Confirm held 3 frames; let go, 0.
    assert_eq!(read(&[0, 0x4_0010], &[confirm; 3]), 3);
    assert_eq!(read(&[0, 0x4_0010], &[confirm, confirm, none]), 0);
    // The most frames of the keys read: cancel 2, up 3 (directions
    // count even though a button is held).
    let up = keys(|k| k.up = true);
    assert_eq!(read(&[0, 0x4_0021], &[up, cancel_up, cancel_up]), 3);
    assert_eq!(read(&[0, 0x4_0020], &[up, cancel_up, cancel_up]), 2);
    assert_eq!(read(&[0, 0x4_0010], &[up, cancel_up, cancel_up]), 0);
    // The direction mode's own counter: "Up Only" 3, "Left
    // Only" 0, "Up/Down" 3, "Left/Right" 0.
    for (mode, frames) in [(3, 3), (5, 0), (7, 3), (8, 0)] {
        assert_eq!(read(&[0, 0x4_0000 | mode], &[up; 3]), frames, "{mode}");
    }
    // A keyboard key, and any key: the most frames of the scan
    // (`cmovg`), X (3) though Z (2) comes first.
    let z = keys(|k| k.keys.set(0x2C, true));
    let x = keys(|k| k.keys.set(0x2D, true));
    let zx = keys(|k| {
        k.keys.set(0x2C, true);
        k.keys.set(0x2D, true);
    });
    assert_eq!(read(&[0, 0x4_1100, 144], &[z, z]), 2);
    assert_eq!(read(&[0, 0x4_1100, 145], &[z, zx]), 1);
    assert_eq!(read(&[0, 0x4_0100], &[z, zx, zx]), 3);
    assert_eq!(read(&[0, 0x4_0100], &[x, zx, zx]), 3);
    // A pad button, and any button: the most frames, button 3 (4)
    // though button 1 (2) comes first.
    let button = keys(|k| k.pad_buttons = 0b100);
    let buttons = keys(|k| k.pad_buttons = 0b101);
    assert_eq!(read(&[0, 0x4_1200, 303], &[button; 4]), 4);
    assert_eq!(read(&[0, 0x4_0200], &[button; 4]), 4);
    assert_eq!(read(&[0, 0x4_1200, 301], &[button; 4]), 0);
    assert_eq!(read(&[0, 0x4_0200], &[button, button, buttons, buttons]), 4);
    // Counter base: pad button 1 is the first counter.
    let first = keys(|k| k.pad_buttons = 0b1);
    assert_eq!(read(&[0, 0x4_1200, 301], &[first; 2]), 2);
    // A count of exactly 2,000,000,000 is stored as 0.
    let mut long = input(&[confirm]);
    long.held_frames.confirm = 2_000_000_000;
    assert_eq!(decode(&[0, 0x4_0010]).unwrap().poll(&long), 0);
    long.held_frames.confirm = 2_000_000_001;
    assert_eq!(decode(&[0, 0x4_0010]).unwrap().poll(&long), 2_000_000_001);
    // A wait with read 4 answers on the first frame a key read has a
    // count, with that count.
    let wait = decode(&[0, 0x4_0090]).unwrap();
    assert_eq!(wait.wait_code(&input(&[none]), true), 0);
    assert_eq!(wait.wait_code(&input(&[z]), false), 0, "Z is not confirm");
    assert_eq!(wait.wait_code(&input(&[none, confirm]), false), 1);
    let any_key = decode(&[0, 0x4_0180]).unwrap();
    assert_eq!(any_key.wait_code(&input(&[z, z]), true), 2);
}

#[test]
fn keyboard_and_pad_waits_take_a_new_press() {
    let z = keys(|k| k.keys.set(0x2C, true));
    let zx = keys(|k| {
        k.keys.set(0x2C, true);
        k.keys.set(0x2D, true);
    });
    let none = InputSnapshot::NONE;
    let any_key = decode(&[0, 0x180]).unwrap();
    assert!(any_key.wait);
    // The first key pressed on the command's own frame is noted and
    // passed over; one pressed with it answers.
    assert_eq!(any_key.wait_code(&frame(none, z), true), 0);
    assert_eq!(any_key.wait_code(&frame(none, zx), true), 145, "X");
    // Later, a key held from before does not answer; a new one does.
    assert_eq!(any_key.wait_code(&frame(z, z), false), 0);
    assert_eq!(any_key.wait_code(&frame(none, z), false), 144);
    // A release never answers a wait for any key.
    let any_released = decode(&[0, 0x3_0180]).unwrap();
    assert_eq!(any_released.wait_code(&frame(z, none), false), 0);
    // One key answers its own press, even on the command's frame.
    let ctrl = keys(|k| k.keys.set(0x1D, true));
    let ctrl_wait = decode(&[0, 0x1180, 129]).unwrap();
    assert_eq!(ctrl_wait.wait_code(&frame(none, ctrl), true), 129);
    // ... and again while it stays down: a game loops on a wait for one key to poll it held (the
    // dash common event, key A), so only the scan for any key needs a new press.
    assert_eq!(ctrl_wait.wait_code(&frame(ctrl, ctrl), false), 129);
    assert_eq!(ctrl_wait.wait_code(&frame(ctrl, none), false), 0);
    // Pad: the buttons down on the command's frame are passed over.
    let button = keys(|k| k.pad_buttons = 0b1);
    let any_button = decode(&[0, 0x280]).unwrap();
    assert_eq!(any_button.wait_code(&frame(none, button), true), 0);
    assert_eq!(any_button.wait_code(&frame(button, button), false), 0);
    assert_eq!(any_button.wait_code(&frame(none, button), false), 301);
}

fn command(opcode: u32, int_args: &[i32]) -> wolf_parsers::EventCommand {
    wolf_parsers::EventCommand {
        command_type: opcode,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

fn scan(commands: &[wolf_parsers::EventCommand]) -> KeyRequirements {
    scan_key_requirements(commands)
}

#[test]
fn a_game_without_key_input_commands_reads_nothing() {
    let commands = [command(101, &[0, 0]), command(122, &[1, 2, 3])];
    assert_eq!(scan(&commands), KeyRequirements::NONE);
    assert_eq!(scan(&[]), KeyRequirements::NONE);
}

#[test]
fn the_basic_keys_a_command_names_are_the_controls_it_reads() {
    // Confirm and cancel only: a visual novel's.
    let novel = scan(&[command(123, &[0, 0x31])]);
    assert!(novel.confirm && novel.cancel && !novel.sub && !novel.button_4);
    // Sub too.
    let rpg = scan(&[command(123, &[0, 0x71])]);
    assert!(rpg.confirm && rpg.cancel && rpg.sub && !rpg.button_4);
    // A command that reads the directions alone asks for no button.
    let walk = scan(&[command(123, &[0, 0x01])]);
    assert_eq!(walk, KeyRequirements::NONE);
    // A short command or another command is passed over.
    assert_eq!(scan(&[command(123, &[0])]), KeyRequirements::NONE);
    assert_eq!(scan(&[command(111, &[0, 0x71])]), KeyRequirements::NONE);
}

#[test]
fn a_pad_button_the_command_names_is_the_button_the_game_needs() {
    let pad = |code: i32| scan(&[command(123, &[0, 0x1200, code])]);
    assert!(pad(301).confirm && !pad(301).sub);
    assert!(pad(302).cancel);
    assert!(pad(303).sub);
    let fourth = pad(304);
    assert!(fourth.button_4 && !fourth.extended_buttons);
    for code in 305..=315 {
        assert!(pad(code).extended_buttons, "{code}");
        assert!(!pad(code).button_4, "{code}");
    }
    // Beyond the 15 buttons nothing is read; a code in a variable could be any.
    assert_eq!(pad(316), KeyRequirements::NONE);
    let unknown = pad(1_600_000);
    assert!(unknown.sub && unknown.button_4);
    // The pad read of any button names no button.
    assert_eq!(scan(&[command(123, &[0, 0x0200])]), KeyRequirements::NONE);
}

#[test]
fn the_keyboard_and_the_mouse_are_their_own_requirements() {
    // The bits 4 to 6 of a mouse read are its buttons, not confirm, cancel and sub.
    let mouse = scan(&[command(123, &[0, 0x0370])]);
    assert!(mouse.mouse && !mouse.confirm && !mouse.cancel && !mouse.sub);
    let keyboard = scan(&[command(123, &[0, 0x1100, 129])]);
    assert!(keyboard.keyboard && !keyboard.sub);
}

#[test]
fn the_commands_of_a_game_add_up() {
    let a = scan(&[command(123, &[0, 0x31])]);
    let b = scan(&[command(123, &[0, 0x1200, 304])]);
    let both = a.union(b);
    assert!(both.confirm && both.cancel && both.button_4 && !both.sub);
    assert_eq!(
        KeyRequirements::NONE.union(KeyRequirements::NONE),
        KeyRequirements::NONE
    );
}

#[test]
fn an_unscanned_game_is_assumed_to_need_the_three_basic_buttons() {
    let assumed = KeyRequirements::default();
    assert!(assumed.confirm && assumed.cancel && assumed.sub);
    assert!(!assumed.button_4 && !assumed.mouse);
}

#[test]
fn the_summary_lists_the_controls_in_words() {
    assert_eq!(
        KeyRequirements::NONE.summary(),
        "D-Pad \u{2022} Confirm \u{2022} Cancel"
    );
    let all = KeyRequirements {
        sub: true,
        button_4: true,
        mouse: true,
        ..KeyRequirements::NONE
    };
    assert_eq!(
        all.summary(),
        "D-Pad \u{2022} Confirm \u{2022} Cancel \u{2022} Sub \u{2022} Button 4 \u{2022} Mouse"
    );
}

/// A keyboard read of the one key `dik` (`100 + dik`).
fn keyboard_key(dik: u8) -> wolf_parsers::EventCommand {
    command(123, &[0, 0x1100, 100 + i32::from(dik)])
}

#[test]
fn the_named_keyboard_keys_a_game_reads_are_its_extra_keys() {
    // Left Ctrl, A, 1, Tab, PgDn and F1 are extra keys.
    for dik in [0x1D, 0x9D, 0x1E, 0x02, 0x0F, 0xD1, 0x3B] {
        let found = scan(&[keyboard_key(dik)]);
        assert!(found.keyboard && found.extra_keys.is_held(dik), "{dik:#x}");
    }
    // The keys the basic controls stand for are not.
    for dik in [
        0xC8, 0xD0, 0xCB, 0xCD, 0x2C, 0x2D, 0x2E, 0x1C, 0x39, 0x01, 0x0E, 0x2A, 0x36,
    ] {
        let found = scan(&[keyboard_key(dik)]);
        assert!(found.keyboard, "{dik:#x}");
        assert_eq!(found.extra_keys, KeyboardKeys::NONE, "{dik:#x}");
    }
    // A read of any key, or of a key held in a variable, names none.
    assert_eq!(
        scan(&[command(123, &[0, 0x0100])]).extra_keys,
        KeyboardKeys::NONE
    );
    assert_eq!(
        scan(&[command(123, &[0, 0x1100, 1_600_000])]).extra_keys,
        KeyboardKeys::NONE
    );
}

#[test]
fn the_named_pad_buttons_a_game_reads_are_its_pad_mask() {
    let pad = |code: i32| scan(&[command(123, &[0, 0x1200, code])]).pad_mask;
    for n in 1..=15u16 {
        assert_eq!(pad(300 + i32::from(n)), 1 << (n - 1), "button {n}");
    }
    // Past button 15, any button, and a button held in a variable set no bit.
    assert_eq!(pad(316), 0);
    assert_eq!(pad(320), 0);
    assert_eq!(pad(1_600_000), 0);
    assert_eq!(scan(&[command(123, &[0, 0x0200])]).pad_mask, 0);
}

#[test]
fn the_extra_keys_and_pad_buttons_add_up() {
    let a = scan(&[keyboard_key(0x1E), command(123, &[0, 0x1200, 305])]);
    let b = scan(&[keyboard_key(0x1D), command(123, &[0, 0x1200, 315])]);
    let both = a.union(b);
    assert!(both.extra_keys.is_held(0x1E) && both.extra_keys.is_held(0x1D));
    assert_eq!(both.pad_mask, (1 << 4) | (1 << 14));
}

#[test]
fn the_quick_keys_put_ctrl_and_sub_first_and_stop_at_six() {
    assert!(KeyRequirements::NONE.suggested_quick_keys().is_empty());
    // Right Ctrl alone still offers Ctrl, once.
    let commands = [
        keyboard_key(0x9D),
        keyboard_key(0x1D),
        command(123, &[0, 0x71]),
        keyboard_key(0x1F), // S
        keyboard_key(0x1E), // A
        command(123, &[0, 0x1200, 304]),
        command(123, &[0, 0x1200, 303]), // Sub: on the pad already
    ];
    assert_eq!(
        scan(&commands).suggested_quick_keys(),
        vec![
            QuickKey::Ctrl,
            QuickKey::Sub,
            QuickKey::Keyboard(0x1E),
            QuickKey::Keyboard(0x1F),
            QuickKey::PadButton(4),
        ]
    );
    // Many keys: at most six, the same six every time.
    let mut many: Vec<_> = (0x02..=0x0B).map(keyboard_key).collect();
    many.push(keyboard_key(0x1D));
    many.push(command(123, &[0, 0x1200, 310]));
    let found = scan(&many).suggested_quick_keys();
    assert_eq!(found.len(), MAX_QUICK_KEYS);
    assert_eq!(found.first(), Some(&QuickKey::Ctrl));
    assert_eq!(found.get(1), Some(&QuickKey::Keyboard(0x02)));
    assert_eq!(scan(&many).suggested_quick_keys(), found);
}

#[test]
fn a_quick_key_has_a_short_label_and_holds_its_key() {
    assert_eq!(QuickKey::Ctrl.label(), "CTRL");
    assert_eq!(QuickKey::Sub.label(), "SUB");
    assert_eq!(QuickKey::Keyboard(0x1E).label(), "A");
    assert_eq!(QuickKey::Keyboard(0x0F).label(), "Tab");
    assert_eq!(QuickKey::PadButton(4).label(), "P4");
    assert_eq!(QuickKey::PadButton(15).label(), "P15");

    let held = |key: QuickKey| {
        let mut input = InputSnapshot::default();
        key.hold(&mut input);
        input
    };
    assert!(held(QuickKey::Ctrl).keys.is_held(0x1D));
    let sub = held(QuickKey::Sub);
    assert!(sub.sub && sub.keys.is_held(0x2A));
    assert!(held(QuickKey::Keyboard(0x1E)).keys.is_held(0x1E));
    assert_eq!(held(QuickKey::PadButton(4)).pad_buttons, 1 << 3);
    assert_eq!(held(QuickKey::PadButton(15)).pad_buttons, 1 << 14);
    assert_eq!(held(QuickKey::PadButton(0)).pad_buttons, 0);
    assert_eq!(held(QuickKey::PadButton(16)).pad_buttons, 0);
}
