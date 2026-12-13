//! Pixel reconstruction: DC prediction, dequantization, the inverse DCT,
//! motion compensation, the loop filter and the conversion to RGBA.

use super::Decoder;
use super::frame::{FrameHeader, reference_of};
use super::layout::PlaneLayout;
use wolf_render::YuvFrame;
use wolf_render::yuv::{chroma_size, packed_len};

/// Natural (row-major) position of each zigzag index.
const INV_ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// `cos(k * pi / 16)` scaled by 65536, for `k` in 1 to 7 (index 0 unused).
const COS: [i64; 8] = [0, 64277, 60547, 54491, 46341, 36410, 25080, 12785];

/// `value` as a signed 16-bit two's complement number.
fn wrap16(value: i64) -> i64 {
    let low = value & 0xFFFF;
    if low >= 0x8000 { low - 0x1_0000 } else { low }
}

/// One-dimensional inverse DCT of eight values.
fn idct_1d(y: [i64; 8]) -> [i64; 8] {
    let mul = |c: usize, v: i64| (COS[c] * v) >> 16;
    let mut t = [0i64; 8];
    t[0] = mul(4, wrap16(y[0] + y[4]));
    t[1] = mul(4, wrap16(y[0] - y[4]));
    t[2] = mul(6, y[2]) - mul(2, y[6]);
    t[3] = mul(2, y[2]) + mul(6, y[6]);
    t[4] = mul(7, y[1]) - mul(1, y[7]);
    t[5] = mul(3, y[5]) - mul(5, y[3]);
    t[6] = mul(5, y[5]) + mul(3, y[3]);
    t[7] = mul(1, y[1]) + mul(7, y[7]);
    let r = t[4] + t[5];
    t[5] = mul(4, wrap16(t[4] - t[5]));
    t[4] = r;
    let r = t[7] + t[6];
    t[6] = mul(4, wrap16(t[7] - t[6]));
    t[7] = r;
    let r = t[0] + t[3];
    t[3] = t[0] - t[3];
    t[0] = r;
    let r = t[1] + t[2];
    t[2] = t[1] - t[2];
    t[1] = r;
    let r = t[6] + t[5];
    t[5] = t[6] - t[5];
    t[6] = r;
    [
        wrap16(t[0] + t[7]),
        wrap16(t[1] + t[6]),
        wrap16(t[2] + t[5]),
        wrap16(t[3] + t[4]),
        wrap16(t[3] - t[4]),
        wrap16(t[2] - t[5]),
        wrap16(t[1] - t[6]),
        wrap16(t[0] - t[7]),
    ]
}

/// The residual of dequantized coefficients (row-major), by rows then columns.
pub(super) fn idct_2d(dqc: &[i64; 64]) -> [i32; 64] {
    let mut rows = [0i64; 64];
    for r in 0..8 {
        let mut input = [0i64; 8];
        input.copy_from_slice(&dqc[r * 8..r * 8 + 8]);
        rows[r * 8..r * 8 + 8].copy_from_slice(&idct_1d(input));
    }
    let mut out = [0i32; 64];
    for c in 0..8 {
        let mut input = [0i64; 8];
        for r in 0..8 {
            input[r] = rows[r * 8 + c];
        }
        let column = idct_1d(input);
        for r in 0..8 {
            out[r * 8 + c] = i32::try_from((column[r] + 8) >> 4).unwrap_or(0);
        }
    }
    out
}

/// The weights and divisor of the DC predictor for the available neighbours
/// (left, lower left, lower, lower right).
fn dc_weights(available: [bool; 4]) -> ([i32; 4], i32) {
    match available {
        [true, false, false, false] => ([1, 0, 0, 0], 1),
        [false, true, false, false] => ([0, 1, 0, 0], 1),
        [true, true, false, false] => ([1, 0, 0, 0], 1),
        [false, false, true, false] => ([0, 0, 1, 0], 1),
        [true, false, true, false] => ([1, 0, 1, 0], 2),
        [false, true, true, false] => ([0, 0, 1, 0], 1),
        [true, true, true, false] | [true, true, true, true] => ([29, -26, 29, 0], 32),
        [false, false, false, true] => ([0, 0, 0, 1], 1),
        [true, false, false, true] | [true, true, false, true] | [true, false, true, true] => {
            ([75, 0, 0, 53], 128)
        }
        [false, true, false, true] => ([0, 1, 0, 1], 2),
        [false, false, true, true] => ([0, 0, 1, 0], 1),
        [false, true, true, true] => ([0, 3, 10, 3], 16),
        [false, false, false, false] => ([0, 0, 0, 0], 1),
    }
}

