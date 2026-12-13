//! Planar YUV 4:2:0 pictures, as video decoders produce them, and their conversion to RGB.
//!
//! A [`YuvFrame`] holds a luma plane of `width * height` samples and two chroma planes (Cb, then
//! Cr) of half that size in each direction, rounded up; the pixel at `(x, y)` takes the chroma
//! sample at `(x / 2, y / 2)`. The GPU renderer draws such a frame as it is and converts in its
//! fragment shader; [`convert_row`] is the CPU's conversion, and the shader repeats its integer
//! formula, so both give the same bytes.
//!
//! The matrix is video-range BT.601 in 8-bit fixed point.

use crate::color::Color;
use crate::error::RenderError;
use crate::texture::Texture;

/// Width and height of each chroma plane of a `width` x `height` 4:2:0 picture.
#[must_use]
pub const fn chroma_size(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(2), height.div_ceil(2))
}

/// Bytes a tightly packed `width` x `height` 4:2:0 picture holds: luma, then Cb, then Cr.
#[must_use]
pub const fn packed_len(width: u32, height: u32) -> usize {
    let (chroma_width, chroma_height) = chroma_size(width, height);
    width as usize * height as usize + 2 * chroma_width as usize * chroma_height as usize
}

/// What one pair of chroma samples adds to each channel of the pixels that share it.
#[derive(Clone, Copy)]
struct Chroma {
    red: i32,
    green: i32,
    blue: i32,
}

impl Chroma {
    fn new(cb: u8, cr: u8) -> Self {
        let (d, e) = (i32::from(cb) - 128, i32::from(cr) - 128);
        Self {
            red: 409 * e,
            green: -100 * d - 208 * e,
            blue: 516 * d,
        }
    }

    /// The opaque RGBA pixel of luma sample `luma`.
    fn pixel(self, luma: u8) -> [u8; 4] {
        let c = (i32::from(luma) - 16) * 298 + 128;
        let channel = |v: i32| u8::try_from((v >> 8).clamp(0, 255)).unwrap_or(0);
        [
            channel(c + self.red),
            channel(c + self.green),
            channel(c + self.blue),
            255,
        ]
    }
}

/// Converts one row of a 4:2:0 picture into opaque RGBA: `out` holds four bytes per pixel, `luma`
/// at least one sample per pixel, and `cb` and `cr` one for every two pixels (an odd last pixel
/// has one of its own). Pixels the planes have no samples for are left as they were.
pub fn convert_row(luma: &[u8], cb: &[u8], cr: &[u8], out: &mut [u8]) {
    let shown = (out.len() / 4).min(luma.len());
    let (out, luma) = (&mut out[..shown * 4], &luma[..shown]);
    // Two pixels side by side share one chroma sample; an odd width leaves one at the end.
    let (pairs, last) = out.as_chunks_mut::<8>();
    let (luma_pairs, last_luma) = luma.as_chunks::<2>();
    for (((out, &[left, right]), &u), &v) in pairs.iter_mut().zip(luma_pairs).zip(cb).zip(cr) {
        let chroma = Chroma::new(u, v);
        let [r0, g0, b0, a0] = chroma.pixel(left);
        let [r1, g1, b1, a1] = chroma.pixel(right);
        *out = [r0, g0, b0, a0, r1, g1, b1, a1];
    }
    let at = shown / 2;
    if let (Some(&y), Some(&u), Some(&v)) = (last_luma.first(), cb.get(at), cr.get(at)) {
        last.copy_from_slice(&Chroma::new(u, v).pixel(y));
    }
}

/// A 4:2:0 picture: its luma, Cb and Cr planes one after the other, each tightly packed with rows
/// top-down.
#[derive(Debug)]
pub struct YuvFrame {
    width: u32,
    height: u32,
    planes: Vec<u8>,
    /// Which frame of a [`TextureStream`](crate::TextureStream) this is, if any.
    pub(crate) stream: Option<(u32, u64)>,
}

