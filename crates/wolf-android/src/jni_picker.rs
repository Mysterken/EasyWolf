//! The system's file picker through the Java activity (`java/`): [`JniPicker`] calls the methods
//! of `EasyWolfActivity` on the activity object, from whichever thread needs them. The picker's
//! answer is polled, not called back, so no native method is registered.
//!
//! A picked file opens as a real descriptor: the Java side hands out
//! `ParcelFileDescriptor.detachFd()`, which is the caller's to close, and [`File`] closes it. A
//! document made by the save-to dialog (`createZip`, `takeCreated`) opens for writing the same
//! way (`openOutputDocument`). The same object tells the external storage folder
//! (`externalStoragePath`) and opens the system's All files access page (`openAllFilesSettings`).

use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::path::Path;
use wolf_text::tr;

use android_activity::AndroidApp;
use jni::objects::{JObject, JString, JValue};
use jni::refs::Global;
use jni::strings::JNIStr;
use jni::{Env, JavaVM, jni_sig, jni_str};
use wolf_host::import::GameSource;
use wolf_host::picker::HomeShortcut;

use crate::picker::{Documents, Picked, Picker, source_for};

/// The process's JVM and a global reference of its own to the activity running `app`, for calls
/// from any thread.
///
/// # Errors
///
/// The JVM refuses the thread or the reference.
#[allow(unsafe_code)] // JNI hands out raw pointers; the two conversions below are the only unsafe.
pub(crate) fn activity_ref(
    app: &AndroidApp,
) -> jni::errors::Result<(JavaVM, Global<JObject<'static>>)> {
    // SAFETY: `vm_as_ptr` is the process's `JavaVM`, valid for the process's life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = vm.attach_current_thread(|env| {
        // SAFETY: `activity_as_ptr` is a global reference the glue owns, valid while `app` is
        // and on every thread; a `JObject` does not free what it wraps, and the new global
        // reference outlives it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        env.new_global_ref(&activity)
    })?;
    Ok((vm, activity))
}

/// The activity's picker methods, reached through JNI.
pub struct JniPicker {
    vm: JavaVM,
    activity: Global<JObject<'static>>,
}

impl JniPicker {
    /// The picker of the activity running `app`.
    ///
    /// # Errors
    ///
    /// The JVM refuses the thread or the reference.
    pub fn new(app: &AndroidApp) -> jni::errors::Result<Self> {
        let (vm, activity) = activity_ref(app)?;
        Ok(Self { vm, activity })
    }

    /// Runs `call` on the activity with the current thread attached to the JVM (for good: a thread
    /// that calls once calls again), in a JNI frame of its own. A Java exception is cleared (a
    /// pending one would abort the next JNI call) and becomes the error.
    fn call<R>(
        &self,
        call: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<R>,
    ) -> Result<R, String> {
        self.vm
            .attach_current_thread(|env| call(env, &self.activity))
            .map_err(|error: jni::errors::Error| error.to_string())
    }

    /// A string result; `None` for a Java null.
    fn string_result(env: &mut Env, value: JObject) -> jni::errors::Result<Option<String>> {
        if value.is_null() {
            return Ok(None);
        }
        let text = env.cast_local::<JString>(value)?;
        Ok(Some(text.try_to_string(env)?))
    }

    /// The answer the activity's method `method` (`takePicked`, `takeCreated`) holds, once.
    fn take_answer(&self, method: &JNIStr) -> Option<Picked> {
        let line = self
            .call(|env, activity| {
                let answer = env
                    .call_method(activity, method, jni_sig!("()Ljava/lang/String;"), &[])?
                    .l()?;
                Self::string_result(env, answer)
            })
            .map_err(|error| log::error!("the picker's answer was not read: {error}"))
            .ok()??;
        Picked::parse(&line)
    }

