//! The categorized list of targets a key picker offers, and its live filter.
//!
//! The touch layout editor's `+ Add` and `Bind Target` pickers and the Gamepad Remapping
//! `+ Add Key` picker show the same groups in the same order, so a player finds a key in the same
//! place everywhere: the game's own keys first, then the core actions, the common keys, letters,
//! digits, function keys and, tucked at the bottom, the WOLF pad buttons `P1` to `P15`.

use super::ControlTarget;
use crate::pack_config::parse_dik_name;
use wolf_text::tr;

/// A group of the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetCategory {
    /// The keys the game's controls scan found.
    Game,
    /// Confirm, Cancel, Sub, Dash, Fast-Forward and Settings.
    Core,
    /// Space, Enter, Escape, Tab, Ctrl, Shift and Alt.
    Common,
    /// The letters `A` to `Z`.
    Letters,
    /// The digits `0` to `9`.
    Numbers,
    /// The function keys `F1` to `F12`.
    Function,
    /// The WOLF pad buttons `P1` to `P15`.
    Pad,
}

/// The names of the common keys, in the order the picker shows them.
const COMMON_KEYS: [&str; 7] = ["Space", "Enter", "Escape", "Tab", "LCtrl", "LShift", "LAlt"];

impl TargetCategory {
    /// Every group, in the order the picker shows them.
    pub const ALL: [Self; 7] = [
        Self::Game,
        Self::Core,
        Self::Common,
        Self::Letters,
        Self::Numbers,
        Self::Function,
        Self::Pad,
    ];

    /// The text of the group's tab: `Game`, `Core`, `Common`, `A–Z`, `0–9`, `F1–F12`, `Pad`.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Game => tr::editor_tab_game(),
            Self::Core => tr::editor_tab_core(),
            Self::Common => tr::editor_tab_common(),
            Self::Letters => "A–Z",
            Self::Numbers => "0–9",
            Self::Function => "F1–F12",
            Self::Pad => tr::editor_tab_pad(),
        }
    }

    /// The group's section header.
    pub fn title(self) -> &'static str {
        match self {
            Self::Game => tr::messages_game_keys(),
            Self::Core => tr::messages_core_actions(),
            Self::Common => tr::messages_common_keys(),
            Self::Letters => tr::messages_letters_a_z(),
            Self::Numbers => tr::messages_numbers_0_9(),
            Self::Function => tr::messages_function_keys_f1_f12(),
            Self::Pad => tr::messages_wolf_pad_p1_p15(),
        }
    }

    /// The targets of the group, not counting the game's own keys (which are the caller's).
    fn fixed_targets(self) -> Vec<ControlTarget> {
        let keys = |names: &mut dyn Iterator<Item = String>| -> Vec<ControlTarget> {
            names
                .filter_map(|name| parse_dik_name(&name).map(ControlTarget::Dik))
                .collect()
        };
        match self {
            Self::Game => Vec::new(),
            Self::Core => ControlTarget::CORE.to_vec(),
            Self::Common => keys(&mut COMMON_KEYS.iter().map(|name| (*name).to_owned())),
            Self::Letters => keys(&mut ('A'..='Z').map(String::from)),
            Self::Numbers => keys(&mut ('0'..='9').map(String::from)),
            Self::Function => keys(&mut (1..=12).map(|n| format!("F{n}"))),
            Self::Pad => (1..=super::MAX_PAD_BUTTON)
                .map(ControlTarget::Pad)
                .collect(),
        }
    }
}

/// One group of the picker with the targets it lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogGroup {
    /// Which group.
    pub category: TargetCategory,
    /// Its targets, in the order the picker shows them.
    pub targets: Vec<ControlTarget>,
}

impl ControlTarget {
    /// Every target a picker offers, in groups ([`TargetCategory::ALL`] order). `game_keys` are the
    /// game's own keys: the first group, left out when none is valid. A target is listed in the
    /// first group that has it only, so a game key is not offered again among the common keys.
    pub fn catalog(game_keys: &[Self]) -> Vec<CatalogGroup> {
        let mut listed: Vec<Self> = Vec::new();
        let mut groups = Vec::new();
        for category in TargetCategory::ALL {
            let candidates = match category {
                TargetCategory::Game => game_keys.to_vec(),
                _ => category.fixed_targets(),
            };
            let targets: Vec<Self> = candidates
                .into_iter()
                .filter(|target| target.is_valid() && !listed.contains(target))
                .fold(Vec::new(), |mut kept, target| {
                    if !kept.contains(&target) {
                        kept.push(target);
                    }
                    kept
                });
            listed.extend(&targets);
            if !targets.is_empty() {
                groups.push(CatalogGroup { category, targets });
            }
        }
        groups
    }

