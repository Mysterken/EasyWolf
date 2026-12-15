//! Characters and map events drawn between the ground and overhead passes,
//! in depth (Y) order.

use std::collections::{BTreeMap, HashMap};

use wolf_core::actor::EventActor;
use wolf_core::contact;
use wolf_core::picture::BlendMode;
use wolf_core::{CharacterEffects, Follower, NO_SHADOW, Player, event_sheet_column};
use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};

use crate::camera::{Camera2D, ceil_to_i32, floor_to_i32};
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::sprite::{
    SheetFacing, SheetLayout, anchor_offset, draw_sheet_frame_at, sheet_frame_blits,
    sheet_frame_rect, sheet_layers,
};
use crate::texture::{Rect, Texture};
use crate::tilemap::tile_source_rect;
use crate::zoom::{Rect4, ZoomedDraw};

/// What an entity looks like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntityGraphic<'a> {
    /// One frame of a character sheet, bottom-center anchored to the tile.
    Sheet {
        /// The character sheet image.
        texture: &'a Texture,
        /// Animation column `0..3`.
        column: usize,
        /// The sheet row and half to draw.
        facing: SheetFacing,
    },
    /// A chip of the map's base tileset image, covering the tile.
    Tile(u32),
}

/// The extra character sheets of a character (command 290 type 51), by layer slot: the layer
/// map of its [`EventActor::overlay_layers`] and the textures the sheets are looked up in.
///
/// Each layer is drawn with the character's own frame (facing, pattern, opacity, tone, position
/// and lift): the layers of a negative slot behind the base sheet, in ascending slot order, and
/// those of a positive slot over it, in ascending order. A layer whose sheet is not in `textures`
/// draws nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetOverlays<'a> {
    /// The sheet name of each layer slot.
    pub layers: &'a BTreeMap<i32, String>,
    /// The loaded sheets, by name.
    pub textures: &'a HashMap<String, Texture>,
}

impl<'a> SheetOverlays<'a> {
    /// The overlays `layers` name, found in `textures`: `None` with no layer.
    pub fn new(
        layers: &'a BTreeMap<i32, String>,
        textures: &'a HashMap<String, Texture>,
    ) -> Option<Self> {
        (!layers.is_empty()).then_some(Self { layers, textures })
    }

    /// The loaded sheets of the layers, as `(slot, sheet)` in ascending slot order.
    pub fn sheets(&self) -> impl Iterator<Item = (i32, &'a Texture)> + use<'a> {
        let Self { layers, textures } = *self;
        layers
            .iter()
            .filter_map(move |(&slot, name)| Some((slot, textures.get(name)?)))
    }
}

/// A character's shadow, drawn under it on the ground: the cell of `texture` at the
/// character's own pattern and facing, cut into the grid `Game.dat` gives every shadow
/// sheet (`RenderEntity::shadow_cell`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow<'a> {
    /// The shadow sheet, a `SysDataBase` type 9 "Shadow Sprites" row.
    pub texture: &'a Texture,
    /// Pixels off the ground (route command 58), which shrink it.
    pub height: i32,
}

/// The shadow sheet of shadow number `number`: that row of `shadows`, the system
/// database's shadow graphics. [`NO_SHADOW`] draws none, whatever the table holds there,
/// as do a missing row and a row with no image.
pub fn shadow_texture(shadows: &[Option<Texture>], number: u8) -> Option<&Texture> {
    if number == NO_SHADOW {
        return None;
    }
    shadows.get(usize::from(number))?.as_ref()
}

/// A player or map event to draw in the entity pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderEntity<'a> {
    /// World pixel position of the top-left corner of the entity's tile
    /// (an event's, less its half-tile shift).
    pub world_x: f32,
    /// World pixel y of the top-left corner of the entity's tile, like [`Self::world_x`].
    pub world_y: f32,
    /// What the entity looks like.
    pub graphic: EntityGraphic<'a>,
    /// `0` invisible to `255` opaque.
    pub opacity: u8,
    /// Tone offsets the graphic is drawn with: red, green, blue, `0`
    /// unchanged (the character flash, command 290).
    pub tint: [i32; 3],
    /// Pixels the graphic is drawn above `world_y`: a jump's arc and the
    /// height off the ground ([`EventActor::lift`]). The depth
    /// order and the shadow stay on the ground.
    pub lift: f32,
    /// The shadow drawn under a sheet graphic, if it casts one.
    pub shadow: Option<Shadow<'a>>,
    /// Character sheets hold the diagonal facings in 6 columns
    /// (`sheet_columns`): Game.dat's settings byte 1 is 8.
    pub diagonal_sprites: bool,
    /// Patterns per facing of the character sheets, `3` or `5`: Game.dat's
    /// settings byte 7 (`sheet_frame_rect`).
    pub pattern_count: u32,
    /// How the sheet is cut, from its file name ([`SheetLayout::from_path`]).
    pub layout: SheetLayout,
    /// The character stands: no step under way and not in the walking pose.
    /// A `T` or `TX` sheet ([`SheetLayout`]) has frames of its own for it.
    pub idle: bool,
    /// The walk cycle runs while the character steps ([`Player::walk_animation`]); off, a stepping
    /// character stands on the column it was left on ([`Self::with_rest_pattern`]).
    pub walk_animation: bool,
    /// The entity stands on a square (□) tile ([`wolf_parsers::tileset::passability::SQUARE`]):
    /// a sheet graphic with no [`Self::lift`] draws its feet, half a tile
    /// up, at half opacity. Set by the host from the map.
    pub bush: bool,
    /// The event's page has the "Above Characters" option
    /// ([`page_options::ABOVE_CHARACTERS`]): on its row it is drawn after
    /// every other character, the hero and the followers included. Game.exe
    /// buckets the characters by row and fills each bucket with the
    /// ordinary events first, then the followers, the hero and, in a last
    /// loop, the events with the option.
    pub above_characters: bool,
    /// The character has the "Pass Through" option
    /// ([`page_options::PASS_THROUGH`]) without "Above Characters": it is in
    /// the first of the three global depth sub-buckets, drawn under every
    /// other character whatever its row ([`Self::sub_bucket`]).
    pub pass_through: bool,
    /// Clipped by the screen mask while it is active (command 290 target 3 types 7 / 8,
    /// [`EventActor::mask_enabled`]).
    pub masked: bool,
    /// The extra sheets drawn behind and over the base sheet ([`SheetOverlays`]).
    pub overlays: Option<SheetOverlays<'a>>,
    /// How the graphic is combined with what is under it: the event page's render mode, also
    /// under a map zoom. The shadow always draws normally.
    pub blend: BlendMode,
}

