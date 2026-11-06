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
//! The default budget is [`DEFAULT_DESKTOP_BUDGET`] on the desktop and [`DEFAULT_SMALL_BUDGET`]
//! in the browser and on Android; a front end sets its own
//! ([`crate::EngineHost::set_texture_budget`]).
//!
//! Whatever the budget, the operating system may ask for memory back ([`MemoryPressureLevel`]):
//! [`PictureBudget::trim`] then drops pictures that are off screen, more of them the harder the
//! pressure.

use std::collections::{HashMap, HashSet};

use wolf_render::{Color, Texture};

use crate::engine::MemoryPressureLevel;

/// Under [`MemoryPressureLevel::Moderate`], a picture not shown for more than this many ticks
/// (ten seconds at 60 a second) is dropped.
pub(crate) const MODERATE_IDLE_TICKS: u64 = 600;

/// The default limit of decoded pictures on a desktop: 512 MiB.
pub(crate) const DEFAULT_DESKTOP_BUDGET: usize = 512 * 1024 * 1024;
/// The default limit of decoded pictures in the browser and on Android: 128 MiB.
pub(crate) const DEFAULT_SMALL_BUDGET: usize = 128 * 1024 * 1024;

/// The pixel bytes a decoded texture holds.
pub(crate) fn texture_bytes(texture: &Texture) -> usize {
    texture.pixels.capacity() * std::mem::size_of::<Color>()
}

/// Which decoded pictures to keep, by recency and a byte limit.
#[derive(Debug)]
pub(crate) struct PictureBudget {
    limit: Option<usize>,
    /// Counts the frames the pictures were touched in; the later, the more recent.
    clock: u64,
    last_shown: HashMap<String, u64>,
    evictions: u64,
}

impl Default for PictureBudget {
    fn default() -> Self {
        let limit = if cfg!(any(target_arch = "wasm32", target_os = "android")) {
            DEFAULT_SMALL_BUDGET
        } else {
            DEFAULT_DESKTOP_BUDGET
        };
        Self {
            limit: Some(limit),
            clock: 0,
            last_shown: HashMap::new(),
            evictions: 0,
        }
    }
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
    ///
    /// The recency is kept with no limit set too, for [`Self::trim`].
    #[cfg(test)]
    pub(crate) fn touch(&mut self, shown: &HashSet<String>) {
        self.touch_names(shown.iter().map(String::as_str));
    }

