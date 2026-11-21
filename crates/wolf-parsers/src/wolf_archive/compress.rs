//! The archive decompressors: the MSB / LSB bit readers, the Huffman tree and table, and
//! the LZ decoder.

use super::*;

/// Reads bits most-significant first (the Huffman stream header).
pub(super) struct MsbBitReader<'a> {
    pub(super) data: &'a [u8],
    pub(super) byte_idx: usize,
    pub(super) bit_idx: u8,
}

impl<'a> MsbBitReader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_idx: 0,
            bit_idx: 0,
        }
    }

    pub(super) fn read_bits(&mut self, n: u8) -> Result<u64, WolfArchiveError> {
        let mut res = 0u64;
        for _ in 0..n {
            let byte = *self
                .data
                .get(self.byte_idx)
                .ok_or(WolfArchiveError::InvalidHuffmanStream("header truncated"))?;
            // Bit `bit_idx` counted from the most significant end: rotating
            // it to the top and shifting it down.
            let bit = byte.rotate_left(u32::from(self.bit_idx)) >> 7;
            res = (res << 1) | u64::from(bit);
            self.bit_idx = self.bit_idx.wrapping_add(1) & 7;
            if self.bit_idx == 0 {
                self.byte_idx = self.byte_idx.saturating_add(1);
            }
        }
        Ok(res)
    }

    /// Reads an `n`-bit field into the integer type `T`; a value too wide
    /// for it is an error.
    pub(super) fn read_field<T: TryFrom<u64>>(&mut self, n: u8) -> Result<T, WolfArchiveError> {
        T::try_from(self.read_bits(n)?)
            .map_err(|_| WolfArchiveError::InvalidHuffmanStream("field too wide"))
    }

    pub(super) fn bytes_consumed(&self) -> usize {
        self.byte_idx.saturating_add(usize::from(self.bit_idx != 0))
    }
}

/// Reads bits least-significant first (the Huffman payload).
pub(super) struct LsbBitReader<'a> {
    pub(super) data: &'a [u8],
    pub(super) byte_idx: usize,
    pub(super) bit_idx: u8,
}

impl<'a> LsbBitReader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_idx: 0,
            bit_idx: 0,
        }
    }

    pub(super) fn read_bit(&mut self) -> Result<bool, WolfArchiveError> {
        let byte = *self
            .data
            .get(self.byte_idx)
            .ok_or(WolfArchiveError::InvalidHuffmanStream("payload truncated"))?;
        let bit = byte.rotate_right(u32::from(self.bit_idx)) & 1 != 0;
        self.bit_idx = self.bit_idx.wrapping_add(1) & 7;
        if self.bit_idx == 0 {
            self.byte_idx = self.byte_idx.saturating_add(1);
        }
        Ok(bit)
    }

    /// The next [`HUFFMAN_TABLE_BITS`] bits, the first read in bit 0, without reading them;
    /// `None` when fewer than two bytes are left (the caller reads bit by bit there).
    pub(super) fn peek_table_bits(&self) -> Option<u16> {
        let low = *self.data.get(self.byte_idx)?;
        let high = *self.data.get(self.byte_idx.checked_add(1)?)?;
        let window = u16::from_le_bytes([low, high]);
        Some(window.checked_shr(u32::from(self.bit_idx))? & HUFFMAN_TABLE_MASK)
    }

    /// Moves past `count` bits (at most [`HUFFMAN_TABLE_BITS`], all of them there).
    pub(super) fn skip(&mut self, count: u8) {
        let bits = self.bit_idx.saturating_add(count);
        self.byte_idx = self.byte_idx.saturating_add(usize::from(bits >> 3));
        self.bit_idx = bits & 7;
    }
}

pub(super) const HUFFMAN_LEAVES: usize = 256;

pub(super) const HUFFMAN_NODES: usize = 511;

pub(super) const HUFFMAN_ROOT: usize = HUFFMAN_NODES - 1;

