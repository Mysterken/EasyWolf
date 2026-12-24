//! The archive's Huffman and LZSS decoders against straightforward references: the tree build
//! as it was written first (`u64` weights, `usize` links), the bit-by-bit tree walk, and the
//! byte-by-byte LZ copy. Synthetic streams only; no game data.

use super::*;

/// A small xorshift, reproducible.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// The first tree build: `(child, parent)` per node.
fn reference_tree(weights: &[u16; HUFFMAN_LEAVES]) -> Vec<([usize; 2], Option<usize>)> {
    let mut weight: Vec<u64> = vec![0; HUFFMAN_NODES];
    let mut parent: Vec<Option<usize>> = vec![None; HUFFMAN_NODES];
    let mut child = vec![[0usize; 2]; HUFFMAN_NODES];
    for (w, &leaf) in weight.iter_mut().zip(weights) {
        *w = u64::from(leaf);
    }
    for node_num in HUFFMAN_LEAVES..HUFFMAN_NODES {
        let mut min1: Option<(usize, u64)> = None;
        let mut min2: Option<(usize, u64)> = None;
        for idx in (0..node_num).filter(|&i| parent[i].is_none()) {
            let w = weight[idx];
            if min1.is_none_or(|(_, m)| m > w) {
                min2 = min1;
                min1 = Some((idx, w));
            } else if min2.is_none_or(|(_, m)| m > w) {
                min2 = Some((idx, w));
            }
        }
        let (Some((a, wa)), Some((b, wb))) = (min1, min2) else {
            break;
        };
        weight[node_num] = wa + wb;
        child[node_num] = [a, b];
        parent[a] = Some(node_num);
        parent[b] = Some(node_num);
    }
    child.into_iter().zip(parent).collect()
}

/// Weight tables of several shapes: flat, random, steep (deep codes), sparse with zeros.
fn weight_tables() -> Vec<[u16; HUFFMAN_LEAVES]> {
    let mut rng = Rng(0x1234_5678);
    let mut tables = vec![[1; HUFFMAN_LEAVES], [0; HUFFMAN_LEAVES]];
    let mut random = [0; HUFFMAN_LEAVES];
    for w in &mut random {
        *w = (rng.next() % 1000) as u16;
    }
    tables.push(random);
    let mut steep = [1; HUFFMAN_LEAVES];
    for (i, w) in steep.iter_mut().enumerate().take(24) {
        *w = 1 << (i % 16);
    }
    steep[200] = u16::MAX;
    tables.push(steep);
    let mut sparse = [0; HUFFMAN_LEAVES];
    for i in (0..HUFFMAN_LEAVES).step_by(7) {
        sparse[i] = (rng.next() % 50) as u16 + 1;
    }
    tables.push(sparse);
    tables
}

#[test]
#[cfg_attr(
    miri,
    ignore = "minutes under Miri; safe-code differential test, fuzzed by fuzz-parsers"
)]
fn the_compact_tree_is_the_first_build_node_for_node() {
    for weights in weight_tables() {
        let tree = build_huffman_tree(&weights);
        for (node, (child, parent)) in reference_tree(&weights).into_iter().enumerate() {
            let compact = tree.child[node].map(usize::from);
            assert_eq!(compact, child, "children of node {node}");
            let compact = (tree.parent[node] != NO_PARENT).then(|| usize::from(tree.parent[node]));
            assert_eq!(compact, parent, "parent of node {node}");
        }
    }
}

/// The code of each leaf: its bits from the root, as the payload holds them.
fn codes(tree: &HuffmanTree) -> Vec<Vec<bool>> {
    (0..HUFFMAN_LEAVES)
        .map(|leaf| {
            let mut bits = Vec::new();
            let mut node = leaf;
            while tree.parent[node] != NO_PARENT {
                let parent = usize::from(tree.parent[node]);
                bits.push(usize::from(tree.child[parent][1]) == node);
                node = parent;
            }
            bits.reverse();
            bits
        })
        .collect()
}

/// `bits` packed least significant first.
fn pack(bits: &[bool]) -> Vec<u8> {
    let mut bytes = vec![0u8; bits.len().div_ceil(8)];
    for (i, &bit) in bits.iter().enumerate() {
        if bit {
            bytes[i / 8] |= 1 << (i % 8);
        }
    }
    bytes
}

/// The bit-by-bit walk from the root.
fn walk(tree: &HuffmanTree, bits: &mut LsbBitReader) -> Result<u8, WolfArchiveError> {
    let mut node = HUFFMAN_ROOT;
    while node >= HUFFMAN_LEAVES {
        let [zero, one] = tree.child[node];
        node = usize::from(if bits.read_bit()? { one } else { zero });
    }
    Ok(u8::try_from(node).expect("a leaf"))
}

