//! The Android voice of command 122's `<<MS_VOICE_PLAY`: the system's
//! `android.speech.tts.TextToSpeech`, which the activity holds
//! (`EasyWolfActivity.speak` and `cancelSpeech`) and the JNI bridge of the
//! Android build calls.
//!
//! This half maps a request onto what the activity takes, and builds on
//! every target so that it can be tested without a device.

use std::fmt;
use std::rc::Rc;

use wolf_core::{SpeechRequest, speech_rate, speech_volume, voice_language};
use wolf_host::SpeechEngine;

/// The activity's text-to-speech.
pub trait ActivitySpeech: fmt::Debug {
    /// Stops what is being spoken, then starts `text` without waiting for it:
    /// `rate` a multiplier of the normal speed, `volume` a gain of 0.0 to 1.0,
    /// `language` `"ja"` or `"en"`, `None` for the device's own. False when
    /// the device cannot speak it.
    fn speak(&self, text: &str, rate: f32, volume: f32, language: Option<&str>) -> bool;

    /// Stops what is being spoken.
    fn cancel(&self);
}

/// A [`SpeechEngine`] over the activity's text-to-speech. A request names a
/// Windows voice, which no Android engine has: only the language it stands
/// for ([`voice_language`]) is passed on.
#[derive(Debug)]
pub struct AndroidSpeech<A>(pub A);

impl<A: ActivitySpeech> SpeechEngine for AndroidSpeech<A> {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.0.speak(
            request.text,
            speech_rate(request.speed),
            speech_volume(request.volume),
            request.voice.and_then(voice_language),
        )
    }

    fn cancel(&self) {
        self.0.cancel();
    }
}

/// One voice for every game the app plays: each game has a host of its own,
/// and a host owns its engine.
#[derive(Debug, Clone)]
pub struct SharedSpeech(pub Rc<dyn SpeechEngine>);

impl SpeechEngine for SharedSpeech {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.0.speak(request)
    }

    fn cancel(&self) {
        self.0.cancel();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use pretty_assertions::assert_eq;

    use super::*;

    /// What the activity was asked, in order.
    #[derive(Debug, Default)]
    struct Recording(RefCell<Vec<String>>);

    impl ActivitySpeech for Rc<Recording> {
        fn speak(&self, text: &str, rate: f32, volume: f32, language: Option<&str>) -> bool {
            self.0
                .borrow_mut()
                .push(format!("{text} {rate:.2} {volume:.2} {language:?}"));
            true
        }

        fn cancel(&self) {
            self.0.borrow_mut().push("cancel".to_owned());
        }
    }

    #[test]
    fn a_request_reaches_the_activity_in_its_own_scales() {
        let calls = Rc::new(Recording::default());
        let speech = SharedSpeech(Rc::new(AndroidSpeech(Rc::clone(&calls))));
        let mut request = SpeechRequest {
            text: "one",
            voice: Some("Microsoft Haruka Desktop - Japanese"),
            speed: Some(10),
            volume: Some(50),
            absolute: false,
        };
        assert!(speech.speak(&request));
        request.text = "two";
        request.voice = Some("Zira");
        request.speed = None;
        request.volume = Some(500);
        assert!(speech.speak(&request));
        request.text = "three";
        request.voice = Some("Nobody");
        request.volume = None;
        assert!(speech.speak(&request));
        speech.cancel();
        assert_eq!(
            *calls.0.borrow(),
            [
                r#"one 3.00 0.50 Some("ja")"#,
                r#"two 1.00 1.00 Some("en")"#,
                "three 1.00 1.00 None",
                "cancel",
            ]
        );
    }
}
