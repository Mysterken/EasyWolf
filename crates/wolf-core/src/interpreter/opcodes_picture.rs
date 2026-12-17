//! Picture commands (150) and picture, character and shake effects (290).

use super::*;
use crate::camera_axes::CameraAxes;
use crate::character_effect::CLEAR_OVERLAYS;

/// Most extra variables one 121 range covers.
pub(super) const MAX_VARIABLE_RANGE: i32 = 100_000;
/// Command 150 header bits.
pub(super) const PICTURE_RELATIVE: i32 = 0x0001_0000;
pub(super) const PICTURE_RANGE: i32 = 0x0100_0000;
pub(super) const PICTURE_LINK_TO_SCROLL: i32 = 0x0200_0000;
pub(super) const PICTURE_FREE_TRANSFORM: i32 = 0x0400_0000;
/// Header bits 20..24 of a show or move: the zoom mode.
pub(super) const ZOOM_SEPARATE: i32 = 3;
pub(super) const ZOOM_SAME: i32 = 4;
/// `int_args[12]` bit 24: keep the picture's color.
pub(super) const COLOR_SAME: i32 = 0x0100_0000;
/// `int_args[12]` bit 25: explicit colors in `int_args[15..18]`.
pub(super) const COLORS_GIVEN: i32 = 0x0200_0000;
/// Command 290 on pictures, resolved in `scope`: `None` for the forms not
/// decoded. Confirmed in Game.exe (handler, per-picture setter).
///
/// `[header, duration, first ID, last ID, p1, p2, p3, delay]`, the delay
/// optional; every value resolves
/// as a reference. Header bits 0..4 pick the target (`0` picture; `1`
/// character, `2` map, `3` mask are not decoded), bits 4..12 the effect
/// type in the editor's order:
///
/// - `0` flash and `1` adjust color: `p1..p3` red, green, blue
///   (`-200..=200`, kept as [`PictureEffect::channel`]);
/// - `2` shift position to `(p1, p2)` (final values);
/// - `3` shake by `(p1, p2)` pixels for `p3` half swings, `duration` frames
///   per half swing;
/// - `5` blink A and `6` blink B: color `p1..p3` every `duration` frames;
/// - `7` auto scale: the zoom swells by up to `(p1, p2)` percent points and
///   back over `2 * duration` frames, resting `p3` frames each cycle; counts
///   one per frame, not by the frame step. The marker of CE 40: `[112, 10,
///   1600090, 1600090, 12, 12, 2]`;
/// - `8` auto switch pattern (One), `9` (Loop) and `10` (Round Trip):
///   from pattern `p1` to `p2`, one step every
///   `duration` frames (`p3` unused). The UTF-8 3.x game map 151 event 0: `[128, 2,
///   -1510, -1510, 1, 4, 0]`, `[144, 5, -1520, -1520, 1, 4, 0]`;
/// - `11` relative position `(p1, p2)`, `12` relative zoom `(p1, p2)` percent,
///   `13` relative angle `p1` (tenths of a degree) and `14` relative opacity
///   `p1` (`p2` and `p3` unused): each eases to its value over `duration`
///   frames. The UTF-8 3.x game's CE 400 `[224, 0, 1600002, 1600002, 255, 0, 0]`
///   is kind 14;
/// - `25` resets every effect on the picture;
/// - `21..=24` and `26` add an image filter to the file pictures of the range
///   ([`PictureFilter`]): `21` HSB relative and `22` HSB absolute `(p1, p2,
///   p3)`, `23` Gaussian blur of strength `p1`, `24` invert, `26` level from
///   `p1..p2` to `p3..duration` (the duration argument is the fourth
///   parameter); `27` empties the filter stack. Filters apply at once
///   (after the delay);
/// - `15` copies and `16` moves the picture `p1` onto the range
///   ([`PictureEffect::IdCopy`]), `17` is accepted without being modelled
///   ([`PictureEffect::Extended`]);
/// - `18` sets a video picture's speed (`p1` percent; 0 or less pauses it), `19`
///   seeks it to `p1` milliseconds and `20` sets its volume to `p1` percent
///   ([`PictureEffect::VideoSpeed`], [`PictureEffect::VideoSeek`],
///   [`PictureEffect::VideoVolume`]);
/// - `28` change Z-order to `p1` (Sample Game
///   `SampleMapA` event 20: `[448, 0, 10, 10, 1, 0, 0]`).
///
/// Types above 28 are not decoded.
/// Game.exe's setter divides a duration of 2 or more by its
/// frame skip divisor (1 at full speed) before any type reads it, so every
/// effect here gets the divided duration.
pub(super) fn effect_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    frame_step: u32,
) -> Option<PictureCommand> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != 0 {
        return None;
    }
    let value = |index: usize| args.get(index).map(|&raw| scope.get_int(raw));
    let ticks = |index: usize| value(index).map_or(0, |n| u32::try_from(n).unwrap_or(0));
    let (first, last) = (value(2)?, value(3)?);
    let (p1, p2, p3) = (value(4)?, value(5)?, value(6)?);
    let raw_duration = ticks(1);
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the divisor is `frame_step.max(1)`, never 0"
    )]
    let duration = if raw_duration >= 2 {
        raw_duration / frame_step.max(1)
    } else {
        raw_duration
    };
    let effect = decode_effect((header >> 4) & 0xFF, [p1, p2, p3], duration)?;
    Some(PictureCommand {
        ids: (first.min(last), first.max(last)),
        delay: ticks(7),
        action: PictureAction::Effect(effect),
    })
}
/// The effect of type `kind` for [`effect_command`]; `None` for a type that is not decoded.
fn decode_effect(kind: i32, [p1, p2, p3]: [i32; 3], duration: u32) -> Option<PictureEffect> {
    let color = [p1, p2, p3].map(PictureEffect::channel);
    Some(match kind {
        0 => PictureEffect::Flash { color, duration },
        1 => PictureEffect::AdjustColor { color, duration },
        2 => PictureEffect::Shift {
            x: p1,
            y: p2,
            duration,
        },
        3 => PictureEffect::Shake {
            x: p1,
            y: p2,
            times: p3,
            half_period: duration,
        },
        4 => PictureEffect::Zoom {
            x: p1,
            y: p2,
            percent: p3,
            duration,
        },
        kind @ (5 | 6) => PictureEffect::Blink {
            color,
            interval: duration,
            auto_flash: kind == 6,
        },
        7 => PictureEffect::AutoScale {
            x: p1,
            y: p2,
            half_period: duration,
            rest: p3,
        },
        kind @ 8..=10 => PictureEffect::AutoPattern {
            first: p1,
            last: p2,
            interval: duration,
            mode: match kind {
                8 => PatternMode::Once,
                9 => PatternMode::Loop,
                _ => PatternMode::RoundTrip,
            },
        },
        kind @ (15 | 16) => PictureEffect::IdCopy {
            source: p1,
            remove_source: kind == 16,
        },
        11 => PictureEffect::RelPos {
            x: p1,
            y: p2,
            duration,
        },
        12 => PictureEffect::RelZoom {
            x: p1,
            y: p2,
            duration,
        },
        13 => PictureEffect::RelAngle {
            angle: p1,
            duration,
        },
        14 => PictureEffect::RelOpacity {
            opacity: p1,
            duration,
        },
        25 => PictureEffect::ResetEffects,
        kind @ (21..=24 | 26 | 27) => filter_effect(kind, [p1, p2, p3], duration)?,
        17 => PictureEffect::Extended {
            kind: 17,
            value: p1,
            duration,
        },
        18 => PictureEffect::VideoSpeed(p1),
        19 => PictureEffect::VideoSeek(p1),
        20 => PictureEffect::VideoVolume(p1),
        28 => PictureEffect::ZOrder(p1),
        _ => return None,
    })
}

