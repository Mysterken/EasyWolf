//! The game list: search, labels and items, the rebuilt lists, and the theme and scale
//! the list is drawn with.

use super::*;

impl SlintLauncher {
    /// Shows the cards the search field's text selects, in the order chosen, when either changed.
    pub(super) fn apply_search(&mut self) {
        self.sync_selection();
        let view = self.view();
        let viewed = self.desktop && view != self.shown_view;
        let typed = self.ui.get_search_text().to_string();
        let sort = self.ui.get_sort_mode();
        let favorites_only = self.ui.get_favorites_only();
        if viewed
            || typed != self.shown_query
            || sort != self.shown_sort
            || favorites_only != self.shown_favorites_only
        {
            self.shown_query = typed;
            self.shown_sort = sort;
            self.shown_favorites_only = favorites_only;
            self.rebuild_games();
        }
    }

    /// `text` as the component shows it: itself when Slint's glyphs draw it, else an image of it.
    pub(super) fn label(&self, text: &str, logical_size: f32, color: Color) -> Label {
        if is_embedded_text(text) || !art_draws(text, self.font.as_deref()) {
            return Label {
                text: SharedString::from(text),
                art: Image::default(),
                has_art: false,
            };
        }
        let cells = cell_scale_for(logical_size, self.scale, self.font.is_some());
        Label {
            text: SharedString::from(text),
            art: text_art(text, self.font.as_deref(), cells, color),
            has_art: true,
        }
    }

    /// The component's item for game `at` of the list, its title drawn for `title_size` pixels.
    pub(super) fn game_item(&self, at: usize, game: &Game, title_size: f32) -> GameItem {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let played = super::desktop::played_text(game.last_played, now);
        let last_played = match game.last_played {
            Some(_) => format!("Last played {}", played.to_lowercase()),
            None => "Never played".to_owned(),
        };
        let (played, details) = if self.desktop {
            let details = Self::details_line(game, &played);
            (played, details)
        } else {
            (String::new(), String::new())
        };
        GameItem {
            location: SharedString::from(shortened(&game.path)),
            last_played: SharedString::from(last_played),
            played: SharedString::from(played),
            details: SharedString::from(details),
            id: index(at),
            title: self.label(&game.title, title_size, self.text_color()),
            source_label: SharedString::from(game.source_label),
            path: SharedString::from(game.path.as_str()),
            engine_label: SharedString::from(if game.engine.is_empty() {
                "WOLF RPG"
            } else {
                game.engine.as_str()
            }),
            version_label: SharedString::from(game.version.as_deref().unwrap_or_default()),
            controls_label: SharedString::from(
                self.controls
                    .get(&game.slug)
                    .map(String::as_str)
                    .unwrap_or_default(),
            ),
            saves_count: i32::try_from(game.saves).unwrap_or(i32::MAX),
            patches_count: i32::try_from(game.patches).unwrap_or(i32::MAX),
            has_icon: game.icon.is_some(),
            icon: game.icon.clone().unwrap_or_default(),
            accent: slint::Color::from_rgb_u8(game.accent.r, game.accent.g, game.accent.b),
            remove_note: SharedString::from(game.remove_note.as_str()),
            is_installable: game.installable,
            is_favorite: game.favorite,
            is_new: game.is_new,
        }
    }

    /// Makes `game` the one the game sheet is about, so that its header (icon, title, path) and its
    /// badges are right however the sheet came up: from the card's menu, or straight to its saves
    /// or its patches.
    pub(super) fn set_action_game(&mut self, game: usize) {
        if let Some(shown) = self.games.get(game) {
            let item = self.game_item(game, shown, 19.0);
            self.ui.set_action_item(item);
        }
    }

    /// Shows the game sheet's game again with the counts it has now, while the sheet is up.
    pub(super) fn refresh_action_game(&mut self) {
        let ui = &self.ui;
        let up = ui.get_action_open()
            || ui.get_edit_open()
            || ui.get_saves_game() >= 0
            || ui.get_patches_game() >= 0;
        if let Some(game) = place(ui.get_action_item().id).filter(|_| up) {
            self.set_action_game(game);
        }
    }

