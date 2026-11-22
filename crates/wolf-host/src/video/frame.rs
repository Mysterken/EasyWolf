// crates/wolf-host/src/video/frame.rs
//! The syntax of a frame packet: coded flags, modes, vectors, quantizer
//! indices and coefficient tokens.

use super::bits::BitReader;
use super::{Decoder, Scratch, VideoError};

/// What the frame header says.
#[derive(Debug, Clone, Copy)]
pub(super) struct FrameHeader {
    /// Whether the frame predicts from earlier ones.
    pub(super) inter: bool,
    /// The quantizer indices the frame can use.
    pub(super) qis: [u8; 3],
    /// How many of `qis` are set.
    pub(super) nqis: usize,
}

/// Macroblock coding modes.
pub(super) const MODE_INTER_NOMV: u8 = 0;
pub(super) const MODE_INTRA: u8 = 1;
pub(super) const MODE_INTER_MV: u8 = 2;
pub(super) const MODE_INTER_MV_LAST: u8 = 3;
pub(super) const MODE_INTER_MV_LAST2: u8 = 4;
pub(super) const MODE_GOLDEN_NOMV: u8 = 5;
pub(super) const MODE_GOLDEN_MV: u8 = 6;
pub(super) const MODE_INTER_MV_FOUR: u8 = 7;

/// The reference a mode predicts from: 0 none (intra), 1 the previous frame,
/// 2 the golden frame.
pub(super) fn reference_of(mode: u8) -> u8 {
    match mode {
        MODE_INTRA => 0,
        MODE_GOLDEN_NOMV | MODE_GOLDEN_MV => 2,
        _ => 1,
    }
}

/// The fixed mode alphabets of schemes 1 to 6, by code rank.
const MODE_ALPHABETS: [[u8; 8]; 6] = [
    [3, 4, 2, 0, 1, 5, 6, 7],
    [3, 4, 0, 2, 1, 5, 6, 7],
    [3, 2, 4, 0, 1, 5, 6, 7],
    [3, 2, 0, 4, 1, 5, 6, 7],
    [0, 3, 4, 2, 1, 5, 6, 7],
    [0, 5, 3, 4, 2, 1, 6, 7],
];

/// The longest run a long-run code can carry; one that long is followed by a
/// fresh bit value instead of a flip.
const LONG_RUN_MAX: usize = 4129;

/// A bit string of `count` bits made of alternating runs.
fn read_runs(
    reader: &mut BitReader<'_>,
    count: usize,
    long: bool,
    out: &mut Vec<bool>,
) -> Result<(), VideoError> {
    out.clear();
    out.reserve(count);
    if count == 0 {
        return Ok(());
    }
    let mut bit = reader.flag()?;
    while out.len() < count {
        let run = if long {
            long_run_length(reader)?
        } else {
            short_run_length(reader)?
        };
        let take = run.min(count - out.len());
        out.resize(out.len() + take, bit);
        if out.len() == count {
            break;
        }
        bit = if long && run == LONG_RUN_MAX {
            reader.flag()?
        } else {
            !bit
        };
    }
    Ok(())
}

pub(super) fn long_run_length(reader: &mut BitReader<'_>) -> Result<usize, VideoError> {
    // (extra bits, first length) after n set bits and a clear bit.
    const STEPS: [(u32, usize); 6] = [(0, 1), (1, 2), (1, 4), (2, 6), (3, 10), (4, 18)];
    for (extra, start) in STEPS {
        if !reader.flag()? {
            return Ok(start + reader.index(extra)?);
        }
    }
    Ok(34 + reader.index(12)?)
}

pub(super) fn short_run_length(reader: &mut BitReader<'_>) -> Result<usize, VideoError> {
    const STEPS: [(u32, usize); 5] = [(1, 1), (1, 3), (1, 5), (2, 7), (2, 11)];
    for (extra, start) in STEPS {
        if !reader.flag()? {
            return Ok(start + reader.index(extra)?);
        }
    }
    Ok(15 + reader.index(4)?)
}

