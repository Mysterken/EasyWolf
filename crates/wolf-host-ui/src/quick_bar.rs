//! The island: the Quick Actions bar that hangs from the middle of the screen's top edge. Closed
//! it is a small handle; a tap or a click on the handle, or pulling it down, opens a row of
//! actions: Settings, Save, Messages, Fast-Forward, a held Ctrl (a game's usual message skip), a
//! held Sub, and up to [`MAX_GAME_KEYS`] keys the game was found to read
//! ([`wolf_core::KeyRequirements::suggested_quick_keys`]). A tap on the handle or pushing it up
//! closes it. A game's manifest may list the keys itself (`quick_bar_keys`), which then replace
//! the Ctrl, Sub and found ones, and may turn Fast-Forward on or off. A row too wide for the
//! window scrolls sideways.
//!
//! It is drawn straight into the overlay layer's pixels, with no Slint: only its own small
//! rectangle is ever cleared, drawn and uploaded. Its picture is kept, premultiplied, until what
//! it shows changes ([`QuickBarStamp`]). The [`crate::settings_session::SettingsSession`] owns
//! one and routes the touches and the drawing.

use std::borrow::Cow;
use wolf_text::tr;

use wolf_core::{InputSnapshot, QuickKey};
use wolf_host::pack_config::{PackPreset, RgbColor, SettingsPolicy};
use wolf_render::overlay::{HudBounds, OverlayCanvas, Segment};
use wolf_render::{Color, FontFace};

use crate::accent;

/// The closed handle's picture, in logical pixels, and the area that takes a touch: at least 48
/// by 32, so a finger finds it, and no more than the picture's own width.
const TAB_SIZE: (f32, f32) = (64.0, 14.0);
const HANDLE_HIT: (f32, f32) = (64.0, 32.0);
/// The bar drawn on the handle.
const GRIP_SIZE: (f32, f32) = (36.0, 4.0);
/// The room an action takes in the row, and the least a crowded row gives it before the row
/// scrolls: both above the 44 by 44 a finger needs.
const PITCH: f32 = 70.0;
const LEAST_PITCH: f32 = 58.0;
/// How much of the next button a row that scrolls shows, in pitches.
const PEEK: f32 = 0.75;
/// How far in from an edge a scrolling row fades out.
const FADE: f32 = 32.0;
/// The height of the open island, one more on an upright screen.
const HEIGHT: (f32, f32) = (74.0, 78.0);
/// An action's touch area: its width is the pitch less a little, its height this.
const ITEM_TOP: f32 = 4.0;
const ITEM_HEIGHT: f32 = 56.0;
/// The space kept beside the open island, and inside it beside a crowded row.
const SIDE: f32 = 8.0;
const ROW_INSET: f32 = 6.0;
/// The radius of the open island's lower corners, and of the closed handle's.
const RADIUS: f32 = 22.0;
const TAB_RADIUS: f32 = 9.0;
/// How far a finger moves before it drags rather than taps, and how far up or down it moves to
/// close or open the island.
const SLOP: f32 = 8.0;
const PULL: f32 = 16.0;
/// Where an action's icon is centred and its name's line is, down from the island's top.
const ICON_AT: f32 = 25.0;
const NAME_AT: f32 = 48.0;
const DOT_AT: f32 = 57.5;
const DOT: f32 = 1.8;
/// The size of an action's name, and of a key written with letters only, in logical pixels per
/// em.
const LABEL_SIZE: f32 = 11.0;
const LETTERS_SIZE: f32 = 14.0;
/// The width of an icon's line.
const ICON_LINE: f32 = 1.5;
/// The least height of the row of actions for a window too short for it.
const LABEL_INSET: u32 = 2;

/// The most game keys the strip shows besides its own four buttons.
pub const MAX_GAME_KEYS: usize = 4;

