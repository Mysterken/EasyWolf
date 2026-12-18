//! The pictures and the screen: pictures (150), effects (290: picture, screen, map zoom and
//! character effects), the shake, the tone and flash, the transitions and the scroll.

use super::*;
use crate::screen_mask::CharacterMaskRequest;

/// A picture or screen command's step.
pub(super) fn step_pictures_and_effects(
    cx: &mut Cmd<'_>,
    event: &mut RunningEvent,
    world: &mut EventWorld,
) -> Step {
    let command = cx.command;
    match command.command_type {
        OPCODE_PREPARE_TRANSITION | OPCODE_EXECUTE_TRANSITION => {
            let screen = &mut world.screen_transition;
            let started = if command.command_type == OPCODE_PREPARE_TRANSITION {
                screen.prepare()
            } else {
                screen.execute(&world.transition)
            };
            if !started {
                // A transition is drawing: Game.exe returns 0,
                // and the command runs again next frame.
                if let Some(frame) = event.frames.last_mut() {
                    frame.pc = cx.at;
                }
                return Step::Yield(None);
            }
            // Started, the handler returns 1 and the event goes on
            // A 162 with "(Wait)" holds it at the next
            // command's check.
            Step::Ran(true)
        }
        OPCODE_SCROLL_SCREEN => {
            split_world!(world, cx => scope, screen_scroll);
            let applied = scroll_screen(command, &scope, screen_scroll);
            // The hold starts at the next command's checks.
            event.scroll_wait = applied == Some(true);
            // The commands after it in the same tick measure screen positions from the camera
            // the scroll gives now (an instant return is back on the hero at once).
            if applied.is_some()
                && let Some(camera) = world.screen_scroll.current_camera()
            {
                world.map_info.camera = camera;
                world.variables.camera = camera;
                world.pictures.set_camera(camera);
            }
            Step::Ran(applied.is_some())
        }
        OPCODE_EFFECT => Step::Ran(effect(cx, world)),
        _ => Step::Ran(screen_state(cx, world)),
    }
}

/// The picture, shake, tone and transition settings.
fn screen_state(cx: &Cmd<'_>, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(
        world, cx => scope,
        pictures, map_info, text_encoding, frame_step, metrics, screen_shake, screen_tone,
        transition,
    );
    match command.command_type {
        OPCODE_PICTURE => match picture_command(command, &scope, map_info.compat) {
            Some(picture) => {
                // A text picture takes system variable 11 as it is shown.
                pictures.set_text_typewriter(Typewriter {
                    speed: scope.vars.system_var(SYSTEM_PICTURE_TEXT_SPEED),
                    encoding: *text_encoding,
                    frame_step: (*frame_step).max(1),
                    open_delay: 0,
                });
                // A picture shown while system variable 123 is 1 is scaled nearest.
                pictures.set_next_picture_nearest(
                    scope.vars.system_var(SYSTEM_NEXT_PICTURE_NEAREST) != 0,
                );
                let metrics = metrics.get();
                if let Some(metrics) = metrics {
                    metrics.set_base_font_size(
                        u32::try_from(scope.vars.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0),
                    );
                }
                pictures.apply_measured_by(picture, metrics, (*frame_step).max(1));
                true
            }
            None => false,
        },
        OPCODE_SCREEN_SHAKE => match screen_shake_command(command, &scope) {
            Some(ShakeCommand::Start {
                horizontal,
                strength,
                speed,
                frames,
            }) => {
                screen_shake.start(horizontal, strength, speed, frames);
                true
            }
            Some(ShakeCommand::Stop) => {
                screen_shake.stop();
                true
            }
            None => false,
        },
        OPCODE_SCREEN_TONE => match screen_tone_command(command, &scope) {
            Some((flash, percent, frames)) => {
                if flash {
                    screen_tone.flash(percent, frames);
                } else {
                    screen_tone.change(percent, frames);
                }
                // Game.exe returns 1 on every path: the event
                // goes on in the same frame.
                true
            }
            None => false,
        },
        OPCODE_TRANSITION => match transition_command(command, &scope) {
            Some((kind, frames, wait)) => {
                // Game.exe stores the settings and returns 1.
                transition.set(kind, frames, wait);
                true
            }
            None => false,
        },
        _ => false,
    }
}

/// Command 290: a picture effect, a screen effect reset, the map zoom, another map effect
/// (accepted, nothing changes), or a character's effect or change.
fn effect(cx: &Cmd<'_>, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(
        world, cx => scope,
        pictures, frame_step, map_zoom, character_effects, character_changes, mask,
        character_masks,
    );
    if let Some(effect) = effect_command(command, &scope, (*frame_step).max(1)) {
        pictures.apply(effect);
        return true;
    }
    if let Some(screen) = screen_effect_command(command, &scope) {
        match screen {
            ScreenEffect::Reset => {
                pictures.reset_effects();
                pictures.reset_masks();
                mask.reset();
            }
            ScreenEffect::PictureMask { lo, hi, on } => pictures.set_mask_range(lo, hi, on),
            ScreenEffect::Mask(op) => mask.push(op),
            ScreenEffect::CharacterMask { lo, hi, on } => {
                let this_event = Some(cx.event_scope.event_id)
                    .filter(|&id| id != NO_MAP_EVENT)
                    .and_then(|id| i32::try_from(id).ok());
                character_masks.push(CharacterMaskRequest {
                    lo,
                    hi,
                    this_event,
                    on,
                });
            }
            ScreenEffect::MapMask(on) => mask.map_mask = on,
            ScreenEffect::Ignored => {}
        }
        return true;
    }
    if let Some([x, y, percent, frames]) = map_zoom_command(command, &scope) {
        map_zoom.change(x, y, percent, frames);
        return true;
    }
    if map_effect_ignored(command) {
        // Another map effect type: accepted, nothing changes.
        return true;
    }
    let Some(found) = character_effect_command(command, &scope, cx.event_scope) else {
        return false;
    };
    // A character that is not there takes nothing.
    match found {
        Some((target, CharacterCommand::Effect(effect))) => {
            character_effects.push(CharacterEffectRequest { target, effect });
        }
        Some((target, CharacterCommand::Change(change))) => {
            character_changes.push(CharacterChangeRequest { target, change });
        }
        Some((target, CharacterCommand::Attach(attach))) => {
            pictures.attachments_mut().apply(target, attach);
        }
        None => {}
    }
    true
}
