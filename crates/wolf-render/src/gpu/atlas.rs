//! Where each texture lives in VRAM: the shelf-packed atlas pages (`etagere`) and the standalone
//! textures of large images, with the bookkeeping that uploads a [`TextureKey`] once and evicts
//! what no recent frame drew.
//!
//! This half is GPU-agnostic: it decides placements and reports what must be uploaded; the `gpu`
//! feature's device code owns the textures and performs the uploads. The same allocator serves the
//! `Rgba8Unorm` sprite/tile atlas and the single-channel `R8Unorm` glyph/mask atlas.

use std::collections::HashMap;

use etagere::{AllocId, AtlasAllocator, size2};

use super::key::TextureKey;

/// Sizes and limits of one atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasConfig {
    /// Edge of a square page, in pixels (an array layer of the page texture).
    pub page_size: u32,
    /// Most pages kept; a full atlas evicts what the current frame does not draw before giving up.
    pub max_pages: u32,
    /// An image at least this wide **and** this tall gets a standalone texture instead of page
    /// space (a full-screen CG or panorama), so replacing it never fragments the pages. Anything
    /// larger than a page on either axis is standalone too.
    pub standalone_min: (u32, u32),
    /// Most standalone textures kept.
    pub max_standalone: usize,
}

impl Default for AtlasConfig {
    fn default() -> Self {
        Self {
            page_size: 2048,
            max_pages: 8,
            standalone_min: (1024, 768),
            max_standalone: 32,
        }
    }
}

/// Where a texture's pixels are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// On page (array layer) `layer`, top-left at `(x, y)`.
    Page {
        /// The page.
        layer: u32,
        /// Left edge on the page.
        x: u32,
        /// Top edge on the page.
        y: u32,
    },
    /// Alone in standalone texture `slot`, at its top-left.
    Standalone {
        /// The standalone texture.
        slot: u32,
    },
}

/// The answer of [`ShelfAtlas::place`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    /// Where the texture is.
    pub placement: Placement,
    /// Whether its pixels must be uploaded now (first use, or placed again after an eviction).
    pub fresh: bool,
}

/// Why a texture got no place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtlasError {
    /// A texture without pixels.
    Empty,
    /// Every page (or standalone slot) is in use by the current frame.
    Full,
}

impl std::fmt::Display for AtlasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "the texture has no pixels",
            Self::Full => "the atlas is full of textures the frame draws",
        })
    }
}

impl std::error::Error for AtlasError {}

#[derive(Debug, Clone, Copy)]
struct Entry {
    placement: Placement,
    allocation: Option<AllocId>,
    last_used: u64,
}

/// The placement bookkeeping of one atlas.
pub struct ShelfAtlas {
    config: AtlasConfig,
    pages: Vec<AtlasAllocator>,
    entries: HashMap<TextureKey, Entry>,
    standalone: Vec<Option<TextureKey>>,
    frame: u64,
}

impl std::fmt::Debug for ShelfAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShelfAtlas")
            .field("config", &self.config)
            .field("pages", &self.pages.len())
            .field("entries", &self.entries.len())
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

impl ShelfAtlas {
    /// An empty atlas.
    #[must_use]
    pub fn new(config: AtlasConfig) -> Self {
        Self {
            config,
            pages: Vec::new(),
            entries: HashMap::new(),
            standalone: Vec::new(),
            frame: 0,
        }
    }

    /// The atlas's sizes and limits.
    #[must_use]
    pub const fn config(&self) -> AtlasConfig {
        self.config
    }