/// One motion vector component.
fn read_mv_component(reader: &mut BitReader<'_>, direct: bool) -> Result<i32, VideoError> {
    let magnitude = if direct {
        reader.bits(5)?
    } else {
        // Codes up to four bits long carry the values 0 to 3.
        match reader.bits(3)? {
            0 => return Ok(0),
            1 => return Ok(1),
            2 => return Ok(-1),
            3 => return Ok(if reader.flag()? { -2 } else { 2 }),
            4 => return Ok(if reader.flag()? { -3 } else { 3 }),
            5 => 4 + reader.bits(2)?,
            6 => 8 + reader.bits(3)?,
            _ => 16 + reader.bits(4)?,
        }
    };
    let magnitude = i32::try_from(magnitude).map_err(|_| VideoError::Malformed("vector"))?;
    Ok(if reader.flag()? {
        -magnitude
    } else {
        magnitude
    })
}

/// A coefficient index (at most 64) as a byte.
fn small(index: usize) -> u8 {
    u8::try_from(index).unwrap_or(64)
}

/// `value / divisor` rounded to nearest, ties away from zero.
fn round_div(value: i32, divisor: i32) -> i32 {
    if value >= 0 {
        (value + divisor / 2) / divisor
    } else {
        -((-value + divisor / 2) / divisor)
    }
}

impl Decoder {
    /// Reads the frame header; an empty packet is a dropped inter frame.
    pub(super) fn read_header(
        &self,
        reader: &mut BitReader<'_>,
        empty: bool,
    ) -> Result<FrameHeader, VideoError> {
        if empty {
            return Ok(FrameHeader {
                inter: true,
                qis: [63, 0, 0],
                nqis: 1,
            });
        }
        if reader.flag()? {
            return Err(VideoError::Malformed("not a frame packet"));
        }
        let inter = reader.flag()?;
        let mut qis = [0u8; 3];
        qis[0] = reader.byte_of(6)?;
        let mut nqis = 1;
        for _ in 0..2 {
            if !reader.flag()? {
                break;
            }
            qis[nqis] = reader.byte_of(6)?;
            nqis += 1;
        }
        if !inter {
            reader.bits(3)?;
        }
        Ok(FrameHeader { inter, qis, nqis })
    }

    /// Fills `bcoded`: which blocks the frame carries data for.
    pub(super) fn read_coded_flags(
        &mut self,
        reader: &mut BitReader<'_>,
        inter: bool,
        empty: bool,
    ) -> Result<(), VideoError> {
        let blocks = self.layout.blocks.len();
        self.bcoded.clear();
        if empty {
            self.bcoded.resize(blocks, false);
            return Ok(());
        }
        if !inter {
            self.bcoded.resize(blocks, true);
            return Ok(());
        }
        let superblocks = &self.layout.superblocks;
        let [partial, whole, single] = &mut self.scratch.runs;
        read_runs(reader, superblocks.len(), true, partial)?;
        let whole_count = partial.iter().filter(|&&flag| !flag).count();
        read_runs(reader, whole_count, true, whole)?;
        let partial_blocks: usize = superblocks
            .iter()
            .zip(partial.iter())
            .filter(|(_, flag)| **flag)
            .map(|(&(_, len), _)| len as usize)
            .sum();
        read_runs(reader, partial_blocks, false, single)?;
        let (mut whole_at, mut single_at) = (0, 0);
        for (&(_, len), &is_partial) in superblocks.iter().zip(partial.iter()) {
            if is_partial {
                self.bcoded
                    .extend_from_slice(&single[single_at..single_at + len as usize]);
                single_at += len as usize;
            } else {
                let coded = whole[whole_at];
                whole_at += 1;
                self.bcoded.extend(std::iter::repeat_n(coded, len as usize));
            }
        }
        Ok(())
    }

