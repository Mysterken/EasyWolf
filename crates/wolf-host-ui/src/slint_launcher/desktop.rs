//! What only a computer's library has ([`SlintLauncher::set_desktop`]): the selection a click
//! makes, the sections of the sidebar, the card size and the sorted list.

use std::cmp::Ordering;
use wolf_text::tr;

use wolf_host::calendar::Civil;
#[cfg(not(target_arch = "wasm32"))]
use wolf_host::library::not_found_label;

use super::*;

/// The sidebar's sections.
const RECENT: i32 = 1;
const FAVORITES: i32 = 2;

/// The narrowest and widest a card is aimed at, in logical pixels.
pub const CARD_SIZES: (f32, f32) = (80.0, 260.0);
/// The size the cards of a computer's library aim at until the player moves the slider.
pub const CARD_SIZE: f32 = 115.0;

/// A column of the list that orders the games.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortColumn {
    /// The title.
    #[default]
    Name,
    /// When the game was last played.
    LastPlayed,
    /// How many saves it has.
    Saves,
    /// The editor version it was made with.
    Engine,
    /// Where it is.
    Location,
}

impl SortColumn {
    const ALL: [Self; 5] = [
        Self::Name,
        Self::LastPlayed,
        Self::Saves,
        Self::Engine,
        Self::Location,
    ];

    /// The column at `index` of the header, the first when there is none there.
    pub fn from_index(index: i32) -> Self {
        usize::try_from(index)
            .ok()
            .and_then(|at| Self::ALL.get(at).copied())
            .unwrap_or_default()
    }

    /// The place of the column in the header.
    pub const fn index(self) -> i32 {
        self as i32
    }
}

/// What the view shows that the cards are rebuilt for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct View {
    section: i32,
    column: i32,
    descending: bool,
    list: bool,
}

/// "today", "3 days ago": when a game was last played, `now` and `then` in seconds since the
/// Unix epoch.
pub(super) fn played_text(then: Option<u64>, now: u64) -> String {
    let Some(then) = then else {
        return tr::library_played_never().to_owned();
    };
    let ago = now.saturating_sub(then);
    match ago {
        0..60 => tr::library_just_now().to_owned(),
        60..3_600 => tr::library_minutes_ago(ago / 60),
        3_600..86_400 => tr::library_hours_ago(ago / 3_600),
        86_400..172_800 => tr::library_yesterday().to_owned(),
        172_800..2_592_000 => tr::library_days_ago(ago / 86_400),
        _ => Civil::from_unix(i64::try_from(then).unwrap_or_default(), 0).date(),
    }
}

impl SlintLauncher {
    /// The line under the selected game's title.
    pub(super) fn details_line(game: &Game, played: &str) -> String {
        let path = &game.path;
        // A browser keeps no folders, so no game of its library can be missing.
        #[cfg(not(target_arch = "wasm32"))]
        if game.engine == not_found_label() {
            return format!("{}  \u{2022}  {path}", tr::library_folder_not_found());
        }
        let played = if game.last_played.is_none() {
            tr::library_never_played().to_owned()
        } else {
            tr::library_last_played_at(played.to_lowercase())
        };
        let saves = tr::library_details_saves(game.saves as usize);
        format!("{played}  \u{2022}  {saves}  \u{2022}  {path}")
    }

    pub(super) fn view(&self) -> View {
        View {
            section: self.ui.get_section(),
            column: self.ui.get_sort_column(),
            descending: self.ui.get_sort_descending(),
            list: self.ui.get_layout_mode() == 1,
        }
    }

    /// Takes the selection a click made on a card.
    pub(super) fn sync_selection(&mut self) {
        if self.desktop {
            self.focused = self.ui.get_focused_index();
        }
    }

