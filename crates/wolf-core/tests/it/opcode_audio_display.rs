//! Sound, music, message and choice-window opcodes of the event interpreter.

use crate::common::*;
use pretty_assertions::assert_eq;
use std::cell::RefCell;
use std::rc::Rc;
use wolf_core::system_info::SYSTEM_STRING_FIRST_CHOICE;
use wolf_core::text_codes::encode_markers;
use wolf_core::{ChoiceStyle, InlineImage};
use wolf_core::{SpeechRequest, StringHost, StringServices};
use wolf_parsers::WolfString;

#[test]
fn messages_block_until_confirm() {
    let (mut interpreter, mut vars) = run(&[message("@3\nYuichi\n  Hi!"), message("Bye")]);
    assert_eq!(
        (interpreter.is_running(), interpreter.scope()),
        (true, Some(SCOPE))
    );
    assert_eq!(interpreter.message(), None, "nothing runs before resume");
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("Yuichi\n  Hi!"));
    for input in [NONE, CANCEL, DOWN] {
        assert_eq!(interpreter.resume(&input, &mut vars), None, "still waiting");
    }
    assert_eq!(interpreter.message(), Some("Yuichi\n  Hi!"));
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut vars),
        shown("Bye")
    );
    let done = interpreter.resume(&ControlInput::CONFIRM, &mut vars);
    assert_eq!(done, Some(InterpreterSignal::Completed));
    assert!(!interpreter.is_running());
}

#[test]
fn message_sounds_play_as_the_window_reaches_them() {
    // The window's frame plays a `\se` once its draw reaches it.
    let (mut interpreter, mut vars) = run(&[message("Hi\\se[SE/Bell.ogg]!")]);
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("Hi!"));
    assert!(interpreter.take_sounds().is_empty(), "nothing drawn yet");
    // Sys[10] boots at 1: the window's first frame only waits.
    assert!(!interpreter.answer_prompt(&NONE, &mut vars));
    assert!(interpreter.take_sounds().is_empty(), "still waiting");
    assert!(!interpreter.answer_prompt(&NONE, &mut vars));
    let sounds = interpreter.take_sounds();
    assert_eq!(
        sounds.iter().map(|s| s.file.as_str()).collect::<Vec<_>>(),
        ["SE/Bell.ogg"]
    );
    assert!(!interpreter.answer_prompt(&NONE, &mut vars));
    assert!(interpreter.take_sounds().is_empty(), "once");
}

#[test]
fn a_message_is_written_to_system_string_25() {
    let (mut interpreter, mut vars) = run(&[message("First"), message("Second")]);
    assert_eq!(vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT), "");
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("First"));
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        "First"
    );
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut vars),
        shown("Second")
    );
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        "Second"
    );
}

/// A game's own message window copies system string 25 into a text picture, so the text codes
/// of the message are still in it, compiled as Command 122 compiles a string.
#[test]
fn system_string_25_keeps_the_text_codes_of_the_message() {
    let raw = "@3\n\\f[14]\\E<C>Tips \\v[10]\\!";
    let (mut interpreter, mut vars) = run(&[message(raw)]);
    vars.variables.globals.insert(10, 7);
    let _signal = interpreter.resume(&NONE, &mut vars);
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        encode_markers("\\f[14]\\E<C>Tips 7\\!", |_, _| None)
    );
}

/// System strings 26 and 27, the message prefix and suffix.
const PREFIX: i32 = 9_900_026;
const SUFFIX: i32 = 9_900_027;

#[test]
fn the_message_prefix_and_suffix_wrap_the_text_after_the_face_line() {
    let (mut interpreter, mut vars) = run(&[message("@3\nHello"), message("Plain")]);
    assert!(vars.variables.set_string(PREFIX, "["));
    assert!(vars.variables.set_string(SUFFIX, "]"));
    assert_eq!(vars.variables.system_string(26), "[");
    assert_eq!(vars.variables.system_string(27), "]");
    // The face line still goes to system variable 0 and is gone from the text.
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("[Hello]"));
    assert_eq!(vars.variables.system_var(0), 3);
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        "[Hello]"
    );
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut vars),
        shown("[Plain]")
    );
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        "[Plain]"
    );
    // Emptied again, they add nothing.
    assert!(vars.variables.set_string(PREFIX, ""));
    assert!(vars.variables.set_string(SUFFIX, ""));
    let (mut interpreter, mut vars) = run(&[message("@3\nHello")]);
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("Hello"));
}

#[test]
fn the_message_prefix_is_not_taken_for_a_face_line() {
    // The face line is dropped before the wrap, so a prefix that makes the
    // text start with `@<number>` and a line break is shown as written and
    // leaves system variable 0 alone.
    let (mut interpreter, mut vars) = run(&[message("Hi")]);
    assert!(vars.variables.set_string(PREFIX, "@5\n"));
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("@5\nHi"));
    assert_eq!(vars.variables.system_var(0), 0);
}

#[test]
fn the_message_prefix_and_suffix_take_text_codes_and_values() {
    // They are wrapped before the text codes are compiled: a value code in
    // the suffix expands, and a code in the prefix applies to the body.
    let (mut interpreter, mut vars) = run(&[message("Hi")]);
    vars.variables.globals.insert(10, 42);
    assert!(vars.variables.set_string(PREFIX, "\\c[2]"));
    assert!(vars.variables.set_string(SUFFIX, " \\v[10]"));
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("Hi 42"));
}

#[test]
fn instant_display_in_the_prefix_shows_each_message_at_once() {
    let (mut interpreter, mut vars) = run(&[message("Hello there"), message("Next")]);
    assert!(vars.variables.set_string(PREFIX, "\\>"));
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("Hello there"));
    // The window waits one frame (Sys[10] boots at 1), its next frame shows it all,
    // and the message waits for a key.
    assert!(!interpreter.answer_prompt(&NONE, &mut vars));
    assert!(!interpreter.answer_prompt(&NONE, &mut vars));
    let window = interpreter.shown_message().expect("the window is open");
    assert!(window.is_complete());
    assert_eq!(window.reveal().chars, 11);
    assert!(
        !interpreter.answer_prompt(&NONE, &mut vars),
        "no key, no close"
    );
    assert!(interpreter.answer_prompt(&ControlInput::CONFIRM, &mut vars));
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("Next"));
}

#[test]
fn instant_display_and_a_caret_close_consecutive_messages_without_a_key() {
    let (mut interpreter, mut vars) = run(&[message("A"), message("B")]);
    assert!(vars.variables.set_string(PREFIX, "\\>"));
    assert!(vars.variables.set_string(SUFFIX, "\\^"));
    for text in ["A", "B"] {
        assert_eq!(interpreter.resume(&NONE, &mut vars), shown(text));
        assert!(
            vars.variables
                .system_string(SYSTEM_STRING_MESSAGE_TEXT)
                .contains(text),
            "system string 25 holds the wrapped text"
        );
        // One wait frame (Sys[10] boots at 1: a plain `\^` closes in 4 frames, 3 at 0), then
        // the first frame shows it all; the next closes it, with no input.
        assert!(!interpreter.answer_prompt(&NONE, &mut vars));
        assert!(!interpreter.answer_prompt(&NONE, &mut vars));
        assert!(interpreter.shown_message().is_some_and(|m| m.is_complete()));
        assert!(interpreter.answer_prompt(&NONE, &mut vars));
    }
    assert_eq!(
        interpreter.resume(&NONE, &mut vars),
        Some(InterpreterSignal::Completed)
    );
}

#[test]
fn messages_take_the_ruby_size_as_they_open() {
    // System variable 23 as the window opens,
    // negatives as 0; 0 until an event sets it.
    let ruby_size = |set: Option<i32>| {
        let (mut interpreter, mut vars) = run(&[message("\\r[a,b]")]);
        if let Some(value) = set {
            vars.variables.set_int(SCOPE, 9_000_023, value);
        }
        interpreter.resume(&NONE, &mut vars);
        past_opening(&mut interpreter);
        let size = interpreter.shown_message().map(|m| m.lines.ruby_size);
        vars.variables.set_int(SCOPE, 9_000_023, 40);
        assert_eq!(
            interpreter.shown_message().map(|m| m.lines.ruby_size),
            size,
            "kept while open"
        );
        size
    };
    assert_eq!(ruby_size(None), Some(0));
    assert_eq!(ruby_size(Some(12)), Some(12));
    assert_eq!(ruby_size(Some(-3)), Some(0));
}

