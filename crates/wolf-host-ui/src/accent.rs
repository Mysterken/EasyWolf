// crates/wolf-host-ui/src/accent.rs
//! How the three interfaces of the crate take a pack's accent colour (`[branding] accent_color`):
//! the Slint modal through its `Pal` global, the built-in overlay and the Quick Actions pill
//! through the colours they draw.
//!
//! An accent is the creator's to choose, but a thin line, an icon or a label drawn in it must stay
//! visible on the surface behind it: [`readable_on`] is the test, and a front that cannot show the
//! accent legibly keeps its own colour instead of a guess.

use wolf_host::pack_config::{RgbColor, SettingsPolicy};
use wolf_render::Color;

/// The least WCAG contrast ratio an accent has against a surface to be drawn on it as a line, an
/// icon or a label (the 3:1 of non-text content).
pub(crate) const MIN_CONTRAST: f64 = 3.0;

/// The surface of the Slint modal in its obsidian theme (`Pal.bg`).
pub(crate) const MODAL_DARK: RgbColor = RgbColor::new(0x08, 0x09, 0x0c);
/// The surface of the Slint modal in its daylight theme (`Pal.bg`).
pub(crate) const MODAL_LIGHT: RgbColor = RgbColor::new(0xf3, 0xf4, 0xf8);

/// The accent `policy`'s manifest names, if any.
pub(crate) fn of(policy: &SettingsPolicy) -> Option<RgbColor> {
    policy.branding().accent_color
}

/// Whether `accent` is legible as a line, an icon or a label on `surface`.
pub(crate) fn readable_on(accent: RgbColor, surface: RgbColor) -> bool {
    accent.contrast_ratio(&surface) >= MIN_CONTRAST
}

/// `colour` as a canvas colour, opaque.
pub(crate) fn canvas(colour: RgbColor) -> Color {
    Color::rgb(colour.r, colour.g, colour.b)
}

/// `colour` with every channel scaled by `percent` (at most 100): a deeper shade of it.
pub(crate) fn shade(colour: RgbColor, percent: u16) -> RgbColor {
    let scale = |channel: u8| {
        let value = u16::from(channel) * percent.min(100) / 100;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    RgbColor::new(scale(colour.r), scale(colour.g), scale(colour.b))
}
