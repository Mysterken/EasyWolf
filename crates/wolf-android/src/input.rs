//! The on-screen gamepad: multi-finger touches netted into an
//! [`InputSnapshot`].
//!
//! The D-pad sits in the lower-left corner, the four action buttons in a
//! diamond in the lower-right:
//!
//! | Control    | Key   | Snapshot field |
//! | ---------- | ----- | -------------- |
//! | D-pad      | arrows | `up` `down` `left` `right` (two at a diagonal) |
//! | Confirm    | Z     | `action`       |
//! | Cancel     | X     | `cancel`       |
//! | Sub        | C     | `sub`          |
//! | Dash       | Shift | `sub`          |
//! | Game area  | -     | - (the mouse) |
//!
//! Dash drives `sub` like the desktop's Shift: Game.exe has no sprint
//! Every control also holds its keyboard key in
//! [`InputSnapshot::keys`] for command 123. A finger on the game area is
//! not a button: it drives the game's mouse (tap = left click, long press =
//! right click, see `wolf_host::PointerInput`).
//!
//! Three fingers tapped together are the developer HUD gesture
//! ([`TouchTracker::take_hud_tap`]) on the game area: the diagnostic overlay
//! steps to its next tab. The gamepad reads nothing while it is under way.
//!
//! A touch keeps the control it started on until the finger lifts, so a
//! thumb drifting off a button does not let go of it. This module knows
//! nothing of winit or Android: the host feeds it pointer ids and window
//! pixel positions.

use wolf_core::{Direction, InputSnapshot};
use wolf_host::custom_controls::{ButtonLatch, ControlTarget, OrientationLayout, TouchPreset};
use wolf_host::pack_config::{PadButtonLayout, TouchLayoutConfig};
use wolf_host::{ButtonLayout, DpadStyle, PadLayout, PlayerSettings};

use crate::hardware_keys::hold_target;
use crate::hud::DpadView;
use crate::hud::custom::ItemView;

mod custom_touch;
mod touch_layout;

pub use custom_touch::{
    CustomPad, PILL_HALF_HEIGHT, PILL_HALF_LENGTH, PadItem, PadItemKind, nearest_corner,
    offsets_for, place,
};

/// Fraction of the D-pad radius, from its center, where no direction is read.
pub const DEAD_ZONE: f64 = 0.15;

/// The D-pad's radius as a fraction of the shorter screen side, on a screen wider than tall and
/// on one taller than wide.
const DPAD_RADIUS: (f64, f64) = (70.0 / 390.0, 75.0 / 390.0);
/// An action button's radius, same unit.
const BUTTON_RADIUS: (f64, f64) = (26.0 / 390.0, 30.0 / 390.0);
/// The distance from the diamond's middle to each button, in button radii.
const DIAMOND_ARM: f64 = 46.0 / 26.0;
/// The distance between neighbours of the arc and the row, in button radii.
const BUTTON_SPACING: f64 = 2.0;
/// Gap between a custom control and the screen edge, as a fraction of the shorter side.
const MARGIN: f64 = 0.04;
/// The longest side the controls are sized from, in pixels: a thumb does not
/// double when a foldable opens.
const MAX_UNIT: f64 = 1080.0;
/// A touch within this many button radii of a button's center presses it; neighbours are
/// farther apart than that, so the nearest one wins.
const BUTTON_HIT: f64 = 1.3;

/// The arrows a finger on the D-pad holds: one for a cardinal, two for a diagonal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DpadDirections {
    /// Whether the up direction is held.
    pub up: bool,
    /// Whether the down direction is held.
    pub down: bool,
    /// Whether the left direction is held.
    pub left: bool,
    /// Whether the right direction is held.
    pub right: bool,
}

impl DpadDirections {
    /// Nothing held.
    pub const NONE: Self = Self {
        up: false,
        down: false,
        left: false,
        right: false,
    };

    /// The arrows `direction` holds: none for `None`.
    pub fn of(direction: Option<Direction>) -> Self {
        Self {
            up: direction == Some(Direction::Up),
            down: direction == Some(Direction::Down),
            left: direction == Some(Direction::Left),
            right: direction == Some(Direction::Right),
        }
    }

    /// Whether any arrow is held.
    pub fn any(self) -> bool {
        self.up || self.down || self.left || self.right
    }

    /// Whether the arrow toward `direction` is held.
    pub fn holds(self, direction: Direction) -> bool {
        match direction {
            Direction::Up => self.up,
            Direction::Down => self.down,
            Direction::Left => self.left,
            _ => self.right,
        }
    }

    /// The only direction held: `None` for nothing and for a diagonal.
    pub fn cardinal(self) -> Option<Direction> {
        [
            Direction::Up,
            Direction::Down,
            Direction::Left,
            Direction::Right,
        ]
        .into_iter()
        .find(|&direction| self.holds(direction))
        .filter(|_| {
            [self.up, self.down, self.left, self.right]
                .iter()
                .filter(|&&h| h)
                .count()
                == 1
        })
    }

    /// The arrows a stick pulled `(dx, dy)` from its center holds: none within `dead_zone` of
    /// it, else those of the one of eight 45-degree sectors the pull points into, the four between
    /// the cardinals being diagonals (two arrows). Screen y grows downward.
    pub fn eight_way(dx: f64, dy: f64, dead_zone: f64) -> Self {
        if dx.hypot(dy) < dead_zone {
            return Self::NONE;
        }
        // Screen y grows downward, so the angle runs clockwise from the right.
        let eighths = dy.atan2(dx) / std::f64::consts::FRAC_PI_4;
        #[allow(clippy::cast_possible_truncation)]
        Self::of_sector(eighths.round() as i32)
    }