#[test]
fn messages_substitute_variables() {
    // Sample Game "Edy": "...already at\nLevel \self[1]."
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 1_100_001, 12);
    vars.variables.set_int(SCOPE, 2_000_003, -5);
    vars.variables.set_string(3_000_000, "Wolfarl");
    let text = message("\\s[0] is at Level \\self[1]. V3=\\v[3], \\self[9]");
    assert_eq!(
        messages_with(&[text], vars),
        ["Wolfarl is at Level 12. V3=-5, 0"]
    );
}

#[test]
fn database_value_codes_take_one_two_or_three_parts() {
    // `\udb[A:B:C]` reads a cell; `[A:B]` is the name of row B of type A and `[A]` the name of
    // type A (Game.exe 3.691 value-code reader), the same for `\cdb` and `\sdb`.
    let named = |type_index: usize, row: usize, name: &str| {
        let mut database = test_database();
        database.types[type_index].data[row].name = WolfString::new(name);
        database
    };
    let vars = EventWorld {
        databases: wolf_core::database::Databases::new(
            Some(named(1, 1, "Herb")),
            Some(named(0, 1, "Gold")),
            Some(named(1, 0, "Sysrow")),
        ),
        ..EventWorld::default()
    };
    let text = message(
        "[\\udb[1:1:0]|\\udb[1:1]|\\udb[1]|\\cdb[0:1]|\\cdb[0]|\\sdb[1:0]|\\sdb[0]|\\udb[9:9]|\\udb[9]]",
    );
    assert_eq!(
        messages_with(&[text], vars),
        ["[Herb|Herb|Items|Gold|Owned Items|Sysrow|Owned Items|\\udb[9:9]|\\udb[9]]"]
    );
}

#[test]
fn a_face_prefix_is_stripped_and_written_to_system_variable_0() {
    // The v2 game: every line starts `@<face>\n`.
    let shown_with_face = |raw: &str| {
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 9_000_000, 7);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[message(raw)]);
        let texts = messages(&mut interpreter, &mut vars);
        (texts, vars.variables.get_int(SCOPE, 9_000_000))
    };
    assert_eq!(
        shown_with_face("@34\nHello"),
        (vec!["Hello".to_owned()], 34)
    );
    assert_eq!(shown_with_face("@0\r\nA\nB"), (vec!["A\nB".to_owned()], 0));
    assert_eq!(
        shown_with_face("@999999999\nx"),
        (vec!["x".to_owned()], 999_999_999)
    );
    // Game.exe reads the line with atoi and checks no digit: a sign, trailing text or no
    // number at all is still a face line.
    assert_eq!(shown_with_face("@-1\nHi"), (vec!["Hi".to_owned()], -1));
    assert_eq!(shown_with_face("@12 \nHi"), (vec!["Hi".to_owned()], 12));
    for raw in ["@\nHi", "@x\nHi"] {
        assert_eq!(shown_with_face(raw), (vec!["Hi".to_owned()], 0), "{raw:?}");
    }
    // Not a prefix (over 9 bytes, or not the first line): left in the text, system variable 0
    // untouched.
    for raw in ["@1234567890\nHi", "Hi\n@5\n"] {
        assert_eq!(shown_with_face(raw), (vec![raw.to_owned()], 7), "{raw:?}");
    }
}

#[test]
fn keyboard_input_waits_for_the_host_and_appends_or_cancels() {
    // SampleMapA event 7 line 38: `[S0, 0x1003, 30]`, then a message.
    let input = command(122, &[3_000_000, 0x1003, 30]);
    let then = message("done");
    let (mut interpreter, mut world) = run(&[input.clone(), then.clone()]);
    world.variables.set_string(3_000_000, "old");
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(
        world.text_input.request(),
        Some(&TextInputRequest {
            max_chars: 30,
            initial: None,
            cancellable: true,
        })
    );
    assert_eq!(world.variables.string(0), "", "`=` stores the empty source");
    // Unanswered: the event waits.
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    world
        .text_input
        .answer(TextInputAnswer::Entered("Taro\u{1}".to_owned()));
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::ShowMessage("done".to_owned())),
        "the event goes on in the same turn"
    );
    assert_eq!(world.variables.string(0), "Taro");
    assert_eq!(world.text_input.request(), None);
    // `+=` with the initial text shown (0x2000), cancelled: the text
    // before stays.
    let append = command(122, &[3_000_000, 0x2103, 8]);
    let (mut interpreter, mut world) = run(&[append]);
    world.variables.set_string(3_000_000, "Hero");
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let request = world.text_input.request().cloned();
    assert_eq!(
        request.map(|r| (r.initial, r.cancellable)),
        Some((Some("Hero".to_owned()), false))
    );
    world.text_input.answer(TextInputAnswer::Cancelled);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.string(0), "Hero");
}

#[test]
fn command_125_simulated_enter_submits_the_open_keyboard_input() {
    let (mut interpreter, mut world) =
        run(&[command(122, &[3_000_000, 0x1003, 30]), message("done")]);
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    world.text_input.set_typed("Taro");
    world.click_move = Some(5);
    // Not Enter, or not the key-press form: the input stays open.
    for args in [[0x1000_0000, 127], [0, 128], [0x2000_0000, 128]] {
        assert_eq!(skipped_running(&mut world, &[command(125, &args)]), []);
        assert_eq!(interpreter.resume(&NONE, &mut world), None);
        assert!(world.text_input.request().is_some(), "{args:?}");
    }
    assert_eq!(world.click_move, Some(0), "the 0 form still sets the flags");
    world.click_move = Some(5);
    assert_eq!(
        skipped_running(&mut world, &[command(125, &[0x1000_0000, 128])]),
        []
    );
    assert_eq!(world.click_move, Some(5), "the key press keeps the flags");
    assert!(world.text_input.request().is_some(), "answered next frame");
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::ShowMessage("done".to_owned()))
    );
    assert_eq!(world.variables.string(0), "Taro");
    assert_eq!(world.text_input.request(), None);
    assert!(!world.simulated_enter);
    // With no input open the press is dropped, not kept for a later one.
    assert_eq!(
        skipped_running(&mut world, &[command(125, &[0x1000_0000, 128])]),
        []
    );
    assert!(!world.simulated_enter);
}

#[test]
fn speech_without_a_voice_leaves_its_text() {
    // SampleMapA event 23 (Voice Synth Witch): no speech host, so the
    // command's text stays in the variable, and nothing is skipped.
    let text = "<<MS_VOICE_PLAY/SPEED=1/VOL=100/VOICE=Microsoft Zira Desktop - English (United States)>>Hi there!";
    let speak = EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[3_000_000, 0x40200, 0])
    };
    let (mut interpreter, mut world) = run(&[speak]);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert_eq!(world.variables.string(0), text);
    assert!(interpreter.take_unsupported().is_empty());
}

/// A host that records the volume it is asked to speak at.
#[derive(Default)]
struct SpokenVolumes(RefCell<Vec<(Option<i32>, bool)>>);

impl StringHost for SpokenVolumes {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.0.borrow_mut().push((request.volume, request.absolute));
        true
    }
}

#[test]
fn speech_follows_the_se_master_variable_unless_abs() {
    let speak = |dest: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0x40200, 0])
    };
    let (mut interpreter, mut world) = run(&[
        // System variable 102, the SE master volume, to 40.
        command(121, &[9_000_102, 40, 0, 0]),
        speak(3_000_000, "<<MS_VOICE_PLAY/VOL=80>>Hi"),
        speak(3_000_001, "<<MS_VOICE_PLAY/VOL=80/ABS>>Hi"),
    ]);
    let host = Rc::new(SpokenVolumes::default());
    world.strings = StringServices::new(host.clone());
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert_eq!(*host.0.borrow(), [(Some(32), false), (Some(80), true)]);
    assert_eq!(world.variables.string(0), "1");
}

/// Sample Game "Innkeeper": a message, then two choices; cancel acts as
/// the second ("Do nothing", header `0x32`).
fn innkeeper() -> Vec<EventCommand> {
    vec![
        message("Welcome!"),
        choices(0x32, &["Full recovery", "Do nothing"]),
        command(401, &[2]),
        at(1, message("A full recovery it is!")),
        command(401, &[3]),
        at(1, command(0, &[])),
        command(499, &[]),
        message("Bye"),
    ]
}

