//! The Quick Actions edge pill: a small handle on the screen's edge that opens a strip of touch
//! buttons for what a touch screen has no key for. Settings, Fast-Forward, a held Ctrl (a game's
//! usual message skip), a held Sub, and up to [`MAX_GAME_KEYS`] keys the game was found to read
//! ([`wolf_core::KeyRequirements::suggested_quick_keys`]). A game's manifest may list the keys
//! itself (`quick_bar_keys`), which then replace the Ctrl, Sub and found ones, and may turn
//! Fast-Forward on or off.
//!
//! It is drawn straight into the overlay layer's pixels, with no Slint: only its own small
//! rectangle is ever cleared, drawn and uploaded. Its picture is kept, premultiplied, until what
//! it shows changes ([`QuickBarStamp`]). The [`crate::settings_session::SettingsSession`] owns
//! one and routes the touches and the drawing.

use std::borrow::Cow;

use wolf_core::{InputSnapshot, QuickKey};
use wolf_host::pack_config::{PackPreset, RgbColor, SettingsPolicy};
use wolf_render::overlay::{HudBounds, OverlayCanvas, VectorIcon};
use wolf_render::{Color, FontFace};

use crate::accent;

/// The handle's size in logical pixels: a narrow tab against the screen's edge.
const HANDLE_SIZE: (f32, f32) = (24.0, 56.0);
/// A button of the strip, in logical pixels.
const BUTTON_SIZE: (f32, f32) = (58.0, 46.0);
/// The space between the buttons, around them, and between the strip and the handle, in logical
/// pixels.
const GAP: f32 = 4.0;
/// The space kept above and below the strip, in logical pixels.
const MARGIN: f32 = 8.0;
/// The size of the labels drawn with a face, in logical pixels per em: like the 11 px bold text of
/// the HUD's chips, a little larger for a thumb's reach.
const LABEL_SIZE: f32 = 13.0;

/// The share of a button's height its icon takes; its word is below.
const ICON_SHARE: f32 = 0.55;
/// The room a label leaves on each side of its button, in window pixels.
const LABEL_INSET: u32 = 2;
/// The most game keys the strip shows besides its own four buttons.
pub const MAX_GAME_KEYS: usize = 4;

const HANDLE_FILL: Color = Color::rgba(16, 24, 36, 140);
const STRIP_FILL: Color = Color::rgba(16, 24, 36, 190);
const BORDER: Color = Color::rgba(255, 255, 255, 48);
const BUTTON_FILL: Color = Color::rgba(255, 255, 255, 30);
const ACTIVE_FILL: Color = Color::rgba(0x4A, 0x9E, 0xFF, ACTIVE_ALPHA);
/// The opacity of a lit button's fill.
const ACTIVE_ALPHA: u8 = 220;
const LABEL: Color = Color::rgb(0xF1, 0xF5, 0xF9);

/// A button of the expanded strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickButton {
    /// Opens the settings.
    Settings,
    /// Opens "Save anywhere".
    Save,
    /// Opens the message history.
    Messages,
    /// Turns the latched Fast-Forward on or off.
    FastForward,
    /// Holds a key while the finger stays down.
    Key(QuickKey),
}

impl QuickButton {
    /// The button's label.
    pub fn label(self) -> Cow<'static, str> {
        match self {
            Self::Settings => "Settings".into(),
            Self::Save => "Save".into(),
            Self::Messages => "Messages".into(),
            Self::FastForward => "Fast".into(),
            // Holding Ctrl runs through messages.
            Self::Key(QuickKey::Ctrl) => "Skip".into(),
            Self::Key(key) => key.label(),
        }
    }

    /// The icon drawn over the word; a key of the game has none.
    fn icon(self) -> Option<VectorIcon> {
        match self {
            Self::Settings => Some(VectorIcon::Gear),
            Self::Save => Some(VectorIcon::Bookmark),
            Self::Messages => Some(VectorIcon::Messages),
            Self::FastForward => Some(VectorIcon::FastForward),
            Self::Key(QuickKey::Ctrl) => Some(VectorIcon::Skip),
            Self::Key(_) => None,
        }
    }
}

