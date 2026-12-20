//! The characters of the map scene as the renderers draw them, each with the character it is
//! ([`RouteTarget`]), and the pictures attached to them (command 290 type 52) placed for the
//! frame ([`AttachedPictures`]).

use super::render::recycle;
use super::*;
use wolf_parsers::map::page_options;

impl EngineHost {
    /// Places the pictures attached to the characters (command 290 type 52) for the frame seen
    /// by `camera` (the game's frame, screen shake included) into
    /// [`Self::attached_pictures`], which the frame's picture layers draw them from.
    pub(super) fn place_attached_pictures(&mut self, camera: &Camera2D) {
        let pictures = &self.events.world.pictures;
        if pictures.attachments().is_empty() {
            if !self.attached_pictures.is_empty() {
                self.attached_pictures = AttachedPictures::default();
            }
            return;
        }
        let mut entities = recycle(std::mem::take(&mut self.entity_scratch));
        let mut owners = std::mem::take(&mut self.owner_scratch);
        self.collect_world_entities(&mut entities, &mut owners);
        let zoom = &self.events.world.map_zoom;
        let placed = AttachedPictures::place(
            pictures,
            &entities,
            &owners,
            &AttachView {
                camera,
                tile_size: self.tile_size,
                zoom: (zoom.center(), zoom.percent()),
            },
        );
        let entities = recycle(entities);
        owners.clear();
        self.entity_scratch = entities;
        self.owner_scratch = owners;
        self.attached_pictures = placed;
    }

    /// The characters of the map scene, in no particular order: the events by their active
    /// page, the hero and the followers, with their shadows, and `owners[i]` the character
    /// `entities[i]` draws. A character with a picture attached (command 290 type 52) and no
    /// graphic shown stands there drawing nothing ([`RenderEntity::anchor_only`]), the anchor of
    /// its pictures. On a looping map each stands on the copy of the map nearest the camera's
    /// view ([`wolf_render::wrap_into_view`]), so a character across the map's edge shows where
    /// the view wraps.
    pub(super) fn collect_world_entities<'a>(
        &'a self,
        entities: &mut Vec<RenderEntity<'a>>,
        owners: &mut Vec<RouteTarget>,
    ) {
        collect_characters(
            (entities, owners),
            &CharacterSprites {
                map: &self.map,
                tileset: &self.tileset,
                events: &self.events,
                event_textures: &self.event_textures,
                player: &self.player,
                player_texture: self.player_texture.as_ref(),
                leader_layout: self.leader_layout,
                followers: (
                    &self.follower_sprites,
                    &self.follower_textures,
                    &self.follower_layouts,
                ),
                shadow_textures: &self.shadow_textures,
                tile_size: self.tile_size,
            },
        );
        push_anchor_characters(
            (entities, owners),
            &self.events,
            (&self.map, &self.player),
            self.tile_size,
        );
        let loops = self.events.map_loop;
        if loops.0 || loops.1 {
            let tile = self.tile_size as f32;
            let map_size = (self.map.width as f32 * tile, self.map.height as f32 * tile);
            wolf_render::wrap_into_view(entities, &self.camera, map_size, loops);
        }
    }
}

/// The characters as the scene draws them: the map's events (their pages and sheets), the
/// hero, the followers (their sprites, sheets and layouts) and the shadow images.
struct CharacterSprites<'a> {
    map: &'a WolfMap,
    tileset: &'a WolfTileSet,
    events: &'a EventRunner,
    event_textures: &'a HashMap<String, Texture>,
    player: &'a Player,
    player_texture: Option<&'a Texture>,
    leader_layout: SheetLayout,
    followers: (
        &'a [String; FOLLOWER_COUNT],
        &'a [Option<Texture>; FOLLOWER_COUNT],
        &'a [SheetLayout; FOLLOWER_COUNT],
    ),
    shadow_textures: &'a [Option<Texture>],
    tile_size: u32,
}