/// The 511-node tree, one array per field (5,110 bytes): a weight sums at most 256 weights
/// below 2^16 (under 2^25), and a node index is below 511.
pub(super) struct HuffmanTree {
    pub(super) weight: [u32; HUFFMAN_NODES],
    /// [`NO_PARENT`] until the node is merged.
    pub(super) parent: [u16; HUFFMAN_NODES],
    /// The children of a merged node (0 takes the first); `[0, 0]` for a leaf.
    pub(super) child: [[u16; 2]; HUFFMAN_NODES],
}

/// A node not merged yet.
pub(super) const NO_PARENT: u16 = u16::MAX;

/// Payload bits the first-level decode table reads at once.
pub(super) const HUFFMAN_TABLE_BITS: u8 = 9;

pub(super) const HUFFMAN_TABLE_MASK: u16 = (1 << HUFFMAN_TABLE_BITS) - 1;

pub(super) const HUFFMAN_TABLE_LEN: usize = 1 << HUFFMAN_TABLE_BITS;

/// Builds the 511-node tree. Ties go to the lower node index.
pub(super) fn build_huffman_tree(weights: &[u16; HUFFMAN_LEAVES]) -> HuffmanTree {
    let mut tree = HuffmanTree {
        weight: [0; HUFFMAN_NODES],
        parent: [NO_PARENT; HUFFMAN_NODES],
        child: [[0, 0]; HUFFMAN_NODES],
    };
    for (node, &weight) in tree.weight.iter_mut().zip(weights) {
        *node = u32::from(weight);
    }
    for (node_num, id) in (HUFFMAN_LEAVES..HUFFMAN_NODES).zip(256_u16..) {
        // The two lightest nodes still without a parent, as (index, weight).
        let mut min1: Option<(u16, u32)> = None;
        let mut min2: Option<(u16, u32)> = None;
        let free = tree
            .weight
            .iter()
            .zip(&tree.parent)
            .zip(0_u16..)
            .take(node_num)
            .filter(|&((_, &parent), _)| parent == NO_PARENT);
        for ((&weight, _), idx) in free {
            if min1.is_none_or(|(_, w)| w > weight) {
                min2 = min1;
                min1 = Some((idx, weight));
            } else if min2.is_none_or(|(_, w)| w > weight) {
                min2 = Some((idx, weight));
            }
        }
        // 256 leaves give 255 merges, each with at least two free nodes.
        let (Some((a, weight_a)), Some((b, weight_b))) = (min1, min2) else {
            break;
        };
        if let (Some(weight), Some(child)) =
            (tree.weight.get_mut(node_num), tree.child.get_mut(node_num))
        {
            // At most 256 weights below 2^16 sum to far less than 2^32.
            *weight = weight_a.saturating_add(weight_b);
            *child = [a, b];
        }
        for child in [a, b] {
            if let Some(parent) = tree.parent.get_mut(usize::from(child)) {
                *parent = id;
            }
        }
    }
    tree
}

/// What the first [`HUFFMAN_TABLE_BITS`] payload bits of a symbol lead to.
#[derive(Clone, Copy)]
pub(super) struct TableEntry {
    /// The leaf (the byte) reached, or the inner node the walk goes on from.
    pub(super) node: u16,
    /// The bits the walk took to get there.
    pub(super) bits: u8,
}

/// The tree walk of every [`HUFFMAN_TABLE_BITS`]-bit pattern (the first bit read in bit 0):
/// the leaf it ends on and the bits that took, or the node it stands on after all of them.
pub(super) fn huffman_table(
    tree: &HuffmanTree,
) -> Result<[TableEntry; HUFFMAN_TABLE_LEN], WolfArchiveError> {
    let mut table = [TableEntry { node: 0, bits: 0 }; HUFFMAN_TABLE_LEN];
    for (entry, pattern) in table.iter_mut().zip(0_u16..) {
        let mut node = u16::try_from(HUFFMAN_ROOT).unwrap_or(u16::MAX);
        let mut bits = 0;
        while bits < HUFFMAN_TABLE_BITS && usize::from(node) >= HUFFMAN_LEAVES {
            let [zero, one] = *tree.child.get(usize::from(node)).ok_or(HUFFMAN_TREE)?;
            let bit = pattern.checked_shr(u32::from(bits)).unwrap_or(0) & 1;
            node = if bit == 1 { one } else { zero };
            bits = bits.saturating_add(1);
        }
        *entry = TableEntry { node, bits };
    }
    Ok(table)
}

