//! What a frame drawn between two game ticks shows.
//!
//! The game moves in ticks. Each tick is captured as a [`TickSnapshot`], and a frame drawn part
//! of the way to the next tick shows the positions part of the way from the one before. On top of
//! that the drawn camera may ease behind the game's ([`SmoothCamera`]). All of it is only what is
//! drawn: the camera, the characters and the pictures the game holds are never written.

mod repeated_frames;

use super::*;
use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, Pictures};

/// A move of more than this many tiles in one tick is a jump, drawn at once.
const JUMP_TILES: f32 = 2.5;

/// The natural frequency of the camera spring, in radians a second.
const SUBTLE_OMEGA: f32 = 20.0;
const SMOOTH_OMEGA: f32 = 12.5;

/// The longest time one frame moves the camera spring on, in seconds.
const MAX_SPRING_STEP: f32 = 0.05;

/// The camera spring is at rest this close to its target, in pixels and pixels a second.
const SETTLED_DISTANCE: f32 = 1e-3;
const SETTLED_SPEED: f32 = 1e-2;

/// A character's world position and the height it is drawn above it.
type Pose = (f32, f32, f32);

/// The parts of a picture's look that move between two ticks.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PicturePose {
    x: f32,
    y: f32,
    zoom_x: f32,
    zoom_y: f32,
    angle: f32,
    opacity: f32,
    /// Set in map coordinates, so it scrolls with the map.
    map_scroll: bool,
    /// A move, fade or erase of the game's own is under way.
    moving: bool,
}

impl PicturePose {
    /// Whether a frame between `self` and `other` would look unlike either: a picture nothing
    /// shows in both has no look to differ.
    fn looks_unlike(&self, other: &Self) -> bool {
        let look = |pose: &Self| {
            (
                pose.x,
                pose.y,
                pose.zoom_x,
                pose.zoom_y,
                pose.angle,
                pose.opacity,
            )
        };
        (self.opacity > 0.0 || other.opacity > 0.0) && look(self) != look(other)
    }
}

/// What one tick left to be seen.
#[derive(Debug, Clone, Default, PartialEq)]
struct TickSnapshot {
    /// The map, how often the hero was moved by a transfer and how often the game went back to
    /// its title: positions on two sides of a change of any of them are unrelated.
    epoch: (u32, u64, u32),
    tick: u64,
    /// The followed and scrolled camera, without the screen shake.
    camera: (f32, f32),
    hero: Pose,
    followers: [Pose; FOLLOWER_COUNT],
    /// By the event's index on the map; `None` for an event with no character.
    events: Vec<Option<Pose>>,
    panorama_accum: (f32, f32),
    /// The fog's scroll in pixels, fraction kept.
    fog_offset: (f32, f32),
    pictures: HashMap<i32, PicturePose>,
}

impl TickSnapshot {
    /// Whether anything is somewhere else in `other`.
    fn differs_in_view(&self, other: &Self) -> bool {
        self.camera != other.camera
            || self.hero != other.hero
            || self.followers != other.followers
            || self.events != other.events
            || self.panorama_accum != other.panorama_accum
            || self.fog_offset != other.fog_offset
            || self.pictures.iter().any(|(id, pose)| {
                other
                    .pictures
                    .get(id)
                    .is_some_and(|other| pose.looks_unlike(other))
            })
    }
}

/// A critically damped spring the drawn camera follows the game's camera with.
#[derive(Debug, Default)]
struct SmoothCamera {
    /// `None` until a first frame has placed it.
    position: Option<(f32, f32)>,
    velocity: (f32, f32),
    target: (f32, f32),
}

impl SmoothCamera {
    /// Puts the camera on `target`, at rest.
    fn snap(&mut self, target: (f32, f32)) {
        self.position = Some(target);
        self.velocity = (0.0, 0.0);
        self.target = target;
    }

    /// Moves the camera `dt` seconds towards `target` and returns where it is. On an axis that
    /// wraps (`span` above 0, the map's size) it takes the short way round.
    fn step(&mut self, target: (f32, f32), omega: f32, dt: f32, span: (f32, f32)) -> (f32, f32) {
        let Some(position) = self.position else {
            self.snap(target);
            return target;
        };
        let decay = (-omega * dt).exp();
        let axis = |position: f32, velocity: f32, target: f32, span: f32| {
            let distance = shortest(position - target, span);
            let drive = velocity + omega * distance;
            (
                target + (distance + drive * dt) * decay,
                (velocity - drive * omega * dt) * decay,
            )
        };
        let x = axis(position.0, self.velocity.0, target.0, span.0);
        let y = axis(position.1, self.velocity.1, target.1, span.1);
        self.position = Some((x.0, y.0));
        self.velocity = (x.1, y.1);
        self.target = target;
        if self.is_settled() {
            self.snap(target);
        }
        self.position.unwrap_or(target)
    }