#[test]
#[cfg_attr(
    miri,
    ignore = "minutes under Miri; safe-code differential test, fuzzed by fuzz-parsers"
)]
fn the_table_decoder_reads_what_the_tree_walk_reads() {
    let mut rng = Rng(0x0BAD_F00D);
    for weights in weight_tables() {
        let tree = build_huffman_tree(&weights);
        let table = huffman_table(&tree).expect("table");
        let codes = codes(&tree);
        let longest = codes.iter().map(Vec::len).max().unwrap_or(0);
        // Symbols with codes of every length, deep ones included.
        let message: Vec<u8> = (0..3_000).map(|_| (rng.next() % 256) as u8).collect();
        let bits: Vec<bool> = message
            .iter()
            .flat_map(|&b| codes[usize::from(b)].clone())
            .collect();
        let payload = pack(&bits);
        let mut reader = LsbBitReader::new(&payload);
        let decoded: Vec<u8> = (0..message.len())
            .map(|_| decode_symbol(&tree, &table, &mut reader).expect("symbol"))
            .collect();
        assert_eq!(decoded, message, "longest code {longest}");
        // Cut short anywhere: the same symbols, then the same error, at the same place.
        for cut in [0, 1, 2, payload.len() / 2, payload.len() - 1] {
            let short = &payload[..cut];
            let (mut fast, mut slow) = (LsbBitReader::new(short), LsbBitReader::new(short));
            for _ in 0..message.len() {
                let a = decode_symbol(&tree, &table, &mut fast);
                let b = walk(&tree, &mut slow);
                assert_eq!(format!("{a:?}"), format!("{b:?}"), "cut {cut}");
                assert_eq!((fast.byte_idx, fast.bit_idx), (slow.byte_idx, slow.bit_idx));
                if a.is_err() {
                    break;
                }
            }
        }
    }
}

/// The LZ copy as it was first written: one byte at a time.
fn reference_lz(src: &[u8]) -> Result<Vec<u8>, String> {
    let dest = u32::from_le_bytes(src[0..4].try_into().unwrap()) as usize;
    let end = (u32::from_le_bytes(src[4..8].try_into().unwrap()) as usize).min(src.len());
    let key = src[8];
    let mut out = Vec::new();
    let mut at = LZ_HEADER_LEN;
    let mut byte = || {
        let b = *src.get(at).ok_or("truncated")?;
        at += 1;
        Ok::<u8, String>(b)
    };
    let mut position = LZ_HEADER_LEN;
    while position < end {
        let b = byte()?;
        position += 1;
        if b != key {
            out.push(b);
            continue;
        }
        let mut code = byte()?;
        position += 1;
        if code == key {
            out.push(key);
            continue;
        }
        if code > key {
            code -= 1;
        }
        let mut length = usize::from(code >> 3);
        if code & 4 != 0 {
            length |= usize::from(byte()?) << 5;
            position += 1;
        }
        let length = length + LZ_MIN_COMPRESS;
        let width = usize::from(code & 3) + 1;
        let mut distance = 0usize;
        for i in 0..width {
            distance |= usize::from(byte()?) << (8 * i);
            position += 1;
        }
        let distance = distance + 1;
        let from = out.len().checked_sub(distance).ok_or("backreference")?;
        if out.len() + length > dest {
            return Err("too long".into());
        }
        for i in from..from + length {
            out.push(out[i]);
        }
    }
    (out.len() == dest)
        .then_some(out)
        .ok_or_else(|| "size".into())
}

/// A stream of literals and back-references with distances shorter than, equal to and
/// longer than their lengths.
fn lz_stream(rng: &mut Rng) -> Vec<u8> {
    let key = 0x7F;
    let mut body = Vec::new();
    let mut produced = 0usize;
    for _ in 0..200 {
        if produced < 4 || rng.next().is_multiple_of(3) {
            let literal = (rng.next() % 256) as u8;
            if literal == key {
                body.extend([key, key]);
            } else {
                body.push(literal);
            }
            produced += 1;
            continue;
        }
        let length = LZ_MIN_COMPRESS + (rng.next() % 300) as usize;
        let distance = 1 + (rng.next() as usize % produced.min(600));
        let extra = length - LZ_MIN_COMPRESS;
        let wide = extra >= 32;
        let width: u8 = if distance - 1 < 256 { 0 } else { 1 };
        let mut code = ((extra & 31) as u8) << 3 | if wide { 4 } else { 0 } | width;
        if code >= key {
            code += 1;
        }
        body.extend([key, code]);
        if wide {
            body.push((extra >> 5) as u8);
        }
        body.extend(&((distance - 1) as u32).to_le_bytes()[..usize::from(width) + 1]);
        produced += length;
    }
    let mut stream = Vec::new();
    stream.extend(&(produced as u32).to_le_bytes());
    stream.extend(&((body.len() + LZ_HEADER_LEN) as u32).to_le_bytes());
    stream.push(key);
    stream.extend(body);
    stream
}

