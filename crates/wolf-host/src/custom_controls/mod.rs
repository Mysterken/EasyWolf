//! The player's own controls: which game key or action a controller button presses, and (for the
//! touch editor to come) where the on-screen buttons sit.
//!
//! This is the platform-agnostic data model. It knows no window, no Android and no touch: a
//! front end reads a [`CustomControlsProfile`] from the game's `controls.toml`, applies the parts
//! it supports, and writes it back.
//!
//! - [`ControlTarget`] names what a control presses, in the vocabulary of the manifest's
//!   `[controls.keys]` ([`KeyTarget`]) and the `DirectInput` key
//!   names of [`wolf_core::dik_name`].
//! - [`GamepadBinding`] ties an Android `KEYCODE_BUTTON_*` code to a target.
//! - [`TouchControlSpec`] and [`OrientationLayout`] describe the on-screen controls of a portrait
//!   and a landscape layout.
//! - [`mod@catalog`] groups every target a picker offers into categories, with a live filter.
//! - [`mod@format`] reads and writes the profile as a small TOML file, forgivingly: a value out of
//!   range is clamped and an entry that means nothing is dropped, never guessed at.
//! - [`presets`] holds the built-in layouts, the named presets the player saves, and the disk
//!   helpers.
//! - [`ButtonLatch`] is the hold-or-toggle state of one button.

pub mod catalog;
#[cfg(test)]
mod catalog_tests;
pub mod format;
pub mod presets;
#[cfg(test)]
mod tests;

pub use catalog::{CatalogGroup, KeyPicker, TargetCategory};
pub use format::{ParsedProfile, from_toml, to_toml};
pub use presets::{
    TouchPreset, UserPreset, default_orientation_layout, delete_user_preset, list_user_presets,
    load_profile, save_profile, save_user_preset, slugify,
};

use wolf_core::{QuickKey, dik_name};
use wolf_text::tr;

use crate::pack_config::{KeyTarget, parse_dik_name};

/// The version of the `controls.toml` format this build writes.
pub const PROFILE_VERSION: u32 = 1;
/// The longest a button's label is, in characters.
pub const MAX_BUTTON_LABEL_CHARS: usize = 6;
/// The most controls one layout keeps.
pub const MAX_CONTROLS_PER_LAYOUT: usize = 32;
/// The most controller bindings a profile keeps.
pub const MAX_GAMEPAD_BINDINGS: usize = 32;
/// The range of a control's scale.
pub const SCALE_RANGE: (f32, f32) = (0.5, 2.0);
/// The range of a control's own opacity.
pub const OPACITY_RANGE: (f32, f32) = (0.1, 1.0);
/// The highest pad button a target may name: `P1` to `P15`.
pub const MAX_PAD_BUTTON: u8 = 15;

/// What a control or a controller button presses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlTarget {
    /// The confirm button (pad button 1).
    Confirm,
    /// The cancel button (pad button 2).
    Cancel,
    /// The Sub button (pad button 3).
    Sub,
    /// Dash: Left Shift, which is also the Sub key as the keyboard sends it.
    Dash,
    /// The up direction.
    Up,
    /// The down direction.
    Down,
    /// The left direction.
    Left,
    /// The right direction.
    Right,
    /// Pad button `n` (`1..=15`) of command 123's pad device.
    Pad(u8),
    /// A keyboard key by `DirectInput` scan code, as command 123's keyboard device reads it.
    Dik(u8),
    /// The engine's fast-forward.
    FastForward,
    /// Opens or closes the in-game settings.
    Settings,
}

impl ControlTarget {
    /// The core actions a player may bind, in the order the remapping list offers them.
    pub const CORE: [Self; 6] = [
        Self::Confirm,
        Self::Cancel,
        Self::Sub,
        Self::Dash,
        Self::FastForward,
        Self::Settings,
    ];

