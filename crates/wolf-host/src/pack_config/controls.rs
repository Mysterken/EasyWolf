// crates/wolf-host/src/pack_config/controls.rs
//! The `[controls]` tables of a manifest: the control paradigm, WASD movement, the on-screen
//! button cluster, the Quick Bar's keys, the names of the core actions and the keyboard remaps,
//! and the [`ControlsPolicy`] they resolve to on one platform.
//!
//! Everything is optional and reads forgivingly, like the rest of the manifest: a name that
//! means nothing is dropped, never guessed at.

use wolf_core::{InputSnapshot, KeyboardKeys, QuickKey, dik_code, dik_name};

use super::{toml, values};

/// The longest an action label is, in characters.
pub const MAX_LABEL_CHARS: usize = 16;
/// The most keys a Quick Bar list keeps.
pub const MAX_QUICK_BAR_KEYS: usize = 12;
/// The most pad buttons a Quick Bar key may name: `P1` to `P15`.
const MAX_PAD_BUTTON: u8 = 15;

/// How a game is meant to be controlled on a touch screen or with a pointer
/// (`[controls] mode`). It sets the starting values of, or locks, a few settings; what the
/// manifest says in `[defaults]` and `[locked]` still wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlMode {
    /// Pad and touch both: the classic pad, and tap-to-walk, tap-to-interact and tap assist on.
    Hybrid,
    /// A pad for action games: the classic pad, tap-to-walk and tap-to-interact off.
    Gamepad,
    /// Touch alone: no pad; tap navigation on.
    TouchOnly,
    /// A game played with the pointer (visual novels, point and click): no pad, and every tap
    /// heuristic off, so a tap is a raw mouse click.
    MouseDirect,
}

impl ControlMode {
    /// Every mode.
    pub const ALL: [Self; 4] = [
        Self::Hybrid,
        Self::Gamepad,
        Self::TouchOnly,
        Self::MouseDirect,
    ];

    /// The manifest's spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Gamepad => "gamepad",
            Self::TouchOnly => "touch_only",
            Self::MouseDirect => "mouse_direct",
        }
    }

    /// The mode `name` spells, in any letter case. `auto` and anything else is `None`.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|mode| mode.name().eq_ignore_ascii_case(name))
    }

    /// The settings (key, value as the settings file writes it) a new player starts with.
    pub(super) const fn setting_defaults(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Hybrid => &[
                ("pad_layout", "classic"),
                ("tap_to_walk", "1"),
                ("tap_to_interact", "1"),
                ("tap_assist", "1"),
            ],
            Self::Gamepad => &[
                ("pad_layout", "classic"),
                ("tap_to_walk", "0"),
                ("tap_to_interact", "0"),
            ],
            Self::TouchOnly => &[
                ("tap_to_walk", "1"),
                ("tap_to_interact", "1"),
                ("tap_assist", "1"),
            ],
            Self::MouseDirect => &[],
        }
    }

    /// The settings (key, value) the mode forces.
    pub(super) const fn setting_locks(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Hybrid | Self::Gamepad => &[],
            Self::TouchOnly => &[("pad_layout", "off")],
            Self::MouseDirect => &[
                ("pad_layout", "off"),
                ("tap_assist", "0"),
                ("tap_to_walk", "0"),
                ("tap_to_interact", "0"),
                ("probe_taps", "0"),
            ],
        }
    }
}

/// The on-screen action buttons a touch player gets (`[controls] pad_buttons`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PadButtonLayout {
    /// What the controls scan of the game finds.
    #[default]
    Auto,
    /// Confirm and Cancel.
    Two,
    /// Confirm, Cancel and Sub.
    Three,
    /// Confirm, Cancel, Sub and a fourth button.
    Four,
    /// The classic cluster: Confirm, Cancel, Sub and Dash.
    Classic,
}

impl PadButtonLayout {
    /// Every layout.
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Classic,
    ];

    /// The manifest's spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Two => "two",
            Self::Three => "three",
            Self::Four => "four",
            Self::Classic => "classic",
        }
    }

    /// The layout `name` spells, in any letter case.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|layout| layout.name().eq_ignore_ascii_case(name))
    }
}

