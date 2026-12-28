//! Where each texture lives in VRAM: the shelf-packed atlas pages (`etagere`) and the standalone
//! textures of large images, with the bookkeeping that uploads a [`TextureKey`] once and evicts
//! what no recent frame drew.
//!
//! This half is GPU-agnostic: it decides placements and reports what must be uploaded; the `gpu`
//! feature's device code owns the textures and performs the uploads. The same allocator serves the
//! `Rgba8Unorm` sprite/tile atlas and the single-channel `R8Unorm` glyph/mask atlas.
//!
//! An empty atlas opens its first page at [`AtlasConfig::initial_page_size`], so a light game
//! holds a quarter of the full page in VRAM. When that page fills, it grows in place to
//! [`AtlasConfig::page_size`] before anything is evicted or another page is opened: what it held
//! stays where it was, in its top-left corner, and the device copies it into the larger texture.

use std::collections::HashMap;

use etagere::{AllocId, AtlasAllocator, point2, size2};

use super::key::TextureKey;

/// Sizes and limits of one atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasConfig {
    /// Edge of the first page an empty atlas opens, in pixels. It grows in place to
    /// [`Self::page_size`] once it is full; a value at or above `page_size` opens every page at
    /// full size.
    pub initial_page_size: u32,
    /// Edge of a full-size square page, in pixels (one page texture). Pages after the first open
    /// at this size, and so does a first page for a texture too large for the initial size.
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
            initial_page_size: 1024,
            page_size: 2048,
            max_pages: 8,
            standalone_min: (640, 480),
            max_standalone: 128,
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
    allocation: Option<PageSpace>,
    last_used: u64,
    size: (u32, u32),
    revision: u64,
}

/// A texture's space, tagged with which allocator of its [`Page`] made it: an [`AllocId`] means
/// nothing to any other.
#[derive(Debug, Clone, Copy)]
struct PageSpace {
    id: AllocId,
    /// Made by the allocator of the grown page.
    grown: bool,
}

/// One page's space. After a growth, the allocator it had before keeps serving its old area (the
/// top-left square, reserved as one block on the grown allocator) until that area empties.
struct Page {
    edge: u32,
    space: AtlasAllocator,
    /// Whether `space` is the allocator of a growth.
    grown: bool,
    kept: Option<(AtlasAllocator, AllocId)>,
}

impl Page {
    fn new(edge: u32) -> Option<Self> {
        Some(Self {
            edge,
            space: AtlasAllocator::new(square(edge)?),
            grown: false,
            kept: None,
        })
    }

    fn is_empty(&self) -> bool {
        self.kept.is_none() && self.space.is_empty()
    }

    /// Room for a `size` texture: the kept area first, so the grown space stays free longest.
    fn allocate(&mut self, size: etagere::Size) -> Option<(PageSpace, u32, u32)> {
        let (allocation, grown) = match self.kept.as_mut().and_then(|(kept, _)| kept.allocate(size))
        {
            Some(allocation) => (allocation, false),
            None => (self.space.allocate(size)?, self.grown),
        };
        let space = PageSpace {
            id: allocation.id,
            grown,
        };
        let origin = allocation.rectangle.min;
        Some((
            space,
            u32::try_from(origin.x).ok()?,
            u32::try_from(origin.y).ok()?,
        ))
    }

    fn deallocate(&mut self, space: PageSpace) {
        if space.grown == self.grown {
            self.space.deallocate(space.id);
            return;
        }
        let Some((kept, block)) = self.kept.as_mut() else {
            return;
        };
        kept.deallocate(space.id);
        if kept.is_empty() {
            let block = *block;
            self.kept = None;
            self.space.deallocate(block);
        }
    }

