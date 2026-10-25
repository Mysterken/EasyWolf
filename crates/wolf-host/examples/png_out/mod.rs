// crates/wolf-host/examples/png_out/mod.rs
//! PNG writing for the tools' frames, diffs and map exports: lossless, at the
//! encoder's best compression unless a caller asks for another level.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};

/// Writes `image` to `path` at the best compression, creating the parent folders.
pub fn save_png(path: &Path, image: &image::RgbaImage) -> Result<(), String> {
    save_png_with(path, image, CompressionType::Best)
}

/// Writes `image` to `path` at `compression`, creating the parent folders.
pub fn save_png_with(
    path: &Path,
    image: &image::RgbaImage,
    compression: CompressionType,
) -> Result<(), String> {
    let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| fail(&error))?;
    }
    let file = File::create(path).map_err(|error| fail(&error))?;
    PngEncoder::new_with_quality(BufWriter::new(file), compression, FilterType::Adaptive)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|error| fail(&error))
}

/// Writes `indices` as an indexed PNG whose colours are `palette` (RGBA; the alpha goes to the
/// `tRNS` chunk), 2 bits per pixel for up to 4 colours, else 8, at the best compression.
pub fn save_indexed_png(
    path: &Path,
    indices: &image::GrayImage,
    palette: &[[u8; 4]],
) -> Result<(), String> {
    let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| fail(&error))?;
    }
    let file = File::create(path).map_err(|error| fail(&error))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), indices.width(), indices.height());
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_compression(png::Compression::High);
    encoder.set_palette(
        palette
            .iter()
            .flat_map(|c| [c[0], c[1], c[2]])
            .collect::<Vec<_>>(),
    );
    encoder.set_trns(palette.iter().map(|c| c[3]).collect::<Vec<_>>());
    let data = if palette.len() <= 4 {
        encoder.set_depth(png::BitDepth::Two);
        pack_two_bits(indices)
    } else {
        encoder.set_depth(png::BitDepth::Eight);
        indices.as_raw().clone()
    };
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&data))
        .map_err(|error| fail(&error))
}

/// `indices` packed four pixels to a byte, the first in the high bits, each row padded to a
/// whole byte (the PNG layout of a 2-bit image).
fn pack_two_bits(indices: &image::GrayImage) -> Vec<u8> {
    let width = indices.width() as usize;
    indices
        .as_raw()
        .chunks(width.max(1))
        .flat_map(|row| {
            row.chunks(4).map(|four| {
                four.iter()
                    .enumerate()
                    .fold(0u8, |byte, (i, &index)| byte | ((index & 3) << (6 - 2 * i)))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The low byte of `value`, without a truncating cast.
    fn byte(value: u32) -> u8 {
        u8::try_from(value % 256).expect("below 256")
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("png_out_{}_{name}", std::process::id()))
    }

    #[test]
    fn best_png_keeps_every_pixel() {
        let original = image::RgbaImage::from_fn(64, 48, |x, y| {
            image::Rgba([
                byte(x * 4),
                byte(y * 5),
                byte((x + y) * 3),
                byte(255 - x * 2),
            ])
        });
        let path = temp_path("keeps.png");
        save_png(&path, &original).unwrap();
        let read_back = image::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(read_back.to_rgba8(), original);
    }

    #[test]
    fn best_png_is_no_larger_than_the_default() {
        let image = image::RgbaImage::from_fn(256, 256, |x, y| {
            let (u, v) = (x % 16, y % 16);
            image::Rgba([byte(u * 16), byte(v * 16), byte((u ^ v) * 16), 255])
        });
        let (best, default) = (temp_path("best.png"), temp_path("default.png"));
        save_png(&best, &image).unwrap();
        image.save(&default).unwrap();
        let best_len = std::fs::metadata(&best).unwrap().len();
        let default_len = std::fs::metadata(&default).unwrap().len();
        std::fs::remove_file(&best).ok();
        std::fs::remove_file(&default).ok();
        assert!(best_len <= default_len, "{best_len} > {default_len}");
    }

    #[test]
    fn indexed_png_round_trips_through_the_palette() {
        let palette = [
            [0, 0, 0, 0],
            [255, 0, 0, 255],
            [255, 160, 0, 255],
            [40, 90, 255, 255],
        ];
        let indices = image::GrayImage::from_raw(4, 1, vec![0, 1, 2, 3]).unwrap();
        let path = temp_path("indexed.png");
        save_indexed_png(&path, &indices, &palette).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let rgba = image::load_from_memory(&bytes).unwrap().to_rgba8();
        std::fs::remove_file(&path).ok();
        for (x, colour) in palette.iter().enumerate() {
            assert_eq!(&rgba.get_pixel(u32::try_from(x).unwrap(), 0).0, colour);
        }
        let reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        assert_eq!(reader.info().bit_depth, png::BitDepth::Two);
        assert_eq!(reader.info().color_type, png::ColorType::Indexed);
    }
}