    /// [`Self::touch`] for names borrowed from the scene: a name already
    /// known is updated in place, so a frame that shows what it showed
    /// before takes no allocation.
    pub(crate) fn touch_names<'a>(&mut self, shown: impl IntoIterator<Item = &'a str>) {
        self.clock += 1;
        for file in shown {
            if let Some(seen) = self.last_shown.get_mut(file) {
                *seen = self.clock;
            } else {
                self.last_shown.insert(file.to_owned(), self.clock);
            }
        }
    }

    /// Whether the pixel bytes of `textures` fit the limit (always, with none).
    pub(crate) fn fits(&self, textures: &HashMap<String, Texture>) -> bool {
        self.limit
            .is_none_or(|limit| textures.values().map(texture_bytes).sum::<usize>() <= limit)
    }

    /// The frame `file` was last touched in, if it was.
    #[cfg(test)]
    pub(crate) fn last_shown(&self, file: &str) -> Option<u64> {
        self.last_shown.get(file).copied()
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

    /// Drops pictures of `textures` that are not in `shown`, for the operating system's call for
    /// memory, whatever the limit. Returns how many it dropped.
    ///
    /// - [`MemoryPressureLevel::Moderate`] drops those not shown in the last
    ///   [`MODERATE_IDLE_TICKS`] frames, and those never shown.
    /// - [`MemoryPressureLevel::Critical`] and [`MemoryPressureLevel::Hidden`] drop every one.
    ///
    /// A picture in `shown` is never dropped: the frame needs it. A dropped picture is decoded
    /// again when shown again.
    pub(crate) fn trim(
        &mut self,
        textures: &mut HashMap<String, Texture>,
        shown: &HashSet<String>,
        level: MemoryPressureLevel,
    ) -> usize {
        let clock = self.clock;
        let stale = |file: &String| match level {
            MemoryPressureLevel::Moderate => self
                .last_shown
                .get(file)
                .is_none_or(|&last| clock.saturating_sub(last) > MODERATE_IDLE_TICKS),
            MemoryPressureLevel::Critical | MemoryPressureLevel::Hidden => true,
        };
        let dropped: Vec<String> = textures
            .keys()
            .filter(|file| !shown.contains(*file) && stale(file))
            .cloned()
            .collect();
        for file in &dropped {
            textures.remove(file);
            self.last_shown.remove(file);
        }
        // What is no longer cached and not on screen has no recency worth keeping.
        self.last_shown
            .retain(|file, _| textures.contains_key(file) || shown.contains(file));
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
    fn touching_names_updates_the_recency_in_place() {
        let mut budget = PictureBudget::default();
        budget.touch_names(["a", "b"]);
        budget.touch_names(["b"]);
        budget.touch(&set(&["c"]));
        assert_eq!(
            (
                budget.last_shown("a"),
                budget.last_shown("b"),
                budget.last_shown("c")
            ),
            (Some(1), Some(2), Some(3))
        );
        assert_eq!(budget.last_shown.len(), 3);
    }

    #[test]
    fn a_cache_fits_when_unlimited_or_under_the_limit() {
        let mut budget = PictureBudget::default();
        let textures = cache(&["a", "b"]);
        assert!(budget.fits(&textures));
        budget.set_limit(Some(2 * 400));
        assert!(budget.fits(&textures));
        budget.set_limit(Some(2 * 400 - 1));
        assert!(!budget.fits(&textures));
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

    #[test]
    fn recency_is_kept_without_a_limit_too() {
        let mut budget = PictureBudget::default();
        let mut textures = cache(&["a", "b"]);
        budget.touch(&set(&["a", "b"]));
        for _ in 0..=MODERATE_IDLE_TICKS {
            budget.touch(&set(&["a"]));
        }
        // `b` was shown longer ago than the idle limit, `a` just now.
        assert_eq!(
            budget.trim(&mut textures, &set(&["a"]), MemoryPressureLevel::Moderate),
            1
        );
        assert_eq!(names(&textures), ["a"]);
    }

    #[test]
    fn moderate_pressure_drops_only_the_pictures_idle_for_ten_seconds() {
        let mut budget = PictureBudget::default();
        let mut textures = cache(&["old", "recent", "never", "now"]);
        budget.touch(&set(&["old"]));
        for _ in 0..MODERATE_IDLE_TICKS - 1 {
            budget.touch(&set(&[]));
        }
        // This frame is the 600th since `old` was shown: still kept.
        budget.touch(&set(&["recent"]));
        let shown = set(&["now"]);
        assert_eq!(
            budget.trim(&mut textures, &shown, MemoryPressureLevel::Moderate),
            1,
            "only the never-shown picture and ones older than the limit go"
        );
        assert_eq!(names(&textures), ["now", "old", "recent"]);
        // One frame later `old` is over the limit.
        budget.touch(&shown);
        assert_eq!(
            budget.trim(&mut textures, &shown, MemoryPressureLevel::Moderate),
            1
        );
        assert_eq!(names(&textures), ["now", "recent"]);
        assert_eq!(budget.evictions(), 2);
    }

    #[test]
    fn critical_and_hidden_pressure_drop_everything_not_shown() {
        for level in [MemoryPressureLevel::Critical, MemoryPressureLevel::Hidden] {
            let mut budget = PictureBudget::default();
            let mut textures = cache(&["a", "b", "c", "d"]);
            // Recently shown does not matter.
            budget.touch(&set(&["a", "b", "c"]));
            let shown = set(&["b", "c"]);
            assert_eq!(budget.trim(&mut textures, &shown, level), 2, "{level:?}");
            assert_eq!(names(&textures), ["b", "c"], "{level:?}");
            assert_eq!(budget.evictions(), 2);
            // Nothing but shown pictures is left.
            assert_eq!(budget.trim(&mut textures, &shown, level), 0, "{level:?}");
        }
    }

    #[test]
    fn a_shown_picture_survives_every_level_whatever_its_age() {
        for level in [
            MemoryPressureLevel::Moderate,
            MemoryPressureLevel::Critical,
            MemoryPressureLevel::Hidden,
        ] {
            let mut budget = PictureBudget::default();
            budget.set_limit(Some(1));
            // Never touched, so the oldest there is, and over the limit.
            let mut textures = cache(&["a"]);
            assert_eq!(budget.trim(&mut textures, &set(&["a"]), level), 0);
            assert_eq!(names(&textures), ["a"], "{level:?}");
        }
    }

    #[test]
    fn a_trimmed_picture_forgets_its_recency() {
        let mut budget = PictureBudget::default();
        let mut textures = cache(&["a"]);
        budget.touch(&set(&["a"]));
        budget.trim(&mut textures, &set(&[]), MemoryPressureLevel::Critical);
        assert!(textures.is_empty());
        assert!(budget.last_shown.is_empty());
    }
}
