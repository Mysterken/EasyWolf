// crates/wolf-render/src/picture/cache.rs
//! [`BilinearCache`]: the bilinear-stretched cells of pictures that stay the same size, so a
//! full-screen picture that is not animated is mixed once, not every frame.

use std::collections::HashMap;

use crate::texture::{Rect, Texture};

/// Default total size of the cached textures, in bytes (64 MiB).
pub const DEFAULT_BUDGET: usize = 64 << 20;

/// Default size above which one stretched cell is not cached, in bytes (16 MiB).
pub const DEFAULT_MAX_ENTRY: usize = 16 << 20;

/// How many times a variant is requested before it is cached. An animated zoom steps through
/// whole percents, so each size is asked for only a few frames in a row (two, on a fast zoom):
/// building and keeping it would cost a full resample that is never drawn again. A picture that
/// stays the same size is asked for every frame and passes this within a few frames.
pub const BUILD_AFTER_REQUESTS: u32 = 8;

/// How many not-yet-cached variants of one file are counted; past it the counts are forgotten, so
/// an animated zoom (a new size every few frames) cannot grow the memory.
const MAX_SEEN_PER_FILE: usize = 64;

/// One stretch of a file: the cell, the size it is stretched to and the mirrored axes.
type Variant = (Rect, (u32, u32), (bool, bool));

#[derive(Debug)]
struct Entry {
    texture: Texture,
    last_used: u64,
}

#[derive(Debug, Default)]
struct FileVariants {
    /// How many times each variant not cached yet was requested.
    seen: HashMap<Variant, u32>,
    cached: HashMap<Variant, Entry>,
}

/// A bounded cache of `Texture::resampled_bilinear` results, keyed by file name, cell, target size
/// and mirrored axes.
///
/// A variant is cached on its [`BUILD_AFTER_REQUESTS`]th request: the earlier ones only count it,
/// so a picture whose size changes every few frames (an animated zoom) never allocates a texture
/// and keeps being drawn by the direct bilinear blit. Drawn 1:1 through the same paint, a cached
/// texture gives the same pixels as that blit does, so the cache never changes what is drawn.
///
/// The cache knows files by name only: the owner of the textures must call [`Self::invalidate`]
/// when the texture of a file is replaced or dropped. Over the budget the least recently used
/// entries are dropped first.
#[derive(Debug)]
pub struct BilinearCache {
    budget: usize,
    max_entry: usize,
    bytes: usize,
    tick: u64,
    files: HashMap<String, FileVariants>,
}

impl Default for BilinearCache {
    fn default() -> Self {
        Self::new(DEFAULT_BUDGET, DEFAULT_MAX_ENTRY)
    }
}

impl BilinearCache {
    /// A cache holding at most `budget` bytes of textures, none larger than `max_entry` bytes.
    #[must_use]
    pub fn new(budget: usize, max_entry: usize) -> Self {
        Self {
            budget,
            max_entry,
            bytes: 0,
            tick: 0,
            files: HashMap::new(),
        }
    }

    /// The texture of `cell` of `texture` (the picture `file`) stretched to `size` and mirrored on
    /// `flip`, once this variant was requested [`BUILD_AFTER_REQUESTS`] times; `None` before, or
    /// when it is too big to cache. The caller then draws the stretch directly.
    pub fn get(
        &mut self,
        file: &str,
        texture: &Texture,
        cell: Rect,
        size: (u32, u32),
        flip: (bool, bool),
    ) -> Option<&Texture> {
        let variant = (cell, size, flip);
        self.tick += 1;
        let tick = self.tick;
        if self
            .files
            .get(file)
            .is_some_and(|variants| variants.cached.contains_key(&variant))
        {
            let entry = self.files.get_mut(file)?.cached.get_mut(&variant)?;
            entry.last_used = tick;
            return Some(&entry.texture);
        }
        let cost = size_in_bytes(size)?;
        if cost > self.max_entry || cost > self.budget {
            return None;
        }
        if !self.files.contains_key(file) {
            self.files.insert(file.to_owned(), FileVariants::default());
        }
        let variants = self.files.get_mut(file)?;
        if !variants.seen.contains_key(&variant) && variants.seen.len() >= MAX_SEEN_PER_FILE {
            variants.seen.clear();
        }
        let requests = variants.seen.entry(variant).or_insert(0);
        *requests += 1;
        if *requests < BUILD_AFTER_REQUESTS {
            return None;
        }
        variants.seen.remove(&variant);
        self.make_room(cost);
        let resampled = texture.resampled_bilinear(cell, size, flip);
        self.bytes += cost;
        let variants = self.files.get_mut(file)?;
        let entry = variants.cached.entry(variant).or_insert(Entry {
            texture: resampled,
            last_used: tick,
        });
        Some(&entry.texture)
    }

