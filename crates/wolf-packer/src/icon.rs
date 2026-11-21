//! Icons: `.ico` parsing and building, the DIB images a Windows executable stores, resizing
//! to the sizes each platform wants, and the built-in generic icon used when a game has none.

use std::io::Cursor;

use image::imageops::FilterType;
use image::{ImageFormat, Rgba, RgbaImage};
use sha2::{Digest, Sha256};

use crate::error::{PackError, Reader, Result, to_u16, to_u32};

/// SHA-256 of the `RT_ICON` payload of the runtime's own stock icon: a `Game.exe` that carries
/// it has no icon of its own (the same constant as `tools/pe_icon.py`).
pub const STOCK_DIGEST: &str = "230b5810cac3cd9110109976a660f0ec0e4794c9a106acaf1eec518cd35620cb";

/// The sizes an `.ico` file made from a PNG holds, when the PNG is large enough.
pub const ICO_SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// One image of an `.ico` file or of a `RT_GROUP_ICON` resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IcoEntry {
    /// Width in pixels, `0` meaning 256.
    pub width: u8,
    /// Height in pixels, `0` meaning 256.
    pub height: u8,
    /// Palette size, `0` for none.
    pub colors: u8,
    /// Colour planes.
    pub planes: u16,
    /// Bits per pixel.
    pub bit_count: u16,
    /// The image: a PNG stream, or a DIB (BMP without its file header, height doubled).
    pub data: Vec<u8>,
}

impl IcoEntry {
    /// Whether the payload is a PNG stream.
    #[must_use]
    pub fn is_png(&self) -> bool {
        self.data.starts_with(&PNG_SIGNATURE)
    }

    /// The pixel size from the directory entry (`0` read as 256).
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
        (side(self.width), side(self.height))
    }

    /// Whether this is the runtime's stock icon image.
    #[must_use]
    pub fn is_stock(&self) -> bool {
        let digest = Sha256::digest(&self.data);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        hex == STOCK_DIGEST
    }
}

/// Reads the images of an `.ico` file.
///
/// # Errors
/// [`PackError::Malformed`] for a truncated or non-icon file.
pub fn parse_ico(bytes: &[u8]) -> Result<Vec<IcoEntry>> {
    const WHAT: &str = "icon file";
    let reader = Reader::new(bytes, WHAT);
    if reader.u16(0)? != 0 || reader.u16(2)? != 1 {
        return Err(PackError::malformed(WHAT, "not an .ico file"));
    }
    let count = usize::from(reader.u16(4)?);
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 6 + index * 16;
        let len = reader.usize32(at + 8)?;
        let offset = reader.usize32(at + 12)?;
        entries.push(IcoEntry {
            width: reader.u8(at)?,
            height: reader.u8(at + 1)?,
            colors: reader.u8(at + 2)?,
            planes: reader.u16(at + 4)?,
            bit_count: reader.u16(at + 6)?,
            data: reader.bytes(offset, len)?.to_vec(),
        });
    }
    Ok(entries)
}

/// Builds an `.ico` file from `entries`.
///
/// # Errors
/// [`PackError::Unsupported`] for more than 65 535 images.
pub fn build_ico(entries: &[IcoEntry]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&to_u16(entries.len(), "icon images")?.to_le_bytes());
    let mut offset = 6 + 16 * entries.len();
    for entry in entries {
        out.extend_from_slice(&[entry.width, entry.height, entry.colors, 0]);
        out.extend_from_slice(&entry.planes.to_le_bytes());
        out.extend_from_slice(&entry.bit_count.to_le_bytes());
        out.extend_from_slice(&to_u32(entry.data.len(), "icon image")?.to_le_bytes());
        out.extend_from_slice(&to_u32(offset, "icon file")?.to_le_bytes());
        offset += entry.data.len();
    }
    for entry in entries {
        out.extend_from_slice(&entry.data);
    }
    Ok(out)
}

fn image_error(error: impl std::fmt::Display) -> PackError {
    PackError::Image(error.to_string())
}

/// Decodes a PNG stream.
///
/// # Errors
/// [`PackError::Image`] when `png` is not a decodable PNG.
pub fn decode_png(png: &[u8]) -> Result<RgbaImage> {
    image::load_from_memory_with_format(png, ImageFormat::Png)
        .map(|image| image.to_rgba8())
        .map_err(image_error)
}

/// Encodes `image` as a PNG stream.
///
/// # Errors
/// [`PackError::Image`] when the encoder fails.
pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    image
        .write_to(&mut out, ImageFormat::Png)
        .map_err(image_error)?;
    Ok(out.into_inner())
}

