//! Character state changes: settings and body writes, the hero's animation and
//! variables, the mouse variables and the character effects.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

impl EventRunner {
    /// The hero, or the map event with the target's ID if it is on the
    /// map.
    pub(super) fn character_mut(
        &mut self,
        target: RouteTarget,
        events: &[WolfMapEvent],
    ) -> Option<&mut EventActor> {
        match target {
            RouteTarget::Hero => Some(&mut self.hero),
            RouteTarget::Event(id) => events
                .iter()
                .position(|event| event.id == id)
                .and_then(|index| self.actors.get_mut(index)),
            RouteTarget::Follower(k) => self.follower_actors.get_mut(k),
        }
    }

    /// Applies the settings command 290 changed on characters,
    /// on the hero or a map event on the map (others take none): pixel
    /// movement tested in half tiles against the map and the other
    /// characters (as Game.exe with one-unit steps, whatever
    /// [`Self::step_unit`]), the others at once. Not modelled: a mover's own
    /// pass-through, which the engine's steps do not model either.
    pub(super) fn apply_character_changes(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        self.apply_hero_writes(player);
        self.apply_event_writes(events);
        // A graphic written to a character variable (command 122) changes the image like
        // command 290's graphic change.
        for (target, name) in self.world.variables.take_graphic_writes() {
            self.world.character_changes.push(CharacterChangeRequest {
                target,
                change: CharacterChange::Graphic(name),
            });
        }
        for request in std::mem::take(&mut self.world.character_changes) {
            if let RouteTarget::Follower(k) = request.target {
                self.change_follower(player, k, &request.change);
            } else {
                self.change_character(&request, player, events, map);
            }
        }
        self.sync_hero_variables(player);
    }

    /// A command 290 change on follower `k` (target `-3..=-7`; the follower characters are
    /// allocated for good, whatever the party holds): a graphic is the party slot's sprite (as
    /// with route command 44); otherwise the route settings (move speed and frequency, options,
    /// opacity), the facing and the walking pose. Pixel movement is not modelled on followers.
    fn change_follower(&mut self, player: &mut Player, k: usize, change: &CharacterChange) {
        if let CharacterChange::Graphic(name) = change {
            if let Ok(position) = i32::try_from(k.saturating_add(2)) {
                self.world.party.set(position, name);
            }
            return;
        }
        if let Some(actor) = self.follower_actors.get_mut(k) {
            change_settings(actor, change);
        }
        match (change, player.followers.get_mut(k)) {
            (CharacterChange::Facing(facing), Some(follower)) => follower.facing = *facing,
            (CharacterChange::WalkingPose(on), Some(follower)) => {
                follower.walking_pose = *on;
                if !on && !follower.is_moving {
                    follower.reset_animation();
                }
            }
            _ => {}
        }
    }

    /// A command 290 change on the hero or a map event on the map (others take none); the
    /// followers' go to [`Self::change_follower`].
    fn change_character(
        &mut self,
        request: &CharacterChangeRequest,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        let index = match request.target {
            RouteTarget::Hero => None,
            // Handled by `change_follower` before this is called.
            RouteTarget::Follower(_) => return,
            RouteTarget::Event(id) => match events.iter().position(|event| event.id == id) {
                Some(index) if index < self.actors.len() => Some(index),
                _ => return,
            },
        };
        if let CharacterChange::PixelMove { x, y } = request.change {
            self.pixel_move(index, x, y, player, events, map);
            return;
        }
        let Some(index) = index else {
            // The hero is party slot 0, so its sheet is the leader's (as with route
            // command 44).
            if let CharacterChange::Graphic(name) = &request.change {
                self.world.party.set(1, name);
                return;
            }
            change_settings(&mut self.hero, &request.change);
            change_body(player, &request.change);
            self.sync_hero_animation(player);
            return;
        };
        if let Some(actor) = self.actors.get_mut(index) {
            change_settings(actor, &request.change);
            change_body(&mut actor.body, &request.change);
        }
    }

    /// The hero's shadow number to draw (`V[9180005]` as of this tick's start, 0 at boot):
    /// the row of the system database's shadow graphics to draw under the hero;
    /// [`crate::NO_SHADOW`] draws none. A write shows from the next tick
    /// ([`crate::VariableStore::latch_shadows`]).
    pub const fn hero_shadow(&self) -> u8 {
        self.world.variables.drawn_hero_shadow()
    }

    /// The shadow number to draw under follower `slot` (0 is the first follower, as
    /// in [`Player::followers`]), its inherited and suppressed values already
    /// resolved, as of this tick's start; [`crate::NO_SHADOW`] draws none, also for a
    /// slot past the last.
    pub fn follower_shadow(&self, slot: usize) -> u8 {
        self.world.variables.drawn_follower_shadow(slot)
    }