impl<'a> RenderEntity<'a> {
    /// The player's current frame at its interpolated position.
    pub fn player(player: &Player, texture: &'a Texture, tile_size: u32) -> Self {
        let (world_x, world_y) = player.render_position(tile_size as f32);
        Self {
            world_x,
            world_y,
            graphic: EntityGraphic::Sheet {
                texture,
                column: player.animation_column(),
                facing: player.facing.into(),
            },
            opacity: u8::MAX,
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            pattern_count: 3,
            layout: SheetLayout::Normal,
            idle: player.is_idle(),
            walk_animation: player.walk_animation,
            bush: false,
            masked: false,
            blend: BlendMode::Normal,
            above_characters: false,
            pass_through: false,
            overlays: None,
        }
    }

    /// A character that draws nothing but holds a place in the depth order: the anchor of the
    /// pictures attached to a character with no graphic shown (command 290 type 52,
    /// [`crate::AttachedPictures`]), at its world position, `lift` pixels up.
    pub fn anchor_only(world_x: f32, world_y: f32, lift: f32) -> Self {
        Self {
            world_x,
            world_y,
            graphic: EntityGraphic::Tile(0),
            opacity: 0,
            tint: [0; 3],
            lift,
            shadow: None,
            diagonal_sprites: false,
            pattern_count: 3,
            layout: SheetLayout::Normal,
            idle: true,
            walk_animation: false,
            bush: false,
            masked: false,
            blend: BlendMode::Normal,
            above_characters: false,
            pass_through: false,
            overlays: None,
        }
    }

    /// A party follower's current frame at its interpolated position.
    pub fn follower(follower: &Follower, texture: &'a Texture, tile_size: u32) -> Self {
        let (world_x, world_y) = follower.render_position(tile_size as f32);
        Self {
            world_x,
            world_y,
            graphic: EntityGraphic::Sheet {
                texture,
                column: follower.animation_column(),
                facing: follower.facing.into(),
            },
            opacity: u8::MAX,
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            pattern_count: 3,
            layout: SheetLayout::Normal,
            idle: !follower.is_moving,
            walk_animation: true,
            bush: false,
            masked: false,
            blend: BlendMode::Normal,
            above_characters: false,
            pass_through: false,
            overlays: None,
        }
    }

    /// This entity with the "Pass Through" option as given
    /// ([`Self::pass_through`]).
    #[must_use]
    pub fn with_pass_through(self, pass_through: bool) -> Self {
        Self {
            pass_through,
            ..self
        }
    }

    /// This entity with the "Above Characters" option as given
    /// ([`Self::above_characters`]).
    #[must_use]
    pub fn with_above_characters(self, above_characters: bool) -> Self {
        Self {
            above_characters,
            ..self
        }
    }

    /// The global depth sub-bucket: `2` with "Above Characters" (which wins
    /// over "Pass Through"), `0` with only "Pass Through", else `1`. Game.exe
    /// draws every row of one sub-bucket before any row of the next.
    pub fn sub_bucket(&self) -> u8 {
        if self.above_characters {
            2
        } else if self.pass_through {
            0
        } else {
            1
        }
    }

    /// This entity with its sheet cut as the game's settings say
    /// ([`Self::diagonal_sprites`]).
    #[must_use]
    pub fn with_diagonal_sprites(self, diagonal_sprites: bool) -> Self {
        Self {
            diagonal_sprites,
            ..self
        }
    }

    /// This entity with its sheet cut into `pattern_count` patterns per
    /// facing (`3` or `5`, [`Self::pattern_count`]).
    #[must_use]
    pub fn with_pattern_count(self, pattern_count: u32) -> Self {
        Self {
            pattern_count,
            ..self
        }
    }