const PANEL: Color = Color::rgba(13, 14, 18, 230);
const TAB: Color = Color::rgba(13, 14, 18, 178);
const RIM: Color = Color::rgba(255, 255, 255, 31);
const HOVER: Color = Color::rgba(255, 255, 255, 26);
const HELD: Color = Color::rgba(255, 255, 255, 40);
const INK: Color = Color::rgb(0xF8, 0xFA, 0xFC);
const AMBER: Color = Color::rgb(0xF5, 0xB9, 0x42);
const GRIP: Color = Color::rgba(248, 250, 252, 90);
const TAB_GRIP: Color = Color::rgba(248, 250, 252, 166);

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
    /// The action's name; a key without an icon is written with its letters.
    pub fn label(self) -> Cow<'static, str> {
        match self {
            Self::Settings => tr::common_settings().into(),
            Self::Save => tr::common_save().into(),
            Self::Messages => tr::common_messages().into(),
            Self::FastForward => tr::common_fast().into(),
            // Holding Ctrl runs through messages.
            Self::Key(QuickKey::Ctrl) => tr::common_skip().into(),
            Self::Key(QuickKey::Sub) => tr::common_sub().into(),
            Self::Key(key) => key.label().to_uppercase().into(),
        }
    }

    /// The outline of the icon over the name, in logical pixels from the icon's centre; a key of
    /// the game has none.
    fn icon(self) -> Option<Vec<Segment>> {
        match self {
            Self::Settings => Some(gear()),
            Self::Save => Some(outline(&[
                (-7.0, -10.0),
                (7.0, -10.0),
                (7.0, 10.0),
                (0.0, 5.0),
                (-7.0, 10.0),
                (-7.0, -10.0),
            ])),
            Self::Messages => Some(
                [
                    outline(&[
                        (-11.0, -9.0),
                        (11.0, -9.0),
                        (11.0, 6.0),
                        (-2.0, 6.0),
                        (-8.0, 11.0),
                        (-8.0, 6.0),
                        (-11.0, 6.0),
                        (-11.0, -9.0),
                    ]),
                    outline(&[(-6.0, -3.5), (6.0, -3.5)]),
                    outline(&[(-6.0, 0.5), (2.0, 0.5)]),
                ]
                .concat(),
            ),
            Self::FastForward => Some(
                [
                    outline(&[(-10.0, -8.0), (-1.0, 0.0), (-10.0, 8.0), (-10.0, -8.0)]),
                    outline(&[(0.0, -8.0), (9.0, 0.0), (0.0, 8.0), (0.0, -8.0)]),
                ]
                .concat(),
            ),
            Self::Key(QuickKey::Ctrl) => Some(
                [
                    outline(&[(-10.0, -8.0), (1.0, 0.0), (-10.0, 8.0), (-10.0, -8.0)]),
                    outline(&[(6.0, -8.0), (6.0, 8.0)]),
                ]
                .concat(),
            ),
            Self::Key(_) => None,
        }
    }
}

/// The segments of the line through `points`.
fn outline(points: &[(f32, f32)]) -> Vec<Segment> {
    points.windows(2).map(|pair| (pair[0], pair[1])).collect()
}

/// A gear of eight teeth around a small ring.
fn gear() -> Vec<Segment> {
    let around = |angle: f32, radius: f32| (angle.cos() * radius, angle.sin() * radius);
    let tooth = std::f32::consts::TAU / 8.0;
    let mut rim = Vec::new();
    let mut hole = Vec::new();
    for at in 0u16..8 {
        let middle = f32::from(at) * tooth;
        for (turn, radius) in [(-0.3, 9.0), (-0.17, 12.0), (0.17, 12.0), (0.3, 9.0)] {
            rim.push(around(middle + turn * tooth, radius));
        }
        for half in [0.0, 0.5] {
            hole.push(around(middle + half * tooth, 3.2));
        }
    }
    rim.push(rim[0]);
    hole.push(hole[0]);
    let mut segments = outline(&rim);
    segments.extend(outline(&hole));
    segments
}

