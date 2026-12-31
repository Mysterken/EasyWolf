//! RGBA texture assets and clipped rectangle blitting.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::color::Color;
use crate::error::RenderError;
use crate::framebuffer::FrameBuffer;
use crate::parallel::{Split, row_strips};
use crate::scratch;
use crate::tone::tone_lut;
use crate::yuv::YuvFrame;

/// A rectangle in texture pixel space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rect {
    /// Left edge, in pixels.
    pub x: u32,
    /// Top edge, in pixels.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Rect {
    /// Creates the rectangle with top-left `(x, y)` and size `width` x `height`.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// A `width` x `height` row-major RGBA image.
///
/// A texture records the tight box of its non-transparent pixels when it is
/// built ([`Self::content_bounds`]) and the span of each row, so the blits skip
/// transparent margins. Code that edits [`Self::pixels`] in place must call
/// [`Self::refresh_content_bounds`] afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major pixels, `width * height` of them.
    pub pixels: Vec<Color>,
    /// The smallest rectangle holding every pixel with `a > 0`; `None` when
    /// the whole texture is transparent.
    content_bounds: Option<Rect>,
    /// Per row, the half-open span `[start, end)` of its pixels with `a > 0`
    /// (`(0, 0)` for a row that is fully transparent), so the blits touch
    /// neither the empty rows nor the transparent ends of the others.
    row_bounds: Vec<(u32, u32)>,
    /// The visible segments of every row, row after row, left to right; [`Self::segment_index`]
    /// says where each row's are. Everything between two segments is transparent. An untoned
    /// blit copies an opaque segment whole, blends only a mixed one, and never reads the gaps.
    segments: Vec<Segment>,
    /// `segment_index[y]..segment_index[y + 1]` is the slice of [`Self::segments`] of row `y`.
    segment_index: Vec<u32>,
    /// Which frame of a [`TextureStream`] this is, if any.
    frame: FrameTag,
}

/// The identity of a picture redrawn in place frame after frame, such as a playing video.
///
/// Every frame is [`Self::stamp`]ed, so the GPU renderer keeps one place in VRAM for the stream
/// and uploads over it, instead of placing each frame as a new texture. Identities are never
/// handed out twice.
#[derive(Debug)]
pub struct TextureStream {
    id: u32,
    revision: u64,
}

impl TextureStream {
    /// A new stream.
    #[must_use]
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            revision: 0,
        }
    }

    /// Marks `texture` as the next frame of the stream.
    pub fn stamp(&mut self, texture: &mut Texture) {
        self.revision += 1;
        texture.frame = FrameTag(Some((self.id, self.revision)));
    }

    /// Marks the planar picture `frame` as the next frame of the stream: a
    /// [`DrawList`](crate::gpu::DrawList) that registers it draws it wherever the stream's
    /// textures are drawn ([`DrawList::planar`](crate::gpu::DrawList::planar)).
    pub fn stamp_yuv(&mut self, frame: &mut YuvFrame) {
        self.revision += 1;
        frame.stream = Some((self.id, self.revision));
    }
}

impl Default for TextureStream {
    fn default() -> Self {
        Self::new()
    }
}

/// The stream and revision of a stamped texture. It says nothing about the pixels, so it takes no
/// part in comparisons, and a copy of the texture (which may then be edited) does not carry it.
#[derive(Debug, Default)]
struct FrameTag(Option<(u32, u64)>);

impl Clone for FrameTag {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for FrameTag {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for FrameTag {}

/// RGBA bytes (four per pixel) as colors: the same allocation when it casts ([`Color`] is four
/// bytes of alignment 1), else one copy.
fn rgba_bytes_to_colors(bytes: Vec<u8>) -> Vec<Color> {
    bytemuck::allocation::try_cast_vec(bytes).unwrap_or_else(|(_, bytes)| {
        bytemuck::cast_slice::<u8, Color>(&bytes[..bytes.len() / 4 * 4]).to_vec()
    })
}

/// A stretch `[start, end)` of one texture row that holds visible pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Segment {
    start: u32,
    end: u32,
    /// Every pixel is fully opaque (otherwise some may be transparent or translucent).
    opaque: bool,
}

/// The shortest run of opaque pixels worth a segment of its own, and the shortest transparent gap
/// worth splitting a segment at: a cache line (16 texels), below which looking up a segment costs
/// more than the pixels it saves.
const MIN_RUN: usize = 16;

/// The most segments recorded for a row; a busier row is one mixed segment from its first to its
/// last visible pixel, so a noisy texture does not grow a large index.
const MAX_ROW_SEGMENTS: usize = 32;

impl Texture {
    /// Wraps `pixels`, which must hold exactly `width * height` colors.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<Color>) -> Result<Self, RenderError> {
        check_dimensions(width, height, pixels.len())?;
        let spans = Spans::of(width, &pixels);
        Ok(Self::assemble((width, height), pixels, spans))
    }

    /// [`Self::from_rgba`] for pixels the caller knows are all fully opaque (a decoded video
    /// frame): the spans follow from the size alone, so no pixel is read.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::InvalidDimensions`] when `pixels` does not hold `width * height`
    /// colors.
    pub fn from_opaque_rgba(
        width: u32,
        height: u32,
        pixels: Vec<Color>,
    ) -> Result<Self, RenderError> {
        check_dimensions(width, height, pixels.len())?;
        debug_assert!(pixels.iter().all(|pixel| pixel.a == u8::MAX));
        let spans = Spans::opaque(width, height);
        Ok(Self::assemble((width, height), pixels, spans))
    }

    fn assemble((width, height): (u32, u32), pixels: Vec<Color>, spans: Spans) -> Self {
        Self {
            width,
            height,
            pixels,
            content_bounds: spans.content_bounds,
            row_bounds: spans.row_bounds,
            segments: spans.segments,
            segment_index: spans.segment_index,
            frame: FrameTag::default(),
        }
    }

    /// Whether this texture is a frame of `stream` ([`TextureStream::stamp`]).
    #[must_use]
    pub fn is_frame_of(&self, stream: &TextureStream) -> bool {
        self.frame.0.is_some_and(|(id, _)| id == stream.id)
    }

    /// The stream and revision [`TextureStream::stamp`] marked this texture with.
    pub(crate) fn stream_frame(&self) -> Option<(u32, u64)> {
        self.frame.0
    }

    /// The tight rectangle of the pixels with `a > 0` (`None` when every
    /// pixel is fully transparent).
    pub fn content_bounds(&self) -> Option<Rect> {
        self.content_bounds
    }

    /// Recomputes [`Self::content_bounds`] after [`Self::pixels`] was edited
    /// in place.
    pub fn refresh_content_bounds(&mut self) {
        let spans = Spans::of(self.width, &self.pixels);
        self.content_bounds = spans.content_bounds;
        self.row_bounds = spans.row_bounds;
        self.segments = spans.segments;
        self.segment_index = spans.segment_index;
        // Edited pixels are no longer the stream's frame.
        self.frame = FrameTag::default();
    }

    /// The segments of row `y` (see [`Self::segments`]); `None` for a row the index does not
    /// cover (pixels edited without [`Self::refresh_content_bounds`]).
    #[inline]
    fn segments_of(&self, y: usize) -> Option<&[Segment]> {
        let (&from, &to) = (self.segment_index.get(y)?, self.segment_index.get(y + 1)?);
        self.segments.get(from as usize..to as usize)
    }

    /// The `[start, end)` span of the pixels with `a > 0` in row `y`, `(0, 0)`
    /// when the row is empty. A row the bounds do not cover (pixels edited
    /// without [`Self::refresh_content_bounds`]) is taken whole.
    #[inline]
    pub(crate) fn row_span(&self, y: usize) -> (u32, u32) {
        self.row_bounds.get(y).copied().unwrap_or((0, self.width))
    }

    /// Decodes a PNG or JPEG, whichever the bytes hold; `DxLib` links both
    /// decoders. A game's `.ico` is read too.
    pub fn from_image_bytes(bytes: &[u8]) -> Result<Self, RenderError> {
        // An RGBA image is moved, not copied, out of the decoder; others are converted once.
        let image = image::load_from_memory(bytes)
            .or_else(|error| match largest_png_of_icon(bytes) {
                Some(png) => image::load_from_memory_with_format(png, image::ImageFormat::Png),
                None => Err(error),
            })
            .map_err(|e| RenderError::ImageDecode(e.to_string()))?
            .into_rgba8();
        let (width, height) = image.dimensions();
        Self::from_rgba(width, height, rgba_bytes_to_colors(image.into_raw()))
    }

