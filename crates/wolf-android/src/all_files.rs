//! The "storage" flavour's question: is All files access granted? Built only with the `all-files`
//! feature, which `tools/package_apk.py --storage` turns on together with the
//! `MANAGE_EXTERNAL_STORAGE` permission in the manifest.
//!
//! The answer is asked each time it matters ([`SystemAccess`], an
//! [`AccessProvider`](crate::location::AccessProvider)): [`crate::location::SharedFolder`] keeps the
//! games in the public folder while it is "granted" and the app shows it in Settings.

/// The first Android release (11, API 30) that has All files access: below it the permission
/// does not exist and the answer is always "not granted".
pub const MIN_SDK: i32 = 30;

/// Whether the app may read and write all files on shared storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllFilesAccess {
    /// The player turned "Allow access to manage all files" on for the app.
    Granted,
    /// Not granted, not asked for, or the system cannot say: the restricted library root is used.
    NotGranted,
}

impl AllFilesAccess {
    /// `Granted` when the system's answer is yes.
    pub fn from_flag(granted: bool) -> Self {
        if granted {
            Self::Granted
        } else {
            Self::NotGranted
        }
    }
}

/// The access for a device on API level `sdk_int`; `is_manager` is the system's own answer
/// (`Environment.isExternalStorageManager`) and is asked only where the system has the question.
pub fn access_for_sdk(sdk_int: i32, is_manager: impl FnOnce() -> bool) -> AllFilesAccess {
    if sdk_int < MIN_SDK {
        return AllFilesAccess::NotGranted;
    }
    AllFilesAccess::from_flag(is_manager())
}

/// Asks the system whether the app has All files access. Any failure of the call (a pending Java
/// exception, no `JavaVM`) is "not granted": the app then works as the restricted build does.
#[cfg(target_os = "android")]
pub fn query(app: &android_activity::AndroidApp) -> AllFilesAccess {
    match ask_system(app) {
        Ok(access) => access,
        Err(e) => {
            log::warn!("cannot ask for All files access: {e}");
            AllFilesAccess::NotGranted
        }
    }
}

/// The system's answers, asked through JNI each time: the permission can be switched in the
/// system's settings while the app runs. The API level cannot change, so it is read once.
#[cfg(target_os = "android")]
pub struct SystemAccess {
    app: android_activity::AndroidApp,
    sdk_int: i32,
}

#[cfg(target_os = "android")]
impl SystemAccess {
    /// Creates the probe for the running activity.
    pub fn new(app: &android_activity::AndroidApp) -> Self {
        // A failure reads as an old device: the shared folder is then not used.
        let sdk_int = read_sdk_int(app).unwrap_or_else(|e| {
            log::warn!("cannot read the API level: {e}");
            0
        });
        Self {
            app: app.clone(),
            sdk_int,
        }
    }
}

#[cfg(target_os = "android")]
impl crate::location::AccessProvider for SystemAccess {
    fn sdk_int(&self) -> i32 {
        self.sdk_int
    }

    fn access(&self) -> AllFilesAccess {
        query(&self.app)
    }
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out a raw pointer; the one cast below is the only unsafe.
fn read_sdk_int(app: &android_activity::AndroidApp) -> jni::errors::Result<i32> {
    use jni::{JavaVM, jni_sig, jni_str};

    // SAFETY: `vm_as_ptr` is the process's `JavaVM`, valid for the process's life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    // A Java exception the closure leaves is cleared and becomes the error.
    vm.attach_current_thread(|env| {
        env.get_static_field(
            jni_str!("android/os/Build$VERSION"),
            jni_str!("SDK_INT"),
            jni_sig!("I"),
        )?
        .i()
    })
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out a raw pointer; the one cast below is the only unsafe.
fn ask_system(app: &android_activity::AndroidApp) -> jni::errors::Result<AllFilesAccess> {
    use jni::{JavaVM, jni_sig, jni_str};

    // SAFETY: `vm_as_ptr` is the process's `JavaVM`, valid for the process's life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    // The closure runs in a JNI frame of its own, and a Java exception it leaves is cleared and
    // becomes the error.
    vm.attach_current_thread(|env| -> jni::errors::Result<AllFilesAccess> {
        let sdk_int = env
            .get_static_field(
                jni_str!("android/os/Build$VERSION"),
                jni_str!("SDK_INT"),
                jni_sig!("I"),
            )?
            .i()?;
        // `isExternalStorageManager` is static and needs no `Context`.
        let mut failure = None;
        let access = access_for_sdk(sdk_int, || {
            match env
                .call_static_method(
                    jni_str!("android/os/Environment"),
                    jni_str!("isExternalStorageManager"),
                    jni_sig!("()Z"),
                    &[],
                )
                .and_then(|value| value.z())
            {
                Ok(granted) => granted,
                Err(e) => {
                    failure = Some(e);
                    false
                }
            }
        });
        failure.map_or(Ok(access), Err)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_is_not_asked_below_api_30() {
        let asked = std::cell::Cell::new(false);
        let access = access_for_sdk(29, || {
            asked.set(true);
            true
        });
        assert_eq!(access, AllFilesAccess::NotGranted);
        assert!(!asked.get());
    }

    #[test]
    fn from_api_30_the_systems_answer_is_the_access() {
        assert_eq!(access_for_sdk(30, || true), AllFilesAccess::Granted);
        assert_eq!(access_for_sdk(34, || false), AllFilesAccess::NotGranted);
    }
}