/// A tree walk that left the table.
pub(super) const HUFFMAN_TREE: WolfArchiveError =
    WolfArchiveError::InvalidHuffmanStream("tree walk left the table");

/// Decodes one Huffman stream (MSB header with sizes and weights, then an
/// LSB-first payload).
pub(super) fn huffman_decode(src: &[u8]) -> Result<Vec<u8>, WolfArchiveError> {
    let mut reader = MsbBitReader::new(src);
    // A 6-bit field plus one: 1 to 64 bits.
    let orig_bits = reader.read_field::<u8>(6)?.saturating_add(1);
    let orig_size = reader.read_bits(orig_bits)?;
    let press_bits = reader.read_field::<u8>(6)?.saturating_add(1);
    let _press_size = reader.read_bits(press_bits)?;

    let mut weights = [0u16; HUFFMAN_LEAVES];
    let mut previous = 0u16;
    for (i, weight) in weights.iter_mut().enumerate() {
        // A 3-bit field plus one, doubled: 2 to 16 bits.
        let bit_num = reader
            .read_field::<u8>(3)?
            .saturating_add(1)
            .saturating_mul(2);
        let minus = reader.read_bits(1)? == 1;
        let delta: u16 = reader.read_field(bit_num)?;
        *weight = match (i, minus) {
            (0, _) => delta,
            (_, true) => previous.wrapping_sub(delta),
            (_, false) => previous.wrapping_add(delta),
        };
        previous = *weight;
    }

    let payload = src
        .get(reader.bytes_consumed()..)
        .ok_or(WolfArchiveError::InvalidHuffmanStream("header truncated"))?;
    // Every symbol costs at least one bit, so this bounds the allocation.
    let orig_size = usize::try_from(orig_size)
        .ok()
        .filter(|&n| n / 8 <= payload.len())
        .ok_or(WolfArchiveError::InvalidHuffmanStream(
            "declared size exceeds the payload",
        ))?;

    let tree = build_huffman_tree(&weights);
    let table = huffman_table(&tree)?;
    let mut bits = LsbBitReader::new(payload);
    let mut out = Vec::new();
    reserve(&mut out, orig_size, "Huffman output")?;
    for _ in 0..orig_size {
        out.push(decode_symbol(&tree, &table, &mut bits)?);
    }
    Ok(out)
}

/// Walks the tree from the root to a leaf, one payload bit per step (0 takes
/// the first child, 1 the second); the leaf is the decoded byte. The first
/// [`HUFFMAN_TABLE_BITS`] steps are looked up at once in `table` while the payload has two
/// bytes left; the walk, and where a short payload fails, are the bit-by-bit walk's.
pub(super) fn decode_symbol(
    tree: &HuffmanTree,
    table: &[TableEntry; HUFFMAN_TABLE_LEN],
    bits: &mut LsbBitReader,
) -> Result<u8, WolfArchiveError> {
    let mut node = match bits.peek_table_bits() {
        Some(pattern) => {
            let entry = table.get(usize::from(pattern)).ok_or(HUFFMAN_TREE)?;
            bits.skip(entry.bits);
            usize::from(entry.node)
        }
        None => HUFFMAN_ROOT,
    };
    while node >= HUFFMAN_LEAVES {
        let [zero, one] = *tree.child.get(node).ok_or(HUFFMAN_TREE)?;
        node = usize::from(if bits.read_bit()? { one } else { zero });
    }
    u8::try_from(node).map_err(|_| HUFFMAN_TREE)
}