    /// The game input of these arrows alone: the directions, and the arrow keys command 123
    /// reads.
    pub fn snapshot(self) -> InputSnapshot {
        let mut snapshot = InputSnapshot {
            up: self.up,
            down: self.down,
            left: self.left,
            right: self.right,
            ..InputSnapshot::default()
        };
        let keys = [
            ("ArrowUp", self.up),
            ("ArrowDown", self.down),
            ("ArrowLeft", self.left),
            ("ArrowRight", self.right),
        ];
        for (name, held) in keys {
            if let Some(dik) = wolf_core::dik_code(name) {
                snapshot.keys.set(dik, held);
            }
        }
        snapshot
    }

    /// The arrows of the 45-degree sector `sector` (0 is right, then clockwise on the screen:
    /// down-right, down, down-left, left, up-left, up, up-right).
    fn of_sector(sector: i32) -> Self {
        let (up, down, left, right) = match sector.rem_euclid(8) {
            0 => (false, false, false, true),
            1 => (false, true, false, true),
            2 => (false, true, false, false),
            3 => (false, true, true, false),
            4 => (false, false, true, false),
            5 => (true, false, true, false),
            6 => (true, false, false, false),
            _ => (true, false, false, true),
        };
        Self {
            up,
            down,
            left,
            right,
        }
    }
}

/// What a finger is doing on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchControl {
    /// The directional pad.
    Dpad,
    /// Action (Z / Enter).
    Confirm,
    /// Cancel / menu (X / Escape).
    Cancel,
    /// Sub (C).
    Sub,
    /// Dash (Shift).
    Dash,
    /// A button of the player's own touch layout, by its id in that layout.
    Custom(u32),
    /// A finger on the game itself: the mouse, not a button.
    GameArea,
}

impl TouchControl {
    /// The four action buttons, in the order the diamond lists them.
    pub const BUTTONS: [Self; 4] = [Self::Confirm, Self::Cancel, Self::Sub, Self::Dash];
}

/// Which of the action buttons the gamepad shows, chosen by what the game reads
/// ([`wolf_core::KeyRequirements`]). Sub and Dash are one input in the engine, so a game that
/// reads Sub needs no second button for Dash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadMode {
    /// Confirm, Cancel, Sub and Dash: the pad of a game not yet scanned, or one that reads the
    /// keyboard (which may want Shift).
    #[default]
    Classic,
    /// Confirm and Cancel.
    Two,
    /// Confirm, Cancel and Sub.
    Three,
    /// Confirm, Cancel, Sub and pad button 4, which takes the place of Dash.
    Four,
}

impl PadMode {
    /// The pad for a game that reads `found`.
    pub fn of(found: &wolf_core::KeyRequirements) -> Self {
        if found.button_4 || found.extended_buttons {
            Self::Four
        } else if found.keyboard {
            Self::Classic
        } else if found.sub {
            Self::Three
        } else {
            Self::Two
        }
    }

    /// The pad a pack's `pad_buttons` names; `None` for [`PadButtonLayout::Auto`], which leaves
    /// the choice to the controls scan ([`Self::of`]).
    pub fn from_layout(layout: PadButtonLayout) -> Option<Self> {
        match layout {
            PadButtonLayout::Auto => None,
            PadButtonLayout::Two => Some(Self::Two),
            PadButtonLayout::Three => Some(Self::Three),
            PadButtonLayout::Four => Some(Self::Four),
            PadButtonLayout::Classic => Some(Self::Classic),
        }
    }

    /// Whether the pad draws `control` and lets it be held.
    pub fn shows(self, control: TouchControl) -> bool {
        match control {
            TouchControl::Confirm | TouchControl::Cancel => true,
            TouchControl::Sub => self != Self::Two,
            TouchControl::Dash => matches!(self, Self::Classic | Self::Four),
            TouchControl::Dpad | TouchControl::Custom(_) | TouchControl::GameArea => false,
        }
    }
}

/// A circle on the screen, in window pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Circle {
    /// Center's horizontal position, in surface pixels.
    pub x: f64,
    /// Center's vertical position, in surface pixels.
    pub y: f64,
    /// Radius, in surface pixels.
    pub radius: f64,
}

impl Circle {
    pub(crate) fn distance_to(&self, x: f64, y: f64) -> f64 {
        (x - self.x).hypot(y - self.y)
    }
}

/// How the player has set the gamepad: which of it shows, how big, how opaque, on which side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadOptions {
    /// `Classic` shows the D-pad and the buttons; `Off` shows none, so every finger is on the
    /// game.
    pub layout: PadLayout,
    /// The directional control: a cross, an octagon, a joystick, or none (drag to walk). Never
    /// [`DpadStyle::Automatic`], which [`Self::for_game`] settles.
    pub style: DpadStyle,
    /// `0.10..=1.00`; the default `0.50` is the look the gamepad always had.
    pub opacity: f32,
    /// `0.60..=1.50`: the controls' size, as a factor of the standard one.
    pub scale: f32,
    /// The D-pad on the right and the buttons on the left.
    pub left_handed: bool,
    /// Confirm and Cancel stand in each other's place ([`ButtonLayout::ConfirmRight`]).
    pub confirm_right: bool,
    /// A pack's offsets for the controls and the shape of the buttons; none for a game that is
    /// not packaged.
    pub touch_layout: TouchLayoutConfig,
}

impl Default for PadOptions {
    fn default() -> Self {
        Self::from_settings(&PlayerSettings::default())
    }
}

impl PadOptions {
    /// The gamepad `settings` ask for while no game runs.
    pub fn from_settings(settings: &PlayerSettings) -> Self {
        Self::for_game(settings, 4)
    }

    /// The gamepad `settings` ask for in a game whose hero moves in `hero_directions` directions.
    pub fn for_game(settings: &PlayerSettings, hero_directions: u8) -> Self {
        Self {
            layout: settings.pad_layout,
            style: settings.dpad_style.for_hero_directions(hero_directions),
            opacity: settings.pad_opacity,
            scale: settings.pad_scale,
            left_handed: settings.left_handed,
            confirm_right: settings.button_layout == ButtonLayout::ConfirmRight,
            touch_layout: TouchLayoutConfig::default(),
        }
    }