    /// This entity drawing sheet column `pattern` while it stands (no step under way and not in
    /// the walking pose): the column an event's route commands 50 to 52 left it on
    /// ([`EventActor::pattern`]). [`RenderEntity::player`] stands on the neutral column; the hero's
    /// route commands change it, as a page's `frame` and the same commands change an event's
    /// ([`EventActor::sheet_column`]). A walking entity keeps its walk cycle (unless its
    /// [`Self::walk_animation`] is off, when the column stays), and one with no sheet graphic is
    /// left as it is.
    #[must_use]
    pub fn with_rest_pattern(self, pattern: u8) -> Self {
        match self.graphic {
            EntityGraphic::Sheet {
                texture, facing, ..
            } if self.idle || !self.walk_animation => Self {
                graphic: EntityGraphic::Sheet {
                    texture,
                    column: usize::from(pattern),
                    facing,
                },
                ..self
            },
            _ => self,
        }
    }

    /// This entity with its sheet laid out as `layout` says
    /// ([`Self::layout`]).
    #[must_use]
    pub fn with_layout(self, layout: SheetLayout) -> Self {
        Self { layout, ..self }
    }

    /// This entity with the extra sheets `overlays` ([`Self::overlays`]).
    #[must_use]
    pub fn with_overlays(self, overlays: Option<SheetOverlays<'a>>) -> Self {
        Self { overlays, ..self }
    }

    /// This entity clipped by the screen mask or not ([`Self::masked`]).
    #[must_use]
    pub fn with_masked(self, masked: bool) -> Self {
        Self { masked, ..self }
    }

    /// This entity standing on a square tile or not ([`Self::bush`]).
    #[must_use]
    pub fn with_bush(self, bush: bool) -> Self {
        Self { bush, ..self }
    }

    /// This entity drawn at `opacity` (255 is opaque, 0 invisible).
    #[must_use]
    pub fn with_opacity(self, opacity: u8) -> Self {
        Self { opacity, ..self }
    }

    /// This entity lifted `lift` pixels (see [`Self::lift`]) and casting
    /// `shadow`.
    #[must_use]
    pub fn with_lift_and_shadow(self, lift: i32, shadow: Option<Shadow<'a>>) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let lift = lift as f32;
        Self {
            lift,
            shadow,
            ..self
        }
    }

    /// This entity with a character's flash, shake and opacity offset (command 290): moved by the shake's offset, which Game.exe adds to every
    /// screen position it takes of the character, tinted by the flash and faded by the opacity offset.
    #[must_use]
    pub fn with_effects(self, effects: &CharacterEffects) -> Self {
        let (dx, dy) = effects.offset();
        #[allow(clippy::cast_precision_loss)]
        let (dx, dy) = (dx as f32, dy as f32);
        Self {
            world_x: self.world_x + dx,
            world_y: self.world_y + dy,
            tint: effects.flash_tint().unwrap_or([0; 3]),
            // The opacity offset of command 290 type 4 is added to the opacity, which
            // Game.exe keeps in `0..=255` at the draw.
            opacity: u8::try_from(
                i32::from(self.opacity)
                    .saturating_add(effects.opacity_offset())
                    .clamp(0, i32::from(u8::MAX)),
            )
            .unwrap_or(u8::MAX),
            ..self
        }
    }

    /// `event` drawn as `page`, with its character sheet
    /// looked up by name in `textures`. With `actor`, its live sheet
    /// ([`EventActor::sprite_name`]), position, facing, column
    /// ([`EventActor::sheet_column`]), opacity and effects
    /// ([`Self::with_effects`]); without, the page's
    /// sheet, the map position less the page's half-tile shift
    /// ([`contact::placed`]), the page's direction, [`event_sheet_column`]
    /// and the page's opacity.
    ///
    /// A live sheet draws that sheet (and nothing when it is not in
    /// `textures`). Otherwise a page with a base tile `graphic_tile_id`
    /// (not negative) draws that tile, whatever its sheet name says (the
    /// editor writes the tileset image there too); else a page with a sheet
    /// name draws that sheet. Pages with neither show nothing: `None`.
    ///
    /// A sheet casts the shadow of the actor's shadow number ([`EventActor::shadow`],
    /// which the event commands change while the page stays; without an actor, the
    /// page's), a row of `shadows` ([`NO_SHADOW`], a missing row or image: none), lifted
    /// with the actor's [`EventActor::lift`] and its height.
    pub fn from_event_page(
        event: &WolfMapEvent,
        page: &WolfEventPage,
        actor: Option<&EventActor>,
        textures: &'a HashMap<String, Texture>,
        shadows: &'a [Option<Texture>],
        tile_size: u32,
    ) -> Option<Self> {
        Self::from_event(event, Some(page), actor, textures, shadows, tile_size)
    }

