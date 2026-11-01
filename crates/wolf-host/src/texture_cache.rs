// crates/wolf-host/src/texture_cache.rs
//! The byte budget of the pictures the host keeps decoded.
//!
//! A picture is decoded to 4 bytes a pixel and, once decoded, was never dropped: a game that shows
//! hundreds of pictures over a session (`v300_utf8` has 1379 of them, 2.3 GiB decoded) grew
//! without end. [`PictureBudget`] bounds the cache by bytes: after the pictures of a frame are
//! loaded, the least recently shown ones that are not on screen are dropped until the cache fits.
//! A dropped picture is decoded again from the game's files when it is shown again, so a miss
//! costs time and never changes what is drawn.
//!
//! The default budget is unlimited (what the desktop and the browser have always done); a front
//! end on a small device sets one ([`crate::EngineHost::set_texture_budget`]).

use std::collections::{HashMap, HashSet};

use wolf_render::{Color, Texture};

/// The pixel bytes a decoded texture holds.
pub(crate) fn texture_bytes(texture: &Texture) -> usize {
    texture.pixels.capacity() * std::mem::size_of::<Color>()
}

/// Which decoded pictures to keep, by recency and a byte limit.
#[derive(Debug, Default)]
pub(crate) struct PictureBudget {
    limit: Option<usize>,
    /// Counts the frames the pictures were touched in; the later, the more recent.
    clock: u64,
    last_shown: HashMap<String, u64>,
    evictions: u64,
}

impl PictureBudget {
    pub(crate) fn limit(&self) -> Option<usize> {
        self.limit
    }

    pub(crate) fn set_limit(&mut self, limit: Option<usize>) {
        self.limit = limit;
    }

    /// How many pictures were dropped to fit the limit so far.
    pub(crate) fn evictions(&self) -> u64 {
        self.evictions
    }

    /// Notes that `shown` are on screen in this frame.
    pub(crate) fn touch(&mut self, shown: &HashSet<String>) {
        if self.limit.is_none() {
            return;
        }
        self.clock += 1;
        for file in shown {
            self.last_shown.insert(file.clone(), self.clock);
        }
    }

    /// Drops the least recently shown pictures of `textures` that are not in `shown`, until the
    /// pixel bytes of `textures` fit the limit or only shown pictures are left. Returns how many
    /// it dropped. A picture in `shown` is never dropped, even when it alone passes the limit:
    /// the frame needs it.
    pub(crate) fn enforce(
        &mut self,
        textures: &mut HashMap<String, Texture>,
        shown: &HashSet<String>,
    ) -> usize {
        let Some(limit) = self.limit else {
            return 0;
        };
        let mut total: usize = textures.values().map(texture_bytes).sum();
        if total <= limit {
            return 0;
        }
        let mut candidates: Vec<(u64, &String)> = textures
            .keys()
            .filter(|file| !shown.contains(*file))
            .map(|file| (self.last_shown.get(file).copied().unwrap_or(0), file))
            .collect();
        // Oldest first; the name breaks ties so that the choice does not depend on hash order.
        candidates.sort();
        let mut dropped = Vec::new();
        for (_, file) in candidates {
            if total <= limit {
                break;
            }
            total -= textures.get(file).map_or(0, texture_bytes);
            dropped.push(file.clone());
        }
        for file in &dropped {
            textures.remove(file);
            self.last_shown.remove(file);
        }
        self.evictions += dropped.len() as u64;
        dropped.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// A `side` x `side` texture: `4 * side * side` bytes.
    fn square(side: u32) -> Texture {
        Texture::from_rgba(
            side,
            side,
            vec![Color::WHITE; usize::try_from(side * side).unwrap()],
        )
        .unwrap()
    }

    fn set(files: &[&str]) -> HashSet<String> {
        files.iter().map(|file| (*file).to_owned()).collect()
    }

    fn names(textures: &HashMap<String, Texture>) -> Vec<&str> {
        let mut names: Vec<&str> = textures.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    fn cache(files: &[&str]) -> HashMap<String, Texture> {
        files
            .iter()
            .map(|file| ((*file).to_owned(), square(10)))
            .collect()
    }

    #[test]
    fn without_a_limit_nothing_is_dropped() {
        let mut budget = PictureBudget::default();
        let mut textures = cache(&["a", "b", "c"]);
        budget.touch(&set(&["a"]));
        assert_eq!(budget.enforce(&mut textures, &set(&["a"])), 0);
        assert_eq!(names(&textures), ["a", "b", "c"]);
        assert_eq!(budget.evictions(), 0);
    }

    #[test]
    fn the_least_recently_shown_go_first() {
        let mut budget = PictureBudget::default();
        budget.set_limit(Some(2 * 400));
        let mut textures = cache(&["a", "b", "c"]);
        budget.touch(&set(&["a"]));
        budget.touch(&set(&["b"]));
        budget.touch(&set(&["c"]));
        // `a` was shown longest ago.
        assert_eq!(budget.enforce(&mut textures, &set(&["c"])), 1);
        assert_eq!(names(&textures), ["b", "c"]);
        // Showing `b` again makes `c` the oldest unshown one.
        budget.set_limit(Some(400));
        budget.touch(&set(&["b"]));
        assert_eq!(budget.enforce(&mut textures, &set(&["b"])), 1);
        assert_eq!(names(&textures), ["b"]);
        assert_eq!(budget.evictions(), 2);
    }

    #[test]
    fn a_shown_picture_is_never_dropped_even_over_the_limit() {
        let mut budget = PictureBudget::default();
        budget.set_limit(Some(1));
        let mut textures = cache(&["a", "b", "c"]);
        budget.touch(&set(&["a", "b"]));
        assert_eq!(budget.enforce(&mut textures, &set(&["a", "b"])), 1);
        assert_eq!(names(&textures), ["a", "b"]);
        // Nothing but shown pictures is left: nothing more to drop.
        assert_eq!(budget.enforce(&mut textures, &set(&["a", "b"])), 0);
    }

    #[test]
    fn pictures_that_were_never_touched_are_the_oldest() {
        let mut budget = PictureBudget::default();
        budget.set_limit(Some(2 * 400));
        let mut textures = cache(&["loaded-elsewhere", "a", "b"]);
        budget.touch(&set(&["a"]));
        budget.touch(&set(&["b"]));
        budget.enforce(&mut textures, &set(&["b"]));
        assert_eq!(names(&textures), ["a", "b"]);
    }

    #[test]
    fn it_stops_as_soon_as_the_cache_fits() {
        let mut budget = PictureBudget::default();
        budget.set_limit(Some(3 * 400));
        let mut textures = cache(&["a", "b", "c", "d", "e"]);
        budget.touch(&set(&["e"]));
        assert_eq!(budget.enforce(&mut textures, &set(&["e"])), 2);
        assert_eq!(textures.len(), 3);
        assert!(textures.contains_key("e"));
    }
}