    /// These options with the pack's touch layout (`SettingsPolicy::controls().touch_layout()`).
    #[must_use]
    pub fn with_touch_layout(self, touch_layout: TouchLayoutConfig) -> Self {
        Self {
            touch_layout: touch_layout.sanitized(),
            ..self
        }
    }

    /// These options as the layout editor shows the pad: always drawn, and the dynamic joystick
    /// (which appears only under a finger) as the joystick that rests where the layout puts it.
    #[must_use]
    pub fn for_editing(self) -> Self {
        Self {
            layout: PadLayout::Classic,
            style: match self.style {
                DpadStyle::DynamicJoystick => DpadStyle::Joystick,
                style => style,
            },
            ..self
        }
    }

    /// Whether the D-pad and the buttons are drawn and can be held.
    pub fn shows_controls(&self) -> bool {
        self.layout != PadLayout::Off
    }

    /// Whether the directional control is drawn at rest and can be held there: the pad is shown
    /// and the style is not [`DpadStyle::DynamicJoystick`], whose joystick appears under a finger
    /// that lands on the directional half of the screen.
    pub fn shows_dpad(&self) -> bool {
        self.shows_controls() && self.style.shows_dpad()
    }

    /// The factor the standard translucency is multiplied by: 1.0 at the default opacity,
    /// 2.0 at fully opaque. A value that is no number is the default.
    pub fn alpha_factor(&self) -> f32 {
        if self.opacity.is_finite() {
            self.opacity.clamp(0.0, 1.0) / DEFAULT_OPACITY
        } else {
            1.0
        }
    }

    fn size_factor(&self) -> f64 {
        if self.scale.is_finite() {
            f64::from(self.scale).clamp(MIN_SCALE, MAX_SCALE)
        } else {
            1.0
        }
    }
}

/// The opacity the standard look was drawn at.
const DEFAULT_OPACITY: f32 = 0.5;
/// The smallest and largest factor the controls are sized by.
const MIN_SCALE: f64 = 0.3;
const MAX_SCALE: f64 = 3.0;

/// Where the controls are for a window size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudLayout {
    /// The directional pad.
    pub dpad: Circle,
    /// The confirm button.
    pub confirm: Circle,
    /// The cancel button.
    pub cancel: Circle,
    /// The sub-menu button.
    pub sub: Circle,
    /// The dash button.
    pub dash: Circle,
    /// The D-pad and the buttons are there to be held. When they are not, every touch is on the
    /// game.
    pub visible: bool,
    /// The directional control the D-pad circle holds.
    pub style: DpadStyle,
    /// The D-pad is there to be held: the controls are visible and the style draws one. The
    /// buttons are held whatever this says. The dynamic joystick is there only while a finger
    /// holds it, where that finger landed.
    pub dpad_visible: bool,
    /// Which action buttons there are ([`PadMode`]).
    pub mode: PadMode,
    /// The player's own layout is in force: the four standard buttons are not there, and the
    /// D-pad circle is where the layout puts it ([`TouchTracker::set_custom_layout`]).
    pub custom: bool,
}

impl HudLayout {
    /// The layout for a `width` x `height` window, sized by its shorter side
    /// (up to `MAX_UNIT`) so it fits a phone held either way and does not
    /// grow past a thumb on a tablet or an unfolded foldable.
    pub fn new(width: u32, height: u32) -> Self {
        Self::with_options(width, height, &PadOptions::default())
    }

    /// [`Self::new`] with the player's gamepad: the controls `options.scale` times their
    /// standard size, and the D-pad and the buttons on each other's side when `left_handed`. The
    /// circles are laid out whatever the layout; `visible` says whether they count.
    pub fn with_options(width: u32, height: u32, options: &PadOptions) -> Self {
        let (w, h) = (f64::from(width), f64::from(height));
        let places = touch_layout::Places::of(
            w,
            h,
            options.size_factor(),
            options.touch_layout.button_arrangement,
        );
        let radius = places.button_radius;
        let dpad_radius = places.dpad_radius;
        let (dpad_x, cx) = if options.left_handed {
            (w - places.dpad.0, w - places.buttons.0)
        } else {
            (places.dpad.0, places.buttons.0)
        };
        let frame = touch_layout::Frame {
            width: w,
            height: h,
            margin: places.margin,
            radius,
            spacing: radius * BUTTON_SPACING,
            arm: radius * DIAMOND_ARM,
            left_handed: options.left_handed,
            confirm_right: options.confirm_right,
        };
        let (dpad_x, dpad_y) = touch_layout::place_dpad(
            &frame,
            &options.touch_layout,
            places.unit,
            (dpad_x, places.dpad.1),
            dpad_radius,
        );
        let dpad = Circle {
            x: dpad_x,
            y: dpad_y,
            radius: dpad_radius,
        };
        let buttons = touch_layout::place_buttons(
            &frame,
            &options.touch_layout,
            places.unit,
            (cx, places.buttons.1),
        )
        .map(|(x, y)| Circle { x, y, radius });
        Self {
            dpad,
            confirm: buttons[0],
            cancel: buttons[1],
            sub: buttons[2],
            dash: buttons[3],
            visible: options.shows_controls(),
            style: options.style,
            dpad_visible: options.shows_dpad(),
            mode: PadMode::Classic,
            custom: false,
        }
    }

    /// This layout with the buttons of `mode`.
    #[must_use]
    pub fn with_mode(self, mode: PadMode) -> Self {
        Self { mode, ..self }
    }

    /// The circle drawn for an action button; `None` for the D-pad, the
    /// game area and a button the pad does not show ([`PadMode`]).
    pub fn button(&self, control: TouchControl) -> Option<Circle> {
        if self.custom || !self.mode.shows(control) {
            return None;
        }
        match control {
            TouchControl::Confirm => Some(self.confirm),
            TouchControl::Cancel => Some(self.cancel),
            TouchControl::Sub => Some(self.sub),
            TouchControl::Dash => Some(self.dash),
            TouchControl::Dpad | TouchControl::Custom(_) | TouchControl::GameArea => None,
        }
    }

