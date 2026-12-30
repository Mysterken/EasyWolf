//! The keyboard libraries the window system code loads while it runs under X11. It ends with a
//! panic when they are absent, so they are looked for before the window is created.

/// The library of [`use_x11`] that cannot be loaded, if any. The X11 one is tried first: it is
/// the one a desktop may lack, and its package brings the other.
#[cfg(target_os = "linux")]
fn missing_library() -> Option<&'static str> {
    if xkbcommon_dl::x11::xkbcommon_x11_option().is_none() {
        Some("libxkbcommon-x11.so.0")
    } else if xkbcommon_dl::xkbcommon_option().is_none() {
        Some("libxkbcommon.so.0")
    } else {
        None
    }
}

/// Whether to ask for an X11 window: when there is an X server (`x_server`) and the libraries
/// load. Without them a Wayland session (`wayland`) still opens its own window.
///
/// # Errors
///
/// A library is missing and only X11 is there: the message to show.
fn choose(x_server: bool, wayland: bool, missing: Option<&str>) -> Result<bool, String> {
    match missing {
        _ if !x_server => Ok(false),
        None => Ok(true),
        Some(_) if wayland => Ok(false),
        Some(library) => Err(format!(
            "EasyWolf cannot open its window: the library {library} could not be loaded. \
             Install the package libxkbcommon-x11-0 (Debian, Ubuntu) or libxkbcommon-x11 \
             (Fedora, Arch), then start EasyWolf again."
        )),
    }
}

/// [`choose`] for this session, read from its environment.
#[cfg(target_os = "linux")]
pub(crate) fn use_x11() -> Result<bool, String> {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let x_server = set("DISPLAY");
    let missing = if x_server { missing_library() } else { None };
    choose(
        x_server,
        set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"),
        missing,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const LIBRARY: &str = "libxkbcommon-x11.so.0";

    #[test]
    fn x11_is_asked_for_when_there_is_a_server_and_the_library() {
        assert_eq!(choose(true, false, None), Ok(true));
        assert_eq!(choose(true, true, None), Ok(true));
        assert_eq!(choose(false, true, None), Ok(false));
        assert_eq!(choose(false, false, None), Ok(false));
    }

    #[test]
    fn a_wayland_session_starts_without_the_x11_library() {
        assert_eq!(choose(true, true, Some(LIBRARY)), Ok(false));
        assert_eq!(choose(false, true, Some(LIBRARY)), Ok(false));
    }

    #[test]
    fn an_x11_session_without_the_library_is_told_what_to_install() {
        let message = choose(true, false, Some(LIBRARY)).unwrap_err();
        for name in [LIBRARY, "libxkbcommon-x11-0", "Fedora", "Arch"] {
            assert!(message.contains(name), "{name} not in: {message}");
        }
    }
}
