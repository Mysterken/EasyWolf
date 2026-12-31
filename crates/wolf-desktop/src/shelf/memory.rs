//! What the shelf remembers between runs: how the library shows (grid or list, the card size, the
//! column the list is ordered by) and where its window was. One small file in the library's own
//! folder.

use std::path::{Path, PathBuf};

use wolf_host_ui::{CARD_SIZE, LayoutMode, SlintLauncher, SortColumn};

/// The file, in the library's folder.
const FILE: &str = "launcher.ini";

/// How much of a remembered window has to be on a screen for it to be put back there, in
/// physical pixels: enough of the title bar to take hold of.
const GRIP: (i64, i64) = (120, 32);

/// Where the window was: its top left corner with the title bar, its inside, and whether it
/// filled the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Spot {
    pub(super) position: (i32, i32),
    pub(super) size: (u32, u32),
    pub(super) maximized: bool,
}

/// What the shelf remembers.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Memory {
    pub(super) list: bool,
    /// The width a card aims at; `None` for the usual one.
    pub(super) card_size: Option<f32>,
    pub(super) sort: (SortColumn, bool),
    pub(super) window: Option<Spot>,
}

impl Memory {
    fn file(root: &Path) -> PathBuf {
        root.join(FILE)
    }

    /// What the library at `root` remembers; a line that does not parse counts as not there.
    pub(super) fn load(root: &Path) -> Self {
        Self::parse(&std::fs::read_to_string(Self::file(root)).unwrap_or_default())
    }

    fn parse(text: &str) -> Self {
        let mut memory = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let numbers: Vec<i64> = value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect();
            match (key.trim(), numbers.as_slice()) {
                ("view", _) => memory.list = value.trim() == "list",
                ("card_size", _) => {
                    memory.card_size = value.trim().parse().ok().filter(|s: &f32| s.is_finite());
                }
                ("sort", [column, descending]) => {
                    memory.sort = (
                        SortColumn::from_index(i32::try_from(*column).unwrap_or(0)),
                        *descending != 0,
                    );
                }
                ("window", [x, y, width, height, maximized]) => {
                    memory.window = spot_of([*x, *y, *width, *height, *maximized]);
                }
                _ => {}
            }
        }
        memory
    }

    fn text(&self) -> String {
        use std::fmt::Write;
        let mut text = format!(
            "view={}\nsort={},{}\n",
            if self.list { "list" } else { "grid" },
            self.sort.0.index(),
            u8::from(self.sort.1),
        );
        // Writing to a string cannot fail.
        if let Some(size) = self.card_size {
            let _ = writeln!(text, "card_size={size:.0}");
        }
        if let Some(Spot {
            position: (x, y),
            size: (width, height),
            maximized,
        }) = self.window
        {
            let _ = writeln!(
                text,
                "window={x},{y},{width},{height},{}",
                u8::from(maximized)
            );
        }
        text
    }

    /// Writes what is remembered; a failure is logged, the shelf goes on.
    pub(super) fn save(&self, root: &Path) {
        let file = Self::file(root);
        if let Err(error) = std::fs::write(&file, self.text()) {
            log::warn!("{} could not be written: {error}", file.display());
        }
    }

    /// Shows the library as it was left.
    pub(super) fn show_on(&self, screen: &mut SlintLauncher) {
        if let Some(size) = self.card_size {
            screen.set_card_size(size);
        }
        screen.set_sort_order(self.sort.0, self.sort.1);
        if self.list {
            screen.set_layout_mode(LayoutMode::List);
        }
    }

    /// Takes how the library shows now.
    pub(super) fn take_from(&mut self, screen: &SlintLauncher) {
        self.list = screen.layout_mode() == LayoutMode::List;
        let size = screen.card_size().round();
        // The usual size is not written, so a stored size is always one the player chose.
        if self.card_size.is_some() || (size - CARD_SIZE).abs() >= 1.0 {
            self.card_size = Some(size);
        }
        self.sort = screen.sort_order();
    }
}

fn spot_of([x, y, width, height, maximized]: [i64; 5]) -> Option<Spot> {
    let position = (i32::try_from(x).ok()?, i32::try_from(y).ok()?);
    let size = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    (size.0 > 0 && size.1 > 0).then_some(Spot {
        position,
        size,
        maximized: maximized != 0,
    })
}

/// A screen's position and size.
pub(super) type Screen = ((i32, i32), (u32, u32));

/// Whether enough of the title bar of a window at `spot` is on one of `screens` (each its
/// position and size) to take hold of it.
pub(super) fn is_reachable(spot: Spot, screens: &[Screen]) -> bool {
    screens.iter().any(|&(at, size)| {
        let left = i64::from(spot.position.0).max(i64::from(at.0));
        let right = (i64::from(spot.position.0) + i64::from(spot.size.0))
            .min(i64::from(at.0) + i64::from(size.0));
        let top = i64::from(spot.position.1);
        let bar_on_screen =
            top >= i64::from(at.1) - 8 && top + GRIP.1 <= i64::from(at.1) + i64::from(size.1);
        right - left >= GRIP.0 && bar_on_screen
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn what_is_remembered_reads_back() {
        let memory = Memory {
            list: true,
            card_size: Some(212.0),
            sort: (SortColumn::LastPlayed, true),
            window: Some(Spot {
                position: (-1900, 40),
                size: (1200, 700),
                maximized: false,
            }),
        };
        assert_eq!(Memory::parse(&memory.text()), memory);
        assert_eq!(
            Memory::parse("window=1,2\nsort=x\nnonsense"),
            Memory::default()
        );
    }

    #[test]
    fn a_size_is_stored_only_once_the_player_has_chosen_one() {
        let mut screen = SlintLauncher::new();
        screen.set_desktop("Ctrl+F");
        let mut memory = Memory::default();
        memory.take_from(&screen);
        assert_eq!(memory.card_size, None);
        // The usual size of before, chosen with the slider, stays.
        let chosen = Memory::parse("card_size=150\n");
        chosen.show_on(&mut screen);
        assert!((screen.card_size() - 150.0).abs() < 0.5);
    }

    #[test]
    fn a_window_on_no_screen_is_not_put_back() {
        let screens = [((0, 0), (1920, 1080)), ((1920, 0), (1280, 1024))];
        let at = |x, y| Spot {
            position: (x, y),
            size: (1000, 700),
            maximized: false,
        };
        assert!(is_reachable(at(10, 10), &screens));
        assert!(is_reachable(at(2500, 100), &screens), "the second screen");
        assert!(is_reachable(at(-8, -8), &screens), "a maximised frame");
        assert!(!is_reachable(at(5000, 10), &screens), "that screen is gone");
        assert!(!is_reachable(at(10, 2000), &screens));
        assert!(
            !is_reachable(at(10, -300), &screens),
            "the title bar is above"
        );
        assert!(!is_reachable(at(-950, 10), &screens), "too little to hold");
    }
}