    /// Stops the camera at `bounded` on each axis the map's edge holds it back on.
    fn hold_inside(&mut self, bounded: (f32, f32)) {
        let Some(position) = &mut self.position else {
            return;
        };
        if (position.0 - bounded.0).abs() > SETTLED_DISTANCE {
            position.0 = bounded.0;
            self.velocity.0 = 0.0;
        }
        if (position.1 - bounded.1).abs() > SETTLED_DISTANCE {
            position.1 = bounded.1;
            self.velocity.1 = 0.0;
        }
    }

    /// Whether the camera has arrived and stopped.
    fn is_settled(&self) -> bool {
        self.position.is_none_or(|(x, y)| {
            (x - self.target.0).abs() < SETTLED_DISTANCE
                && (y - self.target.1).abs() < SETTLED_DISTANCE
                && self.velocity.0.abs() < SETTLED_SPEED
                && self.velocity.1.abs() < SETTLED_SPEED
        })
    }
}

/// How the frame being drawn differs from the game's state.
#[derive(Debug)]
struct ShownFrame {
    camera: Camera2D,
    /// Added to each character's position; `None` for the ones that stand where they are.
    hero: Pose,
    followers: [Pose; FOLLOWER_COUNT],
    /// By event ID.
    events: HashMap<u32, Pose>,
    panorama_accum: (f32, f32),
    /// The fog's scroll in pixels, fraction kept.
    fog_offset: (f32, f32),
    /// A copy of the pictures with the moving ones part of the way; `None` when none is.
    pictures: Option<Pictures>,
}

/// The host's memory of the last two ticks and of the drawn camera.
#[derive(Debug, Default)]
pub(super) struct MotionState {
    /// Tells repeated CPU frames ([`EngineHost::set_repeated_frames_detected`]); `None` when
    /// off.
    pub(super) repeated: Option<repeated_frames::RepeatedFrames>,
    previous: TickSnapshot,
    current: TickSnapshot,
    /// [`Self::current`] holds a tick.
    captured: bool,
    /// Counts the transfers of the hero.
    transfer_epoch: u64,
    /// A camera write placed the camera during the tick under way.
    camera_placed: bool,
    /// The camera jumped since the last frame drawn.
    camera_jumped: bool,
    smoother: SmoothCamera,
    /// Set only while a frame that differs from the game's state is drawn.
    shown: Option<Box<ShownFrame>>,
    /// How far the smoothed camera of the last frame was from the game's.
    smoothing_offset: (f32, f32),
    /// The size of the surface the last frame was asked to be shown on.
    output_size: Option<(u32, u32)>,
}

impl MotionState {
    /// The pictures the frame being drawn shows, `live` being the game's.
    pub(super) fn pictures<'a>(&'a self, live: &'a Pictures) -> &'a Pictures {
        self.shown
            .as_deref()
            .and_then(|shown| shown.pictures.as_ref())
            .unwrap_or(live)
    }

    /// The game was put at another moment: no frame leads from the old one to it.
    pub(super) fn forget(&mut self) {
        self.captured = false;
        self.camera_placed = false;
        self.camera_jumped = true;
        self.smoothing_offset = (0.0, 0.0);
    }

    /// The hero was moved by a transfer: nothing before it leads up to what follows.
    pub(super) fn transferred(&mut self) {
        self.transfer_epoch = self.transfer_epoch.wrapping_add(1);
    }

    /// A camera variable placed the camera.
    pub(super) fn camera_was_placed(&mut self) {
        self.camera_placed = true;
    }

    /// Nothing moves until the next tick that runs: the game holds still.
    pub(super) fn hold(&mut self) {
        if self.captured {
            self.previous.clone_from(&self.current);
        }
    }

    /// How far the camera on screen is from the game's because of camera smoothing.
    pub(super) fn smoothing_offset(&self) -> (f32, f32) {
        self.smoothing_offset
    }
}

/// `delta` taken the short way round an axis of `span` pixels; `delta` itself on an axis that
/// does not wrap (`span` 0).
fn shortest(delta: f32, span: f32) -> f32 {
    if span > 0.0 {
        delta - (delta / span).round() * span
    } else {
        delta
    }
}

/// What to add to the position `to` to show it `back` of the way (0.0 to 1.0) back to `from`.
fn lag(from: f32, to: f32, back: f32, span: f32) -> f32 {
    -shortest(to - from, span) * back
}

fn lag_pose(from: Pose, to: Pose, back: f32, span: (f32, f32)) -> Pose {
    (
        lag(from.0, to.0, back, span.0),
        lag(from.1, to.1, back, span.1),
        lag(from.2, to.2, back, 0.0),
    )
}

/// Whether going from `from` to `to` in one tick is a jump.
fn jumps(from: (f32, f32), to: (f32, f32), span: (f32, f32), limit: f32) -> bool {
    shortest(to.0 - from.0, span.0).abs() > limit || shortest(to.1 - from.1, span.1).abs() > limit
}