    /// The `(width, height)` of the PNG or JPEG in `bytes`, read from its header without
    /// decoding its pixels; `None` when the bytes are not an image [`Self::from_image_bytes`]
    /// reads.
    pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
        image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    }

    /// Decodes PNG bytes into a texture; equivalent to [`Self::from_image_bytes`].
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ImageDecode`] when the bytes do not decode, or
    /// [`RenderError::InvalidDimensions`] when the pixel count does not match the decoded size.
    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self, RenderError> {
        Self::from_image_bytes(bytes)
    }

    /// The pixel at `(x, y)`, or transparent outside the texture.
    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x < self.width && y < self.height {
            let index = y as usize * self.width as usize + x as usize;
            self.pixels
                .get(index)
                .copied()
                .unwrap_or(Color::TRANSPARENT)
        } else {
            Color::TRANSPARENT
        }
    }

    /// The texture's pixels as a [`PixelView`].
    pub(crate) fn view(&self) -> PixelView<'_> {
        PixelView {
            pixels: &self.pixels,
            width: self.width,
            height: self.height,
        }
    }

    /// Alpha-blends the `src` region onto `dest` with its top-left at
    /// `(dest_x, dest_y)`. The region is clipped against the texture and all
    /// four edges of `dest`, so negative and off-screen positions are safe.
    pub fn blit_rect(&self, dest: &mut FrameBuffer, dest_x: i32, dest_y: i32, src: Rect) {
        self.blit_rect_with_opacity(dest, dest_x, dest_y, src, u8::MAX);
    }

    /// Like [`Self::blit_rect`], with every source pixel's alpha scaled by
    /// `opacity / 255` (rounded) first. Opacity 0 draws nothing.
    pub fn blit_rect_with_opacity(
        &self,
        dest: &mut FrameBuffer,
        dest_x: i32,
        dest_y: i32,
        src: Rect,
        opacity: u8,
    ) {
        self.blit_rect_toned(dest, dest_x, dest_y, src, opacity, [0; 3]);
    }

    /// Like [`Self::blit_rect_with_opacity`], each source pixel drawn with
    /// tone `offsets` first (red, green, blue, `0` unchanged; see
    /// [`crate::tone::apply_screen_tone`]).
    pub fn blit_rect_toned(
        &self,
        dest: &mut FrameBuffer,
        dest_x: i32,
        dest_y: i32,
        src: Rect,
        opacity: u8,
        offsets: [i32; 3],
    ) {
        if opacity == 0 {
            return;
        }
        // Pixels outside the content bounds are transparent and leave `dest`
        // alone, so the source shrinks to their intersection with `src`.
        let Some(bounds) = self.content_bounds else {
            return;
        };
        let (Some((left, right)), Some((top, bottom))) = (
            span_overlap(src.x, src.width, self.width, bounds.x, bounds.width),
            span_overlap(src.y, src.height, self.height, bounds.y, bounds.height),
        ) else {
            return;
        };
        let to_i32 = |delta: u32| i32::try_from(delta).unwrap_or(i32::MAX);
        let dest_x = dest_x.saturating_add(to_i32(left - src.x));
        let dest_y = dest_y.saturating_add(to_i32(top - src.y));
        let src = Rect::new(left, top, right - left, bottom - top);
        let (src_w, src_h) = (src.width, src.height);
        let Some((skip_x, start_x, copy_w)) = clip_axis(dest_x, src_w, dest.width) else {
            return;
        };
        let Some((skip_y, start_y, copy_h)) = clip_axis(dest_y, src_h, dest.height) else {
            return;
        };

        // `clip_axis` and the `min`s above keep every row of both spans inside the images.
        let src_stride = self.width as usize;
        let dst_stride = dest.width as usize;
        let sx0 = (src.x + skip_x) as usize;
        let dx0 = start_x as usize;
        let len = copy_w as usize;
        // Each row shrinks to the span of its visible pixels, so a transparent row is not
        // read and a transparent end of a row is not walked.
        let lut = (offsets != [0; 3]).then(|| tone_lut(offsets));
        let untoned = opacity == u8::MAX && offsets == [0; 3];
        for row in 0..copy_h as usize {
            let src_row = (src.y + skip_y) as usize + row;
            let (first, last) = self.row_span(src_row);
            let lo = sx0.max(first as usize);
            let hi = (sx0 + len).min(last as usize);
            if lo >= hi {
                continue;
            }
            let s0 = src_row * src_stride;
            let d0 = (start_y as usize + row) * dst_stride + dx0 + (lo - sx0);
            let (Some(src_px), Some(dst_px)) = (
                self.pixels.get(s0 + lo..s0 + hi),
                dest.pixels.get_mut(d0..d0 + (hi - lo)),
            ) else {
                continue;
            };
            if untoned {
                self.blit_row_segments(src_row, lo, src_px, dst_px);
            } else {
                blit_row_toned(src_px, dst_px, lut.as_ref(), opacity);
            }
        }
    }

    /// One untoned, fully opaque row piece: `src_px` is the part of row `y` from column `lo`.
    /// The recorded segments inside it are drawn, opaque ones copied whole and mixed ones through
    /// [`blit_row_untoned`] (transparent pixels skipped, translucent ones blended); the gaps
    /// between them are transparent and not read.
    fn blit_row_segments(&self, y: usize, lo: usize, src_px: &[Color], dst_px: &mut [Color]) {
        let Some(segments) = self.segments_of(y) else {
            blit_row_untoned(src_px, dst_px);
            return;
        };
        let hi = lo + src_px.len();
        for segment in segments {
            let (from, to) = (
                (segment.start as usize).max(lo),
                (segment.end as usize).min(hi),
            );
            if from >= to {
                if segment.start as usize >= hi {
                    break;
                }
                continue;
            }
            let (src_part, dst_part) =
                (&src_px[from - lo..to - lo], &mut dst_px[from - lo..to - lo]);
            if segment.opaque {
                dst_part.copy_from_slice(src_part);
            } else {
                blit_row_untoned(src_part, dst_part);
            }
        }
    }

    /// Whether every pixel of `rect` (clipped to the texture) is fully transparent.
    pub fn is_rect_transparent(&self, rect: Rect) -> bool {
        let Some(bounds) = self.content_bounds else {
            return true;
        };
        let (rx1, ry1) = (
            u64::from(rect.x) + u64::from(rect.width),
            u64::from(rect.y) + u64::from(rect.height),
        );
        let (bx1, by1) = (
            u64::from(bounds.x) + u64::from(bounds.width),
            u64::from(bounds.y) + u64::from(bounds.height),
        );
        if u64::from(rect.x) >= bx1
            || rx1 <= u64::from(bounds.x)
            || u64::from(rect.y) >= by1
            || ry1 <= u64::from(bounds.y)
        {
            return true;
        }
        if self.row_bounds.len() != self.height as usize {
            return self
                .rect_rows(rect)
                .all(|row| row.iter().all(|pixel| pixel.a == 0));
        }
        let x_end = u32::try_from(rx1.min(u64::from(self.width))).unwrap_or(self.width);
        let y_end = u32::try_from(ry1.min(u64::from(self.height))).unwrap_or(self.height);
        let stride = self.width as usize;
        (rect.y..y_end).all(|y| {
            let (first, last) = self.row_span(y as usize);
            let (lo, hi) = (first.max(rect.x), last.min(x_end));
            if lo >= hi {
                return true;
            }
            let start = y as usize * stride;
            self.pixels
                .get(start + lo as usize..start + hi as usize)
                .is_none_or(|row| row.iter().all(|pixel| pixel.a == 0))
        })
    }

    /// Whether `rect` lies inside the texture, is not empty, and holds only fully opaque pixels.
    pub fn is_rect_opaque(&self, rect: Rect) -> bool {
        rect.width > 0
            && rect.height > 0
            && rect.x.saturating_add(rect.width) <= self.width
            && rect.y.saturating_add(rect.height) <= self.height
            && self
                .rect_rows(rect)
                .all(|row| row.iter().all(|pixel| pixel.a == u8::MAX))
    }

    /// The rows of `rect` clipped to the texture, as slices.
    fn rect_rows(&self, rect: Rect) -> impl Iterator<Item = &[Color]> {
        let width = rect.width.min(self.width.saturating_sub(rect.x)) as usize;
        let height = rect.height.min(self.height.saturating_sub(rect.y)) as usize;
        let stride = self.width as usize;
        let (x, y) = (rect.x as usize, rect.y as usize);
        (0..height).filter_map(move |row| {
            let start = (y + row) * stride + x;
            self.pixels.get(start..start + width)
        })
    }

    /// Draws the `src` region stretched over the destination rectangle from
    /// `(x1, y1)` to `(x2, y2)` (right and bottom edges excluded), nearest
    /// pixel, with every pixel's alpha scaled by `opacity / 255` (`DxLib`'s
    /// `DrawExtendGraph` in its default nearest mode). An empty rectangle
    /// draws nothing.
    pub fn blit_rect_stretched(
        &self,
        dest: &mut FrameBuffer,
        rect: (i32, i32, i32, i32),
        src: Rect,
        opacity: u8,
    ) {
        blit_stretched(dest, self.view(), rect, src, opacity);
    }
}

/// [`Texture::blit_rect_stretched`] over any pixels: the `src` region of `view` stretched, nearest
/// pixel, over `(x1, y1)..(x2, y2)` of `dest`, every pixel's alpha scaled by `opacity / 255`.
///
/// The source column of destination column `x` is `src.x + (x - x1) * src.width / (x2 - x1)`.
/// It is stepped along the row as an exact integer quotient and remainder instead of divided
/// for every pixel, so the inner loop is a load, a test and a store.
pub(crate) fn blit_stretched(
    dest: &mut FrameBuffer,
    view: PixelView<'_>,
    (x1, y1, x2, y2): (i32, i32, i32, i32),
    src: Rect,
    opacity: u8,
) {
    if opacity == 0 || x2 <= x1 || y2 <= y1 || src.width == 0 || src.height == 0 {
        return;
    }
    let (w, h) = (i64::from(x2) - i64::from(x1), i64::from(y2) - i64::from(y1));
    let visible_x = i64::from(x1).max(0)..i64::from(x2).min(i64::from(dest.width));
    let visible_y = i64::from(y1).max(0)..i64::from(y2).min(i64::from(dest.height));
    let dst_stride = dest.width as usize;
    let src_stride = view.width as usize;
    let (Ok(first_x), Ok(last_x)) = (
        usize::try_from(visible_x.start),
        usize::try_from(visible_x.end),
    ) else {
        return;
    };
    if first_x >= last_x {
        return;
    }
    let columns = ColumnStep::new(visible_x.start - i64::from(x1), src.width, w);
    for dy in visible_y {
        let sy = (dy - i64::from(y1)) * i64::from(src.height) / h;
        let sy = src.y + u32::try_from(sy).unwrap_or(0);
        if sy >= view.height {
            continue;
        }
        let (Some(s0), Ok(dy)) = ((sy as usize).checked_mul(src_stride), usize::try_from(dy))
        else {
            continue;
        };
        let Some(src_row) = view.pixels.get(s0..s0 + src_stride) else {
            continue;
        };
        let Some(dst_row) = dest
            .pixels
            .get_mut(dy * dst_stride + first_x..dy * dst_stride + last_x)
        else {
            continue;
        };
        stretch_row(src_row, src.x as usize, dst_row, columns, opacity);
    }
}

/// The source columns of a stretched row: `(offset + i) * src / dest` for `i = 0, 1, ...`, as a
/// quotient and a remainder that advance by `src / dest` and `src % dest` each pixel.
#[derive(Debug, Clone, Copy)]
struct ColumnStep {
    quotient: u64,
    remainder: u64,
    whole: u64,
    fraction: u64,
    dest: u64,
}

impl ColumnStep {
    /// The step for a row `dest` pixels wide showing `src` source pixels, starting `offset`
    /// pixels into it (`0 <= offset`).
    fn new(offset: i64, src: u32, dest: i64) -> Self {
        let dest = u64::try_from(dest).unwrap_or(1).max(1);
        let src = u64::from(src);
        let start = u64::try_from(offset).unwrap_or(0).saturating_mul(src);
        Self {
            quotient: start / dest,
            remainder: start % dest,
            whole: src / dest,
            fraction: src % dest,
            dest,
        }
    }

    /// The column of this pixel, and the step moved on to the next.
    #[inline(always)]
    fn next(&mut self) -> u64 {
        let column = self.quotient;
        self.quotient += self.whole;
        self.remainder += self.fraction;
        if self.remainder >= self.dest {
            self.remainder -= self.dest;
            self.quotient += 1;
        }
        column
    }
}

/// One row of [`blit_stretched`]: each pixel of `dst` takes the source pixel of its column
/// (`first` plus the step's column) over it; a column outside `src_row` is transparent.
#[inline]
fn stretch_row(
    src_row: &[Color],
    first: usize,
    dst: &mut [Color],
    mut columns: ColumnStep,
    opacity: u8,
) {
    for dst_px in dst {
        let column = usize::try_from(columns.next()).unwrap_or(usize::MAX);
        let Some(&src_px) = src_row.get(first.saturating_add(column)) else {
            continue;
        };
        if src_px.a == 0 {
            continue;
        }
        blit_pixel(with_opacity(src_px, opacity), dst_px);
    }
}

impl Texture {
    /// The `src` region resampled to `size` with bilinear filtering (`DxLib`'s
    /// `DX_DRAWMODE_BILINEAR`), mirrored on the axes `flip` names. Sampling is clamped to `src`
    /// and alpha-weighted, so a transparent neighbour does not bleed its color into an edge.
    ///
    /// A large result is mixed in strips of rows on rayon's threads (on the calling thread on
    /// wasm32 and for a small one): each row is mixed from its own taps only, so the strips make
    /// the very pixels one pass does.
    pub fn resampled_bilinear(&self, src: Rect, size: (u32, u32), flip: (bool, bool)) -> Texture {
        let (w, h) = size;
        let pixels = (w as usize).saturating_mul(h as usize);
        self.resampled_bilinear_split(src, size, flip, Split::for_pixels(pixels))
    }

    /// [`Self::resampled_bilinear`] with the rows split as `split` says.
    pub(crate) fn resampled_bilinear_split(
        &self,
        src: Rect,
        size: (u32, u32),
        flip: (bool, bool),
        split: Split,
    ) -> Texture {
        let (w, h) = size;
        if w == 0 || h == 0 || src.width == 0 || src.height == 0 {
            return Texture::default();
        }
        let columns: Vec<BilinearTap> = (0..w)
            .map(|x| BilinearTap::new(if flip.0 { w - 1 - x } else { x }, w, src.width))
            .collect();
        let mut pixels = vec![Color::TRANSPARENT; w as usize * h as usize];
        let view = self.view();
        row_strips(split, &mut pixels, w as usize, |first_row, strip| {
            for (offset, out) in strip.chunks_exact_mut(w as usize).enumerate() {
                let y = u32::try_from(first_row + offset).unwrap_or(u32::MAX);
                let row = BilinearTap::new(if flip.1 { h - 1 - y } else { y }, h, src.height);
                view.write_bilinear_row(src, &columns, row, out);
            }
        });
        // `pixels` holds exactly `w * h` colors, so building cannot fail.
        Texture::from_rgba(w, h, pixels).unwrap_or_default()
    }
}

/// Row-major pixels of a `width` x `height` image, read as [`Texture::get_pixel`] reads them
/// (transparent outside the image).
#[derive(Clone, Copy)]
pub(crate) struct PixelView<'a> {
    pub(crate) pixels: &'a [Color],
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl PixelView<'_> {
    /// The pixel at `(x, y)`, transparent outside the image.
    fn get(&self, x: u32, y: u32) -> Color {
        if x < self.width && y < self.height {
            let index = y as usize * self.width as usize + x as usize;
            self.pixels
                .get(index)
                .copied()
                .unwrap_or(Color::TRANSPARENT)
        } else {
            Color::TRANSPARENT
        }
    }

    /// Appends one row of a bilinear resample of the `src` region to `out`: the destination
    /// row whose source rows and weight are `row`, one color per tap of `columns`.
    fn push_bilinear_row(
        &self,
        src: Rect,
        columns: &[BilinearTap],
        row: BilinearTap,
        out: &mut Vec<Color>,
    ) {
        let start = out.len();
        out.resize(start + columns.len(), Color::TRANSPARENT);
        self.write_bilinear_row(src, columns, row, &mut out[start..]);
    }

    /// Writes one row of a bilinear resample of the `src` region into `out`: the destination
    /// row whose source rows and weight are `row`, one color per tap of `columns` (`out` holds
    /// as many).
    fn write_bilinear_row(
        &self,
        src: Rect,
        columns: &[BilinearTap],
        row: BilinearTap,
        out: &mut [Color],
    ) {
        let inside = u64::from(src.x) + u64::from(src.width) <= u64::from(self.width)
            && u64::from(src.y) + u64::from(src.height) <= u64::from(self.height);
        if inside {
            // Both source rows are sliced once; a tap's column indexes them directly.
            let stride = self.width as usize;
            let row_at = |tap_y: u32| {
                let start = (src.y + tap_y) as usize * stride + src.x as usize;
                &self.pixels[start..start + src.width as usize]
            };
            let (top, bottom) = (row_at(row.first), row_at(row.second));
            for (out, column) in out.iter_mut().zip(columns) {
                let (a, b) = (column.first as usize, column.second as usize);
                *out = mix_bilinear(
                    [top[a], top[b], bottom[a], bottom[b]],
                    (column.weight, row.weight),
                );
            }
            return;
        }
        for (out, column) in out.iter_mut().zip(columns) {
            let at = |tap_x: u32, tap_y: u32| self.get(src.x + tap_x, src.y + tap_y);
            *out = mix_bilinear(
                [
                    at(column.first, row.first),
                    at(column.second, row.first),
                    at(column.first, row.second),
                    at(column.second, row.second),
                ],
                (column.weight, row.weight),
            );
        }
    }
}

/// Draws the `src` region of `image` resampled bilinearly to `size`, its top-left corner at
/// `(x, y)` of `dest`, its alpha scaled by `opacity / 255`: the pixels
/// [`Texture::resampled_bilinear`] followed by [`Texture::blit_rect_with_opacity`] draw, row by
/// row into reused scratch buffers instead of through a new texture.
pub(crate) fn blit_bilinear(
    dest: &mut FrameBuffer,
    image: PixelView<'_>,
    src: Rect,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    opacity: u8,
) {
    if opacity == 0 || w == 0 || h == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    let (Some((skip_x, start_x, copy_w)), Some((skip_y, start_y, copy_h))) =
        (clip_axis(x, w, dest.width), clip_axis(y, h, dest.height))
    else {
        return;
    };
    let dst_stride = dest.width as usize;
    scratch::with_vec(&scratch::BILINEAR_TAPS, |columns| {
        columns.extend((skip_x..skip_x + copy_w).map(|cx| BilinearTap::new(cx, w, src.width)));
        scratch::with_vec(&scratch::COLORS, |row_px| {
            for r in 0..copy_h {
                let row = BilinearTap::new(skip_y + r, h, src.height);
                row_px.clear();
                image.push_bilinear_row(src, columns, row, row_px);
                let d0 = (start_y + r) as usize * dst_stride + start_x as usize;
                let Some(dst) = dest.pixels.get_mut(d0..d0 + copy_w as usize) else {
                    continue;
                };
                if opacity == u8::MAX {
                    blit_row_untoned(row_px, dst);
                } else {
                    blit_row_toned(row_px, dst, None, opacity);
                }
            }
        });
    });
}

/// The two source pixels an axis of a bilinear resample blends for one destination pixel, and the
/// weight (`0..=256`) of the second.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BilinearTap {
    pub(crate) first: u32,
    pub(crate) second: u32,
    pub(crate) weight: u32,
}

impl BilinearTap {
    /// The taps of destination pixel `index` of `dest` pixels over `src` source pixels: its center
    /// maps to `(index + 0.5) * src / dest - 0.5` in source space, clamped to the source edges.
    #[inline]
    pub(crate) fn new(index: u32, dest: u32, src: u32) -> Self {
        let dest = i64::from(dest);
        let numerator = (2 * i64::from(index) + 1) * i64::from(src) - dest;
        let denominator = 2 * dest;
        let floor = numerator.div_euclid(denominator);
        let weight = numerator.rem_euclid(denominator) * 256 / denominator;
        let last = i64::from(src) - 1;
        let clamp = |value: i64| u32::try_from(value.clamp(0, last)).unwrap_or(0);
        Self {
            first: clamp(floor),
            second: clamp(floor + 1),
            weight: u32::try_from(weight).unwrap_or(0),
        }
    }
}

/// The blend of four taps (top-left, top-right, bottom-left, bottom-right) at the weights `(x, y)`
/// (`0..=256`). Colors are weighted by their alpha, so fully transparent taps contribute none.
///
/// The weights sum to `65536`, so with equal alphas `a` cancels out of every channel and no
/// division is needed; otherwise all sums fit `u32` (at most `4_269_834_240` with the rounding).
#[inline(always)]
pub(crate) fn mix_bilinear(taps: [Color; 4], (wx, wy): (u32, u32)) -> Color {
    let [t0, t1, t2, t3] = taps;
    let packed = t0.to_u32_rgba();
    if packed == t1.to_u32_rgba() && packed == t2.to_u32_rgba() && packed == t3.to_u32_rgba() {
        return t0;
    }
    if (t0.a | t1.a | t2.a | t3.a) == 0 {
        return Color::TRANSPARENT;
    }
    let w0 = (256 - wx) * (256 - wy);
    let w1 = wx * (256 - wy);
    let w2 = (256 - wx) * wy;
    let w3 = wx * wy;
    if t0.a == t1.a && t0.a == t2.a && t0.a == t3.a {
        // Red and blue share one `u64` (blue in the high half): each half's sum stays below
        // `2^32`, so one multiply per tap weights both and one shift rounds both.
        let rb = |c: Color| u64::from(c.r) | (u64::from(c.b) << 32);
        let rb_sum = u64::from(w0) * rb(t0)
            + u64::from(w1) * rb(t1)
            + u64::from(w2) * rb(t2)
            + u64::from(w3) * rb(t3);
        let rb_mixed = (rb_sum + 0x0000_8000_0000_8000) >> 16;
        let g_sum = w0 * u32::from(t0.g)
            + w1 * u32::from(t1.g)
            + w2 * u32::from(t2.g)
            + w3 * u32::from(t3.g);
        return Color {
            r: (rb_mixed & 0xFF) as u8,
            g: u8::try_from((g_sum + 32768) >> 16).unwrap_or(u8::MAX),
            b: ((rb_mixed >> 32) & 0xFF) as u8,
            a: t0.a,
        };
    }
    let a0 = w0 * u32::from(t0.a);
    let a1 = w1 * u32::from(t1.a);
    let a2 = w2 * u32::from(t2.a);
    let a3 = w3 * u32::from(t3.a);
    let alpha_sum = a0 + a1 + a2 + a3;
    if alpha_sum == 0 {
        // Every visible tap has weight zero.
        return Color::TRANSPARENT;
    }
    let channel = |c0: u8, c1: u8, c2: u8, c3: u8| {
        let sum = a0 * u32::from(c0) + a1 * u32::from(c1) + a2 * u32::from(c2) + a3 * u32::from(c3);
        u8::try_from((sum + alpha_sum / 2) / alpha_sum).unwrap_or(u8::MAX)
    };
    Color {
        r: channel(t0.r, t1.r, t2.r, t3.r),
        g: channel(t0.g, t1.g, t2.g, t3.g),
        b: channel(t0.b, t1.b, t2.b, t3.b),
        a: u8::try_from((alpha_sum + 32768) >> 16).unwrap_or(u8::MAX),
    }
}

/// `color` with its alpha scaled by `opacity / 255`, rounded.
#[inline(always)]
pub(crate) fn with_opacity(color: Color, opacity: u8) -> Color {
    if opacity == u8::MAX || color.a == 0 {
        return color;
    }
    if color.a == u8::MAX {
        return Color {
            a: opacity,
            ..color
        };
    }
    // `(a * opacity + 127) / 255` for every pair of bytes, without the division.
    let t = u32::from(color.a) * u32::from(opacity) + 128;
    Color {
        a: u8::try_from((t + (t >> 8)) >> 8).unwrap_or(u8::MAX),
        ..color
    }
}

/// One row of an untoned, fully opaque blit: transparent pixels leave `dst` alone, opaque ones
/// replace, the ones between blend.
///
/// Four pixels go at a time: their alphas are packed into one word, so that a run of four
/// transparent pixels is skipped without touching the destination and a run of four opaque ones
/// is one 16-byte copy (a single vector store on NEON and SSE2). Only a chunk with a
/// semi-transparent pixel, and the up to three pixels left over, take the pixel-by-pixel path.
fn blit_row_untoned(src: &[Color], dst: &mut [Color]) {
    let (src_chunks, src_rest) = src.as_chunks::<4>();
    let (dst_chunks, dst_rest) = dst.as_chunks_mut::<4>();
    for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let alphas = u32::from(s[0].a)
            | (u32::from(s[1].a) << 8)
            | (u32::from(s[2].a) << 16)
            | (u32::from(s[3].a) << 24);
        if alphas == 0 {
            continue;
        }
        if alphas == u32::MAX {
            *d = *s;
            continue;
        }
        for (&src_px, dst_px) in s.iter().zip(d.iter_mut()) {
            blit_pixel(src_px, dst_px);
        }
    }
    for (&src_px, dst_px) in src_rest.iter().zip(dst_rest.iter_mut()) {
        blit_pixel(src_px, dst_px);
    }
}

/// One row of a toned or translucent blit. A chunk of four transparent pixels is skipped without
/// touching `dst` or the tone tables (toning keeps alpha, and a zero alpha stays zero under any
/// opacity); the other chunks, and the up to three pixels left over, go pixel by pixel.
fn blit_row_toned(src: &[Color], dst: &mut [Color], lut: Option<&[[u8; 256]; 3]>, opacity: u8) {
    let (src_chunks, src_rest) = src.as_chunks::<4>();
    let (dst_chunks, dst_rest) = dst.as_chunks_mut::<4>();
    for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let alphas = u32::from(s[0].a)
            | (u32::from(s[1].a) << 8)
            | (u32::from(s[2].a) << 16)
            | (u32::from(s[3].a) << 24);
        if alphas == 0 {
            continue;
        }
        if alphas == u32::MAX && lut.is_none() {
            // Four opaque pixels, untoned: each takes the same alpha, `opacity` itself
            // (`(255 * opacity + 127) / 255`), so the per-pixel alpha tests and the opacity
            // rounding are skipped.
            for (&src_px, dst_px) in s.iter().zip(d.iter_mut()) {
                let color = Color {
                    a: opacity,
                    ..src_px
                };
                *dst_px = color.blend_over(*dst_px);
            }
            continue;
        }
        for (&src_px, dst_px) in s.iter().zip(d.iter_mut()) {
            blit_pixel_toned(src_px, dst_px, lut, opacity);
        }
    }
    for (&src_px, dst_px) in src_rest.iter().zip(dst_rest.iter_mut()) {
        blit_pixel_toned(src_px, dst_px, lut, opacity);
    }
}

/// `src`, toned by `lut` when there is one and scaled by `opacity`, over `dst`.
#[inline]
fn blit_pixel_toned(src: Color, dst: &mut Color, lut: Option<&[[u8; 256]; 3]>, opacity: u8) {
    if src.a == 0 {
        return;
    }
    let mut color = src;
    if let Some([r_lut, g_lut, b_lut]) = lut {
        color.r = r_lut[usize::from(color.r)];
        color.g = g_lut[usize::from(color.g)];
        color.b = b_lut[usize::from(color.b)];
    }
    blit_pixel(with_opacity(color, opacity), dst);
}

/// `src` over `dst`, leaving `dst` alone where `src` is transparent.
#[inline]
fn blit_pixel(src: Color, dst: &mut Color) {
    match src.a {
        0 => {}
        u8::MAX => *dst = src,
        _ => *dst = src.blend_over(*dst),
    }
}

/// What a texture records about its pixels when it is built.
#[derive(Default)]
struct Spans {
    content_bounds: Option<Rect>,
    row_bounds: Vec<(u32, u32)>,
    segments: Vec<Segment>,
    segment_index: Vec<u32>,
}

impl Spans {
    /// What [`Self::of`] finds in a `width` x `height` image whose every pixel is opaque: each
    /// row is one segment.
    fn opaque(width: u32, height: u32) -> Self {
        if width == 0 {
            return Self::default();
        }
        let rows = height as usize;
        let row = Segment {
            start: 0,
            end: width,
            // A row shorter than a run is recorded as a mixed one.
            opaque: width as usize >= MIN_RUN,
        };
        Self {
            content_bounds: (height > 0).then(|| Rect::new(0, 0, width, height)),
            row_bounds: vec![(0, width); rows],
            segments: vec![row; rows],
            segment_index: (0..=height).collect(),
        }
    }

    /// The tight rectangle of the pixels with `a > 0` of a `width`-wide row-major image (`None`
    /// when there is none), each row's `[start, end)` span of them (`(0, 0)` for an empty row)
    /// and each row's [`Segment`]s.
    fn of(width: u32, pixels: &[Color]) -> Self {
        let stride = width as usize;
        if stride == 0 {
            return Self::default();
        }
        let to_u32 = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        let (mut left, mut right) = (usize::MAX, 0);
        let (mut top, mut bottom) = (usize::MAX, 0);
        let rows = pixels.len() / stride;
        let mut row_bounds = Vec::with_capacity(rows);
        let mut segments = Vec::new();
        let mut segment_index = Vec::with_capacity(rows + 1);
        segment_index.push(0);
        for (y, row) in pixels.chunks_exact(stride).enumerate() {
            if let Some(first) = row.iter().position(|pixel| pixel.a != 0) {
                let last = row.iter().rposition(|pixel| pixel.a != 0).unwrap_or(first);
                row_bounds.push((to_u32(first), to_u32(last + 1)));
                left = left.min(first);
                right = right.max(last);
                top = top.min(y);
                bottom = y;
                let from = segments.len();
                row_segments(&row[..=last], first, &mut segments);
                if segments.len() - from > MAX_ROW_SEGMENTS {
                    segments.truncate(from);
                    segments.push(Segment {
                        start: to_u32(first),
                        end: to_u32(last + 1),
                        opaque: false,
                    });
                }
            } else {
                row_bounds.push((0, 0));
            }
            segment_index.push(to_u32(segments.len()));
        }
        let content_bounds = (top != usize::MAX).then(|| {
            Rect::new(
                to_u32(left),
                to_u32(top),
                to_u32(right - left + 1),
                to_u32(bottom - top + 1),
            )
        });
        Self {
            content_bounds,
            row_bounds,
            segments,
            segment_index,
        }
    }
}

/// Pushes the segments of `row[first..]` (`row` ends at its last visible pixel): stretches of
/// visible pixels split at transparent gaps of [`MIN_RUN`] or more, with the runs of [`MIN_RUN`]
/// or more opaque pixels inside them carved out as opaque segments.
fn row_segments(row: &[Color], first: usize, out: &mut Vec<Segment>) {
    let to_u32 = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
    let mut push = |start: usize, end: usize, opaque: bool| {
        if start < end {
            out.push(Segment {
                start: to_u32(start),
                end: to_u32(end),
                opaque,
            });
        }
    };
    // `mixed` is where the pending non-opaque stretch starts; `seen` the end of its last visible
    // pixel.
    let (mut mixed, mut seen) = (first, first);
    let mut x = first;
    while x < row.len() {
        if row[x].a == 0 {
            let gap_end = row[x..]
                .iter()
                .position(|pixel| pixel.a != 0)
                .map_or(row.len(), |n| x + n);
            if gap_end - x >= MIN_RUN {
                push(mixed, seen, false);
                mixed = gap_end;
                seen = gap_end;
            }
            x = gap_end;
        } else if row[x].a == u8::MAX {
            let end = row[x..]
                .iter()
                .position(|pixel| pixel.a != u8::MAX)
                .map_or(row.len(), |n| x + n);
            if end - x >= MIN_RUN {
                push(mixed, x, false);
                push(x, end, true);
                mixed = end;
            }
            seen = end;
            x = end;
        } else {
            x += 1;
            seen = x;
        }
    }
    push(mixed, seen, false);
}

/// Errs unless `len` colors fill a `width` x `height` image.
fn check_dimensions(width: u32, height: u32, len: usize) -> Result<(), RenderError> {
    if (width as usize).checked_mul(height as usize) == Some(len) {
        Ok(())
    } else {
        Err(RenderError::InvalidDimensions { width, height })
    }
}

/// The overlap `[start, end)` of the span `pos..pos + len` (clipped to
/// `0..limit`) with the span `from..from + extent`, `None` when empty.
fn span_overlap(pos: u32, len: u32, limit: u32, from: u32, extent: u32) -> Option<(u32, u32)> {
    let span_end = pos.saturating_add(len.min(limit.saturating_sub(pos)));
    let start = pos.max(from);
    let end = span_end.min(from.saturating_add(extent));
    (start < end).then_some((start, end))
}

/// Clips a span of `len` pixels placed at `pos` against `0..limit`.
/// Returns `(source pixels skipped, first destination pixel, visible length)`,
/// or `None` when nothing is visible.
fn clip_axis(pos: i32, len: u32, limit: u32) -> Option<(u32, u32, u32)> {
    let (skip, start) = match u32::try_from(pos) {
        Ok(start) => (0, start),
        Err(_) => (pos.unsigned_abs(), 0),
    };
    let visible = len.checked_sub(skip)?.min(limit.checked_sub(start)?);
    (visible > 0).then_some((skip, start, visible))
}

/// The largest PNG an `.ico` holds. The `.ico` reader takes only those with an alpha channel or a
/// palette, and many a game's icon has neither.
fn largest_png_of_icon(bytes: &[u8]) -> Option<&[u8]> {
    let entries = bytes.strip_prefix(&[0, 0, 1, 0])?;
    let count = u16::from_le_bytes(entries.get(..2)?.try_into().ok()?);
    let number = |at: &[u8]| usize::try_from(u32::from_le_bytes(at.try_into().ok()?)).ok();
    entries
        .get(2..)?
        .as_chunks::<16>()
        .0
        .iter()
        .take(usize::from(count))
        .filter_map(|entry| {
            let (len, start) = (number(&entry[8..12])?, number(&entry[12..16])?);
            bytes.get(start..start.checked_add(len)?)
        })
        .filter(|data| data.starts_with(b"\x89PNG"))
        .max_by_key(|data| data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game's icon may hold a PNG with no alpha channel, which the `.ico` reader refuses.
    #[test]
    fn an_icon_holding_a_png_without_alpha_is_read() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2, 2, image::Rgb([10, 20, 30]))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("a PNG");
        let png = png.into_inner();
        let mut ico = vec![0, 0, 1, 0, 1, 0, 2, 2, 0, 0, 1, 0, 24, 0];
        ico.extend_from_slice(&u32::try_from(png.len()).expect("small").to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&png);
        let texture = Texture::from_image_bytes(&ico).expect("an icon");
        assert_eq!((texture.width, texture.height), (2, 2));
        assert_eq!(texture.get_pixel(1, 1), Color::rgb(10, 20, 30));
        assert!(Texture::from_image_bytes(&ico[..30]).is_err());
    }

    /// The nearest-pixel stretch as it was defined: a division for every pixel.
    #[allow(clippy::cast_possible_truncation, reason = "small test coordinates")]
    fn stretched_by_division(
        dest: &mut FrameBuffer,
        texture: &Texture,
        (x1, y1, x2, y2): (i32, i32, i32, i32),
        src: Rect,
        opacity: u8,
    ) {
        if opacity == 0 || x2 <= x1 || y2 <= y1 || src.width == 0 || src.height == 0 {
            return;
        }
        let (w, h) = (i64::from(x2 - x1), i64::from(y2 - y1));
        for dy in i64::from(y1).max(0)..i64::from(y2).min(i64::from(dest.height)) {
            let sy =
                src.y + u32::try_from((dy - i64::from(y1)) * i64::from(src.height) / h).unwrap();
            for dx in i64::from(x1).max(0)..i64::from(x2).min(i64::from(dest.width)) {
                let sx =
                    src.x + u32::try_from((dx - i64::from(x1)) * i64::from(src.width) / w).unwrap();
                if sx >= texture.width || sy >= texture.height {
                    continue;
                }
                let at = dy as usize * dest.width as usize + dx as usize;
                blit_pixel(
                    with_opacity(texture.get_pixel(sx, sy), opacity),
                    &mut dest.pixels[at],
                );
            }
        }
    }

    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "test patterns wrap into bytes"
    )]
    fn the_stepped_stretch_equals_the_division_for_every_size_clip_and_opacity() {
        let pixels: Vec<Color> = (0..23u32 * 17)
            .map(|i| {
                Color::rgba(
                    (i * 7) as u8,
                    (i * 13) as u8,
                    (i * 29) as u8,
                    [0, 90, 255, 200][i as usize % 4],
                )
            })
            .collect();
        let texture = Texture::from_rgba(23, 17, pixels).unwrap();
        let backdrop: Vec<Color> = (0..40u32 * 30)
            .map(|i| {
                Color::rgba(
                    i as u8,
                    (i / 3) as u8,
                    9,
                    if i % 5 == 0 { 120 } else { 255 },
                )
            })
            .collect();
        let sources = [
            Rect::new(0, 0, 23, 17),
            Rect::new(3, 2, 11, 9),
            Rect::new(20, 0, 8, 17),
        ];
        let rects = [
            (0, 0, 40, 30),
            (-7, -5, 13, 9),
            (5, 3, 6, 4),
            (31, 22, 77, 61),
            (-50, 4, 3, 29),
            (2, 2, 25, 19),
        ];
        for src in sources {
            for rect in rects {
                for opacity in [255u8, 128, 1] {
                    let mut stepped = FrameBuffer::new(40, 30);
                    stepped.pixels.clone_from(&backdrop);
                    let mut divided = stepped.clone();
                    texture.blit_rect_stretched(&mut stepped, rect, src, opacity);
                    stretched_by_division(&mut divided, &texture, rect, src, opacity);
                    assert!(
                        stepped.pixels == divided.pixels,
                        "{src:?} {rect:?} {opacity}"
                    );
                }
            }
        }
    }
    use image::ImageEncoder;
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::PngEncoder;
    use pretty_assertions::assert_eq;

    /// A 4 x 4 texture whose pixel `(x, y)` is `rgb(x, y, 1)`.
    fn gradient() -> Texture {
        let pixels = (0..4)
            .flat_map(|y| (0..4).map(move |x| Color::rgb(x, y, 1)))
            .collect();
        Texture::from_rgba(4, 4, pixels).unwrap()
    }

    /// Pixels of `fb` that are not the black background.
    fn painted(fb: &FrameBuffer) -> Vec<(u32, u32, Color)> {
        (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter_map(|(x, y)| fb.get_pixel(x, y).map(|c| (x, y, c)))
            .filter(|&(_, _, c)| c != Color::BLACK)
            .collect()
    }

    /// Opaque pixels that differ by position.
    fn opaque_pixels(width: u32, height: u32) -> Vec<Color> {
        (0..width * height)
            .map(|i| {
                let [r, g, b, _] = i.wrapping_mul(2_654_435_761).to_le_bytes();
                Color::rgb(r, g, b)
            })
            .collect()
    }

    #[test]
    fn an_opaque_texture_equals_the_scanned_one() {
        let sizes = [
            (0, 0),
            (0, 3),
            (3, 0),
            (1, 1),
            (7, 5),
            (15, 2),
            (16, 2),
            (17, 3),
            (41, 9),
        ];
        for (width, height) in sizes {
            let pixels = opaque_pixels(width, height);
            let scanned = Texture::from_rgba(width, height, pixels.clone()).unwrap();
            let opaque = Texture::from_opaque_rgba(width, height, pixels).unwrap();
            let size = (width, height);
            assert_eq!(opaque.pixels, scanned.pixels, "{size:?}");
            assert_eq!(opaque.content_bounds, scanned.content_bounds, "{size:?}");
            assert_eq!(opaque.row_bounds, scanned.row_bounds, "{size:?}");
            assert_eq!(opaque.segments, scanned.segments, "{size:?}");
            assert_eq!(opaque.segment_index, scanned.segment_index, "{size:?}");
            let src = Rect::new(0, 0, width, height);
            for (x, y, opacity) in [(0, 0, 255), (-3, 2, 255), (5, -1, 128)] {
                let mut wanted = FrameBuffer::new(24, 12);
                let mut got = wanted.clone();
                scanned.blit_rect_with_opacity(&mut wanted, x, y, src, opacity);
                opaque.blit_rect_with_opacity(&mut got, x, y, src, opacity);
                assert_eq!(got.pixels, wanted.pixels, "{size:?} at ({x}, {y})");
            }
        }
    }

    #[test]
    fn an_opaque_texture_checks_its_dimensions() {
        let pixels = opaque_pixels(3, 2);
        assert!(Texture::from_opaque_rgba(2, 2, pixels).is_err());
    }

    #[test]
    fn a_stream_stamp_is_not_content_and_does_not_outlive_an_edit() {
        let mut stream = TextureStream::new();
        let mut texture = gradient();
        let plain = texture.clone();
        stream.stamp(&mut texture);
        let first = texture.stream_frame().unwrap();
        stream.stamp(&mut texture);
        let second = texture.stream_frame().unwrap();
        assert_eq!(first.0, second.0);
        assert!(second.1 > first.1);
        assert_ne!(TextureStream::new().id, first.0);
        assert_eq!(texture, plain);
        assert_eq!(texture.clone().stream_frame(), None);
        texture.refresh_content_bounds();
        assert_eq!(texture.stream_frame(), None);
    }

    #[test]
    fn validates_dimensions() {
        assert!(Texture::from_rgba(2, 2, vec![Color::RED; 4]).is_ok());
        assert!(Texture::from_rgba(0, 0, Vec::new()).is_ok());
        for (w, h, len) in [(2, 2, 3), (2, 2, 5), (3, 1, 0)] {
            assert!(matches!(
                Texture::from_rgba(w, h, vec![Color::RED; len]),
                Err(RenderError::InvalidDimensions { .. })
            ));
        }
    }

    #[test]
    fn get_pixel_outside_is_transparent() {
        let t = gradient();
        assert_eq!(t.get_pixel(3, 3), Color::rgb(3, 3, 1));
        assert_eq!(t.get_pixel(4, 0), Color::TRANSPARENT);
        assert_eq!(t.get_pixel(0, 4), Color::TRANSPARENT);
    }

    /// A 4 x 4 texture: opaque except a transparent pixel at (1, 1) and a half-transparent one
    /// at (3, 2).
    fn holey() -> Texture {
        let mut texture = Texture::from_rgba(4, 4, vec![Color::RED; 16]).unwrap();
        texture.pixels[5] = Color::TRANSPARENT;
        texture.pixels[2 * 4 + 3] = Color::rgba(0, 0, 255, 100);
        texture.refresh_content_bounds();
        texture
    }

    /// A `w` x `h` texture, transparent but for the opaque `rect`.
    fn margined(w: u32, h: u32, rect: Rect) -> Texture {
        let pixels = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let inside = x >= rect.x
                    && x < rect.x + rect.width
                    && y >= rect.y
                    && y < rect.y + rect.height;
                if inside {
                    Color::rgb(u8::try_from(x).unwrap(), u8::try_from(y).unwrap(), 9)
                } else {
                    Color::TRANSPARENT
                }
            })
            .collect();
        Texture::from_rgba(w, h, pixels).unwrap()
    }

    #[test]
    fn content_bounds_are_the_tight_box_of_the_visible_pixels() {
        let clear = Texture::from_rgba(4, 3, vec![Color::TRANSPARENT; 12]).unwrap();
        assert_eq!(clear.content_bounds(), None);
        assert_eq!(Texture::default().content_bounds(), None);
        let full = Texture::from_rgba(2, 2, vec![Color::RED; 4]).unwrap();
        assert_eq!(full.content_bounds(), Some(Rect::new(0, 0, 2, 2)));
        let boxed = margined(8, 6, Rect::new(2, 1, 3, 4));
        assert_eq!(boxed.content_bounds(), Some(Rect::new(2, 1, 3, 4)));
        // One pixel with a tiny alpha counts as content.
        let mut faint = Texture::from_rgba(5, 5, vec![Color::TRANSPARENT; 25]).unwrap();
        faint.pixels[3 * 5 + 4] = Color::rgba(1, 2, 3, 1);
        assert_eq!(faint.content_bounds(), None, "stale until refreshed");
        faint.refresh_content_bounds();
        assert_eq!(faint.content_bounds(), Some(Rect::new(4, 3, 1, 1)));
    }

    #[test]
    fn blitting_skips_the_transparent_margins_without_changing_a_pixel() {
        let boxed = margined(12, 9, Rect::new(3, 2, 5, 4));
        let clear = Texture::from_rgba(12, 9, vec![Color::TRANSPARENT; 108]).unwrap();
        let backdrop = Color::rgb(7, 7, 7);
        let srcs = [
            Rect::new(0, 0, 12, 9),
            Rect::new(2, 1, 4, 3),
            Rect::new(5, 4, 20, 20),
            Rect::new(0, 0, 3, 9),
            Rect::new(8, 0, 4, 9),
            Rect::new(11, 8, 1, 1),
            Rect::new(40, 40, 3, 3),
        ];
        for src in srcs {
            for (dx, dy) in [(0, 0), (-2, -1), (10, 7), (-30, 3), (4, 4)] {
                for (opacity, offsets) in [(255, [0; 3]), (128, [0; 3]), (255, [20, -30, 0])] {
                    let draw = |texture: &Texture| {
                        let mut frame = FrameBuffer::new(14, 10);
                        frame.clear(backdrop);
                        texture.blit_rect_toned(&mut frame, dx, dy, src, opacity, offsets);
                        frame
                    };
                    // The reference blit of the same pixels, margins included,
                    // row by row through the per-pixel path.
                    let mut expected = FrameBuffer::new(14, 10);
                    expected.clear(backdrop);
                    for sy in src.y..(src.y + src.height).min(boxed.height) {
                        for sx in src.x..(src.x + src.width).min(boxed.width) {
                            let px = boxed.get_pixel(sx, sy);
                            if px.a == 0 {
                                continue;
                            }
                            let one = Texture::from_rgba(1, 1, vec![px]).unwrap();
                            let at = (
                                dx + i32::try_from(sx - src.x).unwrap(),
                                dy + i32::try_from(sy - src.y).unwrap(),
                            );
                            one.blit_rect_toned(
                                &mut expected,
                                at.0,
                                at.1,
                                Rect::new(0, 0, 1, 1),
                                opacity,
                                offsets,
                            );
                        }
                    }
                    assert_eq!(draw(&boxed), expected, "{src:?} at ({dx}, {dy})");
                    assert_eq!(draw(&clear).pixels, vec![backdrop; 140]);
                }
            }
        }
    }

    #[test]
    fn row_spans_trim_ragged_rows_without_changing_a_pixel() {
        // Rows with empty, one-ended, interior-only and full spans, opaque and feathered.
        let (w, h) = (13_u32, 6_u32);
        let spans = [(0, 0), (3, 9), (0, 13), (12, 13), (0, 1), (5, 6)];
        let pixels: Vec<Color> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (lo, hi) = spans[y as usize];
                if x < lo || x >= hi {
                    Color::TRANSPARENT
                } else if (x + y) % 5 == 0 {
                    Color::rgba(200, 10, 30, 90)
                } else {
                    Color::rgb(
                        u8::try_from(x * 9).unwrap(),
                        40,
                        u8::try_from(y * 20).unwrap(),
                    )
                }
            })
            .collect();
        let ragged = Texture::from_rgba(w, h, pixels).unwrap();
        assert_eq!(ragged.row_span(0), (0, 0));
        assert_eq!(ragged.row_span(1), (3, 9));
        assert_eq!(ragged.row_span(3), (12, 13));
        let backdrop = Color::rgb(30, 60, 90);
        for src in [
            Rect::new(0, 0, 13, 6),
            Rect::new(2, 1, 6, 4),
            Rect::new(9, 2, 4, 3),
        ] {
            for (dx, dy) in [(0, 0), (-3, -1), (6, 4), (2, 2)] {
                for (opacity, offsets) in [(255, [0; 3]), (140, [0; 3]), (90, [10, 0, -20])] {
                    let mut got = FrameBuffer::new(16, 10);
                    got.clear(backdrop);
                    ragged.blit_rect_toned(&mut got, dx, dy, src, opacity, offsets);
                    let mut want = FrameBuffer::new(16, 10);
                    want.clear(backdrop);
                    for sy in src.y..(src.y + src.height).min(h) {
                        for sx in src.x..(src.x + src.width).min(w) {
                            let one =
                                Texture::from_rgba(1, 1, vec![ragged.get_pixel(sx, sy)]).unwrap();
                            let to = (
                                dx + i32::try_from(sx - src.x).unwrap(),
                                dy + i32::try_from(sy - src.y).unwrap(),
                            );
                            one.blit_rect_toned(
                                &mut want,
                                to.0,
                                to.1,
                                Rect::new(0, 0, 1, 1),
                                opacity,
                                offsets,
                            );
                        }
                    }
                    assert_eq!(got, want, "{src:?} at ({dx}, {dy}) opacity {opacity}");
                }
            }
        }
    }

    #[test]
    fn rows_split_at_wide_transparent_gaps_and_carve_long_opaque_runs() {
        let seg = |start, end, opaque| Segment { start, end, opaque };
        let (clear, solid, half) = (Color::TRANSPARENT, Color::RED, Color::rgba(1, 2, 3, 99));
        // Two blobs 20 pixels apart, the second ending in a long opaque run.
        let mut row = vec![half, solid, half, clear];
        row.extend([clear; 19]);
        row.extend([half, clear, solid]);
        row.extend([solid; 20]);
        let mut out = Vec::new();
        row_segments(&row, 0, &mut out);
        assert_eq!(
            out,
            vec![seg(0, 3, false), seg(23, 25, false), seg(25, 46, true)]
        );
        // A gap just under the minimum does not split.
        let mut row = vec![solid];
        row.extend([clear; MIN_RUN - 1]);
        row.push(solid);
        out.clear();
        row_segments(&row, 0, &mut out);
        assert_eq!(
            out,
            vec![seg(0, u32::try_from(MIN_RUN).unwrap() + 1, false)]
        );
        // A row with more segments than the cap is one mixed segment.
        let busy: Vec<Color> = (0..MAX_ROW_SEGMENTS * 2 * MIN_RUN * 2)
            .map(|i| {
                if (i / MIN_RUN).is_multiple_of(2) {
                    solid
                } else {
                    clear
                }
            })
            .collect();
        let texture = Texture::from_rgba(u32::try_from(busy.len()).unwrap(), 1, busy).unwrap();
        let [only] = texture.segments_of(0).unwrap() else {
            panic!("a busy row is one segment");
        };
        assert!(!only.opaque);
    }

    #[test]
    fn segments_are_drawn_exactly_among_feathered_and_empty_pixels() {
        // Rows 70 wide: long opaque runs split by single feathered and transparent pixels, runs
        // just under and at the minimum length, a row that is one opaque run, and an empty row.
        let (w, h) = (70_u32, 5_u32);
        let pixels: Vec<Color> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let opaque = Color::rgb(
                    u8::try_from(x * 3).unwrap(),
                    70,
                    u8::try_from(y * 40).unwrap(),
                );
                match y {
                    0 => match x {
                        20 => Color::rgba(5, 5, 5, 60),
                        40 | 41 => Color::TRANSPARENT,
                        _ => opaque,
                    },
                    1 => {
                        // Runs of 15 (not recorded) and 16 (recorded) opaque pixels.
                        if x % 17 == 16 {
                            Color::TRANSPARENT
                        } else {
                            opaque
                        }
                    }
                    2 => opaque,
                    3 => Color::TRANSPARENT,
                    _ => {
                        if !(3..=66).contains(&x) {
                            Color::TRANSPARENT
                        } else {
                            opaque
                        }
                    }
                }
            })
            .collect();
        let wide = Texture::from_rgba(w, h, pixels).unwrap();
        let seg = |start, end, opaque| Segment { start, end, opaque };
        assert_eq!(
            wide.segments_of(0),
            Some(
                &[
                    seg(0, 20, true),
                    seg(20, 21, false),
                    seg(21, 40, true),
                    seg(40, 42, false),
                    seg(42, 70, true)
                ][..]
            )
        );
        assert_eq!(wide.segments_of(2), Some(&[seg(0, 70, true)][..]));
        assert_eq!(wide.segments_of(3), Some(&[][..]));
        assert_eq!(wide.segments_of(4), Some(&[seg(3, 67, true)][..]));
        assert_eq!(wide.segments_of(9), None, "rows past the index are unknown");
        let backdrop = Color::rgb(30, 60, 90);
        for src in [
            Rect::new(0, 0, 70, 5),
            Rect::new(5, 1, 40, 3),
            Rect::new(19, 0, 30, 5),
        ] {
            for (dx, dy) in [(0, 0), (-7, -1), (30, 2), (-100, 0)] {
                let mut got = FrameBuffer::new(80, 8);
                got.clear(backdrop);
                wide.blit_rect(&mut got, dx, dy, src);
                let mut want = FrameBuffer::new(80, 8);
                want.clear(backdrop);
                for sy in src.y..(src.y + src.height).min(h) {
                    for sx in src.x..(src.x + src.width).min(w) {
                        let (x, y) = (
                            dx + i32::try_from(sx - src.x).unwrap(),
                            dy + i32::try_from(sy - src.y).unwrap(),
                        );
                        let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
                            continue;
                        };
                        let texel = wide.get_pixel(sx, sy);
                        if ux < 80 && uy < 8 && texel.a != 0 {
                            let at = &mut want.pixels[(uy * 80 + ux) as usize];
                            *at = texel.blend_over(*at);
                        }
                    }
                }
                assert_eq!(got, want, "{src:?} at ({dx}, {dy})");
            }
        }
    }

    #[test]
    fn rect_transparency_is_checked_inside_the_texture() {
        let t = holey();
        let clear = Texture::from_rgba(4, 4, vec![Color::TRANSPARENT; 16]).unwrap();
        assert!(clear.is_rect_transparent(Rect::new(0, 0, 4, 4)));
        assert!(!t.is_rect_transparent(Rect::new(0, 0, 4, 4)));
        // A sub-rect that holds only the transparent pixel, and one that misses it.
        assert!(t.is_rect_transparent(Rect::new(1, 1, 1, 1)));
        assert!(!t.is_rect_transparent(Rect::new(1, 0, 1, 2)));
        // The part outside the texture counts as transparent.
        assert!(clear.is_rect_transparent(Rect::new(2, 2, 10, 10)));
        assert!(clear.is_rect_transparent(Rect::new(9, 9, 2, 2)));
        assert!(!t.is_rect_transparent(Rect::new(0, 0, 10, 10)));
    }

    #[test]
    fn rect_opacity_needs_every_pixel_opaque_and_inside() {
        let t = holey();
        assert!(!t.is_rect_opaque(Rect::new(0, 0, 4, 4)));
        assert!(t.is_rect_opaque(Rect::new(0, 0, 4, 1)));
        assert!(t.is_rect_opaque(Rect::new(2, 2, 1, 2)));
        // The transparent and the half-transparent pixels.
        assert!(!t.is_rect_opaque(Rect::new(0, 0, 2, 2)));
        assert!(!t.is_rect_opaque(Rect::new(2, 1, 2, 2)));
        // Empty, or reaching past the texture, is not opaque.
        assert!(!t.is_rect_opaque(Rect::new(0, 0, 0, 2)));
        assert!(!t.is_rect_opaque(Rect::new(0, 0, 2, 0)));
        assert!(!t.is_rect_opaque(Rect::new(3, 0, 2, 1)));
        assert!(!t.is_rect_opaque(Rect::new(0, 3, 1, 2)));
        assert!(!t.is_rect_opaque(Rect::new(u32::MAX, 0, 2, 1)));
    }

    #[test]
    fn transparent_pixels_leave_the_destination_alone() {
        let mut fb = FrameBuffer::new(4, 4);
        for pixel in &mut fb.pixels {
            *pixel = Color::rgba(9, 9, 9, 77);
        }
        holey().blit_rect(&mut fb, 0, 0, Rect::new(0, 0, 4, 4));
        assert_eq!(fb.get_pixel(1, 1), Some(Color::rgba(9, 9, 9, 77)));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        // A translucent source blends over what is there.
        assert_eq!(
            fb.get_pixel(3, 2),
            Some(Color::rgba(0, 0, 255, 100).blend_over(Color::rgba(9, 9, 9, 77)))
        );
    }

    #[test]
    fn toned_and_translucent_blits_match_the_pixel_by_pixel_result() {
        let t = holey();
        let offsets = [-100, 30, -255];
        for (opacity, offsets) in [(128, [0; 3]), (255, offsets), (90, offsets)] {
            let mut fast = FrameBuffer::new(5, 5);
            fast.blend_pixel(2, 2, Color::rgba(50, 60, 70, 200));
            let mut slow = fast.clone();
            t.blit_rect_toned(&mut fast, 1, 1, Rect::new(0, 0, 4, 4), opacity, offsets);
            for y in 0..4 {
                for x in 0..4 {
                    let mut color = t.get_pixel(x, y);
                    let lut = crate::tone::tone_lut(offsets);
                    color.r = lut[0][usize::from(color.r)];
                    color.g = lut[1][usize::from(color.g)];
                    color.b = lut[2][usize::from(color.b)];
                    slow.blend_pixel(x as i32 + 1, y as i32 + 1, with_opacity(color, opacity));
                }
            }
            assert_eq!(fast, slow, "opacity {opacity}, tone {offsets:?}");
        }
    }

    #[test]
    fn blit_rect_toned_four_pixel_fast_path_matches_reference() {
        for width in 1..=19u32 {
            // Row 0 is clear, row 1 opaque, row 2 mixes whole clear and opaque runs of four with
            // half-transparent pixels, row 3 is every kind in turn.
            let mut pixels = vec![Color::TRANSPARENT; width as usize];
            for x in 0..width {
                pixels.push(Color::rgb(10 + u8::try_from(x).unwrap(), 20, 30));
            }
            for x in 0..width {
                pixels.push(match (x / 4) % 3 {
                    0 => Color::TRANSPARENT,
                    1 => Color::rgb(200, u8::try_from(x).unwrap(), 7),
                    _ if x % 2 == 0 => Color::rgba(90, 80, 70, 100),
                    _ => Color::rgba(5, 6, 7, 255),
                });
            }
            for x in 0..width {
                pixels.push(match x % 4 {
                    0 => Color::TRANSPARENT,
                    1 => Color::rgba(1, 2, 3, 1),
                    2 => Color::rgba(250, 251, 252, 254),
                    _ => Color::rgb(9, 9, 9),
                });
            }
            let t = Texture::from_rgba(width, 4, pixels).unwrap();
            let background = |fb: &mut FrameBuffer| {
                for y in 0..fb.height as i32 {
                    for x in 0..fb.width as i32 {
                        fb.set_pixel(
                            x,
                            y,
                            Color::rgb(
                                u8::try_from(x).unwrap() * 3,
                                u8::try_from(y).unwrap() * 5,
                                77,
                            ),
                        );
                    }
                }
            };
            // At the edge, inside, and clipped on both sides.
            for dest_x in [0, 2, -3] {
                let mut fast = FrameBuffer::new(width + 6, 6);
                background(&mut fast);
                let mut slow = fast.clone();
                t.blit_rect_toned(&mut fast, dest_x, 1, Rect::new(0, 0, width, 4), 255, [0; 3]);
                for y in 0..4 {
                    for x in 0..width {
                        slow.blend_pixel(dest_x + x as i32, 1 + y as i32, t.get_pixel(x, y));
                    }
                }
                assert_eq!(fast, slow, "width {width}, x {dest_x}");
            }
        }
    }

    #[test]
    fn blits_full_rect() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 1, 2, Rect::new(0, 0, 4, 4));
        let px = painted(&fb);
        assert_eq!(px.len(), 16);
        assert_eq!(px[0], (1, 2, Color::rgb(0, 0, 1)));
        assert_eq!(px[15], (4, 5, Color::rgb(3, 3, 1)));
    }

    #[test]
    fn blits_partial_rect() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 0, 0, Rect::new(2, 1, 2, 3));
        let px = painted(&fb);
        assert_eq!(px.len(), 6);
        assert_eq!(px[0], (0, 0, Color::rgb(2, 1, 1)));
        assert_eq!(px[5], (1, 2, Color::rgb(3, 3, 1)));
    }

    #[test]
    fn clips_source_rect_to_texture() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 0, 0, Rect::new(3, 3, 10, 10));
        assert_eq!(painted(&fb), vec![(0, 0, Color::rgb(3, 3, 1))]);
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 0, 0, Rect::new(u32::MAX, 0, u32::MAX, 4));
        assert!(painted(&fb).is_empty());
    }

    #[test]
    fn clips_negative_destination() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, -3, -2, Rect::new(0, 0, 4, 4));
        // Only source columns 3 and rows 2..4 land on screen.
        assert_eq!(
            painted(&fb),
            vec![(0, 0, Color::rgb(3, 2, 1)), (0, 1, Color::rgb(3, 3, 1))]
        );
    }

    #[test]
    fn clips_beyond_screen_edges() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 4, 5, Rect::new(0, 0, 4, 4));
        assert_eq!(
            painted(&fb),
            vec![(4, 5, Color::rgb(0, 0, 1)), (5, 5, Color::rgb(1, 0, 1))]
        );
    }

    #[test]
    fn fully_off_screen_blits_nothing() {
        let t = gradient();
        let positions = [
            (-4, 0),
            (0, -4),
            (6, 0),
            (0, 6),
            (i32::MIN, i32::MIN),
            (i32::MAX, i32::MAX),
        ];
        for (x, y) in positions {
            let mut fb = FrameBuffer::new(6, 6);
            t.blit_rect(&mut fb, x, y, Rect::new(0, 0, 4, 4));
            assert!(painted(&fb).is_empty(), "blit at ({x}, {y})");
        }
        let mut fb = FrameBuffer::new(6, 6);
        t.blit_rect(&mut fb, 0, 0, Rect::new(0, 0, 0, 4));
        assert!(painted(&fb).is_empty());
    }

    #[test]
    fn blit_alpha_blends() {
        let half_white = Texture::from_rgba(1, 1, vec![Color::rgba(255, 255, 255, 128)]).unwrap();
        let mut fb = FrameBuffer::new(1, 1);
        half_white.blit_rect(&mut fb, 0, 0, Rect::new(0, 0, 1, 1));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(128, 128, 128)));
    }

    #[test]
    fn opacity_scales_source_alpha() {
        let red = Texture::from_rgba(1, 1, vec![Color::RED]).unwrap();
        let rect = Rect::new(0, 0, 1, 1);
        let mut fb = FrameBuffer::new(1, 1);
        red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 128);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(128, 0, 0)));
        // Opacity multiplies the texture's own alpha: 50% of 50% is 25%.
        let half_red = Texture::from_rgba(1, 1, vec![Color::rgba(255, 0, 0, 128)]).unwrap();
        let mut fb = FrameBuffer::new(1, 1);
        fb.clear(Color::BLUE);
        half_red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 128);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(64, 0, 191)));
        // 0 draws nothing; 255 is a plain blit.
        let mut fb = FrameBuffer::new(1, 1);
        red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 0);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 255);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
    }

    #[test]
    fn png_round_trip() {
        let (width, height) = (3, 2);
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, //
            10, 20, 30, 0, 40, 50, 60, 128, 255, 255, 255, 255,
        ];
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .unwrap();

        let texture = Texture::from_png_bytes(&png).unwrap();
        assert_eq!((texture.width, texture.height), (width, height));
        let decoded: Vec<u8> = texture
            .pixels
            .iter()
            .flat_map(|c| [c.r, c.g, c.b, c.a])
            .collect();
        assert_eq!(decoded, rgba);
    }

    #[test]
    fn jpeg_decodes_through_the_same_loader() {
        // A flat colour survives JPEG's lossy coding to within a few levels;
        // the format is sniffed from the bytes, not the file name.
        let (width, height) = (16, 8);
        let rgb: Vec<u8> = [200, 40, 40].repeat((width * height) as usize);
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 100)
            .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .unwrap();

        let texture = Texture::from_image_bytes(&jpeg).unwrap();
        assert_eq!((texture.width, texture.height), (width, height));
        for c in &texture.pixels {
            assert!(c.r.abs_diff(200) <= 4 && c.g.abs_diff(40) <= 4 && c.b.abs_diff(40) <= 4);
            assert_eq!(c.a, 255);
        }
    }

    #[test]
    fn gray_and_rgb_pngs_widen_to_opaque_colors() {
        // Images that are not RGBA are converted once into colors.
        let mut gray = Vec::new();
        PngEncoder::new(&mut gray)
            .write_image(&[0, 128, 255], 3, 1, image::ExtendedColorType::L8)
            .unwrap();
        let texture = Texture::from_image_bytes(&gray).unwrap();
        assert_eq!(
            texture.pixels,
            [0, 128, 255].map(|v| Color::rgba(v, v, v, 255)).to_vec()
        );
        let mut rgb = Vec::new();
        PngEncoder::new(&mut rgb)
            .write_image(&[1, 2, 3, 4, 5, 6], 1, 2, image::ExtendedColorType::Rgb8)
            .unwrap();
        let texture = Texture::from_image_bytes(&rgb).unwrap();
        assert_eq!(
            texture.pixels,
            vec![Color::rgba(1, 2, 3, 255), Color::rgba(4, 5, 6, 255)]
        );
    }

    #[test]
    fn image_dimensions_read_the_header_only() {
        let rgba = [7u8; 5 * 3 * 4];
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgba, 5, 3, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(Texture::image_dimensions(&png), Some((5, 3)));
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .write_image(&[9u8; 6 * 4 * 3], 6, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(Texture::image_dimensions(&jpeg), Some((6, 4)));
        assert_eq!(Texture::image_dimensions(b"not a png"), None);
    }

    #[test]
    fn rejects_invalid_png() {
        assert!(matches!(
            Texture::from_image_bytes(b"not a png"),
            Err(RenderError::ImageDecode(_))
        ));
    }

    fn two_by_one(left: Color, right: Color) -> Texture {
        Texture::from_rgba(2, 1, vec![left, right]).unwrap()
    }

    #[test]
    fn bilinear_resample_blends_neighbours_and_clamps_at_the_edges() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::rgb(255, 255, 255);
        let texture = two_by_one(black, white);
        let src = Rect::new(0, 0, 2, 1);
        let big = texture.resampled_bilinear(src, (4, 2), (false, false));
        let reds: Vec<u8> = big.pixels[..4].iter().map(|p| p.r).collect();
        // The outer pixels clamp to the source's; the middle ones blend a quarter and
        // three quarters of the way.
        assert_eq!(reds, [0, 64, 191, 255]);
        assert!(big.pixels.iter().all(|p| p.a == 255));
        let mirrored = texture.resampled_bilinear(src, (4, 1), (true, false));
        assert_eq!(mirrored.pixels[0].r, 255);
        assert_eq!(mirrored.pixels[3].r, 0);
        // The same size is the source itself.
        assert_eq!(
            texture
                .resampled_bilinear(src, (2, 1), (false, false))
                .pixels,
            texture.pixels
        );
    }

    #[test]
    fn bilinear_resample_does_not_bleed_transparent_color() {
        let red = Color::rgb(200, 0, 0);
        let clear = Color {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        let big = two_by_one(red, clear).resampled_bilinear(
            Rect::new(0, 0, 2, 1),
            (4, 1),
            (false, false),
        );
        // Alpha fades, but the color of what is left stays red, never darkened by the clear one.
        assert_eq!(big.pixels[1].r, 200);
        assert_eq!(big.pixels[1].a, 191);
        assert_eq!(big.pixels[3].a, 0);
    }

    #[test]
    fn bilinear_resample_stays_inside_the_source_rect() {
        let pixels = vec![
            Color::rgb(255, 0, 0),
            Color::rgb(0, 255, 0),
            Color::rgb(0, 0, 255),
        ];
        let texture = Texture::from_rgba(3, 1, pixels).unwrap();
        let cell = texture.resampled_bilinear(Rect::new(1, 0, 1, 1), (3, 3), (false, false));
        assert!(cell.pixels.iter().all(|&p| p == Color::rgb(0, 255, 0)));
    }

    #[test]
    fn rect_transparency_through_the_row_spans_matches_a_pixel_scan() {
        // Visible pixels only in a ragged middle: empty rows and transparent margins around.
        let mut pixels = vec![Color::TRANSPARENT; 8 * 6];
        pixels[2 * 8 + 3] = Color::rgba(9, 9, 9, 40);
        pixels[2 * 8 + 5] = Color::rgb(1, 2, 3);
        pixels[4 * 8 + 6] = Color::rgba(7, 7, 7, 1);
        let t = Texture::from_rgba(8, 6, pixels).unwrap();
        for x in 0..10 {
            for y in 0..8 {
                for (width, height) in [(1, 1), (2, 3), (4, 1), (12, 12), (0, 3)] {
                    let rect = Rect::new(x, y, width, height);
                    let scanned = (y..(y + height).min(6))
                        .all(|row| (x..(x + width).min(8)).all(|col| t.get_pixel(col, row).a == 0));
                    assert_eq!(t.is_rect_transparent(rect), scanned, "{rect:?}");
                }
            }
        }
    }

    /// A `width` x `height` texture of every alpha class (clear, opaque, translucent), its
    /// colors from a small linear congruential sequence seeded with `seed`.
    fn mixed_texture(width: u32, height: u32, seed: u32) -> Texture {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            u8::try_from((state >> 16) & 0xFF).unwrap()
        };
        let pixels = (0..width * height)
            .map(|_| {
                let a = match next() % 4 {
                    0 => 0,
                    1 => 255,
                    _ => next(),
                };
                Color::rgba(next(), next(), next(), a)
            })
            .collect();
        Texture::from_rgba(width, height, pixels).unwrap()
    }

    #[test]
    fn a_resample_in_strips_of_rows_makes_the_pixels_of_one_pass() {
        let texture = mixed_texture(37, 29, 11);
        // A large target (parallel by its size), an odd one, a cell inside, and one reaching
        // past the texture's edge (transparent there).
        for (src, size) in [
            (Rect::new(0, 0, 37, 29), (301, 223)),
            (Rect::new(3, 2, 20, 17), (257, 251)),
            (Rect::new(30, 20, 12, 14), (263, 247)),
            (Rect::new(0, 0, 37, 29), (5, 3)),
        ] {
            for flip in [(false, false), (true, false), (false, true), (true, true)] {
                let one = texture.resampled_bilinear_split(src, size, flip, Split::Sequential);
                let strips = texture.resampled_bilinear_split(src, size, flip, Split::Parallel);
                assert!(one == strips, "{src:?} {size:?} {flip:?}");
                assert!(one == texture.resampled_bilinear(src, size, flip));
            }
        }
    }

    #[test]
    fn the_direct_bilinear_blit_draws_what_the_resampled_texture_does() {
        let texture = mixed_texture(9, 7, 7);
        let sources = [
            Rect::new(0, 0, 9, 7),
            Rect::new(2, 1, 5, 4),
            Rect::new(6, 5, 6, 6),
        ];
        let sizes = [(9, 7), (4, 3), (13, 17), (1, 1)];
        let places = [(0, 0), (-5, -3), (10, 8), (3, -10), (14, 2)];
        for src in sources {
            for size in sizes {
                for at in places {
                    for opacity in [255, 128, 1] {
                        let backdrop = Color::rgb(40, 80, 120);
                        let mut expected = FrameBuffer::new(16, 12);
                        expected.clear(backdrop);
                        texture
                            .resampled_bilinear(src, size, (false, false))
                            .blit_rect_with_opacity(
                                &mut expected,
                                at.0,
                                at.1,
                                Rect::new(0, 0, size.0, size.1),
                                opacity,
                            );
                        let mut direct = FrameBuffer::new(16, 12);
                        direct.clear(backdrop);
                        blit_bilinear(&mut direct, texture.view(), src, at, size, opacity);
                        assert_eq!(
                            direct.pixels, expected.pixels,
                            "{src:?} to {size:?} at {at:?}, opacity {opacity}"
                        );
                    }
                }
            }
        }
    }
}