    /// The `DirectInput` code of Left Shift, which Dash holds.
    pub const DASH_DIK: u8 = 0x2A;

    /// Pad button `n`, when it is one of `P1` to `P15`.
    pub fn pad(n: u8) -> Option<Self> {
        (1..=MAX_PAD_BUTTON).contains(&n).then_some(Self::Pad(n))
    }

    /// Whether the target names something: a pad button in `1..=15` and a key other than 0.
    pub fn is_valid(self) -> bool {
        match self {
            Self::Pad(n) => (1..=MAX_PAD_BUTTON).contains(&n),
            Self::Dik(dik) => dik != 0,
            _ => true,
        }
    }

    /// The target of a game key the controls scanner found.
    pub fn from_quick_key(key: QuickKey) -> Option<Self> {
        match key {
            QuickKey::Sub => Some(Self::Sub),
            QuickKey::Ctrl => Some(Self::Dik(0x1D)),
            QuickKey::Keyboard(dik) => Some(Self::Dik(dik)).filter(|target| target.is_valid()),
            QuickKey::PadButton(n) => Self::pad(n),
        }
    }

    /// The label for a button of this target, at most [`MAX_BUTTON_LABEL_CHARS`] characters: `OK`,
    /// `Back`, `Dash`, `P5`, the key's name.
    pub fn short_label(&self) -> String {
        let label = match *self {
            Self::Confirm => "OK".to_owned(),
            Self::Cancel => "Back".to_owned(),
            Self::Sub => "Sub".to_owned(),
            Self::Dash => "Dash".to_owned(),
            Self::Up => "Up".to_owned(),
            Self::Down => "Down".to_owned(),
            Self::Left => "Left".to_owned(),
            Self::Right => "Right".to_owned(),
            Self::Pad(n) => format!("P{n}"),
            Self::Dik(dik) => match dik_name(dik) {
                "" => format!("K{dik:02X}"),
                name => name.to_owned(),
            },
            Self::FastForward => "FF".to_owned(),
            Self::Settings => "Menu".to_owned(),
        };
        label.chars().take(MAX_BUTTON_LABEL_CHARS).collect()
    }

    /// The name the remapping list shows: `Confirm`, `Dash (Shift)`, `Pad Button 5`, `Key Q`.
    pub fn display_name(&self) -> String {
        match *self {
            Self::Confirm => tr::editor_target_confirm().to_owned(),
            Self::Cancel => tr::editor_target_cancel().to_owned(),
            Self::Sub => tr::editor_target_sub().to_owned(),
            Self::Dash => tr::editor_target_dash().to_owned(),
            Self::Up => tr::editor_target_up().to_owned(),
            Self::Down => tr::editor_target_down().to_owned(),
            Self::Left => tr::editor_target_left().to_owned(),
            Self::Right => tr::editor_target_right().to_owned(),
            Self::Pad(n) => tr::editor_target_pad(n),
            Self::Dik(dik) => match dik_name(dik) {
                "" => tr::editor_target_key(format!("0x{dik:02X}")),
                name => tr::editor_target_key(name),
            },
            Self::FastForward => tr::editor_target_fast_forward().to_owned(),
            Self::Settings => tr::editor_target_settings().to_owned(),
        }
    }

    /// How `controls.toml` writes the target: `confirm`, `dash`, `p5`, or the key's name as the
    /// manifest's `[controls.keys]` spells it (`Q`, `Tab`, `LShift`).
    pub fn to_key_str(&self) -> String {
        match *self {
            Self::Confirm => "confirm".to_owned(),
            Self::Cancel => "cancel".to_owned(),
            Self::Sub => "sub".to_owned(),
            Self::Dash => "dash".to_owned(),
            Self::Up => "up".to_owned(),
            Self::Down => "down".to_owned(),
            Self::Left => "left".to_owned(),
            Self::Right => "right".to_owned(),
            Self::Pad(n) => format!("p{n}"),
            Self::Dik(dik) => KeyTarget::Dik(dik).to_text(),
            Self::FastForward => "fast_forward".to_owned(),
            Self::Settings => "settings".to_owned(),
        }
    }