    /// Calls the activity's `method`, which takes one string and answers nothing.
    fn call_with_text(&self, method: &JNIStr, text: &str) {
        if let Err(error) = self.call(|env, activity| {
            let text = env.new_string(text)?;
            env.call_method(
                activity,
                method,
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&text)],
            )?;
            Ok(())
        }) {
            log::warn!("the activity was not told: {error}");
        }
    }

    /// The string the activity's `method` gives, if it gives one.
    fn taken_text(&self, method: &JNIStr) -> Option<String> {
        self.call(|env, activity| {
            let answer = env
                .call_method(activity, method, jni_sig!("()Ljava/lang/String;"), &[])?
                .l()?;
            Self::string_result(env, answer)
        })
        .map_err(|error| log::warn!("the activity did not answer: {error}"))
        .ok()?
    }

    /// Calls the activity's `method` with what `shortcut` shows; its answer.
    fn send_shortcut(&self, method: &JNIStr, shortcut: &HomeShortcut) -> bool {
        self.call(|env, activity| {
            let slug = env.new_string(&shortcut.slug)?;
            let title = env.new_string(&shortcut.title)?;
            // No picture is an empty array of no size.
            let (width, height, pixels) = match &shortcut.picture {
                Some((width, height, pixels)) => (*width, *height, pixels.as_slice()),
                None => (0, 0, &[][..]),
            };
            let array = env.new_int_array(pixels.len())?;
            array.set_region(env, 0, pixels)?;
            env.call_method(
                activity,
                method,
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;[III)Z"),
                &[
                    JValue::Object(&slug),
                    JValue::Object(&title),
                    JValue::Object(&array),
                    JValue::Int(i32::try_from(width).unwrap_or(0)),
                    JValue::Int(i32::try_from(height).unwrap_or(0)),
                ],
            )?
            .z()
        })
        .map_err(|error| log::warn!("the shortcut was not sent: {error}"))
        .unwrap_or(false)
    }

    /// A descriptor the Java side detached, as a file; the error when it gave -1.
    #[allow(unsafe_code)] // `from_raw_fd` is the only way to own a descriptor handed over by Java.
    fn file_from(descriptor: Result<i32, String>) -> io::Result<File> {
        let fd = descriptor.map_err(io::Error::other)?;
        if fd < 0 {
            return Err(io::Error::other("the provider would not open the file"));
        }
        // SAFETY: `detachFd` gave up ownership of `fd`: nothing else closes it, and it is open.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

impl JniPicker {
    /// True once the activity is being destroyed.
    pub(crate) fn activity_ending(&self) -> bool {
        self.call(|env, activity| {
            env.call_method(activity, jni_str!("isEnding"), jni_sig!("()Z"), &[])?
                .z()
        })
        .unwrap_or(false)
    }
}

impl Picker for JniPicker {
    fn can_pin_shortcuts(&self) -> bool {
        self.call(|env, activity| {
            env.call_method(activity, jni_str!("canPinShortcuts"), jni_sig!("()Z"), &[])?
                .z()
        })
        .unwrap_or(false)
    }

    fn pin_shortcut(&self, shortcut: &HomeShortcut) -> bool {
        self.send_shortcut(jni_str!("pinShortcut"), shortcut)
    }

    fn pinned_shortcuts(&self) -> Vec<String> {
        self.taken_text(jni_str!("pinnedShortcuts"))
            .map(|lines| lines.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn refresh_shortcut(&self, shortcut: &HomeShortcut) {
        self.send_shortcut(jni_str!("refreshShortcut"), shortcut);
    }

    fn disable_shortcut(&self, slug: &str, message: &str) {
        if let Err(error) = self.call(|env, activity| {
            let (slug, message) = (env.new_string(slug)?, env.new_string(message)?);
            env.call_method(
                activity,
                jni_str!("disableShortcut"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&slug), JValue::Object(&message)],
            )?;
            Ok(())
        }) {
            log::warn!("the shortcut was not turned off: {error}");
        }
    }

    fn take_shortcut(&self) -> Option<String> {
        self.taken_text(jni_str!("takeShortcut"))
    }

    fn ask_switch_game(&self, message: &str, leave: &str, stay: &str) {
        if let Err(error) = self.call(|env, activity| {
            let message = env.new_string(message)?;
            let (leave, stay) = (env.new_string(leave)?, env.new_string(stay)?);
            env.call_method(
                activity,
                jni_str!("askSwitchGame"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                &[
                    JValue::Object(&message),
                    JValue::Object(&leave),
                    JValue::Object(&stay),
                ],
            )?;
            Ok(())
        }) {
            log::warn!("the question was not asked: {error}");
        }
    }

    fn take_switch_answer(&self) -> Option<bool> {
        self.taken_text(jni_str!("takeSwitchAnswer"))
            .map(|answer| answer == "leave")
    }

    fn dismiss_switch_question(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(
                activity,
                jni_str!("dismissSwitchQuestion"),
                jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        }) {
            log::warn!("the question was not taken down: {error}");
        }
    }

    fn show_toast(&self, message: &str) {
        self.call_with_text(jni_str!("showToast"), message);
    }

    fn set_orientation_rule(&self, auto_rotate_off: i32, auto_rotate_on: i32) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(
                activity,
                jni_str!("setOrientationRule"),
                jni_sig!("(II)V"),
                &[JValue::Int(auto_rotate_off), JValue::Int(auto_rotate_on)],
            )?;
            Ok(())
        }) {
            log::error!("the orientation was not set: {error}");
        }
    }

    fn pick_folder(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(activity, jni_str!("pickFolder"), jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            log::error!("the folder picker did not start: {error}");
        }
    }

    fn pick_file(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(activity, jni_str!("pickFile"), jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            log::error!("the file picker did not start: {error}");
        }
    }

    fn pick_soundfont(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(activity, jni_str!("pickSoundFont"), jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            log::error!("the SoundFont picker did not start: {error}");
        }
    }

    fn pick_image(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(activity, jni_str!("pickImage"), jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            log::error!("the image picker did not start: {error}");
        }
    }

    fn can_open_url(&self) -> bool {
        true
    }

    fn can_fetch_release(&self) -> bool {
        // The default build holds no network permission: it opens links but never asks GitHub.
        self.call(|env, activity| {
            env.call_method(activity, jni_str!("canFetchRelease"), jni_sig!("()Z"), &[])?
                .z()
        })
        .unwrap_or(false)
    }

    fn open_url(&self, url: &str) {
        if let Err(error) = self.call(|env, activity| {
            let url = env.new_string(url)?;
            env.call_method(
                activity,
                jni_str!("openUrl"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&url)],
            )?;
            Ok(())
        }) {
            log::error!("the link did not open: {error}");
        }
    }

    fn share_text(&self, subject: &str, text: &str) -> bool {
        self.call(|env, activity| {
            let subject = env.new_string(subject)?;
            let text = env.new_string(text)?;
            env.call_method(
                activity,
                jni_str!("shareText"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&subject), JValue::Object(&text)],
            )?;
            Ok(())
        })
        .map_err(|error| log::error!("the share sheet did not open: {error}"))
        .is_ok()
    }

    fn fetch_latest_release(&self) -> Option<String> {
        self.call(|env, activity| {
            let address = env.new_string(wolf_host::update_check::LATEST_RELEASE_API)?;
            let agent = env.new_string(wolf_host::update_check::USER_AGENT)?;
            let answer = env
                .call_method(
                    activity,
                    jni_str!("fetchLatestRelease"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&address), JValue::Object(&agent)],
                )?
                .l()?;
            Self::string_result(env, answer)
        })
        .map_err(|error| log::warn!("the latest release was not asked: {error}"))
        .ok()?
    }

    fn show_job_notification(
        &self,
        id: u32,
        title: &str,
        status: &str,
        progress: u32,
        max: u32,
        ongoing: bool,
    ) {
        let clamp = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
        if let Err(error) = self.call(|env, activity| {
            let (title, status) = (env.new_string(title)?, env.new_string(status)?);
            let channel = env.new_string(tr::messages_background_tasks())?;
            let about = env.new_string(tr::messages_progress_of_game_imports_and())?;
            env.call_method(
                activity,
                jni_str!("showJobNotification"),
                jni_sig!("(ILjava/lang/String;Ljava/lang/String;IIZLjava/lang/String;Ljava/lang/String;)V"),
                &[
                    JValue::Int(clamp(id)),
                    JValue::Object(&title),
                    JValue::Object(&status),
                    JValue::Int(clamp(progress)),
                    JValue::Int(clamp(max)),
                    JValue::Bool(ongoing),
                    JValue::Object(&channel),
                    JValue::Object(&about),
                ],
            )?;
            Ok(())
        }) {
            log::warn!("the notification was not posted: {error}");
        }
    }

    fn cancel_job_notification(&self, id: u32) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(
                activity,
                jni_str!("cancelJobNotification"),
                jni_sig!("(I)V"),
                &[JValue::Int(i32::try_from(id).unwrap_or(i32::MAX))],
            )?;
            Ok(())
        }) {
            log::warn!("the notification was not cancelled: {error}");
        }
    }

    fn acquire_wake_lock(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(activity, jni_str!("acquireWakeLock"), jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            log::warn!("the wake lock was not acquired: {error}");
        }
    }

    fn release_wake_lock(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(activity, jni_str!("releaseWakeLock"), jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            log::warn!("the wake lock was not released: {error}");
        }
    }

    fn ensure_notification_permission(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(
                activity,
                jni_str!("ensureNotificationPermission"),
                jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        }) {
            log::warn!("the notification permission was not asked: {error}");
        }
    }

    fn take_picked(&self) -> Option<Picked> {
        self.take_answer(jni_str!("takePicked"))
    }

    fn create_zip(&self, suggested_name: &str) {
        if let Err(error) = self.call(|env, activity| {
            let name = env.new_string(suggested_name)?;
            env.call_method(
                activity,
                jni_str!("createZip"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&name)],
            )?;
            Ok(())
        }) {
            log::error!("the save-to dialog did not start: {error}");
        }
    }

    fn take_created(&self) -> Option<Picked> {
        self.take_answer(jni_str!("takeCreated"))
    }

    fn open_output_document(&self, uri: &str) -> io::Result<File> {
        Self::file_from(self.call(|env, activity| {
            let uri = env.new_string(uri)?;
            env.call_method(
                activity,
                jni_str!("openOutputDocument"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[JValue::Object(&uri)],
            )?
            .i()
        }))
    }

    fn utc_offset_seconds(&self, unix: i64) -> i32 {
        self.call(|env, activity| {
            env.call_method(
                activity,
                jni_str!("utcOffsetSeconds"),
                jni_sig!("(J)I"),
                &[JValue::Long(unix)],
            )?
            .i()
        })
        .unwrap_or(0)
    }

    fn open_source<'a>(&'a self, picked: &Picked) -> Result<Box<dyn GameSource + 'a>, String> {
        source_for(self, picked)
    }

    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        let path = dir.to_string_lossy().into_owned();
        let free = self
            .call(|env, activity| {
                let path = env.new_string(&path)?;
                env.call_method(
                    activity,
                    jni_str!("freeBytes"),
                    jni_sig!("(Ljava/lang/String;)J"),
                    &[JValue::Object(&path)],
                )?
                .j()
            })
            .ok()?;
        u64::try_from(free).ok()
    }

    fn external_storage_path(&self) -> Option<String> {
        let path = self
            .call(|env, activity| {
                let path = env
                    .call_method(
                        activity,
                        jni_str!("externalStoragePath"),
                        jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                Self::string_result(env, path)
            })
            .map_err(|error| log::error!("the external storage folder was not asked: {error}"))
            .ok()??;
        // The Java side answers "" when the system names none.
        (!path.is_empty()).then_some(path)
    }

    fn open_all_files_settings(&self) {
        if let Err(error) = self.call(|env, activity| {
            env.call_method(
                activity,
                jni_str!("openAllFilesSettings"),
                jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        }) {
            log::error!("the All files access page did not open: {error}");
        }
    }
}

impl Documents for JniPicker {
    fn list_tree(&self, tree_uri: &str) -> Result<String, String> {
        self.call(|env, activity| {
            let uri = env.new_string(tree_uri)?;
            let listing = env
                .call_method(
                    activity,
                    jni_str!("listTree"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&uri)],
                )?
                .l()?;
            Self::string_result(env, listing)
        })?
        .ok_or_else(|| tr::messages_the_folder_could_not_be().to_owned())
    }

    fn open_tree_document(&self, tree_uri: &str, id: &str) -> io::Result<File> {
        Self::file_from(self.call(|env, activity| {
            let (tree, id) = (env.new_string(tree_uri)?, env.new_string(id)?);
            env.call_method(
                activity,
                jni_str!("openTreeDocument"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)I"),
                &[JValue::Object(&tree), JValue::Object(&id)],
            )?
            .i()
        }))
    }

    fn open_document(&self, uri: &str) -> io::Result<File> {
        if let Some(opened) = crate::picker::open_local_path(uri) {
            return opened;
        }
        Self::file_from(self.call(|env, activity| {
            let uri = env.new_string(uri)?;
            env.call_method(
                activity,
                jni_str!("openDocument"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[JValue::Object(&uri)],
            )?
            .i()
        }))
    }
}