    /// [`Self::from_event_page`] for an event that may have no page shown.
    ///
    /// Without a page only the actor's live sheet ([`EventActor::sprite_name`])
    /// can give a graphic, so the result is `None` for a missing actor, an
    /// erased one, or one without a sheet in `textures`. Such an entity draws
    /// with the normal blend mode.
    pub fn from_event(
        event: &WolfMapEvent,
        page: Option<&WolfEventPage>,
        actor: Option<&EventActor>,
        textures: &'a HashMap<String, Texture>,
        shadows: &'a [Option<Texture>],
        tile_size: u32,
    ) -> Option<Self> {
        if page.is_none() && actor.is_none_or(EventActor::is_erased) {
            return None;
        }
        let (name, graphic) = Self::graphic_of(page, actor, textures)?;
        let tile = tile_size as f32;
        let (world_x, world_y) = actor.map_or_else(
            || {
                // Without an actor, the page's own half-tile shift.
                let at = contact::placed(0, 0, page);
                let unit = tile / contact::UNITS_PER_TILE as f32;
                (
                    event.x as f32 * tile + at.x as f32 * unit,
                    event.y as f32 * tile + at.y as f32 * unit,
                )
            },
            |actor| actor.render_position(tile),
        );
        let shadow_number = actor.map_or_else(
            || page.map_or(NO_SHADOW, |page| page.shadow_graphic),
            |actor| actor.shadow,
        );
        let shadow = matches!(graphic, EntityGraphic::Sheet { .. })
            .then(|| shadow_texture(shadows, shadow_number))
            .flatten()
            .map(|texture| Shadow {
                texture,
                height: actor.map_or(0, |actor| actor.height),
            });
        let tile_px = i32::try_from(tile_size).unwrap_or(i32::MAX);
        let lift = actor.map_or(0, |actor| actor.lift(tile_px));
        let entity = Self {
            world_x,
            world_y,
            graphic,
            opacity: actor.map_or_else(
                || page.map_or(u8::MAX, |page| page.opacity),
                |actor| actor.opacity,
            ),
            tint: [0; 3],
            lift: 0.0,
            shadow: None,
            diagonal_sprites: false,
            pattern_count: 3,
            layout: SheetLayout::from_path(name),
            idle: actor.is_none_or(|actor| actor.body.is_idle()),
            walk_animation: true,
            bush: false,
            masked: actor.is_some_and(|actor| actor.mask_enabled),
            blend: page
                .and_then(|page| BlendMode::from_code(i32::from(page.render_mode)))
                .unwrap_or_default(),
            above_characters: actor.map_or_else(
                || page.is_some_and(|page| page.has_option(page_options::ABOVE_CHARACTERS)),
                |actor| actor.has_option(page_options::ABOVE_CHARACTERS),
            ),
            pass_through: actor.map_or_else(
                || page.is_some_and(|page| page.has_option(page_options::PASS_THROUGH)),
                |actor| actor.has_option(page_options::PASS_THROUGH),
            ),
            overlays: None,
        }
        .with_lift_and_shadow(lift, shadow);
        Some(actor.map_or(entity, |actor| entity.with_effects(&actor.effects)))
    }