/// The extra character sheets `actor` shows (command 290 type 51), found in `textures`.
fn overlays_of<'a>(
    actor: &'a EventActor,
    textures: &'a HashMap<String, Texture>,
) -> Option<SheetOverlays<'a>> {
    SheetOverlays::new(actor.overlay_layers(), textures)
}

/// The scene's characters: the events with a page shown (or a live sheet) without "Above
/// Characters", the party, then the events with it, the order the stable depth sort keeps on a
/// shared feet row. Every character
/// takes the pattern count, and one on a square (□) tile wades: its feet draw half
/// see-through.
fn collect_characters<'a>(
    (entities, owners): (&mut Vec<RenderEntity<'a>>, &mut Vec<RouteTarget>),
    sprites: &CharacterSprites<'a>,
) {
    let events = sprites.events;
    let diagonal_sprites = events.character_settings.diagonal_sprites;
    let pattern_count = u32::from(events.character_settings.pattern_count);
    owners.clear();
    let mut over_party = Vec::new();
    // `event_entities_into`, keeping each entity's event.
    for (index, event) in sprites.map.events.iter().enumerate() {
        let actor = events.actor_at(index, event);
        // The page the actor was last synced to, not the one the variables ask for now:
        // facing, pattern, options and opacity belong to it until the next tick.
        let page = match actor {
            Some(actor) => actor.page.filter(|_| !actor.is_erased()),
            None => events.shown_page_index_at(index, event),
        }
        .and_then(|page| event.pages.get(page));
        let entity = RenderEntity::from_event(
            event,
            page,
            actor,
            sprites.event_textures,
            sprites.shadow_textures,
            sprites.tile_size,
        );
        if let Some(entity) = entity {
            let overlays = actor.and_then(|actor| overlays_of(actor, sprites.event_textures));
            let entity = entity
                .with_diagonal_sprites(diagonal_sprites)
                .with_overlays(overlays);
            let owner = RouteTarget::Event(event.id);
            if entity.above_characters {
                over_party.push((entity, owner));
            } else {
                entities.push(entity);
                owners.push(owner);
            }
        }
    }
    push_party(
        (entities, owners),
        sprites,
        (diagonal_sprites, pattern_count),
    );
    for (entity, owner) in over_party {
        entities.push(entity);
        owners.push(owner);
    }
    let ground = MapCollision::new(sprites.map, sprites.tileset);
    for entity in entities.iter_mut() {
        entity.pattern_count = pattern_count;
        let (x, y) = entity.tile(sprites.tile_size);
        entity.bush = ground.has_square(x, y);
    }
}