/// The filter types of [`effect_command`]: `21..=24` and `26` add a filter, `27` empties the
/// stack; `None` for any other type. `duration` is type 26's fourth parameter.
fn filter_effect(kind: i32, [p1, p2, p3]: [i32; 3], duration: u32) -> Option<PictureEffect> {
    let filter = match kind {
        21 => PictureFilter::HsbRelative {
            hue: PictureFilter::relative_hue(p1),
            saturation: p2,
            brightness: p3,
        },
        22 => PictureFilter::HsbAbsolute {
            hue: p1,
            saturation: p2,
            brightness: p3,
        },
        23 => PictureFilter::Gauss { strength: p1 },
        24 => PictureFilter::Invert,
        26 => PictureFilter::level(p1, p2, p3, i32::try_from(duration).unwrap_or(i32::MAX)),
        27 => return Some(PictureEffect::ResetFilters),
        _ => return None,
    };
    Some(PictureEffect::Filter(filter))
}
/// Header bits 0..4 of command 290: a character.
pub(super) const EFFECT_TARGET_CHARACTER: i32 = 1;
/// What a command 290 does to a character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CharacterCommand {
    Effect(CharacterEffect),
    Change(CharacterChange),
    /// Type 52: a picture attached to or taken off the character.
    Attach(PictureAttach),
}
/// Command 290 on a character, resolved in `scope` for the event running
/// as `running`: the character and what happens to it, `Some(None)` when
/// nothing does (an ID naming no character, or a facing out of range; the followers
/// `-3..=-7` are characters like any other, `v3.691`); `None` for other targets
/// and the types not decoded. Confirmed in Game.exe (see
/// [`crate::character_effect`]): reached from the handler when header bits
/// 0..4 are `1`.
///
/// `[header, frames, character, _, p1, p2, p3]`; the character as command
/// 201's ([`route_target`]). Header bits 4..12:
/// - `0` flash, `frames` long, red / green / blue `p1..p3` in
///   `-100..=100`; `1` shake, `frames` per half swing (at
///   least 1), `(p1, p2)` pixels, `p3` half swings; every
///   argument resolved as a reference. Sample Game `SampleMapA` event 14
///   "Effect Lady": `[1, 40, -1, 0, 100, 100, 100]` and `[17, 1, -1, 0, 2,
///   0, 100]`;
/// - `2` Blink A and `3` Blink B: the interval in
///   `frames` (0 turns the blink off) and the colour `p1..p3` in
///   `-100..=100`. The UTF-8 3.x game map 151 event 4: `[33, 5, -2, 0, -40, -40,
///   -35]`, `[49, 0, -2, 0, -30, -30, -25]`;
/// - `4` the opacity offset, `frames` long, `p1` the offset (a title map:
///   `[65, 0, -2, 0, -255, 0, 0]` hides the hero, `[65, 50, -1, 0, 0, 0, 0]`
///   fades an event in);
/// - `7..=16` a [`CharacterChange`] from `p1` (and `p2`). Sample Game CE 39
///   "■Switch Pixel Movement": `[113, 0, -2, 0, C17, C18, 0]` (pixel
///   movement), `[129, 0, -3, 0, 1, 0, 0]` (walking pose on a follower),
///   `[193, 0, -2, 0, 1, 0, 0]` (fixed direction);
/// - `50` the character sheet, `str_args[0]` with its value codes expanded.
///   The UTF-8 3.x game's map 8 event 8: `[801, 0, -2, 0, 0, 0, 0]`;
/// - `51` a character sheet layer: `str_args[0]` expanded like type 50 is the sheet and `p1`
///   (resolved) the layer slot. The sheet `<CLEAR>` takes every overlay off
///   ([`CharacterChange::ClearOverlays`]); slot 0 changes the base sheet like type 50; any
///   other slot sets that overlay layer, or clears it for an empty name
///   ([`CharacterChange::OverlayLayer`]);
/// - `52` attaches picture `p1` (resolved) to the character in layer `p2` and
///   with the "no map zoom" flag `p3`, both read as they are, not as references
///   ([`crate::picture::PictureAttachments`]);
/// - every other type is accepted and changes nothing: 5, 6, 17..=49
///   (not modelled) and past 52.
pub(super) fn character_effect_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    running: EventScope,
) -> Option<Option<(RouteTarget, CharacterCommand)>> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != EFFECT_TARGET_CHARACTER {
        return None;
    }
    let value = |index: usize| args.get(index).map(|&raw| scope.get_int(raw));
    let character = value(2)?;
    // `int_args[4]` as it is, clamped to 0..=1 (types 8, 10..=14).
    let flag = || args.get(4).map(|&raw| raw.clamp(0, 1) != 0);
    let level = |index| value(index).map(|v| u8::try_from(v.clamp(0, 6)).unwrap_or(0));
    let effect = match (header & EFFECT_TYPE_MASK) >> 4 {
        0 => CharacterCommand::Effect(CharacterEffect::Flash {
            color: [value(4)?, value(5)?, value(6)?],
            frames: value(1)?,
        }),
        1 => CharacterCommand::Effect(CharacterEffect::Shake {
            x: value(4)?,
            y: value(5)?,
            times: value(6)?,
            half_period: value(1)?,
        }),
        kind @ (2 | 3) => CharacterCommand::Effect(CharacterEffect::Blink {
            color: [value(4)?, value(5)?, value(6)?],
            interval: value(1)?,
            auto_flash: kind == 3,
        }),
        4 => CharacterCommand::Effect(CharacterEffect::Opacity {
            offset: value(4)?,
            frames: value(1)?,
        }),
        7 => CharacterCommand::Change(CharacterChange::PixelMove {
            x: value(4)?,
            y: value(5)?,
        }),
        8 => CharacterCommand::Change(CharacterChange::WalkingPose(flag()?)),
        9 => {
            let facing = u8::try_from(value(4)?)
                .ok()
                .filter(|&key| key != 5)
                .and_then(Direction::from_numpad);
            // Out of range, Game.exe changes nothing.
            let Some(facing) = facing else {
                return Some(None);
            };
            CharacterCommand::Change(CharacterChange::Facing(facing))
        }
        kind @ 10..=14 => {
            let options = [
                page_options::IDLE_ANIMATION,
                page_options::WALK_ANIMATION,
                page_options::FIXED_DIRECTION,
                page_options::PASS_THROUGH,
                page_options::ABOVE_CHARACTERS,
            ];
            let option = *options.get(usize::try_from(kind.saturating_sub(10)).ok()?)?;
            CharacterCommand::Change(CharacterChange::Option {
                option,
                on: flag()?,
            })
        }
        15 => CharacterCommand::Change(CharacterChange::MoveSpeed(level(4)?)),
        16 => CharacterCommand::Change(CharacterChange::MoveFrequency(level(4)?)),
        50 => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            let name = expand_values(raw, |name, arg| scope.value(name, arg));
            CharacterCommand::Change(CharacterChange::Graphic(name))
        }
        51 => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            let path = expand_values(raw, |name, arg| scope.value(name, arg));
            let slot = value(4)?;
            CharacterCommand::Change(if path == CLEAR_OVERLAYS {
                CharacterChange::ClearOverlays
            } else if slot == 0 {
                // Layer 0 is the base sheet itself.
                CharacterChange::Graphic(path)
            } else {
                CharacterChange::OverlayLayer { slot, path }
            })
        }
        // The picture is a reference; the layer and the flag are read as they are.
        52 => CharacterCommand::Attach(PictureAttach {
            picture: value(4)?,
            op: AttachOp::from_layer(*args.get(5)?),
            no_map_zoom: *args.get(6)? != 0,
        }),
        _ => CharacterCommand::Change(CharacterChange::NoOp),
    };
    Some(route_target(character, running).map(|target| (target, effect)))
}
/// What a command 280 does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShakeCommand {
    /// Modes 0 (vertical) and 1 (horizontal): [`ScreenShake::start`].
    Start {
        horizontal: bool,
        strength: i32,
        speed: i32,
        frames: i32,
    },
    /// Mode 2: [`ScreenShake::stop`].
    Stop,
}
/// Header bits 8..12 of command 280: the mode.
pub(super) const SHAKE_VERTICAL: i32 = 0;
pub(super) const SHAKE_HORIZONTAL: i32 = 1;
pub(super) const SHAKE_STOP: i32 = 2;
/// Command 280 "Shake Screen", resolved in `scope`: `None` for modes 3 and
/// up, which Game.exe does nothing for. Confirmed in Game.exe:
/// `[header, frames]`; header bits 0..4 the strength (editor
/// "Power 1..7" = 0..6), bits 4..8 the speed ("Speed 1 (Slow)..7 (Fast)" =
/// 0..6), bits 8..12 the mode ("Vert. Shake; Horz. Shake; Stop Shake").
/// Only the start reads `frames`, resolved as a reference.
/// Sample Game `SampleMapA` event 14 "Effect Lady" line 16: `[68, 30]`, a
/// vertical shake of strength 4 and speed 4 for 30 frames.
pub(super) fn screen_shake_command(
    command: &EventCommand,
    scope: &Scope<'_>,
) -> Option<ShakeCommand> {
    let header = *command.int_args.first()?;
    let mode = (header >> 8) & 0x0F;
    match mode {
        SHAKE_VERTICAL | SHAKE_HORIZONTAL => Some(ShakeCommand::Start {
            horizontal: mode == SHAKE_HORIZONTAL,
            strength: header & 0x0F,
            speed: (header >> 4) & 0x0F,
            frames: scope.get_int(*command.int_args.get(1)?),
        }),
        SHAKE_STOP => Some(ShakeCommand::Stop),
        _ => None,
    }
}
/// A picture's file name without the line end (and blanks) a name typed on
/// Windows can end in; the file is the same one.
pub(super) fn picture_file(mut name: String) -> String {
    name.truncate(name.trim_end_matches(['\r', '\n', ' ']).len());
    name
}
/// Command 150, resolved in `scope`: `None` for the forms not decoded.
///
/// Header (`int_args[0]`): bits 0..4 the operation (`0` show, `1` move, `2`
/// erase, `3` reset delay), bits 4..8 the show type (`0` file in
/// `str_args[0]`, `1` file named by string variable `int_args[11]`, `2` text,
/// `3` window from the file in `str_args[0]`, `4` window from string
/// variable `int_args[11]`), bits 8..12 the blend mode (`0xF` same), bits
/// 12..16 the anchor ([`Anchor::from_code`]), bit 16 relative position, bits
/// 20..24 the zoom mode (`3` separate width and height, `4` same), bit 24 a
/// range of IDs, bit 25 linked to the map scroll, bit 26 free transform.
///
/// Show and move: `[header, id, ticks, divisions or window width, divisions
/// or window height, pattern, opacity, x, y, zoom, angle, string variable,
/// color flags, delay, last ID, red, green, blue, zoom height, x2, y2, x3,
/// y3, x4, y4]`, trailing arguments optional. Every value resolves as a
/// reference; `-1000000` keeps the current value. Erase: `[header, id,
/// ticks, delay, _, last ID]`. Reset delay: `[header, id, last ID]`.
///
/// Free transform (Game.exe show and move): the
/// corners are top-left `[7, 8]`, top-right `[19, 20]`, bottom-left `[21,
/// 22]`, bottom-right `[23, 24]`, taken as they are (no "same"); zoom and
/// angle stay. Only file shows test the bit; a move carries the corners
/// and [`crate::picture::Pictures`] applies them to file pictures only.
///
/// A move keeps the anchor (provisional: the Sample Game's moves carry anchor
/// 0 on pictures shown centered). Pictures never make the event wait.
pub(super) fn picture_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    compat: CompatProfile,
) -> Option<PictureCommand> {
    let args = &command.int_args;
    let header = *args.first()?;
    let a = PictureArgs { args, scope };
    let id = a.arg(1)?;
    let range = header & PICTURE_RANGE != 0;
    let last = |i: usize| if range { a.keep(i).unwrap_or(id) } else { id };
    let (ids, delay, action) = match header & 0x0F {
        op @ (0 | 1) => {
            let change = picture_change(&a, header, op, compat)?;
            let action = if op == 1 {
                PictureAction::Move(change)
            } else {
                let source = picture_source(command, &a, (header >> 4) & 0x0F, compat)?;
                PictureAction::Show { source, change }
            };
            ((id, last(14)), a.ticks(13), action)
        }
        2 => (
            (id, last(5)),
            a.ticks(3),
            PictureAction::Erase {
                duration: a.ticks(2),
            },
        ),
        3 => ((id, last(2)), 0, PictureAction::ResetDelay),
        _ => return None,
    };
    Some(PictureCommand { ids, delay, action })
}