/// What a press on the island landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickHit {
    /// The handle: the strip opens or closes.
    Handle,
    /// A button of the strip.
    Button(QuickButton),
    /// The strip between its buttons: taken, so the game does not see it, and nothing else.
    Strip,
}

/// What a finger lifting from the island does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickRelease {
    /// An action that was tapped: the caller does it (a key's is already done).
    Tapped(QuickButton),
    /// Nothing more for the caller.
    Taken,
}

/// What of the island a game's [`SettingsPolicy`] allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickBarPolicy {
    /// The island exists: drawn and pressed.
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
    /// What `policy` allows: no island when its quick bar is off, no Settings button without the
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

/// Where the island and its parts are in a window, in window pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickBarLayout {
    /// Everything that is drawn: the closed handle, or the open island.
    pub bounds: HudBounds,
    /// The area of the handle that takes a touch.
    pub handle: HudBounds,
    /// The open island.
    pub strip: Option<HudBounds>,
    /// The actions at least partly on the island, with the area each takes touches in (cut to
    /// the island); empty when closed.
    pub buttons: Vec<(QuickButton, HudBounds)>,
    /// How far the row can scroll sideways; 0 when it fits.
    pub max_scroll: i32,
    /// Where the island's middle lies down from its top edge: below a camera cutout.
    pub safe_top: u32,
    /// Window pixels per logical pixel.
    pub scale: f32,
    /// The scale of the built-in font the names are drawn at, when no face draws them.
    pub text_scale: u32,
    /// The pixels per em a face draws the names at.
    pub label_px: u32,
    /// The pitch of the row, the actions' places being this far apart.
    pitch: f32,
    /// The window's x of the first place's middle, before scrolling.
    first: f32,
}

impl QuickBarLayout {
    /// What window pixel `(x, y)` lands on, if it is on the island.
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

    /// The middle of the place of the action at `index` of all of them, scrolled by `scroll`.
    fn middle(&self, index: usize, scroll: f32) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let index = index as f32;
        self.first + index * self.pitch - scroll
    }
}

/// Everything the island's picture depends on: a picture made for an equal stamp is still right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickBarStamp {
    /// The window, in pixels.
    pub window: (u32, u32),
    /// The bits of the scale the island is laid out at.
    pub scale: u32,
    /// Fast-Forward is latched on (its action is lit).
    pub fast_forward: bool,
    /// [`QuickBar::revision`].
    pub revision: u64,
    /// Counts the changes of the face the names are drawn with (the owner's): a new face draws
    /// the picture again.
    pub font: u64,
}

/// A finger or the mouse on the island.
#[derive(Debug)]
struct Touch {
    id: u64,
    /// Where it pressed, and where it was last.
    start: (i32, i32),
    last: (i32, i32),
    hit: QuickHit,
    /// The key it holds.
    key: Option<QuickKey>,
    /// It moved too far to be a tap.
    dragged: bool,
}

/// See the [module](self).
#[derive(Debug, Default)]
pub struct QuickBar {
    moments_unkept: bool,
    expanded: bool,
    /// The game's own keys, at most [`MAX_GAME_KEYS`], neither Ctrl nor Sub.
    game_keys: Vec<QuickKey>,
    /// The fingers on the island.
    touches: Vec<Touch>,
    /// How far the row is scrolled, in window pixels.
    scroll: i32,
    /// What the mouse points at.
    hover: Option<QuickHit>,
    /// The height of a camera cutout or system bar at the top of the window, in window pixels.
    safe_top: u32,
    /// Counts the changes of what the island shows.
    revision: u64,
    /// The picture, premultiplied, the size of the island's bounds.
    image: Vec<Color>,
    /// What the picture was made for.
    image_stamp: Option<QuickBarStamp>,
    /// What of the island the game's policy allows.
    policy: QuickBarPolicy,
    /// The keys a manifest lists for the row, in place of Ctrl, Sub and the game's own.
    listed_keys: Option<Vec<QuickKey>>,
    /// The pack's accent colour, which lights an action that is on in place of amber.
    accent: Option<RgbColor>,
}