/// What a physical key is remapped to (`[controls.keys]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyTarget {
    /// The confirm button.
    Confirm,
    /// The cancel button.
    Cancel,
    /// The Sub button.
    Sub,
    /// The up direction.
    Up,
    /// The down direction.
    Down,
    /// The left direction.
    Left,
    /// The right direction.
    Right,
    /// Another keyboard key, by `DirectInput` code, as command 123's keyboard device reads it.
    /// A key that is also a core action's (Enter, Escape, Shift, an arrow, ...) holds that action
    /// too, as pressing it would.
    Dik(u8),
}

impl KeyTarget {
    /// The target `text` names: a core action, or a key ([`parse_dik_name`]).
    pub fn from_text(text: &str) -> Option<Self> {
        let text = text.trim();
        let action = match text.to_ascii_lowercase().as_str() {
            "confirm" => Self::Confirm,
            "cancel" => Self::Cancel,
            "sub" => Self::Sub,
            "up" => Self::Up,
            "down" => Self::Down,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => return parse_dik_name(text).map(Self::Dik),
        };
        Some(action)
    }

    /// The manifest's spelling of the target.
    pub fn to_text(self) -> String {
        match self {
            Self::Confirm => "confirm".to_owned(),
            Self::Cancel => "cancel".to_owned(),
            Self::Sub => "sub".to_owned(),
            Self::Up => "up".to_owned(),
            Self::Down => "down".to_owned(),
            Self::Left => "left".to_owned(),
            Self::Right => "right".to_owned(),
            Self::Dik(dik) => match key_name(dik).as_str() {
                // A key named as an action would read back as the action.
                "Up" => "ArrowUp".to_owned(),
                "Down" => "ArrowDown".to_owned(),
                "Left" => "ArrowLeft".to_owned(),
                "Right" => "ArrowRight".to_owned(),
                name => name.to_owned(),
            },
        }
    }

    /// Holds or releases the target in `snapshot`.
    pub fn apply(self, held: bool, snapshot: &mut InputSnapshot) {
        match self {
            Self::Confirm => snapshot.action = held,
            Self::Cancel => snapshot.cancel = held,
            Self::Sub => snapshot.sub = held,
            Self::Up => snapshot.up = held,
            Self::Down => snapshot.down = held,
            Self::Left => snapshot.left = held,
            Self::Right => snapshot.right = held,
            Self::Dik(dik) => {
                snapshot.keys.set(dik, held);
                if let Some(action) = Self::native_action(dik) {
                    action.apply(held, snapshot);
                }
            }
        }
    }

    /// The core action a front end's own keyboard map ties the key `dik` to: Enter, Space and the
    /// numpad's Enter confirm; Escape, Backspace, the numpad's 0 and Insert cancel; the Shifts are
    /// Sub; the arrows and the numpad's 8, 2, 4 and 6 walk.
    fn native_action(dik: u8) -> Option<Self> {
        Some(match dik {
            0x1C | 0x39 | 0x9C => Self::Confirm,
            0x01 | 0x0E | 0x52 | 0xD2 => Self::Cancel,
            0x2A | 0x36 => Self::Sub,
            0xC8 | 0x48 => Self::Up,
            0xD0 | 0x50 => Self::Down,
            0xCB | 0x4B => Self::Left,
            0xCD | 0x4D => Self::Right,
            _ => return None,
        })
    }
}

/// Friendly spellings of keys, in lower case, tried before the key names of [`dik_name`].
const KEY_ALIASES: &[(&str, u8)] = &[
    ("escape", 0x01),
    ("esc", 0x01),
    ("backspace", 0x0E),
    ("shift", 0x2A),
    ("lshift", 0x2A),
    ("rshift", 0x36),
    ("ctrl", 0x1D),
    ("control", 0x1D),
    ("lctrl", 0x1D),
    ("lcontrol", 0x1D),
    ("rctrl", 0x9D),
    ("rcontrol", 0x9D),
    ("alt", 0x38),
    ("lalt", 0x38),
    ("ralt", 0xB8),
    ("arrowup", 0xC8),
    ("up", 0xC8),
    ("arrowdown", 0xD0),
    ("down", 0xD0),
    ("arrowleft", 0xCB),
    ("left", 0xCB),
    ("arrowright", 0xCD),
    ("right", 0xCD),
];