/// What a press on the pill landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickHit {
    /// The handle: the strip opens or closes.
    Handle,
    /// A button of the strip.
    Button(QuickButton),
    /// The strip between its buttons: taken, so the game does not see it, and nothing else.
    Strip,
}

/// What of the pill a game's [`SettingsPolicy`] allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickBarPolicy {
    /// The pill exists: drawn and pressed.
    pub enabled: bool,
    /// The strip has the Settings button.
    pub settings: bool,
    /// The strip has the "Save anywhere" button.
    pub save: bool,
    /// The strip has the message history button.
    pub messages: bool,
    /// The strip has the Fast-Forward button.
    pub fast_forward: bool,
}

impl Default for QuickBarPolicy {
    /// Everything, as for an unpackaged game.
    fn default() -> Self {
        Self {
            enabled: true,
            settings: true,
            save: true,
            messages: true,
            fast_forward: true,
        }
    }
}

impl QuickBarPolicy {
    /// What `policy` allows: no pill when its quick bar is off, no Settings button without the
    /// Settings menu, and no Fast-Forward under `kiosk` or when Developer Mode is locked off and
    /// the speed locked too. A manifest's `quick_bar_fast_forward` says it outright instead.
    pub fn of(policy: &SettingsPolicy) -> Self {
        let fast_forward_locked = policy.locked_value("developer_options") == Some("0")
            && policy.is_locked("fast_forward_speed");
        let by_rule = policy.preset() != PackPreset::Kiosk && !fast_forward_locked;
        Self {
            enabled: policy.quick_bar_enabled(),
            settings: policy.settings_menu_enabled(),
            save: policy.save_anywhere_enabled(),
            messages: policy.message_history_enabled(),
            fast_forward: policy
                .controls()
                .quick_bar_fast_forward()
                .unwrap_or(by_rule),
        }
    }
}

/// Where the pill and its parts are in a window, in window pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickBarLayout {
    /// The whole pill: the handle and, when open, the strip.
    pub bounds: HudBounds,
    /// The handle.
    pub handle: HudBounds,
    /// The strip, when open.
    pub strip: Option<HudBounds>,
    /// The strip's buttons, in their order; empty when closed.
    pub buttons: Vec<(QuickButton, HudBounds)>,
    /// The scale of the built-in font the labels are drawn at, when no face draws them.
    pub text_scale: u32,
    /// The pixels per em a face draws the labels at: 13 logical pixels at the layout's scale.
    pub label_px: u32,
    /// The pill is on the left edge.
    pub left_handed: bool,
}

impl QuickBarLayout {
    /// What window pixel `(x, y)` lands on, if it is on the pill.
    pub fn hit(&self, x: i32, y: i32) -> Option<QuickHit> {
        if contains(self.handle, x, y) {
            return Some(QuickHit::Handle);
        }
        if let Some(&(button, _)) = self.buttons.iter().find(|(_, at)| contains(*at, x, y)) {
            return Some(QuickHit::Button(button));
        }
        self.strip
            .filter(|strip| contains(*strip, x, y))
            .map(|_| QuickHit::Strip)
    }
}

/// Everything the pill's picture depends on: a picture made for an equal stamp is still right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickBarStamp {
    /// The window, in pixels.
    pub window: (u32, u32),
    /// The bits of the scale the pill is laid out at.
    pub scale: u32,
    /// The pill sits on the left edge.
    pub left_handed: bool,
    /// Fast-Forward is latched on (its button is lit).
    pub fast_forward: bool,
    /// [`QuickBar::revision`].
    pub revision: u64,
    /// Counts the changes of the face the labels are drawn with (the owner's): a new face draws
    /// the picture again.
    pub font: u64,
}

