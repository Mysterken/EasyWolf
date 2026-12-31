//! [`Persist`](super::Persist) for the parser types a savestate holds and for the core's
//! public plain-data types (every field public), which need no access to private fields. The
//! types with private fields implement it in their own modules.

use wolf_parsers::{DbDataEntry, MovementRoute, RouteCommand, WolfEncoding, WolfString};

use super::codec::{persist_enum, persist_struct, persist_tuple};
use crate::actor::{MoveRoute, RouteTarget, StepAttempt};
use crate::audio::{AudioRequest, BgmChange, BgmTrack, SoundEffect};
use crate::character_effect::{
    CharacterChange, CharacterChangeRequest, CharacterEffect, CharacterEffectRequest,
};
use crate::contact::HalfPoint;
use crate::database::DbCell;
use crate::direction::Direction;
use crate::follower::Follower;
use crate::input::{DirectionCodes, InputSnapshot, MouseState, WaitCodes};
use crate::interpreter::{
    ChoiceCancel, ChoiceColor, ChoiceImage, ControlInput, EraseRequest, EventTransferRequest,
    FollowerTransferRequest,
};
use crate::key_input::{
    BasicKeyRead, BasicKeyReads, DirectionKeys, KeyDevice, KeyInput, KeyRead, MouseReadMode,
};
use crate::key_permissions::{KeyMask, KeyPermissions};
use crate::map_edit::ChipOverwrite;
use crate::map_info::{CharacterInfo, EventInfo, FollowerPlace};
use crate::message::{Reveal, Typewriter};
use crate::native_characters::LiveEvent;
use crate::panorama::MapPanoramaSpec;
use crate::save::SavedBgs;
use crate::screen::{CameraSpace, CameraWrite, ScrollSpace};
use crate::string_command::{TextInputAnswer, TextInputRequest};
use crate::text_codes::{
    Align, DialogControl, ExpandedText, FormatCode, InlineImage, LayoutCode, TextLine, TextSpan,
};
use crate::transition::{ScreenCapture, Transition};
use crate::variables::{EventCharWrite, EventFieldWrite, EventScope, HeroFields, HeroWrite};

// The parsers' types.
persist_enum!(WolfEncoding {
    0 => ShiftJis {},
    1 => Utf8 {},
});
persist_tuple!(WolfString(text));
persist_struct!(RouteCommand { id, args });
persist_struct!(MovementRoute {
    unknown,
    flags,
    commands
});
persist_struct!(DbDataEntry {
    name,
    int_values,
    string_values
});

// Places and directions.
persist_enum!(Direction {
    1 => DownLeft {},
    2 => Down {},
    3 => DownRight {},
    4 => Left {},
    6 => Right {},
    7 => UpLeft {},
    8 => Up {},
    9 => UpRight {},
});
persist_struct!(HalfPoint { x, y });
persist_struct!(EventScope { map_id, event_id });

// Audio.
persist_struct!(SoundEffect {
    file,
    volume,
    pitch,
    pan,
    delay,
    channel
});
persist_struct!(BgmTrack {
    file,
    volume,
    pitch,
    pan,
    start,
    loop_start
});
persist_enum!(BgmChange {
    0 => Play { file, volume, pitch, fade, start, loop_start, pan },
    1 => Stop { fade },
});
persist_enum!(AudioRequest {
    0 => Bgm(change),
    1 => Bgs { channel, change },
    2 => StopSounds { channel, delay },
});
persist_struct!(SavedBgs {
    file,
    volume,
    pitch,
    pan,
    number
});

