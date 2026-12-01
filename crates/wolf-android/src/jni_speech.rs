//! The activity's text-to-speech through JNI: [`JniSpeech`] calls `speak` and
//! `cancelSpeech` of `EasyWolfActivity` (`java/`), which return without
//! waiting for the speaking.

use android_activity::AndroidApp;
use jni::objects::{JObject, JValue};
use jni::refs::Global;
use jni::{JavaVM, jni_sig, jni_str};

use crate::jni_picker::activity_ref;
use crate::speech::ActivitySpeech;

/// The activity's speech methods.
pub struct JniSpeech {
    vm: JavaVM,
    activity: Global<JObject<'static>>,
}

impl std::fmt::Debug for JniSpeech {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JniSpeech").finish_non_exhaustive()
    }
}

impl JniSpeech {
    /// The speech of the activity running `app`.
    ///
    /// # Errors
    ///
    /// The JVM refuses the thread or the reference.
    pub fn new(app: &AndroidApp) -> jni::errors::Result<Self> {
        let (vm, activity) = activity_ref(app)?;
        Ok(Self { vm, activity })
    }
}

impl ActivitySpeech for JniSpeech {
    fn speak(&self, text: &str, rate: f32, volume: f32, language: Option<&str>) -> bool {
        let spoken = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<bool> {
                let text = env.new_string(text)?;
                let language = match language {
                    Some(language) => JObject::from(env.new_string(language)?),
                    None => JObject::null(),
                };
                env.call_method(
                    &self.activity,
                    jni_str!("speak"),
                    jni_sig!("(Ljava/lang/String;FFLjava/lang/String;)Z"),
                    &[
                        JValue::Object(&text),
                        JValue::Float(rate),
                        JValue::Float(volume),
                        JValue::Object(&language),
                    ],
                )?
                .z()
            });
        spoken.unwrap_or_else(|error| {
            log::warn!("The synthetic voice failed: {error}");
            false
        })
    }

    fn cancel(&self) {
        let cancelled = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    &self.activity,
                    jni_str!("cancelSpeech"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
        if let Err(error) = cancelled {
            log::warn!("The synthetic voice could not be stopped: {error}");
        }
    }
}