#[test]
fn choices_open_with_the_message_before_them() {
    // the 101 sets the 102 after it up at once.
    let (mut interpreter, mut vars) = run(&innkeeper());
    let signal = interpreter.resume(&NONE, &mut vars);
    finish_typing(&mut interpreter, &mut vars);
    past_opening(&mut interpreter);
    assert_eq!(
        signal,
        Some(InterpreterSignal::ShowChoices {
            choices: vec!["Full recovery".to_owned(), "Do nothing".to_owned()],
            cancel: ChoiceCancel::AsChoice(1),
        })
    );
    assert_eq!(
        interpreter.message(),
        Some("Welcome!"),
        "shown with the choices"
    );
    assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
    assert_eq!(interpreter.resume(&NONE, &mut vars), None);
    // The cursor wraps both ways.
    interpreter.resume(&UP, &mut vars);
    assert_eq!(interpreter.choices().map(|p| p.cursor), Some(1));
    interpreter.resume(&DOWN, &mut vars);
    assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
    let picked = interpreter.resume(&ControlInput::CONFIRM, &mut vars);
    assert_eq!(picked, shown("A full recovery it is!"));
    assert!(interpreter.choices().is_none());
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut vars),
        shown("Bye")
    );
}

/// The updates a choice window that just opened reads no input on.
fn past_opening(interpreter: &mut EventInterpreter) {
    for _ in 0..5 {
        interpreter.advance_choice_window();
    }
}

/// Runs the typewriter of the message above an open choice window to
/// its end, as the runner's ticks do.
fn finish_typing(interpreter: &mut EventInterpreter, world: &mut EventWorld) {
    for _ in 0..100 {
        if interpreter
            .shown_message()
            .is_none_or(wolf_core::message::ShownMessage::is_complete)
        {
            return;
        }
        interpreter.answer_prompt(&NONE, world);
    }
    panic!("the message does not finish typing");
}

#[test]
fn the_choice_window_reads_no_keys_until_the_message_is_all_shown() {
    let (mut interpreter, mut world) = run(&innkeeper());
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    // "Welcome!" shows 4 characters a frame.
    assert!(!interpreter.answer_prompt(&four(Direction::Down), &mut world));
    assert_eq!(cursor(&interpreter), Some(0), "still typing");
    assert!(interpreter.choices().is_some());
    finish_typing(&mut interpreter, &mut world);
    assert!(!interpreter.answer_prompt(&four(Direction::Down), &mut world));
    assert_eq!(cursor(&interpreter), Some(1), "typed out");
    assert!(interpreter.answer_prompt(&ControlInput::CONFIRM, &mut world));
    assert!(interpreter.choices().is_none());
    assert_eq!(interpreter.message(), None, "the answer closes it");
}

#[test]
fn cancel_follows_the_prompt_rule() {
    // 0x32: cancel = the second choice.
    let (mut interpreter, mut vars) = run(&innkeeper());
    interpreter.resume(&NONE, &mut vars);
    finish_typing(&mut interpreter, &mut vars);
    past_opening(&mut interpreter);
    assert_eq!(interpreter.resume(&CANCEL, &mut vars), shown("Bye"));

    // 0x02: cancel runs the 421 case (Sample Game "Yuichi").
    let branch = [
        choices(0x02, &["Give Tasty Bread", "Some other time"]),
        command(401, &[2]),
        at(1, message("Yaaay!")),
        command(401, &[3]),
        command(421, &[0]),
        at(1, message("cancelled")),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&branch);
    assert!(matches!(
        interpreter.resume(&NONE, &mut vars),
        Some(InterpreterSignal::ShowChoices {
            cancel: ChoiceCancel::Branch,
            ..
        })
    ));
    past_opening(&mut interpreter);
    assert_eq!(interpreter.resume(&CANCEL, &mut vars), shown("cancelled"));

    // 0x13: cancel is ignored (Sample Game title menu).
    let menu = [
        choices(0x13, &["<C>Start", "<C>Continue", "<C>Quit"]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&menu);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let options = interpreter.choices().map(|p| p.options.clone());
    assert_eq!(
        options,
        Some(vec![
            "<C>Start".into(),
            "<C>Continue".into(),
            "<C>Quit".into()
        ])
    );
    assert_eq!(interpreter.resume(&CANCEL, &mut vars), None);
    assert!(interpreter.choices().is_some());
}

/// `four` as the 4-dir wait code with key repeat, nothing pressed.
fn four(direction: Direction) -> ControlInput {
    ControlInput {
        wait: WaitCodes {
            four: Some(direction),
            ..WaitCodes::NONE
        },
        ..NONE
    }
}

/// A choice over `options` opened with system variable 7 at `initial`:
/// the cursor it opens on, and the variable afterwards.
fn open_choice(initial: i32, options: &[&str]) -> (Option<usize>, i32) {
    let header = i32::try_from(options.len()).unwrap();
    let (mut interpreter, mut world) = run(&[choices(header, options)]);
    world.variables.system.insert(7, initial);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let cursor = interpreter.choices().map(|prompt| prompt.cursor);
    (cursor, world.variables.system_var(7))
}

#[test]
fn system_variable_7_is_a_one_shot_initial_cursor() {
    // the cursor takes it and the slot goes back to 0.
    let three = ["NEW GAME", "CONTINUE", "GALLERY"];
    assert_eq!(open_choice(0, &three), (Some(0), 0));
    assert_eq!(open_choice(1, &three), (Some(1), 0));
    assert_eq!(open_choice(2, &three), (Some(2), 0));
    // Past the last option it sits on the last one, below 0 on the first.
    assert_eq!(open_choice(99, &three), (Some(2), 0));
    assert_eq!(open_choice(-5, &three), (Some(0), 0));
}

#[test]
fn the_initial_cursor_skips_empty_choices_and_wraps() {
    // Blank choices are disabled options: the cursor moves on to the next
    // enabled one, wrapping, and counts only the shown choices.
    let gap = ["", "Two", "", "Four"];
    assert_eq!(open_choice(0, &gap).0, Some(0), "0 -> Two");
    assert_eq!(open_choice(1, &gap).0, Some(0));
    assert_eq!(open_choice(2, &gap).0, Some(1), "2 -> Four");
    assert_eq!(open_choice(3, &gap).0, Some(1));
    let trailing = ["One", "Two", ""];
    assert_eq!(open_choice(2, &trailing).0, Some(0), "2 wraps to One");
}

#[test]
fn the_initial_cursor_is_consumed_even_without_a_shown_choice() {
    assert_eq!(open_choice(1, &["", ""]), (None, 0));
}

#[test]
fn the_next_choice_opens_on_the_first_row_again() {
    let (mut interpreter, mut world) = run(&[
        choices(2, &["One", "Two"]),
        command(401, &[1]),
        command(499, &[]),
        choices(2, &["One", "Two"]),
    ]);
    world.variables.system.insert(7, 1);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert_eq!(cursor(&interpreter), Some(1));
    // Confirming goes on into the second choice.
    interpreter.resume(&ControlInput::CONFIRM, &mut world);
    assert_eq!(cursor(&interpreter), Some(0));
}

/// The innkeeper's prompt open, with SE list rows 0 / 1 for system
/// variables `confirm`, `cursor` and `cancel` (17 / 18 / 19).
fn innkeeper_prompt(sounds: [(u32, i32); 3]) -> (EventInterpreter, EventWorld) {
    let (mut interpreter, mut world) = run(&innkeeper());
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    for (n, row) in sounds {
        world.variables.system.insert(n, row);
    }
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    finish_typing(&mut interpreter, &mut world);
    assert!(interpreter.choices().is_some());
    (interpreter, world)
}

fn cursor(interpreter: &EventInterpreter) -> Option<usize> {
    interpreter.choices().map(|p| p.cursor)
}

fn sound_files(interpreter: &mut EventInterpreter) -> Vec<String> {
    interpreter
        .take_sounds()
        .into_iter()
        .map(|s| s.file)
        .collect()
}

#[test]
fn choice_cursors_follow_the_repeating_4_dir_code() {
    // The cursor reads the repeating 4-dir code, which the
    // key repeat sets on the frames a held key repeats, not the raw
    // presses.
    let (mut interpreter, mut world) = run(&innkeeper());
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    finish_typing(&mut interpreter, &mut world);
    let repeated_down = four(Direction::Down);
    assert_eq!(interpreter.resume(&repeated_down, &mut world), None);
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(!interpreter.answer_prompt(&repeated_down, &mut world));
    assert_eq!(cursor(&interpreter), Some(0), "wraps");
    assert!(!interpreter.answer_prompt(&four(Direction::Up), &mut world));
    assert_eq!(cursor(&interpreter), Some(1), "wraps back");
    // A press the code does not read moves nothing; left and right
    // neither.
    let raw_only = ControlInput {
        wait: WaitCodes::NONE,
        ..DOWN
    };
    assert!(!interpreter.answer_prompt(&raw_only, &mut world));
    assert!(!interpreter.answer_prompt(&four(Direction::Left), &mut world));
    assert_eq!(cursor(&interpreter), Some(1));
}

#[test]
fn choice_cursors_keep_off_the_keys_command_126_disables() {
    // the "Key
    // Input" table gates up, down, confirm and cancel.
    let (mut interpreter, mut world) = run(&innkeeper());
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    finish_typing(&mut interpreter, &mut world);
    world.key_permissions.key_input.up = false;
    world.key_permissions.key_input.confirm = false;
    world.key_permissions.key_input.cancel = false;
    assert_eq!(interpreter.resume(&UP, &mut world), None);
    assert!(!interpreter.answer_prompt(&four(Direction::Up), &mut world));
    assert_eq!(cursor(&interpreter), Some(0), "up is disabled");
    assert!(!interpreter.answer_prompt(&four(Direction::Down), &mut world));
    assert_eq!(cursor(&interpreter), Some(1), "down is not");
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert!(!interpreter.answer_prompt(&CANCEL, &mut world));
    world.key_permissions.key_input.down = false;
    assert!(!interpreter.answer_prompt(&four(Direction::Down), &mut world));
    assert_eq!(cursor(&interpreter), Some(1));
    // Below version 3.63 the
    // window lets every key through.
    world.choice_ignores_key_input = true;
    assert!(!interpreter.answer_prompt(&four(Direction::Up), &mut world));
    assert_eq!(cursor(&interpreter), Some(0));
    assert!(interpreter.answer_prompt(&ControlInput::CONFIRM, &mut world));
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        shown("A full recovery it is!")
    );
}