/// The `DirectInput` code of the key `name` spells, in any letter case: a letter or digit, `F1` to
/// `F12` (and the other names of [`dik_name`]), `Space`, `Enter`, `Escape` or `Esc`, `Tab`,
/// `Backspace`, the Shift, Control and Alt keys (`LShift`, `Shift`, `RCtrl`, ...), the arrows
/// (`ArrowUp` or `Up`, ...), a DOM key code (`KeyQ`) or a code in hex (`0x1E`). `None` for a name
/// that is none of these.
pub fn parse_dik_name(name: &str) -> Option<u8> {
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    if let Some(&(_, dik)) = KEY_ALIASES.iter().find(|(alias, _)| *alias == lower) {
        return Some(dik);
    }
    let named = |dik: &u8| !name.is_empty() && dik_name(*dik).eq_ignore_ascii_case(name);
    if let Some(dik) = (1..=u8::MAX).find(named) {
        return Some(dik);
    }
    if let Some(dik) = dik_code(name) {
        return Some(dik);
    }
    let hex = lower.strip_prefix("0x")?;
    u8::from_str_radix(hex, 16).ok().filter(|&dik| dik != 0)
}

/// How a manifest writes the key `dik`: its name when [`parse_dik_name`] reads it back, else its
/// code in hex.
fn key_name(dik: u8) -> String {
    let name = dik_name(dik);
    if !name.is_empty() && parse_dik_name(name) == Some(dik) {
        name.to_owned()
    } else {
        format!("0x{dik:02X}")
    }
}

/// The Quick Bar key `text` names: `ctrl`, `sub`, `P1` to `P15`, or a key.
fn parse_quick_key(text: &str) -> Option<QuickKey> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("sub") {
        return Some(QuickKey::Sub);
    }
    if text.eq_ignore_ascii_case("ctrl") {
        return Some(QuickKey::Ctrl);
    }
    let digits = text.strip_prefix(['P', 'p']);
    if let Some(digits) = digits.filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    {
        let button: u8 = digits.parse().ok()?;
        return (1..=MAX_PAD_BUTTON)
            .contains(&button)
            .then_some(QuickKey::PadButton(button));
    }
    parse_dik_name(text).map(QuickKey::Keyboard)
}

/// How a manifest writes a Quick Bar key.
fn quick_key_text(key: QuickKey) -> String {
    match key {
        QuickKey::Sub => "sub".to_owned(),
        QuickKey::Ctrl => "ctrl".to_owned(),
        QuickKey::PadButton(n) => format!("P{n}"),
        QuickKey::Keyboard(dik) => key_name(dik),
    }
}

/// The farthest an on-screen control may be moved, as a fraction of the screen's shorter side.
pub const MAX_TOUCH_OFFSET: f32 = 0.20;

/// The shape of the on-screen action button cluster (`button_arrangement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ButtonArrangement {
    /// A diamond, as a pad has.
    #[default]
    Diamond,
    /// An arc around the thumb.
    Arc,
    /// A row.
    Row,
}

impl ButtonArrangement {
    /// Every arrangement.
    pub const ALL: [Self; 3] = [Self::Diamond, Self::Arc, Self::Row];

    /// The manifest's spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Diamond => "diamond",
            Self::Arc => "arc",
            Self::Row => "row",
        }
    }

    /// The arrangement `name` spells, in any letter case.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|arrangement| arrangement.name().eq_ignore_ascii_case(name))
    }
}

/// `offset` held within `-0.20..=0.20`; zero for one that is not a number.
fn clamp_offset(offset: f32) -> f32 {
    if offset.is_finite() {
        // `+ 0.0` turns a negative zero into zero, so equal offsets compare and write alike.
        offset.clamp(-MAX_TOUCH_OFFSET, MAX_TOUCH_OFFSET) + 0.0
    } else {
        0.0
    }
}

fn clamp_pair(pair: [f32; 2]) -> [f32; 2] {
    pair.map(clamp_offset)
}

/// Where the on-screen controls sit and how the buttons are arranged, as one platform has it
/// ([`ControlsPolicy::touch_layout`]).
///
/// An offset is a fraction of the screen's shorter side, `-0.20..=0.20` and finite. `x` is
/// positive toward the centre, `y` upward from the bottom edge; a front end mirrors `x` for a
/// left-handed player and keeps the controls on screen.
///
/// Its offsets are never NaN when it comes from a manifest or a policy, which makes [`Eq`] hold;
/// build one by hand through [`Self::sanitized`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TouchLayoutConfig {
    /// The direction pad's offset from its default place.
    pub dpad_offset: [f32; 2],
    /// The action buttons' offset from their default place.
    pub buttons_offset: [f32; 2],
    /// The action buttons' shape.
    pub button_arrangement: ButtonArrangement,
}