    /// Fills `modes`, one per macroblock.
    pub(super) fn read_modes(
        &mut self,
        reader: &mut BitReader<'_>,
        inter: bool,
    ) -> Result<(), VideoError> {
        let count = self.layout.macroblocks.len();
        self.modes.clear();
        if !inter {
            self.modes.resize(count, MODE_INTRA);
            return Ok(());
        }
        let scheme = reader.bits(3)?;
        let mut alphabet = [0u8; 8];
        match scheme {
            0 => {
                for mode in 0..8u8 {
                    alphabet[reader.index(3)?] = mode;
                }
            }
            1..=6 => alphabet = MODE_ALPHABETS[scheme as usize - 1],
            _ => {}
        }
        for mb in &self.layout.macroblocks {
            if !mb.luma.iter().any(|&bi| self.bcoded[bi as usize]) {
                self.modes.push(MODE_INTER_NOMV);
            } else if scheme == 7 {
                self.modes.push(reader.byte_of(3)?);
            } else {
                let mut ones = 0;
                while ones < 7 && reader.flag()? {
                    ones += 1;
                }
                self.modes.push(alphabet[ones]);
            }
        }
        Ok(())
    }

    /// Fills `mvs`, one vector per block.
    pub(super) fn read_vectors(
        &mut self,
        reader: &mut BitReader<'_>,
        inter: bool,
    ) -> Result<(), VideoError> {
        self.mvs.clear();
        self.mvs.resize(self.layout.blocks.len(), (0, 0));
        if !inter {
            return Ok(());
        }
        let direct = reader.flag()?;
        let (mut last1, mut last2) = ((0, 0), (0, 0));
        let pixel_format = self.info.pixel_format;
        for (mbi, mb) in self.layout.macroblocks.iter().enumerate() {
            let read = |reader: &mut BitReader<'_>| -> Result<(i32, i32), VideoError> {
                let x = read_mv_component(reader, direct)?;
                let y = read_mv_component(reader, direct)?;
                Ok((x, y))
            };
            let mode = self.modes[mbi];
            let mv = match mode {
                MODE_INTER_MV_FOUR => {
                    let (luma, last_coded) = read_four(&mb.luma, &self.bcoded, || read(reader))?;
                    for (&bi, &mv) in mb.luma.iter().zip(&luma) {
                        self.mvs[bi as usize] = mv;
                    }
                    last2 = last1;
                    last1 = last_coded;
                    let chroma =
                        (0..2).flat_map(|plane| (0..mb.chroma_count).map(move |k| (plane, k)));
                    for (plane, k) in chroma {
                        self.mvs[mb.chroma[plane][k] as usize] =
                            chroma_vector(pixel_format, &luma, k);
                    }
                    continue;
                }
                MODE_GOLDEN_MV => read(reader)?,
                MODE_INTER_MV_LAST2 => {
                    std::mem::swap(&mut last1, &mut last2);
                    last1
                }
                MODE_INTER_MV_LAST => last1,
                MODE_INTER_MV => {
                    let mv = read(reader)?;
                    last2 = last1;
                    last1 = mv;
                    mv
                }
                _ => (0, 0),
            };
            for &bi in &mb.luma {
                self.mvs[bi as usize] = mv;
            }
            for plane in 0..2 {
                for k in 0..mb.chroma_count {
                    self.mvs[mb.chroma[plane][k] as usize] = mv;
                }
            }
        }
        Ok(())
    }

    /// Fills `qiis`: which of the frame's quantizer indices each block uses.
    pub(super) fn read_quantizer_indices(
        &mut self,
        reader: &mut BitReader<'_>,
        nqis: usize,
    ) -> Result<(), VideoError> {
        self.qiis.clear();
        self.qiis.resize(self.layout.blocks.len(), 0);
        let Scratch { runs, blocks, .. } = &mut self.scratch;
        let bits = &mut runs[0];
        for qii in 0..nqis.saturating_sub(1) {
            blocks.clear();
            blocks.extend(
                (0..self.qiis.len())
                    .filter(|&bi| self.bcoded[bi] && usize::from(self.qiis[bi]) == qii),
            );
            read_runs(reader, blocks.len(), true, bits)?;
            for (&bi, &bit) in blocks.iter().zip(bits.iter()) {
                self.qiis[bi] += u8::from(bit);
            }
        }
        Ok(())
    }

    /// Fills `coeffs` and `ncoeffs` from the token stream.
    pub(super) fn read_coefficients(
        &mut self,
        reader: &mut BitReader<'_>,
    ) -> Result<(), VideoError> {
        let blocks = self.layout.blocks.len();
        self.coeffs.clear();
        self.coeffs.resize(blocks, [0; 64]);
        self.tis.clear();
        self.tis.resize(blocks, 0);
        self.ncoeffs.clear();
        self.ncoeffs.resize(blocks, 0);
        let mut coded = std::mem::take(&mut self.scratch.blocks);
        coded.clear();
        coded.extend((0..blocks).filter(|&bi| self.bcoded[bi]));
        let result = self.read_tokens(reader, &coded);
        self.scratch.blocks = coded;
        result
    }

    /// The token stream of [`Self::read_coefficients`], for the blocks `coded`.
    fn read_tokens(
        &mut self,
        reader: &mut BitReader<'_>,
        coded: &[usize],
    ) -> Result<(), VideoError> {
        let luma_blocks = self.layout.luma_blocks;
        let (mut hti_l, mut hti_c) = (0usize, 0usize);
        let mut eobs = 0usize;
        for ti in 0..64usize {
            if ti <= 1 {
                hti_l = reader.index(4)?;
                hti_c = reader.index(4)?;
            }
            let group = match ti {
                0 => 0,
                1..=5 => 1,
                6..=14 => 2,
                15..=27 => 3,
                _ => 4,
            };
            for &bi in coded {
                if usize::from(self.tis[bi]) != ti {
                    continue;
                }
                self.ncoeffs[bi] = small(ti);
                if eobs > 0 {
                    self.tis[bi] = 64;
                    eobs -= 1;
                    continue;
                }
                let table = 16 * group + if bi < luma_blocks { hti_l } else { hti_c };
                let token = self
                    .setup
                    .trees
                    .get(table)
                    .ok_or(VideoError::Malformed("Huffman table"))?
                    .decode(reader)?;
                eobs = self.apply_token(reader, coded, (bi, ti), token)?;
            }
        }
        Ok(())
    }

    /// Applies `token` to block `bi` at token index `ti`: an end-of-block run (it returns how
    /// many of the blocks after this one the run also ends), a zero run, or a coefficient.
    fn apply_token(
        &mut self,
        reader: &mut BitReader<'_>,
        coded: &[usize],
        (bi, ti): (usize, usize),
        token: u8,
    ) -> Result<usize, VideoError> {
        match token {
            0..=6 => {
                let run = match token {
                    0 => 1,
                    1 => 2,
                    2 => 3,
                    3 => 4 + reader.index(2)?,
                    4 => 8 + reader.index(3)?,
                    5 => 16 + reader.index(4)?,
                    _ => match reader.index(12)? {
                        0 => coded.iter().filter(|&&bj| self.tis[bj] < 64).count(),
                        n => n,
                    },
                };
                self.tis[bi] = 64;
                Ok(run.saturating_sub(1))
            }
            7 | 8 => {
                let run = 1 + if token == 7 {
                    reader.index(3)?
                } else {
                    reader.index(6)?
                };
                if ti + run > 64 {
                    return Err(VideoError::Malformed("zero run"));
                }
                self.tis[bi] = small(ti + run);
                Ok(0)
            }
            _ => {
                let (run, value) = read_value_token(reader, token)?;
                let at = ti + run;
                if at >= 64 {
                    return Err(VideoError::Malformed("coefficient index"));
                }
                self.coeffs[bi][at] = value;
                self.tis[bi] = small(at + 1);
                self.ncoeffs[bi] = small(at + 1);
                Ok(0)
            }
        }
    }
}