/// See the [module](self).
#[derive(Debug, Default)]
pub struct QuickBar {
    moments_unkept: bool,
    expanded: bool,
    /// The game's own keys, at most [`MAX_GAME_KEYS`], neither Ctrl nor Sub.
    game_keys: Vec<QuickKey>,
    /// The fingers on the pill, with the key each one holds.
    touches: Vec<(u64, Option<QuickKey>)>,
    /// Counts the changes of what the pill shows.
    revision: u64,
    /// The picture, premultiplied, the size of the pill's bounds.
    image: Vec<Color>,
    /// What the picture was made for.
    image_stamp: Option<QuickBarStamp>,
    /// What of the pill the game's policy allows.
    policy: QuickBarPolicy,
    /// The keys a manifest lists for the strip, in place of Ctrl, Sub and the game's own.
    listed_keys: Option<Vec<QuickKey>>,
    /// The pack's accent colour, which fills a lit button in place of the default blue.
    accent: Option<RgbColor>,
}

impl QuickBar {
    /// A closed pill with no game keys, with every button.
    pub fn new() -> Self {
        Self::default()
    }

    /// A closed pill with no game keys, as `policy` allows it ([`QuickBarPolicy::of`]).
    pub fn with_policy(policy: &SettingsPolicy) -> Self {
        let mut bar = Self::new();
        bar.set_policy(policy);
        bar
    }

    /// Takes what `policy` allows of the pill. A pill it takes away closes and lets go of every
    /// key it held.
    pub fn set_policy(&mut self, policy: &SettingsPolicy) {
        let allowed = QuickBarPolicy::of(policy);
        let listed = policy.controls().quick_bar_keys().map(<[QuickKey]>::to_vec);
        let accent = accent::of(policy);
        if allowed == self.policy && listed == self.listed_keys && accent == self.accent {
            return;
        }
        self.policy = allowed;
        self.listed_keys = listed;
        self.accent = accent;
        if !allowed.enabled {
            self.release_all();
            self.expanded = false;
        }
        // A key the strip no longer has cannot stay held.
        let strip = self.buttons();
        for (_, held) in &mut self.touches {
            if held.is_some_and(|key| !strip.contains(&QuickButton::Key(key))) {
                *held = None;
            }
        }
        self.changed();
    }

    /// The keys the manifest lists for the strip; `None` when the strip has Ctrl, Sub and the
    /// game's own keys.
    pub fn listed_keys(&self) -> Option<&[QuickKey]> {
        self.listed_keys.as_deref()
    }

    /// The accent colour a lit button is filled with, when the pack names one.
    pub fn accent(&self) -> Option<RgbColor> {
        self.accent
    }

    /// Whether the game's moments have somewhere to be kept; without, the strip has no "Save"
    /// button.
    pub fn set_moments_kept(&mut self, kept: bool) {
        if self.moments_unkept == kept {
            self.moments_unkept = !kept;
            self.changed();
        }
    }

    /// What of the pill the game's policy allows.
    pub fn policy(&self) -> QuickBarPolicy {
        self.policy
    }

    /// Whether the pill exists at all: with no policy against it, it is drawn and pressed.
    pub fn is_enabled(&self) -> bool {
        self.policy.enabled
    }

    /// Changes with each change of what the pill shows besides the Fast-Forward light: opened or
    /// closed, a key held or let go, other game keys.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Sets the game's own keys: Ctrl and Sub (the strip has them already) and repeats are passed
    /// over, and only the first [`MAX_GAME_KEYS`] are kept.
    pub fn set_game_keys(&mut self, keys: Vec<QuickKey>) {
        let mut kept: Vec<QuickKey> = Vec::with_capacity(MAX_GAME_KEYS);
        for key in keys {
            let own = matches!(key, QuickKey::Ctrl | QuickKey::Sub);
            if !own && !kept.contains(&key) && kept.len() < MAX_GAME_KEYS {
                kept.push(key);
            }
        }
        if kept != self.game_keys {
            self.game_keys = kept;
            self.changed();
        }
    }

    /// The game's own keys the strip shows.
    pub fn game_keys(&self) -> &[QuickKey] {
        &self.game_keys
    }

