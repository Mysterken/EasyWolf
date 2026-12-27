//! Who stands where: the hero's position, the path entities, the unit occupants and the
//! solid tiles the movement and the route runner test against.

use super::*;
use crate::collision::Mover;

impl EventRunner {
    /// The hero's position in half tiles: its tile, or the tile it is
    /// stepping to (Game.exe moves the position when a step starts).
    pub(super) fn hero_position(player: &Player) -> HalfPoint {
        if player.is_moving {
            player.target_position()
        } else {
            player.position()
        }
    }

    /// Gives the hero and every map event their step for this tick: with
    /// [`StepUnit::Half`], Game.exe's units (the hero's and each
    /// event's, set by the page and route commands 48 / 49), hitbox and
    /// pass-through for its passability test; else whole tiles.
    pub(super) fn apply_step_units(&mut self, player: &mut Player) {
        player.step_units = self.hero.effective_step_units(self.step_unit);
        player.set_follower_spacing(self.world.variables.system_var(SYSTEM_FOLLOWER_SPACING));
        player.full_hitbox = self.hero_full_hitbox;
        for actor in &mut self.actors {
            actor.body.step_units = actor.effective_step_units(self.step_unit);
            actor.body.full_hitbox = actor.has_option(page_options::HITBOX_1X1);
        }
    }

    /// Map event `index` as the path search's obstacle table holds it.
    pub(super) fn path_entity(&self, index: usize, event: &WolfMapEvent) -> Entity {
        let actor = self.actors.get(index);
        let page = self.active_page_at(index, event);
        let at = actor.map_or(HalfPoint::of_tile(event.x, event.y), EventActor::position);
        Entity {
            id: i32::try_from(event.id).unwrap_or(-1),
            half: (at.x, at.y),
            hidden: page.is_none() || actor.is_none_or(EventActor::is_erased),
            pass_through: actor.is_some_and(|a| a.has_option(page_options::PASS_THROUGH)),
            has_graphic: match (actor, page) {
                (Some(actor), Some(page)) => Self::shows_graphic(actor, page),
                (None, Some(page)) => page.has_graphic(),
                _ => false,
            },
            full_hitbox: actor.is_some_and(|a| a.has_option(page_options::HITBOX_1X1)),
            fraction: actor.map_or(0, |a| a.body.pixel.0),
        }
    }

    /// The tiles map event `index` holds for the path search (spec 7.5):
    /// two columns when it stands half a tile off a column, and the row
    /// below (or two rows with the 1x1 hitbox) when it stands half a tile off
    /// a row. Empty for no such event.
    pub fn event_tiles(&self, events: &[WolfMapEvent], index: usize) -> Vec<(i32, i32)> {
        let Some(event) = events.get(index) else {
            return Vec::new();
        };
        find_path::footprint(&self.path_entity(index, event)).collect()
    }

    /// The hero and the map events as the path search's obstacle table
    /// holds them (spec 7.5), at the positions they have now.
    pub(super) fn path_entities(&self, events: &[WolfMapEvent], player: &Player) -> Vec<Entity> {
        let mut entities = Vec::new();
        self.path_entities_into(events, player, &mut entities);
        entities
    }

    /// [`Self::path_entities`] into `entities`, which it empties first.
    pub(super) fn path_entities_into(
        &self,
        events: &[WolfMapEvent],
        player: &Player,
        entities: &mut Vec<Entity>,
    ) {
        let hero = Entity {
            id: find_path::HERO,
            half: {
                let at = Self::hero_position(player);
                (at.x, at.y)
            },
            hidden: false,
            pass_through: self.hero.has_option(page_options::PASS_THROUGH),
            has_graphic: true,
            full_hitbox: self.hero_full_hitbox,
            fraction: player.pixel.0,
        };
        entities.clear();
        entities.push(hero);
        entities.extend(
            events
                .iter()
                .enumerate()
                .map(|(index, event)| self.path_entity(index, event)),
        );
    }

    /// The characters Game.exe tests a step against with half-tile
    /// movement: every map event but `except` showing a page,
    /// neither erased nor passing through, at its position; and the hero
    /// when `hero` is given. A character midway through a step holds both
    /// where it started and where it is going, so a path never leads into
    /// the back of one.
    pub(super) fn unit_occupants(
        &self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        hero: Option<&Player>,
    ) -> Vec<Occupant> {
        let mut occupants = Vec::new();
        self.unit_occupants_into(events, except, hero, &mut occupants);
        occupants
    }

    /// [`Self::unit_occupants`] into `occupants`, which it empties first.
    pub(super) fn unit_occupants_into(
        &self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        hero: Option<&Player>,
        occupants: &mut Vec<Occupant>,
    ) {
        occupants.clear();
        for index in (0..events.len()).filter(|&index| Some(index) != except) {
            let (Some(page), Some(actor)) = (
                events
                    .get(index)
                    .and_then(|event| self.active_page_at(index, event)),
                self.actors.get(index),
            ) else {
                continue;
            };
            if actor.is_erased() || actor.has_option(page_options::PASS_THROUGH) {
                continue;
            }
            let held = Occupant {
                at: actor.shifted_point(actor.body.position()),
                full_hitbox: actor.has_option(page_options::HITBOX_1X1),
                has_graphic: Self::shows_graphic(actor, page),
                is_hero: false,
            };
            occupants.push(held);
            if actor.body.is_moving {
                occupants.push(Occupant {
                    at: actor.shifted_point(actor.body.target_position()),
                    ..held
                });
            }
        }
        if let Some(player) = hero
            && !self.hero.has_option(page_options::PASS_THROUGH)
        {
            let held = Occupant {
                at: player.position(),
                full_hitbox: self.hero_full_hitbox,
                has_graphic: true,
                is_hero: true,
            };
            occupants.push(held);
            if player.is_moving {
                occupants.push(Occupant {
                    at: player.target_position(),
                    ..held
                });
            }
        }
        self.add_edge_occupants(occupants);
    }