/// `png` scaled to `width` x `height` pixels.
///
/// # Errors
/// [`PackError::Image`] for an undecodable PNG.
pub fn resize_png(png: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let source = decode_png(png)?;
    if source.dimensions() == (width, height) {
        return encode_png(&source);
    }
    encode_png(&image::imageops::resize(
        &source,
        width,
        height,
        FilterType::Lanczos3,
    ))
}

/// Decodes an icon image, PNG or DIB, into RGBA pixels.
///
/// # Errors
/// [`PackError::Image`] / [`PackError::Malformed`] for an unreadable image.
pub fn decode_entry(entry: &IcoEntry) -> Result<RgbaImage> {
    if entry.is_png() {
        decode_png(&entry.data)
    } else {
        decode_dib(&entry.data)
    }
}

/// Decodes the DIB of an icon: a `BITMAPINFOHEADER` with the height doubled, the pixels
/// (1, 4, 8, 24 or 32 bits, bottom-up, uncompressed) and the 1-bit transparency mask.
fn decode_dib(data: &[u8]) -> Result<RgbaImage> {
    const WHAT: &str = "icon bitmap";
    let reader = Reader::new(data, WHAT);
    let header = reader.usize32(0)?;
    if header < 40 {
        return Err(PackError::malformed(WHAT, "unsupported bitmap header"));
    }
    let width = reader.u32(4)?;
    let doubled = reader.u32(8)?;
    let bits = usize::from(reader.u16(14)?);
    if reader.u32(16)? != 0 {
        return Err(PackError::Unsupported("compressed icon bitmap".into()));
    }
    let height = doubled / 2;
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return Err(PackError::malformed(WHAT, "implausible bitmap size"));
    }
    let (w, h) = (width as usize, height as usize);
    let palette_len = match bits {
        1 | 4 | 8 => match reader.usize32(32)? {
            0 => 1usize << bits,
            used => used.min(1 << bits),
        },
        24 | 32 => 0,
        other => return Err(PackError::Unsupported(format!("{other}-bit icon bitmap"))),
    };
    let palette_at = header;
    let pixels_at = palette_at + palette_len * 4;
    let stride = (w * bits).div_ceil(32) * 4;
    let mask_at = pixels_at + stride * h;
    let mask_stride = w.div_ceil(32) * 4;
    let dib = Dib {
        bits,
        palette_at,
        palette_len,
        pixels_at,
        stride,
        mask_at,
        mask_stride,
        have_mask: data.len() >= mask_at + mask_stride * h,
        height: h,
    };
    let mut image = RgbaImage::new(width, height);
    let mut any_alpha = false;
    for y in 0..h {
        any_alpha |= dib.decode_row(&reader, &mut image, y)?;
        if dib.have_mask && bits != 32 {
            dib.mask_row(&reader, &mut image, y)?;
        }
    }
    if bits == 32 && !any_alpha {
        // A 32-bit bitmap with no alpha at all: the mask decides what is see-through.
        dib.alpha_from_mask(&reader, &mut image)?;
    }
    Ok(image)
}

