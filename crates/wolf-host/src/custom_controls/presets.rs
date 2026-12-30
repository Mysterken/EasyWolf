//! The ready-made touch layouts, the named presets a player saves, and the files they live in:
//! a game's `controls.toml` and the preset folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use wolf_text::tr;

use super::format::{self, clean_name};
use super::{
    AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, CustomControlsProfile,
    MAX_PAD_BUTTON, OrientationLayout, TouchControlKind, TouchControlSpec,
};

/// The file extension of a preset.
const PRESET_EXTENSION: &str = "toml";
/// The longest a preset's file name stem is, in characters.
const MAX_SLUG_CHARS: usize = 40;
/// The most buttons the baseline layout places.
const MAX_BASELINE_BUTTONS: usize = 12;

/// Which of the on-screen controls a game has, chosen as one of four pictures in the layout
/// editor. A preset holds no positions: the buttons stand where the standard layout puts them,
/// so it follows the player's button layout and hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TouchPreset {
    /// The buttons the game reads.
    #[default]
    Automatic,
    /// The pad, Confirm and Cancel.
    Simple,
    /// As [`Self::Automatic`], with a Dash that a tap holds and another lets go.
    DashStaysOn,
    /// No pad (the player walks by tapping the game): Confirm and Cancel only.
    TapToWalk,
}

impl TouchPreset {
    /// Every preset, in the order the editor shows them.
    pub const ALL: [Self; 4] = [
        Self::Automatic,
        Self::Simple,
        Self::DashStaysOn,
        Self::TapToWalk,
    ];

    /// The spelling in a controls file.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Simple => "simple",
            Self::DashStaysOn => "dash_stays_on",
            Self::TapToWalk => "tap_to_walk",
        }
    }

    /// The preset a controls file spells `key`.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.key() == key)
    }

    /// The name on its picture.
    pub fn name(self) -> &'static str {
        match self {
            Self::Automatic => tr::editor_preset_automatic(),
            Self::Simple => tr::editor_preset_simple(),
            Self::DashStaysOn => tr::editor_preset_dash_stays_on(),
            Self::TapToWalk => tr::editor_preset_tap_to_walk(),
        }
    }

    /// The line under the name.
    pub fn description(self) -> &'static str {
        match self {
            Self::Automatic => tr::editor_preset_automatic_note(),
            Self::Simple => tr::editor_preset_simple_note(),
            Self::DashStaysOn => tr::editor_preset_dash_stays_on_note(),
            Self::TapToWalk => tr::editor_preset_tap_to_walk_note(),
        }
    }
}

/// A button the baseline layout places.
#[derive(Debug, Clone, Copy)]
struct Seed {
    target: ControlTarget,
    behavior: ButtonBehavior,
}

impl Seed {
    const fn new(target: ControlTarget) -> Self {
        Self {
            target,
            behavior: ButtonBehavior::Momentary,
        }
    }
}

/// The layout a game gets before the player edits anything: the D-pad on the thumb's side and
/// `button_count` buttons on the other (Confirm, Cancel, Sub, then pad buttons 4 and up), in
/// portrait and in landscape. `left_handed` swaps the sides. At most twelve buttons are placed.
pub fn default_orientation_layout(left_handed: bool, button_count: usize) -> OrientationLayout {
    let buttons: Vec<Seed> = [
        ControlTarget::Confirm,
        ControlTarget::Cancel,
        ControlTarget::Sub,
    ]
    .into_iter()
    .chain((4..=MAX_PAD_BUTTON).map(ControlTarget::Pad))
    .take(button_count.min(MAX_BASELINE_BUTTONS))
    .map(Seed::new)
    .collect();
    layout_of(left_handed, true, &buttons)
}