impl QuickBar {
    /// A closed island with no game keys, with every button.
    pub fn new() -> Self {
        Self::default()
    }

    /// A closed island with no game keys, as `policy` allows it ([`QuickBarPolicy::of`]).
    pub fn with_policy(policy: &SettingsPolicy) -> Self {
        let mut bar = Self::new();
        bar.set_policy(policy);
        bar
    }

    /// Takes what `policy` allows of the island. An island it takes away closes and lets go of every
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
        for touch in &mut self.touches {
            if touch
                .key
                .is_some_and(|key| !strip.contains(&QuickButton::Key(key)))
            {
                touch.key = None;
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

    /// What of the island the game's policy allows.
    pub fn policy(&self) -> QuickBarPolicy {
        self.policy
    }

    /// Whether the island exists at all: with no policy against it, it is drawn and pressed.
    pub fn is_enabled(&self) -> bool {
        self.policy.enabled
    }

    /// Changes with each change of what the island shows besides the Fast-Forward light: opened or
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

    /// Takes the height of a camera cutout or system bar at the window's top, which the island
    /// reaches down past.
    pub fn set_safe_top(&mut self, pixels: u32) {
        if self.safe_top != pixels {
            self.safe_top = pixels;
            self.changed();
        }
    }

    /// The rows from the window's top edge that the camera hole and the closed handle take at
    /// `scale`; the hole's alone where the policy takes the island away.
    pub fn closed_height(&self, scale: f32) -> u32 {
        let handle = if self.policy.enabled {
            pixels(TAB_SIZE.1 * scale)
        } else {
            0
        };
        self.safe_top + handle
    }

    /// Whether the strip is open.
    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Opens (`true`) or closes the strip.
    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded != expanded {
            self.expanded = expanded;
            self.scroll = 0;
            self.hover = None;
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

    /// Where the island is in a `width` x `height` window at `scale` window pixels a logical
    /// pixel, hanging from the middle of the top edge. `touch` is the scale without the player's
    /// interface size, the least the closed handle's touch area is sized by. An island the policy
    /// takes away covers no pixel.
    pub fn layout(&self, width: u32, height: u32, scale: f32, touch: f32) -> QuickBarLayout {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let px = |logical: f32| pixels(logical * scale);
        let top = self.safe_top;
        let centred = |across: u32| (signed(width) - signed(across)) / 2;
        let tab = HudBounds {
            x: centred(px(TAB_SIZE.0)),
            y: 0,
            width: px(TAB_SIZE.0),
            height: top + px(TAB_SIZE.1),
        };
        let reach = |logical: f32| pixels(logical * scale.max(touch));
        let handle = HudBounds {
            x: centred(reach(HANDLE_HIT.0)),
            y: 0,
            width: reach(HANDLE_HIT.0),
            height: top + reach(HANDLE_HIT.1),
        };
        let nothing = HudBounds {
            width: 0,
            height: 0,
            ..tab
        };
        let (bounds, handle) = if self.policy.enabled {
            (tab, handle)
        } else {
            (nothing, nothing)
        };
        let mut layout = QuickBarLayout {
            bounds,
            handle,
            strip: None,
            buttons: Vec::new(),
            max_scroll: 0,
            safe_top: top,
            scale,
            text_scale: text_scale(scale),
            label_px: px(LABEL_SIZE),
            pitch: 0.0,
            first: 0.0,
        };
        if self.expanded && self.policy.enabled {
            self.open_layout(width, height, &mut layout);
        }
        layout
    }

    /// Fills in the open island of `layout`.
    fn open_layout(&self, width: u32, height: u32, layout: &mut QuickBarLayout) {
        let scale = layout.scale;
        let buttons = self.buttons();
        #[allow(clippy::cast_precision_loss)]
        let (count, window) = (buttons.len().max(1) as f32, width as f32);
        let room = window - 2.0 * SIDE * scale;
        let wanted = count * PITCH * scale;
        // A crowded row gets closer together, then scrolls.
        let (panel, pitch, inset) = if wanted <= room {
            (wanted, PITCH * scale, 0.0)
        } else {
            let inner = room - 2.0 * ROW_INSET * scale;
            let mut pitch = inner / count;
            if pitch < LEAST_PITCH * scale {
                // A row that scrolls ends part way through a button, so the next one peeks in
                // under the edge's fade.
                let whole = (inner / (LEAST_PITCH * scale) - PEEK).floor().max(1.0);
                pitch = inner / (whole + PEEK);
            }
            (room, pitch, ROW_INSET * scale)
        };
        let row = count * pitch + 2.0 * inset;
        layout.max_scroll = whole((row - panel).max(0.0));
        let upright = height > width;
        let tall = if upright { HEIGHT.1 } else { HEIGHT.0 };
        let strip = HudBounds {
            x: whole((window - panel) / 2.0),
            y: 0,
            width: pixels(panel),
            height: layout.safe_top + pixels(tall * scale),
        };
        #[allow(clippy::cast_precision_loss)]
        let left = strip.x as f32;
        layout.pitch = pitch;
        layout.first = left + inset + pitch / 2.0;
        let scroll = self.scroll.clamp(0, layout.max_scroll);
        let item_width = pitch.min(64.0 * scale);
        layout.buttons = buttons
            .into_iter()
            .enumerate()
            .filter_map(|(at, button)| {
                #[allow(clippy::cast_precision_loss)]
                let middle = layout.middle(at, scroll as f32);
                let from = (middle - item_width / 2.0).max(left);
                let to = (middle + item_width / 2.0).min(left + panel);
                let at = HudBounds {
                    x: whole(from),
                    y: signed(layout.safe_top) + whole(ITEM_TOP * scale),
                    width: u32::try_from(whole(to - from)).unwrap_or(0),
                    height: pixels(ITEM_HEIGHT * scale),
                };
                // An action scrolled nearly out of sight is not pressed.
                (to - from >= item_width / 2.0).then_some((button, at))
            })
            .collect();
        // The handle is the grip at the island's foot.
        layout.handle.y = signed(strip.height) - whole(18.0 * scale);
        layout.handle.height = pixels(HANDLE_HIT.1 * scale);
        layout.strip = Some(strip);
        let reach = signed(layout.handle.height) + layout.handle.y;
        layout.bounds = HudBounds {
            height: strip.height.max(u32::try_from(reach).unwrap_or(0)),
            ..strip
        };
    }

    /// A finger `id` pressed at window pixel `(x, y)` of the island laid out as `layout`: a
    /// key's action holds its key until the finger lifts or drags away; everything else waits for
    /// the finger ([`Self::release`], [`Self::moved`]). What the press landed on, `None` when it
    /// missed (and the game is to have it). An island the policy takes away takes nothing.
    pub fn press(&mut self, id: u64, x: i32, y: i32, layout: &QuickBarLayout) -> Option<QuickHit> {
        if !self.policy.enabled {
            return None;
        }
        let hit = layout.hit(x, y)?;
        self.touches.retain(|touch| touch.id != id);
        let key = match hit {
            QuickHit::Button(QuickButton::Key(key)) => Some(key),
            _ => None,
        };
        self.touches.push(Touch {
            id,
            start: (x, y),
            last: (x, y),
            hit,
            key,
            dragged: false,
        });
        self.changed();
        Some(hit)
    }

    /// The finger `id` moved to `(x, y)`: pulling down opens the island, pushing up closes it,
    /// and sideways scrolls a row wider than the island. True when the finger is the island's.
    pub fn moved(&mut self, id: u64, x: i32, y: i32, layout: &QuickBarLayout) -> bool {
        let Some(at) = self.touches.iter().position(|touch| touch.id == id) else {
            return false;
        };
        let (slop, pull) = (whole(SLOP * layout.scale), whole(PULL * layout.scale));
        let touch = &mut self.touches[at];
        let (dx, dy) = (x - touch.start.0, y - touch.start.1);
        let step = x - touch.last.0;
        touch.last = (x, y);
        if !touch.dragged && dx.abs().max(dy.abs()) <= slop {
            return true;
        }
        touch.dragged = true;
        let upward = dy <= -pull && dx.abs() < -dy;
        let downward = dy >= pull && dx.abs() < dy;
        let closes = upward && self.expanded;
        let opens = downward && !self.expanded && touch.hit == QuickHit::Handle;
        let scrolls = layout.max_scroll > 0 && dx.abs() > dy.abs();
        // A finger sliding off a key still holds it, unless the slide moves the island.
        if (closes || opens || scrolls) && touch.key.take().is_some() {
            self.changed();
        }
        if closes {
            self.set_expanded(false);
        } else if opens {
            self.set_expanded(true);
        } else if scrolls {
            let scroll = (self.scroll - step).clamp(0, layout.max_scroll);
            if scroll != self.scroll {
                self.scroll = scroll;
                self.changed();
            }
        }
        true
    }

    /// The finger `id` lifted; `None` when it was not the island's. A finger that did not drag
    /// makes what it pressed happen: the handle opens or closes the island here, and the action
    /// it names, if it is still under the finger, is the caller's to do. A key it held is let go.
    pub fn release(&mut self, id: u64, layout: &QuickBarLayout) -> Option<QuickRelease> {
        let at = self.touches.iter().position(|touch| touch.id == id)?;
        let touch = self.touches.remove(at);
        self.changed();
        let tapped = !touch.dragged && layout.hit(touch.last.0, touch.last.1) == Some(touch.hit);
        Some(match touch.hit {
            QuickHit::Handle if tapped => {
                self.set_expanded(!self.expanded);
                QuickRelease::Taken
            }
            QuickHit::Button(button) if tapped => QuickRelease::Tapped(button),
            _ => QuickRelease::Taken,
        })
    }

    /// The mouse is at window pixel `(x, y)`, or `None` when it left the window. True when the
    /// island lights something else than before.
    pub fn hover(&mut self, at: Option<(i32, i32)>, layout: &QuickBarLayout) -> bool {
        let hover = at
            .and_then(|(x, y)| layout.hit(x, y))
            .filter(|&hit| hit != QuickHit::Strip);
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        self.changed();
        true
    }

    /// Lets go of every finger on the island and every key they held.
    pub fn release_all(&mut self) {
        if !self.touches.is_empty() || self.hover.is_some() {
            self.changed();
        }
        self.touches.clear();
        self.hover = None;
    }

    /// Whether a finger is on the island.
    pub fn is_touched(&self) -> bool {
        !self.touches.is_empty()
    }

    /// Whether a finger holds `key`.
    pub fn holds(&self, key: QuickKey) -> bool {
        self.touches.iter().any(|touch| touch.key == Some(key))
    }

    /// The keys the fingers on the island hold, for the front end to add to the game's input.
    pub fn input(&self) -> InputSnapshot {
        let mut input = InputSnapshot::default();
        for key in self.touches.iter().filter_map(|touch| touch.key) {
            key.hold(&mut input);
        }
        input
    }

    /// Draws the island laid out as `layout` on `canvas`, in straight alpha, moved by `-origin`;
    /// `fast_forward` lights the Fast-Forward action. The names are drawn with the canvas's
    /// [`font`](OverlayCanvas::font) when it has their glyphs, else with the built-in 8 x 8 font.
    /// An island the policy takes away draws nothing.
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
        let px = |logical: f32| pixels(logical * layout.scale);
        let tab = layout.strip.unwrap_or(layout.bounds);
        let (fill, radius) = match layout.strip {
            Some(_) => (PANEL, RADIUS),
            None => (TAB, TAB_RADIUS),
        };
        // The top corners lie above the window: the island hangs from its edge.
        let radius = px(radius).min(tab.width / 2);
        let (x, y) = (tab.x - origin.0, tab.y - origin.1);
        let above = signed(radius);
        let height = tab.height + radius;
        canvas.fill_rounded_rect(x, y - above, tab.width, height, radius, fill);
        if layout.strip.is_some() {
            canvas.stroke_rounded_rect(x, y - above, tab.width, height, radius, RIM);
            if layout.max_scroll > 0 {
                self.draw_faded_row(canvas, layout, fast_forward, origin);
            } else {
                self.draw_row(canvas, layout, fast_forward, origin);
            }
        }
        let (grip_w, grip_h) = (px(GRIP_SIZE.0), px(GRIP_SIZE.1));
        let (grip_y, ink) = match layout.strip {
            Some(_) => (signed(tab.height) - signed(px(10.0)), GRIP),
            None => (signed(layout.safe_top + px(5.0)), TAB_GRIP),
        };
        let ink = if self.hover == Some(QuickHit::Handle) {
            INK
        } else {
            ink
        };
        canvas.fill_rounded_rect(
            x + (signed(tab.width) - signed(grip_w)) / 2,
            grip_y - origin.1,
            grip_w,
            grip_h,
            grip_h / 2,
            ink,
        );
    }

    /// Draws the actions of the open island.
    /// [`Self::draw_row`] for a row that scrolls: it fades out toward each edge of the island
    /// past which it goes on.
    fn draw_faded_row(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        layout: &QuickBarLayout,
        fast_forward: bool,
        origin: (i32, i32),
    ) {
        let bounds = layout.bounds;
        let width = bounds.width as usize;
        if width == 0 {
            return;
        }
        let mut row = vec![Color::TRANSPARENT; width.saturating_mul(bounds.height as usize)];
        let mut apart =
            OverlayCanvas::from_slice(bounds.width, bounds.height, &mut row).with_font(canvas.font);
        self.draw_row(&mut apart, layout, fast_forward, (bounds.x, bounds.y));
        let scroll = self.scroll.clamp(0, layout.max_scroll);
        let (before, after) = (scroll > 0, scroll < layout.max_scroll);
        let fade = FADE * layout.scale;
        for (y, line) in (bounds.y - origin.1..).zip(row.chunks_exact(width)) {
            for (column, (x, &pixel)) in (0_u32..).zip((bounds.x - origin.0..).zip(line)) {
                if pixel.a == 0 {
                    continue;
                }
                #[allow(clippy::cast_precision_loss)]
                let (from_left, from_right) =
                    (column as f32 + 0.5, (bounds.width - column) as f32 - 0.5);
                let mut kept = 1.0_f32;
                if before {
                    kept = kept.min(from_left / fade);
                }
                if after {
                    kept = kept.min(from_right / fade);
                }
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let a = (f32::from(pixel.a) * kept.clamp(0.0, 1.0)).round() as u8;
                canvas.blend_pixel(x, y, Color { a, ..pixel });
            }
        }
    }

    fn draw_row(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        layout: &QuickBarLayout,
        fast_forward: bool,
        origin: (i32, i32),
    ) {
        let scale = layout.scale;
        let scroll = self.scroll.clamp(0, layout.max_scroll);
        let amber = self.accent.map_or(AMBER, accent::canvas);
        for (at, button) in self.buttons().into_iter().enumerate() {
            let lit = match button {
                QuickButton::FastForward => fast_forward,
                QuickButton::Key(key) => self.holds(key),
                QuickButton::Settings | QuickButton::Save | QuickButton::Messages => false,
            };
            let ink = if lit { amber } else { INK };
            #[allow(clippy::cast_precision_loss)]
            let middle = layout.middle(at, scroll as f32) - origin.0 as f32;
            #[allow(clippy::cast_precision_loss)]
            let top = layout.safe_top as f32 - origin.1 as f32;
            let pressed = self
                .touches
                .iter()
                .any(|touch| !touch.dragged && touch.hit == QuickHit::Button(button));
            if pressed || self.hover == Some(QuickHit::Button(button)) {
                let width = layout.pitch.min(64.0 * scale);
                canvas.fill_rounded_rect(
                    whole(middle - width / 2.0),
                    whole(top + ITEM_TOP * scale),
                    pixels(width),
                    pixels(ITEM_HEIGHT * scale),
                    pixels(10.0 * scale),
                    if pressed { HELD } else { HOVER },
                );
            }
            let cell = HudBounds {
                x: whole(middle - layout.pitch / 2.0),
                y: whole(top + NAME_AT * scale - 8.0 * scale),
                width: pixels(layout.pitch),
                height: pixels(16.0 * scale),
            };
            if let Some(icon) = button.icon() {
                let at = |(x, y): (f32, f32)| (middle + x * scale, top + (ICON_AT + y) * scale);
                let icon: Vec<Segment> = icon.iter().map(|&(a, b)| (at(a), at(b))).collect();
                canvas.stroke_segments(&icon, (ICON_LINE * scale).max(1.0), ink);
                draw_label(canvas, &button.label(), cell, layout, ink);
            } else {
                let letters = QuickBarLayout {
                    label_px: pixels(LETTERS_SIZE * scale),
                    buttons: Vec::new(),
                    ..*layout
                };
                let row = HudBounds {
                    y: whole(top + 22.0 * scale),
                    height: pixels(20.0 * scale),
                    ..cell
                };
                draw_label(canvas, &button.label(), row, &letters, ink);
            }
            if lit {
                canvas.fill_rounded_rect(
                    whole(middle - DOT * scale),
                    whole(top + (DOT_AT - DOT) * scale),
                    pixels(2.0 * DOT * scale),
                    pixels(2.0 * DOT * scale),
                    pixels(DOT * scale),
                    amber,
                );
            }
        }
    }

    /// Composites the island laid out as `layout` over `pixels`, a `layer_width` wide layer of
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

    /// Draws the picture of the island laid out as `layout` anew, premultiplied, its labels in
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

/// The scale of the built-in 8 x 8 font at a layout scale: about 11 logical pixels tall.
fn text_scale(scale: f32) -> u32 {
    pixels(scale * 11.0 / 8.0).max(1).min(u32::from(u8::MAX))
}

/// `value` window pixels, rounded, at least 1.
/// The height of the open island at `scale`, in window pixels.
pub(crate) fn open_height(scale: f32) -> u32 {
    pixels(HEIGHT.1 * scale)
}

fn pixels(value: f32) -> u32 {
    // A pixel count far below u32's range; the cast saturates on anything stranger.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rounded = value.round().max(1.0) as u32;
    rounded
}

/// `value` rounded to a signed pixel coordinate.
fn whole(value: f32) -> i32 {
    // The cast saturates on anything stranger.
    #[allow(clippy::cast_possible_truncation)]
    let rounded = value.round() as i32;
    rounded
}

/// `value` as a signed pixel coordinate.
fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Whether window pixel `(x, y)` is inside `bounds`.
fn contains(bounds: HudBounds, x: i32, y: i32) -> bool {
    let inside = |v: i32, start: i32, len: u32| {
        i64::from(v) >= i64::from(start) && i64::from(v) < i64::from(start) + i64::from(len)
    };
    inside(x, bounds.x, bounds.width) && inside(y, bounds.y, bounds.height)
}

#[cfg(test)]
mod branding_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;
