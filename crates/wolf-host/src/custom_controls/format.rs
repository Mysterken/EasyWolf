//! The `controls.toml` file: a [`CustomControlsProfile`] written and read as the small part of TOML
//! it needs (tables, arrays of tables, strings, numbers), without a dependency.
//!
//! ```toml
//! version = 1
//! name = "My preset"          # named presets only
//!
//! [touch]                     # present when the layout is the player's own
//!
//! [[touch.landscape]]
//! id = 1
//! kind = "dpad"
//! anchor = "bottom_left"
//! nx = 0.04
//! ny = 0.06
//! scale = 1.0
//!
//! [[touch.landscape]]
//! id = 2
//! kind = "button"
//! target = "confirm"
//! behavior = "momentary"
//! label = "OK"
//! shape = "circle"
//! anchor = "bottom_right"
//! nx = 0.04
//! ny = 0.06
//! scale = 1.0
//! opacity = 0.8
//!
//! [[gamepad]]
//! code = 99
//! target = "Q"
//! behavior = "toggle"
//! ```
//!
//! Reading never fails: a line that makes no sense is skipped, an entry that cannot be a control
//! or a binding is dropped, and every value is clamped by the `sanitized` methods of the model.

use super::TouchPreset;
use super::{
    AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, CustomControlsProfile,
    GamepadBinding, OrientationLayout, PROFILE_VERSION, TouchControlKind, TouchControlSpec,
    clean_label,
};

/// The longest a preset's name is, in characters.
pub const MAX_NAME_CHARS: usize = 40;

/// What a file held: the profile, and the name of a named preset.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedProfile {
    /// The `name` of a preset file; `None` for a game's own file or a name that came out empty.
    pub name: Option<String>,
    /// The profile, sanitized.
    pub profile: CustomControlsProfile,
}

/// `profile` as TOML, with the `name` header of a preset when `name` is given. Reading the text
/// back ([`from_toml`]) gives the sanitized profile.
pub fn to_toml(profile: &CustomControlsProfile, name: Option<&str>) -> String {
    let profile = profile.clone().sanitized();
    let mut out = format!("version = {PROFILE_VERSION}\n");
    if let Some(name) = name.map(clean_name).filter(|name| !name.is_empty()) {
        out.push_str(&format!("name = {}\n", quote(&name)));
    }
    if profile.preset != TouchPreset::Automatic {
        out.push_str(&format!("preset = {}\n", quote(profile.preset.key())));
    }
    if let Some(layout) = &profile.touch {
        out.push_str("\n[touch]\n");
        write_controls(&mut out, "touch.portrait", &layout.portrait);
        write_controls(&mut out, "touch.landscape", &layout.landscape);
    }
    for binding in &profile.gamepad {
        out.push_str("\n[[gamepad]]\n");
        out.push_str(&format!("code = {}\n", binding.code));
        out.push_str(&format!(
            "target = {}\n",
            quote(&binding.target.to_key_str())
        ));
        out.push_str(&format!("behavior = {}\n", quote(binding.behavior.name())));
    }
    out
}

/// The profile `text` holds, and the name of a preset. Anything unreadable is left out.
pub fn from_toml(text: &str) -> ParsedProfile {
    let tables = parse_tables(text);
    let mut name = None;
    let mut touch: Option<OrientationLayout> = None;
    let mut gamepad = Vec::new();
    let mut preset = TouchPreset::default();
    for table in &tables {
        match table.path.as_str() {
            "" => {
                name = table.text("name").map(clean_name).filter(|n| !n.is_empty());
                preset = table
                    .text("preset")
                    .and_then(TouchPreset::from_key)
                    .unwrap_or_default();
            }
            "touch" => {
                touch.get_or_insert_with(OrientationLayout::default);
            }
            "touch.portrait" | "touch.landscape" => {
                let layout = touch.get_or_insert_with(OrientationLayout::default);
                let controls = if table.path == "touch.portrait" {
                    &mut layout.portrait
                } else {
                    &mut layout.landscape
                };
                controls.extend(read_control(table));
            }
            "gamepad" => gamepad.extend(read_binding(table)),
            _ => {}
        }
    }
    let profile = CustomControlsProfile {
        version: PROFILE_VERSION,
        touch,
        gamepad,
        preset,
    }
    .sanitized();
    ParsedProfile { name, profile }
}

impl CustomControlsProfile {
    /// The profile as the text of a `controls.toml` ([`to_toml`]).
    pub fn to_toml(&self) -> String {
        to_toml(self, None)
    }

    /// The profile `text` holds ([`from_toml`]).
    pub fn from_toml(text: &str) -> Self {
        from_toml(text).profile
    }
}