/// The zero run before, and the value of, a coefficient token (9 to 31).
fn read_value_token(reader: &mut BitReader<'_>, token: u8) -> Result<(usize, i16), VideoError> {
    let signed = |reader: &mut BitReader<'_>, magnitude: usize| -> Result<i16, VideoError> {
        let negative = reader.flag()?;
        let magnitude = i16::try_from(magnitude).map_err(|_| VideoError::Malformed("value"))?;
        Ok(if negative { -magnitude } else { magnitude })
    };
    Ok(match token {
        9 => (0, 1),
        10 => (0, -1),
        11 => (0, 2),
        12 => (0, -2),
        13..=16 => (0, signed(reader, usize::from(token) - 10)?),
        17 => {
            let negative = reader.flag()?;
            let magnitude = 7 + reader.index(1)?;
            (0, apply_sign(negative, magnitude)?)
        }
        18 => {
            let negative = reader.flag()?;
            let magnitude = 9 + reader.index(2)?;
            (0, apply_sign(negative, magnitude)?)
        }
        19 => {
            let negative = reader.flag()?;
            let magnitude = 13 + reader.index(3)?;
            (0, apply_sign(negative, magnitude)?)
        }
        20 => {
            let negative = reader.flag()?;
            let magnitude = 21 + reader.index(4)?;
            (0, apply_sign(negative, magnitude)?)
        }
        21 => {
            let negative = reader.flag()?;
            let magnitude = 37 + reader.index(5)?;
            (0, apply_sign(negative, magnitude)?)
        }
        22 => {
            let negative = reader.flag()?;
            let magnitude = 69 + reader.index(9)?;
            (0, apply_sign(negative, magnitude)?)
        }
        23..=27 => (usize::from(token) - 22, signed(reader, 1)?),
        28 => {
            let negative = reader.flag()?;
            let run = 6 + reader.index(2)?;
            (run, apply_sign(negative, 1)?)
        }
        29 => {
            let negative = reader.flag()?;
            let run = 10 + reader.index(3)?;
            (run, apply_sign(negative, 1)?)
        }
        30 => {
            let negative = reader.flag()?;
            let magnitude = 2 + reader.index(1)?;
            (1, apply_sign(negative, magnitude)?)
        }
        _ => {
            let negative = reader.flag()?;
            let magnitude = 2 + reader.index(1)?;
            let run = 2 + reader.index(1)?;
            (run, apply_sign(negative, magnitude)?)
        }
    })
}