    /// The sheet name and graphic of an event drawn as `page` by `actor`:
    /// a live sheet (route command 44) wins; else a page tile id wins over
    /// the sheet name the editor also writes beside it.
    fn graphic_of<'e>(
        page: Option<&'e WolfEventPage>,
        actor: Option<&'e EventActor>,
        textures: &'a HashMap<String, Texture>,
    ) -> Option<(&'e str, EntityGraphic<'a>)> {
        let column = || {
            actor.map_or_else(
                || page.map_or(0, event_sheet_column),
                EventActor::sheet_column,
            )
        };
        let facing = || {
            actor.map_or_else(
                || SheetFacing::from_numpad(page.map_or(0, |page| page.direction)),
                |actor| actor.body.facing.into(),
            )
        };
        let sheet = |name: &'e str| {
            Some((
                name,
                EntityGraphic::Sheet {
                    texture: textures.get(name)?,
                    column: column(),
                    facing: facing(),
                },
            ))
        };
        match actor.and_then(|actor| actor.sprite.as_deref()) {
            Some("") => None,
            Some(sprite) => sheet(sprite),
            None => {
                let page = page?;
                if page.graphic_tile_id >= 0 {
                    let tile = u32::try_from(page.graphic_tile_id).ok()?;
                    Some(("", EntityGraphic::Tile(tile)))
                } else if page.graphic_name.as_str().is_empty() {
                    None
                } else {
                    sheet(page.graphic_name.as_str())
                }
            }
        }
    }

    /// The map tile the entity stands on: the one holding the middle of its
    /// own tile square, so it changes halfway through a step. Provisional:
    /// Game.exe's rule for the tile under a character mid-step is not
    /// confirmed.
    #[allow(clippy::cast_possible_truncation)]
    pub fn tile(&self, tile_size: u32) -> (i32, i32) {
        let tile = tile_size.max(1) as f32;
        let of = |world: f32| ((world + tile / 2.0) / tile).floor() as i32;
        (of(self.world_x), of(self.world_y))
    }

    /// The map row of the entity's bottom edge: its feet's tile row. A
    /// triangle (▲) tile hides the characters without the "Above
    /// Characters" option whose foot row is its own or above it
    /// (`02tileset`: the same Y coordinate or a smaller one) and not those
    /// below. Height does not change the row. An entity part of a tile down
    /// a step has its bottom edge in the next row.
    pub fn foot_row(&self, tile_size: u32) -> i32 {
        let tile = tile_size.max(1) as f32;
        ceil_to_i32(self.world_y / tile)
    }

    /// The first map row whose triangle (▲) tiles are drawn over the
    /// entity; those of the rows above it are drawn under it. A row's tiles
    /// come between the two kinds of character whose feet are on that row's
    /// bottom edge: a plain one there is hidden ([`Self::foot_row`]), and
    /// one with the "Above Characters" option is seen over them. With the
    /// option, feet short of that edge (half a tile up) do not reach the
    /// row yet.
    pub(crate) fn first_triangle_row_in_front(&self, tile_size: u32) -> i32 {
        if self.above_characters {
            let tile = tile_size.max(1) as f32;
            floor_to_i32(self.world_y / tile).saturating_add(1)
        } else {
            self.foot_row(tile_size)
        }
    }

    /// World Y of the entity's feet: the bottom edge of its tile.
    pub fn bottom_y(&self, tile_size: u32) -> f32 {
        self.world_y + tile_size as f32
    }

    /// The cell of `sheet`, the entity's own sheet, at `column` (the animation
    /// pattern) and `facing`, as the sheet's file name lays it out ([`Self::layout`]).
    pub(crate) fn cell(&self, sheet: &Texture, column: usize, facing: SheetFacing) -> Option<Rect> {
        sheet_frame_rect(
            sheet.width,
            sheet.height,
            self.layout,
            self.diagonal_sprites,
            facing,
            column,
            self.idle,
            self.pattern_count,
        )
    }

    /// The cell of a shadow sheet at `column` and `facing`. Every shadow sheet is cut
    /// into the grid `Game.dat` sets for plain character sheets: [`Self::pattern_count`]
    /// columns, twice as many with [`Self::diagonal_sprites`] (the right half for the
    /// diagonal facings), and four rows. The character's own file name layout
    /// ([`Self::layout`]) never applies to it.
    pub(crate) fn shadow_cell(
        &self,
        sheet: &Texture,
        column: usize,
        facing: SheetFacing,
    ) -> Option<Rect> {
        sheet_frame_rect(
            sheet.width,
            sheet.height,
            SheetLayout::Normal,
            self.diagonal_sprites,
            facing,
            column,
            self.idle,
            self.pattern_count,
        )
    }

    /// The world rectangle `[left, top, right, bottom]` the entity can
    /// paint: its graphic [`Self::lift`] pixels up (a sheet frame
    /// bottom-center anchored to its tile, a tile chip covering it) and, for
    /// a sheet, the grounded shadow at its largest, before the height
    /// shrinks it. Pixels are rounded to the screen, so it can run a pixel
    /// short on each side.
    pub fn world_bounds(&self, tile_size: u32) -> [f32; 4] {
        let tile = tile_size as f32;
        let raised = self.world_y - self.lift;
        let tile_box = [self.world_x, raised, self.world_x + tile, raised + tile];
        let EntityGraphic::Sheet {
            texture,
            column,
            facing,
        } = self.graphic
        else {
            return tile_box;
        };
        let Some(frame) = self.cell(texture, column, facing) else {
            return tile_box;
        };
        let (offset_x, offset_y) = anchor_offset(tile_size, frame.width, frame.height);
        let left = self.world_x + offset_x;
        let top = self.world_y + offset_y - self.lift;
        let mut bounds = [
            left,
            top,
            left + frame.width as f32,
            top + frame.height as f32,
        ];
        // The overlay sheets paint anchored alike, so they can reach past the base sheet.
        for (_, sheet) in self.overlays.into_iter().flat_map(|o| o.sheets()) {
            let Some(cell) = self.cell(sheet, column, facing) else {
                continue;
            };
            let (dx, dy) = anchor_offset(tile_size, cell.width, cell.height);
            let (left, top) = (self.world_x + dx, self.world_y + dy - self.lift);
            bounds = [
                bounds[0].min(left),
                bounds[1].min(top),
                bounds[2].max(left + cell.width as f32),
                bounds[3].max(top + cell.height as f32),
            ];
        }
        let shadow_cell = self
            .shadow
            .and_then(|shadow| self.shadow_cell(shadow.texture, column, facing));
        if let Some(cell) = shadow_cell {
            let (feet_x, feet_y) = (self.world_x + tile / 2.0, self.world_y + tile);
            let half_width = (cell.width / 2) as f32;
            bounds = [
                bounds[0].min(feet_x - half_width),
                bounds[1].min(feet_y - cell.height as f32),
                bounds[2].max(feet_x + half_width),
                bounds[3].max(feet_y),
            ];
        }
        bounds
    }
}

