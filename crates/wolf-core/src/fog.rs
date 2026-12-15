//! The fog layer (遠景 "Fog", system variables 61 to 65): a screen-sized
//! image tiled over the whole map scene, drawn last, scrolling by itself.
//!
//! The update is the panorama's with its own numbers and a speed that is
//! divided where the panorama's is multiplied. Everything here is plain
//! data and integer maths; the host loads the image and the renderer draws
//! it ([`FogBlend`], [`fog_alpha`]).

use crate::audio::system_cell;
use crate::database::{Databases, DbCell};
use crate::panorama::PANORAMA_IMAGE_TYPE;
use crate::variables::VariableStore;

/// System variable 61, the fog number: [`FOG_NONE`], [`FOG_FROM_STRING`]
/// or the row of `SysDatabase` type 13 ([`PANORAMA_IMAGE_TYPE`], the same
/// list the panoramas use).
pub const SYSTEM_FOG_NUMBER: u32 = 61;
/// System variables 62 and 63, the fog's X and Y speed in 1/8 pixel per tick.
pub const SYSTEM_FOG_SPEED_X: u32 = 62;
/// System variable 63, the fog's Y speed (see [`SYSTEM_FOG_SPEED_X`]).
pub const SYSTEM_FOG_SPEED_Y: u32 = 63;
/// System variable 64, the blend mode ([`FogBlend::from_variable`]).
pub const SYSTEM_FOG_BLEND: u32 = 64;
/// System variable 65, the opacity ([`fog_alpha`]).
pub const SYSTEM_FOG_OPACITY: u32 = 65;

/// Fog number: no fog.
pub const FOG_NONE: i32 = -1;
/// Fog number: the file is named by a string. Not implemented: no game we
/// have uses it, and the string it reads (and the speeds and divisor it
/// parses out of it) is not mapped to a system string yet. It loads
/// nothing and draws nothing.
pub const FOG_FROM_STRING: i32 = -2;

/// What variable 61 reads before anything sets it. **Assumption, not
/// verified in Game.exe:** with 0 an unset game would draw row 0 of the
/// list on every map, so a fresh game has no fog. (The v2.0 game's title
/// event writes 4 into variable 61 itself.)
pub const DEFAULT_FOG_NUMBER: i32 = FOG_NONE;
/// What variable 64 (blend mode) reads before anything sets it.
/// **Assumption, not verified in Game.exe:** normal alpha. Nothing in the v2.0
/// game's title event writes variable 64 or 65 directly; its only writes
/// are in the common event that sets a fog from its arguments.
pub const DEFAULT_FOG_BLEND: i32 = 0;
/// What variable 65 (opacity) reads before anything sets it.
/// **Assumption, not verified in Game.exe:** 255, the opacity that gives the
/// title's dust the brightness of the native golden (`01_title_screen`: 598
/// bright pixels at a mean level of 249.2; with 255 the engine draws 619 at
/// 249.1). The dust image's opaque pixels are white, so a lower opacity
/// would dim them below the golden's.
pub const DEFAULT_FOG_OPACITY: i32 = 255;

/// The stand-in for Game.exe's screen-level term ("D" in the alpha formula, which
/// reads `min(255 - D, variable 65)`). Its meaning is not verified (a
/// screen-level darkening); the panorama code has no such term, and 0 is
/// the value the panorama's `D == 0` branch (no blend) has.
pub const FOG_SCREEN_DARKENING: i32 = 0;

/// The divisor of the fog speed (a global of Game.exe, 1 at start-up).
const SPEED_DIVISOR: i32 = 1;
/// Fixed point of the accumulators: 8 units to a pixel.
const UNITS_PER_PIXEL: i32 = 8;
/// Fixed point of the camera position: 4 units (quarter pixels) to a pixel.
const CAMERA_UNITS_PER_PIXEL: i32 = 4;

/// How the fog's pixels meet the ones beneath (`DxLib` blend modes 1 to 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FogBlend {
    /// Variable 64 `<= 0`: normal alpha.
    Normal,
    /// Variable 64 `== 1`.
    Add,
    /// Variable 64 `== 2`.
    Subtract,
    /// Variable 64 `>= 3`.
    Multiply,
}

impl FogBlend {
    /// Returns the blend mode system variable 64 selects (values up to 0 are normal, 3 and up multiply).
    pub fn from_variable(value: i32) -> Self {
        match value {
            i32::MIN..=0 => Self::Normal,
            1 => Self::Add,
            2 => Self::Subtract,
            3..=i32::MAX => Self::Multiply,
        }
    }
}