#[test]
#[cfg_attr(
    miri,
    ignore = "minutes under Miri; safe-code differential test, fuzzed by fuzz-parsers"
)]
fn the_lz_runs_copy_what_the_byte_copy_copies() {
    let mut rng = Rng(0xC0FF_EE11);
    for _ in 0..50 {
        let stream = lz_stream(&mut rng);
        let expected = reference_lz(&stream).expect("a valid stream");
        assert_eq!(lz_decode(&stream).expect("decodes"), expected);
    }
    // A distance of one repeats the last byte; a reference before the start is refused.
    let mut run = vec![];
    run.extend(&9u32.to_le_bytes());
    run.extend(&13u32.to_le_bytes());
    run.extend([0xFF, b'a', 0xFF, (4 << 3) as u8, 0]);
    assert_eq!(lz_decode(&run).expect("decodes"), b"aaaaaaaaa");
    let mut before = vec![];
    before.extend(&8u32.to_le_bytes());
    before.extend(&13u32.to_le_bytes());
    before.extend([0xFF, b'a', 0xFF, (4 << 3) as u8, 5]);
    assert!(matches!(
        lz_decode(&before),
        Err(WolfArchiveError::InvalidBackreference)
    ));
}

/// Appends the low `n` bits of `value`, most significant first.
fn push_msb(bits: &mut Vec<bool>, value: u64, n: u8) {
    bits.extend((0..n).rev().map(|i| value >> i & 1 == 1));
}

/// A whole Huffman stream for `message` under `weights`: the MSB header (sizes, then each
/// weight as a signed delta from the one before, in the narrowest even width that holds it)
/// padded to a byte, then the LSB-first payload.
fn huffman_stream(message: &[u8], weights: &[u16; HUFFMAN_LEAVES]) -> Vec<u8> {
    let mut header = Vec::new();
    push_msb(&mut header, 31, 6);
    push_msb(&mut header, message.len() as u64, 32);
    push_msb(&mut header, 15, 6);
    push_msb(&mut header, 0, 16);
    let mut previous = 0u16;
    for (i, &weight) in weights.iter().enumerate() {
        let (minus, delta) = if i > 0 && weight < previous {
            (true, previous - weight)
        } else if i > 0 {
            (false, weight - previous)
        } else {
            (false, weight)
        };
        let width = (16 - delta.leading_zeros() as u8).max(1).div_ceil(2) * 2;
        push_msb(&mut header, u64::from(width / 2 - 1), 3);
        header.push(minus);
        push_msb(&mut header, u64::from(delta), width);
        previous = weight;
    }
    let mut stream = vec![0u8; header.len().div_ceil(8)];
    for (i, &bit) in header.iter().enumerate() {
        if bit {
            stream[i / 8] |= 0x80 >> (i % 8);
        }
    }
    let codes = codes(&build_huffman_tree(weights));
    let bits: Vec<bool> = message
        .iter()
        .flat_map(|&b| codes[usize::from(b)].clone())
        .collect();
    stream.extend(pack(&bits));
    stream
}

#[test]
#[cfg_attr(
    miri,
    ignore = "over the ten-minute limit under Miri (it builds the code tree six times); safe code, \
              fuzzed by fuzz-parsers"
)]
fn a_huffman_stream_decodes_to_its_message() {
    let mut rng = Rng(0x5EED_1234);
    let mut weights = [0u16; HUFFMAN_LEAVES];
    for w in &mut weights {
        *w = (rng.next() % 3000) as u16 + 1;
    }
    let message: Vec<u8> = (0..500).map(|_| (rng.next() % 256) as u8).collect();
    let stream = huffman_stream(&message, &weights);
    assert_eq!(huffman_decode(&stream).expect("decodes"), message);
    // An empty message is a header alone.
    assert_eq!(huffman_decode(&huffman_stream(&[], &weights)).unwrap(), b"");
    // A header cut short, a size the payload cannot hold, a payload cut short.
    assert!(matches!(
        huffman_decode(&stream[..40]),
        Err(WolfArchiveError::InvalidHuffmanStream("header truncated"))
    ));
    let header_len = huffman_stream(&[], &weights).len();
    let mut oversized = stream[..header_len].to_vec();
    oversized[1] = 0xFF;
    assert!(matches!(
        huffman_decode(&oversized),
        Err(WolfArchiveError::InvalidHuffmanStream(
            "declared size exceeds the payload"
        ))
    ));
    assert!(huffman_decode(&stream[..stream.len() - 30]).is_err());
}

#[test]
fn the_msb_reader_refuses_a_field_too_wide_for_its_type() {
    let mut reader = MsbBitReader::new(&[0xFF, 0xFF]);
    assert!(matches!(
        reader.read_field::<u8>(9),
        Err(WolfArchiveError::InvalidHuffmanStream("field too wide"))
    ));
    assert_eq!(reader.bytes_consumed(), 2);
}