/// `lflim` of the loop filter: the correction for the edge value `r` under
/// the limit `limit`.
fn loop_limit(r: i32, limit: i32) -> i32 {
    if r.abs() >= 2 * limit {
        0
    } else if r.abs() < limit {
        r
    } else if r < 0 {
        -r - 2 * limit
    } else {
        -r + 2 * limit
    }
}

/// Filters four pixels across an edge (`pixels[1]` and `pixels[2]` change).
fn filter_edge(pixels: [u8; 4], limit: i32) -> (u8, u8) {
    let [p0, p1, p2, p3] = pixels.map(i32::from);
    let r = (p0 - 3 * p1 + 3 * p2 - p3 + 4) >> 3;
    let d = loop_limit(r, limit);
    let clamp = |v: i32| u8::try_from(v.clamp(0, 255)).unwrap_or(0);
    (clamp(p1 + d), clamp(p2 - d))
}

/// The whole-pixel offsets of the (up to two) positions a motion vector
/// component averages, for an axis whose vectors are in `1/divisor` pixels.
fn vector_offsets(component: i32, divisor: i32) -> (i32, i32) {
    let first = component / divisor;
    let second = if component % divisor == 0 {
        first
    } else {
        first + component.signum()
    };
    (first, second)
}

/// The DC values of the left, lower-left, lower and lower-right neighbours of block
/// `(bx, by)` of `plane`, and which of them count: coded (`coded.0`) from the same reference
/// frame `rfi` (`coded.1`).
fn neighbour_dcs(
    plane: &PlaneLayout,
    (bcoded, refs): (&[bool], &[u8]),
    coeffs: &[[i16; 64]],
    (bx, by): (usize, usize),
    rfi: u8,
) -> ([bool; 4], [i32; 4]) {
    let bw = plane.bw as usize;
    let mut available = [false; 4];
    let mut neighbour_dc = [0i32; 4];
    let positions = [
        (bx > 0).then(|| (bx.wrapping_sub(1), by)),
        (bx > 0 && by > 0).then(|| (bx.wrapping_sub(1), by.wrapping_sub(1))),
        (by > 0).then(|| (bx, by.wrapping_sub(1))),
        (bx + 1 < bw && by > 0).then(|| (bx + 1, by.wrapping_sub(1))),
    ];
    for (k, position) in positions.into_iter().enumerate() {
        if let Some((nx, ny)) = position {
            let bj = plane.raster[ny * bw + nx] as usize;
            if bcoded[bj] && refs[bj] == rfi {
                available[k] = true;
                neighbour_dc[k] = i32::from(coeffs[bj][0]);
            }
        }
    }
    (available, neighbour_dc)
}

/// The DC predicted from the neighbours that count: weighted, then, when the left,
/// lower-left and lower neighbours all count, pulled back to the first of the lower, left
/// and lower-left DCs it strays more than 128 from. `None` when none counts.
fn predict_dc(available: [bool; 4], neighbour_dc: [i32; 4]) -> Option<i32> {
    if !available.iter().any(|&a| a) {
        return None;
    }
    let (weights, divisor) = dc_weights(available);
    let sum: i32 = (0..4)
        .filter(|&k| available[k])
        .map(|k| weights[k] * neighbour_dc[k])
        .sum();
    let mut pred = sum / divisor;
    if available[0] && available[1] && available[2] {
        if (pred - neighbour_dc[2]).abs() > 128 {
            pred = neighbour_dc[2];
        } else if (pred - neighbour_dc[0]).abs() > 128 {
            pred = neighbour_dc[0];
        } else if (pred - neighbour_dc[1]).abs() > 128 {
            pred = neighbour_dc[1];
        }
    }
    Some(pred)
}