    /// Whether the strip is open.
    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Opens (`true`) or closes the strip.
    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded != expanded {
            self.expanded = expanded;
            self.changed();
        }
    }

    /// The strip's buttons, in their order: Settings, Fast-Forward, Ctrl, Sub, the game's keys.
    /// Settings and Fast-Forward are left out where the policy has none. Where the manifest lists
    /// the strip's keys ([`Self::listed_keys`]), those exact keys follow in place of Ctrl, Sub and
    /// the game's: an empty list leaves only Settings and Fast-Forward.
    pub fn buttons(&self) -> Vec<QuickButton> {
        let settings = self.policy.settings.then_some(QuickButton::Settings);
        let save = (self.policy.save && !self.moments_unkept).then_some(QuickButton::Save);
        let messages = self.policy.messages.then_some(QuickButton::Messages);
        let fast_forward = self.policy.fast_forward.then_some(QuickButton::FastForward);
        let keys: Vec<QuickKey> = match &self.listed_keys {
            Some(listed) => listed.clone(),
            None => [QuickKey::Ctrl, QuickKey::Sub]
                .into_iter()
                .chain(self.game_keys.iter().copied())
                .collect(),
        };
        settings
            .into_iter()
            .chain(save)
            .chain(messages)
            .chain(fast_forward)
            .chain(keys.into_iter().map(QuickButton::Key))
            .collect()
    }

    /// Where the pill is in a `width` x `height` window at `scale` window pixels a logical pixel:
    /// against the right edge, or the left one when `left_handed`, centered from top to bottom.
    /// A strip too tall for the window wraps into more columns, away from the edge. A pill the
    /// policy takes away covers no pixel.
    pub fn layout(&self, width: u32, height: u32, scale: f32, left_handed: bool) -> QuickBarLayout {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let px = |logical: f32| pixels(logical * scale);
        let (handle_w, handle_h) = (px(HANDLE_SIZE.0), px(HANDLE_SIZE.1));
        let (button_w, button_h, gap) = (px(BUTTON_SIZE.0), px(BUTTON_SIZE.1), px(GAP));
        let handle_x = if left_handed {
            0
        } else {
            signed(width) - signed(handle_w)
        };
        let handle = HudBounds {
            x: handle_x,
            y: centered(height, handle_h),
            width: handle_w,
            height: handle_h,
        };
        let handle = if self.policy.enabled {
            handle
        } else {
            HudBounds {
                width: 0,
                height: 0,
                ..handle
            }
        };
        let mut layout = QuickBarLayout {
            bounds: handle,
            handle,
            strip: None,
            buttons: Vec::new(),
            text_scale: text_scale(scale),
            label_px: px(LABEL_SIZE),
            left_handed,
        };
        if !self.expanded || !self.policy.enabled {
            return layout;
        }
        let buttons = self.buttons();
        let room = height.saturating_sub(px(MARGIN).saturating_mul(2) + gap);
        let rows = usize::try_from((room / (button_h + gap)).max(1))
            .unwrap_or(1)
            .min(buttons.len());
        let columns = buttons.len().div_ceil(rows.max(1));
        let span = |count: usize, size: u32| {
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            count.saturating_mul(size + gap).saturating_add(gap)
        };
        let (strip_w, strip_h) = (span(columns, button_w), span(rows, button_h));
        let strip_x = if left_handed {
            signed(handle_w) + signed(gap)
        } else {
            handle_x - signed(gap) - signed(strip_w)
        };
        let strip = HudBounds {
            x: strip_x,
            y: centered(height, strip_h),
            width: strip_w,
            height: strip_h,
        };
        layout.buttons = (0..)
            .zip(buttons)
            .map(|(at, button)| {
                let (column, row) = (at / rows, at % rows);
                // The first column is the one next to the handle.
                let column = if left_handed {
                    column
                } else {
                    columns - 1 - column
                };
                let step = |index: usize, size: u32| {
                    signed(gap) + signed(u32::try_from(index).unwrap_or(0) * (size + gap))
                };
                let at = HudBounds {
                    x: strip.x + step(column, button_w),
                    y: strip.y + step(row, button_h),
                    width: button_w,
                    height: button_h,
                };
                (button, at)
            })
            .collect();
        layout.bounds = union(handle, strip);
        layout.strip = Some(strip);
        layout
    }

    /// A finger `id` pressed at window pixel `(x, y)` of the pill laid out as `layout`: the handle
    /// opens or closes the strip, a key's button holds its key until the finger is let go. What
    /// the press landed on, `None` when it missed the pill (and the game is to have it). Settings
    /// and Fast-Forward are the session's to act on. A pill the policy takes away takes nothing.
    pub fn press(&mut self, id: u64, x: i32, y: i32, layout: &QuickBarLayout) -> Option<QuickHit> {
        if !self.policy.enabled {
            return None;
        }
        let hit = layout.hit(x, y)?;
        self.touches.retain(|&(held, _)| held != id);
        let key = match hit {
            QuickHit::Handle => {
                self.set_expanded(!self.expanded);
                None
            }
            QuickHit::Button(QuickButton::Key(key)) => {
                self.changed();
                Some(key)
            }
            QuickHit::Button(_) | QuickHit::Strip => None,
        };
        self.touches.push((id, key));
        Some(hit)
    }

    /// The finger `id` was let go; true when it was on the pill. A key it held is let go too.
    pub fn release(&mut self, id: u64) -> bool {
        let Some(at) = self.touches.iter().position(|&(held, _)| held == id) else {
            return false;
        };
        let (_, key) = self.touches.remove(at);
        if key.is_some() {
            self.changed();
        }
        true
    }

    /// Lets go of every finger on the pill and every key they held.
    pub fn release_all(&mut self) {
        if self.touches.iter().any(|(_, key)| key.is_some()) {
            self.changed();
        }
        self.touches.clear();
    }

    /// Whether a finger is on the pill.
    pub fn is_touched(&self) -> bool {
        !self.touches.is_empty()
    }

    /// Whether a finger holds `key`.
    pub fn holds(&self, key: QuickKey) -> bool {
        self.touches.iter().any(|&(_, held)| held == Some(key))
    }

    /// The keys the fingers on the pill hold, for the front end to add to the game's input.
    pub fn input(&self) -> InputSnapshot {
        let mut input = InputSnapshot::default();
        for key in self.touches.iter().filter_map(|&(_, key)| key) {
            key.hold(&mut input);
        }
        input
    }

    /// Draws the pill laid out as `layout` on `canvas`, in straight alpha, moved by `-origin`;
    /// `fast_forward` lights the Fast-Forward button. The labels are drawn with the canvas's
    /// [`font`](OverlayCanvas::font) when it has their glyphs, else with the built-in 8 x 8 font.
    /// A pill the policy takes away draws nothing.
    pub fn draw(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        layout: &QuickBarLayout,
        fast_forward: bool,
        origin: (i32, i32),
    ) {
        if !self.policy.enabled {
            return;
        }
        let at = |bounds: HudBounds| HudBounds {
            x: bounds.x - origin.0,
            y: bounds.y - origin.1,
            ..bounds
        };
        let handle = at(layout.handle);
        let radius = handle.width / 2;
        canvas.fill_rounded_rect(
            handle.x,
            handle.y,
            handle.width,
            handle.height,
            radius,
            HANDLE_FILL,
        );
        canvas.stroke_rounded_rect(
            handle.x,
            handle.y,
            handle.width,
            handle.height,
            radius,
            BORDER,
        );
        // The chevron points where the strip opens or closes.
        let toward_middle = !layout.left_handed != self.expanded;
        let chevron = if toward_middle { "<" } else { ">" };
        draw_label(canvas, chevron, handle, layout, LABEL);
        let Some(strip) = layout.strip.map(at) else {
            return;
        };
        let radius = px_radius(layout);
        canvas.fill_rounded_rect(
            strip.x,
            strip.y,
            strip.width,
            strip.height,
            radius,
            STRIP_FILL,
        );
        canvas.stroke_rounded_rect(strip.x, strip.y, strip.width, strip.height, radius, BORDER);
        for &(button, bounds) in &layout.buttons {
            let lit = match button {
                QuickButton::FastForward => fast_forward,
                QuickButton::Key(key) => self.holds(key),
                QuickButton::Settings | QuickButton::Save | QuickButton::Messages => false,
            };
            let bounds = at(bounds);
            let accent = self.accent.filter(|_| lit);
            let fill = match accent {
                Some(accent) => Color::rgba(accent.r, accent.g, accent.b, ACTIVE_ALPHA),
                None if lit => ACTIVE_FILL,
                None => BUTTON_FILL,
            };
            // The label of a lit button is drawn in what contrasts with the accent it sits on.
            let ink = accent.map_or(LABEL, |accent| accent::canvas(accent.contrast_foreground()));
            canvas.fill_rounded_rect(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                radius,
                fill,
            );
            let Some(icon) = button.icon() else {
                draw_label(canvas, &button.label(), bounds, layout, ink);
                continue;
            };
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let upper = (bounds.height as f32 * ICON_SHARE) as u32;
            canvas.draw_vector_icon(
                icon,
                bounds.x + signed(bounds.width / 2),
                bounds.y + signed(upper / 2) + signed(upper / 8),
                upper * 2 / 3,
                ink,
            );
            let below = HudBounds {
                y: bounds.y + signed(upper),
                height: bounds.height - upper,
                ..bounds
            };
            let small = QuickBarLayout {
                label_px: (layout.label_px * 4 / 5).max(1),
                text_scale: (layout.text_scale * 4 / 5).max(1),
                buttons: Vec::new(),
                ..*layout
            };
            draw_label(canvas, &button.label(), below, &small, ink);
        }
    }

    /// Composites the pill laid out as `layout` over `pixels`, a `layer_width` wide layer of
    /// premultiplied pixels, its labels drawn with `font` (`None`: the built-in 8 x 8 font). Its
    /// picture is drawn again only when `stamp` differs from the one it was made for, so a new
    /// `font` comes with a new [`QuickBarStamp::font`].
    pub fn blend_onto(
        &mut self,
        pixels: &mut [Color],
        layer_width: u32,
        layout: &QuickBarLayout,
        stamp: QuickBarStamp,
        font: Option<&FontFace>,
    ) {
        if !self.policy.enabled {
            return;
        }
        if self.image_stamp != Some(stamp) {
            self.render_image(layout, stamp.fast_forward, font);
            self.image_stamp = Some(stamp);
        }
        let bounds = layout.bounds;
        let width = bounds.width as usize;
        if width == 0 {
            return;
        }
        for (row, source) in (0i32..).zip(self.image.chunks_exact(width)) {
            blend_row(pixels, layer_width, bounds.x, bounds.y + row, source);
        }
    }

    /// Draws the picture of the pill laid out as `layout` anew, premultiplied, its labels in
    /// `font`.
    fn render_image(
        &mut self,
        layout: &QuickBarLayout,
        fast_forward: bool,
        font: Option<&FontFace>,
    ) {
        let bounds = layout.bounds;
        let mut image = vec![
            Color::TRANSPARENT;
            (bounds.width as usize).saturating_mul(bounds.height as usize)
        ];
        let mut canvas =
            OverlayCanvas::from_slice(bounds.width, bounds.height, &mut image).with_font(font);
        self.draw(&mut canvas, layout, fast_forward, (bounds.x, bounds.y));
        for pixel in &mut image {
            *pixel = pixel.premultiplied();
        }
        self.image = image;
    }
}