/// Every event of `events` that shows a graphic on its active page, in event
/// order. `active_page` picks each event's page
/// index (`None`: hidden); `actors[i]`, when present, is event `i`'s live
/// state. `diagonal_sprites` says how the sheets are cut
/// ([`RenderEntity::diagonal_sprites`]).
#[allow(clippy::too_many_arguments)]
pub fn event_entities<'a>(
    events: &[WolfMapEvent],
    actors: &[EventActor],
    active_page: impl Fn(&WolfMapEvent) -> Option<usize>,
    textures: &'a HashMap<String, Texture>,
    shadows: &'a [Option<Texture>],
    tile_size: u32,
    diagonal_sprites: bool,
) -> Vec<RenderEntity<'a>> {
    event_entities_indexed(
        events,
        actors,
        |_, event| active_page(event),
        textures,
        shadows,
        tile_size,
        diagonal_sprites,
    )
}

/// [`event_entities`] with `active_page` given the event's index in `events`
/// as well, for a lookup that need not search for the event's actor.
#[allow(clippy::too_many_arguments)]
pub fn event_entities_indexed<'a>(
    events: &[WolfMapEvent],
    actors: &[EventActor],
    active_page: impl Fn(usize, &WolfMapEvent) -> Option<usize>,
    textures: &'a HashMap<String, Texture>,
    shadows: &'a [Option<Texture>],
    tile_size: u32,
    diagonal_sprites: bool,
) -> Vec<RenderEntity<'a>> {
    let mut entities = Vec::new();
    event_entities_into(
        &mut entities,
        (events, actors),
        active_page,
        (textures, shadows),
        tile_size,
        diagonal_sprites,
    );
    entities
}

/// [`event_entities_indexed`] appended to `entities`, so a caller that keeps the list from frame
/// to frame reuses its allocation.
pub fn event_entities_into<'a>(
    entities: &mut Vec<RenderEntity<'a>>,
    (events, actors): (&[WolfMapEvent], &[EventActor]),
    active_page: impl Fn(usize, &WolfMapEvent) -> Option<usize>,
    (textures, shadows): (&'a HashMap<String, Texture>, &'a [Option<Texture>]),
    tile_size: u32,
    diagonal_sprites: bool,
) {
    entities.extend(events.iter().enumerate().filter_map(|(index, event)| {
        let page = active_page(index, event).and_then(|page| event.pages.get(page));
        let actor = actors.get(index);
        RenderEntity::from_event(event, page, actor, textures, shadows, tile_size)
            .map(|entity| entity.with_diagonal_sprites(diagonal_sprites))
    }));
}

/// `entities` in drawing order: by [`RenderEntity::sub_bucket`] (pass-through
/// characters, ordinary ones, "Above Characters" ones), then by
/// [`RenderEntity::bottom_y`] ascending, so entities lower on screen are
/// drawn over those above them. The sort is stable: entities of one
/// sub-bucket on a row keep their order in `entities`.
pub fn depth_sorted<'e, 'a>(
    entities: &'e [RenderEntity<'a>],
    tile_size: u32,
) -> Vec<&'e RenderEntity<'a>> {
    sort_by_depth(entities.iter().collect(), tile_size)
}

pub(crate) fn sort_by_depth<'e, 'a>(
    mut entities: Vec<&'e RenderEntity<'a>>,
    tile_size: u32,
) -> Vec<&'e RenderEntity<'a>> {
    entities.sort_by(|a, b| {
        a.sub_bucket()
            .cmp(&b.sub_bucket())
            .then(a.bottom_y(tile_size).total_cmp(&b.bottom_y(tile_size)))
    });
    entities
}

/// The `entities` that can reach a `view_size` pixel frame seen through
/// `camera` ([`RenderEntity::world_bounds`], a tile of margin on every
/// side), in their order in `entities`. The rest paint nothing there, so
/// leaving them out of the sort and the drawing changes no pixel.
pub fn visible_entities<'e, 'a>(
    entities: &'e [RenderEntity<'a>],
    camera: &Camera2D,
    (view_width, view_height): (u32, u32),
    tile_size: u32,
) -> Vec<&'e RenderEntity<'a>> {
    let margin = tile_size as f32;
    let (left, top) = (camera.x - margin, camera.y - margin);
    let right = camera.x + view_width as f32 + margin;
    let bottom = camera.y + view_height as f32 + margin;
    entities
        .iter()
        .filter(|entity| {
            let [l, t, r, b] = entity.world_bounds(tile_size);
            // Written as a miss so that a NaN position is kept and drawn
            // where it always was.
            !(r <= left || l >= right || b <= top || t >= bottom)
        })
        .collect()
}

