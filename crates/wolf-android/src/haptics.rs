//! A short buzz under the thumb for each step of a touch selection: a swipe press, a selection a
//! drag moved to another item, a tap that moved the cursor ([`wolf_host::EngineHost::take_haptics`]),
//! and for each cue the library and the settings modal raise ([`UiCue`]). An
//! `EasyWolf` host feature, not Game.exe behaviour.
//!
//! A cue is felt as one of the system's predefined effects where the device has them (API 29 and
//! up: a tick, a click, a heavy click, which the phone's vibration motor is tuned for), else as a
//! one-shot of the matching length (API 26 to 28, `min_sdk_version`). See [`Haptic::of`].
//!
//! The system vibrator is reached through the activity's `Context` on the Java main thread, as the
//! system bars are ([`crate::system_ui`]); no new dependency. The app needs the `VIBRATE`
//! permission (manifest metadata in `Cargo.toml`). A device without a vibrator, or a call that
//! fails, is logged and ignored.

use wolf_host::ui_feedback::UiCue;

/// Whether the buzz is made for `ticks` ticks of the touch selection: some were made and the
/// player has haptics on (`PlayerSettings::haptics`).
pub const fn wants_buzz(ticks: u32, enabled: bool) -> bool {
    ticks > 0 && enabled
}

/// How long one tick of the touch selection buzzes where there are no predefined effects.
pub const TICK_MILLISECONDS: i64 = Haptic::of(UiCue::FocusTick).fallback_milliseconds;

/// `VibrationEffect.DEFAULT_AMPLITUDE`: the device's own strength.
pub const DEFAULT_AMPLITUDE: i32 = -1;

/// `VibrationEffect.EFFECT_CLICK`.
pub const EFFECT_CLICK: i32 = 0;

/// `VibrationEffect.EFFECT_TICK`.
pub const EFFECT_TICK: i32 = 2;

/// `VibrationEffect.EFFECT_HEAVY_CLICK`.
pub const EFFECT_HEAVY_CLICK: i32 = 5;

/// The first API level with `VibrationEffect.createPredefined` (Android 10).
pub const PREDEFINED_EFFECTS_SDK: i32 = 29;

/// How a cue is felt: the system's predefined effect, and the one-shot that stands in for it on a
/// device that has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Haptic {
    /// The `VibrationEffect.EFFECT_*` constant.
    pub predefined: i32,
    /// How long the one-shot buzzes (`VibrationEffect.createOneShot`, the device's own strength).
    pub fallback_milliseconds: i64,
}

impl Haptic {
    /// What `cue` is felt as: a tick for a focus step, a click for a switch and a sheet, a heavy
    /// click for a launch.
    pub const fn of(cue: UiCue) -> Self {
        match cue {
            UiCue::FocusTick => Self {
                predefined: EFFECT_TICK,
                fallback_milliseconds: 10,
            },
            UiCue::ToggleLatch | UiCue::SheetThud => Self {
                predefined: EFFECT_CLICK,
                fallback_milliseconds: 14,
            },
            UiCue::LaunchChime => Self {
                predefined: EFFECT_HEAVY_CLICK,
                fallback_milliseconds: 24,
            },
        }
    }
}

/// Whether a device of API level `sdk_int` has the predefined effects.
pub const fn has_predefined_effects(sdk_int: i32) -> bool {
    sdk_int >= PREDEFINED_EFFECTS_SDK
}

/// The cue a frame's `cues` are felt as, or `None`: the player turned haptics off (`enabled`), or
/// the frame raised no cue. Several cues in one frame are one buzz, the strongest
/// ([`UiCue::strongest`]), since the buzzes would overlap.
pub fn cue_to_buzz(cues: &[UiCue], enabled: bool) -> Option<UiCue> {
    if enabled {
        UiCue::strongest(cues)
    } else {
        None
    }
}

/// The buzz, on the Java main thread. One buzz stands for however many ticks the call carries: a
/// batch of presses in one frame is one tick under the thumb, since the buzzes would overlap.
#[cfg(target_os = "android")]
pub fn tick(app: &android_activity::AndroidApp) {
    play(app, UiCue::FocusTick);
}

