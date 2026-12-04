// crates/wolf-host/src/video/headers.rs
//! The three Theora header packets: identification, comment (skipped) and setup.

use super::VideoError;
use super::bits::BitReader;
use super::huffman::HuffTree;

/// Bits needed to write `value` (0 needs none).
pub(super) fn ilog(value: u32) -> u32 {
    u32::BITS - value.leading_zeros()
}

/// The identification header: the geometry and timing of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// Width of the coded frame in macroblocks.
    pub(super) mb_width: u32,
    /// Height of the coded frame in macroblocks.
    pub(super) mb_height: u32,
    /// Width of the visible picture in pixels.
    pub width: u32,
    /// Height of the visible picture in pixels.
    pub height: u32,
    /// Column of the picture's left edge in the coded frame.
    pub(super) pic_x: u32,
    /// Row of the picture's bottom edge above the coded frame's bottom.
    pub(super) pic_y: u32,
    /// Frame rate numerator.
    pub fps_num: u32,
    /// Frame rate denominator.
    pub fps_den: u32,
    /// The pixel format: 0 is 4:2:0, 2 is 4:2:2, 3 is 4:4:4.
    pub(super) pixel_format: u32,
    /// Bits of a granule position below the keyframe number.
    pub(super) keyframe_shift: u32,
}

impl Info {
    /// The geometry and timing of a stream that is not Theora (`.mp4`, `.avi`): the picture is
    /// the whole frame and the Theora-only coding fields hold neutral values.
    pub(super) fn plain(width: u32, height: u32, fps_num: u32, fps_den: u32) -> Self {
        Self {
            mb_width: width.div_ceil(16),
            mb_height: height.div_ceil(16),
            width,
            height,
            pic_x: 0,
            pic_y: 0,
            fps_num: fps_num.max(1),
            fps_den: fps_den.max(1),
            pixel_format: 0,
            keyframe_shift: 0,
        }
    }

    /// Whether the chroma planes have half the luma width.
    pub(super) fn chroma_halved_x(&self) -> bool {
        self.pixel_format & 1 == 0
    }

    /// Whether the chroma planes have half the luma height.
    pub(super) fn chroma_halved_y(&self) -> bool {
        self.pixel_format == 0
    }
}

/// Reads the identification header packet.
pub(super) fn parse_info(packet: &[u8]) -> Result<Info, VideoError> {
    let mut reader = BitReader::new(packet);
    check_magic(&mut reader, 0x80)?;
    let major = reader.bits(8)?;
    let minor = reader.bits(8)?;
    let _revision = reader.bits(8)?;
    if major != 3 || minor > 2 {
        return Err(VideoError::Unsupported("Theora version"));
    }
    let mb_width = reader.bits(16)?;
    let mb_height = reader.bits(16)?;
    let width = reader.bits(24)?;
    let height = reader.bits(24)?;
    let pic_x = reader.bits(8)?;
    let pic_y = reader.bits(8)?;
    let fps_num = reader.bits(32)?;
    let fps_den = reader.bits(32)?;
    let _aspect_num = reader.bits(24)?;
    let _aspect_den = reader.bits(24)?;
    let _color_space = reader.bits(8)?;
    let _nominal_bitrate = reader.bits(24)?;
    let _quality = reader.bits(6)?;
    let keyframe_shift = reader.bits(5)?;
    let pixel_format = reader.bits(2)?;
    let _reserved = reader.bits(3)?;
    if pixel_format == 1 {
        return Err(VideoError::Unsupported("reserved pixel format"));
    }
    let frame_width = mb_width * 16;
    let frame_height = mb_height * 16;
    if mb_width == 0
        || mb_height == 0
        || width == 0
        || height == 0
        || width + pic_x > frame_width
        || height + pic_y > frame_height
        || fps_num == 0
        || fps_den == 0
    {
        return Err(VideoError::Malformed("frame geometry"));
    }
    Ok(Info {
        mb_width,
        mb_height,
        width,
        height,
        pic_x,
        pic_y,
        fps_num,
        fps_den,
        pixel_format,
        keyframe_shift,
    })
}

/// Checks the packet type byte and the `theora` signature.
pub(super) fn check_magic(reader: &mut BitReader<'_>, kind: u8) -> Result<(), VideoError> {
    if reader.byte()? != kind {
        return Err(VideoError::Malformed("header type"));
    }
    for expected in b"theora" {
        if reader.byte()? != *expected {
            return Err(VideoError::Malformed("header signature"));
        }
    }
    Ok(())
}

/// One quantizer range list: which base matrices bracket each quantizer index.
#[derive(Debug, Clone, Default)]
struct RangeList {
    sizes: Vec<u32>,
    matrices: Vec<usize>,
}

/// The setup header: loop filter limits, quantizers and Huffman tables.
#[derive(Debug, Clone)]
pub(super) struct Setup {
    /// Loop filter limit by quantizer index.
    pub(super) loop_limits: [u8; 64],
    /// The dequantization matrix per `[inter][plane][qi]`, in natural order.
    pub(super) quant: Vec<[[u16; 64]; 64]>,
    /// The 80 token Huffman trees.
    pub(super) trees: Vec<HuffTree>,
}