// Input.
persist_struct!(MouseState {
    x,
    y,
    left,
    right,
    middle,
    wheel,
    dx,
    dy,
    inside
});
persist_struct!(InputSnapshot {
    up,
    down,
    left,
    right,
    action,
    cancel,
    run,
    sub,
    keys,
    pad_buttons,
    mouse
} skip {
    keyed_pad_buttons
});
persist_struct!(DirectionCodes {
    eight,
    four,
    up_down,
    left_right
});
persist_struct!(WaitCodes {
    four,
    eight,
    up_down,
    left_right,
    confirm,
    cancel,
    confirm_holds,
    cancel_holds
});
persist_struct!(ControlInput {
    held,
    pressed,
    previous,
    held_frames,
    directions,
    previous_directions,
    wait
});
persist_enum!(DirectionKeys {
    0 => None {},
    1 => Four {},
    2 => Eight {},
    3 => Up {},
    4 => Down {},
    5 => Left {},
    6 => Right {},
    7 => UpDown {},
    8 => LeftRight {},
});
persist_enum!(KeyRead {
    0 => Held {},
    1 => Pressed {},
    2 => Released {},
    3 => FramesHeld {},
});
persist_enum!(MouseReadMode {
    0 => Buttons { left, right, middle },
    1 => PositionX {},
    2 => PositionY {},
    3 => Wheel {},
});
persist_enum!(KeyDevice {
    0 => Basic {},
    1 => Keyboard { key },
    2 => Pad { key },
    3 => Mouse { mode },
    4 => Stick { mode },
    5 => Pov { mode },
});
persist_struct!(KeyInput {
    dest,
    directions,
    confirm,
    cancel,
    sub,
    wait,
    read,
    device
});
persist_enum!(BasicKeyRead {
    0 => Polled {},
    1 => Waiting {},
});
persist_struct!(BasicKeyReads { main, parallel });
persist_struct!(KeyMask {
    confirm,
    cancel,
    sub,
    down,
    left,
    right,
    up,
    mouse,
    pad,
    dik
});
persist_struct!(KeyPermissions {
    movement,
    key_input
});
persist_struct!(TextInputRequest {
    max_chars,
    initial,
    cancellable
});
persist_enum!(TextInputAnswer {
    0 => Entered(text),
    1 => Cancelled {},
});

// Text.
persist_enum!(Align {
    0 => Left {},
    1 => Center {},
    2 => Right {},
});
persist_enum!(InlineImage {
    0 => Icon(number),
    1 => File(file),
});
persist_enum!(DialogControl {
    0 => WaitFrames(frames),
    1 => WaitConfirm {},
    2 => InstantDismiss {},
});
persist_enum!(LayoutCode {
    0 => FontSize(value),
    1 => LineSize(value),
    2 => LetterSpacing(value),
    3 => LineSpacing(value),
    4 => PenX(value),
    5 => PenY(value),
    6 => MoveX(value),
    7 => MoveY(value),
    8 => IconSize(value),
});
persist_enum!(FormatCode {
    0 => Color(value),
    1 => RubyColor(value),
    2 => RubyFontSize(value),
    3 => FontSizeUp(value),
    4 => Font(value),
    5 => Speed(value),
    6 => BorderWidth(value),
    7 => BorderColor(value),
    8 => ShadowColor(value),
    9 => LineStartX(value),
    10 => Sound(file),
    11 => Border(on),
    12 => Instant(on),
    13 => AntiAlias(on),
    14 => Shadow(on),
    15 => Align(align),
});
persist_enum!(TextSpan {
    0 => Text(text),
    1 => Code(code),
    2 => Image(image),
    3 => Control(control),
    4 => Format(format),
    5 => Ruby { base, ruby },
});
persist_struct!(TextLine { text, align, spans });
persist_struct!(ExpandedText { lines, ruby_size });
persist_struct!(Reveal { chars, images });
persist_struct!(Typewriter {
    speed,
    encoding,
    frame_step,
    open_delay
});

// Prompts.
persist_struct!(ChoiceColor { from, row });
persist_struct!(ChoiceImage { at, image });
persist_enum!(ChoiceCancel {
    0 => Branch {},
    1 => Disabled {},
    2 => AsChoice(choice),
});

