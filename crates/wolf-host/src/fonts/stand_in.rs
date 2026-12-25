//! The font that stands in for Segoe UI where a host is not expected to have it.

use wolf_core::CompatProfile;

use super::*;

/// The family of the face [`segoe_ui_stand_in`] gives.
pub(super) const SEGOE_UI_STAND_IN_FAMILY: &str = "EasyWolf UI";

/// The font that stands in for Segoe UI where the system is not expected to have it: Selawik,
/// which has Segoe UI's metrics, as the menus ship it. It lacks Greek, Cyrillic, Japanese and
/// more, which the face the slot would otherwise take draws. It has one weight and no italic.
#[cfg(any(test, not(any(windows, target_os = "android"))))]
pub(super) const SEGOE_UI_STAND_IN: &[u8] =
    include_bytes!("../../../wolf-ui/fonts/EasyWolfUI-Regular.ttf");

/// [`SEGOE_UI_STAND_IN`] on Linux, macOS and the web; none on Windows and Android, which keep
/// choosing among their own fonts.
#[cfg(not(any(windows, target_os = "android")))]
pub(super) fn segoe_ui_stand_in() -> Option<&'static [u8]> {
    Some(SEGOE_UI_STAND_IN)
}

#[cfg(any(windows, target_os = "android"))]
pub(super) fn segoe_ui_stand_in() -> Option<&'static [u8]> {
    None
}

/// Whether `slot` named `name` asks for Segoe UI, in a weight up to the primary font's, and
/// neither the game nor any of `libraries` has it. A bold or italic face is left to the usual
/// choice, which may have a real one.
fn asks_for_missing_segoe_ui<S: FaceSource + ?Sized>(
    slot: usize,
    name: &str,
    game: &FontLibrary,
    libraries: &[&S],
    compat: &CompatProfile,
) -> bool {
    const SEGOE_UI: &str = "Segoe UI";
    let has = |family: &str| {
        libraries
            .iter()
            .any(|source| source.library().find(family).is_some())
    };
    let name = name.trim();
    if name.is_empty() {
        // A sub-font the runtime fills in takes the first family of its table that is there.
        return slot != 0
            && compat.empty_sub_font_default
            && default_ui_families(compat.font_language)
                .iter()
                .find(|&&family| family == SEGOE_UI || has(family))
                .is_some_and(|&family| family == SEGOE_UI && !has(family));
    }
    let (base, weight) = normalize_variant(name)
        .unwrap_or_else(|| (name, slot_target_weight(slot, name, DEFAULT_UI_FONT_WEIGHT)));
    family_key(base) == family_key(SEGOE_UI)
        && weight <= DEFAULT_UI_FONT_WEIGHT
        && !has(SEGOE_UI)
        && game.find_by_file_or_full_name(SEGOE_UI, weight).is_none()
}

/// Puts the stand-in `bytes` over the face of `slot`, if `name` asks for an absent Segoe UI.
pub(super) fn cover_slot<S: FaceSource + ?Sized>(
    engine: &mut FontEngine,
    bytes: &[u8],
    slot: usize,
    name: &str,
    game: &FontLibrary,
    libraries: &[&S],
    compat: &CompatProfile,
) -> bool {
    asks_for_missing_segoe_ui(slot, name, game, libraries, compat)
        && engine.cover_with_stand_in(slot, bytes).is_ok()
}

/// [`cover_slot`] for the default UI font named `name`.
pub(super) fn cover_default_ui(
    engine: &mut FontEngine,
    name: &str,
    game: &FontLibrary,
    host: Option<HostFonts>,
    compat: &CompatProfile,
) {
    let Some(bytes) = segoe_ui_stand_in() else {
        return;
    };
    let libraries: Vec<&FontLibrary> = std::iter::once(game)
        .chain(host.map(|host| host()))
        .collect();
    if asks_for_missing_segoe_ui(1, name, game, &libraries, compat) {
        // A stand-in that does not load leaves the face found.
        let _ = engine.cover_default_ui_with_stand_in(bytes);
    }
}
