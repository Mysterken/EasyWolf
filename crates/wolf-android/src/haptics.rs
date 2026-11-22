//! A short buzz under the thumb for each step of a touch selection: a swipe press, a selection a
//! drag moved to another item, a tap that moved the cursor ([`wolf_host::EngineHost::take_haptics`]).
//! An `EASYWolf` host feature, not Game.exe behaviour.
//!
//! The system vibrator is reached through the activity's `Context` on the Java main thread, as the
//! system bars are ([`crate::system_ui`]); no new dependency. The app needs the `VIBRATE`
//! permission (manifest metadata in `Cargo.toml`). A device without a vibrator, or a call that
//! fails, is logged and ignored.

/// Whether the buzz is made for `ticks` ticks of the touch selection: some were made and the
/// player has haptics on (`PlayerSettings::haptics`).
pub const fn wants_buzz(ticks: u32, enabled: bool) -> bool {
    ticks > 0 && enabled
}

/// How long one tick buzzes.
pub const TICK_MILLISECONDS: i64 = 12;

/// `VibrationEffect.DEFAULT_AMPLITUDE`: the device's own strength.
pub const DEFAULT_AMPLITUDE: i32 = -1;

/// The buzz, on the Java main thread. One buzz stands for however many ticks the call carries: a
/// batch of presses in one frame is one tick under the thumb, since the buzzes would overlap.
#[cfg(target_os = "android")]
pub fn tick(app: &android_activity::AndroidApp) {
    let main_thread_app = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        if let Err(e) = on_main_thread(&main_thread_app) {
            log::warn!("Failed to vibrate: {e}");
        }
    }));
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out raw pointers; the two casts below are the only unsafe.
fn on_main_thread(app: &android_activity::AndroidApp) -> jni::errors::Result<()> {
    use jni::JavaVM;
    use jni::objects::JObject;

    // SAFETY: `vm_as_ptr` is the process's `JavaVM`, valid for the process's life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    // The closure runs in a JNI frame of its own, and a Java exception it leaves is cleared and
    // becomes the error.
    vm.attach_current_thread(|env| {
        // SAFETY: `activity_as_ptr` is a global reference the glue owns, valid while `app` is and
        // on every thread; a `JObject` does not free what it wraps, and this one does not outlive
        // the frame.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        buzz(env, &activity)
    })
}

#[cfg(target_os = "android")]
fn buzz(env: &mut jni::Env, activity: &jni::objects::JObject) -> jni::errors::Result<()> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    let name = env.new_string("vibrator")?;
    let service = env
        .call_method(
            activity,
            jni_str!("getSystemService"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
            &[JValue::Object(&name)],
        )?
        .l()?;
    if service.is_null() {
        // No vibrator service on this device.
        return Ok(());
    }
    // API 26 and up (`min_sdk_version`): a one-shot effect of the default strength.
    let effect = env
        .call_static_method(
            jni_str!("android/os/VibrationEffect"),
            jni_str!("createOneShot"),
            jni_sig!("(JI)Landroid/os/VibrationEffect;"),
            &[
                JValue::Long(TICK_MILLISECONDS),
                JValue::Int(DEFAULT_AMPLITUDE),
            ],
        )?
        .l()?;
    let effect: JObject = effect;
    env.call_method(
        &service,
        jni_str!("vibrate"),
        jni_sig!("(Landroid/os/VibrationEffect;)V"),
        &[JValue::Object(&effect)],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buzz_needs_ticks_and_the_setting() {
        assert!(wants_buzz(1, true));
        assert!(wants_buzz(40, true));
        assert!(!wants_buzz(0, true), "nothing was selected");
        assert!(!wants_buzz(1, false), "the player turned it off");
        assert!(!wants_buzz(0, false));
    }

    #[test]
    fn a_tick_is_a_short_buzz_of_the_default_strength() {
        assert!((10..=15).contains(&TICK_MILLISECONDS));
        assert_eq!(DEFAULT_AMPLITUDE, -1);
    }
}