impl YuvFrame {
    /// Wraps `planes`, which must hold exactly [`packed_len`] bytes.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::InvalidDimensions`] when a side is zero or `planes` is of another
    /// length.
    pub fn from_packed(width: u32, height: u32, planes: Vec<u8>) -> Result<Self, RenderError> {
        if width == 0 || height == 0 || planes.len() != packed_len(width, height) {
            return Err(RenderError::InvalidDimensions { width, height });
        }
        Ok(Self {
            width,
            height,
            planes,
            stream: None,
        })
    }

    /// Width and height of the picture (of its luma plane).
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The luma, Cb and Cr planes.
    #[must_use]
    pub fn planes(&self) -> [&[u8]; 3] {
        let (width, height) = chroma_size(self.width, self.height);
        let (luma, chroma) = self
            .planes
            .split_at(self.width as usize * self.height as usize);
        let (cb, cr) = chroma.split_at(width as usize * height as usize);
        [luma, cb, cr]
    }

    /// The bytes of the planes, to be filled with another frame.
    #[must_use]
    pub fn into_planes(self) -> Vec<u8> {
        self.planes
    }

    /// The picture as `width * height` opaque colors, row by row, in `out`.
    pub fn write_rgba(&self, out: &mut Vec<Color>) {
        let width = self.width as usize;
        let chroma_width = width.div_ceil(2);
        // Every color is written below, so what `out` held before does not matter.
        out.resize(width * self.height as usize, Color::BLACK);
        let [luma, cb, cr] = self.planes();
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(out);
        for (y, row) in bytes.chunks_exact_mut(width * 4).enumerate() {
            let chroma = (y / 2) * chroma_width;
            convert_row(&luma[y * width..], &cb[chroma..], &cr[chroma..], row);
        }
    }

    /// The picture as a texture, held in `buffer`.
    ///
    /// # Errors
    ///
    /// As [`Texture::from_opaque_rgba`]; a frame's own size always fits it.
    pub fn to_texture(&self, mut buffer: Vec<Color>) -> Result<Texture, RenderError> {
        self.write_rgba(&mut buffer);
        Texture::from_opaque_rgba(self.width, self.height, buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_takes_exactly_its_packed_planes() {
        assert_eq!(chroma_size(5, 3), (3, 2));
        assert_eq!(packed_len(5, 3), 15 + 12);
        assert!(YuvFrame::from_packed(5, 3, vec![0; 26]).is_err());
        assert!(YuvFrame::from_packed(0, 3, Vec::new()).is_err());
        let frame = YuvFrame::from_packed(5, 3, (0..27).collect()).unwrap();
        let [luma, cb, cr] = frame.planes();
        assert_eq!((luma.len(), cb.len(), cr.len()), (15, 6, 6));
        assert_eq!((luma[14], cb[0], cr[0]), (14, 15, 21));
    }

    #[test]
    fn pixels_share_the_chroma_sample_of_their_two_by_two_block() {
        // 3 x 3: four chroma samples, the last column and row on their own.
        let luma = [16, 235, 81, 145, 41, 210, 16, 128, 235];
        let cb = [128, 90, 240, 54];
        let cr = [128, 240, 110, 34];
        let planes = [&luma[..], &cb, &cr].concat();
        let frame = YuvFrame::from_packed(3, 3, planes).unwrap();
        let mut colors = vec![Color::TRANSPARENT; 1];
        frame.write_rgba(&mut colors);
        for y in 0..3usize {
            for x in 0..3usize {
                let chroma = y / 2 * 2 + x / 2;
                let [r, g, b, a] = Chroma::new(cb[chroma], cr[chroma]).pixel(luma[y * 3 + x]);
                assert_eq!(colors[y * 3 + x], Color::rgba(r, g, b, a), "({x}, {y})");
            }
        }
        // Black and white of the video range are the full-range ones.
        assert_eq!(colors[0], Color::rgb(0, 0, 0));
        assert_eq!(colors[1], Color::rgb(255, 255, 255));
        // The video range's pure red.
        let mut pixel = [0; 4];
        convert_row(&[81], &[90], &[240], &mut pixel);
        assert_eq!(pixel, [255, 0, 0, 255]);
        let texture = frame.to_texture(Vec::new()).unwrap();
        assert_eq!(texture.pixels, colors);
    }
}