impl Eq for TouchLayoutConfig {}

impl TouchLayoutConfig {
    /// This layout with the offsets held within range.
    pub fn sanitized(self) -> Self {
        Self {
            dpad_offset: clamp_pair(self.dpad_offset),
            buttons_offset: clamp_pair(self.buttons_offset),
            button_arrangement: self.button_arrangement,
        }
    }
}

/// `[controls.touch_layout]` of the base or of one platform: what it does not say is `None`, and
/// left to the layer below.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TouchLayoutOverrides {
    /// `dpad_offset = [x, y]`.
    pub dpad_offset: Option<[f32; 2]>,
    /// `buttons_offset = [x, y]`.
    pub buttons_offset: Option<[f32; 2]>,
    /// `button_arrangement`.
    pub button_arrangement: Option<ButtonArrangement>,
}

impl Eq for TouchLayoutOverrides {}

impl TouchLayoutOverrides {
    /// `key = value` of the table. An offset is clamped; one that is not two finite numbers is
    /// dropped.
    pub(super) fn apply(&mut self, key: &str, value: &toml::Value) {
        match key {
            "dpad_offset" => {
                let pair = value.float_pair().map(clamp_pair);
                self.dpad_offset = pair.or(self.dpad_offset);
            }
            "buttons_offset" => {
                let pair = value.float_pair().map(clamp_pair);
                self.buttons_offset = pair.or(self.buttons_offset);
            }
            "button_arrangement" => {
                let named = value.scalar().and_then(ButtonArrangement::from_name);
                self.button_arrangement = named.or(self.button_arrangement);
            }
            _ => {}
        }
    }

    /// Puts what `other` says over this.
    fn overlay(&mut self, other: &Self) {
        self.dpad_offset = other.dpad_offset.or(self.dpad_offset);
        self.buttons_offset = other.buttons_offset.or(self.buttons_offset);
        self.button_arrangement = other.button_arrangement.or(self.button_arrangement);
    }

    /// These with the offsets held within range.
    fn sanitized(self) -> Self {
        Self {
            dpad_offset: self.dpad_offset.map(clamp_pair),
            buttons_offset: self.buttons_offset.map(clamp_pair),
            button_arrangement: self.button_arrangement,
        }
    }

    /// The layout these come to: what is not said is no offset and a diamond.
    fn resolve(&self) -> TouchLayoutConfig {
        TouchLayoutConfig {
            dpad_offset: self.dpad_offset.unwrap_or_default(),
            buttons_offset: self.buttons_offset.unwrap_or_default(),
            button_arrangement: self.button_arrangement.unwrap_or_default(),
        }
        .sanitized()
    }

    /// The lines of the table.
    pub(super) fn toml_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let pairs = [
            ("dpad_offset", self.dpad_offset),
            ("buttons_offset", self.buttons_offset),
        ];
        for (key, pair) in pairs {
            if let Some(pair) = pair.map(clamp_pair) {
                lines.push(format!("{key} = {}", toml::float_pair_text(pair)));
            }
        }
        if let Some(arrangement) = self.button_arrangement {
            lines.push(format!(
                "button_arrangement = {}",
                toml::quote(arrangement.name())
            ));
        }
        lines
    }
}

/// The names the creator gave the core actions (`[controls.labels]`), for the Settings rows and
/// the on-screen controls. Each is at most [`MAX_LABEL_CHARS`] characters, trimmed, with no
/// control characters; one that comes to nothing is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionLabels {
    /// What the confirm button is called.
    pub confirm: Option<String>,
    /// What the cancel button is called.
    pub cancel: Option<String>,
    /// What the Sub button is called.
    pub sub: Option<String>,
    /// What dashing is called.
    pub dash: Option<String>,
}

