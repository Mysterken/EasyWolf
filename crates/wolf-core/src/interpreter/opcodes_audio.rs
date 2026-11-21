//! Sound commands (140, 141): argument decoding and channel routing.

use super::*;

/// Command 140 header bits 0..4: the action ("Playback; Preload to Memory;
/// Manually Free Memory (SE Only); Unload All Unused Sounds").
pub(crate) const SOUND_PLAY: i32 = 0;
/// Command 140 header bits 4..8: the kind.
pub(super) const SOUND_BGM: i32 = 0;
pub(super) const SOUND_BGS: i32 = 1;
pub(super) const SOUND_SE: i32 = 2;
/// The row number `0xFFFF` stands for -1.
pub(super) const SOUND_ROW_NONE: i32 = 0xFFFF;
/// Command 140, confirmed in Game.exe; `None`
/// for a row the list does not have.
///
/// `int_args[0]`: bits 0..4 the action, bits 4..8 the kind (0 BGM, 1 BGS,
/// 2 SE), bits 24..28 the source. Arguments resolve as references; those
/// past the command's end read 0.
///
/// - Source 0: row `(int_args[0] >> 8) & 0xFFFF`; source 1: row
///   `int_args[2]` (with action 2, row -1 does nothing);
///   source 2: the file `str_args[0]`, value codes expanded, volume
///   `int_args[4]` (0 reads 100 when Game.dat settings byte 39 is 1),
///   pitch `int_args[5]` (0 reads 100), both replaced by the file
///   string's own lines ([`parse_audio_spec`]; a string it refuses
///   is row -1); other sources: row -1.
/// - `int_args[1]`: the fade frames of music, the delay of a sound effect;
///   `int_args[3]` the start position (ms, MIDI ticks); `int_args[7]` the
///   pan (-255 .. 255); `int_args[8]` the BGS channel, `int_args[6]` the SE
///   channel (for a file of music or background sound, `int_args[6]` is its
///   loop start in ms, 0 taking the file's own tags; a list row has none).
/// - Only action 0 plays; actions 1..3 manage sound memory,
///   which the engine does not.
/// - Row `0xFFFF` is -1. Music row -1 fades out and stops; a lower row
///   changes nothing (Game.exe records it as the playing number). A sound
///   effect row of -1 or below stops the effects of its channel (-1: all)
///   after its delay.
/// - A list row plays with the row's volume and pitch, a pitch of 0
///   reading 100 and a volume of 0 reading 100 under settings byte 39
///   (confirmed for the BGM list, applied to the BGS
///   and SE lists alike, provisional).
pub(super) fn sound_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    dbs: &Databases,
    zero_volume_is_full: bool,
) -> Option<Sound> {
    let args = &command.int_args;
    let header = *args.first()?;
    let (action, kind, source) = (header & 0x0F, (header >> 4) & 0x0F, (header >> 24) & 0x0F);
    let arg = |i: usize| args.get(i).map_or(0, |&raw| scope.get_int(raw));
    let channel = match kind {
        SOUND_BGS => arg(8),
        SOUND_SE => arg(6),
        _ => 0,
    };
    let (file, volume, pitch, number, spec_loop) =
        sound_source(command, scope, source, zero_volume_is_full);
    if action != SOUND_PLAY {
        return Some(Sound::Nothing);
    }
    let number = number.map(|n| if n == SOUND_ROW_NONE { -1 } else { n });
    let (fade, start, pan) = (arg(1), arg(3), arg(7));
    let (file, volume, pitch) = match (file, number) {
        (Some(file), _) => (file, volume, pitch),
        (None, Some(-1)) => return Some(stop_sound(kind, channel, fade)),
        (None, Some(n)) if n < -1 => {
            return Some(if kind == SOUND_SE {
                stop_sounds(channel, fade)
            } else {
                Sound::Nothing
            });
        }
        (None, n) => {
            let list = match kind {
                SOUND_BGM => BGM_LIST_TYPE,
                SOUND_BGS => BGS_LIST_TYPE,
                SOUND_SE => SE_LIST_TYPE,
                _ => return Some(Sound::Nothing),
            };
            list_entry(dbs, list, n?)?
        }
    };
    if file.is_empty() {
        return None;
    }
    // A file of music or background sound has its loop start in `int_args[6]`
    // (the sound effect's channel), unless its string gives one; 0 leaves
    // it to the file's own tags.
    let loop_start = match kind {
        SOUND_BGM | SOUND_BGS => spec_loop.unwrap_or_else(|| arg(6)).max(0),
        _ => 0,
    };
    let change = BgmChange::Play {
        file,
        volume,
        pitch,
        fade,
        start,
        loop_start,
        pan,
    };
    match kind {
        SOUND_BGM => Some(Sound::Music(change, number)),
        SOUND_BGS => Some(Sound::Background(
            AudioRequest::Bgs { channel, change },
            number,
        )),
        SOUND_SE => {
            let BgmChange::Play { file, .. } = change else {
                return None;
            };
            Some(Sound::Effect(SoundEffect {
                delay: u32::try_from(fade).unwrap_or(0),
                channel,
                ..SoundEffect::from_percents(file, volume, pitch, pan_factor(pan))
            }))
        }
        _ => Some(Sound::Nothing),
    }
}
/// What command 150 plays, from its source (header bits 24..28): `(file, volume, pitch,
/// list row, loop start)`. Source 2 is a file string (expanded; its own lines replace the
/// command's settings, after the 0 → 100 rules, and a string it refuses registers as -1,
/// which plays as row -1: a stop); 0 the row in the header; 1 the row in `int_args[2]`.
fn sound_source(
    command: &EventCommand,
    scope: &Scope<'_>,
    source: i32,
    zero_volume_is_full: bool,
) -> (Option<String>, i32, i32, Option<i32>, Option<i32>) {
    let args = &command.int_args;
    let header = args.first().copied().unwrap_or(0);
    let arg = |i: usize| args.get(i).map_or(0, |&raw| scope.get_int(raw));
    let full_if_zero = |percent: i32, rule: bool| if percent == 0 && rule { 100 } else { percent };
    match source {
        2 => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            let expanded = expand_values(raw, |name, arg| scope.value(name, arg));
            match parse_audio_spec(&expanded) {
                Some(spec) => {
                    let volume = full_if_zero(arg(4), zero_volume_is_full);
                    let pitch = full_if_zero(arg(5), true);
                    (
                        Some(spec.file),
                        spec.volume.unwrap_or(volume),
                        spec.pitch.unwrap_or(pitch),
                        None,
                        spec.loop_start,
                    )
                }
                None => (None, 0, 0, Some(-1), None),
            }
        }
        0 => (None, 0, 0, Some((header >> 8) & 0xFFFF), None),
        1 => (None, 0, 0, Some(arg(2)), None),
        _ => (None, 0, 0, Some(-1), None),
    }
}

/// Row -1 of a play: a stop of the music, the background sound of `channel`, or the sound
/// effects of `channel` after `fade` frames.
fn stop_sound(kind: i32, channel: i32, fade: i32) -> Sound {
    let stop = BgmChange::Stop { fade };
    match kind {
        SOUND_BGM => Sound::Music(stop, None),
        SOUND_BGS => Sound::Background(
            AudioRequest::Bgs {
                channel,
                change: stop,
            },
            None,
        ),
        SOUND_SE => stop_sounds(channel, fade),
        _ => Sound::Nothing,
    }
}

/// A stop of the sound effects of `channel` after `fade` frames.
fn stop_sounds(channel: i32, fade: i32) -> Sound {
    Sound::Request(AudioRequest::StopSounds {
        channel,
        delay: u32::try_from(fade).unwrap_or(0),
    })
}
/// Command 151 header bit: "(Flash)".
pub(super) const SCREEN_TONE_FLASH: i32 = 0x0100_0000;