    /// The target `text` names, in any letter case: an action word, `P1` to `P15`, or a key
    /// ([`parse_dik_name`]). `None` for a name that is none of these, or a pad button out of range.
    pub fn from_key_str(text: &str) -> Option<Self> {
        let text = text.trim();
        let action = match text.to_ascii_lowercase().as_str() {
            "confirm" => Self::Confirm,
            "cancel" => Self::Cancel,
            "sub" => Self::Sub,
            "dash" => Self::Dash,
            "up" => Self::Up,
            "down" => Self::Down,
            "left" => Self::Left,
            "right" => Self::Right,
            "fast_forward" | "fast-forward" | "fastforward" => Self::FastForward,
            "settings" => Self::Settings,
            _ => return Self::pad_or_key(text),
        };
        Some(action)
    }

    fn pad_or_key(text: &str) -> Option<Self> {
        let digits = text.strip_prefix(['P', 'p']);
        match digits.filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())) {
            Some(digits) => digits.parse().ok().and_then(Self::pad),
            None => parse_dik_name(text).map(Self::Dik),
        }
    }
}

/// How a button holds its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ButtonBehavior {
    /// Held while pressed, let go when the finger or button lifts.
    #[default]
    Momentary,
    /// Each press flips a latched state, which holds the target until the next press.
    Toggle,
}

impl ButtonBehavior {
    /// The spelling of the file: `momentary` or `toggle`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Momentary => "momentary",
            Self::Toggle => "toggle",
        }
    }

    /// The behavior `text` spells, in any letter case.
    pub fn from_name(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "momentary" | "hold" => Some(Self::Momentary),
            "toggle" => Some(Self::Toggle),
            _ => None,
        }
    }

    /// The other behavior.
    pub const fn flipped(self) -> Self {
        match self {
            Self::Momentary => Self::Toggle,
            Self::Toggle => Self::Momentary,
        }
    }
}

/// The shape of an on-screen button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ButtonShape {
    /// A round button.
    #[default]
    Circle,
    /// A wide rounded button.
    Pill,
}

impl ButtonShape {
    /// The spelling of the file.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Pill => "pill",
        }
    }

    /// The shape `text` spells, in any letter case.
    pub fn from_name(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "circle" => Some(Self::Circle),
            "pill" => Some(Self::Pill),
            _ => None,
        }
    }
}

/// The corner (or the centre) of the screen a control's offset is measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AnchorCorner {
    /// The top-left corner.
    TopLeft,
    /// The top-right corner.
    TopRight,
    /// The bottom-left corner.
    #[default]
    BottomLeft,
    /// The bottom-right corner.
    BottomRight,
    /// The centre of the screen.
    Center,
}

impl AnchorCorner {
    /// The spelling of the file.
    pub const fn name(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopRight => "top_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomRight => "bottom_right",
            Self::Center => "center",
        }
    }

    /// The anchor `text` spells, in any letter case (`-` and `_` alike).
    pub fn from_name(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "top_left" => Some(Self::TopLeft),
            "top_right" => Some(Self::TopRight),
            "bottom_left" => Some(Self::BottomLeft),
            "bottom_right" => Some(Self::BottomRight),
            "center" | "centre" => Some(Self::Center),
            _ => None,
        }
    }

    /// The same anchor mirrored left to right.
    pub const fn mirrored(self) -> Self {
        match self {
            Self::TopLeft => Self::TopRight,
            Self::TopRight => Self::TopLeft,
            Self::BottomLeft => Self::BottomRight,
            Self::BottomRight => Self::BottomLeft,
            Self::Center => Self::Center,
        }
    }
}