/// Moves each of `entities` on a looping map to its copy nearest the middle of `camera`'s view, on
/// each axis that wraps (`loops`): a character stands on every copy of a map of `map_size` pixels
/// that wraps, and the one the view shows is the copy within half a map of the view's middle. So
/// a character at the map's far edge is drawn, with its shadow, past the near edge when the camera
/// looks past it (`camera < 0`, or `camera + view > map`). An axis that does not wrap, or a map
/// with no size, leaves the positions as they are; so does a character already on the nearest copy.
pub fn wrap_into_view(
    entities: &mut [RenderEntity<'_>],
    camera: &Camera2D,
    map_size: (f32, f32),
    loops: (bool, bool),
) {
    let middle = (
        camera.x + camera.viewport_width as f32 / 2.0,
        camera.y + camera.viewport_height as f32 / 2.0,
    );
    let wrap = |position: f32, middle: f32, span: f32| {
        if !(span > 0.0 && position.is_finite() && middle.is_finite()) {
            return position;
        }
        let copies = ((position - middle + span / 2.0) / span).floor();
        if copies == 0.0 {
            position
        } else {
            position - copies * span
        }
    };
    for entity in entities {
        if loops.0 {
            entity.world_x = wrap(entity.world_x, middle.0, map_size.0);
        }
        if loops.1 {
            entity.world_y = wrap(entity.world_y, middle.1, map_size.1);
        }
    }
}

/// Draws one entity: its shadow, then its graphic, [`RenderEntity::lift`]
/// pixels up. Tile graphics are cut from `tileset`, the base tileset image.
pub fn draw_entity(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tileset: &Texture,
    tile_size: u32,
) {
    entity_blits(camera, entity, tileset, tile_size, |blit| match blit {
        EntityBlit::Toned {
            texture,
            src,
            at,
            opacity,
            tint,
            blend,
        } => blit_blended(dest, texture, src, at, opacity, tint, blend),
        EntityBlit::Stretched {
            texture,
            src,
            rect,
            opacity,
        } => texture.blit_rect_stretched(dest, rect, src, opacity),
    });
}

/// [`Texture::blit_rect_toned`] with a blend mode. Normal blending is the plain blit; the others
/// draw the toned, opacity-scaled source into a transparent scratch image and combine each pixel
/// with `dest` by its own alpha (add, subtract, or multiply toward `dest * source / 255`).
fn blit_blended(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    at: (i32, i32),
    opacity: u8,
    tint: [i32; 3],
    blend: BlendMode,
) {
    if blend == BlendMode::Normal {
        texture.blit_rect_toned(dest, at.0, at.1, src, opacity, tint);
        return;
    }
    let mut layer = FrameBuffer::new(src.width, src.height);
    layer.clear(Color::TRANSPARENT);
    texture.blit_rect_toned(&mut layer, 0, 0, src, opacity, tint);
    for y in 0..layer.height {
        for x in 0..layer.width {
            let Some(color) = layer.get_pixel(x, y) else {
                continue;
            };
            if color.a == 0 {
                continue;
            }
            let (Some(dx), Some(dy)) = (at.0.checked_add_unsigned(x), at.1.checked_add_unsigned(y))
            else {
                continue;
            };
            let (Ok(ux), Ok(uy)) = (u32::try_from(dx), u32::try_from(dy)) else {
                continue;
            };
            if let Some(mut under) = dest.get_pixel(ux, uy) {
                crate::picture::blend_non_normal(color, &mut under, blend);
                dest.set_pixel(dx, dy, under);
            }
        }
    }
}

/// One draw of an entity ([`entity_blits`]).
#[derive(Debug, Clone, Copy)]
pub(crate) enum EntityBlit<'a> {
    /// `src` of `texture` 1:1 with its top-left at `at`, at `opacity` with the tone `tint`
    /// ([`Texture::blit_rect_toned`]).
    Toned {
        texture: &'a Texture,
        src: Rect,
        at: (i32, i32),
        opacity: u8,
        tint: [i32; 3],
        blend: BlendMode,
    },
    /// `src` of `texture` stretched (nearest) over the screen rectangle `rect` at `opacity`
    /// ([`Texture::blit_rect_stretched`]).
    Stretched {
        texture: &'a Texture,
        src: Rect,
        rect: Rect4,
        opacity: u8,
    },
}

/// Hands `emit` the draws of [`draw_entity`] in order: the shadow ([`shadow_placement`]), then the
/// graphic. The one entity walk the CPU rasterizer and the GPU batcher share.
pub(crate) fn entity_blits<'a>(
    camera: &Camera2D,
    entity: &RenderEntity<'a>,
    tileset: &'a Texture,
    tile_size: u32,
    mut emit: impl FnMut(EntityBlit<'a>),
) {
    // Fully transparent with no shadow: nothing to draw (an [`RenderEntity::anchor_only`]).
    if entity.opacity == 0 && entity.shadow.is_none() {
        return;
    }
    if let Some((texture, src, rect)) = shadow_placement(camera, entity, tile_size) {
        emit(EntityBlit::Stretched {
            texture,
            src,
            rect,
            opacity: shadow_opacity(entity),
        });
    }
    let tint = entity.tint;
    match entity.graphic {
        EntityGraphic::Sheet { .. } => {
            sheet_layers(camera, entity, tile_size, |texture, frame, at| {
                sheet_frame_blits(frame, at, entity, tile_size, |src, at, opacity| {
                    emit(EntityBlit::Toned {
                        texture,
                        src,
                        at,
                        opacity,
                        tint,
                        blend: entity.blend,
                    });
                });
            });
        }
        EntityGraphic::Tile(tile_id) => {
            let at = camera.world_to_screen(entity.world_x, entity.world_y - entity.lift);
            emit(EntityBlit::Toned {
                texture: tileset,
                src: tile_source_rect(tile_id, tile_size),
                at,
                opacity: entity.opacity,
                tint,
                blend: entity.blend,
            });
        }
    }
}

