// crates/wolf-host/src/video/huffman.rs
//! The token Huffman trees of the setup header.

use super::VideoError;
use super::bits::BitReader;

/// The deepest code a tree may hold.
const MAX_DEPTH: u32 = 32;
/// The most leaves a tree may hold (one per token).
const MAX_LEAVES: usize = 32;

/// One node of a tree: a token or the indices of the `0` and `1` children.
#[derive(Debug, Clone, Copy)]
enum Node {
    Leaf(u8),
    Branch(u32, u32),
}

/// A binary prefix tree read bit by bit from the root.
#[derive(Debug, Clone)]
pub(super) struct HuffTree {
    nodes: Vec<Node>,
}

impl HuffTree {
    /// Reads one tree of the setup header: a set bit is a leaf followed by a
    /// 5-bit token, a clear bit a branch followed by its `0` then `1` subtree.
    pub(super) fn read(reader: &mut BitReader<'_>) -> Result<Self, VideoError> {
        let mut tree = Self { nodes: Vec::new() };
        let mut leaves = 0usize;
        tree.read_node(reader, 0, &mut leaves)?;
        Ok(tree)
    }

    fn read_node(
        &mut self,
        reader: &mut BitReader<'_>,
        depth: u32,
        leaves: &mut usize,
    ) -> Result<u32, VideoError> {
        if depth > MAX_DEPTH {
            return Err(VideoError::Malformed("Huffman depth"));
        }
        let index = u32::try_from(self.nodes.len()).map_err(|_| VideoError::Malformed("tree"))?;
        if reader.flag()? {
            *leaves += 1;
            if *leaves > MAX_LEAVES {
                return Err(VideoError::Malformed("Huffman leaves"));
            }
            let token =
                u8::try_from(reader.bits(5)?).map_err(|_| VideoError::Malformed("token"))?;
            self.nodes.push(Node::Leaf(token));
        } else {
            self.nodes.push(Node::Branch(0, 0));
            let zero = self.read_node(reader, depth + 1, leaves)?;
            let one = self.read_node(reader, depth + 1, leaves)?;
            self.nodes[index as usize] = Node::Branch(zero, one);
        }
        Ok(index)
    }

    /// Reads one token from `reader`.
    pub(super) fn decode(&self, reader: &mut BitReader<'_>) -> Result<u8, VideoError> {
        let mut at = 0usize;
        loop {
            match self.nodes.get(at).ok_or(VideoError::Malformed("tree"))? {
                Node::Leaf(token) => return Ok(*token),
                Node::Branch(zero, one) => {
                    at = if reader.flag()? { *one } else { *zero } as usize;
                }
            }
        }
    }
}