fn layout_of(left_handed: bool, dpad: bool, buttons: &[Seed]) -> OrientationLayout {
    OrientationLayout {
        portrait: controls(left_handed, dpad, buttons, Orientation::Portrait),
        landscape: controls(left_handed, dpad, buttons, Orientation::Landscape),
    }
    .sanitized()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Orientation {
    Portrait,
    Landscape,
}

impl Orientation {
    /// Where the D-pad sits (from its corner), and the first button slot with the step between
    /// slots: columns inward from the edge, rows up from the bottom, in screen fractions.
    const fn geometry(self) -> ((f32, f32), (f32, f32), (f32, f32)) {
        match self {
            Self::Portrait => ((0.05, 0.08), (0.05, 0.08), (0.20, 0.085)),
            Self::Landscape => ((0.04, 0.08), (0.04, 0.08), (0.085, 0.20)),
        }
    }
}

fn controls(
    left_handed: bool,
    dpad: bool,
    buttons: &[Seed],
    orientation: Orientation,
) -> Vec<TouchControlSpec> {
    let (dpad_at, first, step) = orientation.geometry();
    let (dpad_anchor, button_anchor) = if left_handed {
        (AnchorCorner::BottomRight, AnchorCorner::BottomLeft)
    } else {
        (AnchorCorner::BottomLeft, AnchorCorner::BottomRight)
    };
    let mut out = Vec::new();
    let mut id = 0u32;
    if dpad {
        id = id.saturating_add(1);
        out.push(TouchControlSpec::new(
            id,
            TouchControlKind::Dpad,
            dpad_anchor,
            dpad_at.0,
            dpad_at.1,
        ));
    }
    for (slot, seed) in buttons.iter().enumerate() {
        id = id.saturating_add(1);
        // Two rows of buttons, filled column by column from the edge.
        let (column, row) = (slot / 2, slot % 2);
        #[allow(clippy::cast_precision_loss)]
        let (column, row) = (column as f32, row as f32);
        let kind = TouchControlKind::Button {
            target: seed.target,
            behavior: seed.behavior,
            label: seed.target.short_label(),
            shape: ButtonShape::Circle,
        };
        out.push(TouchControlSpec::new(
            id,
            kind,
            button_anchor,
            first.0 + step.0 * column,
            first.1 + step.1 * row,
        ));
    }
    out
}

/// The profile saved in the file `path`; `None` when there is no such file or it cannot be read.
pub fn load_profile(path: &Path) -> Option<CustomControlsProfile> {
    let text = fs::read_to_string(path).ok()?;
    Some(format::from_toml(&text).profile)
}

/// Writes `profile` to the file `path`, making its folder. A profile that changes nothing
/// removes the file instead, so that "Reset" leaves no file behind.
pub fn save_profile(path: &Path, profile: &CustomControlsProfile) -> io::Result<()> {
    if profile.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    write_file(path, &format::to_toml(profile, None))
}

/// Writes `text` to `path` through a temporary file beside it, so that a crash leaves the old
/// file or the new one.
fn write_file(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        fs::create_dir_all(folder)?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    fs::write(&partial, text)?;
    fs::rename(&partial, path).inspect_err(|_| {
        let _ = fs::remove_file(&partial);
    })
}

/// A preset the player saved.
#[derive(Debug, Clone, PartialEq)]
pub struct UserPreset {
    /// The name the player gave it.
    pub name: String,
    /// The file's name without its extension: lower-case letters, digits, `-` and `_`.
    pub slug: String,
    /// What it holds.
    pub profile: CustomControlsProfile,
}

/// `name` as a file name stem: lower-case ASCII letters and digits, the runs of anything else
/// one `-`, none at either end, at most 40 characters. Empty when nothing is left.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(MAX_SLUG_CHARS);
    slug.trim_end_matches('-').to_owned()
}

/// Whether `slug` is a name [`slugify`] and the folder may hold: no path in it.
fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= MAX_SLUG_CHARS
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn preset_path(dir: &Path, slug: &str) -> PathBuf {
    dir.join(format!("{slug}.{PRESET_EXTENSION}"))
}

/// The presets in the folder `dir`, by name. A missing folder holds none; a file that is not a
/// preset is skipped.
pub fn list_user_presets(dir: &Path) -> Vec<UserPreset> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut presets: Vec<UserPreset> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let slug = path.file_stem()?.to_str()?.to_owned();
            if path.extension().and_then(|e| e.to_str()) != Some(PRESET_EXTENSION)
                || !is_slug(&slug)
            {
                return None;
            }
            let parsed = format::from_toml(&fs::read_to_string(&path).ok()?);
            Some(UserPreset {
                name: parsed.name.unwrap_or_else(|| slug.clone()),
                slug,
                profile: parsed.profile,
            })
        })
        .collect();
    presets.sort_by_cached_key(|preset| (preset.name.to_lowercase(), preset.slug.clone()));
    presets
}

/// Saves `profile` as the preset `name` in the folder `dir`, making it, and returns the slug
/// of its file. A preset of the same slug is replaced. A name with no letter or digit is an
/// `InvalidInput` error.
pub fn save_user_preset(
    dir: &Path,
    name: &str,
    profile: &CustomControlsProfile,
) -> io::Result<String> {
    let name = clean_name(name);
    let slug = slugify(&name);
    if slug.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a preset needs a name with a letter or a digit",
        ));
    }
    write_file(
        &preset_path(dir, &slug),
        &format::to_toml(profile, Some(&name)),
    )?;
    Ok(slug)
}

/// Deletes the preset `slug` from the folder `dir`. True when there was one; a slug that is not
/// a plain name (a path) is `InvalidInput`.
pub fn delete_user_preset(dir: &Path, slug: &str) -> io::Result<bool> {
    if !is_slug(slug) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not the name of a preset",
        ));
    }
    match fs::remove_file(preset_path(dir, slug)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
