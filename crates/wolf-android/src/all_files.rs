// crates/wolf-android/src/all_files.rs
//! The "storage" flavour's question: is All files access granted? Built only with the `all-files`
//! feature, which `tools/package_apk.py --storage` turns on together with the
//! `MANAGE_EXTERNAL_STORAGE` permission in the manifest.
//!
//! Step 1 only asks. The app keeps the library root of the restricted build whatever the answer
//! ([`crate::files::library_root`]) and shows nothing extra: the answer is logged. Using the
//! public folder is a later step.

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

#[cfg(target_os = "android")]
#[allow(unsafe_code)] // JNI hands out a raw pointer; the one cast below is the only unsafe.
fn ask_system(app: &android_activity::AndroidApp) -> jni::errors::Result<AllFilesAccess> {
    use jni::JavaVM;

    // SAFETY: `vm_as_ptr` is the process's `JavaVM`, valid for the process's life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
    let mut env = vm.attach_current_thread()?;
    let result = env.with_local_frame(8, |env| -> jni::errors::Result<AllFilesAccess> {
        let sdk_int = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?;
        // `isExternalStorageManager` is static and needs no `Context`.
        let mut failure = None;
        let access = access_for_sdk(sdk_int, || {
            match env
                .call_static_method(
                    "android/os/Environment",
                    "isExternalStorageManager",
                    "()Z",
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
    });
    if result.is_err() {
        // A pending Java exception would abort the next JNI call.
        let _ = env.exception_clear();
    }
    result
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
