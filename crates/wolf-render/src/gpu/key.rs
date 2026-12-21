//! [`TextureKey`]: what the GPU atlases know a texture by, so a texture is uploaded to VRAM once
//! and reused by every later frame that draws it.

use std::collections::HashMap;

use crate::texture::Texture;

/// The identity of a texture's pixels. Two textures with the same key must hold the same pixels:
/// the atlas uploads a key once and then only reuses it. The one exception is the key of a
/// [`TextureStream`](crate::TextureStream), whose pixels are told apart by the revision a
/// [`DrawList`](super::DrawList) records with it: the atlas uploads over the same place when the
/// revision changes.
///
/// A host that knows its assets builds stable keys ([`Self::stable`]: a file or picture
/// number and the generation it was loaded or redrawn at). [`Self::of_texture`] and
/// [`Self::of_mask`] key by content instead, for drawings with no identity of their own (the
/// tests, a frame drawn on the CPU); they read every pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureKey(pub u64);

/// The namespace bit of content keys, so they never equal a [`TextureKey::stable`] key.
const CONTENT: u64 = 1 << 63;

/// The [`TextureKey::stable`] namespace of texture streams; hosts use others.
const STREAM_NAMESPACE: u8 = 0x7F;

impl TextureKey {
    /// The key of asset `id` of `namespace` (a host-chosen kind: tilesets, pictures, ...) at
    /// `generation`, which must change whenever the asset's pixels do.
    #[must_use]
    pub const fn stable(namespace: u8, id: u32, generation: u32) -> Self {
        let namespace = (namespace as u64 & 0x7F) << 56;
        let id = (id as u64 & 0x00FF_FFFF) << 32;
        Self(namespace | id | generation as u64)
    }