    /// Forgets everything about `file`: its texture was replaced or dropped.
    pub fn invalidate(&mut self, file: &str) {
        if let Some(variants) = self.files.remove(file) {
            self.bytes = self.bytes.saturating_sub(variants_bytes(&variants));
        }
    }

    /// Forgets every file `keep` returns `false` for (the textures the owner no longer holds).
    pub fn retain_files(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let mut freed = 0;
        self.files.retain(|file, variants| {
            let kept = keep(file);
            if !kept {
                freed += variants_bytes(variants);
            }
            kept
        });
        self.bytes = self.bytes.saturating_sub(freed);
    }

    /// Drops everything.
    pub fn clear(&mut self) {
        self.files.clear();
        self.bytes = 0;
    }

    /// How many stretched cells are cached.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files
            .values()
            .map(|variants| variants.cached.len())
            .sum()
    }

    /// Whether no stretched cell is cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The size of the cached textures, in bytes.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Drops the least recently used entries until `cost` more bytes fit the budget.
    fn make_room(&mut self, cost: usize) {
        while self.bytes + cost > self.budget {
            let oldest = self
                .files
                .iter()
                .flat_map(|(file, variants)| {
                    variants
                        .cached
                        .iter()
                        .map(move |(variant, entry)| (entry.last_used, file, *variant))
                })
                .min_by_key(|&(last_used, ..)| last_used)
                .map(|(_, file, variant)| (file.clone(), variant));
            let Some((file, variant)) = oldest else {
                return;
            };
            if let Some(entry) = self
                .files
                .get_mut(&file)
                .and_then(|variants| variants.cached.remove(&variant))
            {
                self.bytes = self.bytes.saturating_sub(texture_bytes(&entry.texture));
            }
        }
    }
}

/// The bytes of a `size` texture, or `None` when they overflow.
fn size_in_bytes((w, h): (u32, u32)) -> Option<usize> {
    usize::try_from(w)
        .ok()?
        .checked_mul(usize::try_from(h).ok()?)?
        .checked_mul(size_of::<crate::color::Color>())
}

fn texture_bytes(texture: &Texture) -> usize {
    texture.pixels.len() * size_of::<crate::color::Color>()
}