    /// For a game whose map edges wrap on every side, lists each of `occupants` again where
    /// it is also in the way across the map ([`crate::collision::edge_places`]).
    fn add_edge_occupants(&self, occupants: &mut Vec<Occupant>) {
        if !self.compat.event_edges_wrap_every_side {
            return;
        }
        let size = self.world.map_info.size;
        for index in 0..occupants.len() {
            let Some(held) = occupants.get(index).copied() else {
                break;
            };
            let across = crate::collision::edge_places(held.at, size, self.map_loop, true).skip(1);
            occupants.extend(across.map(|at| Occupant { at, ..held }));
        }
    }

    /// Runs `step` with the occupants [`Self::unit_occupants_into`] lists, held in the runner's
    /// scratch buffer so that a tick takes no allocation for them.
    pub(super) fn with_unit_occupants<R>(
        &mut self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        hero: Option<&Player>,
        step: impl FnOnce(&mut Self, &[Occupant]) -> R,
    ) -> R {
        let mut occupants = std::mem::take(&mut self.scratch.occupants);
        self.unit_occupants_into(events, except, hero, &mut occupants);
        let result = step(self, &occupants);
        self.scratch.occupants = occupants;
        result
    }

    /// Runs `step` with the tiles [`Self::solid_tiles_into`] lists for `except`, then `extra`,
    /// held in the runner's scratch buffer.
    pub(super) fn with_solid_tiles<R>(
        &mut self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        mover: (HalfPoint, bool),
        extra: &[(i32, i32)],
        step: impl FnOnce(&mut Self, &[(i32, i32)]) -> R,
    ) -> R {
        let mut tiles = std::mem::take(&mut self.scratch.tiles);
        self.solid_tiles_into(events, except, mover, &mut tiles);
        tiles.extend_from_slice(extra);
        let result = step(self, &tiles);
        self.scratch.tiles = tiles;
        result
    }

    /// Whether `actor` shows a graphic for `page`: a tile chip or a sheet
    /// (the page's, or route command 44's).
    pub(super) fn shows_graphic(actor: &EventActor, page: &WolfEventPage) -> bool {
        actor.shows_graphic(page)
    }

    /// Event `index` as the trigger checks see it, when its active page's
    /// trigger is one of `triggers`, it is not jumping and
    /// it has an actor; with the page's trigger.
    pub(super) fn trigger_body(
        &self,
        events: &[WolfMapEvent],
        index: usize,
        triggers: &[u8],
    ) -> Option<(EventBody, u8)> {
        let page = self.active_page_at(index, events.get(index)?)?;
        let actor = self.actors.get(index)?;
        (triggers.contains(&page.trigger_type) && !actor.is_jumping() && !actor.is_erasing())
            .then(|| (EventBody::new(actor.position(), page), page.trigger_type))
    }

    /// The characters running a forced route.
    pub(super) fn routes_running_into(
        &self,
        events: &[WolfMapEvent],
        running: &mut Vec<RouteTarget>,
    ) {
        let hero = self.hero.has_forced_route().then_some(RouteTarget::Hero);
        let followers = self
            .follower_actors
            .iter()
            .enumerate()
            .filter(|(_, actor)| actor.has_forced_route())
            .map(|(k, _)| RouteTarget::Follower(k));
        let events = self
            .actors
            .iter()
            .zip(events)
            .filter(|(actor, _)| actor.has_forced_route())
            .map(|(_, event)| RouteTarget::Event(event.id));
        running.clear();
        running.extend(hero.into_iter().chain(followers).chain(events));
    }

    /// Tiles of the events the player cannot walk through: those whose
    /// active page shows a graphic (a character sheet or a tile chip) and is
    /// not "Pass-Through", where they stand and where they are stepping to.
    /// Events with no graphic are walked over.
    pub fn solid_event_tiles(&self, events: &[WolfMapEvent]) -> Vec<(i32, i32)> {
        let mut tiles = Vec::new();
        let hero = (HalfPoint::of_tile(0, 0), self.hero_full_hitbox);
        self.solid_tiles_into(events, None, hero, &mut tiles);
        tiles
    }

    /// [`Self::solid_event_tiles`] without event `except`, into `tiles`, which it empties first.
    pub(super) fn solid_tiles_into(
        &self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        (at, full_hitbox): (HalfPoint, bool),
        tiles: &mut Vec<(i32, i32)>,
    ) {
        tiles.clear();
        let off = (
            at.x.rem_euclid(UNITS_PER_TILE),
            at.y.rem_euclid(UNITS_PER_TILE),
        );
        let mover = Mover {
            units: StepUnit::Whole.units(),
            full_hitbox,
        };
        for (index, event) in events.iter().enumerate() {
            let Some(page) = self
                .active_page_at(index, event)
                .filter(|_| Some(index) != except)
            else {
                continue;
            };
            match self.actors.get(index) {
                // As the half-tile test reads it: an event placed half a tile
                // off lies over other tiles than the one it was put on.
                Some(actor) if actor.is_solid(page) => {
                    let held = Occupant {
                        at: actor.position(),
                        full_hitbox: actor.has_option(page_options::HITBOX_1X1),
                        has_graphic: true,
                        is_hero: false,
                    };
                    tiles.extend(held.covered_tiles(off, mover));
                }
                Some(_) => {}
                None if page.has_graphic() && !page.has_option(page_options::PASS_THROUGH) => {
                    tiles.push((event.x, event.y));
                }
                None => {}
            }
        }
    }
}