/// Blends `source`, premultiplied, over row `y` of the layer from column `x`, clipped to it.
fn blend_row(pixels: &mut [Color], layer_width: u32, x: i32, y: i32, source: &[Color]) {
    let (Ok(y), Ok(layer_width)) = (usize::try_from(y), usize::try_from(layer_width)) else {
        return;
    };
    for (column, &pixel) in (0i64..).zip(source) {
        let Ok(column) = usize::try_from(i64::from(x) + column) else {
            continue;
        };
        if column >= layer_width {
            break;
        }
        if let Some(target) = pixels.get_mut(y * layer_width + column) {
            *target = pixel.blend_premultiplied_over(*target);
        }
    }
}

/// Draws `text` centered in `bounds`: with the canvas's face, when it has every glyph of it, at
/// the layout's [`QuickBarLayout::label_px`] or smaller if it does not fit, its line (ascent to
/// descent) centered from top to bottom; else with the built-in font, at the layout's
/// [`QuickBarLayout::text_scale`] or smaller.
fn draw_label(
    canvas: &mut OverlayCanvas<'_>,
    text: &str,
    bounds: HudBounds,
    layout: &QuickBarLayout,
    ink: Color,
) {
    let room = bounds.width.saturating_sub(2 * LABEL_INSET);
    if let Some(face) = canvas
        .font
        .filter(|face| text.chars().all(|c| face.has_glyph(c)))
    {
        let width = |px: f32| text.chars().map(|c| face.advance_width(c, px)).sum::<f32>();
        // Pixel sizes are far below f32's exact range.
        #[allow(clippy::cast_precision_loss)]
        let (room, wanted) = (room as f32, layout.label_px.max(1) as f32);
        // The largest whole size, down to 6 pixels, that fits; a smaller one is no clearer.
        let mut px = wanted;
        while px > 6.0 && width(px) > room {
            px -= 1.0;
        }
        let (ascent, descent) = face.line_ascent_descent(px);
        #[allow(clippy::cast_precision_loss)]
        let (left, top, across, down) = (
            bounds.x as f32,
            bounds.y as f32,
            bounds.width as f32,
            bounds.height as f32,
        );
        // `descent` is negative: the line's middle is `(ascent + descent) / 2` above the baseline.
        let baseline = (top + down / 2.0 + f32::midpoint(ascent, descent)).round();
        let mut pen = (left + (across - width(px)) / 2.0).round();
        for c in text.chars() {
            pen += canvas.draw_face_glyph(face, c, (pen, baseline), px, ink);
        }
        return;
    }
    // The built-in font: its own cells, the face of the canvas set aside.
    let font = canvas.font.take();
    let fits = |canvas: &OverlayCanvas<'_>, scale: u32| canvas.text_width(text, scale) <= room;
    let scale = (1..=layout.text_scale.max(1))
        .rev()
        .find(|&s| fits(canvas, s))
        .unwrap_or(1);
    let width = canvas.text_width(text, scale);
    let x = bounds.x + (signed(bounds.width) - signed(width)) / 2;
    let y = bounds.y + (signed(bounds.height) - signed(8 * scale)) / 2;
    canvas.draw_text(text, x, y, scale, ink);
    canvas.font = font;
}

