// crates/wolf-host/src/video/layout.rs
//! The block, superblock and macroblock numbering of a coded frame.
//!
//! Every plane is a grid of 8x8 blocks stored lower row first. Blocks are
//! numbered in coded order over the three planes (luma, then Cb, then Cr): by
//! superblock (4x4 blocks) in raster order, and inside a superblock along a
//! Hilbert curve.

use super::headers::Info;

/// The Hilbert curve through the 4x4 blocks of a superblock, as `(dx, dy)`.
const HILBERT: [(u32, u32); 16] = [
    (0, 0),
    (1, 0),
    (1, 1),
    (0, 1),
    (0, 2),
    (0, 3),
    (1, 3),
    (1, 2),
    (2, 2),
    (2, 3),
    (3, 3),
    (3, 2),
    (3, 1),
    (2, 1),
    (2, 0),
    (3, 0),
];

/// The order of the 2x2 macroblocks of a superblock, as `(mbx, mby)`.
const MB_ORDER: [(u32, u32); 4] = [(0, 0), (0, 1), (1, 1), (1, 0)];

/// One plane's grid of blocks.
#[derive(Debug, Clone)]
pub(super) struct PlaneLayout {
    /// Blocks per row.
    pub(super) bw: u32,
    /// Block rows.
    pub(super) bh: u32,
    /// Pixels per row.
    pub(super) width: usize,
    /// Pixel rows.
    pub(super) height: usize,
    /// The coded index of the block at `(bx, by)`, by `by * bw + bx`.
    pub(super) raster: Vec<u32>,
}

/// Where one block lies.
#[derive(Debug, Clone, Copy)]
pub(super) struct Block {
    /// 0 luma, 1 Cb, 2 Cr.
    pub(super) plane: usize,
    /// Block column.
    pub(super) bx: u32,
    /// Block row, counted from the bottom.
    pub(super) by: u32,
}

/// The blocks of one macroblock.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct MbBlocks {
    /// The four luma blocks: lower left, lower right, upper left, upper right.
    pub(super) luma: [u32; 4],
    /// The Cb and Cr blocks (raster order, `chroma_count` of them each).
    pub(super) chroma: [[u32; 4]; 2],
    /// How many chroma blocks of each plane the macroblock holds.
    pub(super) chroma_count: usize,
}

/// The numbering of all blocks of a frame.
#[derive(Debug, Clone)]
pub(super) struct Layout {
    pub(super) planes: [PlaneLayout; 3],
    /// Every block by coded index.
    pub(super) blocks: Vec<Block>,
    /// First coded index and block count of each superblock.
    pub(super) superblocks: Vec<(u32, u32)>,
    /// The macroblock holding each block.
    pub(super) mb_of: Vec<u32>,
    /// The blocks of each macroblock, in macroblock coded order.
    pub(super) macroblocks: Vec<MbBlocks>,
    /// How many blocks are luma (they come first).
    pub(super) luma_blocks: usize,
}

impl Layout {
    pub(super) fn new(info: &Info) -> Self {
        let luma_bw = info.mb_width * 2;
        let luma_bh = info.mb_height * 2;
        let (chroma_bw, chroma_bh) = (
            if info.chroma_halved_x() {
                luma_bw / 2
            } else {
                luma_bw
            },
            if info.chroma_halved_y() {
                luma_bh / 2
            } else {
                luma_bh
            },
        );
        let dims = [
            (luma_bw, luma_bh),
            (chroma_bw, chroma_bh),
            (chroma_bw, chroma_bh),
        ];
        let mut blocks = Vec::new();
        let mut superblocks = Vec::new();
        let mut planes: Vec<PlaneLayout> = Vec::with_capacity(3);
        for (plane, &(bw, bh)) in dims.iter().enumerate() {
            let mut raster = vec![0u32; (bw * bh) as usize];
            for sby in 0..bh.div_ceil(4) {
                for sbx in 0..bw.div_ceil(4) {
                    let first = u32::try_from(blocks.len()).unwrap_or(u32::MAX);
                    push_superblock(&mut blocks, &mut raster, (plane, bw, bh), (sbx, sby));
                    let count = u32::try_from(blocks.len()).unwrap_or(u32::MAX) - first;
                    superblocks.push((first, count));
                }
            }
            planes.push(PlaneLayout {
                bw,
                bh,
                width: (bw * 8) as usize,
                height: (bh * 8) as usize,
                raster,
            });
        }
        let luma_blocks = planes[0].raster.len();
        let mut layout = Self {
            planes: [planes[0].clone(), planes[1].clone(), planes[2].clone()],
            mb_of: vec![0; blocks.len()],
            blocks,
            superblocks,
            macroblocks: Vec::new(),
            luma_blocks,
        };
        layout.build_macroblocks(info);
        layout
    }