    /// Starts a frame: what the frames before drew becomes evictable.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Pages in use (array layers the page texture needs).
    #[must_use]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.pages.len()).unwrap_or(u32::MAX)
    }

    /// Standalone slots ever handed out (some may be free again).
    #[must_use]
    pub fn standalone_slots(&self) -> usize {
        self.standalone.len()
    }

    /// Textures resident.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no texture is resident.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Where `key`, of `size`, is, placing it (and asking for its upload) when it is not resident.
    /// Marks it drawn by the current frame, so it is not evicted before the next one.
    ///
    /// # Errors
    /// [`AtlasError::Empty`] for a texture without pixels, [`AtlasError::Full`] when the current
    /// frame's own textures leave no room.
    pub fn place(
        &mut self,
        key: TextureKey,
        (width, height): (u32, u32),
    ) -> Result<Placed, AtlasError> {
        if width == 0 || height == 0 {
            return Err(AtlasError::Empty);
        }
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = self.frame;
            return Ok(Placed {
                placement: entry.placement,
                fresh: false,
            });
        }
        let (placement, allocation) = if self.is_standalone((width, height)) {
            (self.place_standalone(key)?, None)
        } else {
            let (layer, id, x, y) = self.place_on_page((width, height))?;
            (Placement::Page { layer, x, y }, Some(id))
        };
        self.entries.insert(
            key,
            Entry {
                placement,
                allocation,
                last_used: self.frame,
            },
        );
        Ok(Placed {
            placement,
            fresh: true,
        })
    }

    /// Forgets `key` (its asset was unloaded or redrawn under a new key), freeing its space.
    pub fn remove(&mut self, key: TextureKey) {
        if let Some(entry) = self.entries.remove(&key) {
            self.free(entry);
        }
    }

    /// Forgets every texture the current frame did not draw, then the empty pages past the last
    /// page still holding one: memory pressure, or a VRAM budget exceeded. Returns how many
    /// textures went.
    pub fn evict_unused(&mut self) -> usize {
        let frame = self.frame;
        let stale: Vec<TextureKey> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.last_used < frame)
            .map(|(&key, _)| key)
            .collect();
        for &key in &stale {
            self.remove(key);
        }
        while self.pages.last().is_some_and(AtlasAllocator::is_empty) {
            self.pages.pop();
        }
        stale.len()
    }

    /// Whether standalone slot `slot` holds a texture.
    #[must_use]
    pub fn standalone_in_use(&self, slot: usize) -> bool {
        self.standalone.get(slot).is_some_and(Option::is_some)
    }

    fn is_standalone(&self, (width, height): (u32, u32)) -> bool {
        let (min_w, min_h) = self.config.standalone_min;
        let page = self.config.page_size;
        (width >= min_w && height >= min_h) || width > page || height > page
    }

    fn free(&mut self, entry: Entry) {
        match (entry.placement, entry.allocation) {
            (Placement::Page { layer, .. }, Some(id)) => {
                if let Some(page) = self.pages.get_mut(layer as usize) {
                    page.deallocate(id);
                }
            }
            (Placement::Standalone { slot }, _) => {
                if let Some(owner) = self.standalone.get_mut(slot as usize) {
                    *owner = None;
                }
            }
            (Placement::Page { .. }, None) => {}
        }
    }

    fn place_standalone(&mut self, key: TextureKey) -> Result<Placement, AtlasError> {
        let slot = match self.standalone.iter().position(Option::is_none) {
            Some(free) => free,
            None if self.standalone.len() < self.config.max_standalone => {
                self.standalone.push(None);
                self.standalone.len() - 1
            }
            None => self.evict_standalone()?,
        };
        self.standalone[slot] = Some(key);
        Ok(Placement::Standalone {
            slot: u32::try_from(slot).map_err(|_| AtlasError::Full)?,
        })
    }

    /// Frees the standalone slot drawn longest ago, if no texture of the current frame holds it.
    fn evict_standalone(&mut self) -> Result<usize, AtlasError> {
        let (slot, key) = self
            .standalone
            .iter()
            .enumerate()
            .filter_map(|(slot, key)| Some((slot, (*key)?)))
            .filter_map(|(slot, key)| Some((slot, key, self.entries.get(&key)?.last_used)))
            .filter(|&(_, _, used)| used < self.frame)
            .min_by_key(|&(_, _, used)| used)
            .map(|(slot, key, _)| (slot, key))
            .ok_or(AtlasError::Full)?;
        self.entries.remove(&key);
        self.standalone[slot] = None;
        Ok(slot)
    }

    fn place_on_page(&mut self, size: (u32, u32)) -> Result<(u32, AllocId, u32, u32), AtlasError> {
        if let Some(found) = self.allocate_on_pages(size) {
            return Ok(found);
        }
        // Full: evict what earlier frames drew, oldest first, until the texture fits.
        let mut stale: Vec<(u64, TextureKey)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.allocation.is_some() && entry.last_used < self.frame)
            .map(|(&key, entry)| (entry.last_used, key))
            .collect();
        stale.sort_unstable();
        for (_, key) in stale {
            self.remove(key);
            if let Some(found) = self.allocate_on_pages(size) {
                return Ok(found);
            }
        }
        if self.page_count() < self.config.max_pages {
            let edge = i32::try_from(self.config.page_size).map_err(|_| AtlasError::Full)?;
            self.pages.push(AtlasAllocator::new(size2(edge, edge)));
            if let Some(found) = self.allocate_on_pages(size) {
                return Ok(found);
            }
        }
        Err(AtlasError::Full)
    }

    fn allocate_on_pages(
        &mut self,
        (width, height): (u32, u32),
    ) -> Option<(u32, AllocId, u32, u32)> {
        let size = size2(i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        self.pages.iter_mut().enumerate().find_map(|(layer, page)| {
            let allocation = page.allocate(size)?;
            let origin = allocation.rectangle.min;
            Some((
                u32::try_from(layer).ok()?,
                allocation.id,
                u32::try_from(origin.x).ok()?,
                u32::try_from(origin.y).ok()?,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> ShelfAtlas {
        ShelfAtlas::new(AtlasConfig {
            page_size: 64,
            max_pages: 2,
            standalone_min: (48, 48),
            max_standalone: 1,
        })
    }

    fn page_of(placed: Placed) -> (u32, u32, u32) {
        match placed.placement {
            Placement::Page { layer, x, y } => (layer, x, y),
            Placement::Standalone { .. } => panic!("expected page space"),
        }
    }

    #[test]
    fn a_key_is_uploaded_once_and_then_reused() {
        let mut atlas = small();
        atlas.begin_frame();
        let first = atlas.place(TextureKey(1), (16, 16)).unwrap();
        assert!(first.fresh);
        let again = atlas.place(TextureKey(1), (16, 16)).unwrap();
        assert!(!again.fresh);
        assert_eq!(first.placement, again.placement);
        atlas.begin_frame();
        assert!(!atlas.place(TextureKey(1), (16, 16)).unwrap().fresh);
        assert_eq!(atlas.len(), 1);
    }

    #[test]
    fn textures_on_a_page_never_overlap() {
        let mut atlas = small();
        atlas.begin_frame();
        let boxes: Vec<(u32, u32, u32)> = (0..8)
            .map(|key| page_of(atlas.place(TextureKey(key), (20, 12)).unwrap()))
            .collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                let apart = a.0 != b.0
                    || a.1 + 20 <= b.1
                    || b.1 + 20 <= a.1
                    || a.2 + 12 <= b.2
                    || b.2 + 12 <= a.2;
                assert!(apart, "{a:?} overlaps {b:?}");
            }
        }
        assert!(boxes.iter().all(|&(_, x, y)| x + 20 <= 64 && y + 12 <= 64));
    }

    #[test]
    fn evicting_unused_textures_keeps_the_frames_own_and_drops_empty_pages() {
        let mut atlas = small();
        atlas.begin_frame();
        atlas.place(TextureKey(1), (16, 16)).unwrap();
        atlas.place(TextureKey(2), (16, 16)).unwrap();
        atlas.place(TextureKey(3), (48, 48)).unwrap();
        atlas.begin_frame();
        atlas.place(TextureKey(2), (16, 16)).unwrap();
        assert_eq!(atlas.evict_unused(), 2);
        assert_eq!(atlas.len(), 1);
        assert_eq!(atlas.page_count(), 1, "key 2 still holds the page");
        assert!(!atlas.standalone_in_use(0));
        atlas.begin_frame();
        assert_eq!(atlas.evict_unused(), 1);
        assert!(atlas.is_empty());
        assert_eq!(atlas.page_count(), 0);
    }

    #[test]
    fn large_images_get_standalone_textures() {
        let mut atlas = small();
        atlas.begin_frame();
        let cg = atlas.place(TextureKey(9), (48, 48)).unwrap();
        assert_eq!(cg.placement, Placement::Standalone { slot: 0 });
        let wide = atlas.place(TextureKey(10), (65, 4));
        assert_eq!(wide, Err(AtlasError::Full), "the one slot is the frame's");
        atlas.begin_frame();
        let wide = atlas.place(TextureKey(10), (65, 4)).unwrap();
        assert_eq!(
            wide.placement,
            Placement::Standalone { slot: 0 },
            "the CG was evicted"
        );
        assert!(atlas.place(TextureKey(9), (48, 48)).is_err());
    }

    #[test]
    fn a_full_atlas_evicts_what_earlier_frames_drew_then_grows() {
        let mut atlas = small();
        atlas.begin_frame();
        let a = page_of(atlas.place(TextureKey(1), (40, 40)).unwrap());
        assert_eq!(a.0, 0);
        // The frame's own texture stays: a second page is opened.
        let b = page_of(atlas.place(TextureKey(2), (40, 40)).unwrap());
        assert_eq!(b.0, 1);
        assert_eq!(atlas.place(TextureKey(3), (40, 40)), Err(AtlasError::Full));
        atlas.begin_frame();
        let _ = atlas.place(TextureKey(2), (40, 40)).unwrap();
        let c = atlas.place(TextureKey(3), (40, 40)).unwrap();
        assert!(c.fresh);
        assert_eq!(page_of(c).0, 0, "key 1, drawn longest ago, gave its space");
        assert!(atlas.place(TextureKey(1), (40, 40)).is_err());
        assert_eq!(atlas.page_count(), 2);
    }

    #[test]
    fn removed_and_empty_textures() {
        let mut atlas = small();
        atlas.begin_frame();
        assert_eq!(atlas.place(TextureKey(1), (0, 3)), Err(AtlasError::Empty));
        atlas.place(TextureKey(1), (64, 64)).unwrap();
        atlas.remove(TextureKey(1));
        assert!(atlas.is_empty());
        assert!(atlas.place(TextureKey(2), (64, 64)).unwrap().fresh);
    }
}