impl Setup {
    /// The dequantization matrix for block kind `inter`, plane `plane` and `qi`.
    pub(super) fn matrix(&self, inter: bool, plane: usize, qi: usize) -> &[u16; 64] {
        &self.quant[usize::from(inter) * 3 + plane][qi.min(63)]
    }
}

/// Reads the setup header packet.
pub(super) fn parse_setup(packet: &[u8]) -> Result<Setup, VideoError> {
    let mut reader = BitReader::new(packet);
    check_magic(&mut reader, 0x82)?;
    let limit_bits = reader.bits(3)?;
    let mut loop_limits = [0u8; 64];
    for limit in &mut loop_limits {
        *limit = u8::try_from(reader.bits(limit_bits)?)
            .map_err(|_| VideoError::Malformed("loop limit"))?;
    }
    let ac_bits = reader.bits(4)? + 1;
    let mut ac_scale = [0u32; 64];
    for scale in &mut ac_scale {
        *scale = reader.bits(ac_bits)?;
    }
    let dc_bits = reader.bits(4)? + 1;
    let mut dc_scale = [0u32; 64];
    for scale in &mut dc_scale {
        *scale = reader.bits(dc_bits)?;
    }
    let matrix_count = reader.index(9)? + 1;
    let mut bases = vec![[0u32; 64]; matrix_count];
    for base in &mut bases {
        for entry in base.iter_mut() {
            *entry = reader.bits(8)?;
        }
    }
    let ranges = read_ranges(&mut reader, matrix_count)?;
    let mut quant = Vec::with_capacity(6);
    for (slot, list) in ranges.iter().enumerate() {
        let inter = slot >= 3;
        quant.push(build_matrices(list, &bases, &ac_scale, &dc_scale, inter)?);
    }
    let mut trees = Vec::with_capacity(80);
    for _ in 0..80 {
        trees.push(HuffTree::read(&mut reader)?);
    }
    Ok(Setup {
        loop_limits,
        quant,
        trees,
    })
}

/// The six range lists, indexed `inter * 3 + plane`.
fn read_ranges(
    reader: &mut BitReader<'_>,
    matrix_count: usize,
) -> Result<Vec<RangeList>, VideoError> {
    let matrix_bits = ilog(u32::try_from(matrix_count - 1).unwrap_or(0));
    let mut lists: Vec<RangeList> = Vec::with_capacity(6);
    for slot in 0..6usize {
        let new_ranges = if slot == 0 { true } else { reader.flag()? };
        if !new_ranges {
            let source = if slot >= 3 && reader.flag()? {
                slot - 3
            } else {
                slot - 1
            };
            let copy = lists[source].clone();
            lists.push(copy);
            continue;
        }
        let mut list = RangeList::default();
        let first = reader.index(matrix_bits)?;
        list.matrices.push(first);
        let mut total = 0u32;
        while total < 63 {
            let size = reader.bits(ilog(62 - total))? + 1;
            total += size;
            if total > 63 {
                return Err(VideoError::Malformed("quantizer range"));
            }
            list.sizes.push(size);
            list.matrices.push(reader.index(matrix_bits)?);
        }
        if list.matrices.iter().any(|&index| index >= matrix_count) {
            return Err(VideoError::Malformed("base matrix index"));
        }
        lists.push(list);
    }
    Ok(lists)
}

/// The 64 dequantization matrices (one per quantizer index) of one range list.
fn build_matrices(
    list: &RangeList,
    bases: &[[u32; 64]],
    ac_scale: &[u32; 64],
    dc_scale: &[u32; 64],
    inter: bool,
) -> Result<[[u16; 64]; 64], VideoError> {
    let mut out = [[0u16; 64]; 64];
    for (qi, matrix) in out.iter_mut().enumerate() {
        let qi32 = u32::try_from(qi).map_err(|_| VideoError::Malformed("qi"))?;
        let mut start = 0u32;
        let mut range = list.sizes.len() - 1;
        for (index, &size) in list.sizes.iter().enumerate() {
            if qi32 <= start + size {
                range = index;
                break;
            }
            start += size;
        }
        let size = list.sizes[range];
        let offset = qi32 - start;
        let low = &bases[list.matrices[range]];
        let high = &bases[list.matrices[range + 1]];
        for (index, slot) in matrix.iter_mut().enumerate() {
            let blended =
                (2 * ((size - offset) * low[index] + offset * high[index]) + size) / (2 * size);
            let scale = if index == 0 {
                dc_scale[qi]
            } else {
                ac_scale[qi]
            };
            let minimum = match (inter, index == 0) {
                (false, true) => 16,
                (false, false) => 8,
                (true, true) => 32,
                (true, false) => 16,
            };
            let value = ((scale * blended / 100) * 4).clamp(minimum, 4096);
            *slot = u16::try_from(value).map_err(|_| VideoError::Malformed("quantizer"))?;
        }
    }
    Ok(out)
}
