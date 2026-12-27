//! The runner's part of a savestate ([`crate::savestate`]): its sections, in the order
//! [`crate::savestate::tags`] lists them.

use std::collections::BTreeMap;

use super::*;
use crate::character_shadow::low_byte;
use crate::motion_history::MotionHistory;
use crate::savestate::codec::{Persist, Reader, Writer, persist_struct};
use crate::savestate::world as world_state;
use crate::savestate::{
    FrameResolver, StateError, StateFile, read_frame_section, read_section, tags,
};
use crate::system_info::SYSTEM_HERO_SHADOW;

persist_struct!(KeyTracker {
    previous,
    held_frames,
    directions,
    repeat
});

/// The overlay sheets of each of `actors`, in order.
fn overlay_sets(actors: &[EventActor]) -> Vec<BTreeMap<i32, String>> {
    actors
        .iter()
        .map(|actor| actor.overlay_layers().clone())
        .collect()
}

/// Which of `actors` slide past a blocked diagonal, in order.
fn slide_marks(actors: &[EventActor]) -> Vec<bool> {
    actors.iter().map(|actor| actor.diagonal_slide).collect()
}

fn load_slides(
    followers: &mut [EventActor],
    actors: &mut [EventActor],
    r: &mut Reader<'_>,
) -> Result<(), StateError> {
    for slot in [followers, actors] {
        let marks: Vec<bool> = r.load()?;
        for (actor, mark) in slot.iter_mut().zip(marks) {
            actor.diagonal_slide = mark;
        }
    }
    Ok(())
}

fn save_motion(player: &Player, actors: &[EventActor], w: &mut Writer) {
    player.motion.save(w);
    for follower in &player.followers {
        follower.motion.save(w);
    }
    actors
        .iter()
        .map(|actor| actor.body.motion)
        .collect::<Vec<_>>()
        .save(w);
}

fn load_motion(
    player: &mut Player,
    actors: &mut [EventActor],
    r: &mut Reader<'_>,
) -> Result<(), StateError> {
    player.motion = r.load()?;
    for follower in &mut player.followers {
        follower.motion = r.load()?;
    }
    let saved: Vec<MotionHistory> = r.load()?;
    if saved.len() != actors.len() {
        return Err(StateError::Corrupt(
            "the movement histories differ from the map's events",
        ));
    }
    for (actor, motion) in actors.iter_mut().zip(saved) {
        actor.body.motion = motion;
    }
    Ok(())
}

/// The windows of stopped parallel events, when one is open: an answered one leaves nothing.
fn save_left_windows(
    w: &mut Writer,
    common: &Option<EventInterpreter>,
    map: &Option<EventInterpreter>,
) {
    let open = |run: &Option<EventInterpreter>| run.clone().filter(EventInterpreter::has_prompt);
    let (common, map) = (open(common), open(map));
    if common.is_some() || map.is_some() {
        w.section(tags::LEFT_WINDOW, |w| {
            common.save(w);
            map.save(w);
        });
    }
}

