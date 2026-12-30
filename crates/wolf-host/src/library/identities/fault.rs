//! Faults the tests put in the way of the registry: a disk that refuses, or a program stopped.

use std::cell::RefCell;
use std::io;
use std::path::Path;

#[derive(Default)]
struct Faults {
    /// Steps of this kind on a path holding this text fail.
    fail: Option<(&'static str, String)>,
    /// The program stops at the step this many steps on.
    stop_in: Option<usize>,
}

thread_local! {
    static FAULTS: RefCell<Faults> = RefCell::default();
}

/// Every later `what` step on a path holding `text` fails, on this thread.
pub(super) fn fail(what: &'static str, text: &str) {
    FAULTS.with_borrow_mut(|faults| faults.fail = Some((what, text.to_owned())));
}

/// The program stops (a panic) at the step `steps` from now.
pub(super) fn stop_in(steps: usize) {
    FAULTS.with_borrow_mut(|faults| faults.stop_in = Some(steps));
}

pub(super) fn clear() {
    FAULTS.with_borrow_mut(|faults| *faults = Faults::default());
}

pub(super) fn reach(what: &str, path: &Path) -> io::Result<()> {
    let (stop, failed) = FAULTS.with_borrow_mut(|faults| {
        let stop = faults.stop_in == Some(0);
        faults.stop_in = faults.stop_in.and_then(|left| left.checked_sub(1));
        let failed = faults.fail.as_ref().is_some_and(|(kind, text)| {
            *kind == what && path.to_string_lossy().contains(text.as_str())
        });
        (stop, failed)
    });
    assert!(!stop, "stopped by the test at {what} {}", path.display());
    if failed {
        return Err(io::Error::other("no space left on the device"));
    }
    Ok(())
}