impl ActionLabels {
    /// The keys of the table, in the order they are written.
    const KEYS: [&'static str; 4] = ["confirm", "cancel", "sub", "dash"];

    /// `text` as a label: control characters dropped, trimmed, cut to [`MAX_LABEL_CHARS`]
    /// characters; `None` when nothing is left.
    pub fn sanitize(text: &str) -> Option<String> {
        let clean: String = text.chars().filter(|ch| !ch.is_control()).collect();
        let cut: String = clean.trim().chars().take(MAX_LABEL_CHARS).collect();
        let cut = cut.trim();
        (!cut.is_empty()).then(|| cut.to_owned())
    }

    fn slot(&mut self, key: &str) -> Option<&mut Option<String>> {
        match key {
            "confirm" => Some(&mut self.confirm),
            "cancel" => Some(&mut self.cancel),
            "sub" => Some(&mut self.sub),
            "dash" => Some(&mut self.dash),
            _ => None,
        }
    }

    /// Names the action `key` (`confirm`, `cancel`, `sub` or `dash`) `text`, sanitized. False,
    /// with nothing changed, for another key or a text that comes to nothing.
    pub fn set(&mut self, key: &str, text: &str) -> bool {
        let (Some(slot), Some(label)) = (self.slot(key), Self::sanitize(text)) else {
            return false;
        };
        *slot = Some(label);
        true
    }

    /// The label of the action `key`, if it has one.
    pub fn get(&self, key: &str) -> Option<&str> {
        match key {
            "confirm" => self.confirm.as_deref(),
            "cancel" => self.cancel.as_deref(),
            "sub" => self.sub.as_deref(),
            "dash" => self.dash.as_deref(),
            _ => None,
        }
    }

    /// These labels, sanitized again.
    fn sanitized(&self) -> Self {
        let clean = |label: &Option<String>| label.as_deref().and_then(Self::sanitize);
        Self {
            confirm: clean(&self.confirm),
            cancel: clean(&self.cancel),
            sub: clean(&self.sub),
            dash: clean(&self.dash),
        }
    }

    /// Puts the labels `other` has over these.
    fn overlay(&mut self, other: &Self) {
        for key in Self::KEYS {
            if let (Some(label), Some(slot)) = (other.get(key), self.slot(key)) {
                *slot = Some(label.to_owned());
            }
        }
    }

    fn toml_lines(&self) -> Vec<String> {
        Self::KEYS
            .into_iter()
            .filter_map(|key| Some(format!("{key} = {}", toml::quote(self.get(key)?))))
            .collect()
    }
}

/// The `[controls]` tables of the manifest's base or of one platform: what they do not say is
/// `None` or empty, and left to the layer below.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlsConfig {
    /// `mode`.
    pub mode: Option<ControlMode>,
    /// `wasd_movement`.
    pub wasd_movement: Option<bool>,
    /// `pad_buttons`.
    pub pad_buttons: Option<PadButtonLayout>,
    /// `quick_bar_keys`: the strip's keys. An empty list shows no key button.
    pub quick_bar_keys: Option<Vec<QuickKey>>,
    /// `quick_bar_fast_forward`.
    pub quick_bar_fast_forward: Option<bool>,
    /// `[controls.labels]`.
    pub labels: ActionLabels,
    /// `[controls.keys]`: physical key and what it is remapped to, by key, one entry a key.
    pub keys: Vec<(u8, KeyTarget)>,
    /// `[controls.touch_layout]`.
    pub touch_layout: TouchLayoutOverrides,
}

impl ControlsConfig {
    /// Whether it says nothing at all.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Remaps the physical key `physical` to `target`, replacing its earlier remap.
    pub fn set_key_remap(&mut self, physical: u8, target: KeyTarget) {
        match self.keys.binary_search_by_key(&physical, |&(dik, _)| dik) {
            Ok(at) => self.keys[at] = (physical, target),
            Err(at) => self.keys.insert(at, (physical, target)),
        }
    }

    /// `key = value` of `[controls]`, or of `[controls.<sub>]` when `sub` names one.
    pub(super) fn apply(&mut self, sub: Option<&str>, key: &str, value: &toml::Value) {
        match sub {
            None => self.apply_option(key, value),
            Some("labels") => {
                if let Some(text) = value.scalar() {
                    self.labels.set(key, text);
                }
            }
            Some("touch_layout") => self.touch_layout.apply(key, value),
            Some("keys") => {
                let remap = parse_dik_name(key).zip(value.scalar().and_then(KeyTarget::from_text));
                if let Some((physical, target)) = remap {
                    self.set_key_remap(physical, target);
                }
            }
            Some(_) => {}
        }
    }