/// Makes `from` equal to `to` wherever a character, the camera or a picture jumped or has no
/// relation to where it was, so it is not drawn in between. Returns whether the camera did.
fn settle_jumps(
    from: &mut TickSnapshot,
    to: &TickSnapshot,
    span: (f32, f32),
    limit: f32,
    camera_placed: bool,
) -> bool {
    if from.epoch != to.epoch {
        from.clone_from(to);
        return true;
    }
    let pose_jumps =
        |a: Pose, b: Pose| jumps((a.0, a.1), (b.0, b.1), span, limit) || (b.2 - a.2).abs() > limit;
    let hero_jumped = pose_jumps(from.hero, to.hero);
    if hero_jumped {
        from.hero = to.hero;
    }
    for (from, &to) in from.followers.iter_mut().zip(&to.followers) {
        if pose_jumps(*from, to) {
            *from = to;
        }
    }
    for (from, &to) in from.events.iter_mut().zip(&to.events) {
        if let (Some(a), Some(b)) = (*from, to)
            && pose_jumps(a, b)
        {
            *from = to;
        }
    }
    if jumps(from.panorama_accum, to.panorama_accum, (0.0, 0.0), limit) {
        from.panorama_accum = to.panorama_accum;
    }
    if jumps(from.fog_offset, to.fog_offset, (0.0, 0.0), limit) {
        from.fog_offset = to.fog_offset;
    }
    for (id, pose) in &to.pictures {
        let Some(before) = from.pictures.get_mut(id) else {
            continue;
        };
        // A picture the game is moving may well cross the screen in a few ticks.
        let jumped = !(before.moving || pose.moving)
            && jumps((before.x, before.y), (pose.x, pose.y), (0.0, 0.0), limit);
        if jumped || before.map_scroll != pose.map_scroll {
            *before = *pose;
        }
    }
    let camera_jumped = camera_placed || hero_jumped || jumps(from.camera, to.camera, span, limit);
    if camera_jumped {
        from.camera = to.camera;
    }
    camera_jumped
}

/// A copy of `live` with every picture that moved between the two ticks put `back` of the way
/// back, or `None` when none has to be.
fn pictures_between(
    live: &Pictures,
    from: &HashMap<i32, PicturePose>,
    to: &HashMap<i32, PicturePose>,
    back: f32,
) -> Option<Pictures> {
    let mut shown: Option<Pictures> = None;
    for (id, picture) in live.iter() {
        let (Some(from), Some(to)) = (from.get(&id), to.get(&id)) else {
            continue;
        };
        let look = picture.look;
        let between = |current: i32, from: f32, to: f32| {
            current.saturating_add(round(lag(from, to, back, 0.0)))
        };
        let x = between(look.x, from.x, to.x);
        let y = between(look.y, from.y, to.y);
        let zoom_width = between(look.zoom_width, from.zoom_x, to.zoom_x);
        let zoom_height = between(look.zoom_height, from.zoom_y, to.zoom_y);
        let angle = between(look.angle, from.angle, to.angle);
        let opacity = between(look.opacity, from.opacity, to.opacity);
        if (x, y, zoom_width, zoom_height, angle, opacity)
            == (
                look.x,
                look.y,
                look.zoom_width,
                look.zoom_height,
                look.angle,
                look.opacity,
            )
        {
            continue;
        }
        // Every part of the look is named: one left out would go to the end of the picture's
        // motion instead of staying. A free transform keeps the corners it has.
        let change = PictureChange {
            x: Some(x),
            y: Some(y),
            zoom_width: Some(zoom_width),
            zoom_height: Some(zoom_height),
            angle: Some(angle),
            opacity: Some(opacity),
            color: Some(look.color),
            free_transform: look.free_transform,
            preserve_link: true,
            ..PictureChange::default()
        };
        shown
            .get_or_insert_with(|| live.clone())
            .apply(PictureCommand {
                ids: (id, id),
                delay: 0,
                action: PictureAction::Move(change),
            });
    }
    shown
}

/// Moves the screen pictures placed from a position on the map by as far as the drawn camera
/// is from the game's (`offset`), so they stay on what they were placed on. `shown` is the copy
/// of `live` the frame shows, made here if a picture has to move and there is none yet.
fn follow_drawn_camera(live: &Pictures, shown: &mut Option<Pictures>, offset: (f32, f32)) {
    if offset == (0.0, 0.0) {
        return;
    }
    for (id, picture) in live.iter() {
        let (x, y) = picture.screen_camera_axes;
        // A picture that scrolls with the map is drawn through the camera already.
        if picture.link_to_scroll || (x, y) == (0, 0) {
            continue;
        }
        let dx = round(-offset.0 * f32::from(x));
        let dy = round(-offset.1 * f32::from(y));
        if (dx, dy) != (0, 0) {
            shown
                .get_or_insert_with(|| live.clone())
                .shift_look(id, dx, dy);
        }
    }
}