/// Adds the party to the scene's characters. The followers are drawn while the hero is,
/// among the other characters by depth, each with its own shadow number
/// ([`EventRunner::follower_shadow`]; at boot the hero's). Game.exe draws them
/// from the last slot to the first, then the hero (ids -7 to -2), so on a shared feet row
/// each is over the one behind it in the party; the list order is that order, which the
/// stable depth sort keeps. No graphic or no opacity: neither the hero nor its shadow. The
/// tuple is the looks every character shares (diagonal sprites, pattern count).
fn push_party<'a>(
    (entities, owners): (&mut Vec<RenderEntity<'a>>, &mut Vec<RouteTarget>),
    party: &CharacterSprites<'a>,
    (diagonal_sprites, pattern_count): (bool, u32),
) {
    let hero = &party.events.hero;
    let (sprites, textures, layouts) = party.followers;
    let shadow_of = |number: u8, height: i32| {
        shadow_texture(party.shadow_textures, number).map(|texture| Shadow { texture, height })
    };
    if hero.opacity > 0 {
        for (slot, follower) in party.player.followers.iter().enumerate().rev() {
            if sprites[slot].is_empty() {
                continue;
            }
            let Some(texture) = textures[slot].as_ref() else {
                continue;
            };
            let actor = party.events.follower_actor(slot);
            let opacity = actor.map_or(hero.opacity, |actor| actor.opacity);
            let masked = actor.is_some_and(|actor| actor.mask_enabled);
            if opacity == 0 {
                continue;
            }
            entities.push(
                RenderEntity::follower(follower, texture, party.tile_size)
                    .with_opacity(opacity)
                    .with_diagonal_sprites(diagonal_sprites)
                    .with_pattern_count(pattern_count)
                    .with_layout(layouts[slot])
                    .with_overlays(actor.and_then(|a| overlays_of(a, party.event_textures)))
                    .with_masked(masked)
                    .with_pass_through(
                        actor.is_some_and(|actor| actor.has_option(page_options::PASS_THROUGH)),
                    )
                    .with_above_characters(
                        actor.is_some_and(|actor| actor.has_option(page_options::ABOVE_CHARACTERS)),
                    )
                    .with_lift_and_shadow(0, shadow_of(party.events.follower_shadow(slot), 0)),
            );
            owners.push(RouteTarget::Follower(slot));
        }
    }
    // Last of the party, so on a feet row it shares the hero is in front of its followers.
    if let Some(texture) = party.player_texture.filter(|_| hero.opacity > 0) {
        let tile_size = i32::try_from(party.tile_size).unwrap_or(i32::MAX);
        entities.push(
            RenderEntity::player(party.player, texture, party.tile_size)
                .with_opacity(hero.opacity)
                .with_rest_pattern(hero.pattern)
                .with_diagonal_sprites(diagonal_sprites)
                .with_pattern_count(pattern_count)
                .with_layout(party.leader_layout)
                .with_effects(&hero.effects)
                .with_overlays(overlays_of(hero, party.event_textures))
                .with_masked(hero.mask_enabled)
                .with_pass_through(hero.has_option(page_options::PASS_THROUGH))
                .with_above_characters(hero.has_option(page_options::ABOVE_CHARACTERS))
                .with_lift_and_shadow(
                    hero.lift(tile_size),
                    shadow_of(party.events.hero_shadow(), hero.height),
                ),
        );
        owners.push(RouteTarget::Hero);
    }
}

/// Adds a character that draws nothing ([`RenderEntity::anchor_only`]) for each character with a
/// picture attached (command 290 type 52) that `owners` does not hold: its pictures are placed
/// from where it stands (its position, shake and lift) whether or not it shows a graphic.
fn push_anchor_characters(
    (entities, owners): (&mut Vec<RenderEntity<'_>>, &mut Vec<RouteTarget>),
    events: &EventRunner,
    (map, player): (&WolfMap, &Player),
    tile_size: u32,
) {
    let tile = tile_size as f32;
    let tile_px = i32::try_from(tile_size).unwrap_or(i32::MAX);
    let shaken = |(x, y): (f32, f32), effects: &wolf_core::CharacterEffects| {
        let (dx, dy) = effects.offset();
        #[allow(clippy::cast_precision_loss)]
        let shifted = (x + dx as f32, y + dy as f32);
        shifted
    };
    for (_, attachment) in events.world.pictures.attachments().iter() {
        let owner = attachment.owner;
        if owners.contains(&owner) {
            continue;
        }
        let anchor = match owner {
            RouteTarget::Hero => {
                let hero = &events.hero;
                let at = shaken(player.render_position(tile), &hero.effects);
                Some((at, hero.lift(tile_px)))
            }
            RouteTarget::Event(id) => map
                .events
                .iter()
                .position(|event| event.id == id)
                .and_then(|index| events.actors.get(index))
                .map(|actor| {
                    let at = shaken(actor.render_position(tile), &actor.effects);
                    (at, actor.lift(tile_px))
                }),
            RouteTarget::Follower(slot) => player
                .followers
                .get(slot)
                .map(|follower| (follower.render_position(tile), 0)),
        };
        let Some(((x, y), lift)) = anchor else {
            continue;
        };
        #[allow(clippy::cast_precision_loss)]
        entities.push(RenderEntity::anchor_only(x, y, lift as f32));
        owners.push(owner);
    }
}