/// `cue`, felt on the Java main thread ([`Haptic::of`]).
#[cfg(target_os = "android")]
pub fn play(app: &android_activity::AndroidApp, cue: UiCue) {
    let main_thread_app = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        if let Err(e) = on_main_thread(&main_thread_app, Haptic::of(cue)) {
            log::warn!("Failed to vibrate: {e}");
        }
    }));
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out raw pointers; the two casts below are the only unsafe.
fn on_main_thread(app: &android_activity::AndroidApp, haptic: Haptic) -> jni::errors::Result<()> {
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
        buzz(env, &activity, haptic)
    })
}

#[cfg(target_os = "android")]
fn buzz(
    env: &mut jni::Env,
    activity: &jni::objects::JObject,
    haptic: Haptic,
) -> jni::errors::Result<()> {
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
    let sdk_int = env
        .get_static_field(
            jni_str!("android/os/Build$VERSION"),
            jni_str!("SDK_INT"),
            jni_sig!("I"),
        )?
        .i()?;
    let effect = if has_predefined_effects(sdk_int) {
        // API 29 and up: the system's own tick, click or heavy click.
        env.call_static_method(
            jni_str!("android/os/VibrationEffect"),
            jni_str!("createPredefined"),
            jni_sig!("(I)Landroid/os/VibrationEffect;"),
            &[JValue::Int(haptic.predefined)],
        )?
        .l()?
    } else {
        // API 26 to 28 (`min_sdk_version`): a one-shot effect of the default strength.
        env.call_static_method(
            jni_str!("android/os/VibrationEffect"),
            jni_str!("createOneShot"),
            jni_sig!("(JI)Landroid/os/VibrationEffect;"),
            &[
                JValue::Long(haptic.fallback_milliseconds),
                JValue::Int(DEFAULT_AMPLITUDE),
            ],
        )?
        .l()?
    };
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

    #[test]
    fn each_cue_is_felt_as_its_predefined_effect_and_its_one_shot() {
        let felt = |cue| {
            let haptic = Haptic::of(cue);
            (haptic.predefined, haptic.fallback_milliseconds)
        };
        assert_eq!(felt(UiCue::FocusTick), (EFFECT_TICK, 10));
        assert_eq!(felt(UiCue::ToggleLatch), (EFFECT_CLICK, 14));
        assert_eq!(felt(UiCue::SheetThud), (EFFECT_CLICK, 14));
        assert_eq!(felt(UiCue::LaunchChime), (EFFECT_HEAVY_CLICK, 24));
        // The constants are the platform's own (`VibrationEffect.EFFECT_*`).
        assert_eq!((EFFECT_CLICK, EFFECT_TICK, EFFECT_HEAVY_CLICK), (0, 2, 5));
    }

    #[test]
    fn the_buzz_of_a_tick_of_the_touch_selection_is_the_focus_tick() {
        assert_eq!(
            TICK_MILLISECONDS,
            Haptic::of(UiCue::FocusTick).fallback_milliseconds
        );
    }

    #[test]
    fn the_one_shots_grow_with_the_cue() {
        for pair in UiCue::ALL.windows(2) {
            let (lighter, firmer) = (Haptic::of(pair[0]), Haptic::of(pair[1]));
            assert!(
                lighter.fallback_milliseconds <= firmer.fallback_milliseconds,
                "{pair:?}"
            );
        }
    }

    #[test]
    fn the_predefined_effects_are_for_api_29_and_up() {
        assert!(!has_predefined_effects(26), "the minimum SDK");
        assert!(!has_predefined_effects(28));
        assert!(has_predefined_effects(29));
        assert!(has_predefined_effects(35));
    }

    #[test]
    fn a_frame_is_felt_as_its_strongest_cue_and_only_with_haptics_on() {
        let frame = [UiCue::FocusTick, UiCue::SheetThud, UiCue::ToggleLatch];
        assert_eq!(cue_to_buzz(&frame, true), Some(UiCue::SheetThud));
        assert_eq!(
            cue_to_buzz(&[UiCue::LaunchChime, UiCue::SheetThud], true),
            Some(UiCue::LaunchChime)
        );
        assert_eq!(cue_to_buzz(&frame, false), None, "the player turned it off");
        assert_eq!(cue_to_buzz(&[], true), None, "nothing happened");
    }
}
