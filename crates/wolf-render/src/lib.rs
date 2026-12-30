//! `EasyWolf` software renderer: tilemaps, character sprites and the camera,
//! composited into a platform-agnostic [`FrameBuffer`]; text is rasterized
//! from TrueType / OpenType fonts by [`FontEngine`].
//!
//! Pipeline position: `wolf-parsers` -> `wolf-core` -> `wolf-render` / `wolf-host`. The crate
//! reads the maps and tilesets `wolf-parsers` decodes and the state `wolf-core` simulates, and
//! produces RGBA pixels; `wolf-host` presents them and the frontends (`wolf-desktop`,
//! `wolf-web`, `wolf-android`) put them on a screen. Nothing here opens a window or touches a
//! platform API.
//!
//! # Subsystems
//!
//! - Surfaces and primitives: [`framebuffer`] ([`FrameBuffer`]), [`texture`] ([`Texture`],
//!   [`Rect`]), [`color`] ([`Color`]) and [`camera`] ([`Camera2D`]).
//! - The map frame: [`scene`] ([`Scene`], [`render_scene`]) composites [`panorama`], [`tilemap`],
//!   [`entity`] and [`sprite`] characters, [`fog`], and [`picture`] layers.
//! - Screen effects: [`tone`], [`transition`] and [`zoom`].
//! - Hardware rendering: [`gpu`] turns the same scene pieces into batched GPU
//!   quads and full-screen effects; its `wgpu` renderer is behind the `gpu` feature, and the CPU
//!   rasterizer stays the oracle it is tested against.
//! - Text and windows: [`font_engine`] ([`FontEngine`]), [`bitmap_strike`], [`text_layout`]
//!   ([`TextLayout`]) and [`dialog`] (message and choice windows).
//! - Diagnostics: [`diagnostic_hud`] ([`DiagnosticHud`]), [`overlay`] and [`debug_overlay`], and
//!   the [`tap_ring`] pulse marking a tap target.
//! - [`typography_constants`] holds the calibrated typography corrections.

// The workspace level is `deny`; this crate has no exception and `forbid` keeps it that way.
#![forbid(unsafe_code)]
// Every public item of the library is documented; test code and `test-support` fixtures are outside
// the guard.
#![cfg_attr(not(any(test, feature = "test-support")), deny(missing_docs))]
// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

pub mod attached;
pub mod bitmap_strike;
pub mod camera;
pub mod color;
pub mod debug_overlay;
pub mod diagnostic_hud;
pub mod dialog;
pub mod entity;
pub mod error;
pub mod fog;
pub mod font;
mod font_data;
pub mod font_engine;
pub mod font_face;
pub mod framebuffer;
pub mod gpu;
pub mod overlay;
pub mod panorama;
mod parallel;
pub mod picture;
pub mod scene;
mod scratch;
pub mod screen_mask;
pub mod sprite;
pub mod tap_ring;
pub mod text_layout;
pub mod texture;
pub mod tilemap;
pub mod tone;
pub mod transition;
/// Tuning constants emitted by the typography calibrator; all zero means "no correction".
pub mod typography_constants;
pub mod yuv;
pub mod zoom;

#[cfg(test)]
mod cff2_glyphs;
#[cfg(any(test, feature = "test-support"))]
pub mod test_font;
#[cfg(test)]
mod test_support;

pub use attached::{AttachView, AttachedPictures};
pub use camera::Camera2D;
pub use color::Color;
pub use diagnostic_hud::{
    AudioLevels, AudioStatus, AudioTelemetry, DiagnosticHud, HudCell, HudKey, HudPanel, HudPress,
    HudRow, HudSnapshot, HudTab, HudTone, HudView, MemoryStats, PacingHud, PerfStats, PhaseTimes,
    StreamProgress, StreamState,
};
pub use dialog::{
    ChoiceFade, ChoiceLayout, ChoiceLook, ChoicePart, ChoicePlacement, ContinueIconPlacement,
    ContinueIconState, ContinueLook, CursorLook, CursorPulse, DialogLayout, EntryColors,
    MessageOrigin, Preedit, WindowSkin, WindowStyle, choice_cursor_box, choice_cursor_image,
    choice_image_widths, continue_icon_position, message_window_rect, render_choices,
    render_choices_colored, render_choices_part, render_choices_with_images, render_dialog,
    render_key_input_at, render_message, render_text_entry, wrap_text,
};
pub use entity::{
    EntityGraphic, RenderEntity, Shadow, SheetOverlays, depth_sorted, event_entities,
    event_entities_indexed, event_entities_into, shadow_texture, wrap_into_view,
};
pub use error::RenderError;
pub use fog::{Fog, render_fog};
pub use font::GLYPH_SIZE;
pub use font_data::{FontData, FontInput};
#[cfg(feature = "mem-stats")]
pub use font_engine::FontMemory;
pub use font_engine::{
    DEFAULT_BASE_FONT_SIZE, DEFAULT_THRESHOLD, FONT_SLOTS, FontEngine, FontReader, PictureText,
};
pub use font_face::{FaceError, FontFace, GlyphBitmap, Hinting};
pub use framebuffer::FrameBuffer;
pub use overlay::{
    FacePaint, HudBounds, HudCorner, HudMode, HudStats, OverlayCanvas, Segment, VectorIcon,
    effective_target_fps, face_advance, face_text, face_text_width, fps_color, hud_bounds,
    micros_as_ms, render_hud, text_width, ui_scale,
};
pub use panorama::{Panorama, render_panorama};
pub use picture::{
    BUILD_AFTER_REQUESTS, BilinearCache, CroppedLayer, FilteredTextureCache, InlineImages,
    PictureBakes, PictureLayer, PictureOrder, PictureSlot, TextPictureCache, render_pictures,
    render_pictures_scaled, text_size,
};
pub use scene::{
    PictureStack, Scene, SceneInsets, ToneSplit, render_scene, render_scene_stacked,
    render_scene_stacked_toned, render_scene_with, render_scene_with_toned,
};
pub use sprite::{
    SPRITE_SHEET_COLS, SPRITE_SHEET_COLS_8DIR, SPRITE_SHEET_ROWS, SheetFacing, SheetLayout,
    draw_player, normalize_pattern_count, sheet_columns, sheet_columns_for, sheet_frame_rect,
};
pub use tap_ring::TapRing;
pub use text_layout::{PlacedGlyph, PlacedImage, PlacedRuby, TextLayout, TextView};
pub use texture::{Rect, Texture, TextureStream};
pub use tilemap::{
    AUTOTILE_ROWS, BASE_TILESET_COLUMNS, StarFilter, TileMapView, render_autotile, render_layer,
};
pub use tone::{SceneTone, apply_screen_flash, apply_screen_tone};
pub use transition::{apply_rule_transition, apply_transition, rule_coverage};
pub use yuv::YuvFrame;