    /// Grows the page to `edge` keeping every texture where it is. A page that grew once already,
    /// or whose old area cannot be reserved at the top-left of the larger one, stays as it is.
    fn grow(&mut self, edge: u32) -> bool {
        if edge <= self.edge || self.kept.is_some() {
            return false;
        }
        let Some(mut space) = square(edge).map(AtlasAllocator::new) else {
            return false;
        };
        if !self.space.is_empty() {
            let Some(block) = square(self.edge).and_then(|old| space.allocate(old)) else {
                return false;
            };
            if block.rectangle.min != point2(0, 0) {
                return false;
            }
            let before = std::mem::replace(&mut self.space, space);
            self.kept = Some((before, block.id));
        } else {
            self.space = space;
        }
        self.edge = edge;
        self.grown = true;
        true
    }
}

fn square(edge: u32) -> Option<etagere::Size> {
    let edge = i32::try_from(edge).ok()?;
    Some(size2(edge, edge))
}

/// The placement bookkeeping of one atlas.
pub struct ShelfAtlas {
    config: AtlasConfig,
    pages: Vec<Page>,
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
    /// An empty atlas. An `initial_page_size` above `page_size` is lowered to it.
    #[must_use]
    pub fn new(config: AtlasConfig) -> Self {
        Self {
            config: AtlasConfig {
                initial_page_size: config.initial_page_size.min(config.page_size),
                ..config
            },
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

    /// Edge of page `page`, in pixels, if it is open: [`AtlasConfig::initial_page_size`] until it
    /// grows, [`AtlasConfig::page_size`] after.
    #[must_use]
    pub fn page_edge(&self, page: u32) -> Option<u32> {
        self.pages.get(page as usize).map(|page| page.edge)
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
    pub fn place(&mut self, key: TextureKey, size: (u32, u32)) -> Result<Placed, AtlasError> {
        self.place_revision(key, size, 0)
    }

    /// [`Self::place`] for a key whose pixels change: a resident `key` of another `revision` stays
    /// where it is and asks to be uploaded again. One that changed its size is placed anew.
    ///
    /// # Errors
    /// As [`Self::place`].
    pub fn place_revision(
        &mut self,
        key: TextureKey,
        (width, height): (u32, u32),
        revision: u64,
    ) -> Result<Placed, AtlasError> {
        if width == 0 || height == 0 {
            return Err(AtlasError::Empty);
        }
        if let Some(entry) = self.entries.get_mut(&key)
            && entry.size == (width, height)
        {
            entry.last_used = self.frame;
            let fresh = entry.revision != revision;
            entry.revision = revision;
            return Ok(Placed {
                placement: entry.placement,
                fresh,
            });
        }
        self.remove(key);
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
                size: (width, height),
                revision,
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
        while self.pages.last().is_some_and(Page::is_empty) {
            self.pages.pop();
        }
        stale.len()
    }

    /// Drops the standalone textures no frame of the last `idle` drew, the longest unused first,
    /// while the standalone textures hold more than `keep` pixels. Returns how many went.
    pub fn evict_idle_standalone(&mut self, idle: u64, keep: u64) -> usize {
        let mut held = 0u64;
        let mut stale = Vec::new();
        for key in self.standalone.iter().flatten() {
            let Some(entry) = self.entries.get(key) else {
                continue;
            };
            let pixels = u64::from(entry.size.0) * u64::from(entry.size.1);
            held += pixels;
            if self.frame.saturating_sub(entry.last_used) > idle {
                stale.push((entry.last_used, pixels, *key));
            }
        }
        stale.sort_unstable();
        let mut evicted = 0;
        for (_, pixels, key) in stale {
            if held <= keep {
                break;
            }
            self.remove(key);
            held -= pixels;
            evicted += 1;
        }
        evicted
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
            (Placement::Page { layer, .. }, Some(space)) => {
                if let Some(page) = self.pages.get_mut(layer as usize) {
                    page.deallocate(space);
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

    fn place_on_page(
        &mut self,
        size: (u32, u32),
    ) -> Result<(u32, PageSpace, u32, u32), AtlasError> {
        if let Some(found) = self.allocate_on_pages(size) {
            return Ok(found);
        }
        // A page below full size grows before anything is evicted: the textures stay resident.
        if self.grow_a_page()
            && let Some(found) = self.allocate_on_pages(size)
        {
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
            let page = Page::new(self.opening_edge(size)).ok_or(AtlasError::Full)?;
            self.pages.push(page);
            if let Some(found) = self.allocate_on_pages(size) {
                return Ok(found);
            }
        }
        Err(AtlasError::Full)
    }

    /// The edge of the next page opened for a `width` x `height` texture: the initial size for an
    /// atlas's first page when the texture fits it, the full size otherwise.
    fn opening_edge(&self, (width, height): (u32, u32)) -> u32 {
        let initial = self.config.initial_page_size;
        if self.pages.is_empty() && width <= initial && height <= initial {
            initial
        } else {
            self.config.page_size
        }
    }

    /// Grows the first page below full size; returns whether one grew.
    fn grow_a_page(&mut self) -> bool {
        let edge = self.config.page_size;
        self.pages
            .iter_mut()
            .filter(|page| page.edge < edge)
            .any(|page| page.grow(edge))
    }

    fn allocate_on_pages(
        &mut self,
        (width, height): (u32, u32),
    ) -> Option<(u32, PageSpace, u32, u32)> {
        let size = size2(i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        self.pages.iter_mut().enumerate().find_map(|(layer, page)| {
            let (space, x, y) = page.allocate(size)?;
            Some((u32::try_from(layer).ok()?, space, x, y))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> ShelfAtlas {
        ShelfAtlas::new(AtlasConfig {
            initial_page_size: 64,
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

    /// A 32-pixel first page that grows to 64, with no standalone textures in reach.
    fn growing() -> ShelfAtlas {
        ShelfAtlas::new(AtlasConfig {
            initial_page_size: 32,
            page_size: 64,
            max_pages: 2,
            standalone_min: (65, 65),
            max_standalone: 1,
        })
    }

    #[test]
    fn standalone_textures_left_idle_go_once_they_are_too_much_to_hold() {
        let mut atlas = ShelfAtlas::new(AtlasConfig {
            initial_page_size: 64,
            page_size: 64,
            standalone_min: (65, 65),
            ..AtlasConfig::default()
        });
        let key = |n: u64| TextureKey::of_mask((100, 100), &n.to_le_bytes());
        for n in 0..3 {
            atlas.begin_frame();
            atlas.place(key(n), (100, 100)).expect("placed");
        }
        for _ in 0..10 {
            atlas.begin_frame();
            atlas.place(key(2), (100, 100)).expect("placed");
        }
        assert_eq!(atlas.evict_idle_standalone(20, 0), 0, "drawn lately");
        assert_eq!(
            atlas.evict_idle_standalone(5, 30_000),
            0,
            "little enough to keep"
        );
        assert_eq!(
            atlas.evict_idle_standalone(5, 20_000),
            1,
            "the oldest goes first"
        );
        assert!(
            atlas
                .place(key(1), (100, 100))
                .is_ok_and(|placed| !placed.fresh)
        );
        assert!(
            atlas
                .place(key(0), (100, 100))
                .is_ok_and(|placed| placed.fresh)
        );
    }

    #[test]
    fn a_full_first_page_grows_in_place_before_anything_is_evicted() {
        let mut atlas = growing();
        atlas.begin_frame();
        let first = atlas.place(TextureKey(1), (32, 32)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(32));
        atlas.begin_frame();
        let second = atlas.place(TextureKey(2), (32, 32)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(64), "grown");
        assert_eq!((atlas.page_count(), atlas.len()), (1, 2), "nothing left");
        let (layer, x, y) = page_of(second);
        assert_eq!(layer, 0);
        assert!(x >= 32 || y >= 32, "({x}, {y}) is clear of the first");
        let again = atlas.place(TextureKey(1), (32, 32)).unwrap();
        assert!(!again.fresh);
        assert_eq!(again.placement, first.placement);
    }

    #[test]
    fn a_grown_page_gives_its_old_area_back_once_it_empties() {
        let mut atlas = growing();
        atlas.begin_frame();
        atlas.place(TextureKey(1), (32, 32)).unwrap();
        atlas.place(TextureKey(2), (32, 32)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(64));
        atlas.remove(TextureKey(1));
        atlas.remove(TextureKey(2));
        let whole = atlas.place(TextureKey(3), (64, 64)).unwrap();
        assert_eq!(page_of(whole), (0, 0, 0));
        assert_eq!(atlas.page_count(), 1);
    }

    #[test]
    fn textures_placed_before_a_growth_free_the_space_they_came_from() {
        let mut atlas = growing();
        atlas.begin_frame();
        let first = atlas.place(TextureKey(1), (32, 16)).unwrap();
        atlas.place(TextureKey(2), (32, 16)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(32));
        atlas.place(TextureKey(3), (32, 32)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(64), "grown");

        atlas.begin_frame();
        atlas.place(TextureKey(2), (32, 16)).unwrap();
        atlas.place(TextureKey(3), (32, 32)).unwrap();
        assert_eq!(atlas.evict_unused(), 1);
        let reused = atlas.place(TextureKey(4), (32, 16)).unwrap();
        assert_eq!(reused.placement, first.placement, "freed space is reused");

        atlas.remove(TextureKey(2));
        atlas.remove(TextureKey(4));
        assert!(atlas.pages[0].kept.is_none(), "the old area emptied");
        atlas.remove(TextureKey(3));
        assert!(atlas.pages[0].is_empty(), "its block was given back");
        let whole = atlas.place(TextureKey(5), (64, 64)).unwrap();
        assert_eq!(page_of(whole), (0, 0, 0));
    }

    #[test]
    fn only_the_first_page_opens_small_and_only_for_a_texture_that_fits_it() {
        let mut atlas = growing();
        atlas.begin_frame();
        atlas.place(TextureKey(1), (48, 16)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(64), "too wide for 32");
        atlas.place(TextureKey(2), (64, 64)).unwrap();
        assert_eq!(atlas.page_edge(1), Some(64), "a later page");
        assert_eq!(atlas.page_edge(2), None);

        // Evicting every page starts over at the initial size.
        atlas.begin_frame();
        assert_eq!(atlas.evict_unused(), 2);
        atlas.place(TextureKey(3), (8, 8)).unwrap();
        assert_eq!(atlas.page_edge(0), Some(32));
    }

    #[test]
    fn a_frame_of_720p_layers_places_every_one_with_the_default_config() {
        let mut atlas = ShelfAtlas::new(AtlasConfig::default());
        atlas.begin_frame();
        for key in 0..36_u64 {
            let size = if key % 2 == 0 {
                (1280, 720)
            } else {
                (960, 720)
            };
            let placed = atlas.place(TextureKey(key), size);
            assert!(placed.is_ok(), "layer {key} {size:?}: {placed:?}");
        }
        assert_eq!(
            atlas.page_count(),
            0,
            "full-screen layers take no page space"
        );
    }

    #[test]
    fn the_initial_size_never_exceeds_the_page_size() {
        let default = AtlasConfig::default();
        assert_eq!((default.initial_page_size, default.page_size), (1024, 2048));
        let atlas = ShelfAtlas::new(AtlasConfig {
            page_size: 512,
            ..default
        });
        assert_eq!(atlas.config().initial_page_size, 512);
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
    fn a_new_revision_asks_for_an_upload_in_the_same_place() {
        let mut atlas = small();
        // One on a page, one with a texture of its own.
        for (key, size) in [(TextureKey(1), (16, 16)), (TextureKey(2), (48, 48))] {
            atlas.begin_frame();
            let first = atlas.place_revision(key, size, 1).unwrap();
            atlas.begin_frame();
            let next = atlas.place_revision(key, size, 2).unwrap();
            assert!(next.fresh);
            assert_eq!(next.placement, first.placement);
            assert!(!atlas.place_revision(key, size, 2).unwrap().fresh);
        }
        assert_eq!((atlas.len(), atlas.standalone_slots()), (2, 1));
        atlas.begin_frame();
        let resized = atlas.place_revision(TextureKey(1), (8, 8), 3).unwrap();
        assert!(resized.fresh);
        assert_eq!(atlas.len(), 2, "the old size gave its place back");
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
