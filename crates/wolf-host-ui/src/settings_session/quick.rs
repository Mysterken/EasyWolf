//! The session's side of the Quick Actions edge pill ([`crate::quick_bar`]): when it shows, the
//! touches it takes, the keys it holds for the game, and its drawing on the layer.

use wolf_core::{InputSnapshot, QuickKey};
use wolf_host::engine::EngineHost;

use super::play_panel::PlayPanelKind;
use super::{HudBounds, SettingsSession};
use crate::quick_bar::{QuickBar, QuickBarLayout, QuickBarStamp, QuickButton, QuickHit};
use crate::slint_overlay::scale_for;

impl SettingsSession {
    /// The game's own keys the pill offers besides Ctrl and Sub, from the controls scan
    /// ([`wolf_core::KeyRequirements::suggested_quick_keys`]).
    pub fn set_quick_keys(&mut self, keys: Vec<QuickKey>) {
        self.quick_bar.set_game_keys(keys);
    }

    /// Whether the front end shows the pill now: off over the library or while the game asks
    /// for text, on in a game. It shows only while the player's "Quick Actions" setting is on too.
    /// Hiding it lets go of every key it held. Off until the front end says otherwise.
    pub fn set_quick_bar_visible(&mut self, visible: bool) {
        self.quick_bar_visible = visible;
        if !visible {
            self.quick_bar.release_all();
        }
    }

    /// Whether the pill shows: the policy allows it, the front end shows it, the player's setting
    /// is on, and the modal is closed.
    pub fn quick_bar_shown(&self) -> bool {
        self.quick_bar.is_enabled()
            && self.policy.quick_bar_enabled()
            && self.quick_bar_visible
            && self.settings.quick_bar
            && !self.is_open()
    }

    /// The pill.
    pub fn quick_bar(&self) -> &QuickBar {
        &self.quick_bar
    }

    /// Where the pill is in a `width` x `height` window, at the overlay's scale and on the side
    /// the player's hand puts it.
    pub fn quick_bar_layout(&self, width: u32, height: u32) -> QuickBarLayout {
        let scale = scale_for(width, height, self.settings.ui_scale);
        self.quick_bar
            .layout(width, height, scale, self.settings.left_handed)
    }

    /// A finger `id` pressed at window pixel `(x, y)` of a `width` x `height` window. True when
    /// the pill took it (the game must not see it): the handle opens or closes the strip, SET
    /// opens the settings, FF turns the latched Fast-Forward on or off, and a key's button holds
    /// the key until [`Self::quick_bar_release`].
    pub fn quick_bar_press(&mut self, id: u64, x: i32, y: i32, width: u32, height: u32) -> bool {
        if !self.quick_bar_shown() {
            return false;
        }
        let layout = self.quick_bar_layout(width, height);
        let Some(hit) = self.quick_bar.press(id, x, y, &layout) else {
            return false;
        };
        match hit {
            QuickHit::Button(QuickButton::Settings) => {
                self.quick_bar.set_expanded(false);
                self.open();
            }
            QuickHit::Button(QuickButton::Save) => {
                self.quick_bar.set_expanded(false);
                self.open_panel(PlayPanelKind::SaveAnywhere);
            }
            QuickHit::Button(QuickButton::Messages) => {
                self.quick_bar.set_expanded(false);
                self.open_panel(PlayPanelKind::Messages);
            }
            QuickHit::Button(QuickButton::FastForward) => {
                // Not saved, so nothing to report; the host reads it each frame.
                self.settings.fast_forward_latch = !self.settings.fast_forward_latch;
                self.revision += 1;
            }
            QuickHit::Handle | QuickHit::Strip | QuickHit::Button(QuickButton::Key(_)) => {}
        }
        true
    }

    /// The finger `id` was let go. True when it was on the pill (the game never saw its press).
    pub fn quick_bar_release(&mut self, id: u64) -> bool {
        self.quick_bar.release(id)
    }

    /// Lets go of every finger on the pill: the touches were taken back by the system, or the
    /// window lost the focus.
    pub fn quick_bar_release_all(&mut self) {
        self.quick_bar.release_all();
    }

    /// The keys the pill holds now, for the front end to add to the game's input: Left Ctrl, Sub
    /// with Left Shift, a keyboard key or a pad button. Nothing while the pill does not show.
    pub fn quick_bar_input(&self) -> InputSnapshot {
        if self.quick_bar_shown() {
            self.quick_bar.input()
        } else {
            InputSnapshot::default()
        }
    }

    /// Adds the keys the pill holds ([`Self::quick_bar_input`]) to `input`, the game's input from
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

    /// The pill's layout and stamp in a `width` x `height` window, when it is to be drawn: it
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
        let scale = scale_for(width, height, self.settings.ui_scale);
        let layout = self
            .quick_bar
            .layout(width, height, scale, self.settings.left_handed);
        let stamp = QuickBarStamp {
            window: (width, height),
            scale: scale.to_bits(),
            left_handed: self.settings.left_handed,
            fast_forward: self.settings.fast_forward_latch,
            revision: self.quick_bar.revision(),
            font: self.font_generation,
        };
        Some((layout, stamp))
    }

    /// Draws the pill as the only thing on the layer; nothing is drawn or uploaded while the layer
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