/// The fog's scroll in pixels: its output counts eighths.
#[allow(clippy::cast_precision_loss)]
fn fog_pixels(fog: &FogLayer) -> (f32, f32) {
    let (x, y) = fog.output();
    (x as f32 / 8.0, y as f32 / 8.0)
}

#[allow(clippy::cast_possible_truncation)]
fn floor(value: f32) -> i32 {
    value.floor() as i32
}

/// `value` as whole pixels (or percent, degrees).
#[allow(clippy::cast_possible_truncation)]
fn round(value: f32) -> i32 {
    value.round() as i32
}

impl EngineHost {
    /// The camera the frame being drawn is seen with.
    pub(super) fn view_camera(&self) -> &Camera2D {
        self.motion
            .shown
            .as_deref()
            .map_or(&self.camera, |shown| &shown.camera)
    }

    /// The panorama's scroll as the frame being drawn shows it.
    pub(super) fn view_panorama_accum(&self) -> (f32, f32) {
        self.motion
            .shown
            .as_deref()
            .map_or(self.panorama_accum, |shown| shown.panorama_accum)
    }

    /// The fog's pixel shift as the frame being drawn shows it.
    pub(super) fn view_fog_shift(&self) -> (i32, i32) {
        let (x, y) = self.view_fog_offset();
        (floor(x), floor(y))
    }

    /// The fog's scroll in pixels as the frame being drawn shows it, fraction kept.
    pub(super) fn view_fog_offset(&self) -> (f32, f32) {
        self.motion
            .shown
            .as_deref()
            .map_or_else(|| fog_pixels(&self.fog), |shown| shown.fog_offset)
    }