    /// Keeps the player's walk cycle switch ([`Player::walk_animation`]) equal to the hero's
    /// "Walk Animation" option (route commands 34 and 35, command 290): turned off, a cycle under
    /// way goes back to the neutral pattern at once.
    pub(super) fn sync_hero_animation(&self, player: &mut Player) {
        let on = self.hero.has_option(page_options::WALK_ANIMATION);
        if player.walk_animation && !on {
            player.cycle_index = 0;
            player.accumulator = 0.0;
        }
        player.walk_animation = on;
        // The sheet kind decides how a diagonal step faces ([`Player::diagonal_sprites`]).
        player.diagonal_sprites = self.character_settings.diagonal_sprites;
    }

    /// Shows the player's fields to the character variables
    /// (`9180000..=9180009`).
    pub(super) fn sync_hero_variables(&mut self, player: &Player) {
        // The position fields read the target the hero is stepping or sliding to, as Game.exe
        // moves the position when a step starts; the drawn position follows it.
        let drawn = player.position();
        let target = Self::hero_position(player);
        self.world.variables.hero = HeroFields {
            tile: (
                target.x.div_euclid(UNITS_PER_TILE),
                target.y.div_euclid(UNITS_PER_TILE),
            ),
            position: (target.x, target.y),
            height: self.hero.height,
            drawn_position: (drawn.x, drawn.y),
            facing: i32::from(numpad_digit(player.facing)),
            pixel: player.pixel,
            shadow: i32::from(self.world.variables.hero_shadow()),
        };
        self.world
            .variables
            .system
            .insert(SYSTEM_HERO_MOVING, i32::from(player.is_moving));
    }

    /// Shows the pointer to system variables 71 / 72, "Mouse X / Y".
    pub(super) fn sync_mouse_variables(&mut self, input: &InputSnapshot) {
        let system = &mut self.world.variables.system;
        system.insert(SYSTEM_MOUSE_X, input.mouse.x);
        system.insert(SYSTEM_MOUSE_Y, input.mouse.y);
        self.world.variables.add_mouse_wheel(input.mouse.wheel);
    }

    /// Applies the writes events made to the hero's character variables:
    /// the facing, the height, the pixel offset set as it is (not moved to,
    /// as command 290's pixel movement does), and the position, which the
    /// hero slides to ([`Player::slide_to`]) once every write is read.
    pub(super) fn apply_hero_writes(&mut self, player: &mut Player) {
        let mut slide_target: Option<HalfPoint> = None;
        for write in self.world.variables.take_hero_writes() {
            match write {
                HeroWrite::Facing(facing) => player.facing = facing,
                HeroWrite::PixelX(x) => player.pixel.0 = x,
                HeroWrite::PixelY(y) => player.pixel.1 = y,
                HeroWrite::HalfX(x) => {
                    slide_target
                        .get_or_insert_with(|| Self::hero_position(player))
                        .x = x;
                }
                HeroWrite::HalfY(y) => {
                    slide_target
                        .get_or_insert_with(|| Self::hero_position(player))
                        .y = y;
                }
                HeroWrite::Height(height) => self.hero.height = height,
            }
        }
        if let Some(to) = slide_target {
            player.slide_to(to);
        }
    }

    /// Applies the writes events made to map events' character variables:
    /// the facing, height, shadow byte and pixel offset as they are, and the
    /// position, which each event slides to ([`EventActor::slide_to`]) once
    /// every write is read; an axis not written keeps the event's position. An
    /// event that is not on the map takes none.
    pub(super) fn apply_event_writes(&mut self, events: &[WolfMapEvent]) {
        let mut slides: BTreeMap<usize, HalfPoint> = BTreeMap::new();
        for EventCharWrite { event_id, write } in self.world.variables.take_event_writes() {
            let Some(index) = events.iter().position(|event| event.id == event_id) else {
                continue;
            };
            let Some(actor) = self.actors.get_mut(index) else {
                continue;
            };
            match write {
                EventFieldWrite::HalfX(x) => {
                    slides.entry(index).or_insert_with(|| actor.position()).x = x;
                }
                EventFieldWrite::HalfY(y) => {
                    slides.entry(index).or_insert_with(|| actor.position()).y = y;
                }
                EventFieldWrite::Height(height) => actor.height = height,
                EventFieldWrite::Shadow(shadow) => actor.shadow = shadow,
                EventFieldWrite::Facing(facing) => actor.body.facing = facing,
                EventFieldWrite::PixelX(x) => actor.body.pixel.0 = x,
                EventFieldWrite::PixelY(y) => actor.body.pixel.1 = y,
            }
        }
        for (index, to) in slides {
            if let Some(actor) = self.actors.get_mut(index)
                && actor.position() != to
            {
                actor.slide_to(to);
            }
        }
    }