    /// The games of the section and search chosen, in order.
    pub(super) fn desktop_order(&self) -> Vec<(usize, &Game)> {
        let view = self.view();
        let needle = self.shown_query.to_lowercase();
        let mut shown: Vec<(usize, &Game)> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, game)| match view.section {
                RECENT => game.last_played.is_some(),
                FAVORITES => game.favorite,
                _ => true,
            })
            .filter(|(_, game)| needle.is_empty() || game.title.to_lowercase().contains(&needle))
            .collect();
        let title = |a: &(usize, &Game), b: &(usize, &Game)| {
            a.1.title
                .to_lowercase()
                .cmp(&b.1.title.to_lowercase())
                .then(a.0.cmp(&b.0))
        };
        // The covers of "Recent" are in the order of play; the list is in the column's.
        if view.section == RECENT && !view.list {
            shown.sort_by(|a, b| {
                b.1.last_played
                    .cmp(&a.1.last_played)
                    .then_with(|| title(a, b))
            });
            return shown;
        }
        let column = SortColumn::from_index(view.column);
        shown.sort_by(|a, b| {
            let by_column = match column {
                SortColumn::Name => Ordering::Equal,
                SortColumn::LastPlayed => a.1.last_played.cmp(&b.1.last_played),
                SortColumn::Saves => a.1.saves.cmp(&b.1.saves),
                SortColumn::Engine => a.1.engine.cmp(&b.1.engine),
                SortColumn::Location => a.1.path.to_lowercase().cmp(&b.1.path.to_lowercase()),
            };
            let order = by_column.then_with(|| title(a, b));
            if view.descending {
                order.reverse()
            } else {
                order
            }
        });
        shown
    }

    /// Selects the game that was selected before the cards changed, else the first.
    pub(super) fn keep_selection(&mut self, before: Option<usize>) {
        let games = self.ui.get_games();
        let count = slint::Model::row_count(&games);
        let row = (0..count)
            .find(|row| {
                slint::Model::row_data(&games, *row).and_then(|game| place(game.id)) == before
            })
            .or_else(|| (count > 0).then_some(0));
        self.focused = row.map_or(-1, index);
        self.ui.set_focused_index(self.focused);
        self.ui.invoke_reveal_card(self.focused);
    }

    /// The place in the library of the selected game.
    pub fn selected_game(&self) -> Option<usize> {
        let games = self.ui.get_games();
        let row = usize::try_from(self.ui.get_focused_index()).ok()?;
        place(slint::Model::row_data(&games, row)?.id)
    }

    /// The width a card aims at, in logical pixels.
    pub fn card_size(&self) -> f32 {
        self.ui.get_card_size()
    }

    /// Aims the cards at `size` logical pixels, kept within [`CARD_SIZES`].
    pub fn set_card_size(&mut self, size: f32) {
        self.ui
            .set_card_size(size.clamp(CARD_SIZES.0, CARD_SIZES.1));
        self.fresh = true;
    }

    /// The column that orders the list, and whether from the last to the first.
    pub fn sort_order(&self) -> (SortColumn, bool) {
        (
            SortColumn::from_index(self.ui.get_sort_column()),
            self.ui.get_sort_descending(),
        )
    }

    /// Orders the list by `column`.
    pub fn set_sort_order(&mut self, column: SortColumn, descending: bool) {
        self.ui.set_sort_column(column.index());
        self.ui.set_sort_descending(descending);
        self.apply_search();
    }

    /// The titles of the cards shown, in order.
    pub fn shown_titles(&self) -> Vec<String> {
        self.shown_games()
            .into_iter()
            .filter_map(|at| self.games.get(at).map(|game| game.title.clone()))
            .collect()
    }

    /// Where the header of `column` of the list is, in window pixels.
    pub fn header_spot(&self, column: SortColumn) -> (i32, i32) {
        let spot = self.ui.invoke_header_spot(column.index());
        #[allow(clippy::cast_possible_truncation)]
        let at = |logical: f32| (logical * self.scale).round() as i32;
        (at(spot.x), at(spot.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn when_a_game_was_played_is_said_in_words() {
        let now = 1_800_000_000;
        assert_eq!(played_text(None, now), "Never");
        assert_eq!(played_text(Some(now - 5), now), "Just now");
        assert_eq!(played_text(Some(now - 7_200), now), "2 h ago");
        assert_eq!(played_text(Some(now - 90_000), now), "Yesterday");
        assert_eq!(played_text(Some(now - 5 * 86_400), now), "5 days ago");
        assert_eq!(played_text(Some(0), now), "1970-01-01");
    }
}
