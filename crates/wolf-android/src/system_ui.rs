// crates/wolf-android/src/system_ui.rs
//! Full-screen play: the status and navigation bars hidden (sticky immersive,
//! an edge swipe shows them for a moment and they hide again) and the window
//! laid out into the display cutout on the short edges, so the game uses the
//! whole screen.
//!
//! The activity theme hides the status bar from the first frame
//! (`Cargo.toml`); the rest is set through the activity's `Window` on the
//! Java main thread ([`apply`], Android only) at start, on focus gain and on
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

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out raw pointers; the two casts below are the only unsafe.
fn on_main_thread(app: &android_activity::AndroidApp) -> jni::errors::Result<()> {
    use jni::JavaVM;
    use jni::objects::JObject;

    // SAFETY: `vm_as_ptr` is the process's `JavaVM`, valid for the process's life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
    let mut env = vm.attach_current_thread()?;
    // SAFETY: `activity_as_ptr` is a global reference the glue owns, valid while `app` is; a
    // `JObject` does not free what it wraps.
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let result = env.with_local_frame(32, |env| set_full_screen(env, &activity));
    if result.is_err() {
        // A pending Java exception would abort the next JNI call.
        let _ = env.exception_clear();
    }
    result
}

#[cfg(target_os = "android")]
fn set_full_screen(
    env: &mut jni::JNIEnv,
    activity: &jni::objects::JObject,
) -> jni::errors::Result<()> {
    use jni::objects::JValue;

    let sdk = env
        .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
        .i()?;
    let plan = Plan::for_sdk(sdk);
    let window = env
        .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
        .l()?;
    if plan.cutout {
        let params = env
            .call_method(
                &window,
                "getAttributes",
                "()Landroid/view/WindowManager$LayoutParams;",
                &[],
            )?
            .l()?;
        env.set_field(
            &params,
            "layoutInDisplayCutoutMode",
            "I",
            JValue::Int(CUTOUT_SHORT_EDGES),
        )?;
        env.call_method(
            &window,
            "setAttributes",
            "(Landroid/view/WindowManager$LayoutParams;)V",
            &[JValue::Object(&params)],
        )?;
    }
    if plan.insets_controller {
        env.call_method(
            &window,
            "setDecorFitsSystemWindows",
            "(Z)V",
            &[JValue::Bool(0)],
        )?;
        let controller = env
            .call_method(
                &window,
                "getInsetsController",
                "()Landroid/view/WindowInsetsController;",
                &[],
            )?
            .l()?;
        if controller.is_null() {
            // The decor view is not attached yet; the next focus event tries again.
            return Ok(());
        }
        let bars = env
            .call_static_method("android/view/WindowInsets$Type", "systemBars", "()I", &[])?
            .i()?;
        env.call_method(
            &controller,
            "setSystemBarsBehavior",
            "(I)V",
            &[JValue::Int(BEHAVIOR_TRANSIENT_BY_SWIPE)],
        )?;
        env.call_method(&controller, "hide", "(I)V", &[JValue::Int(bars)])?;
    } else {
        let decor = env
            .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?
            .l()?;
        env.call_method(
            &decor,
            "setSystemUiVisibility",
            "(I)V",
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
    fn the_legacy_flags_are_sticky_immersive_and_lay_out_under_the_bars() {
        assert_eq!(legacy_visibility(), 0x1706);
    }
}
