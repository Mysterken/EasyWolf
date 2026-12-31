//! The window icon: an `icon.png` / `icon.ico` / `Game.ico` beside the game,
//! or the icon embedded in `Game.exe`'s PE resources (`RT_GROUP_ICON` +
//! `RT_ICON`), read without running or loading the executable.

use std::path::Path;

use wolf_parsers::extract_pe_icon;

/// A winit icon from an encoded image (PNG or ICO).
pub fn icon_from_bytes(bytes: &[u8]) -> Option<winit::window::Icon> {
    let image = wolf_render::Texture::from_image_bytes(bytes).ok()?;
    let rgba = image
        .pixels
        .iter()
        .flat_map(|pixel| [pixel.r, pixel.g, pixel.b, pixel.a])
        .collect();
    winit::window::Icon::from_rgba(rgba, image.width, image.height).ok()
}

/// In each directory, in order: `icon.png`, `icon.ico` / `Game.ico`, then the
/// icon inside `Game.exe` or `GamePro.exe`. The first that decodes wins.
fn icon_in_dirs<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> Option<winit::window::Icon> {
    dirs.into_iter().find_map(|dir| {
        let read = |name: &str| std::fs::read(dir.join(name)).ok();
        read("icon.png")
            .or_else(|| read("Data/icon.png"))
            .and_then(|bytes| icon_from_bytes(&bytes))
            .or_else(|| {
                ["icon.ico", "Game.ico"]
                    .into_iter()
                    .find_map(|name| icon_from_bytes(&read(name)?))
            })
            .or_else(|| {
                ["Game.exe", "GamePro.exe"]
                    .into_iter()
                    .find_map(|name| icon_from_bytes(&extract_pe_icon(&read(name)?)?))
            })
    })
}

/// The window icon for the game in `data_dir`, searching `data_dir`, its
/// parent and the current directory. `None` when nothing decodes.
pub fn discover_window_icon(data_dir: Option<&Path>) -> Option<winit::window::Icon> {
    let current = std::env::current_dir().ok();
    let dirs = [
        data_dir,
        data_dir.and_then(Path::parent),
        current.as_deref(),
    ];
    icon_in_dirs(dirs.into_iter().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_1x1() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn real_game_exe_icon_decodes_to_32x32_rgba() {
        let Some(bytes) = crate::fixtures::read("sample_en/Game.exe") else {
            return;
        };
        let ico = extract_pe_icon(&bytes).expect("Game.exe has an icon");
        let rgba = image::load_from_memory(&ico).unwrap().to_rgba8();
        assert_eq!(rgba.dimensions(), (32, 32));
        assert_eq!(rgba.into_raw().len(), 32 * 32 * 4);
    }

    #[test]
    fn png_bytes_make_a_winit_icon() {
        assert!(icon_from_bytes(&png_1x1()).is_some());
        assert!(icon_from_bytes(b"not an image").is_none());
    }

    #[test]
    fn discovery_prefers_png_over_exe_and_skips_empty_dirs() {
        let root = std::env::temp_dir().join(format!("wolf-icon-{}", std::process::id()));
        let game = root.join("Game");
        std::fs::create_dir_all(game.join("Data")).unwrap();
        assert!(icon_in_dirs([game.as_path()]).is_none());
        std::fs::write(game.join("Game.exe"), b"MZ junk").unwrap();
        assert!(icon_in_dirs([game.as_path()]).is_none());
        std::fs::write(game.join("icon.png"), png_1x1()).unwrap();
        assert!(icon_in_dirs([game.join("Data").as_path(), game.as_path()]).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
