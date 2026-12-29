//! Full-screen play: the status and navigation bars hidden (sticky immersive,
//! an edge swipe shows them for a moment and they hide again) and the window
//! laid out into the display cutout on the short edges, so the game uses the
//! whole screen.
//!
//! The activity theme hides the status bar from the first frame
//! (`Cargo.toml`); the rest is set through the activity's `Window` on the
//! Java main thread (`apply`, Android only) at start, on focus gain and on
//! resume, because the system shows the bars again when the app is in the
//! background, and a folded or rotated screen lays them out afresh. What
//! to call depends on the API level ([`Plan`]); the window needs no inset
//! handling in the game: its size is the display's and touches are in
//! window pixels.

/// `Build.VERSION_CODES.P`: `layoutInDisplayCutoutMode` exists.
pub const API_CUTOUT: i32 = 28;
/// `Build.VERSION_CODES.R`: `Window.getInsetsController` exists, and
/// `View.setSystemUiVisibility` is deprecated.
pub const API_INSETS_CONTROLLER: i32 = 30;

/// `LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES`.
pub const CUTOUT_SHORT_EDGES: i32 = 1;
/// `WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE`: hidden
/// bars come back for a moment on an edge swipe (and do not take the swipe).
pub const BEHAVIOR_TRANSIENT_BY_SWIPE: i32 = 2;

/// `WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON`: the screen does not dim or sleep while the
/// window is shown.
pub const FLAG_KEEP_SCREEN_ON: i32 = 0x0000_0080;

/// What to do on a device of one API level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Lay the window out in the cutout area.
    pub cutout: bool,
    /// Hide the bars through the window insets controller; else through
    /// the legacy system UI visibility flags ([`legacy_visibility`]).
    pub insets_controller: bool,
}

impl Plan {
    /// The calls for a device at API level `sdk`.
    pub fn for_sdk(sdk: i32) -> Self {
        Self {
            cutout: sdk >= API_CUTOUT,
            insets_controller: sdk >= API_INSETS_CONTROLLER,
        }
    }
}

/// The `View.setSystemUiVisibility` flags of sticky immersive full screen:
/// `LAYOUT_STABLE | LAYOUT_HIDE_NAVIGATION | LAYOUT_FULLSCREEN |
/// HIDE_NAVIGATION | FULLSCREEN | IMMERSIVE_STICKY`.
pub const fn legacy_visibility() -> i32 {
    0x0100 | 0x0200 | 0x0400 | 0x0002 | 0x0004 | 0x1000
}

/// Hides the system bars and lays the window out in the cutout area, on the
/// Java main thread (the view hierarchy may only be touched there). A call
/// that fails is logged and leaves the screen as it was; the activity theme
/// has already hidden the status bar.
#[cfg(target_os = "android")]
pub fn apply(app: &android_activity::AndroidApp) {
    let main_thread_app = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        if let Err(e) = on_main_thread(&main_thread_app) {
            log::warn!("Failed to hide the system bars: {e}");
        }
    }));
}

/// Keeps the screen on (`on`) or lets it sleep as the system decides, through the window's
/// `FLAG_KEEP_SCREEN_ON`, on the Java main thread. A call that fails is logged and leaves the
/// flag as it was.
#[cfg(target_os = "android")]
pub fn set_keep_screen_on(app: &android_activity::AndroidApp, on: bool) {
    let main_thread_app = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        let result = with_activity(&main_thread_app, |env, activity| {
            set_window_flag(env, activity, FLAG_KEEP_SCREEN_ON, on)
        });
        if let Err(e) = result {
            log::warn!("Failed to set the keep-screen-on flag: {e}");
        }
    }));
}

#[cfg(target_os = "android")]
fn on_main_thread(app: &android_activity::AndroidApp) -> jni::errors::Result<()> {
    with_activity(app, set_full_screen)
}

/// How far the display cutout or the status bar in it reaches down from the window's top, in
/// pixels: what the island hangs below. 0 where the window has no cutout, before Android 9, and
/// when it cannot be asked (which is logged).
#[cfg(target_os = "android")]
pub fn safe_inset_top(app: &android_activity::AndroidApp) -> u32 {
    let mut top = 0;
    if let Err(e) = with_activity(app, |env, activity| {
        top = cutout_top(env, activity)?;
        Ok(())
    }) {
        log::warn!("Failed to read the display cutout: {e}");
    }
    u32::try_from(top).unwrap_or(0)
}

/// `getWindow().getDecorView().getRootWindowInsets().getDisplayCutout().getSafeInsetTop()`.
#[cfg(target_os = "android")]
fn cutout_top(env: &mut jni::Env, activity: &jni::objects::JObject) -> jni::errors::Result<i32> {
    use jni::{jni_sig, jni_str};

    let sdk = env
        .get_static_field(
            jni_str!("android/os/Build$VERSION"),
            jni_str!("SDK_INT"),
            jni_sig!("I"),
        )?
        .i()?;
    if !Plan::for_sdk(sdk).cutout {
        return Ok(0);
    }
    let window = env
        .call_method(
            activity,
            jni_str!("getWindow"),
            jni_sig!("()Landroid/view/Window;"),
            &[],
        )?
        .l()?;
    let decor = env
        .call_method(
            &window,
            jni_str!("getDecorView"),
            jni_sig!("()Landroid/view/View;"),
            &[],
        )?
        .l()?;
    let insets = env
        .call_method(
            &decor,
            jni_str!("getRootWindowInsets"),
            jni_sig!("()Landroid/view/WindowInsets;"),
            &[],
        )?
        .l()?;
    if insets.is_null() {
        return Ok(0);
    }
    let cutout = env
        .call_method(
            &insets,
            jni_str!("getDisplayCutout"),
            jni_sig!("()Landroid/view/DisplayCutout;"),
            &[],
        )?
        .l()?;
    if cutout.is_null() {
        return Ok(0);
    }
    env.call_method(&cutout, jni_str!("getSafeInsetTop"), jni_sig!("()I"), &[])?
        .i()
}