    /// The cards the search selects, in the order chosen, in the component. Each card keeps the
    /// place of its game in the library as its id, so that a tap on a sorted card reaches that game.
    pub(super) fn rebuild_games(&mut self) {
        if self.desktop {
            self.rebuild_for_desktop();
            return;
        }
        let needle = self.shown_query.to_lowercase();
        let mode = LauncherSortMode::from_index(self.ui.get_sort_mode());
        self.shown_sort = self.ui.get_sort_mode();
        let favorites_only = self.ui.get_favorites_only();
        self.shown_favorites_only = favorites_only;
        let mut shown: Vec<(usize, &Game)> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, game)| !favorites_only || game.favorite)
            .filter(|(_, game)| needle.is_empty() || game.title.to_lowercase().contains(&needle))
            .collect();
        let by_title = |a: &(usize, &Game), b: &(usize, &Game)| {
            a.1.title
                .to_lowercase()
                .cmp(&b.1.title.to_lowercase())
                .then(a.0.cmp(&b.0))
        };
        match mode {
            LauncherSortMode::TitleAsc => shown.sort_by(by_title),
            LauncherSortMode::TitleDesc => shown.sort_by(|a, b| by_title(b, a)),
            LauncherSortMode::MostSaves => {
                shown.sort_by(|a, b| b.1.saves.cmp(&a.1.saves).then_with(|| by_title(a, b)));
            }
            LauncherSortMode::MostPatches => {
                shown.sort_by(|a, b| b.1.patches.cmp(&a.1.patches).then_with(|| by_title(a, b)));
            }
            LauncherSortMode::FavoritesFirst => {
                shown.sort_by(|a, b| b.1.favorite.cmp(&a.1.favorite).then_with(|| by_title(a, b)));
            }
            // The last started first; a game never started has none, which sorts below any.
            LauncherSortMode::RecentlyPlayed => {
                shown.sort_by(|a, b| {
                    b.1.last_played
                        .cmp(&a.1.last_played)
                        .then_with(|| by_title(a, b))
                });
            }
        }
        let items: Vec<GameItem> = shown
            .into_iter()
            .map(|(at, game)| self.game_item(at, game, 15.0))
            .collect();
        self.ui.set_games(ModelRc::new(VecModel::from(items)));
        self.keep_focus();
        self.refresh_action_game();
        self.fresh = true;
    }

    /// [`Self::rebuild_games`] on a computer: the section chosen, the column's order, and the
    /// selection kept on its game.
    fn rebuild_for_desktop(&mut self) {
        let selected = self.selected_game();
        self.shown_view = self.view();
        let items: Vec<GameItem> = self
            .desktop_order()
            .into_iter()
            .map(|(at, game)| self.game_item(at, game, 15.0))
            .collect();
        self.ui.set_games(ModelRc::new(VecModel::from(items)));
        self.leave_update();
        self.keep_selection(selected);
        self.refresh_action_game();
        self.fresh = true;
    }

    /// The patch rows of the sheet, in the component.
    pub(super) fn rebuild_patches(&mut self) {
        let items: Vec<PatchItem> = self
            .patches
            .iter()
            .enumerate()
            .map(|(at, patch)| PatchItem {
                id: index(at),
                name: self.label(&patch.name, 14.0, self.text_color()),
                enabled: patch.enabled,
                order: index(at),
            })
            .collect();
        self.ui.set_patch_items(ModelRc::new(VecModel::from(items)));
        self.fresh = true;
    }

    /// Rasterizes the text that needs it again, after the scale or the face changed.
    pub(super) fn rebuild_texts(&mut self) {
        self.rebuild_games();
        self.rebuild_patches();
        let import = self.texts.import_title.clone();
        self.ui
            .set_import_title(self.label(&import, 15.0, self.text_color()));
        let message = self.texts.message.clone();
        self.ui.set_message(self.label(&message, 13.0, WHITE));
        let ask = self.texts.confirm_saves_title.clone();
        self.ui
            .set_confirm_saves_title(self.label(&ask, 17.0, self.text_color()));
        let duplicate = self.texts.duplicate_message.clone();
        self.ui
            .set_duplicate_message(self.label(&duplicate, 13.0, self.text_color()));
        // The cards a sheet was opened for keep the title they had; they are shown again.
        let mut action = self.ui.get_action_item();
        if let Some(game) = place(action.id).and_then(|at| self.games.get(at)) {
            action.title = self.label(&game.title, 19.0, self.text_color());
            self.ui.set_action_item(action);
        }
        let mut confirm = self.ui.get_confirm_item();
        if let Some(game) = place(confirm.id).and_then(|at| self.games.get(at)) {
            confirm.title = self.label(&game.title, 19.0, self.text_color());
            self.ui.set_confirm_item(confirm);
        }
    }

    // ----- theme -----

    /// The color of the main text in the theme shown.
    pub(super) fn text_color(&self) -> Color {
        if self.theme.is_light(self.system_light) {
            LIGHT_TEXT_COLOR
        } else {
            TEXT_COLOR
        }
    }

    /// Takes `mode` as the player's theme and, if the palette it gives differs from the one shown,
    /// applies it and rasterizes the text again in its color.
    pub fn set_theme(&mut self, mode: ThemeMode) {
        self.theme = mode;
        self.apply_theme();
    }

    /// Tells the launcher whether the system asks for the light theme (`None` when the window
    /// cannot say), for a player whose theme is the system's.
    pub fn set_system_light(&mut self, light: Option<bool>) {
        self.system_light = light;
        self.apply_theme();
    }

    pub(super) fn apply_theme(&mut self) {
        let light = self.theme.is_light(self.system_light);
        let pal = self.ui.global::<Pal>();
        if pal.get_light() != light {
            pal.set_light(light);
            self.rebuild_texts();
            self.fresh = true;
        }
    }

    // ----- window -----

    /// Takes `ui_scale` as the player's interface size and, if the window has a size and the
    /// scale it gives differs, applies it.
    pub fn set_ui_scale(&mut self, ui_scale: f32) {
        self.ui_scale = ui_scale;
        if self.buffer.is_empty() {
            return;
        }
        let scale = scale_for(self.size.0, self.size.1, ui_scale);
        if (scale - self.scale).abs() > f32::EPSILON {
            self.apply_scale(scale);
        }
    }

    /// Makes `scale` the factor the launcher is laid out at, and sizes the window again: a scale
    /// factor alone leaves the root window's logical size and the renderer's as they were.
    pub(super) fn apply_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.ui.global::<Env>().set_px_scale(scale);
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window
            .set_size(PhysicalSize::new(self.size.0, self.size.1));
        self.rebuild_texts();
        self.fresh = true;
    }
}

/// The color of the main text, baked into the images of text rasterized here, in the dark theme
/// and in the light one.
pub(super) const TEXT_COLOR: Color = Color::rgba(0xf8, 0xfa, 0xfc, 255);

pub(super) const LIGHT_TEXT_COLOR: Color = Color::rgba(0x11, 0x13, 0x18, 255);

/// White, for the text on the message strip.
pub(super) const WHITE: Color = Color::rgba(255, 255, 255, 255);

/// `path` with its folders left out from the front until it is short enough for one line: the end
/// is what tells one game from another.
fn shortened(path: &str) -> String {
    const LONGEST: usize = 44;
    let mut rest = path;
    while rest.chars().count() > LONGEST {
        let Some((at, _)) = rest
            .char_indices()
            .skip(1)
            .find(|(_, c)| matches!(c, '/' | '\\'))
        else {
            break;
        };
        rest = &rest[at..];
    }
    if rest.len() < path.len() {
        format!("\u{2026}{rest}")
    } else {
        path.to_owned()
    }
}
