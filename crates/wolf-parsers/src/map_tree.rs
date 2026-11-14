//! `Data/BasicData/MapTree.dat`: the editor's map hierarchy.
//!
//! Layout (little-endian):
//! `[0u8; 10]` prefix, `0x90` header byte, `count: u32`,
//! `count` x `{ parent_id: i32, map_id: u32 }`, `0xBC` footer byte.

use std::io::{Read, Seek};

use binrw::{BinRead, binread};

use crate::error::{ParserError, ParserResult};
use crate::protection::strip_notice;

/// Ten leading zero bytes of `MapTree.dat`.
pub const MAP_TREE_HEADER_MAGIC: [u8; 10] = [0u8; 10];
/// Header byte after the zero prefix (`0x90`).
pub const MAP_TREE_HEADER_BYTE: u8 = 0x90;
/// Footer byte of the file (`0xBC`).
pub const MAP_TREE_FOOTER_BYTE: u8 = 0xBC;

/// One entry of the editor's map hierarchy.
#[binread]
#[br(little)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTreeNode {
    /// Index of the parent node, or `-1` for a root node.
    pub parent_id: i32,
    /// ID of the map (the number in `Map<id>.mps`).
    pub map_id: u32,
}

/// Deserialized `MapTree.dat`: the editor's map hierarchy as a flat node list.
#[binread]
#[br(little)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTree {
    /// The ten zero bytes at the start of the file.
    #[br(assert(header_prefix == MAP_TREE_HEADER_MAGIC, "Invalid 10-byte null prefix"))]
    pub header_prefix: [u8; 10],

    /// Header byte (`0x90`).
    #[br(assert(header_byte == MAP_TREE_HEADER_BYTE, "Invalid map tree header byte"))]
    pub header_byte: u8,

    /// Number of nodes that follow.
    pub count: u32,

    /// The nodes, in file order; `parent_id` indexes this list.
    #[br(count = count)]
    pub nodes: Vec<MapTreeNode>,

    /// Footer byte (`0xBC`).
    #[br(assert(footer_byte == MAP_TREE_FOOTER_BYTE, "Invalid map tree footer byte"))]
    pub footer_byte: u8,
}

impl MapTree {
    /// Parses a map tree from `reader`, starting at its first byte.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the prefix or a marker byte is wrong or the data is truncated.
    pub fn from_reader<R: Read + Seek>(mut reader: R) -> ParserResult<Self> {
        let tree = Self::read_le(&mut reader)?;
        Ok(tree)
    }

    /// Parses a `MapTree.dat` image.
    ///
    /// # Errors
    ///
    /// Returns [`ParserError::Protected`] for a protected file, otherwise a [`ParserError`] when the
    /// prefix or a marker byte is wrong or the data is truncated.
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let bytes = strip_notice(bytes);
        // The free editor starts the file with zeros; anything else is the
        // protection's.
        if bytes.first().is_some_and(|&first| first != 0) {
            return Err(ParserError::Protected {
                file: "MapTree.dat",
            });
        }
        let mut cursor = std::io::Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_ROOT: [u8; 24] = [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0,    // prefix
        0x90, // header byte
        1, 0, 0, 0, // count
        0xFF, 0xFF, 0xFF, 0xFF, // parent_id = -1
        0, 0, 0, 0,    // map_id = 0
        0xBC, // footer byte
    ];

    #[test]
    fn rejects_bad_header_byte() {
        let mut bytes = ONE_ROOT;
        bytes[10] = 0x00;
        assert!(MapTree::from_bytes(&bytes).is_err());
    }

    #[test]
    fn rejects_bad_footer_byte() {
        let mut bytes = ONE_ROOT;
        bytes[23] = 0x00;
        assert!(MapTree::from_bytes(&bytes).is_err());
    }

    #[test]
    fn rejects_truncated_node_list() {
        let mut bytes = ONE_ROOT;
        bytes[11] = 2; // claims two nodes, only one present
        assert!(MapTree::from_bytes(&bytes).is_err());
    }
}