/// Runs `body` on the activity, in a JNI frame of its own.
#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out raw pointers; the two casts below are the only unsafe.
fn with_activity(
    app: &android_activity::AndroidApp,
    body: impl FnOnce(&mut jni::Env, &jni::objects::JObject) -> jni::errors::Result<()>,
) -> jni::errors::Result<()> {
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
        body(env, &activity)
    })
}

/// `Window.addFlags(flag)` (`on`) or `Window.clearFlags(flag)` of the activity's window.
#[cfg(target_os = "android")]
fn set_window_flag(
    env: &mut jni::Env,
    activity: &jni::objects::JObject,
    flag: i32,
    on: bool,
) -> jni::errors::Result<()> {
    use jni::objects::JValue;
    use jni::{jni_sig, jni_str};

    let window = env
        .call_method(
            activity,
            jni_str!("getWindow"),
            jni_sig!("()Landroid/view/Window;"),
            &[],
        )?
        .l()?;
    let method = if on {
        jni_str!("addFlags")
    } else {
        jni_str!("clearFlags")
    };
    env.call_method(&window, method, jni_sig!("(I)V"), &[JValue::Int(flag)])?;
    Ok(())
}

#[cfg(target_os = "android")]
fn set_full_screen(
    env: &mut jni::Env,
    activity: &jni::objects::JObject,
) -> jni::errors::Result<()> {
    use jni::objects::JValue;
    use jni::{jni_sig, jni_str};

    let sdk = env
        .get_static_field(
            jni_str!("android/os/Build$VERSION"),
            jni_str!("SDK_INT"),
            jni_sig!("I"),
        )?
        .i()?;
    let plan = Plan::for_sdk(sdk);
    let window = env
        .call_method(
            activity,
            jni_str!("getWindow"),
            jni_sig!("()Landroid/view/Window;"),
            &[],
        )?
        .l()?;
    if plan.cutout {
        let params = env
            .call_method(
                &window,
                jni_str!("getAttributes"),
                jni_sig!("()Landroid/view/WindowManager$LayoutParams;"),
                &[],
            )?
            .l()?;
        env.set_field(
            &params,
            jni_str!("layoutInDisplayCutoutMode"),
            jni_sig!("I"),
            JValue::Int(CUTOUT_SHORT_EDGES),
        )?;
        env.call_method(
            &window,
            jni_str!("setAttributes"),
            jni_sig!("(Landroid/view/WindowManager$LayoutParams;)V"),
            &[JValue::Object(&params)],
        )?;
    }
    if plan.insets_controller {
        env.call_method(
            &window,
            jni_str!("setDecorFitsSystemWindows"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(false)],
        )?;
        let controller = env
            .call_method(
                &window,
                jni_str!("getInsetsController"),
                jni_sig!("()Landroid/view/WindowInsetsController;"),
                &[],
            )?
            .l()?;
        if controller.is_null() {
            // The decor view is not attached yet; the next focus event tries again.
            return Ok(());
        }
        let bars = env
            .call_static_method(
                jni_str!("android/view/WindowInsets$Type"),
                jni_str!("systemBars"),
                jni_sig!("()I"),
                &[],
            )?
            .i()?;
        env.call_method(
            &controller,
            jni_str!("setSystemBarsBehavior"),
            jni_sig!("(I)V"),
            &[JValue::Int(BEHAVIOR_TRANSIENT_BY_SWIPE)],
        )?;
        env.call_method(
            &controller,
            jni_str!("hide"),
            jni_sig!("(I)V"),
            &[JValue::Int(bars)],
        )?;
    } else {
        let decor = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        env.call_method(
            &decor,
            jni_str!("setSystemUiVisibility"),
            jni_sig!("(I)V"),
            &[JValue::Int(legacy_visibility())],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_oldest_supported_level_uses_the_legacy_flags_and_no_cutout() {
        // min_sdk_version is 26.
        assert_eq!(
            Plan::for_sdk(26),
            Plan {
                cutout: false,
                insets_controller: false
            }
        );
        assert!(!Plan::for_sdk(27).cutout);
    }

    #[test]
    fn the_cutout_comes_with_android_9_and_the_insets_controller_with_android_11() {
        assert_eq!(
            Plan::for_sdk(28),
            Plan {
                cutout: true,
                insets_controller: false
            }
        );
        assert!(!Plan::for_sdk(29).insets_controller);
        assert_eq!(
            Plan::for_sdk(30),
            Plan {
                cutout: true,
                insets_controller: true
            }
        );
        assert_eq!(Plan::for_sdk(34), Plan::for_sdk(30));
    }

    #[test]
    fn the_keep_screen_on_flag_is_the_window_managers() {
        assert_eq!(FLAG_KEEP_SCREEN_ON, 0x80);
    }

    #[test]
    fn the_legacy_flags_are_sticky_immersive_and_lay_out_under_the_bars() {
        assert_eq!(legacy_visibility(), 0x1706);
    }
}
