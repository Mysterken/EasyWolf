//! A choice a parallel event asks is drawn like the main event's. The v2 game's game-over screen is
//! a common event a parallel map event calls: its CONTINUE / BAD END prompt answers to the keys
//! (the parallel interpreter reads them) and played its cursor sound, but the window was drawn only
//! for the main event's prompt. Runs on the synthetic game, so no local game folder is needed.

use pretty_assertions::assert_ne;
use wolf_host::{AssetLoader, EngineHost};
use wolf_parsers::{CommonEvent, EventCommand, WolfString};

fn command(command_type: u32, int_args: &[i32], strings: &[&str]) -> EventCommand {
    EventCommand {
        command_type,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: strings.iter().map(|s| WolfString::new(*s)).collect(),
        route: None,
    }
}

/// A host whose game has one parallel common event that asks a choice, when `asking`.
fn game(asking: bool) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    if asking {
        let asker = CommonEvent {
            id: 1,
            // Parallel (2), and while the variable equals the value (2).
            condition_flags: 0x22,
            condition_variable: 2_000_009,
            condition_value: 0,
            arg_num_count: 0,
            arg_str_count: 0,
            name: WolfString::new("Asker"),
            commands: vec![
                command(102, &[0x32], &["CONTINUE", "BAD END"]),
                command(499, &[], &[]),
            ],
            description: WolfString::default(),
            memo: WolfString::default(),
            arg_names: Vec::new(),
            spec_modes: Vec::new(),
            manual_option_strings: Vec::new(),
            manual_option_values: Vec::new(),
            arg_num_default_values: vec![0, 1, 2, 3, 4],
            color: 0,
            cself_names: Vec::new(),
            return_var_name: WolfString::default(),
            return_value: None,
        };
        host.events.world.common_events = wolf_core::CommonEvents::new(&[asker]);
    }
    host
}

#[test]
fn a_parallel_events_choice_window_is_drawn() {
    let mut asking = game(true);
    let mut quiet = game(false);
    for _ in 0..40 {
        asking.step();
        quiet.step();
    }
    assert!(
        asking.events.interpreter.choices().is_none(),
        "not the main event's"
    );
    assert!(asking.events.shown_choices().is_some());
    asking.render();
    quiet.render();
    assert_ne!(
        asking.framebuffer.pixels, quiet.framebuffer.pixels,
        "the window was drawn"
    );
}
