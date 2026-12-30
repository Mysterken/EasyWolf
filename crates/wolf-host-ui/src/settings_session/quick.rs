//! The session's side of the quick bar island ([`crate::quick_bar`]): when it shows, the
//! touches it takes, the keys it holds for the game, and its drawing on the layer.

use wolf_core::{InputSnapshot, QuickKey};
use wolf_host::engine::EngineHost;

use super::play_panel::PlayPanelKind;
use super::{HudBounds, SettingsSession};
use crate::quick_bar::{QuickBar, QuickBarLayout, QuickBarStamp, QuickButton, QuickRelease};
use crate::slint_overlay::island_scale;

impl SettingsSession {
    /// The game's own keys the island offers besides Ctrl and Sub, from the controls scan
    /// ([`wolf_core::KeyRequirements::suggested_quick_keys`]).
    pub fn set_quick_keys(&mut self, keys: Vec<QuickKey>) {
        self.quick_bar.set_game_keys(keys);
    }

    /// Whether the front end shows the island now: off over the library or while the game asks
    /// for text, on in a game. It shows only while the player's "Quick Actions" setting is on too.
    /// Hiding it lets go of every key it held. Off until the front end says otherwise.
    pub fn set_quick_bar_visible(&mut self, visible: bool) {
        self.quick_bar_visible = visible;
        if !visible {
            self.quick_bar.release_all();
        }
    }

    /// Whether the island shows: the policy allows it, the front end shows it, the player's setting
    /// is on, and the modal is closed.
    pub fn quick_bar_shown(&self) -> bool {
        self.quick_bar.is_enabled()
            && self.policy.quick_bar_enabled()
            && self.quick_bar_visible
            && self.settings.quick_bar
            && !self.is_open()
    }

    /// The island.
    pub fn quick_bar(&self) -> &QuickBar {
        &self.quick_bar
    }

    /// Where the island is in a `width` x `height` window.
    pub fn quick_bar_layout(&self, width: u32, height: u32) -> QuickBarLayout {
        self.quick_bar.layout(
            width,
            height,
            island_scale(width, height, self.settings.ui_scale),
            island_scale(width, height, 1.0),
        )
    }

    /// How far down from a window's top edge the camera hole and the closed island reach.
    pub fn quick_bar_closed_height(&self, width: u32, height: u32) -> u32 {
        self.quick_bar
            .closed_height(island_scale(width, height, self.settings.ui_scale))
    }

    /// How far down from a window's top edge a mouse pointer calls up the island: the height
    /// of the open island.
    pub fn quick_bar_reveal_height(&self, width: u32, height: u32) -> u32 {
        crate::quick_bar::open_height(island_scale(width, height, self.settings.ui_scale))
    }

    /// Takes the height of a camera cutout or system bar at the window's top, in window pixels.
    pub fn set_safe_top(&mut self, pixels: u32) {
        self.quick_bar.set_safe_top(pixels);
    }

    /// A finger `id` pressed at window pixel `(x, y)` of a `width` x `height` window. True when
    /// the island took it (the game must not see it). A key's action holds its key until
    /// [`Self::quick_bar_release`]; everything else happens when the finger lifts.
    pub fn quick_bar_press(&mut self, id: u64, x: i32, y: i32, width: u32, height: u32) -> bool {
        if !self.quick_bar_shown() {
            return false;
        }
        let layout = self.quick_bar_layout(width, height);
        if self.quick_bar.press(id, x, y, &layout).is_none() {
            return false;
        }
        self.quick_bar_window = (width, height);
        true
    }

    /// The finger `id` moved to window pixel `(x, y)`: it may pull the island open, push it
    /// closed or scroll its row. True when the finger is the island's.
    pub fn quick_bar_move(&mut self, id: u64, x: i32, y: i32) -> bool {
        let (width, height) = self.quick_bar_window;
        let layout = self.quick_bar_layout(width, height);
        self.quick_bar.moved(id, x, y, &layout)
    }

    /// The mouse is at window pixel `(x, y)` of a `width` x `height` window, or `None` when it
    /// left; the island lights what it points at. True when the picture changed.
    pub fn quick_bar_hover(&mut self, at: Option<(i32, i32)>, width: u32, height: u32) -> bool {
        if !self.quick_bar_shown() {
            return false;
        }
        let layout = self.quick_bar_layout(width, height);
        self.quick_bar.hover(at, &layout)
    }