#[test]
fn choices_play_the_sounds_of_system_variables_17_to_19() {
    // 18 on each move, 17 on confirm,
    // 19 on cancel: SE list rows, centered
    // on channel -1.
    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    assert!(!interpreter.answer_prompt(&four(Direction::Down), &mut world));
    let sounds = interpreter.take_sounds();
    assert_eq!(
        sounds,
        [SoundEffect {
            channel: -1,
            ..SoundEffect::from_percents("SystemFile/SE_Cursor.ogg".into(), 50, 120, 0.0)
        }]
    );
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut world),
        shown("Bye"),
        "\"Do nothing\" picked"
    );
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);

    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    assert!(interpreter.answer_prompt(&CANCEL, &mut world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);

    // A single choice still plays 18 when the cursor stays on it.
    let single = [choices(0x01, &["Only"]), command(499, &[])];
    let (mut interpreter, mut world) = run(&single);
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    world.variables.system.insert(18, 1);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert!(!interpreter.answer_prompt(&four(Direction::Up), &mut world));
    assert_eq!(cursor(&interpreter), Some(0));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);
}

#[test]
fn choices_play_nothing_for_negative_or_missing_rows() {
    // 17..=19 start at -1, and a negative row
    // plays nothing; nor does a row the list lacks.
    let (mut interpreter, mut world) = innkeeper_prompt([(17, -1), (18, -5), (19, 9)]);
    assert_eq!(world.variables.system_var(17), -1);
    assert!(!interpreter.answer_prompt(&four(Direction::Down), &mut world));
    assert!(interpreter.answer_prompt(&CANCEL, &mut world));
    assert!(interpreter.take_sounds().is_empty());
    let unset = VariableStore::default();
    assert_eq!([17, 18, 19].map(|n| unset.system_var(n)), [-1; 3]);
}

#[test]
fn choices_move_before_confirm_and_cancel_wins_the_same_frame() {
    // up / down first, then confirm on the new
    // cursor, then cancel, which overrides a confirm of the same frame.
    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 0)]);
    let down_and_confirm = ControlInput {
        wait: four(Direction::Down).wait,
        ..ControlInput::CONFIRM
    };
    assert!(interpreter.answer_prompt(&down_and_confirm, &mut world));
    assert_eq!(
        sound_files(&mut interpreter),
        ["SystemFile/SE_Cursor.ogg", "SystemFile/SE_Enter.ogg"]
    );
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("Bye"));

    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    let both = ControlInput::press(InputSnapshot {
        action: true,
        cancel: true,
        ..InputSnapshot::NONE
    });
    assert!(interpreter.answer_prompt(&both, &mut world));
    assert_eq!(
        sound_files(&mut interpreter),
        ["SystemFile/SE_Enter.ogg", "SystemFile/SE_Cursor.ogg"]
    );
    // The cancel picks the second choice, "Do nothing".
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("Bye"));
}

/// Two rows 22 pixels apart, 16 tall: row 0 holds `y` 48..=68 at
/// `x = 140`, row 1 holds 70..=90.
fn two_rows() -> wolf_core::choice_hit::ChoiceHitLayout {
    use wolf_core::choice_hit::{ChoiceHitForm, ChoiceHitLayout, ChoiceHitRow};
    ChoiceHitLayout {
        form: ChoiceHitForm::Modern,
        x: 100,
        y: 50,
        width: 80,
        window_left: 90,
        window_width: 100,
        rows: (0..2)
            .map(|option| ChoiceHitRow {
                option,
                offset: 22 * i32::try_from(option).unwrap(),
                height: 16,
            })
            .collect(),
    }
}

const ROW_0: (i32, i32) = (140, 58);
const ROW_1: (i32, i32) = (140, 80);
const OFF_ROWS: (i32, i32) = (10, 10);

/// The innkeeper's prompt with the mouse allowed or not, the rows laid
/// out, and the confirm sound `SE_Enter`, the cursor and cancel
/// sounds `SE_Cursor`.
fn mouse_prompt(allow: i32) -> (EventInterpreter, EventWorld) {
    let (interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, allow);
    world.choice_hit = Some(two_rows());
    (interpreter, world)
}

#[test]
fn the_windows_ignore_the_mouse_while_system_variable_73_is_0() {
    let (mut interpreter, mut world) = mouse_prompt(0);
    assert_eq!(world.variables.system_var(73), 0, "the boot value");
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(0), "no hover");
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, true, false), &mut world));
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, true), &mut world));
    assert_eq!(cursor(&interpreter), Some(0));
    assert!(interpreter.take_sounds().is_empty());
}

#[test]
fn hovering_a_row_moves_the_cursor_without_a_sound() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(interpreter.take_sounds().is_empty(), "a hover is silent");
    // Past every row the cursor stays where it was.
    assert!(!interpreter.answer_prompt(&pointer(OFF_ROWS.0, OFF_ROWS.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(!interpreter.answer_prompt(&pointer(ROW_0.0, ROW_0.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(0));
}

#[test]
fn a_left_click_answers_the_hovered_row_with_the_confirm_sound() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, true, false), &mut world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("Bye"));

    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(&pointer(ROW_0.0, ROW_0.1, true, false), &mut world));
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        shown("A full recovery it is!")
    );
}

#[test]
fn a_click_past_every_row_answers_the_current_row() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(&pointer(OFF_ROWS.0, OFF_ROWS.1, true, false), &mut world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        shown("A full recovery it is!"),
        "the cursor was on the first row"
    );
}

#[test]
fn a_right_click_takes_the_cancel_case_with_the_cancel_sound() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(&pointer(ROW_0.0, ROW_0.1, false, true), &mut world));
    // The hover moved the cursor, silently; the sound is 19's.
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);
    // The innkeeper's cancel picks "Do nothing".
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("Bye"));
}

#[test]
fn a_right_click_does_nothing_without_a_cancel_case() {
    let prompt = [choices(0x12, &["One", "Two"]), command(499, &[])];
    let (mut interpreter, mut world) = run(&prompt);
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    world.variables.system.insert(19, 1);
    world.variables.system.insert(73, 1);
    world.choice_hit = Some(two_rows());
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, true), &mut world));
    assert!(interpreter.take_sounds().is_empty());
    assert_eq!(cursor(&interpreter), Some(1), "the hover still moved it");
}

#[test]
fn a_row_without_height_is_never_hovered() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    if let Some(layout) = &mut world.choice_hit {
        layout.rows[1].height = 0;
    }
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(0));
}

#[test]
fn without_a_layout_the_mouse_cannot_hover() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    world.choice_hit = None;
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(0));
}

#[test]
fn the_mouse_permission_gates_the_clicks_from_version_363() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    world.key_permissions.key_input.mouse = false;
    // Hovering is not a click.
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, false), &mut world));
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, true, false), &mut world));
    assert!(!interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, true), &mut world));
    assert!(interpreter.take_sounds().is_empty());
    // Below version 363 the table is not read.
    world.choice_ignores_key_input = true;
    assert!(interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, true, false), &mut world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
    // And with the permission on, 363 answers.
    let (mut interpreter, mut world) = mouse_prompt(1);
    world.choice_ignores_key_input = false;
    assert!(interpreter.answer_prompt(&pointer(ROW_1.0, ROW_1.1, false, true), &mut world));
}

