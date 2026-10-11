//! `EasyWolf` software renderer: tilemaps, character sprites and the camera,
//! composited into a platform-agnostic [`FrameBuffer`].

pub mod camera;
pub mod color;
pub mod error;
pub mod framebuffer;
pub mod scene;
pub mod sprite;
pub mod texture;
pub mod tilemap;

#[cfg(test)]
mod test_support;

pub use camera::Camera2D;
pub use color::Color;
pub use error::RenderError;
pub use framebuffer::FrameBuffer;
pub use scene::{Scene, render_scene};
pub use sprite::{
    SPRITE_SHEET_COLS, SPRITE_SHEET_COLS_8DIR, SPRITE_SHEET_ROWS, draw_player, sheet_columns,
};
pub use texture::{Rect, Texture};
pub use tilemap::{
    AUTOTILE_ROWS, BASE_TILESET_COLUMNS, StarFilter, TileMapView, render_autotile, render_layer,
};