/// The corner radius of the strip and its buttons.
fn px_radius(layout: &QuickBarLayout) -> u32 {
    (layout.handle.width / 3).max(2)
}

/// The scale of the built-in 8 x 8 font at a layout scale: about 11 logical pixels tall.
fn text_scale(scale: f32) -> u32 {
    pixels(scale * 11.0 / 8.0).max(1).min(u32::from(u8::MAX))
}

/// `value` window pixels, rounded, at least 1.
fn pixels(value: f32) -> u32 {
    // A pixel count far below u32's range; the cast saturates on anything stranger.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rounded = value.round().max(1.0) as u32;
    rounded
}

/// `value` as a signed pixel coordinate.
fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// The top of a `size` span centered in `extent`.
fn centered(extent: u32, size: u32) -> i32 {
    (signed(extent) - signed(size)) / 2
}

/// Whether window pixel `(x, y)` is inside `bounds`.
fn contains(bounds: HudBounds, x: i32, y: i32) -> bool {
    let inside = |v: i32, start: i32, len: u32| {
        i64::from(v) >= i64::from(start) && i64::from(v) < i64::from(start) + i64::from(len)
    };
    inside(x, bounds.x, bounds.width) && inside(y, bounds.y, bounds.height)
}

/// The smallest rectangle holding `a` and `b`.
fn union(a: HudBounds, b: HudBounds) -> HudBounds {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = (i64::from(a.x) + i64::from(a.width)).max(i64::from(b.x) + i64::from(b.width));
    let bottom = (i64::from(a.y) + i64::from(a.height)).max(i64::from(b.y) + i64::from(b.height));
    HudBounds {
        x: left,
        y: top,
        width: u32::try_from(right - i64::from(left)).unwrap_or(0),
        height: u32::try_from(bottom - i64::from(top)).unwrap_or(0),
    }
}

#[cfg(test)]
mod branding_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;