/// `entity`'s shadow, if it casts one: the shadow sheet, its cell at the character's frame and
/// the screen rectangle it is stretched over. The cell is cut into the character sheet's columns;
/// half its width `hw` and its height `ch`, centered under the feet (the tile's bottom middle, no
/// jump arc, no height). A height `h` off the ground shrinks it: `min(4 hw / 5, h / 4)` off each
/// side, `min(ch, h / 8)` off the top and `min(hw / 2, h / 8)` off the bottom. Drawn with the
/// character's opacity ([`shadow_opacity`]).
///
/// On a square (□, "bush") tile a grounded character's shadow is drawn at a third of that opacity
/// ([`BUSH_SHADOW_DIVISOR`]); a lifted one casts it as usual.
///
/// The shadow always draws normally, whatever the character's blend mode.
pub(crate) fn shadow_placement<'a>(
    camera: &Camera2D,
    entity: &RenderEntity<'a>,
    tile_size: u32,
) -> Option<(&'a Texture, Rect, Rect4)> {
    let (Some(shadow), EntityGraphic::Sheet { column, facing, .. }) =
        (entity.shadow, entity.graphic)
    else {
        return None;
    };
    let sheet = shadow.texture;
    let cell = entity.shadow_cell(sheet, column, facing)?;
    let half_width = i32::try_from(cell.width / 2).unwrap_or(i32::MAX);
    let height = i32::try_from(cell.height).unwrap_or(i32::MAX);
    let h = shadow.height.max(0);
    let side = (half_width.saturating_mul(4) / 5).min(h / 4);
    let top = height.min(h / 8);
    let bottom = (half_width / 2).min(h / 8);
    let tile = tile_size as f32;
    let (x, y) = camera.world_to_screen(entity.world_x + tile / 2.0, entity.world_y + tile);
    let rect = (
        x - half_width + side,
        y - height + top,
        x + half_width - side,
        y - bottom,
    );
    Some((sheet, cell, rect))
}

/// A grounded character on a square (□) tile casts a shadow at this
/// fraction of its opacity: `1 / BUSH_SHADOW_DIVISOR`, the third.
const BUSH_SHADOW_DIVISOR: u8 = 3;

/// The opacity `entity`'s shadow is drawn at: the entity's own, cut to a
/// third on a bush tile when the entity is on the ground (the condition that
/// makes its feet half see-through, [`RenderEntity::bush`]).
pub(crate) fn shadow_opacity(entity: &RenderEntity<'_>) -> u8 {
    if entity.bush && entity.lift <= 0.0 {
        entity.opacity / BUSH_SHADOW_DIVISOR
    } else {
        entity.opacity
    }
}

/// [`draw_entity`] under a map zoom out ([`ZoomedDraw`]): the shadow and the graphic each move
/// by `p + trunc((p - center) * (zoom - 100) / 100)` and scale by `zoom / 100`. The graphic is
/// drawn at its own size first (its opacity, tint and half-opacity feet on a square tile as
/// usual), then scaled onto `dest`.
pub(crate) fn draw_entity_zoomed(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entity: &RenderEntity<'_>,
    tileset: &Texture,
    tile_size: u32,
    zoom: &ZoomedDraw,
) {
    if entity.opacity == 0 && entity.shadow.is_none() {
        return;
    }
    if let Some((sheet, cell, rect)) = shadow_placement(camera, entity, tile_size) {
        let size = (
            u32::try_from(rect.2 - rect.0).unwrap_or(0),
            u32::try_from(rect.3 - rect.1).unwrap_or(0),
        );
        let rect = zoom.sprite_rect((rect.0, rect.1), size);
        zoom.blit(dest, sheet, cell, rect, shadow_opacity(entity));
    }
    match entity.graphic {
        EntityGraphic::Sheet { .. } => {
            sheet_layers(camera, entity, tile_size, |texture, frame, at| {
                let mut image = FrameBuffer::new(frame.width, frame.height);
                image.clear(Color::TRANSPARENT);
                draw_sheet_frame_at(&mut image, texture, frame, (0, 0), entity, tile_size);
                zoom.blit_buffer_blended(dest, &image, at, entity.blend);
            });
        }
        EntityGraphic::Tile(tile_id) => {
            let at = camera.world_to_screen(entity.world_x, entity.world_y - entity.lift);
            let mut image = FrameBuffer::new(tile_size, tile_size);
            image.clear(Color::TRANSPARENT);
            let source = tile_source_rect(tile_id, tile_size);
            tileset.blit_rect_toned(&mut image, 0, 0, source, entity.opacity, entity.tint);
            zoom.blit_buffer_blended(dest, &image, at, entity.blend);
        }
    }
}

/// Draws the [`visible_entities`] of `dest` in [`depth_sorted`] order.
pub fn render_entities(
    dest: &mut FrameBuffer,
    camera: &Camera2D,
    entities: &[RenderEntity<'_>],
    tileset: &Texture,
    tile_size: u32,
) {
    let visible = visible_entities(entities, camera, (dest.width, dest.height), tile_size);
    for entity in sort_by_depth(visible, tile_size) {
        draw_entity(dest, camera, entity, tileset, tile_size);
    }
}

#[cfg(test)]
mod tests;