/// `value` as a pixel coordinate of an image (at most 1024 here).
fn px(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

/// Where the parts of an icon's DIB lie: the palette, the pixel rows (bottom-up, `stride`
/// bytes each) and the 1-bit mask rows.
struct Dib {
    bits: usize,
    palette_at: usize,
    palette_len: usize,
    pixels_at: usize,
    stride: usize,
    mask_at: usize,
    mask_stride: usize,
    have_mask: bool,
    height: usize,
}

impl Dib {
    /// The `(b, g, r, a)` of pixel `(x, y)` (top-down): read as it is at 32 and 24 bits,
    /// through the palette below (an index past it is opaque black).
    fn pixel(&self, reader: &Reader<'_>, x: usize, y: usize) -> Result<(u8, u8, u8, u8)> {
        let row = self.pixels_at + self.stride * (self.height - 1 - y);
        let bits = self.bits;
        Ok(match bits {
            32 => {
                let at = row + x * 4;
                (
                    reader.u8(at)?,
                    reader.u8(at + 1)?,
                    reader.u8(at + 2)?,
                    reader.u8(at + 3)?,
                )
            }
            24 => {
                let at = row + x * 3;
                (reader.u8(at)?, reader.u8(at + 1)?, reader.u8(at + 2)?, 255)
            }
            _ => {
                let bit = x * bits;
                let byte = reader.u8(row + bit / 8)?;
                let shift = 8 - bits - (bit % 8);
                let index = usize::from(byte >> shift) & ((1 << bits) - 1);
                if index >= self.palette_len {
                    (0, 0, 0, 255)
                } else {
                    let at = self.palette_at + index * 4;
                    (reader.u8(at)?, reader.u8(at + 1)?, reader.u8(at + 2)?, 255)
                }
            }
        })
    }

    /// Decodes row `y` (top-down) into `image`; whether a 32-bit pixel of it has alpha.
    fn decode_row(&self, reader: &Reader<'_>, image: &mut RgbaImage, y: usize) -> Result<bool> {
        let mut any_alpha = false;
        for x in 0..image.width() as usize {
            let (b, g, r, a) = self.pixel(reader, x, y)?;
            any_alpha |= self.bits == 32 && a != 0;
            image.put_pixel(px(x), px(y), Rgba([r, g, b, a]));
        }
        Ok(any_alpha)
    }

    /// Clears the alpha of the pixels of row `y` the mask marks see-through.
    fn mask_row(&self, reader: &Reader<'_>, image: &mut RgbaImage, y: usize) -> Result<()> {
        for x in 0..image.width() as usize {
            if self.masked(reader, x, y)? {
                image.get_pixel_mut(px(x), px(y)).0[3] = 0;
            }
        }
        Ok(())
    }

    /// The alpha of every pixel from the mask: opaque unless it marks the pixel (all opaque
    /// without a mask).
    fn alpha_from_mask(&self, reader: &Reader<'_>, image: &mut RgbaImage) -> Result<()> {
        for y in 0..self.height {
            for x in 0..image.width() as usize {
                let opaque = !self.have_mask || !self.masked(reader, x, y)?;
                image.get_pixel_mut(px(x), px(y)).0[3] = if opaque { 255 } else { 0 };
            }
        }
        Ok(())
    }

    /// Whether the mask marks pixel `(x, y)` (top-down) see-through.
    fn masked(&self, reader: &Reader<'_>, x: usize, y: usize) -> Result<bool> {
        let mask_row = self.mask_at + self.mask_stride * (self.height - 1 - y);
        Ok(reader.u8(mask_row + x / 8)? >> (7 - x % 8) & 1 == 1)
    }
}

/// The largest image of `entries` as PNG bytes (a PNG payload is returned as it is).
///
/// # Errors
/// [`PackError::Image`] when no image decodes.
pub fn largest_png(entries: &[IcoEntry]) -> Result<Vec<u8>> {
    let mut by_size: Vec<&IcoEntry> = entries.iter().collect();
    by_size.sort_by_key(|entry| {
        let (w, h) = entry.size();
        std::cmp::Reverse((w * h, entry.bit_count))
    });
    let mut last_error = PackError::Image("the icon holds no image".into());
    for entry in by_size {
        if entry.is_png() {
            return Ok(entry.data.clone());
        }
        match decode_entry(entry).and_then(|image| encode_png(&image)) {
            Ok(png) => return Ok(png),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// An `.ico` file holding `png` at every size of [`ICO_SIZES`] it is large enough for (a
/// smaller source gives its own size only), each image a PNG stream.
///
/// # Errors
/// [`PackError::Image`] for an undecodable PNG.
pub fn png_to_ico(png: &[u8]) -> Result<Vec<u8>> {
    let source = decode_png(png)?;
    let largest = source.width().max(source.height()).min(256);
    let mut sizes: Vec<u32> = ICO_SIZES
        .iter()
        .copied()
        .filter(|size| *size <= largest)
        .collect();
    if sizes.last() != Some(&largest) && largest >= 8 {
        sizes.push(largest);
    }
    if sizes.is_empty() {
        sizes.push(16);
    }
    let mut entries = Vec::with_capacity(sizes.len());
    for size in sizes {
        let scaled = image::imageops::resize(&source, size, size, FilterType::Lanczos3);
        let side = u8::try_from(size).unwrap_or(0);
        entries.push(IcoEntry {
            width: side,
            height: side,
            colors: 0,
            planes: 1,
            bit_count: 32,
            data: encode_png(&scaled)?,
        });
    }
    build_ico(&entries)
}

fn smooth_coverage(distance: f32, size: f32) -> f32 {
    (0.5 - distance * size).clamp(0.0, 1.0)
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let (apx, apy) = (p.0 - a.0, p.1 - a.1);
    let t = ((apx * abx + apy * aby) / (abx * abx + aby * aby)).clamp(0.0, 1.0);
    ((apx - abx * t).powi(2) + (apy - aby * t).powi(2)).sqrt()
}

/// The generic `EASYWolf` icon at `size` x `size` pixels: a rounded blue tile with a white `W`.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // pixel values are clamped to 0..=255
pub fn generic_icon(size: u32) -> RgbaImage {
    const W: [(f32, f32); 5] = [
        (0.2, 0.3),
        (0.35, 0.72),
        (0.5, 0.45),
        (0.65, 0.72),
        (0.8, 0.3),
    ];
    let side = size.max(1) as f32;
    let mut image = RgbaImage::new(size.max(1), size.max(1));
    for (px, py, pixel) in image.enumerate_pixels_mut() {
        let p = ((px as f32 + 0.5) / side, (py as f32 + 0.5) / side);
        // Signed distance to a rounded square covering the tile.
        let (qx, qy) = ((p.0 - 0.5).abs() - 0.5 + 0.2, (p.1 - 0.5).abs() - 0.5 + 0.2);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let distance = outside + qx.max(qy).min(0.0) - 0.2;
        let tile = smooth_coverage(distance, side);
        let stroke = W
            .windows(2)
            .map(|pair| segment_distance(p, pair[0], pair[1]))
            .fold(f32::MAX, f32::min);
        let ink = smooth_coverage(stroke - 0.05, side);
        let blend = |dark: f32, light: f32| dark + (light - dark) * p.1;
        let (r, g, b) = (blend(48.0, 13.0), blend(88.0, 27.0), blend(140.0, 42.0));
        let mix = |base: f32| base + (255.0 - base) * ink;
        let to_byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;
        *pixel = Rgba([
            to_byte(mix(r)),
            to_byte(mix(g)),
            to_byte(mix(b)),
            to_byte(tile * 255.0),
        ]);
    }
    image
}

/// The generic icon as a 256 x 256 PNG.
///
/// # Errors
/// [`PackError::Image`] when the encoder fails.
pub fn generic_icon_png() -> Result<Vec<u8>> {
    encode_png(&generic_icon(256))
}

/// The generic icon as a multi-size `.ico` file.
///
/// # Errors
/// [`PackError::Image`] when the encoder fails.
pub fn generic_ico() -> Result<Vec<u8>> {
    png_to_ico(&generic_icon_png()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 24-bit DIB with a mask: red, green / blue, white-but-transparent.
    fn dib_2x2() -> Vec<u8> {
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&2u32.to_le_bytes());
        dib.extend_from_slice(&4u32.to_le_bytes()); // doubled height
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        // Bottom row first (BGR), each row padded to 8 bytes.
        dib.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]);
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        // Mask rows (bottom first): second pixel of the bottom row transparent.
        dib.extend_from_slice(&[0b0100_0000, 0, 0, 0]);
        dib.extend_from_slice(&[0, 0, 0, 0]);
        dib
    }

    #[test]
    fn dib_icons_decode_with_their_mask() {
        let entry = IcoEntry {
            width: 2,
            height: 2,
            colors: 0,
            planes: 1,
            bit_count: 24,
            data: dib_2x2(),
        };
        let image = decode_entry(&entry).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 255, 0, 255]);
        assert_eq!(image.get_pixel(0, 1).0, [0, 0, 255, 255]);
        assert_eq!(image.get_pixel(1, 1).0[3], 0);
        let png = largest_png(&[entry]).unwrap();
        assert!(png.starts_with(&PNG_SIGNATURE));
    }

    #[test]
    fn ico_files_round_trip() {
        let ico = generic_ico().unwrap();
        let entries = parse_ico(&ico).unwrap();
        assert_eq!(entries.len(), ICO_SIZES.len());
        assert!(entries.iter().all(IcoEntry::is_png));
        assert_eq!(entries.last().unwrap().size(), (256, 256));
        assert_eq!(build_ico(&entries).unwrap(), ico);
        assert!(parse_ico(&ico[..10]).is_err());
        assert!(parse_ico(b"BM").is_err());
    }

    #[test]
    fn small_sources_give_small_icons_and_resizing_works() {
        let tiny = encode_png(&generic_icon(40)).unwrap();
        let sizes: Vec<_> = parse_ico(&png_to_ico(&tiny).unwrap())
            .unwrap()
            .iter()
            .map(IcoEntry::size)
            .collect();
        assert_eq!(sizes, [(16, 16), (32, 32), (40, 40)]);
        let resized = decode_png(&resize_png(&tiny, 48, 48).unwrap()).unwrap();
        assert_eq!(resized.dimensions(), (48, 48));
    }

    #[test]
    fn the_generic_icon_is_rounded_and_inked() {
        let icon = generic_icon(64);
        assert_eq!(icon.get_pixel(0, 0).0[3], 0, "corner is transparent");
        assert_eq!(icon.get_pixel(32, 32).0[3], 255);
        assert!(
            icon.pixels().any(|p| p.0[0] > 200 && p.0[3] == 255),
            "the W is drawn"
        );
    }
}