    fn apply_option(&mut self, key: &str, value: &toml::Value) {
        let text = value.scalar();
        match key {
            "mode" => self.mode = text.and_then(ControlMode::from_name).or(self.mode),
            "wasd_movement" => {
                self.wasd_movement = text.and_then(values::flag).or(self.wasd_movement);
            }
            "pad_buttons" => {
                self.pad_buttons = text
                    .and_then(PadButtonLayout::from_name)
                    .or(self.pad_buttons);
            }
            "quick_bar_fast_forward" => {
                self.quick_bar_fast_forward =
                    text.and_then(values::flag).or(self.quick_bar_fast_forward);
            }
            "quick_bar_keys" => {
                let listed = value.strings().and_then(|items| {
                    let keys: Vec<QuickKey> =
                        items.iter().filter_map(|k| parse_quick_key(k)).collect();
                    // A list of nothing but misspellings must not hide every button.
                    (items.is_empty() || !keys.is_empty()).then_some(keys)
                });
                self.quick_bar_keys = listed.or(self.quick_bar_keys.take());
            }
            _ => {}
        }
    }

    /// Puts what `other` says over this.
    pub(super) fn overlay(&mut self, other: &Self) {
        self.mode = other.mode.or(self.mode);
        self.wasd_movement = other.wasd_movement.or(self.wasd_movement);
        self.pad_buttons = other.pad_buttons.or(self.pad_buttons);
        self.quick_bar_fast_forward = other.quick_bar_fast_forward.or(self.quick_bar_fast_forward);
        if other.quick_bar_keys.is_some() {
            self.quick_bar_keys.clone_from(&other.quick_bar_keys);
        }
        self.labels.overlay(&other.labels);
        for &(physical, target) in &other.keys {
            self.set_key_remap(physical, target);
        }
        self.touch_layout.overlay(&other.touch_layout);
    }

    /// The lines of `[controls]`.
    pub(super) fn toml_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(mode) = self.mode {
            lines.push(format!("mode = {}", toml::quote(mode.name())));
        }
        if let Some(on) = self.wasd_movement {
            lines.push(format!("wasd_movement = {on}"));
        }
        if let Some(layout) = self.pad_buttons {
            lines.push(format!("pad_buttons = {}", toml::quote(layout.name())));
        }
        if let Some(keys) = &self.quick_bar_keys {
            let items: Vec<String> = keys
                .iter()
                .map(|&key| toml::quote(&quick_key_text(key)))
                .collect();
            lines.push(format!("quick_bar_keys = [{}]", items.join(", ")));
        }
        if let Some(on) = self.quick_bar_fast_forward {
            lines.push(format!("quick_bar_fast_forward = {on}"));
        }
        lines
    }

    /// The lines of `[controls.labels]`.
    pub(super) fn label_lines(&self) -> Vec<String> {
        self.labels.toml_lines()
    }

    /// The lines of `[controls.touch_layout]`.
    pub(super) fn touch_layout_lines(&self) -> Vec<String> {
        self.touch_layout.toml_lines()
    }

    /// The lines of `[controls.keys]`.
    pub(super) fn key_lines(&self) -> Vec<String> {
        self.keys
            .iter()
            .map(|&(physical, target)| {
                let key = toml::quote_key(&key_name(physical));
                format!("{key} = {}", toml::quote(&target.to_text()))
            })
            .collect()
    }
}

/// `W`, `A`, `S` and `D` as the directions they stand for.
const WASD: [(u8, KeyTarget); 4] = [
    (0x11, KeyTarget::Up),
    (0x1E, KeyTarget::Left),
    (0x1F, KeyTarget::Down),
    (0x20, KeyTarget::Right),
];

/// What `[controls]` comes to on one platform ([`super::SettingsPolicy::controls`]).
///
/// The keyboard rules add to a physical key's own effect and never take it away: `E = "confirm"`
/// holds confirm while E is held, and E stays a key the game can read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlsPolicy {
    config: ControlsConfig,
    touch_layout: TouchLayoutConfig,
}