    /// The catalog narrowed to the targets that [`Self::matches_query`] `query`, the groups left
    /// with nothing dropped. An empty query keeps everything.
    pub fn filter_catalog(game_keys: &[Self], query: &str) -> Vec<CatalogGroup> {
        Self::catalog(game_keys)
            .into_iter()
            .filter_map(|group| {
                let targets: Vec<Self> = group
                    .targets
                    .into_iter()
                    .filter(|target| target.matches_query(query))
                    .collect();
                (!targets.is_empty()).then_some(CatalogGroup {
                    category: group.category,
                    targets,
                })
            })
            .collect()
    }

    /// The first target the filtered catalog lists: what pressing Enter on a query picks.
    pub fn first_match(game_keys: &[Self], query: &str) -> Option<Self> {
        Self::filter_catalog(game_keys, query)
            .into_iter()
            .find_map(|group| group.targets.first().copied())
    }

    /// Whether the target answers a typed `query`, in any letter case: the query is part of its
    /// display name (`Key LCtrl`), its short label (`Dash`, `P7`) or its key string (`space`,
    /// `f5`). A blank query matches every target.
    pub fn matches_query(&self, query: &str) -> bool {
        let query = query.trim().to_ascii_lowercase();
        query.is_empty()
            || [self.display_name(), self.short_label(), self.to_key_str()]
                .iter()
                .any(|text| text.to_ascii_lowercase().contains(&query))
    }
}

/// What a key picker holds while it is up: the category tab that is open and the query typed in its
/// "Type or press key..." box. The front end keeps one and asks it for the chips to draw.
///
/// With no query the open tab's group is listed; with one, every match of every group is, in the
/// catalog's order, and no tab is open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyPicker {
    tab: usize,
    query: String,
}

impl KeyPicker {
    /// The most characters the query takes.
    pub const MAX_QUERY_CHARS: usize = 16;

    /// The text typed so far.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether a query narrows the chips.
    pub fn has_query(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Opens tab `at`; one past the last is the last.
    pub fn select_tab(&mut self, at: usize) {
        self.tab = at;
    }

    /// Adds printable characters to the query, up to [`Self::MAX_QUERY_CHARS`]; a typed query
    /// starts over on the first tab once it is cleared again.
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            if self.query.chars().count() < Self::MAX_QUERY_CHARS {
                self.query.push(c);
            }
        }
        self.tab = 0;
    }

    /// Takes the last character off the query. True when there was one.
    pub fn backspace(&mut self) -> bool {
        self.tab = 0;
        self.query.pop().is_some()
    }

    /// The groups that answer the picker: the tabs when no query is typed, else the matches.
    fn groups(&self, game_keys: &[ControlTarget]) -> Vec<CatalogGroup> {
        ControlTarget::filter_catalog(game_keys, &self.query)
    }

    /// The tabs to draw, in order; none while a query is typed.
    pub fn tabs(&self, game_keys: &[ControlTarget]) -> Vec<TargetCategory> {
        if self.has_query() {
            return Vec::new();
        }
        self.groups(game_keys)
            .into_iter()
            .map(|group| group.category)
            .collect()
    }

    /// The tab that is open, from 0, held inside the tabs there are.
    pub fn open_tab(&self, game_keys: &[ControlTarget]) -> usize {
        self.tab.min(self.tabs(game_keys).len().saturating_sub(1))
    }

    /// The chips to draw: the open tab's targets, or every match of the query.
    pub fn chips(&self, game_keys: &[ControlTarget]) -> Vec<ControlTarget> {
        let groups = self.groups(game_keys);
        if self.has_query() {
            return groups.into_iter().flat_map(|group| group.targets).collect();
        }
        let open = self.open_tab(game_keys);
        groups
            .into_iter()
            .nth(open)
            .map(|group| group.targets)
            .unwrap_or_default()
    }

    /// What Enter picks: the first chip.
    pub fn first_chip(&self, game_keys: &[ControlTarget]) -> Option<ControlTarget> {
        self.chips(game_keys).first().copied()
    }
}