fn variants_bytes(variants: &FileVariants) -> usize {
    variants
        .cached
        .values()
        .map(|entry| texture_bytes(&entry.texture))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use pretty_assertions::assert_eq;

    fn gradient(width: u32, height: u32) -> Texture {
        let pixels = (0..width * height)
            .map(|i| {
                Color::rgb(
                    u8::try_from(i % 251).unwrap(),
                    u8::try_from(i % 13).unwrap() * 19,
                    7,
                )
            })
            .collect();
        Texture::from_rgba(width, height, pixels).unwrap()
    }

    fn whole(texture: &Texture) -> Rect {
        Rect::new(0, 0, texture.width, texture.height)
    }

    /// Requests `size` of `cell` of `texture` as often as the cache counts before it builds: the
    /// next request builds, and none of these returns a texture.
    fn warm(cache: &mut BilinearCache, file: &str, texture: &Texture, size: (u32, u32)) {
        for request in 1..BUILD_AFTER_REQUESTS {
            assert!(
                cache
                    .get(file, texture, whole(texture), size, (false, false))
                    .is_none(),
                "request {request} of {BUILD_AFTER_REQUESTS} only counts"
            );
        }
    }

    #[test]
    fn a_variant_is_cached_on_its_nth_request_and_equals_the_resample() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let mut cache = BilinearCache::default();
        warm(&mut cache, "a", &texture, (13, 9));
        assert!(cache.is_empty(), "the early sightings allocate nothing");
        let built = cache
            .get("a", &texture, cell, (13, 9), (false, false))
            .cloned();
        assert_eq!(
            built,
            Some(texture.resampled_bilinear(cell, (13, 9), (false, false)))
        );
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 13 * 9 * 4);
        assert!(
            cache
                .get("a", &texture, cell, (13, 9), (false, false))
                .is_some()
        );
        assert_eq!(cache.len(), 1, "the next request is a hit");
    }

    #[test]
    fn every_part_of_the_key_tells_variants_apart() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let mut cache = BilinearCache::default();
        warm(&mut cache, "a", &texture, (13, 9));
        assert!(
            cache
                .get("a", &texture, cell, (13, 9), (false, false))
                .is_some()
        );
        for (file, cell, size, flip) in [
            ("b", cell, (13, 9), (false, false)),
            ("a", Rect::new(0, 0, 4, 6), (13, 9), (false, false)),
            ("a", cell, (14, 9), (false, false)),
            ("a", cell, (13, 9), (true, false)),
        ] {
            assert!(
                cache.get(file, &texture, cell, size, flip).is_none(),
                "{file} {cell:?} {size:?} {flip:?} is a new variant"
            );
        }
    }

    #[test]
    fn an_animated_zoom_never_allocates_a_texture() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let mut cache = BilinearCache::default();
        for width in 9..500 {
            assert!(
                cache
                    .get("a", &texture, cell, (width, 9), (false, false))
                    .is_none()
            );
        }
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
        let seen = cache
            .files
            .get("a")
            .map_or(0, |variants| variants.seen.len());
        assert!(seen <= MAX_SEEN_PER_FILE, "{seen} sightings remembered");
    }

    #[test]
    fn a_zoom_that_holds_each_size_a_few_frames_builds_nothing() {
        // The fog of a map zooms by whole percents: each size is drawn for two or three frames
        // (two pictures of one file, so the requests of the sizes interleave), and a build for
        // it would never be drawn again.
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let mut cache = BilinearCache::default();
        let held = BUILD_AFTER_REQUESTS - 1;
        for step in 0..120 {
            for _ in 0..held {
                for width in [20 + step, 220 + step] {
                    assert!(
                        cache
                            .get("fog", &texture, cell, (width, 9), (false, false))
                            .is_none(),
                        "a size held {held} frames at step {step}"
                    );
                }
            }
        }
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn a_still_picture_is_cached_among_an_animated_one_of_the_same_file() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let mut cache = BilinearCache::default();
        let flat = (false, false);
        let mut built_at = None;
        for frame in 0..2 * BUILD_AFTER_REQUESTS {
            // The animated one takes a new size every frame; the still one is drawn every frame.
            assert!(
                cache
                    .get("fog", &texture, cell, (20 + frame, 9), flat)
                    .is_none()
            );
            if cache.get("fog", &texture, cell, (50, 9), flat).is_some() {
                built_at.get_or_insert(frame);
            }
        }
        assert_eq!(built_at, Some(BUILD_AFTER_REQUESTS - 1));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_stretch_over_the_single_entry_cap_is_never_cached() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let mut cache = BilinearCache::new(10_000, 100 * 4);
        for _ in 0..2 * BUILD_AFTER_REQUESTS {
            assert!(
                cache
                    .get("a", &texture, cell, (11, 10), (false, false))
                    .is_none()
            );
        }
        assert!(cache.is_empty());
        // 10 x 10 is exactly the cap.
        warm(&mut cache, "a", &texture, (10, 10));
        assert!(
            cache
                .get("a", &texture, cell, (10, 10), (false, false))
                .is_some()
        );
    }

    #[test]
    fn the_least_recently_used_entry_goes_first_over_the_budget() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        // Room for two 10 x 10 textures.
        let mut cache = BilinearCache::new(2 * 100 * 4, 100 * 4);
        let flat = (false, false);
        for file in ["a", "b"] {
            warm(&mut cache, file, &texture, (10, 10));
            assert!(cache.get(file, &texture, cell, (10, 10), flat).is_some());
        }
        assert_eq!(cache.len(), 2);
        // `a` is used again, so `b` is the oldest.
        assert!(cache.get("a", &texture, cell, (10, 10), flat).is_some());
        warm(&mut cache, "c", &texture, (10, 10));
        assert!(cache.get("c", &texture, cell, (10, 10), flat).is_some());
        assert_eq!(cache.len(), 2);
        assert!(cache.bytes() <= 2 * 100 * 4);
        assert!(
            cache.get("a", &texture, cell, (10, 10), flat).is_some(),
            "a survived"
        );
        assert!(
            cache.get("b", &texture, cell, (10, 10), flat).is_none(),
            "b was dropped"
        );
    }

    #[test]
    fn invalidating_a_file_drops_its_entries_and_its_sightings() {
        let texture = gradient(8, 6);
        let cell = whole(&texture);
        let flat = (false, false);
        let mut cache = BilinearCache::default();
        for file in ["a", "b"] {
            warm(&mut cache, file, &texture, (10, 10));
            cache.get(file, &texture, cell, (10, 10), flat);
        }
        warm(&mut cache, "a", &texture, (12, 12));
        assert_eq!(cache.len(), 2);
        cache.invalidate("a");
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 10 * 10 * 4);
        assert!(cache.get("a", &texture, cell, (10, 10), flat).is_none());
        assert!(
            cache.get("a", &texture, cell, (12, 12), flat).is_none(),
            "the sightings of 12 x 12 were forgotten too"
        );
        cache.retain_files(|file| file != "b");
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
        warm(&mut cache, "b", &texture, (10, 10));
        cache.get("b", &texture, cell, (10, 10), flat);
        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
    }
}