#[test]
fn a_left_click_releases_a_bang_hold_and_closes_a_shown_message() {
    let (mut interpreter, mut world) = run(&[message("Wait\\!for it")]);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    for _ in 0..40 {
        interpreter.answer_prompt(&NONE, &mut world);
    }
    let held = |interpreter: &EventInterpreter| {
        interpreter
            .shown_message()
            .is_some_and(|m| m.awaits_confirm())
    };
    assert!(held(&interpreter), "the `\\!` holds the text");
    // Variable 73 at 0: the click is not read.
    assert!(!interpreter.answer_prompt(&pointer(3, 4, true, false), &mut world));
    assert!(held(&interpreter));
    world.variables.system.insert(73, 1);
    // The right click is not read by the message window; the left click
    // needs no hit test.
    assert!(!interpreter.answer_prompt(&pointer(3, 4, false, true), &mut world));
    assert!(held(&interpreter));
    assert!(!interpreter.answer_prompt(&pointer(3, 4, true, false), &mut world));
    assert!(!held(&interpreter), "released");
    finish_typing(&mut interpreter, &mut world);
    assert!(!interpreter.answer_prompt(&pointer(3, 4, false, true), &mut world));
    world.variables.system.insert(73, 0);
    assert!(!interpreter.answer_prompt(&pointer(3, 4, true, false), &mut world));
    world.variables.system.insert(73, 1);
    assert!(interpreter.answer_prompt(&pointer(3, 4, true, false), &mut world));
    assert_eq!(interpreter.shown_message(), None, "closed");
}

#[test]
fn a_click_releases_a_bang_hold_above_the_choices() {
    let commands = [
        message("Pick\\!one of the two choices below, please"),
        choices(0x12, &["One", "Two"]),
    ];
    let (mut interpreter, mut world) = run(&commands);
    world.variables.system.insert(73, 1);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    for _ in 0..40 {
        interpreter.answer_prompt(&NONE, &mut world);
    }
    assert!(interpreter.shown_message().unwrap().awaits_confirm());
    assert!(!interpreter.answer_prompt(&pointer(3, 4, true, false), &mut world));
    assert!(!interpreter.shown_message().unwrap().awaits_confirm());
    assert!(interpreter.choices().is_some(), "the click did not answer");
}