    /// The key every frame of texture stream `stream` shares.
    pub(crate) const fn of_stream(stream: u32) -> Self {
        Self::stable(STREAM_NAMESPACE, stream, 0)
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

    /// The key of the `(x, y, width, height)` part of the texture `key` names, for a texture too
    /// large for the device that only that part of is uploaded.
    #[cfg(feature = "gpu")]
    pub(crate) fn of_crop(key: Self, (x, y, width, height): (u32, u32, u32, u32)) -> Self {
        let mut hash = Fnv::new();
        hash.write_u64(2);
        hash.write_u64(key.0);
        hash.write_u64(u64::from(x) << 32 | u64::from(y));
        hash.write_u64(u64::from(width) << 32 | u64::from(height));
        Self(hash.0 | CONTENT)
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

/// How many pixels [`KeyCache`] reads to confirm that a texture it keyed before still holds the
/// same pixels. A texture of at most this many pixels is read whole every frame.
const CHECK_SAMPLES: usize = 4096;

/// How many frames a texture no frame drew stays in a [`KeyCache`].
const KEY_CACHE_FRAMES: u64 = 600;

/// The content keys of a host's long-lived textures (tilesets, character sheets, pictures),
/// computed once: [`TextureKey::of_texture`] reads every pixel, too much to repeat each frame
/// for a tileset. A texture is found again by its address and its pixel buffer's, and
/// confirmed by its size and a sample of its pixels (every pixel of a small texture), so a
/// texture dropped and another allocated in its place is keyed anew.
#[derive(Debug, Default)]
pub struct KeyCache {
    entries: HashMap<usize, CachedKey>,
    frame: u64,
}

#[derive(Debug, Clone, Copy)]
struct CachedKey {
    pixels: usize,
    size: (u32, u32),
    sample: u64,
    key: TextureKey,
    used: u64,
}

impl KeyCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The content key of `texture`.
    pub fn key(&mut self, texture: &Texture) -> TextureKey {
        // A frame of a stream keeps the stream's key: its pixels are not read.
        if let Some((stream, _)) = texture.stream_frame() {
            return TextureKey::of_stream(stream);
        }
        let address = std::ptr::from_ref(texture) as usize;
        let pixels = texture.pixels.as_ptr() as usize;
        let size = (texture.width, texture.height);
        let sample = sample(texture);
        let frame = self.frame;
        if let Some(cached) = self.entries.get_mut(&address)
            && cached.pixels == pixels
            && cached.size == size
            && cached.sample == sample
        {
            cached.used = frame;
            return cached.key;
        }
        let key = TextureKey::of_texture(texture);
        self.entries.insert(
            address,
            CachedKey {
                pixels,
                size,
                sample,
                key,
                used: frame,
            },
        );
        key
    }

    /// Ends a frame: the textures no frame keyed for a while are forgotten.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.entries
            .retain(|_, cached| frame.saturating_sub(cached.used) < KEY_CACHE_FRAMES);
    }

    /// Textures keyed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no texture is keyed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A hash of `texture`'s size and of [`CHECK_SAMPLES`] of its pixels spread over it (all of them
/// for a small texture).
fn sample(texture: &Texture) -> u64 {
    let pixels = &texture.pixels;
    let mut hash = Fnv::new();
    hash.write_u64(u64::from(texture.width) << 32 | u64::from(texture.height));
    let word = |color: &crate::color::Color| u64::from(color.to_u32_rgba());
    if pixels.len() <= CHECK_SAMPLES {
        for pair in pixels.chunks(2) {
            let high = pair.get(1).map_or(0, word);
            hash.write_u64(word(&pair[0]) | high << 32);
        }
    } else {
        // A stride coprime with most image widths, so the samples do not line up in columns.
        let stride = pixels.len() / CHECK_SAMPLES;
        for index in (0..CHECK_SAMPLES).map(|i| i * stride + (i % 7)) {
            if let Some(color) = pixels.get(index) {
                hash.write_u64(word(color));
            }
        }
        hash.write_u64(pixels.last().map_or(0, word));
    }
    hash.0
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
    fn frames_of_a_stream_share_a_key_the_revision_tells_apart() {
        let mut stream = crate::TextureStream::new();
        let mut other = crate::TextureStream::new();
        let mut cache = KeyCache::new();
        let frame = |shade: u8| {
            let pixels = vec![Color::rgb(shade, 0, 0); 4];
            Texture::from_rgba(2, 2, pixels).unwrap()
        };
        let (mut first, mut second, mut third) = (frame(1), frame(2), frame(1));
        stream.stamp(&mut first);
        stream.stamp(&mut second);
        other.stamp(&mut third);
        let key = cache.key(&first);
        assert_eq!(cache.key(&second), key);
        assert_ne!(cache.key(&third), key);
        assert!(cache.is_empty(), "no pixels were hashed");

        let revision = |texture: &Texture| {
            let mut list = super::super::DrawList::new(Color::BLACK);
            let texref = list.texture(key, texture);
            list.texture_entry(texref).unwrap().revision
        };
        assert!(revision(&second) > revision(&first));
        assert_eq!(revision(&frame(1)), 0);
    }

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

    #[test]
    fn the_key_cache_keys_by_content_and_notices_a_changed_texture() {
        let mut cache = KeyCache::new();
        let mut texture =
            Texture::from_rgba(2, 1, vec![Color::rgb(1, 2, 3), Color::WHITE]).unwrap();
        let first = cache.key(&texture);
        assert_eq!(first, TextureKey::of_texture(&texture));
        assert_eq!(cache.key(&texture), first);
        texture.pixels[1] = Color::BLACK;
        let changed = cache.key(&texture);
        assert_ne!(changed, first);
        assert_eq!(changed, TextureKey::of_texture(&texture));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn the_key_cache_samples_large_textures_and_forgets_idle_ones() {
        let mut cache = KeyCache::new();
        let big = Texture::from_rgba(128, 64, vec![Color::rgb(9, 9, 9); 128 * 64]).unwrap();
        assert_eq!(cache.key(&big), TextureKey::of_texture(&big));
        for _ in 0..KEY_CACHE_FRAMES {
            cache.end_frame();
        }
        assert!(cache.is_empty());
    }
}