/// Writes the 8x8 block at `(x0, y0)` of a plane `width` pixels wide: the prediction plus the
/// residual, clamped to a byte.
fn store_block(
    target: &mut [u8],
    width: usize,
    (x0, y0): (usize, usize),
    pred: &[u8; 64],
    residual: &[i32; 64],
) {
    for r in 0..8 {
        for c in 0..8 {
            let value = i32::from(pred[r * 8 + c]) + residual[r * 8 + c];
            target[(y0 + r) * width + x0 + c] = u8::try_from(value.clamp(0, 255)).unwrap_or(0);
        }
    }
}

/// Filters the edges of coded block `(bx, by)`: its left and bottom edges when it has a
/// block there, its right and top edges when the block there is not coded (`open`).
fn filter_block(
    pixels: &mut [u8],
    width: usize,
    (bx, by): (usize, usize),
    (open_right, open_up): (bool, bool),
    limit: i32,
) {
    let (x0, y0) = (bx * 8, by * 8);
    if bx > 0 {
        filter_rows(pixels, width, x0 - 2, y0, limit);
    }
    if by > 0 {
        filter_columns(pixels, width, x0, y0 - 2, limit);
    }
    if open_right {
        filter_rows(pixels, width, x0 + 6, y0, limit);
    }
    if open_up {
        filter_columns(pixels, width, x0, y0 + 6, limit);
    }
}

impl Decoder {
    /// Adds the predicted DC value to every coded block's residual DC.
    pub(super) fn undo_dc_prediction(&mut self) {
        let refs = &mut self.scratch.refs;
        refs.clear();
        refs.extend(
            self.layout
                .mb_of
                .iter()
                .map(|&mb| reference_of(self.modes[mb as usize])),
        );
        let refs = &self.scratch.refs;
        for plane in &self.layout.planes {
            let mut last_dc = [0i32; 3];
            let (bw, bh) = (plane.bw as usize, plane.bh as usize);
            let blocks = (0..bh).flat_map(|by| (0..bw).map(move |bx| (bx, by)));
            for (bx, by) in blocks {
                let bi = plane.raster[by * bw + bx] as usize;
                if !self.bcoded[bi] {
                    continue;
                }
                let rfi = refs[bi];
                let coded = (self.bcoded.as_slice(), refs.as_slice());
                let (available, neighbour_dc) =
                    neighbour_dcs(plane, coded, &self.coeffs, (bx, by), rfi);
                let predicted =
                    predict_dc(available, neighbour_dc).unwrap_or(last_dc[usize::from(rfi)]);
                let dc =
                    i32::try_from(wrap16(i64::from(self.coeffs[bi][0]) + i64::from(predicted)))
                        .unwrap_or(0);
                self.coeffs[bi][0] = i16::try_from(dc).unwrap_or(0);
                last_dc[usize::from(rfi)] = dc;
            }
        }
    }

    /// Reconstructs every block of the frame into `rec`.
    pub(super) fn reconstruct(&mut self, header: &FrameHeader) {
        if header.inter {
            for plane in 0..3 {
                self.rec[plane].copy_from_slice(&self.prev[plane]);
            }
        }
        for bi in 0..self.layout.blocks.len() {
            if !self.bcoded[bi] {
                continue;
            }
            let block = self.layout.blocks[bi];
            let plane = block.plane;
            let width = self.layout.planes[plane].width;
            let mode = self.modes[self.layout.mb_of[bi] as usize];
            let rfi = reference_of(mode);
            let inter = rfi != 0;
            let residual = self.block_residual(bi, plane, inter, header);
            let (x0, y0) = (block.bx as usize * 8, block.by as usize * 8);
            let pred = if inter {
                self.inter_prediction(bi, plane, rfi, (x0, y0))
            } else {
                [128u8; 64]
            };
            store_block(&mut self.rec[plane], width, (x0, y0), &pred, &residual);
        }
    }