impl EventRunner {
    /// Writes the core's sections: the runner's state, its world's and `player`'s.
    pub(crate) fn save_state_sections(&self, player: &Player, w: &mut Writer) {
        // Kept, not saved: the host's settings (set from `Game.dat` at boot), and what the map's
        // data rebuilds (the loop flags, the grid, the pages) or a tick refills (the scratch).
        let Self {
            interpreter,
            world,
            map_id,
            actors,
            parallel,
            parallel_events,
            hero,
            follower_actors,
            hero_full_hitbox: _,
            character_settings: _,
            step_unit: _,
            walk_release_stops: _,
            frame_command_limit: _,
            tile_size: _,
            event_speed_table: _,
            map_loop: _,
            compat: _,
            marks,
            keys,
            read_keys,
            walk_key,
            route_sounds,
            grid: _,
            pages: _,
            scratch: _,
        } = self;
        w.section(tags::VARIABLES, |w| world_state::save_variables(world, w));
        w.section(tags::DATABASES, |w| {
            world_state::save_databases(&world.databases, w);
        });
        w.section(tags::CHARACTERS, |w| {
            map_id.save(w);
            player.save(w);
            actors.save(w);
            hero.save(w);
            follower_actors.save(w);
            marks.save(w);
            route_sounds.save(w);
            world_state::save_characters(world, w);
        });
        w.section(tags::INTERPRETERS, |w| {
            interpreter.save(w);
            parallel.save(w);
            parallel_events.save(w);
            world_state::save_queues(world, w);
        });
        w.section(tags::VISUALS, |w| world_state::save_visuals(world, w));
        w.section(tags::AUDIO_INPUT, |w| {
            keys.save(w);
            read_keys.save(w);
            walk_key.save(w);
            world_state::save_audio_input(world, w);
        });
        w.section(tags::MASKS, |w| {
            world.mask.save(w);
            world.character_masks.save(w);
            world.pictures.mask_flags().save(w);
            hero.mask_enabled.save(w);
            follower_actors
                .iter()
                .map(|actor| actor.mask_enabled)
                .collect::<Vec<_>>()
                .save(w);
            actors
                .iter()
                .map(|actor| actor.mask_enabled)
                .collect::<Vec<_>>()
                .save(w);
        });
        w.section(tags::SHADOWS, |w| world.variables.shadows.save(w));
        w.section(tags::PICTURE_FILTERS, |w| {
            world.pictures.filter_stacks().save(w);
        });
        w.section(tags::MOTION_HISTORY, |w| {
            save_motion(player, actors, w);
        });
        w.section(tags::OVERLAYS, |w| {
            hero.overlay_layers().save(w);
            overlay_sets(follower_actors).save(w);
            overlay_sets(actors).save(w);
        });
        if follower_actors
            .iter()
            .chain(actors)
            .any(|a| a.diagonal_slide)
        {
            w.section(tags::DIAGONAL_SLIDES, |w| {
                slide_marks(follower_actors).save(w);
                slide_marks(actors).save(w);
            });
        }
        if self.interpreter.close_requested() {
            w.section(tags::MESSAGE_CLOSE, |_| {});
        }
        save_left_windows(w, &parallel.left, &parallel_events.left);
    }

    /// Reads the core's sections of `file` into the runner and `player`; `events` are the
    /// events of the state's map.
    pub(crate) fn load_state_sections(
        &mut self,
        file: &StateFile<'_>,
        player: &mut Player,
        events: &[WolfMapEvent],
        resolver: &mut dyn FrameResolver,
    ) -> Result<(), StateError> {
        read_section(file.required(tags::VARIABLES)?, None, |r| {
            world_state::load_variables(&mut self.world, r)
        })?;
        read_section(file.required(tags::DATABASES)?, None, |r| {
            world_state::load_databases(&mut self.world.databases, r)
        })?;
        read_section(file.required(tags::CHARACTERS)?, None, |r| {
            self.load_characters(player, r)
        })?;
        read_frame_section(
            file.required(tags::INTERPRETERS)?,
            file.version,
            resolver,
            |r| self.load_interpreters(r),
        )?;
        read_section(file.required(tags::VISUALS)?, None, |r| {
            world_state::load_visuals(&mut self.world, r)
        })?;
        read_section(file.required(tags::AUDIO_INPUT)?, None, |r| {
            self.load_audio_input(r)
        })?;
        if let Some(body) = file.section(tags::MASKS) {
            read_section(body, None, |r| self.load_masks(r))?;
        } else {
            self.world.mask = crate::screen_mask::MaskState::default();
            self.world.character_masks.clear();
        }
        self.load_optional_looks(file)?;
        if self.actors.len() != events.len() {
            return Err(StateError::Corrupt(
                "the map's events differ from the state's",
            ));
        }
        // After the characters, which load with no history.
        if let Some(body) = file.section(tags::MOTION_HISTORY) {
            read_section(body, None, |r| load_motion(player, &mut self.actors, r))?;
        }
        if let Some(body) = file.section(tags::DIAGONAL_SLIDES) {
            read_section(body, None, |r| {
                load_slides(&mut self.follower_actors, &mut self.actors, r)
            })?;
        }
        // Reset first: a state without the section has no overlays.
        self.restore_overlays(file.section(tags::OVERLAYS))?;
        // After the interpreters, whose message loads with no request.
        if let Some(body) = file.section(tags::MESSAGE_CLOSE) {
            read_section(body, None, |_| Ok(()))?;
            self.interpreter.force_close_message();
        }
        // After the interpreters, which load with none.
        if let Some(body) = file.section(tags::LEFT_WINDOW) {
            read_frame_section(body, file.version, resolver, |r| {
                self.parallel.left = r.load()?;
                self.parallel_events.left = r.load()?;
                Ok(())
            })?;
        }
        self.pages = MapEventPages::of_events(events);
        self.world.map_event_names = events
            .iter()
            .map(|event| (event.id, event.name.as_str().to_owned()))
            .collect();
        self.refresh_map_loop();
        Ok(())
    }