    /// The control a finger landing at `(x, y)` takes hold of.
    pub fn classify(&self, x: f64, y: f64) -> TouchControl {
        if !self.visible {
            return TouchControl::GameArea;
        }
        if self.dpad_visible && self.dpad.distance_to(x, y) <= self.dpad.radius {
            return TouchControl::Dpad;
        }
        TouchControl::BUTTONS
            .into_iter()
            .filter_map(|control| {
                let circle = self.button(control)?;
                let distance = circle.distance_to(x, y);
                (distance <= circle.radius * BUTTON_HIT).then_some((distance, control))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(TouchControl::GameArea, |(_, control)| control)
    }

    /// Whether `x` lies in the half of a `width` wide screen where a finger takes hold of the
    /// dynamic joystick: the left half, or the right one for the left-handed.
    pub fn in_directional_half(x: f64, width: u32, left_handed: bool) -> bool {
        let middle = f64::from(width) * 0.5;
        if left_handed { x >= middle } else { x < middle }
    }

    /// The arrows a finger at `(x, y)` holds on the D-pad for its [`DpadStyle`]: none inside the
    /// dead zone and none for drag to walk. The cross reads one of its four directions
    /// ([`Self::dpad_direction`]); the octagon and the joystick cut the circle into eight sectors
    /// of 45 degrees, the four between the cardinals being diagonals (two arrows).
    pub fn dpad_directions(&self, x: f64, y: f64) -> DpadDirections {
        let (dx, dy) = (x - self.dpad.x, y - self.dpad.y);
        if dx.hypot(dy) < self.dpad.radius * DEAD_ZONE {
            return DpadDirections::NONE;
        }
        match self.style {
            DpadStyle::Automatic | DpadStyle::Cross4Way => {
                DpadDirections::of(self.dpad_direction(x, y))
            }
            DpadStyle::Octagon8Way | DpadStyle::Joystick | DpadStyle::DynamicJoystick => {
                DpadDirections::eight_way(dx, dy, 0.0)
            }
        }
    }

    /// Where a finger at `(x, y)` pulls the joystick's knob from the D-pad's center: the offset
    /// itself, shortened to the pad's radius when the finger is farther.
    pub fn knob_offset(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x - self.dpad.x, y - self.dpad.y);
        let distance = dx.hypot(dy);
        if distance > self.dpad.radius && distance > 0.0 {
            let k = self.dpad.radius / distance;
            (dx * k, dy * k)
        } else {
            (dx, dy)
        }
    }

    /// The direction a finger at `(x, y)` holds on the D-pad: none inside the
    /// dead zone, else the dominant axis (vertical on a tie). Distance beyond
    /// the pad's edge does not matter, so a drag can leave the circle.
    pub fn dpad_direction(&self, x: f64, y: f64) -> Option<Direction> {
        let (dx, dy) = (x - self.dpad.x, y - self.dpad.y);
        if dx.hypot(dy) < self.dpad.radius * DEAD_ZONE {
            return None;
        }
        Some(if dx.abs() > dy.abs() {
            if dx > 0.0 {
                Direction::Right
            } else {
                Direction::Left
            }
        } else if dy > 0.0 {
            Direction::Down
        } else {
            Direction::Up
        })
    }
}

/// Fingers a developer HUD tap needs, down together.
const HUD_TAP_FINGERS: usize = 3;
/// Ticks the fingers of a tap may stay down.
const HUD_TAP_TICKS: u32 = 30;
/// How far a finger of a tap may drift, as a fraction of the window's
/// shorter side.
const HUD_TAP_SLOP: f64 = 0.04;

/// How far a finger of a tap may drift on a `width` x `height` window.
fn tap_slop(width: u32, height: u32) -> f64 {
    f64::from(width.min(height)) * HUD_TAP_SLOP
}

#[derive(Debug, Clone, Copy)]
struct Touch {
    id: u64,
    x: f64,
    y: f64,
    /// Where the finger landed.
    start: (f64, f64),
    control: TouchControl,
}

/// The fingers on the screen since the first landed, for the HUD tap.
#[derive(Debug, Clone, Copy, Default)]
struct Gesture {
    /// The most fingers down together on the game area.
    peak: usize,
    /// Ticks since the first finger landed.
    ticks: u32,
    /// A finger drifted past the slop.
    drifted: bool,
}

impl Gesture {
    /// Three fingers or more were down: the gesture owns the touches.
    fn is_hud(&self) -> bool {
        self.peak >= HUD_TAP_FINGERS
    }

    /// Whether the fingers, all lifted now, made a tap.
    fn is_tap(&self) -> bool {
        self.is_hud() && !self.drifted && self.ticks <= HUD_TAP_TICKS
    }
}

/// The fingers on the screen, netted into one gamepad state.
#[derive(Debug, Clone)]
pub struct TouchTracker {
    layout: HudLayout,
    /// The window the controls are laid out for.
    screen: (u32, u32),
    options: PadOptions,
    /// Which action buttons the game wants.
    mode: PadMode,
    /// A mode asked for while a finger held a button it would change.
    next_mode: Option<PadMode>,
    /// In the order the fingers landed.
    touches: Vec<Touch>,
    /// While off (an input box is open), new touches are ignored.
    enabled: bool,
    gesture: Gesture,
    /// A three-finger tap happened and has not been taken.
    hud_tap: bool,
    /// How far a finger of a tap may drift, in pixels.
    slop: f64,
    /// The player's own layout, when there is one.
    custom: Option<CustomRuntime>,
    preset: TouchPreset,
    /// A tap has Dash held under [`TouchPreset::DashStaysOn`].
    dash_latched: bool,
}

/// The player's own touch layout in force: what it asks for, where it sits on this window, and
/// which of its buttons are held or latched.
#[derive(Debug, Clone)]
struct CustomRuntime {
    layout: OrientationLayout,
    pad: CustomPad,
    /// The window is taller than wide: the portrait list is the one in force.
    portrait: bool,
    /// The hold or latch of each button that was pressed, by control id.
    latches: Vec<(u32, ButtonLatch)>,
    /// A button bound to the settings was pressed since the last [`TouchTracker::take_settings_request`].
    settings_requested: bool,
}

impl CustomRuntime {
    fn latch_mut(&mut self, id: u32) -> &mut ButtonLatch {
        let at = self.latches.iter().position(|(held, _)| *held == id);
        let at = at.unwrap_or_else(|| {
            self.latches.push((id, ButtonLatch::default()));
            self.latches.len() - 1
        });
        &mut self.latches[at].1
    }