/// The alpha the fog is drawn with: `min(255 - darkening, opacity)`,
/// floored at 0 (and never above 255, what a `u8` holds).
pub fn fog_alpha(opacity: i32, darkening: i32) -> u8 {
    let limit = 255_i32.saturating_sub(darkening);
    let alpha = limit.min(opacity).clamp(0, 255);
    u8::try_from(alpha).unwrap_or(u8::MAX)
}

/// A fog row of `SysDatabase` type 13 as the load reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FogSpec {
    /// The fog image file name.
    pub file: String,
    /// Field 1, written to variable 62.
    pub speed_x: i32,
    /// Field 2, written to variable 63.
    pub speed_y: i32,
    /// Field 3, the camera link divisor; `None` when the type has no
    /// fourth field (the load then leaves the link as it was).
    pub link: Option<i32>,
}

/// Row `number` of the fog list; `None` when there is no such row or it
/// names no file.
pub fn fog_row(databases: &Databases, number: i32) -> Option<FogSpec> {
    let list = i32::try_from(PANORAMA_IMAGE_TYPE).ok()?;
    let DbCell::Str(file) = system_cell(databases, list, number, 0)? else {
        return None;
    };
    if file.is_empty() {
        return None;
    }
    let int = |field| match system_cell(databases, list, number, field) {
        Some(DbCell::Int(value)) => value,
        _ => 0,
    };
    let has_link = databases
        .system
        .as_ref()
        .and_then(|db| db.types.get(PANORAMA_IMAGE_TYPE))
        .is_some_and(|ty| ty.fields.len() > 3);
    Some(FogSpec {
        file,
        speed_x: int(1),
        speed_y: int(2),
        link: has_link.then(|| int(3)),
    })
}

/// Whether row `number` of the fog list is there with an empty file name (the row that
/// clears the fog).
fn fog_row_is_blank(databases: &Databases, number: i32) -> bool {
    i32::try_from(PANORAMA_IMAGE_TYPE)
        .ok()
        .and_then(|list| system_cell(databases, list, number, 0))
        .is_some_and(|cell| matches!(cell, DbCell::Str(file) if file.is_empty()))
}

/// What the host must do after [`FogLayer::sync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FogLoad {
    /// Nothing is loaded and nothing is drawn (number -1, -2, or a number
    /// that names no row).
    Clear,
    /// Load the image `file`, then tell the layer ([`FogLayer::image_ready`]).
    Image(String),
    /// The number names no usable row of the list ("changed to fog image
    /// %d, but picture cannot be found!"): nothing is drawn.
    RowMissing(i32),
}

/// Why a fog image cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FogImageError {
    /// The image has no pixels (zero width or height). Images smaller than
    /// the screen are fine: they tile.
    Empty,
}

/// An image size in 1/8 pixel.
fn scaled(size: u32) -> i32 {
    i32::try_from(size)
        .unwrap_or(i32::MAX)
        .wrapping_mul(UNITS_PER_PIXEL)
}

/// The fog's running state: which fog is loaded, its scroll accumulators
/// and its link, all in 1/8 pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FogLayer {
    loaded: i32,
    link: i32,
    /// The image's size; 2 x 2 until one is loaded.
    size: (u32, u32),
    has_image: bool,
    acc: (i32, i32),
    out: (i32, i32),
}

impl Default for FogLayer {
    fn default() -> Self {
        Self {
            loaded: FOG_NONE,
            link: 0,
            size: (2, 2),
            has_image: false,
            acc: (0, 0),
            out: (0, 0),
        }
    }
}

impl FogLayer {
    /// The image file of the fog the layer has loaded, for a host that lost the texture (a
    /// savestate's restore): `None` when no fog with an image is loaded.
    pub fn loaded_image(&self, databases: &Databases) -> Option<String> {
        if self.loaded < 0 || !self.has_image {
            return None;
        }
        fog_row(databases, self.loaded).map(|spec| spec.file)
    }

