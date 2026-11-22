//! The sound: command 140 (sound effects, the BGM, the BGS and the other audio requests).

use super::*;

/// A sound command's step.
pub(super) fn step_audio(cx: &mut Cmd<'_>, world: &mut EventWorld) -> Step {
    let command = cx.command;
    split_world!(
        world, cx => scope,
        zero_volume_is_full, playing_bgm, playing_bgs, audio_requests,
    );
    let sound = sound_command(command, &scope, scope.databases(), *zero_volume_is_full);
    let supported = match sound {
        Some(Sound::Effect(sound)) => {
            cx.sounds.push(sound);
            true
        }
        Some(Sound::Music(change, number)) => {
            let file = match &change {
                BgmChange::Play {
                    file,
                    volume,
                    pitch,
                    ..
                } => {
                    let levels = (*volume, *pitch);
                    record_bgm_levels(scope.vars, *playing_bgm, number, file, levels);
                    file.clone()
                }
                BgmChange::Stop { .. } => String::new(),
            };
            record_playing_bgm(playing_bgm, scope.vars, number, &file);
            audio_requests.push(AudioRequest::Bgm(change));
            true
        }
        Some(Sound::Background(request, number)) => {
            record_playing_bgs(playing_bgs, &request, number);
            audio_requests.push(request);
            true
        }
        Some(Sound::Request(request)) => {
            audio_requests.push(request);
            true
        }
        Some(Sound::Nothing) => true,
        None => false,
    };
    Step::Ran(supported)
}