impl ControlsPolicy {
    /// The policy of the base tables with the platform's over them.
    pub(super) fn resolve(base: &ControlsConfig, platform: &ControlsConfig) -> Self {
        let mut config = base.clone();
        config.overlay(platform);
        config.labels = config.labels.sanitized();
        config.quick_bar_keys = config.quick_bar_keys.map(|mut keys| {
            let mut seen = Vec::with_capacity(keys.len());
            keys.retain(|key| {
                let fresh = !seen.contains(key);
                seen.push(*key);
                fresh
            });
            keys.truncate(MAX_QUICK_BAR_KEYS);
            keys
        });
        config.touch_layout = config.touch_layout.sanitized();
        let touch_layout = config.touch_layout.resolve();
        Self {
            config,
            touch_layout,
        }
    }

    /// Where the on-screen controls sit and how the buttons are arranged: no offset and a diamond
    /// unless the manifest says otherwise.
    pub fn touch_layout(&self) -> &TouchLayoutConfig {
        &self.touch_layout
    }

    /// The control paradigm, if the manifest names one.
    pub fn mode(&self) -> Option<ControlMode> {
        self.config.mode
    }

    /// Whether W, A, S and D walk, besides the arrows. Default off.
    pub fn wasd_movement(&self) -> bool {
        self.config.wasd_movement.unwrap_or(false)
    }

    /// The on-screen action buttons; [`PadButtonLayout::Auto`] leaves them to the controls scan.
    pub fn pad_buttons(&self) -> PadButtonLayout {
        self.config.pad_buttons.unwrap_or_default()
    }

    /// The Quick Bar's keys when the creator lists them (no repeats, at most
    /// [`MAX_QUICK_BAR_KEYS`]); `None` leaves them to the controls scan.
    pub fn quick_bar_keys(&self) -> Option<&[QuickKey]> {
        self.config.quick_bar_keys.as_deref()
    }

    /// Whether the Quick Bar has a Fast-Forward button, when the creator says; `None` leaves it
    /// to the policy's own rule.
    pub fn quick_bar_fast_forward(&self) -> Option<bool> {
        self.config.quick_bar_fast_forward
    }

    /// The names of the core actions.
    pub fn labels(&self) -> &ActionLabels {
        &self.config.labels
    }

    /// The keyboard remaps of `[controls.keys]`, by physical key (one each).
    pub fn key_remaps(&self) -> &[(u8, KeyTarget)] {
        &self.config.keys
    }

    /// Whether any key is remapped, WASD included.
    pub fn has_key_rules(&self) -> bool {
        self.wasd_movement() || !self.config.keys.is_empty()
    }

    /// The rules in force as (physical key, target): the remaps, then W, A, S, D for the keys the
    /// remaps leave alone.
    fn rules(&self) -> impl Iterator<Item = (u8, KeyTarget)> + '_ {
        let wasd = if self.wasd_movement() { &WASD[..] } else { &[] };
        let free = wasd
            .iter()
            .copied()
            .filter(|(dik, _)| !self.config.keys.iter().any(|(own, _)| own == dik));
        self.config.keys.iter().copied().chain(free)
    }

    /// The physical key `physical_dik` went down (`held`) or up: holds or releases what it is
    /// remapped to in `snapshot`. For a snapshot kept up to date key by key; two keys with the
    /// same target release it together, which [`Self::apply_wasd_and_remaps`] does not.
    pub fn apply_keyboard_remaps(
        &self,
        physical_dik: u8,
        held: bool,
        snapshot: &mut InputSnapshot,
    ) {
        for (_, target) in self.rules().filter(|&(dik, _)| dik == physical_dik) {
            target.apply(held, snapshot);
        }
    }

    /// Holds in `snapshot` what every physical key in `physical` is remapped to. Nothing is ever
    /// released, so a snapshot built afresh each tick gets the same answer whatever the order.
    pub fn apply_wasd_and_remaps_for(&self, physical: &KeyboardKeys, snapshot: &mut InputSnapshot) {
        for (dik, target) in self.rules() {
            if physical.is_held(dik) {
                target.apply(true, snapshot);
            }
        }
    }

    /// [`Self::apply_wasd_and_remaps_for`] with the keys `snapshot` holds as the physical ones:
    /// for the snapshot of a tick, before anything else adds keys to it. The rules read the keys
    /// as they were, so a swap (`Tab = "M"`, `M = "Tab"`) does not chain.
    pub fn apply_wasd_and_remaps(&self, snapshot: &mut InputSnapshot) {
        let physical = snapshot.keys;
        self.apply_wasd_and_remaps_for(&physical, snapshot);
    }
}