    /// Creates a fog layer with no fog shown.
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the fog variable 61 names when it differs from the loaded one:
    /// the accumulators restart, and a list row's speeds overwrite
    /// variables 62 and 63.
    pub fn sync(
        &mut self,
        variables: &mut VariableStore,
        databases: &Databases,
    ) -> Option<FogLoad> {
        let number = variables.system_var(SYSTEM_FOG_NUMBER);
        if number == self.loaded {
            return None;
        }
        self.loaded = number;
        self.acc = (0, 0);
        self.out = (0, 0);
        self.size = (2, 2);
        self.has_image = false;
        if number < 0 {
            // -1 is no fog; -2 (the string form) and anything below load
            // nothing here.
            return Some(FogLoad::Clear);
        }
        let Some(spec) = fog_row(databases, number) else {
            // A row that is there and names no file is how a game clears its fog.
            return Some(if fog_row_is_blank(databases, number) {
                FogLoad::Clear
            } else {
                FogLoad::RowMissing(number)
            });
        };
        variables.system.insert(SYSTEM_FOG_SPEED_X, spec.speed_x);
        variables.system.insert(SYSTEM_FOG_SPEED_Y, spec.speed_y);
        if let Some(link) = spec.link {
            self.link = link;
        }
        Some(FogLoad::Image(spec.file))
    }

    /// The image `sync` asked for loaded with this size; `screen` is the
    /// game's resolution. Any image with pixels is accepted and tiled, even
    /// one smaller than the screen; an empty one leaves the layer drawing
    /// nothing.
    pub fn image_ready(
        &mut self,
        size: (u32, u32),
        _screen: (u32, u32),
    ) -> Result<(), FogImageError> {
        if size.0 == 0 || size.1 == 0 {
            return Err(FogImageError::Empty);
        }
        self.size = size;
        self.has_image = true;
        Ok(())
    }

    /// One tick: scroll by variables 62 and 63 and the camera link.
    /// `camera` is the camera's top-left corner in pixels (the link scales it
    /// as quarter pixels, so link 1 scrolls the fog 1:1 with the map).
    pub fn step(&mut self, variables: &VariableStore, camera: (i32, i32)) {
        if self.loaded == FOG_NONE || !self.has_image {
            return;
        }
        let speed = (
            variables.system_var(SYSTEM_FOG_SPEED_X),
            variables.system_var(SYSTEM_FOG_SPEED_Y),
        );
        let camera_units = (
            camera.0.saturating_mul(CAMERA_UNITS_PER_PIXEL),
            camera.1.saturating_mul(CAMERA_UNITS_PER_PIXEL),
        );
        let width = scaled(self.size.0);
        let height = scaled(self.size.1);
        self.acc.0 = self
            .acc
            .0
            .wrapping_add(width)
            .wrapping_add(speed.0.wrapping_div(SPEED_DIVISOR));
        self.acc.1 = self
            .acc
            .1
            .wrapping_add(height)
            .wrapping_add(speed.1.wrapping_div(SPEED_DIVISOR));
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "the `0` arm handles a zero divisor, and `wrapping_div` wraps `i32::MIN / -1`"
        )]
        let link = |camera: i32| match self.link {
            0 => 0,
            link => camera.wrapping_mul(-2).wrapping_div(link),
        };
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "a zero `span` returns early, and `wrapping_rem` wraps `i32::MIN % -1`"
        )]
        let wrap = |sum: i32, span: i32| {
            if span == 0 {
                return 0;
            }
            sum.wrapping_add(span).wrapping_rem(span)
        };
        let out_x = wrap(self.acc.0.wrapping_add(link(camera_units.0)), width);
        let out_y = wrap(self.acc.1.wrapping_add(link(camera_units.1)), height);
        self.out = (out_x, out_y);
        self.acc = (
            Self::fold_accumulator(self.acc.0, link(camera_units.0), width),
            Self::fold_accumulator(self.acc.1, link(camera_units.1), height),
        );
    }

    /// Folds an accumulator back by whole image spans once its sum with the
    /// camera term and one span passes `span`, so it stays bounded over a
    /// long session. The output (the sum modulo `span`) does not change.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "a zero `span` returns early, and `wrapping_rem` wraps `i32::MIN % -1`"
    )]
    fn fold_accumulator(acc: i32, camera_term: i32, span: i32) -> i32 {
        if span == 0 {
            return acc;
        }
        let total = acc.wrapping_add(camera_term).wrapping_add(span);
        if total > span {
            acc.wrapping_add(total.wrapping_rem(span).wrapping_sub(total))
        } else {
            acc
        }
    }

    /// Whether there is an image to draw.
    pub fn is_drawn(&self) -> bool {
        self.has_image
    }

    /// The pixel shift the image is tiled with.
    pub fn shift(&self) -> (i32, i32) {
        (self.out.0 >> 3, self.out.1 >> 3)
    }

    /// The scroll accumulators in 1/8 pixel (for tests and tools).
    pub fn accumulators(&self) -> (i32, i32) {
        self.acc
    }

    /// The scroll output in 1/8 pixel.
    pub fn output(&self) -> (i32, i32) {
        self.out
    }
}