    /// The motion-compensated prediction of block `bi` at `(x0, y0)` of `plane`, from the
    /// previous frame (`rfi` 1) or the golden one.
    fn inter_prediction(
        &self,
        bi: usize,
        plane: usize,
        rfi: u8,
        (x0, y0): (usize, usize),
    ) -> [u8; 64] {
        let (halved_x, halved_y) = (self.info.chroma_halved_x(), self.info.chroma_halved_y());
        let layout = &self.layout.planes[plane];
        let reference = if rfi == 1 {
            &self.prev[plane]
        } else {
            &self.gold[plane]
        };
        let (mx, my) = self.mvs[bi];
        let sx = if plane > 0 && halved_x { 4 } else { 2 };
        let sy = if plane > 0 && halved_y { 4 } else { 2 };
        let mut pred = [128u8; 64];
        predict(
            reference,
            layout.width,
            layout.height,
            (x0, y0),
            (mx, my),
            (sx, sy),
            &mut pred,
        );
        pred
    }

    /// The 8x8 residual of block `bi`.
    pub(super) fn block_residual(
        &self,
        bi: usize,
        plane: usize,
        inter: bool,
        header: &FrameHeader,
    ) -> [i32; 64] {
        let coeffs = &self.coeffs[bi];
        let dc_matrix = self.setup.matrix(inter, plane, usize::from(header.qis[0]));
        if self.ncoeffs[bi] < 2 {
            let dc = (i64::from(coeffs[0]) * i64::from(dc_matrix[0]) + 15) >> 5;
            return [i32::try_from(wrap16(dc)).unwrap_or(0); 64];
        }
        let qii = usize::from(self.qiis[bi]).min(header.nqis - 1);
        let ac_matrix = self
            .setup
            .matrix(inter, plane, usize::from(header.qis[qii]));
        let mut dqc = [0i64; 64];
        for (zz, &natural) in INV_ZIGZAG.iter().enumerate() {
            let q = if zz == 0 {
                dc_matrix[0]
            } else {
                ac_matrix[natural]
            };
            dqc[natural] = wrap16(i64::from(coeffs[zz]) * i64::from(q));
        }
        idct_2d(&dqc)
    }

    /// Filters the block edges of the reconstructed frame.
    pub(super) fn loop_filter(&mut self, header: &FrameHeader) {
        let limit = i32::from(self.setup.loop_limits[usize::from(header.qis[0]).min(63)]);
        for (plane, layout) in self.layout.planes.iter().enumerate() {
            let (bw, bh, width) = (layout.bw as usize, layout.bh as usize, layout.width);
            let pixels = &mut self.rec[plane];
            let coded = |bx: usize, by: usize| self.bcoded[layout.raster[by * bw + bx] as usize];
            let blocks = (0..bh).flat_map(|by| (0..bw).map(move |bx| (bx, by)));
            for (bx, by) in blocks {
                if coded(bx, by) {
                    let open = (
                        bx + 1 < bw && !coded(bx + 1, by),
                        by + 1 < bh && !coded(bx, by + 1),
                    );
                    filter_block(pixels, width, (bx, by), open, limit);
                }
            }
        }
    }

    /// The visible picture of `prev` as tightly packed top-down 4:2:0 planes in `buffer`.
    ///
    /// `buffer` is given back before a key frame, and for a stream whose chroma is not halved
    /// both ways or whose cropped picture does not start on a chroma sample from the top-left.
    pub(super) fn planar_420(&self, mut buffer: Vec<u8>) -> Result<YuvFrame, Vec<u8>> {
        let info = &self.info;
        let (pic_w, pic_h) = (info.width as usize, info.height as usize);
        let (pic_x, pic_y) = (info.pic_x as usize, info.pic_y as usize);
        // Rows are stored bottom-up: the top row of the picture starts a chroma sample only
        // when the picture's upper edge is an even row.
        let top = pic_y + pic_h;
        if !(self.has_reference
            && info.chroma_halved_x()
            && info.chroma_halved_y()
            && pic_x.is_multiple_of(2)
            && top.is_multiple_of(2))
        {
            return Err(buffer);
        }
        let (width, height) = (info.width, info.height);
        buffer.clear();
        buffer.reserve(packed_len(width, height));
        let luma_width = self.layout.planes[0].width;
        for y in (top - pic_h..top).rev() {
            buffer.extend_from_slice(&self.prev[0][y * luma_width + pic_x..][..pic_w]);
        }
        let chroma_width = self.layout.planes[1].width;
        let (columns, rows) = chroma_size(width, height);
        for plane in &self.prev[1..] {
            for y in (top / 2 - rows as usize..top / 2).rev() {
                buffer
                    .extend_from_slice(&plane[y * chroma_width + pic_x / 2..][..columns as usize]);
            }
        }
        YuvFrame::from_packed(width, height, buffer).map_err(|_| Vec::new())
    }