    /// [`Self::collect_world_entities`], with the characters where the frame being drawn shows
    /// them.
    pub(super) fn collect_presented_entities<'a>(
        &'a self,
        entities: &mut Vec<RenderEntity<'a>>,
        owners: &mut Vec<RouteTarget>,
    ) {
        self.collect_world_entities(entities, owners);
        let Some(shown) = self.motion.shown.as_deref() else {
            return;
        };
        for (entity, owner) in entities.iter_mut().zip(owners.iter()) {
            let (dx, dy, lift) = match *owner {
                RouteTarget::Hero => shown.hero,
                RouteTarget::Follower(slot) => {
                    shown.followers.get(slot).copied().unwrap_or_default()
                }
                RouteTarget::Event(id) => shown.events.get(&id).copied().unwrap_or_default(),
            };
            entity.world_x += dx;
            entity.world_y += dy;
            entity.lift += lift;
        }
        // The drawn camera may look past an edge the game's does not.
        let loops = self.events.map_loop;
        if loops.0 || loops.1 {
            wolf_render::wrap_into_view(entities, &shown.camera, self.map_pixels(), loops);
        }
    }

    /// [`Self::place_attached_pictures`], on the characters and pictures as the frame being
    /// drawn shows them.
    pub(super) fn place_presented_attached_pictures(&mut self, camera: &Camera2D) {
        if self.motion.shown.is_none() || self.events.world.pictures.attachments().is_empty() {
            self.place_attached_pictures(camera);
            return;
        }
        let mut entities = render::recycle(std::mem::take(&mut self.entity_scratch));
        let mut owners = std::mem::take(&mut self.owner_scratch);
        self.collect_presented_entities(&mut entities, &mut owners);
        let zoom = &self.events.world.map_zoom;
        let placed = AttachedPictures::place(
            self.motion.pictures(&self.events.world.pictures),
            &entities,
            &owners,
            &AttachView {
                camera,
                tile_size: self.tile_size,
                zoom: (zoom.center(), zoom.percent()),
            },
        );
        let entities = render::recycle(entities);
        owners.clear();
        self.entity_scratch = entities;
        self.owner_scratch = owners;
        self.attached_pictures = placed;
    }

    fn map_pixels(&self) -> (f32, f32) {
        let tile = self.tile_size as f32;
        (self.map.width as f32 * tile, self.map.height as f32 * tile)
    }

    /// The map's size on each axis that wraps, 0 on one that does not.
    fn wrap_span(&self) -> (f32, f32) {
        let (width, height) = self.map_pixels();
        let loops = self.events.map_loop;
        (
            if loops.0 { width } else { 0.0 },
            if loops.1 { height } else { 0.0 },
        )
    }

    fn motion_epoch(&self) -> (u32, u64, u32) {
        (
            self.events.map_id,
            self.motion.transfer_epoch,
            self.title_returns,
        )
    }

    fn hero_pose(&self) -> Pose {
        let tile = self.tile_size as f32;
        let tile_px = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        let (x, y) = self.player.render_position(tile);
        #[allow(clippy::cast_precision_loss)]
        let lift = self.events.hero.lift(tile_px) as f32;
        (x, y, lift)
    }

    /// Writes the game's state as it is now into `snapshot`, reusing its allocations.
    fn capture_snapshot(&self, snapshot: &mut TickSnapshot) {
        let tile = self.tile_size as f32;
        let tile_px = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        snapshot.epoch = self.motion_epoch();
        snapshot.tick = self.tick_count;
        snapshot.camera = (self.camera.x, self.camera.y);
        snapshot.hero = self.hero_pose();
        snapshot.followers = std::array::from_fn(|slot| {
            self.player
                .followers
                .get(slot)
                .map_or((0.0, 0.0, 0.0), |follower| {
                    let (x, y) = follower.render_position(tile);
                    (x, y, 0.0)
                })
        });
        snapshot.events.clear();
        snapshot
            .events
            .extend((0..self.map.events.len()).map(|index| {
                let actor = self.events.actors.get(index)?;
                if actor.is_erased() {
                    return None;
                }
                let (x, y) = actor.render_position(tile);
                #[allow(clippy::cast_precision_loss)]
                let lift = actor.lift(tile_px) as f32;
                Some((x, y, lift))
            }));
        snapshot.panorama_accum = self.panorama_accum;
        snapshot.fog_offset = fog_pixels(&self.fog);
        snapshot.pictures.clear();
        #[allow(clippy::cast_precision_loss)]
        snapshot
            .pictures
            .extend(self.events.world.pictures.iter().map(|(id, picture)| {
                let look = picture.look;
                let pose = PicturePose {
                    x: look.x as f32,
                    y: look.y as f32,
                    zoom_x: look.zoom_width as f32,
                    zoom_y: look.zoom_height as f32,
                    angle: look.angle as f32,
                    opacity: look.opacity as f32,
                    map_scroll: picture.link_to_scroll,
                    moving: picture.is_moving(),
                };
                (id, pose)
            }));
    }

    /// Whether `snapshot` still is the game's state. It is not after anything but a tick
    /// changed the game: a loaded state, a transfer a tool made, a resized view.
    fn is_current(&self, snapshot: &TickSnapshot) -> bool {
        snapshot.tick == self.tick_count
            && snapshot.epoch == self.motion_epoch()
            && snapshot.camera == (self.camera.x, self.camera.y)
            && snapshot.hero == self.hero_pose()
            && snapshot.panorama_accum == self.panorama_accum
    }

    fn wants_snapshots(&self) -> bool {
        self.frame_interpolation || self.camera_smoothing != CameraSmoothing::Off
    }

    /// Keeps the state a tick starts from. Called before the tick changes anything.
    pub(super) fn begin_motion_tick(&mut self) {
        self.motion.camera_placed = false;
        if !self.wants_snapshots() {
            self.motion.captured = false;
            return;
        }
        if self.motion.captured && self.is_current(&self.motion.current) {
            std::mem::swap(&mut self.motion.previous, &mut self.motion.current);
        } else {
            let mut previous = std::mem::take(&mut self.motion.previous);
            self.capture_snapshot(&mut previous);
            self.motion.previous = previous;
            self.motion.camera_jumped = true;
        }
    }

    /// Keeps the state the tick ended in, and finds what jumped during it.
    pub(super) fn end_motion_tick(&mut self) {
        if !self.wants_snapshots() {
            return;
        }
        let mut current = std::mem::take(&mut self.motion.current);
        self.capture_snapshot(&mut current);
        let span = self.wrap_span();
        let limit = self.tile_size as f32 * JUMP_TILES;
        let motion = &mut self.motion;
        motion.camera_jumped |= settle_jumps(
            &mut motion.previous,
            &current,
            span,
            limit,
            motion.camera_placed,
        );
        if motion.camera_jumped {
            // What the last frame showed says nothing about where a tap lands now.
            motion.smoothing_offset = (0.0, 0.0);
        }
        motion.current = current;
        motion.captured = true;
    }

    /// Sets up what the next frame shows: `alpha` of the way from the tick before to the last
    /// one, with the camera eased on by `render_dt`. [`Self::finish_presentation`] ends it.
    pub(super) fn prepare_presentation(
        &mut self,
        alpha: f32,
        render_dt: Duration,
        output_size: Option<(u32, u32)>,
    ) {
        self.motion.output_size = output_size;
        let live = self.motion.captured && self.is_current(&self.motion.current);
        let back = if live && self.frame_interpolation && alpha.is_finite() {
            1.0 - alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let span = self.wrap_span();
        let (from, to) = (&self.motion.previous, &self.motion.current);
        let target = (
            self.camera.x + lag(from.camera.0, to.camera.0, back, span.0),
            self.camera.y + lag(from.camera.1, to.camera.1, back, span.1),
        );
        let jumped = std::mem::take(&mut self.motion.camera_jumped) || !live;
        let camera = self.eased_camera(target, render_dt, jumped);

        let (from, to) = (&self.motion.previous, &self.motion.current);
        let still = (0.0, 0.0, 0.0);
        let (mut hero, mut followers) = (still, [still; FOLLOWER_COUNT]);
        let mut events = HashMap::new();
        let mut panorama_accum = self.panorama_accum;
        let mut fog_offset = fog_pixels(&self.fog);
        let mut pictures = None;
        if back > 0.0 {
            hero = lag_pose(from.hero, to.hero, back, span);
            followers = std::array::from_fn(|slot| {
                lag_pose(from.followers[slot], to.followers[slot], back, span)
            });
            events = self
                .map
                .events
                .iter()
                .zip(from.events.iter().zip(&to.events))
                .filter_map(|(event, (&from, &to))| {
                    let offset = lag_pose(from?, to?, back, span);
                    (offset != still).then_some((event.id, offset))
                })
                .collect();
            panorama_accum.0 += lag(from.panorama_accum.0, to.panorama_accum.0, back, 0.0);
            panorama_accum.1 += lag(from.panorama_accum.1, to.panorama_accum.1, back, 0.0);
            if from.fog_offset != to.fog_offset {
                let shown = |from: f32, to: f32| to + lag(from, to, back, 0.0);
                fog_offset = (
                    shown(from.fog_offset.0, to.fog_offset.0),
                    shown(from.fog_offset.1, to.fog_offset.1),
                );
            }
            pictures = pictures_between(
                &self.events.world.pictures,
                &from.pictures,
                &to.pictures,
                back,
            );
        }
        follow_drawn_camera(
            &self.events.world.pictures,
            &mut pictures,
            self.motion.smoothing_offset,
        );

        let differs = camera != (self.camera.x, self.camera.y)
            || hero != still
            || followers != [still; FOLLOWER_COUNT]
            || !events.is_empty()
            || panorama_accum != self.panorama_accum
            || fog_offset != fog_pixels(&self.fog)
            || pictures.is_some();
        self.motion.shown = differs.then(|| {
            Box::new(ShownFrame {
                camera: Camera2D {
                    x: camera.0,
                    y: camera.1,
                    ..self.camera.clone()
                },
                hero,
                followers,
                events,
                panorama_accum,
                fog_offset,
                pictures,
            })
        });
    }

    /// The camera drawn when the game's, between ticks, is at `target`.
    fn eased_camera(
        &mut self,
        target: (f32, f32),
        render_dt: Duration,
        jumped: bool,
    ) -> (f32, f32) {
        let omega = match self.camera_smoothing {
            CameraSmoothing::Off => None,
            CameraSmoothing::Subtle => Some(SUBTLE_OMEGA),
            CameraSmoothing::Smooth => Some(SMOOTH_OMEGA),
        };
        let Some(omega) = omega.filter(|_| !jumped) else {
            self.motion.smoother.snap(target);
            self.motion.smoothing_offset = (0.0, 0.0);
            return target;
        };
        let dt = render_dt.as_secs_f32().clamp(0.0, MAX_SPRING_STEP);
        let span = self.wrap_span();
        let eased = self.motion.smoother.step(target, omega, dt, span);
        // Kept on the map like the game's camera. An axis the game's own camera is off the
        // map on is left alone.
        let bounded = self.clamp_camera(eased);
        let bounded_target = self.clamp_camera(target);
        let axis = |eased: f32, bounded: f32, target: f32, bounded_target: f32| {
            if (target - bounded_target).abs() < SETTLED_DISTANCE {
                bounded
            } else {
                eased
            }
        };
        let camera = (
            axis(eased.0, bounded.0, target.0, bounded_target.0),
            axis(eased.1, bounded.1, target.1, bounded_target.1),
        );
        self.motion.smoother.hold_inside(camera);
        self.motion.smoothing_offset = (
            shortest(camera.0 - target.0, span.0),
            shortest(camera.1 - target.1, span.1),
        );
        camera
    }

    /// Ends the frame [`Self::prepare_presentation`] set up: what reads the host after it sees
    /// the game's state again.
    pub(super) fn finish_presentation(&mut self) {
        self.motion.shown = None;
    }

    /// The `output_size` the last [`Self::render_frame_at`] was given.
    #[cfg(any(feature = "gpu", test))]
    pub(crate) fn output_size(&self) -> Option<(u32, u32)> {
        self.motion.output_size
    }

    /// Whether frames drawn before the next tick would differ from the last one, so a front end
    /// on a display faster than the game should go on drawing: something is part of the way from
    /// one place to another, or the camera is still easing. A video, a choice list, the tap ring
    /// and a screen transition only change on a tick, so they ask for nothing by themselves.
    /// Always `false` with [`EngineHost::frame_interpolation`] off.
    pub fn has_visual_motion(&self) -> bool {
        if !self.frame_interpolation {
            return false;
        }
        let motion = &self.motion;
        let moving = motion.captured
            && self.is_current(&motion.current)
            && motion.previous.differs_in_view(&motion.current);
        let easing = self.camera_smoothing != CameraSmoothing::Off && !motion.smoother.is_settled();
        moving || easing
    }
}