    /// Reads the optional shadow and picture filter sections. A state without them
    /// has the boot shadows and no filters (the loaded pictures start with none).
    fn load_optional_looks(&mut self, file: &StateFile<'_>) -> Result<(), StateError> {
        self.world.variables.shadows = match file.section(tags::SHADOWS) {
            Some(body) => read_section(body, None, |r| r.load())?,
            None => crate::CharacterShadows::default(),
        };
        self.reconcile_hero_shadow();
        // The restored shadows draw at once, not a tick later.
        self.world.variables.latch_shadows();
        if let Some(body) = file.section(tags::PICTURE_FILTERS) {
            let stacks = read_section(body, None, |r| r.load())?;
            self.world.pictures.restore_filter_stacks(stacks);
        }
        Ok(())
    }

    /// A state written while system variable 36 was kept apart from the hero's shadow
    /// holds the shadow in the variable alone: the hero shows its low byte again.
    fn reconcile_hero_shadow(&mut self) {
        let variables = &mut self.world.variables;
        let held = variables.system.get(&SYSTEM_HERO_SHADOW).copied();
        if variables.hero_shadow() == 0 && held.is_some_and(|value| low_byte(value) != 0) {
            variables.sync_hero_shadow_from_system();
            self.hero.shadow = variables.hero_shadow();
        }
    }

    fn load_characters(
        &mut self,
        player: &mut Player,
        r: &mut Reader<'_>,
    ) -> Result<(), StateError> {
        self.map_id = r.load()?;
        *player = r.load()?;
        self.actors = r.load()?;
        self.hero = r.load()?;
        // The hero always slides; the others have their own optional section.
        self.hero.diagonal_slide = true;
        self.follower_actors = r.load()?;
        self.marks = r.load()?;
        self.route_sounds = r.load()?;
        world_state::load_characters(&mut self.world, r)
    }

    fn load_interpreters(&mut self, r: &mut Reader<'_>) -> Result<(), StateError> {
        self.interpreter = r.load()?;
        self.parallel = r.load()?;
        self.parallel_events = r.load()?;
        self.parallel_events.rebind_shared_commands();
        world_state::load_queues(&mut self.world, r)
    }

    /// Puts back the overlay sheets of the optional overlays section; without it every
    /// character has none.
    fn restore_overlays(&mut self, section: Option<&[u8]>) -> Result<(), StateError> {
        let (hero, followers, actors) = match section {
            Some(body) => read_section(body, None, |r| {
                let hero: BTreeMap<i32, String> = r.load()?;
                let followers: Vec<BTreeMap<i32, String>> = r.load()?;
                let actors: Vec<BTreeMap<i32, String>> = r.load()?;
                Ok((hero, followers, actors))
            })?,
            None => Default::default(),
        };
        self.hero.restore_overlay_layers(hero);
        let followers = followers
            .into_iter()
            .chain(std::iter::repeat_with(BTreeMap::new));
        for (actor, layers) in self.follower_actors.iter_mut().zip(followers) {
            actor.restore_overlay_layers(layers);
        }
        let actors = actors
            .into_iter()
            .chain(std::iter::repeat_with(BTreeMap::new));
        for (actor, layers) in self.actors.iter_mut().zip(actors) {
            actor.restore_overlay_layers(layers);
        }
        Ok(())
    }

    /// Reads the masks section: every flag it does not name stays off.
    fn load_masks(&mut self, r: &mut Reader<'_>) -> Result<(), StateError> {
        self.world.mask = r.load()?;
        self.world.character_masks = r.load()?;
        let flags: [Vec<i32>; 3] = r.load()?;
        self.world.pictures.restore_mask_flags(flags);
        self.hero.mask_enabled = r.load()?;
        let followers: Vec<bool> = r.load()?;
        for (actor, on) in self.follower_actors.iter_mut().zip(followers) {
            actor.mask_enabled = on;
        }
        let actors: Vec<bool> = r.load()?;
        for (actor, on) in self.actors.iter_mut().zip(actors) {
            actor.mask_enabled = on;
        }
        Ok(())
    }

    fn load_audio_input(&mut self, r: &mut Reader<'_>) -> Result<(), StateError> {
        self.keys = r.load()?;
        self.read_keys = r.load()?;
        self.walk_key = r.load()?;
        world_state::load_audio_input(&mut self.world, r)
    }
}