    /// The visible picture of `prev` as top-down RGBA into `self.rgba`.
    pub(super) fn convert_to_rgba(&mut self) {
        let info = &self.info;
        let (pic_w, pic_h) = (info.width as usize, info.height as usize);
        let (pic_x, pic_y) = (info.pic_x as usize, info.pic_y as usize);
        let (halved_x, halved_y) = (info.chroma_halved_x(), info.chroma_halved_y());
        let luma_width = self.layout.planes[0].width;
        let chroma_width = self.layout.planes[1].width;
        self.rgba.clear();
        self.rgba.reserve(pic_w * pic_h * 4);
        for dy in 0..pic_h {
            let y = pic_y + pic_h - 1 - dy;
            let cy = if halved_y { y / 2 } else { y };
            for dx in 0..pic_w {
                let x = pic_x + dx;
                let cx = if halved_x { x / 2 } else { x };
                let luma = i32::from(self.prev[0][y * luma_width + x]);
                let cb = i32::from(self.prev[1][cy * chroma_width + cx]);
                let cr = i32::from(self.prev[2][cy * chroma_width + cx]);
                let c = (luma - 16) * 298 + 128;
                let (d, e) = (cb - 128, cr - 128);
                let channel = |v: i32| u8::try_from((v >> 8).clamp(0, 255)).unwrap_or(0);
                self.rgba.extend_from_slice(&[
                    channel(c + 409 * e),
                    channel(c - 100 * d - 208 * e),
                    channel(c + 516 * d),
                    255,
                ]);
            }
        }
    }
}

/// Fills `out` with the 8x8 prediction at `origin` displaced by `vector`.
fn predict(
    reference: &[u8],
    width: usize,
    height: usize,
    origin: (usize, usize),
    vector: (i32, i32),
    divisors: (i32, i32),
    out: &mut [u8; 64],
) {
    let (x1, x2) = vector_offsets(vector.0, divisors.0);
    let (y1, y2) = vector_offsets(vector.1, divisors.1);
    let clamp = |value: i32, limit: usize| {
        let max = i32::try_from(limit).unwrap_or(i32::MAX) - 1;
        usize::try_from(value.clamp(0, max)).unwrap_or(0)
    };
    let (ox, oy) = (
        i32::try_from(origin.0).unwrap_or(0),
        i32::try_from(origin.1).unwrap_or(0),
    );
    for r in 0..8i32 {
        for c in 0..8i32 {
            let a = reference[clamp(oy + y1 + r, height) * width + clamp(ox + x1 + c, width)];
            let value = if (x1, y1) == (x2, y2) {
                a
            } else {
                let b = reference[clamp(oy + y2 + r, height) * width + clamp(ox + x2 + c, width)];
                u8::try_from((i32::from(a) + i32::from(b)) >> 1).unwrap_or(0)
            };
            out[usize::try_from(r * 8 + c).unwrap_or(0)] = value;
        }
    }
}

/// Filters the vertical edge between columns `fx + 1` and `fx + 2`, on the
/// eight rows from `fy`.
fn filter_rows(pixels: &mut [u8], width: usize, fx: usize, fy: usize, limit: i32) {
    for row in fy..fy + 8 {
        let at = row * width + fx;
        let (a, b) = filter_edge(
            [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]],
            limit,
        );
        pixels[at + 1] = a;
        pixels[at + 2] = b;
    }
}

/// Filters the horizontal edge between rows `fy + 1` and `fy + 2`, on the
/// eight columns from `fx`.
fn filter_columns(pixels: &mut [u8], width: usize, fx: usize, fy: usize, limit: i32) {
    for col in fx..fx + 8 {
        let at = fy * width + col;
        let (a, b) = filter_edge(
            [
                pixels[at],
                pixels[at + width],
                pixels[at + 2 * width],
                pixels[at + 3 * width],
            ],
            limit,
        );
        pixels[at + width] = a;
        pixels[at + 2 * width] = b;
    }
}