/// The arguments of a command 150, each read as a reference.
struct PictureArgs<'a, 's> {
    args: &'a [i32],
    scope: &'a Scope<'s>,
}

impl PictureArgs<'_, '_> {
    /// Argument `i`, resolved.
    fn arg(&self, i: usize) -> Option<i32> {
        self.args.get(i).map(|&raw| self.scope.get_int(raw))
    }

    /// Argument `i`, `None` when it is [`SAME`] (keep the current value).
    fn keep(&self, i: usize) -> Option<i32> {
        self.arg(i).filter(|&value| value != SAME)
    }

    /// How argument `i` moves with the camera ([`crate::camera_axes`]).
    fn camera_axes(&self, i: usize) -> Option<CameraAxes> {
        self.args.get(i).map(|&raw| self.scope.camera_axes(raw))
    }

    /// Argument `i` as a frame count, 0 when kept or negative.
    fn ticks(&self, i: usize) -> u32 {
        self.keep(i).map_or(0, |t| u32::try_from(t).unwrap_or(0))
    }
}

/// The change a show (`op` 0) or move (`op` 1) gives its pictures; `None` when an anchor
/// code is invalid, which skips the command. A free transform with a missing corner arg
/// (fewer than 25 `int_args`) degrades to a plain move.
fn picture_change(
    a: &PictureArgs<'_, '_>,
    header: i32,
    op: i32,
    compat: CompatProfile,
) -> Option<PictureChange> {
    let file_type = op == 0 && matches!((header >> 4) & 0x0F, 0 | 1);
    let free_transform = if header & PICTURE_FREE_TRANSFORM != 0 && (op == 1 || file_type) {
        let corner = |x: usize, y: usize| Some((a.arg(x)?, a.arg(y)?));
        // A command that carries the flag without corner args `19..=24` is a plain move.
        (|| {
            Some([
                corner(7, 8)?,
                corner(19, 20)?,
                corner(21, 22)?,
                corner(23, 24)?,
            ])
        })()
    } else {
        None
    };
    let zoom = a.keep(9).filter(|_| free_transform.is_none());
    let (zoom_width, zoom_height) = match (header >> 20) & 0x0F {
        _ if free_transform.is_some() => (None, None),
        ZOOM_SAME => (None, None),
        ZOOM_SEPARATE => (zoom, a.keep(18)),
        _ => (zoom, zoom),
    };
    let size = |i: usize| a.keep(i).map(|n| u32::try_from(n.max(1)).unwrap_or(1));
    Some(PictureChange {
        anchor: (op == 0)
            .then(|| Anchor::from_code((header >> 12) & 0x0F))
            .map(|anchor| anchor.ok_or(()))
            .transpose()
            .ok()?,
        blend: BlendMode::from_code((header >> 8) & 0x0F),
        divisions: file_type.then(|| size(3).zip(size(4))).flatten(),
        pattern: a.keep(5),
        opacity: a.keep(6),
        // A position has no "same as now" value: -1000000 is a place like any other.
        x: a.arg(7),
        y: a.arg(8),
        relative: header & PICTURE_RELATIVE != 0,
        zoom_width,
        zoom_height,
        angle: a.keep(10).filter(|_| free_transform.is_none()),
        color: picture_color(a),
        free_transform,
        link_to_scroll: header & PICTURE_LINK_TO_SCROLL != 0,
        preserve_link: op == 1 && compat.picture_move_preserves_link,
        screen_camera_axes: (
            a.camera_axes(7).map(|(x, _)| x),
            a.camera_axes(8).map(|(_, y)| y),
        ),
        duration: a.ticks(2),
    })
}