/// What an on-screen control is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TouchControlKind {
    /// The direction pad, drawn in the player's chosen D-pad style.
    Dpad,
    /// A button.
    Button {
        /// What it presses.
        target: ControlTarget,
        /// Held while touched, or latched by each tap.
        behavior: ButtonBehavior,
        /// The text on it: trimmed, at most [`MAX_BUTTON_LABEL_CHARS`] characters.
        label: String,
        /// Its shape.
        shape: ButtonShape,
    },
}

impl TouchControlKind {
    /// A circular momentary button for `target`, labelled with its short name.
    pub fn button(target: ControlTarget) -> Self {
        Self::Button {
            target,
            behavior: ButtonBehavior::Momentary,
            label: target.short_label(),
            shape: ButtonShape::Circle,
        }
    }
}

/// One on-screen control of a layout.
#[derive(Debug, Clone, PartialEq)]
pub struct TouchControlSpec {
    /// Stable within its layout.
    pub id: u32,
    /// What it is.
    pub kind: TouchControlKind,
    /// The corner its offset is measured from.
    pub anchor: AnchorCorner,
    /// The horizontal offset from the anchor, in screen widths: toward the inside of the screen
    /// for a corner (`0..=1`), from the centre for [`AnchorCorner::Center`] (`-0.5..=0.5`).
    pub nx: f32,
    /// The vertical offset from the anchor, in screen heights, read the same way.
    pub ny: f32,
    /// Its size against the default, in [`SCALE_RANGE`].
    pub scale: f32,
    /// Its own opacity in [`OPACITY_RANGE`]; `None` follows the player's pad opacity setting.
    pub opacity: Option<f32>,
}

/// The finite `value` held within `(low, high)`, or `fallback` for no number.
fn clamp_or(value: f32, (low, high): (f32, f32), fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        fallback
    }
}

/// `text` as a button label: control characters dropped, trimmed, cut at the limit.
pub(crate) fn clean_label(text: &str) -> String {
    let kept: String = text.chars().filter(|c| !c.is_control()).collect();
    let cut: String = kept.trim().chars().take(MAX_BUTTON_LABEL_CHARS).collect();
    // The cut can leave a space at the end.
    cut.trim_end().to_owned()
}

impl TouchControlSpec {
    /// A control at the corner `anchor` and offset `(nx, ny)`, at the default size and opacity.
    pub fn new(id: u32, kind: TouchControlKind, anchor: AnchorCorner, nx: f32, ny: f32) -> Self {
        Self {
            id,
            kind,
            anchor,
            nx,
            ny,
            scale: 1.0,
            opacity: None,
        }
        .sanitized()
    }

    /// The control with every value held in its range: the offset inside the screen, the scale
    /// and opacity in their ranges, the label trimmed and cut (an empty one is the target's
    /// short name), and a target that names nothing replaced by Confirm.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        let reach = if self.anchor == AnchorCorner::Center {
            (-0.5, 0.5)
        } else {
            (0.0, 1.0)
        };
        self.nx = clamp_or(self.nx, reach, 0.0);
        self.ny = clamp_or(self.ny, reach, 0.0);
        self.scale = clamp_or(self.scale, SCALE_RANGE, 1.0);
        self.opacity = self
            .opacity
            .filter(|opacity| opacity.is_finite())
            .map(|opacity| opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1));
        if let TouchControlKind::Button { target, label, .. } = &mut self.kind {
            if !target.is_valid() {
                *target = ControlTarget::Confirm;
            }
            *label = clean_label(label);
            if label.is_empty() {
                *label = target.short_label();
            }
        }
        self
    }
}

/// The controls of the portrait layout and of the landscape one. A device that is taller than it
/// is wide takes the first, any other the second.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OrientationLayout {
    /// The controls when the screen is taller than wide.
    pub portrait: Vec<TouchControlSpec>,
    /// The controls otherwise.
    pub landscape: Vec<TouchControlSpec>,
}