/// Makes room for `additional` bytes in `out`; memory that is not there is
/// an error, not an abort.
pub(super) fn reserve(
    out: &mut Vec<u8>,
    additional: usize,
    what: &'static str,
) -> Result<(), WolfArchiveError> {
    out.try_reserve_exact(additional)
        .map_err(|_| WolfArchiveError::OutOfRange(what))
}

/// A read position in an LZSS stream; every read past the end is an error.
pub(super) struct LzCursor<'a> {
    pub(super) src: &'a [u8],
    pub(super) at: usize,
}

impl LzCursor<'_> {
    pub(super) fn byte(&mut self) -> Result<u8, WolfArchiveError> {
        let byte = *self
            .src
            .get(self.at)
            .ok_or(WolfArchiveError::InvalidLzStream("truncated"))?;
        self.at = self.at.saturating_add(1);
        Ok(byte)
    }
}

/// Decodes a 9-byte-header LZSS stream (`dest_size`, `src_size`, key byte).
pub(super) fn lz_decode(src: &[u8]) -> Result<Vec<u8>, WolfArchiveError> {
    const HEADER: WolfArchiveError = WolfArchiveError::InvalidLzStream("header truncated");
    let header = src.get(..LZ_HEADER_LEN).ok_or(HEADER)?;
    let dest_size = to_usize(u64::from(read_u32(header, 0).ok_or(HEADER)?), "LZ size")?;
    let src_size = to_usize(u64::from(read_u32(header, 4).ok_or(HEADER)?), "LZ size")?;
    let keycode = *header.get(8).ok_or(HEADER)?;
    let end = src_size.min(src.len());

    // A reference expands by at most ~8 KiB for 3 input bytes.
    let mut out = Vec::new();
    reserve(
        &mut out,
        dest_size.min(end.saturating_mul(4096)),
        "LZ output",
    )?;
    let mut input = LzCursor {
        src,
        at: LZ_HEADER_LEN,
    };
    while input.at < end {
        let byte = input.byte()?;
        if byte != keycode {
            out.push(byte);
            continue;
        }
        let mut code = input.byte()?;
        if code == keycode {
            out.push(keycode);
            continue;
        }
        if code > keycode {
            // `code` is above `keycode`, so it is at least 1.
            code = code.saturating_sub(1);
        }

        let mut length = usize::from(code >> 3);
        if code & 0x04 != 0 {
            length |= usize::from(input.byte()?) << 5;
        }
        let length = length.saturating_add(LZ_MIN_COMPRESS);

        let index_len = match code & 0x03 {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return Err(WolfArchiveError::InvalidLzStream("bad offset width")),
        };
        // The distance is 1 to 3 little-endian bytes, plus one.
        let mut distance_bytes = [0u8; 4];
        for slot in distance_bytes.iter_mut().take(index_len) {
            *slot = input.byte()?;
        }
        let distance = to_usize(u64::from(u32::from_le_bytes(distance_bytes)), "LZ distance")?
            .saturating_add(1);

        let from = out
            .len()
            .checked_sub(distance)
            .ok_or(WolfArchiveError::InvalidBackreference)?;
        if out.len().saturating_add(length) > dest_size {
            return Err(WolfArchiveError::InvalidLzStream(
                "output exceeds dest size",
            ));
        }
        // The copy may overlap what it writes: each byte is read once it
        // exists, `distance` bytes behind the end. It goes in runs of at most
        // `distance` bytes, each already written when its run starts.
        let mut at = from;
        let mut left = length;
        while left > 0 {
            let run = left.min(distance);
            let to = at.saturating_add(run);
            if to > out.len() {
                return Err(WolfArchiveError::InvalidBackreference);
            }
            out.extend_from_within(at..to);
            at = to;
            left = left.saturating_sub(run);
        }
    }
    if out.len() != dest_size {
        return Err(WolfArchiveError::InvalidLzStream("output size mismatch"));
    }
    Ok(out)
}