    fn build_macroblocks(&mut self, info: &Info) {
        let (hs, vs) = (info.chroma_halved_x(), info.chroma_halved_y());
        let (mbw, mbh) = (info.mb_width, info.mb_height);
        let chroma_step = (if hs { 1 } else { 2 }, if vs { 1 } else { 2 });
        // Superblock by superblock (rows of them), each of its macroblocks in coding order.
        let superblocks =
            (0..mbh.div_ceil(2)).flat_map(|sby| (0..mbw.div_ceil(2)).map(move |sbx| (sbx, sby)));
        for (sbx, sby) in superblocks {
            for (ox, oy) in MB_ORDER {
                let (mx, my) = (sbx * 2 + ox, sby * 2 + oy);
                if mx < mbw && my < mbh {
                    let mb = self.macroblock((mx, my), chroma_step);
                    self.claim(&mb);
                    self.macroblocks.push(mb);
                }
            }
        }
    }

    /// The blocks of macroblock `(mx, my)`: its four luma blocks, and `xs` × `ys` blocks of
    /// each chroma plane (`chroma_step`).
    fn macroblock(&self, (mx, my): (u32, u32), (xs, ys): (u32, u32)) -> MbBlocks {
        let at = |plane: usize, bx: u32, by: u32| {
            let layout = &self.planes[plane];
            layout.raster[(by * layout.bw + bx) as usize]
        };
        let mut mb = MbBlocks::default();
        for (k, (dx, dy)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
            mb.luma[k] = at(0, mx * 2 + dx, my * 2 + dy);
        }
        for plane in 1..3 {
            let mut count = 0;
            for cy in 0..ys {
                for cx in 0..xs {
                    mb.chroma[plane - 1][count] = at(plane, mx * xs + cx, my * ys + cy);
                    count += 1;
                }
            }
            mb.chroma_count = count;
        }
        mb
    }

    /// Marks the blocks of `mb` as those of the next macroblock.
    fn claim(&mut self, mb: &MbBlocks) {
        let mbi = u32::try_from(self.macroblocks.len()).unwrap_or(u32::MAX);
        for &bi in &mb.luma {
            self.mb_of[bi as usize] = mbi;
        }
        for plane in &mb.chroma {
            for &bi in &plane[..mb.chroma_count] {
                self.mb_of[bi as usize] = mbi;
            }
        }
    }
}

/// Pushes the blocks of superblock `(sbx, sby)` of `plane` (`bw` × `bh` blocks) in Hilbert
/// order, noting each one's index in the plane's raster.
fn push_superblock(
    blocks: &mut Vec<Block>,
    raster: &mut [u32],
    (plane, bw, bh): (usize, u32, u32),
    (sbx, sby): (u32, u32),
) {
    for (dx, dy) in HILBERT {
        let (bx, by) = (sbx * 4 + dx, sby * 4 + dy);
        if bx < bw && by < bh {
            raster[(by * bw + bx) as usize] = u32::try_from(blocks.len()).unwrap_or(u32::MAX);
            blocks.push(Block { plane, bx, by });
        }
    }
}