crate::savestate::codec::persist_struct!(FogLayer {
    loaded,
    link,
    size,
    has_image,
    acc,
    out
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{db_type, field, row};
    use pretty_assertions::assert_eq;
    use wolf_parsers::{DbValueIndex, WolfDatabase};

    /// A system database whose type 13 is a fog list with `fields` columns.
    fn databases(rows: &[(&str, i32, i32, i32)], with_link: bool) -> Databases {
        let mut fields = vec![
            field("File", 0, DbValueIndex::String(0)),
            field("Speed X", 0, DbValueIndex::Int(0)),
            field("Speed Y", 0, DbValueIndex::Int(1)),
        ];
        if with_link {
            fields.push(field("Link", 0, DbValueIndex::Int(2)));
        }
        let data = rows
            .iter()
            .map(|&(file, x, y, link)| {
                let ints = if with_link {
                    vec![x, y, link]
                } else {
                    vec![x, y]
                };
                row(ints, &[file])
            })
            .collect();
        let mut types: Vec<_> = (0..=PANORAMA_IMAGE_TYPE)
            .map(|n| db_type(&format!("Type {n}"), Vec::new(), Vec::new()))
            .collect();
        types[PANORAMA_IMAGE_TYPE] = db_type("Fog", fields, data);
        Databases {
            system: Some(
                WolfDatabase {
                    is_utf8: true,
                    types,
                }
                .into(),
            ),
            ..Databases::default()
        }
    }

    fn vars(number: i32) -> VariableStore {
        let mut variables = VariableStore::new();
        variables.system.insert(SYSTEM_FOG_NUMBER, number);
        variables
    }

    /// A layer with a `w` x `h` image loaded for row 0 of a list, `speed`
    /// in the variables and the link `link`.
    fn running(size: (u32, u32), speed: (i32, i32), link: i32) -> (FogLayer, VariableStore) {
        let dbs = databases(&[("Fog/a.png", speed.0, speed.1, link)], true);
        let mut variables = vars(0);
        let mut layer = FogLayer::new();
        assert!(layer.sync(&mut variables, &dbs).is_some());
        layer.image_ready(size, (1, 1)).unwrap();
        (layer, variables)
    }

    #[test]
    fn a_fresh_game_reads_the_assumed_defaults() {
        let variables = VariableStore::new();
        assert_eq!(variables.system_var(SYSTEM_FOG_NUMBER), FOG_NONE);
        assert_eq!(variables.system_var(SYSTEM_FOG_BLEND), 0);
        assert_eq!(variables.system_var(SYSTEM_FOG_OPACITY), 255);
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_X), 0);
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_Y), 0);
    }

    #[test]
    fn the_alpha_is_the_smaller_of_the_opacity_and_255_minus_d() {
        assert_eq!(fog_alpha(100, 0), 100);
        assert_eq!(fog_alpha(255, 0), 255);
        assert_eq!(fog_alpha(1000, 0), 255);
        assert_eq!(fog_alpha(200, 100), 155);
        assert_eq!(fog_alpha(100, 100), 100);
        assert_eq!(fog_alpha(100, 200), 55);
    }

    #[test]
    fn the_alpha_is_floored_at_zero() {
        assert_eq!(fog_alpha(-5, 0), 0);
        assert_eq!(fog_alpha(100, 300), 0);
        assert_eq!(fog_alpha(i32::MIN, i32::MAX), 0);
        assert_eq!(fog_alpha(i32::MAX, i32::MIN), 255);
    }

    #[test]
    fn the_blend_mode_follows_variable_64() {
        assert_eq!(FogBlend::from_variable(-4), FogBlend::Normal);
        assert_eq!(FogBlend::from_variable(0), FogBlend::Normal);
        assert_eq!(FogBlend::from_variable(1), FogBlend::Add);
        assert_eq!(FogBlend::from_variable(2), FogBlend::Subtract);
        assert_eq!(FogBlend::from_variable(3), FogBlend::Multiply);
        assert_eq!(FogBlend::from_variable(99), FogBlend::Multiply);
    }

    #[test]
    fn a_row_gives_file_speeds_and_link() {
        let dbs = databases(&[("Fog/a.png", 20, -30, 1)], true);
        assert_eq!(
            fog_row(&dbs, 0),
            Some(FogSpec {
                file: "Fog/a.png".to_owned(),
                speed_x: 20,
                speed_y: -30,
                link: Some(1),
            })
        );
        assert_eq!(fog_row(&dbs, 1), None);
        assert_eq!(fog_row(&dbs, -1), None);
    }

    #[test]
    fn a_type_of_three_fields_has_no_link() {
        let dbs = databases(&[("Fog/a.png", 20, -30, 7)], false);
        assert_eq!(fog_row(&dbs, 0).map(|spec| spec.link), Some(None));
    }

    #[test]
    fn a_row_with_no_file_is_no_fog() {
        let dbs = databases(&[("", 1, 1, 1)], true);
        assert_eq!(fog_row(&dbs, 0), None);
    }

    #[test]
    fn a_fresh_layer_loads_nothing_for_the_default_number() {
        let mut variables = VariableStore::new();
        let mut layer = FogLayer::new();
        assert_eq!(layer.sync(&mut variables, &databases(&[], true)), None);
        assert!(!layer.is_drawn());
    }

    #[test]
    fn changing_variable_61_reloads_and_rewrites_the_speeds() {
        let dbs = databases(&[("Fog/a.png", 20, -30, 1), ("Fog/b.png", 5, 6, 2)], true);
        let mut variables = vars(1);
        variables.system.insert(SYSTEM_FOG_SPEED_X, 999);
        let mut layer = FogLayer::new();
        assert_eq!(
            layer.sync(&mut variables, &dbs),
            Some(FogLoad::Image("Fog/b.png".to_owned()))
        );
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_X), 5);
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_Y), 6);
        // The same number again loads nothing and leaves the variables.
        variables.system.insert(SYSTEM_FOG_SPEED_X, 77);
        assert_eq!(layer.sync(&mut variables, &dbs), None);
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_X), 77);
        // Another number loads again.
        variables.system.insert(SYSTEM_FOG_NUMBER, 0);
        assert!(layer.sync(&mut variables, &dbs).is_some());
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_X), 20);
        assert_eq!(variables.system_var(SYSTEM_FOG_SPEED_Y), -30);
    }

    #[test]
    fn a_reload_restarts_the_scroll() {
        let (mut layer, mut variables) = running((64, 48), (20, -30), 0);
        layer.step(&variables, (0, 0));
        assert_ne!(layer.accumulators(), (0, 0));
        variables.system.insert(SYSTEM_FOG_NUMBER, -1);
        assert_eq!(
            layer.sync(&mut variables, &databases(&[], true)),
            Some(FogLoad::Clear)
        );
        assert_eq!(layer.accumulators(), (0, 0));
        assert!(!layer.is_drawn());
    }

    #[test]
    fn a_row_with_no_file_clears_the_fog_without_a_missing_row() {
        // A game switches to a blank row to clear the fog.
        let mut variables = vars(0);
        let mut layer = FogLayer::new();
        let dbs = databases(&[("", 1, 1, 1), ("Fog/a.png", 1, 1, 1)], true);
        assert_eq!(layer.sync(&mut variables, &dbs), Some(FogLoad::Clear));
        assert!(!layer.is_drawn());
        // A row past the list stays a missing one.
        variables.system.insert(SYSTEM_FOG_NUMBER, 2);
        assert_eq!(
            layer.sync(&mut variables, &dbs),
            Some(FogLoad::RowMissing(2))
        );
    }

    #[test]
    fn minus_one_draws_nothing() {
        let (mut layer, mut variables) = running((64, 48), (20, -30), 0);
        variables.system.insert(SYSTEM_FOG_NUMBER, FOG_NONE);
        layer.sync(&mut variables, &databases(&[], true));
        layer.step(&variables, (0, 0));
        assert!(!layer.is_drawn());
        assert_eq!(layer.accumulators(), (0, 0));
    }

    #[test]
    fn the_string_form_loads_nothing() {
        let mut variables = vars(FOG_FROM_STRING);
        let mut layer = FogLayer::new();
        assert_eq!(
            layer.sync(&mut variables, &databases(&[("Fog/a.png", 1, 1, 1)], true)),
            Some(FogLoad::Clear)
        );
        assert!(!layer.is_drawn());
    }

    #[test]
    fn a_number_past_the_list_clears_the_fog() {
        let mut variables = vars(9);
        let mut layer = FogLayer::new();
        assert_eq!(
            layer.sync(&mut variables, &databases(&[("Fog/a.png", 1, 1, 1)], true)),
            Some(FogLoad::RowMissing(9))
        );
        assert!(!layer.is_drawn());
    }

    #[test]
    fn an_image_smaller_than_the_screen_is_still_drawn() {
        let dbs = databases(&[("Fog/a.png", 0, 0, 0)], true);
        let mut variables = vars(0);
        let mut layer = FogLayer::new();
        layer.sync(&mut variables, &dbs);
        assert_eq!(layer.image_ready((800, 600), (1280, 720)), Ok(()));
        assert!(layer.is_drawn());
    }

    #[test]
    fn an_empty_image_is_refused() {
        let dbs = databases(&[("Fog/a.png", 0, 0, 0)], true);
        let mut variables = vars(0);
        let mut layer = FogLayer::new();
        layer.sync(&mut variables, &dbs);
        assert_eq!(
            layer.image_ready((0, 480), (640, 480)),
            Err(FogImageError::Empty)
        );
        assert_eq!(
            layer.image_ready((640, 0), (640, 480)),
            Err(FogImageError::Empty)
        );
        assert!(!layer.is_drawn());
        assert_eq!(layer.image_ready((640, 480), (640, 480)), Ok(()));
        assert!(layer.is_drawn());
    }

    #[test]
    fn a_failed_load_draws_nothing_and_does_not_scroll() {
        let dbs = databases(&[("Fog/a.png", 20, 20, 0)], true);
        let mut variables = vars(0);
        let mut layer = FogLayer::new();
        layer.sync(&mut variables, &dbs);
        layer.step(&variables, (0, 0));
        assert!(!layer.is_drawn());
        assert_eq!(layer.accumulators(), (0, 0));
    }

    #[test]
    fn each_tick_adds_the_image_size_and_the_speed_in_eighths() {
        // W = 64, H = 48: W*8 = 512, H*8 = 384.
        let (mut layer, variables) = running((64, 48), (20, -30), 0);
        layer.step(&variables, (0, 0));
        // out = (acc + W*8) mod W*8, C remainder.
        assert_eq!(layer.output(), (20, 354));
        // The accumulator folds back by whole spans: 532 + 512 - 1024.
        assert_eq!(layer.accumulators(), (-492, -30));
        layer.step(&variables, (0, 0));
        assert_eq!(layer.output(), (40, 324));
    }

    #[test]
    fn the_accumulator_stays_bounded_over_a_long_session() {
        let (mut layer, variables) = running((64, 48), (20, -30), 2);
        for tick in 1..=50_000 {
            layer.step(&variables, (tick % 300, tick % 200));
            let (x, y) = layer.accumulators();
            assert!(
                x.abs() <= 2 * 512 + 2000 && y.abs() <= 2 * 384 + 2000,
                "tick {tick}"
            );
        }
    }

    #[test]
    fn the_output_wraps_at_the_image_size() {
        let (mut layer, variables) = running((64, 48), (20, -30), 0);
        // Every tick the accumulator gains 512 + 20: the output gains 20.
        for tick in 1..=40 {
            layer.step(&variables, (0, 0));
            assert_eq!(layer.output().0, (20 * tick) % 512, "x at tick {tick}");
        }
    }

    #[test]
    fn a_negative_speed_leaves_a_negative_remainder() {
        // acc.y gains 384 - 30 = 354; out.y = (354 + 384) % 384 = 354.
        // After 2 ticks acc.y = 708, out.y = 1092 % 384 = 324.
        let (mut layer, variables) = running((64, 48), (0, -30), 0);
        layer.step(&variables, (0, 0));
        layer.step(&variables, (0, 0));
        assert_eq!(layer.output().1, 324);
        // A speed of -400 makes a tick's gain negative (384 - 400 = -16):
        // out = (-16 + 384) % 384 = 368, then (-32 + 384) = 352.
        let (mut layer, variables) = running((64, 48), (0, -400), 0);
        layer.step(&variables, (0, 0));
        assert_eq!(layer.output().1, 368);
        layer.step(&variables, (0, 0));
        assert_eq!(layer.output().1, 352);
    }

    #[test]
    fn the_remainder_keeps_the_sign_of_a_negative_sum() {
        // A speed of -2000 per tick on a 512-unit-wide image: the first
        // tick's acc = 512 - 2000 = -1488, out = (-1488 + 512) % 512
        // = -976 % 512 = -464 in C, which stays negative.
        let (mut layer, variables) = running((64, 48), (-2000, 0), 0);
        layer.step(&variables, (0, 0));
        assert_eq!(layer.accumulators().0, -1488);
        assert_eq!(layer.output().0, -464);
        assert_eq!(layer.shift().0, -58);
    }

    #[test]
    fn the_speed_variables_are_read_every_tick() {
        let (mut layer, mut variables) = running((64, 48), (20, 0), 0);
        layer.step(&variables, (0, 0));
        variables.system.insert(SYSTEM_FOG_SPEED_X, -20);
        layer.step(&variables, (0, 0));
        // Tick 1 folds 532 back to -492; tick 2 adds 512 - 20.
        assert_eq!(layer.accumulators().0, 0);
        assert_eq!(layer.output().0, 0);
    }

    #[test]
    fn a_link_of_zero_ignores_the_camera() {
        let (mut layer, variables) = running((64, 48), (0, 0), 0);
        layer.step(&variables, (40, 25));
        assert_eq!(layer.output(), (0, 0));
    }

    #[test]
    fn the_camera_term_is_minus_two_quarter_pixel_cameras_over_the_link() {
        // Camera 10 px = 40 quarter pixels. Link 2: 40 * -2 / 2 = -40
        // (1/8 pixel units), so the fog moves 5 px for a 10 px camera.
        // out.x = (512 + -40) % 512 = 472.
        let (mut layer, variables) = running((64, 48), (0, 0), 2);
        layer.step(&variables, (10, 0));
        assert_eq!(layer.output().0, 472);
        // Link 4: 40 * -2 / 4 = -20; out = 492.
        let (mut layer, variables) = running((64, 48), (0, 0), 4);
        layer.step(&variables, (10, 0));
        assert_eq!(layer.output().0, 492);
    }

    #[test]
    fn a_link_of_one_moves_the_fog_with_the_map() {
        // Camera 10 px, link 1: -80 units = exactly -10 px (1:1 with the map).
        let (mut layer, variables) = running((64, 48), (0, 0), 1);
        layer.step(&variables, (10, 0));
        assert_eq!(layer.shift().0, 64 - 10);
        // Link 2 moves half as far: -5 px.
        let (mut layer, variables) = running((64, 48), (0, 0), 2);
        layer.step(&variables, (10, 0));
        assert_eq!(layer.shift().0, 64 - 5);
    }

    #[test]
    fn the_camera_term_divides_like_c() {
        // Camera 1 px = 4 units, link 3: 4 * -2 / 3 = -8 / 3 = -2 (towards 0).
        let (mut layer, variables) = running((64, 48), (0, 0), 3);
        layer.step(&variables, (1, 0));
        assert_eq!(layer.output().0, 512 - 2);
        // A negative link flips the sign: 4 * -2 / -3 = 2.
        let (mut layer, variables) = running((64, 48), (0, 0), -3);
        layer.step(&variables, (1, 0));
        assert_eq!(layer.output().0, 2);
    }

    #[test]
    fn the_camera_term_is_not_accumulated() {
        let (mut layer, variables) = running((64, 48), (0, 0), 2);
        layer.step(&variables, (10, 0));
        layer.step(&variables, (0, 0));
        assert_eq!(layer.output().0, 0);
    }

    #[test]
    fn the_shift_is_the_output_in_whole_pixels() {
        let (mut layer, variables) = running((64, 48), (20, -30), 0);
        layer.step(&variables, (0, 0));
        // out = (20, 354): 2 and 44 pixels.
        assert_eq!(layer.shift(), (2, 44));
    }

    #[test]
    fn extreme_values_do_not_panic() {
        let (mut layer, mut variables) = running((64, 48), (i32::MAX, i32::MIN), -1);
        for camera in [(i32::MAX, i32::MIN), (i32::MIN, i32::MAX), (0, 0)] {
            layer.step(&variables, camera);
        }
        variables.system.insert(SYSTEM_FOG_SPEED_X, i32::MIN);
        layer.step(&variables, (i32::MIN, i32::MIN));
        let _ = layer.shift();
    }
}