impl EngineHost {
    /// Keeps [`Self::boot_veil`]: on for the tick of a load on the first tick, then until the fade
    /// has ended and the game has put up its own screen, at most [`BOOT_VEIL_MAX_TICKS`] ticks in.
    ///
    /// An autorun event still running on the first tick over an empty picture list (a title built
    /// by the map's own autorun) also raises it, and lowers it as soon as the game shows a
    /// picture, opens a message, choice or input box, transfers, or the autorun ends.
    pub(super) fn update_boot_veil(&mut self, boot_load: bool, transferred: bool) {
        let ui_open = self.events.shown_message().is_some()
            || self.events.interpreter.choices().is_some()
            || self.text_entry.is_some();
        if boot_load {
            self.boot_veil = true;
            self.boot_veil_autorun = false;
            self.boot_veil_pictures = None;
            return;
        }
        if self.tick_count == 1
            && !transferred
            && self.events.is_busy()
            && self.events.world.pictures.is_empty()
            && !ui_open
        {
            self.boot_veil = true;
            self.boot_veil_autorun = true;
            self.boot_veil_pictures = None;
        }
        if !self.boot_veil {
            return;
        }
        let pictures = self.events.world.pictures.len();
        let settled = *self.boot_veil_pictures.get_or_insert(pictures);
        let ended = !self.events.world.screen_transition.is_running();
        let autorun_done =
            self.boot_veil_autorun && (ui_open || transferred || !self.events.is_busy());
        if self.tick_count > BOOT_VEIL_MAX_TICKS || (ended && (pictures > settled || autorun_done))
        {
            self.boot_veil = false;
            self.boot_veil_autorun = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const FRAME: f32 = 1.0 / 120.0;

    #[test]
    fn lag_goes_from_the_tick_before_to_the_last_one() {
        assert_eq!(lag(10.0, 14.0, 1.0, 0.0), -4.0);
        assert_eq!(lag(10.0, 14.0, 0.5, 0.0), -2.0);
        assert_eq!(lag(10.0, 14.0, 0.0, 0.0), 0.0);
    }

    #[test]
    fn lag_takes_the_short_way_across_a_looping_seam() {
        // From 636 to 4 on a 640 pixel axis is 8 pixels forward, not 632 back.
        assert_eq!(lag(636.0, 4.0, 0.5, 640.0), -4.0);
        assert_eq!(lag(4.0, 636.0, 0.5, 640.0), 4.0);
        assert_eq!(lag(636.0, 4.0, 0.5, 0.0), 316.0);
    }

    #[test]
    fn a_jump_is_not_interpolated_and_a_step_is() {
        let at = |x: f32| TickSnapshot {
            camera: (x, 0.0),
            hero: (x, 0.0, 0.0),
            events: vec![Some((x, 0.0, 0.0)), Some((0.0, 0.0, 0.0))],
            ..TickSnapshot::default()
        };
        let mut from = at(0.0);
        assert!(!settle_jumps(&mut from, &at(8.0), (0.0, 0.0), 80.0, false));
        assert_eq!(from, at(0.0));

        assert!(settle_jumps(&mut from, &at(81.0), (0.0, 0.0), 80.0, false));
        assert_eq!(from, at(81.0));

        // Across a looping seam it is a step.
        let mut from = at(636.0);
        assert!(!settle_jumps(
            &mut from,
            &at(4.0),
            (640.0, 0.0),
            80.0,
            false
        ));
        assert_eq!(from, at(636.0));
    }

    #[test]
    fn a_new_epoch_or_a_placed_camera_snaps() {
        let from = TickSnapshot {
            camera: (1.0, 0.0),
            hero: (1.0, 0.0, 0.0),
            ..TickSnapshot::default()
        };
        let to = TickSnapshot {
            camera: (2.0, 0.0),
            hero: (2.0, 0.0, 0.0),
            ..TickSnapshot::default()
        };

        let mut placed = from.clone();
        assert!(settle_jumps(&mut placed, &to, (0.0, 0.0), 80.0, true));
        assert_eq!((placed.camera, placed.hero), (to.camera, from.hero));

        let next = TickSnapshot {
            epoch: (0, 1, 0),
            ..to.clone()
        };
        let mut moved = from;
        assert!(settle_jumps(&mut moved, &next, (0.0, 0.0), 80.0, false));
        assert_eq!(moved, next);
    }

    #[test]
    fn a_picture_the_game_moves_may_go_far_in_a_tick() {
        let pose = |x: f32, moving: bool, map_scroll: bool| PicturePose {
            x,
            y: 0.0,
            zoom_x: 100.0,
            zoom_y: 100.0,
            angle: 0.0,
            opacity: 255.0,
            map_scroll,
            moving,
        };
        let snapshot = |pose: PicturePose| TickSnapshot {
            pictures: HashMap::from([(1, pose)]),
            ..TickSnapshot::default()
        };
        let settled = |from: PicturePose, to: PicturePose| {
            let mut from = snapshot(from);
            settle_jumps(&mut from, &snapshot(to), (0.0, 0.0), 80.0, false);
            from.pictures[&1].x
        };
        assert_eq!(
            settled(pose(0.0, true, false), pose(200.0, true, false)),
            0.0
        );
        assert_eq!(
            settled(pose(0.0, false, false), pose(20.0, false, false)),
            0.0
        );
        assert_eq!(
            settled(pose(0.0, false, false), pose(200.0, false, false)),
            200.0
        );
        assert_eq!(
            settled(pose(0.0, true, false), pose(20.0, true, true)),
            20.0
        );
    }

    #[test]
    fn only_a_change_the_player_can_see_asks_for_frames_between_ticks() {
        let pose = |zoom_x: f32, opacity: f32, moving: bool| PicturePose {
            x: 0.0,
            y: 0.0,
            zoom_x,
            zoom_y: 100.0,
            angle: 0.0,
            opacity,
            map_scroll: false,
            moving,
        };
        let differs = |from: PicturePose, to: PicturePose| {
            let snapshot = |pose| TickSnapshot {
                pictures: HashMap::from([(1, pose)]),
                ..TickSnapshot::default()
            };
            snapshot(from).differs_in_view(&snapshot(to))
        };
        // A picture nothing shows may zoom and turn all it likes.
        assert!(!differs(pose(100.0, 0.0, true), pose(115.0, 0.0, true)));
        // A move that has not moved anything yet, or has just ended, draws the same frame.
        assert!(!differs(
            pose(100.0, 255.0, false),
            pose(100.0, 255.0, true)
        ));
        assert!(differs(pose(100.0, 0.0, true), pose(100.0, 20.0, true)));
        assert!(differs(pose(100.0, 20.0, true), pose(100.0, 0.0, true)));
        assert!(differs(pose(100.0, 255.0, true), pose(115.0, 255.0, true)));
        // A picture there in one tick only is drawn where it is: there is nothing between.
        let one = TickSnapshot {
            pictures: HashMap::from([(1, pose(100.0, 255.0, false))]),
            ..TickSnapshot::default()
        };
        assert!(!one.differs_in_view(&TickSnapshot::default()));
    }

    #[test]
    fn the_spring_closes_on_its_target_without_overshoot_and_comes_to_rest() {
        for omega in [SUBTLE_OMEGA, SMOOTH_OMEGA] {
            let mut camera = SmoothCamera::default();
            camera.snap((0.0, 0.0));
            let mut last = 0.0;
            for _ in 0..600 {
                let (x, y) = camera.step((100.0, 0.0), omega, FRAME, (0.0, 0.0));
                assert!((last..=100.0).contains(&x), "{x} after {last}");
                assert_eq!(y, 0.0);
                last = x;
            }
            assert!(camera.is_settled());
            assert_eq!(last, 100.0);
        }
    }

    #[test]
    fn a_stiffer_spring_is_further_along() {
        let after = |omega: f32| {
            let mut camera = SmoothCamera::default();
            camera.snap((0.0, 0.0));
            camera.step((100.0, 0.0), omega, 0.05, (0.0, 0.0)).0
        };
        assert!(after(SUBTLE_OMEGA) > after(SMOOTH_OMEGA));
    }

    #[test]
    fn the_spring_does_not_depend_on_how_the_time_is_cut_into_frames() {
        let run = |frames: u8| {
            let mut camera = SmoothCamera::default();
            camera.snap((0.0, 0.0));
            let dt = 0.048 / f32::from(frames);
            (0..frames)
                .map(|_| camera.step((100.0, 0.0), SMOOTH_OMEGA, dt, (0.0, 0.0)).0)
                .last()
                .unwrap()
        };
        assert!((run(1) - run(6)).abs() < 0.01, "{} {}", run(1), run(6));
    }

    #[test]
    fn the_spring_takes_the_short_way_round_a_looping_map() {
        let mut camera = SmoothCamera::default();
        camera.snap((636.0, 0.0));
        let (x, _) = camera.step((4.0, 0.0), SUBTLE_OMEGA, FRAME, (640.0, 0.0));
        assert!((-4.0..4.0).contains(&x), "{x}");
    }

    #[test]
    fn no_time_leaves_the_spring_where_it_is() {
        let mut camera = SmoothCamera::default();
        camera.snap((0.0, 0.0));
        assert_eq!(
            camera.step((50.0, 0.0), SUBTLE_OMEGA, 0.0, (0.0, 0.0)),
            (0.0, 0.0)
        );
        assert!(!camera.is_settled());
    }
}
