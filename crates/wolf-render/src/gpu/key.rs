//! [`TextureKey`]: what the GPU atlases know a texture by, so a texture is uploaded to VRAM once
//! and reused by every later frame that draws it.

use crate::texture::Texture;

/// The identity of a texture's pixels. Two textures with the same key must hold the same pixels:
/// the atlas uploads a key once and then only reuses it.
///
/// A host that knows its assets builds stable keys ([`Self::stable`]: a file or picture
/// number and the generation it was loaded or redrawn at). [`Self::of_texture`] and
/// [`Self::of_mask`] key by content instead, for drawings with no identity of their own (the
/// tests, a frame drawn on the CPU); they read every pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureKey(pub u64);

/// The namespace bit of content keys, so they never equal a [`TextureKey::stable`] key.
const CONTENT: u64 = 1 << 63;

impl TextureKey {
    /// The key of asset `id` of `namespace` (a host-chosen kind: tilesets, pictures, ...) at
    /// `generation`, which must change whenever the asset's pixels do.
    #[must_use]
    pub const fn stable(namespace: u8, id: u32, generation: u32) -> Self {
        let namespace = (namespace as u64 & 0x7F) << 56;
        let id = (id as u64 & 0x00FF_FFFF) << 32;
        Self(namespace | id | generation as u64)
    }

    /// The key of `texture`'s size and pixels.
    #[must_use]
    pub fn of_texture(texture: &Texture) -> Self {
        Self::content(
            0,
            (texture.width, texture.height),
            bytemuck::cast_slice(&texture.pixels),
        )
    }

    /// The key of a single-channel mask of `size` (`width * height` bytes, row by row).
    #[must_use]
    pub fn of_mask(size: (u32, u32), bytes: &[u8]) -> Self {
        Self::content(1, size, bytes)
    }

    fn content(kind: u64, (width, height): (u32, u32), bytes: &[u8]) -> Self {
        let mut hash = Fnv::new();
        hash.write_u64(kind);
        hash.write_u64(u64::from(width) << 32 | u64::from(height));
        let (words, rest) = bytes.as_chunks::<8>();
        for &word in words {
            hash.write_u64(u64::from_le_bytes(word));
        }
        let mut tail = [0; 8];
        tail[..rest.len()].copy_from_slice(rest);
        hash.write_u64(u64::from_le_bytes(tail));
        Self(hash.0 | CONTENT)
    }
}

/// FNV-1a over 64-bit words: plenty to tell a frame's textures apart, and dependency-free.
struct Fnv(u64);

impl Fnv {
    const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write_u64(&mut self, word: u64) {
        self.0 ^= word;
        self.0 = self.0.wrapping_mul(0x0000_0100_0000_01B3);
        // Folds the high bits back in, so words differing only above bit 32 still spread.
        self.0 ^= self.0 >> 29;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;

    #[test]
    fn content_keys_follow_size_and_pixels() {
        let a = Texture::from_rgba(2, 1, vec![Color::rgb(1, 2, 3), Color::WHITE]).unwrap();
        let same = Texture::from_rgba(2, 1, vec![Color::rgb(1, 2, 3), Color::WHITE]).unwrap();
        let other = Texture::from_rgba(2, 1, vec![Color::rgb(1, 2, 4), Color::WHITE]).unwrap();
        let reshaped = Texture::from_rgba(1, 2, vec![Color::rgb(1, 2, 3), Color::WHITE]).unwrap();
        assert_eq!(TextureKey::of_texture(&a), TextureKey::of_texture(&same));
        assert_ne!(TextureKey::of_texture(&a), TextureKey::of_texture(&other));
        assert_ne!(
            TextureKey::of_texture(&a),
            TextureKey::of_texture(&reshaped)
        );
    }

    #[test]
    fn masks_and_textures_and_stable_keys_never_collide_by_construction() {
        let bytes = [7u8; 8];
        let texture = Texture::from_rgba(2, 1, vec![Color::rgba(7, 7, 7, 7); 2]).unwrap();
        assert_ne!(
            TextureKey::of_mask((2, 1), &bytes),
            TextureKey::of_texture(&texture)
        );
        assert_eq!(TextureKey::of_mask((2, 1), &bytes).0 & CONTENT, CONTENT);
        assert_eq!(TextureKey::stable(0x7F, u32::MAX, u32::MAX).0 & CONTENT, 0);
        assert_ne!(TextureKey::stable(1, 2, 3), TextureKey::stable(1, 2, 4));
        assert_ne!(TextureKey::stable(1, 2, 3), TextureKey::stable(2, 2, 3));
    }
}