    /// Whether the button `id` presses its target now: down, or latched.
    fn active(&self, id: u32) -> bool {
        let Some((_, behavior)) = self.pad.item(id).and_then(PadItem::button) else {
            return false;
        };
        self.latches
            .iter()
            .find(|(held, _)| *held == id)
            .is_some_and(|(_, latch)| latch.is_active(behavior))
    }
}

/// What a finger landing on the pad while an input box is open does to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryButton {
    /// The button that confirms: submits the box.
    Confirm,
    /// The button that cancels it.
    Cancel,
}

impl TouchTracker {
    /// Creates a tracker for a surface of `width` by `height` pixels.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            layout: HudLayout::new(width, height),
            screen: (width, height),
            options: PadOptions::default(),
            mode: PadMode::Classic,
            next_mode: None,
            touches: Vec::new(),
            enabled: true,
            gesture: Gesture::default(),
            hud_tap: false,
            slop: tap_slop(width, height),
            custom: None,
            preset: TouchPreset::Automatic,
            dash_latched: false,
        }
    }

    /// Returns where the pad's controls sit.
    pub fn layout(&self) -> &HudLayout {
        &self.layout
    }

    /// Re-lays the controls out for a new window size; fingers keep what
    /// they hold.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.screen = (width, height);
        self.relayout();
        self.slop = tap_slop(width, height);
        self.retain_live_touches();
        self.sync_dynamic_joystick();
    }

    /// Returns the pad options in force.
    pub fn options(&self) -> &PadOptions {
        &self.options
    }

    /// Takes the player's gamepad settings and lays the controls out again. Fingers keep what
    /// they hold, except that controls which are gone are let go of: the fingers that held them
    /// go on to be nothing, rather than a stuck button.
    pub fn set_options(&mut self, options: PadOptions) {
        if self.options == options {
            return;
        }
        self.options = options;
        self.relayout();
        if !self.layout.visible {
            self.touches
                .retain(|touch| touch.control == TouchControl::GameArea);
        } else if !self.layout.dpad_visible && self.layout.style != DpadStyle::DynamicJoystick {
            self.touches
                .retain(|touch| touch.control != TouchControl::Dpad);
        }
        self.retain_live_touches();
        self.sync_dynamic_joystick();
    }

    /// Lays the controls out for the window, the options and the buttons the game wants; the
    /// player's own layout, when there is one, places the D-pad and the buttons in their stead.
    fn relayout(&mut self) {
        let mode = match self.preset {
            TouchPreset::Simple | TouchPreset::TapToWalk if self.custom.is_none() => PadMode::Two,
            _ => self.mode,
        };
        let mut layout =
            HudLayout::with_options(self.screen.0, self.screen.1, &self.options).with_mode(mode);
        layout.dpad_visible &= self.has_dpad_control();
        if let Some(custom) = &mut self.custom {
            let portrait = self.screen.1 > self.screen.0;
            if custom.portrait != portrait {
                // The other list's controls are other controls: nothing stays latched.
                custom.portrait = portrait;
                custom.latches.clear();
            }
            custom.pad = CustomPad::for_screen(&custom.layout, self.screen, &self.options);
            layout.custom = true;
            layout.dpad_visible = self.options.shows_dpad() && custom.pad.dpad().is_some();
            if let Some(dpad) = custom.pad.dpad() {
                layout.dpad = dpad.circle;
            }
        }
        if !layout.visible || !layout.mode.shows(TouchControl::Dash) {
            self.dash_latched = false;
        }
        self.layout = layout;
    }

    /// Takes the preset of the standard pad (`Automatic` for none): which of its controls there
    /// are, and whether Dash is held by a tap. A layout of the player's own is placed as it says.
    pub fn set_preset(&mut self, preset: TouchPreset) {
        if self.preset == preset {
            return;
        }
        self.preset = preset;
        self.dash_latched = false;
        self.relayout();
        let layout = self.layout;
        self.touches.retain(|touch| match touch.control {
            TouchControl::Dpad => layout.dpad_visible,
            TouchControl::Confirm
            | TouchControl::Cancel
            | TouchControl::Sub
            | TouchControl::Dash => layout.mode.shows(touch.control),
            TouchControl::Custom(_) | TouchControl::GameArea => true,
        });
        self.sync_dynamic_joystick();
    }

    /// The preset in force.
    pub fn preset(&self) -> TouchPreset {
        self.preset
    }

    /// Whether the preset takes the pad away so that the player walks by tapping the game.
    pub fn walks_by_tapping(&self) -> bool {
        self.preset == TouchPreset::TapToWalk
            && self.options.shows_controls()
            && self
                .custom
                .as_ref()
                .is_none_or(|custom| custom.pad.dpad().is_none())
    }

    /// Lets go of the fingers whose control the layout no longer has, and of the latches whose
    /// finger is gone.
    fn retain_live_touches(&mut self) {
        if let Some(custom) = &self.custom {
            let has_dpad = custom.pad.dpad().is_some();
            self.touches.retain(|touch| match touch.control {
                TouchControl::Custom(id) => custom.pad.item(id).is_some_and(|i| !i.is_dpad()),
                TouchControl::Dpad => has_dpad,
                _ => true,
            });
        }
        self.sync_latches();
    }

    /// Takes the player's own touch layout (`None`: the standard pad). The D-pad and the buttons
    /// are placed as it says, for the portrait or the landscape list by the window's shape;
    /// fingers on controls it no longer has are let go of and every latch is cleared.
    pub fn set_custom_layout(&mut self, layout: Option<OrientationLayout>) {
        let unchanged = match (&self.custom, &layout) {
            (None, None) => true,
            (Some(custom), Some(layout)) => custom.layout == *layout,
            _ => false,
        };
        if unchanged {
            return;
        }
        self.custom = layout.map(|layout| CustomRuntime {
            pad: CustomPad::default(),
            portrait: self.screen.1 > self.screen.0,
            latches: Vec::new(),
            settings_requested: false,
            layout,
        });
        // A finger on a button of the old layout is on nothing of the new one.
        self.touches
            .retain(|touch| !matches!(touch.control, TouchControl::Custom(_)));
        self.relayout();
        self.retain_live_touches();
        self.sync_dynamic_joystick();
    }

    /// The player's own touch layout in force.
    pub fn custom_layout(&self) -> Option<&OrientationLayout> {
        self.custom.as_ref().map(|custom| &custom.layout)
    }

    /// Where the controls of the player's own layout are on this window; `None` for the
    /// standard pad.
    pub fn custom_pad(&self) -> Option<&CustomPad> {
        self.custom.as_ref().map(|custom| &custom.pad)
    }

    /// Whether a finger could land on a directional control: the standard pad's, or the one the
    /// player's own layout has.
    fn has_dpad_control(&self) -> bool {
        self.custom
            .as_ref()
            .map_or(self.preset != TouchPreset::TapToWalk, |custom| {
                custom.pad.dpad().is_some()
            })
    }

    /// Clears what the player's buttons hold: fingers down and toggles latched.
    pub fn clear_latches(&mut self) {
        self.dash_latched = false;
        if let Some(custom) = &mut self.custom {
            custom.latches.clear();
            custom.settings_requested = false;
        }
        self.apply_next_mode();
    }

    /// Lets go of the buttons no finger holds any more.
    fn sync_latches(&mut self) {
        let Some(custom) = &mut self.custom else {
            return;
        };
        let touches = &self.touches;
        for (id, latch) in &mut custom.latches {
            if !touches
                .iter()
                .any(|touch| touch.control == TouchControl::Custom(*id))
            {
                latch.release();
            }
        }
    }

    /// A finger landed on the button `id`: it is down, and a toggle flips.
    fn press_custom(&mut self, id: u32) {
        let Some(custom) = &mut self.custom else {
            return;
        };
        let Some((target, behavior)) = custom.pad.item(id).and_then(PadItem::button) else {
            return;
        };
        if custom.latch_mut(id).press(behavior) && target == ControlTarget::Settings {
            custom.settings_requested = true;
        }
    }

    /// Whether a button bound to the settings was pressed since the last call.
    pub fn take_settings_request(&mut self) -> bool {
        self.custom
            .as_mut()
            .is_some_and(|custom| std::mem::take(&mut custom.settings_requested))
    }

    /// Whether a button of the player's layout bound to the fast-forward is down or latched.
    pub fn fast_forward_held(&self) -> bool {
        self.custom.as_ref().is_some_and(|custom| {
            custom.pad.items().iter().any(|item| {
                item.button()
                    .is_some_and(|(target, _)| target == ControlTarget::FastForward)
                    && custom.active(item.id)
            })
        })
    }

    /// The control a finger landing at `(x, y)` takes hold of: the D-pad, a button of the
    /// standard pad or of the player's own layout, or the game.
    fn classify(&self, x: f64, y: f64) -> TouchControl {
        let standard = self.layout.classify(x, y);
        if standard != TouchControl::GameArea || !self.layout.visible {
            return standard;
        }
        self.custom
            .as_ref()
            .and_then(|custom| custom.pad.button_at(x, y))
            .map_or(TouchControl::GameArea, |item| TouchControl::Custom(item.id))
    }

    /// What a finger landing at `(x, y)` does to an open input box: the button that confirms
    /// submits it, the one that cancels cancels it, and anything else does nothing. With the
    /// player's own layout, a button bound to Confirm (or pad button 1) is the one that confirms
    /// and one bound to Cancel (or pad button 2) the one that cancels.
    pub fn entry_button_at(&self, x: f64, y: f64) -> Option<EntryButton> {
        match self.classify(x, y) {
            TouchControl::Confirm => Some(EntryButton::Confirm),
            TouchControl::Cancel => Some(EntryButton::Cancel),
            TouchControl::Custom(id) => {
                let (target, _) = self.custom.as_ref()?.pad.item(id)?.button()?;
                match target {
                    ControlTarget::Confirm | ControlTarget::Pad(1) => Some(EntryButton::Confirm),
                    ControlTarget::Cancel | ControlTarget::Pad(2) => Some(EntryButton::Cancel),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What the player's own layout draws, back to front, with each control's look: `None` for
    /// the standard pad or while the pad is hidden. The directional control is left out while it
    /// is not drawn (the dynamic joystick at rest).
    pub(crate) fn custom_items(&self) -> Option<Vec<ItemView>> {
        let custom = self.custom.as_ref().filter(|_| self.shows_controls())?;
        let global = self.options.alpha_factor();
        let items = custom
            .pad
            .items()
            .iter()
            .filter(|item| !item.is_dpad() || self.layout.dpad_visible)
            .map(|item| {
                let mut placed = item.clone();
                if item.is_dpad() {
                    // The dynamic joystick floats up where the finger landed.
                    placed.circle = self.layout.dpad;
                    placed.half_width = self.layout.dpad.radius;
                }
                ItemView {
                    active: custom.active(item.id),
                    alpha: item
                        .opacity
                        .map_or(global, |opacity| opacity.clamp(0.0, 1.0) / DEFAULT_OPACITY),
                    dpad: if item.is_dpad() {
                        DpadView::of(self)
                    } else {
                        DpadView::default()
                    },
                    item: placed,
                }
            })
            .collect();
        Some(items)
    }

    /// The buttons the game wants. A press under way is never ended or changed by it: while a
    /// finger (or a latched Dash) holds a button the new mode would take away or turn into
    /// another one, the pad waits for it to be let go of.
    pub fn set_mode(&mut self, mode: PadMode) {
        self.next_mode = Some(mode);
        self.apply_next_mode();
    }

    fn apply_next_mode(&mut self) {
        let Some(mode) = self.next_mode else {
            return;
        };
        let held = |control| self.touches.iter().any(|touch| touch.control == control);
        // Dash is pad button 4 under `Four`.
        let dash_changes = !mode.shows(TouchControl::Dash)
            || (mode == PadMode::Four) != (self.mode == PadMode::Four);
        if mode != self.mode
            && ((dash_changes && (self.dash_latched || held(TouchControl::Dash)))
                || (!mode.shows(TouchControl::Sub) && held(TouchControl::Sub)))
        {
            return;
        }
        self.next_mode = None;
        if self.mode != mode {
            self.mode = mode;
            self.relayout();
        }
    }

    /// Returns how the pad currently reads touches.
    pub fn mode(&self) -> PadMode {
        self.mode
    }

    /// Whether the directional control is drawn and can be held: the gamepad shows
    /// ([`Self::shows_controls`]) and the style draws one at rest; the dynamic joystick shows
    /// only while a finger holds it.
    pub fn shows_dpad(&self) -> bool {
        self.shows_controls() && self.layout.dpad_visible
    }

    /// Whether the D-pad and the buttons are drawn: the gamepad is not off for an input box and
    /// the player has not hidden it.
    pub fn shows_controls(&self) -> bool {
        self.enabled && self.layout.visible
    }

    /// Shows or hides the gamepad. Hiding lets go of everything held.
    pub fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.touches.clear();
            self.clear_latches();
            self.gesture = Gesture::default();
            self.sync_dynamic_joystick();
        }
        self.enabled = enabled;
    }

    /// Returns whether the pad reacts to touches.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// A finger lands. A repeated id replaces the earlier touch.
    pub fn press(&mut self, id: u64, x: f64, y: f64) {
        self.touches.retain(|touch| touch.id != id);
        self.sync_latches();
        if self.enabled {
            if self.touches.is_empty() {
                self.gesture = Gesture::default();
            }
            let mut control = self.classify(x, y);
            if control == TouchControl::GameArea
                && self.layout.visible
                && self.has_dpad_control()
                && self.layout.style == DpadStyle::DynamicJoystick
                && self.dpad_touch().is_none()
                && HudLayout::in_directional_half(x, self.screen.0, self.options.left_handed)
            {
                // The joystick floats up under this finger.
                control = TouchControl::Dpad;
            }
            self.touches.push(Touch {
                id,
                x,
                y,
                start: (x, y),
                control,
            });
            if control == TouchControl::Dash && self.preset == TouchPreset::DashStaysOn {
                self.dash_latched = !self.dash_latched;
            }
            if let TouchControl::Custom(button) = control {
                self.press_custom(button);
            }
            self.sync_dynamic_joystick();
            // The dynamic joystick's finger counts for the three-finger HUD tap too: it is a
            // finger on the screen, not on a control.
            let dynamic = self.layout.style == DpadStyle::DynamicJoystick;
            let on_game = self
                .touches
                .iter()
                .filter(|touch| {
                    touch.control == TouchControl::GameArea
                        || (dynamic && touch.control == TouchControl::Dpad)
                })
                .count();
            self.gesture.peak = self.gesture.peak.max(on_game);
        }
    }

    /// Puts the dynamic joystick where the finger that holds it landed, shown; or, with no
    /// finger on it, back at its home corner, hidden. Other styles are left alone.
    fn sync_dynamic_joystick(&mut self) {
        if self.layout.style != DpadStyle::DynamicJoystick {
            return;
        }
        let held = self.dpad_touch().map(|touch| touch.start);
        if let Some((x, y)) = held {
            let (w, h) = (f64::from(self.screen.0), f64::from(self.screen.1));
            let r = self.layout.dpad.radius;
            self.layout.dpad.x = x.clamp(r, (w - r).max(r));
            self.layout.dpad.y = y.clamp(r, (h - r).max(r));
            self.layout.dpad_visible = self.layout.visible;
        } else {
            self.layout.dpad = self.home_dpad();
            self.layout.dpad_visible = false;
        }
    }

    /// Where the D-pad rests: the player's own layout's place for it, else the standard one.
    fn home_dpad(&self) -> Circle {
        self.custom
            .as_ref()
            .and_then(|custom| custom.pad.dpad())
            .map_or_else(
                || HudLayout::with_options(self.screen.0, self.screen.1, &self.options).dpad,
                |dpad| dpad.circle,
            )
    }

    /// A finger slides. Unknown ids are ignored.
    pub fn moved(&mut self, id: u64, x: f64, y: f64) {
        if let Some(touch) = self.touches.iter_mut().find(|touch| touch.id == id) {
            touch.x = x;
            touch.y = y;
            if (x - touch.start.0).hypot(y - touch.start.1) > self.slop {
                self.gesture.drifted = true;
            }
        }
    }

    /// A finger lifts, or the system takes the touch away.
    pub fn release(&mut self, id: u64) {
        let before = self.touches.len();
        self.touches.retain(|touch| touch.id != id);
        self.sync_latches();
        if before > 0 && self.touches.is_empty() {
            self.hud_tap |= self.gesture.is_tap();
            self.gesture = Gesture::default();
        }
        self.apply_next_mode();
        self.sync_dynamic_joystick();
    }

    /// Counts `ticks` more of simulation toward the time a tap may last.
    pub fn advance(&mut self, ticks: u32) {
        if !self.touches.is_empty() {
            self.gesture.ticks = self.gesture.ticks.saturating_add(ticks);
        }
    }

    /// Whether three fingers tapped since the last call (down together,
    /// still, and up within `HUD_TAP_TICKS` ticks): the developer HUD
    /// steps to its next tab.
    pub fn take_hud_tap(&mut self) -> bool {
        std::mem::take(&mut self.hud_tap)
    }

    /// Whether three fingers or more have been down since the first landed:
    /// the touches belong to the developer HUD gesture until all are lifted.
    pub fn is_hud_gesture(&self) -> bool {
        self.gesture.is_hud()
    }

    /// Whether a finger has slid past a tap's wander from where it landed since the first of the
    /// fingers now down landed: they are dragging something, not resting.
    pub fn has_drifted(&self) -> bool {
        self.gesture.drifted
    }

    /// How far, in window pixels, a stick must be pulled from its center before it reads a
    /// direction: the D-pad's dead zone at the player's pad size, drawn or not.
    pub fn stick_dead_zone(&self) -> f64 {
        self.layout.dpad.radius * DEAD_ZONE
    }

    /// Lets go of every finger, e.g. when the window goes away and no
    /// further lift events will arrive.
    pub fn release_all(&mut self) {
        self.touches.clear();
        self.clear_latches();
        self.gesture = Gesture::default();
        self.sync_dynamic_joystick();
    }

    /// The finger on the D-pad; with several, the one that landed first.
    fn dpad_touch(&self) -> Option<&Touch> {
        self.touches
            .iter()
            .find(|touch| touch.control == TouchControl::Dpad)
    }

    /// Whether a finger holds the D-pad.
    pub fn holds_dpad(&self) -> bool {
        self.dpad_touch().is_some()
    }

    /// The arrows held on the D-pad; with several fingers on it, the first to land decides.
    pub fn dpad_directions(&self) -> DpadDirections {
        self.dpad_touch().map_or(DpadDirections::NONE, |touch| {
            self.layout.dpad_directions(touch.x, touch.y)
        })
    }

    /// The only direction held on the D-pad: `None` for nothing and for a diagonal.
    pub fn dpad_direction(&self) -> Option<Direction> {
        self.dpad_directions().cardinal()
    }

    /// How far the finger on the D-pad pulls the joystick's knob from the middle, in pixels and
    /// at most the pad's radius; `None` while no finger is on the D-pad.
    pub fn knob_offset(&self) -> Option<(f64, f64)> {
        self.dpad_touch()
            .map(|touch| self.layout.knob_offset(touch.x, touch.y))
    }

    /// The control the finger `id` took hold of when it landed, or `None` for a finger the
    /// tracker does not hold (not landed, lifted, or ignored while the tracker is off). Under the
    /// dynamic joystick a finger in the directional half holds [`TouchControl::Dpad`] although
    /// nothing was drawn there when it landed.
    pub fn control_of(&self, id: u64) -> Option<TouchControl> {
        self.touches
            .iter()
            .find(|touch| touch.id == id)
            .map(|touch| touch.control)
    }

    /// True while a finger holds `control`.
    pub fn is_held(&self, control: TouchControl) -> bool {
        match control {
            TouchControl::Dpad => self.dpad_directions().any(),
            TouchControl::Custom(id) => self.custom.as_ref().is_some_and(|c| c.active(id)),
            // A latched Dash follows its latch alone, finger down or not.
            TouchControl::Dash if self.preset == TouchPreset::DashStaysOn => self.dash_latched,
            _ => self.touches.iter().any(|touch| touch.control == control),
        }
    }

    /// The gamepad state: the D-pad's direction and the held buttons, with
    /// their keyboard keys for command 123.
    pub fn snapshot(&self) -> InputSnapshot {
        // Three fingers are the HUD gesture, not three presses.
        if self.gesture.is_hud() {
            return InputSnapshot::default();
        }
        let dpad = self.dpad_directions();
        // A finger on the game is the mouse ([`wolf_host::PointerInput`]),
        // not a button.
        let confirm = self.is_held(TouchControl::Confirm);
        let cancel = self.is_held(TouchControl::Cancel);
        let sub = self.is_held(TouchControl::Sub);
        let dash_held = self.is_held(TouchControl::Dash);
        // Pad button 4 takes the place of Dash when the game reads it.
        let button_4 = dash_held && self.layout.mode == PadMode::Four;
        let dash = dash_held && !button_4;

        let mut snapshot = InputSnapshot {
            action: confirm,
            cancel,
            sub: sub || dash,
            pad_buttons: u16::from(confirm)
                | u16::from(cancel) << 1
                | u16::from(sub) << 2
                | u16::from(button_4) << 3,
            keyed_pad_buttons: u16::from(confirm) | u16::from(cancel) << 1 | u16::from(sub) << 2,
            ..dpad.snapshot()
        };
        let keys = [
            ("KeyZ", confirm),
            ("KeyX", cancel),
            ("KeyC", sub),
            ("ShiftLeft", dash),
        ];
        for (name, held) in keys {
            if let Some(dik) = wolf_core::dik_code(name) {
                snapshot.keys.set(dik, held);
            }
        }
        self.hold_custom(&mut snapshot);
        snapshot
    }

    /// Holds what the player's own buttons press, the way a bound controller button does
    /// ([`hold_target`]): the fast-forward and the settings are not game keys.
    fn hold_custom(&self, snapshot: &mut InputSnapshot) {
        let Some(custom) = &self.custom else {
            return;
        };
        for item in custom.pad.items() {
            if let Some((target, _)) = item.button().filter(|_| custom.active(item.id)) {
                hold_target(target, snapshot);
            }
        }
        // Pad buttons 1 to 3 are the confirm, cancel and sub keys, however they were pressed.
        let beside = u16::from(snapshot.action)
            | u16::from(snapshot.cancel) << 1
            | u16::from(snapshot.sub) << 2;
        snapshot.pad_buttons |= beside;
        snapshot.keyed_pad_buttons |= beside;
    }
}

#[cfg(test)]
mod custom_tests;
#[cfg(test)]
mod design_tests;
#[cfg(test)]
mod island_tests;
#[cfg(test)]
mod place_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod touch_layout_tests;