#[test]
fn choices_keep_their_alignment_tags() {
    // The Title menu's "<C>Start" rows: the window places a row
    // by its tag, so the choice keeps it, a `<L>` too since it ends a `<C>` run. A tag over
    // blank text is still blank.
    let prompt = [
        choices(0x04, &["<C>Start", "<R>Quit", "<L>Load", "<C>"]),
        command(401, &[2]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let options = interpreter.choices().map(|p| p.options.clone());
    assert_eq!(
        options,
        Some(vec![
            "<C>Start".to_owned(),
            "<R>Quit".to_owned(),
            "<L>Load".to_owned()
        ])
    );
}

#[test]
fn an_image_only_option_is_shown_and_is_not_empty() {
    // The ring-command games: options are only `\img[..]` codes, which the window draws.
    let prompt = [
        choices(0x02, &["\\img[BTG\\YES.png]", "\\img[BTG\\NO.png]"]),
        command(401, &[1]),
        command(401, &[2]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let shown = interpreter.choices().expect("the window opened");
    assert_eq!(shown.options.len(), 2, "both image options are rows");
}

#[test]
fn a_choice_window_stores_its_option_texts_in_system_strings_40_to_49() {
    // Codes are kept (`\img[..]`), values are expanded, a hidden (blank) option keeps its
    // index, and the next window clears what the last one left.
    let prompt = [
        choices(0x03, &["\\img[A.png]", "", "\\c[2]Go"]),
        command(401, &[1]),
        command(401, &[3]),
        command(499, &[]),
        choices(0x01, &["Only"]),
        command(401, &[1]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    assert_eq!(vars.variables.system_string(SYSTEM_STRING_FIRST_CHOICE), "");
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let text = |vars: &EventWorld, n: u32| {
        vars.variables
            .system_string(SYSTEM_STRING_FIRST_CHOICE + n)
            .to_owned()
    };
    assert_eq!(text(&vars, 0), "\\img[A.png]");
    assert_eq!(text(&vars, 1), "");
    assert_eq!(text(&vars, 2), "\\c[2]Go");
    // Answer the first window; the second clears 40..49 and writes its own.
    interpreter.resume(&ControlInput::CONFIRM, &mut vars);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    assert_eq!(text(&vars, 0), "Only");
    assert_eq!(text(&vars, 2), "", "cleared by the next window");
}

#[test]
fn choices_that_are_all_blank_still_skip_the_window() {
    let prompt = [
        choices(0x02, &["", ""]),
        command(401, &[1]),
        command(401, &[2]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    assert!(interpreter.choices().is_none());
}

#[test]
fn choices_keep_their_color_codes_beside_the_plain_text() {
    // The v2.0 game's title: the third row is `\c[\self[6]]GALLERY`, self variable 6 set from the
    // gallery flag. The text shown is the plain word; the color is kept for the window, from
    // the character the code stands before.
    let prompt = [
        choices(
            0x03,
            &["<C>Start", "\\c[2]<C>Load", "\\c[\\self[6]]GALLERY"],
        ),
        command(401, &[2]),
        command(401, &[3]),
        command(401, &[4]),
        command(499, &[]),
    ];
    let open = |flag: i32| {
        let (mut interpreter, mut vars) = run(&prompt);
        vars.variables.set_int(SCOPE, 1_100_006, flag);
        interpreter.resume(&NONE, &mut vars);
        past_opening(&mut interpreter);
        interpreter.choices().cloned().unwrap()
    };
    for flag in [0, 5] {
        let shown = open(flag);
        assert_eq!(shown.options, ["<C>Start", "<C>Load", "GALLERY"]);
        assert_eq!(shown.colors[0], []);
        assert_eq!(shown.colors[1], [ChoiceColor { from: 0, row: 2 }]);
        assert_eq!(shown.colors[2], [ChoiceColor { from: 0, row: flag }]);
    }
}

#[test]
fn choices_keep_an_explicit_left_tag_that_ends_a_centered_run() {
    // The rows are one text in the data's window, so a `<C>` holds for the rows after it
    // until a `<L>`; only that tag is kept on its option.
    let prompt = [
        choices(0x03, &["<C>Start", "<L>Load", "Quit"]),
        command(401, &[2]),
        command(401, &[3]),
        command(401, &[4]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let shown = interpreter.choices().unwrap();
    assert_eq!(shown.options, ["<C>Start", "<L>Load", "Quit"]);
}

#[test]
fn choice_prompt_preserves_font_slot_and_size_runs() {
    // The title of a game that draws "Start" in sub-font 2 at size 40: the codes at one place
    // are one run, and a later one starts a run of its own.
    let prompt = [
        choices(0x02, &["<C>\\f[40]\\font[2]Start", "a\\f[30]b\\font[1]c"]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let shown = interpreter.choices().unwrap();
    assert_eq!(shown.options, ["<C>Start", "abc"]);
    assert_eq!(
        shown.styles[0],
        [ChoiceStyle {
            from: 0,
            font: Some(2),
            size: Some(40)
        }]
    );
    // The second row opens in the first one's font and size.
    assert_eq!(
        shown.styles[1],
        [
            ChoiceStyle {
                from: 0,
                font: Some(2),
                size: Some(40)
            },
            ChoiceStyle {
                from: 1,
                font: None,
                size: Some(30)
            },
            ChoiceStyle {
                from: 2,
                font: Some(1),
                size: None
            }
        ]
    );
}

#[test]
fn a_choices_font_and_size_hold_for_the_rows_after_it() {
    // A difficulty menu names its font and size on the first option only.
    let prompt = [
        choices(0x03, &["\\f[24]\\font[3]Easy", "Normal", "\\f[12]Hard"]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let shown = interpreter.choices().unwrap();
    let style = |size| {
        [ChoiceStyle {
            from: 0,
            font: Some(3),
            size: Some(size),
        }]
    };
    assert_eq!(shown.styles[1], style(24));
    assert_eq!(shown.styles[2], style(12));
}

#[test]
fn a_color_code_in_the_middle_of_a_choice_starts_at_the_next_character() {
    let prompt = [choices(0x01, &["ab\\c[3]cd\\c[0]e"]), command(499, &[])];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let shown = interpreter.choices().unwrap();
    assert_eq!(shown.options, ["abcde"]);
    assert_eq!(
        shown.colors[0],
        [
            ChoiceColor { from: 2, row: 3 },
            ChoiceColor { from: 4, row: 0 }
        ]
    );
}

#[test]
fn a_choice_keeps_its_icons_and_images_beside_the_plain_text() {
    // Town menus end a row with a marker made of an inline image (`\s[5]` holding
    // `\img[..]`): the shown text is the word alone, the image stands after its last character.
    let prompt = [
        choices(0x03, &["Home\\img[Marker.png]", "\\i[3]Shop", "Plain"]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let shown = interpreter.choices().unwrap();
    assert_eq!(shown.options, ["Home", "Shop", "Plain"]);
    assert_eq!(
        shown.images[0],
        [ChoiceImage {
            at: 4,
            image: InlineImage::File("Marker.png".to_owned()),
        }]
    );
    assert_eq!(
        shown.images[1],
        [ChoiceImage {
            at: 0,
            image: InlineImage::Icon(3),
        }]
    );
    assert_eq!(shown.images[2], []);
}

#[test]
fn a_choice_is_resolved_when_it_opens_not_when_a_variable_changes() {
    // As the message window's text: the choice command keeps its text as written, the prompt
    // its values as they were when it opened.
    let prompt = [choices(0x01, &["\\c[\\self[6]]x"]), command(499, &[])];
    let (mut interpreter, mut vars) = run(&prompt);
    vars.variables.set_int(SCOPE, 1_100_006, 4);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    vars.variables.set_int(SCOPE, 1_100_006, 9);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    assert_eq!(
        interpreter.choices().unwrap().colors[0],
        [ChoiceColor { from: 0, row: 4 }]
    );
}

#[test]
fn blank_choices_are_hidden() {
    // Sample Game "Cook (Bakery)": choice 0 is "\s[0]", blank once learned.
    let prompt = [
        choices(0x02, &["\\s[0]", "I'll have it to go"]),
        command(401, &[2]),
        at(1, message("eat here")),
        command(401, &[3]),
        at(1, message("to go")),
        command(421, &[0]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    let options = interpreter.choices().map(|p| p.options.clone());
    assert_eq!(options, Some(vec!["I'll have it to go".to_owned()]));
    // The one shown keeps its own case.
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut vars),
        shown("to go")
    );

    let mut vars = EventWorld::default();
    vars.variables.set_string(3_000_000, "Eat here");
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &prompt);
    interpreter.resume(&NONE, &mut vars);
    past_opening(&mut interpreter);
    assert_eq!(interpreter.choices().map(|p| p.options.len()), Some(2));
    assert_eq!(
        interpreter.resume(&ControlInput::CONFIRM, &mut vars),
        shown("eat here")
    );

    // All blank: the prompt is skipped.
    let empty = [
        choices(0x01, &[""]),
        command(401, &[2]),
        at(1, message("x")),
        command(499, &[]),
    ];
    assert_eq!(
        messages_with(&empty, EventWorld::default()),
        Vec::<String>::new()
    );
}

#[test]
fn sounds_are_decoded_and_queued_for_the_host() {
    let sound = |args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, args)
    };
    let commands = [
        // Sample Game "Yuichi": a file at 100 % / 100 %.
        sound(&[0x0200_0020, 0, 0, 0, 100, 100], "SE/System_Get2_wolf.ogg"),
        // "Explosion sound": 60 % volume, 70 % pitch.
        sound(
            &[0x0200_0020, 0, 0, 0, 60, 70, 0],
            "SE/Effect_Bomb1_panop.ogg",
        ),
        // SE list row 1 (50 % / 120 %) in header bits 8..24, pan from
        // Self 0 as "Panning Parrot" does (its row is 0).
        sound(&[0x120, 0, 0, 0, 0, 0, 0, 1_100_000], ""),
        // Source 1: the row from `int_args[2]` (`V[0]` = 1).
        sound(&[0x0100_0020, 9, 2_000_000, 0], ""),
        // An empty file name, a BGM command and a stop are not sounds.
        sound(&[0x0200_0020, 0, 0, 0, 100, 100], ""),
        sound(&[0x0200_0000, 10, 0, 0, 100, 100, 0], "BGM/x.mid"),
        sound(&[0x00ff_ff00, 10, 0, 0], ""),
        // An SE list row that does not exist.
        sound(&[0x920, 0, 0, 0, 0, 0, 0, 0], ""),
    ];
    let (mut interpreter, mut world) = run(&commands);
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    world.variables.set_int(SCOPE, 1_100_000, -255);
    world.variables.set_int(SCOPE, 2_000_000, 1);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let gain = |percent| wolf_core::audio::volume_gain(percent, 2.0);
    let effect = |file: &str, volume, pitch, pan, delay| SoundEffect {
        file: file.to_owned(),
        volume,
        pitch,
        pan,
        delay,
        channel: 0,
    };
    assert_eq!(
        interpreter.take_sounds(),
        [
            effect("SE/System_Get2_wolf.ogg", 1.0, 1.0, 0.0, 0),
            effect("SE/Effect_Bomb1_panop.ogg", gain(60), 0.7, 0.0, 0),
            effect("SystemFile/SE_Cursor.ogg", gain(50), 1.2, -1.0, 0),
            // `int_args[1]` is a sound effect's delay.
            effect("SystemFile/SE_Cursor.ogg", gain(50), 1.2, 0.0, 9),
        ]
    );
    assert!(interpreter.take_sounds().is_empty());
}

#[test]
fn bgm_commands_play_rows_and_files_and_stop() {
    let music = |int_args: &[i32], file: &str| {
        let mut world = EventWorld::default();
        world.databases.system = Some(wolf_core::test_support::test_system_database().into());
        world.variables.set_int(SCOPE, 2_000_000, 0);
        world.variables.set_int(SCOPE, 2_000_001, 80);
        world
            .variables
            .set_string(3_000_000, "BGM/Dungeon02_Koya.mid");
        let command = EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, int_args)
        };
        let world = run_to_end(&[command], world);
        let file33 = world.variables.system_string(33).to_owned();
        let change = world.audio_requests.into_iter().find_map(|r| match r {
            AudioRequest::Bgm(change) => Some(change),
            _ => None,
        });
        (change, world.playing_bgm, file33)
    };
    let play = |file: &str, volume, pitch, fade| {
        Some(BgmChange::Play {
            file: file.to_owned(),
            volume,
            pitch,
            fade,
            start: 0,
            loop_start: 0,
            pan: 0,
        })
    };
    // Source 0: row 1 in header bits 8..24 (SampleMapA event 13).
    assert_eq!(
        music(&[0x100, 10, 0, 0], ""),
        (
            play("BGM/Battle.ogg", 110, 90, 10),
            Some(1),
            "BGM/Battle.ogg".into()
        )
    );
    // Source 1: the row from `int_args[2]` (CE 188 line 31, `V[0]` = 0).
    assert_eq!(
        music(&[0x0100_0000, 0, 2_000_000, 0], ""),
        (
            play("BGM/Town.ogg", 80, 100, 0),
            Some(0),
            "BGM/Town.ogg".into()
        )
    );
    // Source 2: a file by name (CE 188 line 238), not a list row.
    assert_eq!(
        music(&[0x0200_0000, 0, 0, 0, 2_000_001, 100, 0], "\\s[0]"),
        (
            play("BGM/Dungeon02_Koya.mid", 80, 100, 0),
            None,
            "BGM/Dungeon02_Koya.mid".into()
        )
    );
    // Row 0xFFFF is -1: stop.
    assert_eq!(
        music(&[0x00FF_FF00, 10, 0, 0], ""),
        (Some(BgmChange::Stop { fade: 10 }), None, String::new())
    );
    // A row the list does not have is skipped; BGS is not a BGM.
    assert_eq!(music(&[0x900, 0, 0, 0], "").0, None);
    assert_eq!(music(&[0x110, 0, 0, 0], "").0, None);
}

#[test]
fn sound_files_are_substituted_and_clamped() {
    // A common event playing its string argument (C[5]) as the file, as
    // the Sample Game passes `\cself[9]`.
    let play = EventCommand {
        str_args: vec![WolfString::new("\\cself[5]")],
        ..command(140, &[0x0200_0020, 0, 0, 0, 300, 20, 0, 999])
    };
    let mut caller = command(300, &[0, 0x1010, 0]);
    caller.str_args = vec![WolfString::new("Play"), WolfString::new("SE/Hit.ogg")];
    let events = vec![test_common_event(1, "Play", 0, 1, None, vec![play])];
    let (mut interpreter, mut world) = run(&[caller]);
    world.common_events = wolf_core::common_event::CommonEvents::new(&events);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let sounds = interpreter.take_sounds();
    assert_eq!(sounds.len(), 1);
    assert_eq!(sounds[0].file, "SE/Hit.ogg");
    // 300 % volume caps at 2.0 (then the volume curve), 20 % pitch at 0.5,
    // pan 999 at 1.0.
    assert_eq!(
        (sounds[0].volume, sounds[0].pitch, sounds[0].pan),
        (2.0_f32.sqrt(), 0.5, 1.0)
    );
}

#[test]
fn info_reads_the_playing_bgm_number() {
    // CE 188 line 10 keeps the BGM playing before the battle.
    let read = |playing_bgm| {
        let world = EventWorld {
            playing_bgm,
            ..EventWorld::default()
        };
        let world = run_to_end(&[command(124, &[2_000_000, 0x3000, 1])], world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    assert_eq!(read(Some(12)), 12);
    assert_eq!(read(None), -1);
}

/// Command 124 mode 3 `field` run in `world`.
fn read_system_info(field: i32, world: EventWorld) -> i32 {
    let world = run_to_end(&[command(124, &[2_000_000, 0x3000, field])], world);
    world.variables.get_int(SCOPE, 2_000_000)
}

#[test]
fn info_reads_the_map_zoom() {
    let read = |field, zoom: wolf_core::screen::MapZoom| {
        read_system_info(
            field,
            EventWorld {
                map_zoom: zoom,
                ..EventWorld::default()
            },
        )
    };
    let default = wolf_core::screen::MapZoom::default();
    assert_eq!([31, 32, 33].map(|field| read(field, default)), [100, 0, 0]);
    // Center (160, 120) at 200 %.
    let zoomed =
        wolf_core::screen::MapZoom::from_raw_words([0, 0, 0, 0, 200, 200, 0, 0, 160, 120, 200]);
    assert_eq!(
        [31, 32, 33].map(|field| read(field, zoomed)),
        [200, 160, 120]
    );
}

#[test]
fn info_reads_the_music_lengths_and_the_bgs_row() {
    let world = || EventWorld {
        databases: wolf_core::Databases {
            system: Some(
                wolf_core::test_support::test_system_database_with_bgs(
                    &[],
                    &[("BGS/Rain.ogg", 100, 100)],
                )
                .into(),
            ),
            ..Default::default()
        },
        ..EventWorld::default()
    };
    // Nothing plays.
    assert_eq!(
        [2, 5, 6].map(|field| read_system_info(field, world())),
        [-1, -1, -1]
    );
    // BGS row 0 on channel 0 (kind 1, source 0).
    let bgs = run_to_end(&[command(140, &[0x010])], world());
    assert_eq!(read_system_info(2, bgs.clone()), 0);
    assert!(read_system_info(6, bgs.clone()) > 0);
    assert_eq!(read_system_info(5, bgs), -1);
    // A BGS by file name has no row but still reads as playing.
    let named = EventCommand {
        str_args: vec![WolfString::new("BGS/Wind.ogg")],
        ..command(140, &[0x0200_0010])
    };
    let bgs = run_to_end(&[named], world());
    assert_eq!(read_system_info(2, bgs.clone()), -1);
    assert!(read_system_info(6, bgs) > 0);
    // BGM by file name: field 1 is -1, field 5 positive.
    let named = EventCommand {
        str_args: vec![WolfString::new("BGM/Town.ogg")],
        ..command(140, &[0x0200_0000])
    };
    let bgm = run_to_end(&[named], world());
    assert_eq!(read_system_info(1, bgm.clone()), -1);
    assert!(read_system_info(5, bgm.clone()) > 0);
    assert_eq!(read_system_info(6, bgm), -1);
    // A BGS stop on channel 0 reads -1 again.
    let stopped = run_to_end(
        &[command(140, &[0x010]), command(140, &[0x00FF_FF10])],
        world(),
    );
    assert_eq!(
        [2, 6].map(|field| read_system_info(field, stopped.clone())),
        [-1, -1]
    );
}

#[test]
fn command_125_keeps_the_click_move_flags() {
    let mut world = EventWorld::default();
    assert_eq!(world.click_move, None);
    assert_eq!(skipped_running(&mut world, &[command(125, &[1])]), []);
    assert_eq!(world.click_move, Some(1));
    assert_eq!(skipped_running(&mut world, &[command(125, &[0])]), []);
    assert_eq!(world.click_move, Some(0));
}

#[test]
fn sound_command_forms_of_the_trace() {
    // BGS on channel `int_args[8]`, SE delay `[1]` / channel
    // `[6]` / pan `[7]`, stops by row -1, settings byte 39, actions
    // 1..3 doing nothing the engine models.
    let sound = |args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, args)
    };
    let commands = [
        // BGS file on channel 3, fade 20, start 500 ms, pan -255.
        sound(
            &[0x0200_0010, 20, 0, 500, 70, 0, 0, -255, 3],
            "BGS/rain.ogg",
        ),
        // BGS row 0xFFFF on channel -1: stop every channel over 5.
        sound(&[0x00FF_FF10, 5, 0, 0, 0, 0, 0, 0, -1], ""),
        // SE file, delay `C`-like 4 frames, channel 2, pan 255; volume
        // 0 under settings byte 39.
        sound(
            &[0x0200_0020, 4, 0, 0, 0, 0, 2, 255],
            "SE/Effect_Healing1_panop.ogg",
        ),
        // SE row -1 by `int_args[2]`: stop channel 2 after 1 frame.
        sound(&[0x0100_0020, 1, -1, 0, 0, 0, 2], ""),
        // Preload, free, unload: nothing to do, not skipped.
        sound(&[0x0200_0021, 0, 0, 0, 100, 100], "SE/a.ogg"),
        sound(&[0x0100_0022, 0, -1, 0], ""),
        sound(&[0x0000_0003, 0, 0, 0], ""),
        // A BGM row below -1 changes nothing.
        sound(&[0x0100_0000, 0, -5, 0], ""),
    ];
    let (mut interpreter, mut world) = run(&commands);
    world.zero_volume_is_full = true;
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert_eq!(
        world.audio_requests,
        [
            AudioRequest::Bgs {
                channel: 3,
                change: BgmChange::Play {
                    file: "BGS/rain.ogg".into(),
                    volume: 70,
                    pitch: 100,
                    fade: 20,
                    start: 500,
                    loop_start: 0,
                    pan: -255,
                },
            },
            AudioRequest::Bgs {
                channel: -1,
                change: BgmChange::Stop { fade: 5 },
            },
            AudioRequest::StopSounds {
                channel: 2,
                delay: 1
            },
        ]
    );
    assert_eq!(
        interpreter.take_sounds(),
        [SoundEffect {
            delay: 4,
            channel: 2,
            ..SoundEffect::from_percents("SE/Effect_Healing1_panop.ogg".into(), 100, 100, 1.0)
        }]
    );
    assert!(interpreter.take_unsupported().is_empty());
    // Without byte 39 a volume of 0 stays 0; pitch 0 reads 100 anyway.
    let (mut interpreter, mut world) = run(&[sound(&[0x0200_0020, 0, 0, 0, 0, 0], "SE/a.ogg")]);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let quiet = interpreter.take_sounds();
    assert_eq!((quiet[0].volume, quiet[0].pitch), (0.0, 1.0));
}

#[test]
fn sound_files_with_lines_override_volume_and_pitch() {
    // Game.exe splits the file string, as the menu common
    // events' `\cself[9]` files from the system database are.
    let se = |file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, &[0x0200_0020, 0, 0, 0, 90, 110])
    };
    let (mut interpreter, mut world) = run(&[
        se("SystemFile/SE_MenuOpen.ogg"),
        se("SystemFile/SE_MenuOpen.ogg\r\n80\r\n108"),
        se("SystemFile/SE_MenuOpen.ogg\r\n0"),
    ]);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let file = "SystemFile/SE_MenuOpen.ogg";
    assert_eq!(
        interpreter.take_sounds(),
        [
            SoundEffect::from_percents(file.into(), 90, 110, 0.0),
            SoundEffect::from_percents(file.into(), 80, 108, 0.0),
            // Line 1 alone: volume 0 as written (no 0 → 100 rule),
            // the command's pitch.
            SoundEffect::from_percents(file.into(), 0, 110, 0.0),
        ]
    );
    assert!(interpreter.take_unsupported().is_empty());
    // A refused string registers as -1: row -1 stops (SE channel
    // `int_args[6]`, music over the fade `int_args[1]`).
    let refused = |header: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, &[header, 4, 0, 0, 100, 100, 2])
    };
    let (mut interpreter, mut world) =
        run(&[refused(0x0200_0020, "x\r\n80"), refused(0x0200_0000, "")]);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    assert!(interpreter.take_sounds().is_empty());
    assert!(interpreter.take_unsupported().is_empty());
    assert_eq!(
        world.audio_requests,
        [
            AudioRequest::StopSounds {
                channel: 2,
                delay: 4
            },
            AudioRequest::Bgm(BgmChange::Stop { fade: 4 }),
        ]
    );
    // Music too: the loop start line is kept for the player, and
    // `int_args[6]` is the loop start when the string has no such line.
    let bgm = EventCommand {
        str_args: vec![WolfString::new("BGM/a.mid\r\n60\r\n120\r\n3")],
        ..command(140, &[0x0200_0000, 0, 0, 0, 100, 100, 0])
    };
    let plain = EventCommand {
        str_args: vec![WolfString::new("BGM/b.ogg")],
        ..command(140, &[0x0200_0000, 0, 0, 0, 100, 100, 2500])
    };
    let (mut interpreter, mut world) = run(&[bgm, plain]);
    interpreter.resume(&NONE, &mut world);
    past_opening(&mut interpreter);
    let play = |file: &str, volume, pitch, loop_start| {
        AudioRequest::Bgm(BgmChange::Play {
            file: file.into(),
            volume,
            pitch,
            fade: 0,
            start: 0,
            loop_start,
            pan: 0,
        })
    };
    assert_eq!(
        world.audio_requests,
        [
            play("BGM/a.mid", 60, 120, 3),
            play("BGM/b.ogg", 100, 100, 2500)
        ]
    );
}

/// System variables 95 / 96 ("Playing BGM Volume / Tempo/Pitch (%)").
fn bgm_levels(world: &EventWorld) -> (i32, i32) {
    (
        world.variables.get_int(SCOPE, 9_000_095),
        world.variables.get_int(SCOPE, 9_000_096),
    )
}

#[test]
fn bgm_commands_set_the_playing_volume_and_pitch() {
    // 140 records the music it starts in system variables 95
    // and 96.
    let bgm = |int_args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, int_args)
    };
    let mut world = EventWorld::default();
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    assert_eq!(bgm_levels(&world), (100, 100), "before any music");
    // List row 1 "BGM/Battle.ogg" (110 %, 90 %).
    let mut world = run_to_end(&[bgm(&[0x100, 0, 0, 0], "")], world);
    assert_eq!(bgm_levels(&world), (110, 90));
    // The row playing again changes neither.
    world.variables.set_int(SCOPE, 9_000_095, 50);
    let world = run_to_end(&[bgm(&[0x100, 0, 0, 0], "")], world);
    assert_eq!(bgm_levels(&world), (50, 90));
    // A file at 80 % volume, 120 % pitch.
    let file = |volume, pitch| bgm(&[0x0200_0000, 0, 0, 0, volume, pitch, 0], "BGM/x.ogg");
    let world = run_to_end(&[file(80, 120)], world);
    assert_eq!(bgm_levels(&world), (80, 120));
    // The same file is changed in place: the levels as given, a
    // volume of 0 too (the pitch of 0 reads 100 before).
    let world = run_to_end(&[file(0, 0)], world);
    assert_eq!(bgm_levels(&world), (0, 100));
    // A stop changes neither.
    let world = run_to_end(&[bgm(&[0x00FF_FF00, 0, 0, 0], "")], world);
    assert_eq!(bgm_levels(&world), (0, 100));
    // New music at volume 0 reads 100 (settings byte 39 or not).
    let world = run_to_end(
        &[bgm(&[0x0200_0000, 0, 0, 0, 0, 70, 0], "BGM/y.ogg")],
        world,
    );
    assert_eq!(bgm_levels(&world), (100, 70));
    // Events may write both (variables 95 and 96).
    let mut world = world;
    assert!(world.variables.set_int(SCOPE, 9_000_096, 150));
    assert_eq!(bgm_levels(&world), (100, 150));
}

#[test]
fn map_music_sets_the_playing_volume_and_pitch() {
    // Game.exe's map load: the music as 140 starts it,
    // then 95 once more to the map's volume.
    let mut world = EventWorld::default();
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    // Map 1: BGM list row 1 (110 %, 90 %).
    let battle = world.start_map_bgm(1).unwrap();
    assert_eq!(
        (battle.file.as_str(), battle.volume),
        ("BGM/Battle.ogg", wolf_core::audio::volume_gain(110, 4.0))
    );
    assert_eq!(bgm_levels(&world), (110, 90));
    assert_eq!(world.playing_bgm, Some(1));
    assert_eq!(world.variables.system_string(33), "BGM/Battle.ogg");
    // Back on a map with the row playing: 95 is the row's volume again,
    // 96 stays.
    world.variables.set_int(SCOPE, 9_000_095, 40);
    world.variables.set_int(SCOPE, 9_000_096, 70);
    assert!(world.start_map_bgm(1).is_some());
    assert_eq!(bgm_levels(&world), (110, 70));
    // Map 0: a file by name, "BGM/Field01_Juno.mid" at 100 % / 100 %.
    assert!(world.start_map_bgm(0).is_some());
    assert_eq!(bgm_levels(&world), (100, 100));
    assert_eq!(world.playing_bgm, None);
    // Map 2 names no music (-1): nothing changes.
    world.variables.set_int(SCOPE, 9_000_095, 30);
    assert_eq!(world.start_map_bgm(2), None);
    assert_eq!(bgm_levels(&world), (30, 100));
    assert_eq!(world.variables.system_string(33), "BGM/Field01_Juno.mid");
}

#[test]
fn battle_end_restores_the_music_at_its_volume() {
    // CE 188 "X◆Battle Process": lines 12 / 13 keep system variables 95
    // / 96 in C99 / C98 and line 11 the file (system string 33) in C9;
    // line 238 plays the file back with them. Reading 0 there muted the
    // music after every battle.
    let restore = EventCommand {
        str_args: vec![WolfString::new("\\cself[9]")],
        ..command(140, &[0x0200_0000, 0, 0, 0, 1_600_099, 1_600_098, 0])
    };
    let battle = test_common_event(
        188,
        "X◆Battle Process",
        0,
        0,
        None,
        vec![
            command(124, &[1_600_025, 0x3000, 1]),
            command(122, &[1_600_009, 1, 9_900_033]),
            command(121, &[1_600_099, 9_000_095, 0, 0]),
            command(121, &[1_600_098, 9_000_096, 0, 0]),
            // The battle's music: list row 0, "BGM/Town.ogg" (80 %).
            command(140, &[0x0100_0000, 0, 0, 0]),
            restore,
        ],
    );
    for (map_id, file, volume, pitch) in [
        (0, "BGM/Field01_Juno.mid", 100, 100),
        (1, "BGM/Battle.ogg", 110, 90),
    ] {
        let events = CommonEvents::new(std::slice::from_ref(&battle));
        let mut world = EventWorld {
            common_events: events.clone(),
            ..EventWorld::default()
        };
        world.databases.system = Some(wolf_core::test_support::test_system_database().into());
        world.start_map_bgm(map_id).unwrap();
        let mut interpreter = EventInterpreter::new();
        interpreter.start_common(SCOPE, events.get(188).unwrap());
        assert_eq!(
            interpreter.resume(&NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        let music: Vec<_> = world
            .audio_requests
            .iter()
            .filter_map(|request| match request {
                AudioRequest::Bgm(BgmChange::Play {
                    file,
                    volume,
                    pitch,
                    ..
                }) => Some((file.as_str(), *volume, *pitch)),
                _ => None,
            })
            .collect();
        assert_eq!(
            music,
            [("BGM/Town.ogg", 80, 100), (file, volume, pitch)],
            "map {map_id}"
        );
        assert_eq!(bgm_levels(&world), (volume, pitch));
        assert!(interpreter.take_unsupported().is_empty());
    }
}

#[test]
fn force_close_message_ends_the_open_message() {
    let (mut interpreter, mut world) =
        run(&[message("Hello"), command(OPCODE_FORCE_CLOSE_MESSAGE, &[0])]);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("Hello"));
    world
        .variables
        .system
        .insert(wolf_core::system_info::SYSTEM_MESSAGE_SHOWING, 1);
    // A parallel event's 105 reaches this interpreter through the world.
    let mut other = EventInterpreter::parallel();
    other.start(SCOPE, &[command(OPCODE_FORCE_CLOSE_MESSAGE, &[0])]);
    assert_eq!(
        other.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert!(std::mem::take(&mut world.close_message_request));
    // The command only asks; the showing flag is the window's to clear.
    assert_eq!(world.variables.system_var(12), 1);
    assert!(interpreter.force_close_message());
    // The window closes in its own update, and the event goes on without a confirm.
    assert!((0..60).any(|_| interpreter.answer_prompt(&NONE, &mut world)));
    assert_eq!(interpreter.message(), None);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert!(!interpreter.force_close_message(), "no message to close");
}

#[test]
fn force_close_choice_is_dispatched_and_the_event_goes_on() {
    let commands = [
        command(OPCODE_FORCE_CLOSE_CHOICE, &[0]),
        command(121, &[2_000_001, 5, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 1), 5);
}