/// The color percents of a show or move. Without color flags the color is white again:
/// only `COLOR_SAME` keeps the picture's. A flag byte of 0 is the legacy packed
/// `0x00RRGGBB` (Game.exe passes the word through).
fn picture_color(a: &PictureArgs<'_, '_>) -> Option<[i32; 3]> {
    let percent = |i: usize| a.keep(i).unwrap_or(crate::picture::FULL_PERCENT);
    match a.args.get(12) {
        Some(&raw) if raw & COLORS_GIVEN != 0 => Some([percent(15), percent(16), percent(17)]),
        Some(&raw) if raw & COLOR_SAME != 0 => None,
        Some(&raw) => Some([16, 8, 0].map(|shift| ((raw >> shift) & 0xFF).clamp(0, 200))),
        None => Some([crate::picture::FULL_PERCENT; 3]),
    }
}

/// What a show of `show_type` shows: a file named in `str_args[0]` (0) or by the string
/// variable `int_args[11]` (1), a text (2), or a window from either name (3, 4).
fn picture_source(
    command: &EventCommand,
    a: &PictureArgs<'_, '_>,
    show_type: i32,
    compat: CompatProfile,
) -> Option<PictureSource> {
    let scope = a.scope;
    let raw = command.str_args.first().map_or("", |s| s.as_str());
    // A name read from a string variable is a template: its codes, nested ones included,
    // expand when the picture is shown (the UTF-8 3.x game's name tag frame).
    let named = || {
        let name = scope.get_string(*a.args.get(11)?)?;
        Some(scope.expanded(&name).plain())
    };
    let window = |file: String| PictureSource::Window {
        file: picture_file(file),
        width: a.keep(3).unwrap_or(0),
        height: a.keep(4).unwrap_or(0),
    };
    Some(match show_type {
        0 => PictureSource::File(picture_file(scope.expanded(raw).plain())),
        1 => PictureSource::File(picture_file(named()?)),
        2 => PictureSource::Text(shown_in_era(scope.expanded(raw), compat)),
        3 => window(scope.expanded(raw).plain()),
        4 => window(named()?),
        _ => return None,
    })
}
/// The reference of system variable 0, which `9_000_000 + n` addresses.
pub(super) const SYSTEM_VARIABLE_REF: i32 = 9_000_000;