fn write_controls(out: &mut String, path: &str, controls: &[TouchControlSpec]) {
    for control in controls {
        out.push_str(&format!("\n[[{path}]]\nid = {}\n", control.id));
        match &control.kind {
            TouchControlKind::Dpad => out.push_str("kind = \"dpad\"\n"),
            TouchControlKind::Button {
                target,
                behavior,
                label,
                shape,
            } => {
                out.push_str("kind = \"button\"\n");
                out.push_str(&format!("target = {}\n", quote(&target.to_key_str())));
                out.push_str(&format!("behavior = {}\n", quote(behavior.name())));
                out.push_str(&format!("label = {}\n", quote(label)));
                out.push_str(&format!("shape = {}\n", quote(shape.name())));
            }
        }
        out.push_str(&format!("anchor = {}\n", quote(control.anchor.name())));
        out.push_str(&format!("nx = {}\n", number(control.nx)));
        out.push_str(&format!("ny = {}\n", number(control.ny)));
        out.push_str(&format!("scale = {}\n", number(control.scale)));
        if let Some(opacity) = control.opacity {
            out.push_str(&format!("opacity = {}\n", number(opacity)));
        }
    }
}

fn read_control(table: &Table) -> Option<TouchControlSpec> {
    let kind = match table.text("kind")?.to_ascii_lowercase().as_str() {
        "dpad" => TouchControlKind::Dpad,
        "button" => {
            let target = ControlTarget::from_key_str(table.text("target")?)?;
            TouchControlKind::Button {
                target,
                behavior: table
                    .text("behavior")
                    .and_then(ButtonBehavior::from_name)
                    .unwrap_or_default(),
                label: table.text("label").map(clean_label).unwrap_or_default(),
                shape: table
                    .text("shape")
                    .and_then(ButtonShape::from_name)
                    .unwrap_or_default(),
            }
        }
        _ => return None,
    };
    Some(TouchControlSpec {
        id: table
            .integer("id")
            .and_then(|id| u32::try_from(id).ok())
            .unwrap_or(0),
        kind,
        anchor: table
            .text("anchor")
            .and_then(AnchorCorner::from_name)
            .unwrap_or_default(),
        nx: table.number("nx").unwrap_or(0.0),
        ny: table.number("ny").unwrap_or(0.0),
        scale: table.number("scale").unwrap_or(1.0),
        opacity: table.number("opacity"),
    })
}

fn read_binding(table: &Table) -> Option<GamepadBinding> {
    let code = u32::try_from(table.integer("code")?).ok()?;
    let target = ControlTarget::from_key_str(table.text("target")?)?;
    Some(GamepadBinding {
        code,
        target,
        behavior: table
            .text("behavior")
            .and_then(ButtonBehavior::from_name)
            .unwrap_or_default(),
    })
}

/// A preset's name: control characters dropped, trimmed, cut at [`MAX_NAME_CHARS`].
pub(super) fn clean_name(text: &str) -> String {
    let kept: String = text.chars().filter(|c| !c.is_control()).collect();
    let cut: String = kept.trim().chars().take(MAX_NAME_CHARS).collect();
    cut.trim_end().to_owned()
}

/// `value` as a TOML number that reads back as the same `f32`.
fn number(value: f32) -> String {
    let text = format!("{value}");
    if text.contains(['.', 'e', 'E']) {
        text
    } else {
        format!("{text}.0")
    }
}

/// `text` as a TOML basic string.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One table of the document, or one element of an array of tables.
#[derive(Debug, Default)]
struct Table {
    path: String,
    entries: Vec<(String, String)>,
}

impl Table {
    fn text(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    fn number(&self, key: &str) -> Option<f32> {
        let value: f32 = self.text(key)?.trim().replace('_', "").parse().ok()?;
        value.is_finite().then_some(value)
    }

    fn integer(&self, key: &str) -> Option<i64> {
        self.text(key)?.trim().replace('_', "").parse().ok()
    }
}

/// The tables of `text` in order, the top level first. A header that is not a plain dotted name
/// opens a table of no path, so the keys under it are not taken for another table's.
fn parse_tables(text: &str) -> Vec<Table> {
    let mut tables = vec![Table::default()];
    for line in text.lines() {
        let line = strip_comment(line);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let name = header
                .strip_prefix('[')
                .unwrap_or(header)
                .trim_end_matches(']')
                .trim();
            let known = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
            tables.push(Table {
                path: if known {
                    name.to_owned()
                } else {
                    "?".to_owned()
                },
                entries: Vec::new(),
            });
        } else if let Some((key, value)) = line.split_once('=')
            && let Some(table) = tables.last_mut()
        {
            table
                .entries
                .push((key.trim().to_owned(), unquote(value.trim())));
        }
    }
    tables
}

/// `line` without a trailing `# comment` that is outside a string.
fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        match c {
            '\\' if in_string => escaped = !escaped,
            '"' if !escaped => in_string = !in_string,
            '#' if !in_string => return &line[..at],
            _ => escaped = false,
        }
    }
    line
}

/// A value: a basic string unescaped, anything else as written.
fn unquote(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"') else {
        return value.to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}