impl OrientationLayout {
    /// The controls to show on a screen of `width` by `height` pixels.
    pub fn for_screen(&self, width: u32, height: u32) -> &[TouchControlSpec] {
        if height > width {
            &self.portrait
        } else {
            &self.landscape
        }
    }

    /// The layout with every control sanitized, the ids made unique (a repeated or zero id gets
    /// the next free one) and the list cut at [`MAX_CONTROLS_PER_LAYOUT`].
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            portrait: sanitize_controls(self.portrait),
            landscape: sanitize_controls(self.landscape),
        }
    }
}

fn sanitize_controls(mut controls: Vec<TouchControlSpec>) -> Vec<TouchControlSpec> {
    controls.truncate(MAX_CONTROLS_PER_LAYOUT);
    let mut taken: Vec<u32> = Vec::new();
    let mut next = 1u32;
    controls
        .into_iter()
        .map(|control| {
            let mut control = control.sanitized();
            if control.id == 0 || taken.contains(&control.id) {
                while taken.contains(&next) {
                    next = next.saturating_add(1);
                }
                control.id = next;
            }
            taken.push(control.id);
            control
        })
        .collect()
}

/// Android's `KEYCODE_BUTTON_*` codes a player may remap: A, B, C, X, Y, Z, L1, R1, L2, R2, the
/// thumb clicks and Select. Start (the app's own settings key), the D-pad and Mode are not.
pub const GAMEPAD_CODES: [u32; 13] = [96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 109];

/// The name of the Android controller key `code` as a player knows it on the pad: `A`, `L1`,
/// `Select`. `""` for a code that is none of the keys of a controller.
pub fn android_button_name(code: u32) -> &'static str {
    match code {
        96 => "A",
        97 => "B",
        98 => "C",
        99 => "X",
        100 => "Y",
        101 => "Z",
        102 => "L1",
        103 => "R1",
        104 => "L2",
        105 => "R2",
        106 => "L3",
        107 => "R3",
        108 => "Start",
        109 => "Select",
        110 => "Mode",
        23 => "Center",
        _ => "",
    }
}

/// A controller button rebound to a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GamepadBinding {
    /// Android's `KEYCODE_BUTTON_*` code of the button.
    pub code: u32,
    /// What it presses now.
    pub target: ControlTarget,
    /// Held while pressed, or latched by each press.
    pub behavior: ButtonBehavior,
}

impl GamepadBinding {
    /// A momentary binding of `code` to `target`.
    pub const fn new(code: u32, target: ControlTarget) -> Self {
        Self {
            code,
            target,
            behavior: ButtonBehavior::Momentary,
        }
    }

    /// Whether `code` is a button a player may remap ([`GAMEPAD_CODES`]).
    pub fn is_remappable(code: u32) -> bool {
        GAMEPAD_CODES.contains(&code)
    }

    /// The name of the bound button.
    pub fn button_name(&self) -> &'static str {
        android_button_name(self.code)
    }
}

/// What a player has changed about the controls of one game.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomControlsProfile {
    /// The format version, [`PROFILE_VERSION`].
    pub version: u32,
    /// The on-screen layout; `None` leaves the game's own (the controls scanner's and the HUD
    /// layout's).
    pub touch: Option<OrientationLayout>,
    /// The controller buttons that are rebound; the others keep their usual job.
    pub gamepad: Vec<GamepadBinding>,
    /// Which on-screen controls the game has when [`Self::touch`] is `None`. A layout the player
    /// edited keeps the preset it began from, for how the game is then walked.
    pub preset: TouchPreset,
}

impl Default for CustomControlsProfile {
    fn default() -> Self {
        Self::new()
    }
}

impl CustomControlsProfile {
    /// A profile that changes nothing.
    pub fn new() -> Self {
        Self {
            version: PROFILE_VERSION,
            touch: None,
            gamepad: Vec::new(),
            preset: TouchPreset::Automatic,
        }
    }

