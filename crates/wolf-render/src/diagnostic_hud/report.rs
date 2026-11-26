//! The extra sections of the bug report ([`DiagnosticHud::report_text`]): the era the game runs
//! in and the interpreters' call stacks, the pictures' render traits, the self variables of the
//! map and of the running common events, and the recent trace.

use std::fmt::Write as _;

use wolf_core::picture::BlendMode;
use wolf_core::variables::{COMMON_SELF_COUNT, COMMON_SELF_STRINGS, SELF_VARIABLE_COUNT};

use super::*;

/// System variable 8: the base font size.
const SYS_BASE_FONT_SIZE: i32 = 9_000_008;
/// The first self variable of the map event the scope names.
const SELF_VARIABLE_BASE: i32 = 1_100_000;

/// `## Compat & Call Stack`: the `Game.dat` facts, the era capabilities and every frame of the
/// main interpreter, then the parallel runs.
pub(super) fn compat_text(view: &HudView<'_>) -> String {
    let runner = view.runner;
    let mut text = String::new();
    if let Some(info) = view.system {
        let _ = writeln!(
            text,
            "adjusted_version={} game_exe_version={} footer_byte=0x{:02X}",
            info.adjusted_version, info.game_exe_version, info.footer_byte
        );
    } else {
        text.push_str("adjusted_version=- footer_byte=-\n");
    }
    let (width, height) = runner.world.variables.screen_size();
    let scope = EventScope {
        map_id: runner.map_id,
        event_id: 0,
    };
    let font = runner.world.variables.get_int(scope, SYS_BASE_FONT_SIZE);
    let _ = writeln!(text, "screen_size={width}x{height} Sys[8]={font}");
    let _ = writeln!(text, "CompatProfile: {:?}", runner.compat);
    text.push_str(&call_stack_text(runner));
    text
}

/// The main interpreter's frames, outermost first, then the parallel runs.
fn call_stack_text(runner: &EventRunner) -> String {
    let mut text = String::new();
    let stack = runner.interpreter.call_stack();
    let event = runner.interpreter.scope().map(|scope| scope.event_id);
    let _ = writeln!(text, "Main call stack ({} frames):", stack.len());
    for (depth, (common, ip)) in stack.iter().enumerate() {
        let owner = match (common, event) {
            (Some(id), _) => format!("CE {id}"),
            (None, Some(id)) => format!("MapEv {id}"),
            (None, None) => "MapEv".to_owned(),
        };
        let _ = writeln!(text, "  #{depth} {owner} ip={ip}");
    }
    let _ = writeln!(
        text,
        "Parallel CEs: {:?}\nParallel MapEvs: {:?}",
        runner.parallel.running_ids(),
        runner.parallel_events.running_ids()
    );
    text
}

/// `## Picture Details`: each shown picture's render traits.
pub(super) fn picture_details_text(view: &HudView<'_>) -> String {
    let mut text = String::new();
    for (id, picture) in shown_pictures(view) {
        let _ = write!(
            text,
            "P{id} z={} blend={} scroll_link={} nearest={} angle={} color={:?}",
            picture.z_order,
            blend_name(picture.blend),
            picture.link_to_scroll,
            picture.nearest_scaling,
            picture.look.angle,
            picture.look.color,
        );
        if let Some(corners) = picture.look.free_transform {
            let _ = write!(text, " free_transform={corners:?}");
        }
        if let Some(remaining) = picture.motion_remaining() {
            let _ = write!(text, " motion_left={remaining}");
        }
        let effects = effects_text(picture);
        if !effects.is_empty() {
            let _ = write!(text, " effects=[{effects}]");
        }
        text.push('\n');
    }
    text
}

fn blend_name(blend: BlendMode) -> &'static str {
    match blend {
        BlendMode::Normal => "normal",
        BlendMode::Add => "add",
        BlendMode::Subtract => "sub",
        BlendMode::Multiply => "mul",
    }
}

/// The command 290 effects that change how `picture` draws, comma separated.
fn effects_text(picture: &Picture) -> String {
    let effects = &picture.effects;
    let mut parts = Vec::new();
    if effects.offset() != (0, 0) {
        parts.push(format!("offset={:?}", effects.offset()));
    }
    if effects.tint() != [0; 3] {
        parts.push(format!("tint={:?}", effects.tint()));
    }
    if effects.is_blinking() {
        parts.push("blink".to_owned());
    }
    if let Some(pattern) = effects.pattern() {
        parts.push(format!("auto_pattern={pattern}"));
    }
    if effects.rel_zoom() != (100, 100) {
        parts.push(format!("rel_zoom={:?}", effects.rel_zoom()));
    }
    if effects.zoom_delta() != (0.0, 0.0) {
        parts.push(format!("auto_scale={:?}", effects.zoom_delta()));
    }
    if let Some(zoom) = effects.zoom() {
        parts.push(format!("zoom={}%", zoom.percent));
    }
    if effects.angle_delta() != 0 {
        parts.push(format!("angle+={}", effects.angle_delta()));
    }
    if effects.opacity_delta() != 0 {
        parts.push(format!("opacity+={}", effects.opacity_delta()));
    }
    parts.join(", ")
}

/// Every map event's self variables that are not 0, `Self[n]` of event `id`.
pub(super) fn map_self_text(runner: &EventRunner) -> String {
    let mut text = String::new();
    for event_id in runner.actors.iter().filter_map(|actor| actor.event_id) {
        let scope = EventScope {
            map_id: runner.map_id,
            event_id,
        };
        for slot in 0..SELF_VARIABLE_COUNT {
            let raw = SELF_VARIABLE_BASE.saturating_add(i32::try_from(slot).unwrap_or(0));
            let value = runner.world.variables.get_int(scope, raw);
            if value != 0 {
                let _ = writeln!(text, "Self[{slot}]={value} (map event {event_id})");
            }
        }
    }
    text
}

/// The common events the interpreters run now: the main call stack's, then the parallel ones,
/// each once.
fn active_common_events(runner: &EventRunner) -> Vec<u32> {
    let mut ids: Vec<u32> = Vec::new();
    let stacked = runner
        .interpreter
        .call_stack()
        .into_iter()
        .filter_map(|(common, _)| common);
    for id in stacked.chain(runner.parallel.running_ids()) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Every `C[n]` that is set, of every common event that runs now.
pub(super) fn common_self_text(runner: &EventRunner) -> String {
    common_selves_of(runner, &active_common_events(runner))
}

/// Every `C[n]` that is set, of the common events `ids`.
pub(super) fn common_selves_of(runner: &EventRunner, ids: &[u32]) -> String {
    let mut text = String::new();
    for &id in ids {
        let Some(cself) = runner.world.common_selves.get(id) else {
            continue;
        };
        for n in 0..COMMON_SELF_COUNT {
            if COMMON_SELF_STRINGS.contains(&n) {
                let value = cself.string(n);
                if !value.is_empty() {
                    let flat = value.replace('\n', "\\n");
                    let _ = writeln!(text, "C[{n}]=\"{flat}\" (common event {id})");
                }
            } else if cself.int(n) != 0 {
                let _ = writeln!(text, "C[{n}]={} (common event {id})", cself.int(n));
            }
        }
    }
    text
}