// Variables and their pending writes.
persist_struct!(HeroFields {
    tile,
    position,
    height,
    drawn_position,
    facing,
    pixel,
    shadow
});
persist_enum!(HeroWrite {
    0 => Facing(direction),
    1 => PixelX(value),
    2 => PixelY(value),
    3 => HalfX(value),
    4 => HalfY(value),
    5 => Height(value),
});
persist_enum!(EventFieldWrite {
    0 => HalfX(value),
    1 => HalfY(value),
    2 => Height(value),
    3 => Shadow(value),
    4 => Facing(direction),
    5 => PixelX(value),
    6 => PixelY(value),
});
persist_struct!(EventCharWrite { event_id, write });
persist_struct!(CameraSpace { map, screen, tile });
persist_enum!(CameraWrite {
    0 => X(value),
    1 => Y(value),
});
persist_struct!(ScrollSpace {
    view,
    map,
    loops,
    followed
});
persist_enum!(DbCell {
    0 => Int(value),
    1 => Str(text),
});

// Characters, routes and their requests.
persist_enum!(RouteTarget {
    0 => Hero {},
    1 => Event(id),
    2 => Follower(slot),
});
persist_struct!(MoveRoute {
    target,
    route,
    common_event
});
persist_struct!(StepAttempt { target, refused });
persist_struct!(Follower {
    slot,
    tile_x,
    tile_y,
    target_x,
    target_y,
    half,
    target_half,
    facing,
    is_moving,
    step_progress,
    step_duration,
    accumulator,
    cycle_index,
    animation_frequency,
    pattern_count,
    routed,
    walking_pose
} skip {
    motion
});
persist_enum!(CharacterEffect {
    0 => Flash { color, frames },
    1 => Opacity { offset, frames },
    2 => Shake { x, y, times, half_period },
    3 => Blink { color, interval, auto_flash },
});
persist_enum!(CharacterChange {
    0 => PixelMove { x, y },
    1 => WalkingPose(on),
    2 => Facing(direction),
    3 => Option { option, on },
    4 => MoveSpeed(speed),
    5 => MoveFrequency(frequency),
    6 => Opacity(opacity),
    7 => WarpFollowers {},
    8 => PartySynchro(on),
    9 => PartyFollowing(on),
    10 => Graphic(file),
    11 => NoOp {},
    12 => OverlayLayer { slot, path },
    13 => ClearOverlays {},
});
persist_struct!(CharacterEffectRequest { target, effect });
persist_struct!(CharacterChangeRequest { target, change });
persist_struct!(EraseRequest {
    event_id,
    frames,
    map_id
});
persist_struct!(EventTransferRequest { event_id, x, y });
persist_struct!(FollowerTransferRequest { follower, x, y });

// The map's view of its characters, and its edits.
persist_struct!(EventInfo {
    id,
    page,
    trigger,
    range,
    erased
});
persist_struct!(CharacterInfo {
    position,
    quarter_pixel,
    direction,
    event,
    lift,
    pattern,
    moving,
    move_speed,
    shadow,
    tile_tag,
    solid
} skip {
    motion,
    shake,
    opacity,
    opacity_offset,
    sheet,
    full_hitbox,
    direction_fixed,
    above_characters
});
persist_struct!(FollowerPlace {
    position,
    direction
});
persist_struct!(LiveEvent {
    page,
    options,
    animation_frequency,
    move_speed,
    move_frequency,
    opacity,
    pattern,
    height,
    erased,
    route_index
});
persist_struct!(ChipOverwrite {
    layer,
    x,
    y,
    width,
    height,
    tile
});

// The screen.
persist_struct!(Transition {
    image,
    frames,
    wait
});
persist_enum!(ScreenCapture {
    0 => Shown {},
    1 => Cleared {},
});
persist_struct!(MapPanoramaSpec {
    file,
    speed_x,
    speed_y,
    scroll_flag
});