    /// Whether the profile changes nothing.
    pub fn is_empty(&self) -> bool {
        self.touch.is_none() && self.gamepad.is_empty() && self.preset == TouchPreset::Automatic
    }

    /// The binding of the button `code`, if it is rebound.
    pub fn binding(&self, code: u32) -> Option<&GamepadBinding> {
        self.gamepad.iter().find(|binding| binding.code == code)
    }

    /// The first binding whose target is `target`, if any button is bound to it.
    pub fn binding_for(&self, target: ControlTarget) -> Option<&GamepadBinding> {
        self.gamepad.iter().find(|binding| binding.target == target)
    }

    /// Binds `code` to `target` with `behavior`, taking the button from whatever it was bound
    /// to, and any other button that already presses `target` (one button per target). Returns
    /// false, changing nothing, for a button that is not remappable or a target that names
    /// nothing. The thirteen remappable buttons keep a profile far under its limit.
    pub fn bind(&mut self, code: u32, target: ControlTarget, behavior: ButtonBehavior) -> bool {
        if !GamepadBinding::is_remappable(code) || !target.is_valid() {
            return false;
        }
        self.gamepad
            .retain(|binding| binding.code != code && binding.target != target);
        self.gamepad.push(GamepadBinding {
            code,
            target,
            behavior,
        });
        true
    }

    /// Takes away the binding of whatever button presses `target`. True when there was one.
    pub fn unbind_target(&mut self, target: ControlTarget) -> bool {
        let before = self.gamepad.len();
        self.gamepad.retain(|binding| binding.target != target);
        self.gamepad.len() != before
    }

    /// Flips the hold/toggle behavior of the binding of `target`. True when there was one.
    pub fn flip_behavior(&mut self, target: ControlTarget) -> bool {
        match self.gamepad.iter_mut().find(|b| b.target == target) {
            Some(binding) => {
                binding.behavior = binding.behavior.flipped();
                true
            }
            None => false,
        }
    }

    /// The profile with its values held in range: the version set, the layout sanitized, the
    /// bindings that name an unremappable button or no target dropped, and a button bound
    /// twice keeping its first binding.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.version = PROFILE_VERSION;
        self.touch = self.touch.map(OrientationLayout::sanitized);
        let mut seen: Vec<u32> = Vec::new();
        self.gamepad.retain(|binding| {
            let keep = GamepadBinding::is_remappable(binding.code)
                && binding.target.is_valid()
                && !seen.contains(&binding.code);
            if keep {
                seen.push(binding.code);
            }
            keep
        });
        self.gamepad.truncate(MAX_GAMEPAD_BINDINGS);
        self
    }
}

/// The hold-or-toggle state of one button, for a controller button or a touch button alike.
///
/// A momentary button is active while it is down. A toggling one flips [`Self::latched`] on each
/// fresh press (the repeats an OS sends while it is held do not count) and is active while
/// latched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ButtonLatch {
    down: bool,
    latched: bool,
}

impl ButtonLatch {
    /// The button goes down. True when that is a fresh press, not a repeat of one already down.
    pub fn press(&mut self, behavior: ButtonBehavior) -> bool {
        if self.down {
            return false;
        }
        self.down = true;
        if behavior == ButtonBehavior::Toggle {
            self.latched = !self.latched;
        }
        true
    }

    /// The button comes up. True when it was down.
    pub fn release(&mut self) -> bool {
        std::mem::replace(&mut self.down, false)
    }

    /// Whether the target is held now.
    pub fn is_active(&self, behavior: ButtonBehavior) -> bool {
        match behavior {
            ButtonBehavior::Momentary => self.down,
            ButtonBehavior::Toggle => self.latched,
        }
    }

    /// Whether a toggling press has latched the target.
    pub fn latched(&self) -> bool {
        self.latched
    }

    /// Lets go of everything: down and latched (a map load, a suspend, a reset).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}