fn apply_sign(negative: bool, magnitude: usize) -> Result<i16, VideoError> {
    let magnitude = i16::try_from(magnitude).map_err(|_| VideoError::Malformed("value"))?;
    Ok(if negative { -magnitude } else { magnitude })
}

/// The vector of chroma block `k` of an `INTER_MV_FOUR` macroblock whose luma
/// blocks have `luma` (lower left, lower right, upper left, upper right).
fn chroma_vector(pixel_format: u32, luma: &[(i32, i32); 4], k: usize) -> (i32, i32) {
    let average = |blocks: &[usize]| {
        let count = i32::try_from(blocks.len()).unwrap_or(1);
        let x: i32 = blocks.iter().map(|&b| luma[b].0).sum();
        let y: i32 = blocks.iter().map(|&b| luma[b].1).sum();
        (round_div(x, count), round_div(y, count))
    };
    match pixel_format {
        0 => average(&[0, 1, 2, 3]),
        2 => {
            if k == 0 {
                average(&[0, 1])
            } else {
                average(&[2, 3])
            }
        }
        _ => luma[k],
    }
}

/// The four luma vectors of a four-vector macroblock whose blocks are `blocks`: a coded block
/// reads its own with `read`, an uncoded one keeps `(0, 0)`. Returns them and the last coded one.
#[allow(
    clippy::type_complexity,
    reason = "the four vectors and the last coded one, as the caller unpacks them"
)]
fn read_four(
    blocks: &[u32; 4],
    bcoded: &[bool],
    mut read: impl FnMut() -> Result<(i32, i32), VideoError>,
) -> Result<([(i32, i32); 4], (i32, i32)), VideoError> {
    let mut luma = [(0, 0); 4];
    let mut last_coded = (0, 0);
    for (vector, &bi) in luma.iter_mut().zip(blocks) {
        if bcoded[bi as usize] {
            *vector = read()?;
            last_coded = *vector;
        }
    }
    Ok((luma, last_coded))
}