    /// The finger `id` was let go. True when it was on the island (the game never saw its
    /// press). A tapped action happens now.
    pub fn quick_bar_release(&mut self, id: u64) -> bool {
        let (width, height) = self.quick_bar_window;
        let layout = self.quick_bar_layout(width, height);
        let Some(released) = self.quick_bar.release(id, &layout) else {
            return false;
        };
        let QuickRelease::Tapped(button) = released else {
            return true;
        };
        match button {
            QuickButton::Settings => {
                self.quick_bar.set_expanded(false);
                self.open();
            }
            QuickButton::Save => {
                self.quick_bar.set_expanded(false);
                self.open_panel(PlayPanelKind::SaveAnywhere);
            }
            QuickButton::Messages => {
                self.quick_bar.set_expanded(false);
                self.open_panel(PlayPanelKind::Messages);
            }
            QuickButton::FastForward => {
                // Not saved, so nothing to report; the host reads it each frame.
                self.settings.fast_forward_latch = !self.settings.fast_forward_latch;
                self.revision += 1;
            }
            QuickButton::Key(_) => {}
        }
        true
    }

    /// Lets go of every finger on the island: the touches were taken back by the system, or the
    /// window lost the focus.
    pub fn quick_bar_release_all(&mut self) {
        self.quick_bar.release_all();
    }

    /// The keys the island holds now, for the front end to add to the game's input: Left Ctrl, Sub
    /// with Left Shift, a keyboard key or a pad button. Nothing while the island does not show.
    pub fn quick_bar_input(&self) -> InputSnapshot {
        if self.quick_bar_shown() {
            self.quick_bar.input()
        } else {
            InputSnapshot::default()
        }
    }

    /// Adds the keys the island holds ([`Self::quick_bar_input`]) to `input`, the game's input from
    /// the front end's own keys and pointers.
    pub fn add_quick_bar_input(&self, input: &mut InputSnapshot) {
        let held = self.quick_bar_input();
        input.up |= held.up;
        input.down |= held.down;
        input.left |= held.left;
        input.right |= held.right;
        input.action |= held.action;
        input.cancel |= held.cancel;
        input.run |= held.run;
        input.sub |= held.sub;
        input.keys = input.keys.union(&held.keys);
        input.pad_buttons |= held.pad_buttons;
    }

    /// The island's layout and stamp in a `width` x `height` window, when it is to be drawn: it
    /// shows, and no developer panel covers the game.
    pub(super) fn quick_bar_region(
        &self,
        width: u32,
        height: u32,
        host: Option<&EngineHost>,
    ) -> Option<(QuickBarLayout, QuickBarStamp)> {
        if !self.quick_bar_shown() || host.is_some_and(|host| host.hud.is_open()) {
            return None;
        }
        let layout = self.quick_bar_layout(width, height);
        let stamp = QuickBarStamp {
            window: (width, height),
            scale: layout.scale.to_bits(),
            fast_forward: self.settings.fast_forward_latch,
            revision: self.quick_bar.revision(),
            font: self.font_generation,
        };
        Some((layout, stamp))
    }

    /// Draws the island as the only thing on the layer; nothing is drawn or uploaded while the layer
    /// already holds this picture of it.
    pub(super) fn compose_quick_bar_alone(
        &mut self,
        width: u32,
        height: u32,
        layout: &QuickBarLayout,
        stamp: QuickBarStamp,
    ) {
        let alone = Some((stamp, true));
        if self.quick_bar_drawn == alone && self.layer.size() == (width, height) {
            return;
        }
        let quick_bar = &mut self.quick_bar;
        let face = self.font.as_deref();
        self.layer
            .update_slice(width, height, &[layout.bounds], |pixels| {
                quick_bar.blend_onto(pixels, width, layout, stamp, face);
            });
        self.quick_bar_drawn = alone.filter(|_| self.layer.size() == (width, height));
    }
}

/// Whether the quick bar, when there is one, has no pixel in common with `rect`.
pub(super) fn misses(bar: Option<&(QuickBarLayout, QuickBarStamp)>, rect: HudBounds) -> bool {
    let apart = |from: i32, extent: u32, other: i32| {
        i64::from(from) + i64::from(extent) <= i64::from(other)
    };
    bar.is_none_or(|(layout, _)| {
        let bar = layout.bounds;
        apart(rect.x, rect.width, bar.x)
            || apart(bar.x, bar.width, rect.x)
            || apart(rect.y, rect.height, bar.y)
            || apart(bar.y, bar.height, rect.y)
    })
}