    /// Starts the flashes and shakes command 290 gave characters;
    /// Game.exe sets them at once, and nothing steps them in between. A map
    /// event that is not on the map takes none.
    pub(super) fn apply_character_effects(&mut self, events: &[WolfMapEvent]) {
        for request in std::mem::take(&mut self.world.character_effects) {
            if let Some(actor) = self.character_mut(request.target, events) {
                actor.effects.apply(request.effect);
            }
        }
        self.apply_character_masks(events);
    }

    /// Sets the mask flags command 290 target 3 types 7 / 8 gave characters: the followers
    /// (`-3` the first, down to `-7`), the hero (`-2`), the event that ran the command (`-1`) and
    /// the map events by ID.
    fn apply_character_masks(&mut self, events: &[WolfMapEvent]) {
        let requests = std::mem::take(&mut self.world.character_masks);
        if requests.is_empty() {
            return;
        }
        for request in requests {
            for (id, actor) in self.characters_by_id_mut(events) {
                if request.covers(id) {
                    actor.mask_enabled = request.on;
                }
            }
        }
        // A save later in this tick reads the flags from the snapshot.
        self.refresh_masked_characters(events);
    }

    /// Gives every character the mask flag a loaded save holds for it: on for the IDs in
    /// `masked`, off for the others. Run once the map's actors are placed.
    pub fn restore_character_masks(&mut self, masked: &BTreeSet<i32>, events: &[WolfMapEvent]) {
        for (id, actor) in self.characters_by_id_mut(events) {
            actor.mask_enabled = masked.contains(&id);
        }
    }

    /// Lists the flagged characters in [`EventWorld::map_info`].
    pub(super) fn refresh_masked_characters(&mut self, events: &[WolfMapEvent]) {
        let mut masked = std::mem::take(&mut self.world.map_info.masked_characters);
        masked.clear();
        masked.extend(
            self.characters_by_id_mut(events)
                .filter(|(_, actor)| actor.mask_enabled)
                .map(|(id, _)| id),
        );
        self.world.map_info.masked_characters = masked;
    }

    /// Every character with the ID command 290 knows it by: the followers (`-3` the first,
    /// down to `-7`), the hero (`-2`) and the map events.
    fn characters_by_id_mut<'a>(
        &'a mut self,
        events: &'a [WolfMapEvent],
    ) -> impl Iterator<Item = (i32, &'a mut EventActor)> {
        let followers = self
            .follower_actors
            .iter_mut()
            .zip(0_i32..)
            .map(|(actor, k)| ((-3_i32).saturating_sub(k), actor));
        let events = events
            .iter()
            .zip(self.actors.iter_mut())
            .filter_map(|(event, actor)| Some((i32::try_from(event.id).ok()?, actor)));
        followers
            .chain(std::iter::once((-2, &mut self.hero)))
            .chain(events)
    }
}

/// The route settings of a command 290 change (types 10..=16, 50 and 51).
pub(super) fn change_settings(actor: &mut EventActor, change: &CharacterChange) {
    match change {
        CharacterChange::Graphic(name) => actor.sprite = Some(name.clone()),
        CharacterChange::Option { option, on } => {
            if *on {
                actor.options |= *option;
            } else {
                actor.options &= !*option;
            }
        }
        CharacterChange::MoveSpeed(speed) => actor.move_speed = *speed,
        CharacterChange::MoveFrequency(frequency) => actor.move_frequency = *frequency,
        CharacterChange::Opacity(opacity) => actor.opacity = *opacity,
        CharacterChange::OverlayLayer { slot, path } => actor.set_overlay_layer(*slot, path),
        CharacterChange::ClearOverlays => actor.clear_overlay_layers(),
        _ => {}
    }
}

/// The body's part of a command 290 change (types 8 and 9) and of the
/// party operation "Warp All Followers to Leader".
pub(super) fn change_body(body: &mut Player, change: &CharacterChange) {
    match change {
        CharacterChange::WalkingPose(on) => body.walking_pose = *on,
        CharacterChange::Facing(facing) => body.facing = *facing,
        CharacterChange::MoveSpeed(speed) => body.move_speed = *speed,
        CharacterChange::WarpFollowers => body.warp_followers_to_leader(),
        CharacterChange::PartySynchro(on) => body.synchro = *on,
        CharacterChange::PartyFollowing(on) => body.following = *on,
        _ => {}
    }
}
