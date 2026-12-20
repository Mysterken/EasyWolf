//! Applying the picture commands (command 150): show, move, erase and the other
//! actions, and the move interpolation helpers.

use super::*;

impl Pictures {
    /// Runs `command` now, or queues it for its delay, without image
    /// sizes ([`Pictures::apply_measured`]).
    pub fn apply(&mut self, command: PictureCommand) {
        self.apply_measured(command, None);
    }

    /// Runs `command` now, or queues it for its delay, at the full 60 frames a
    /// second ([`Pictures::apply_measured_by`]). `metrics` sizes the
    /// box a picture starts a free transform from.
    pub fn apply_measured(
        &mut self,
        command: PictureCommand,
        metrics: Option<&dyn PictureMetrics>,
    ) {
        self.apply_measured_by(command, metrics, 1);
    }

    /// [`Pictures::apply_measured`] where a Show or a Move that interrupts a
    /// motion first takes `frame_step`, Game.exe's frame step, off it.
    pub fn apply_measured_by(
        &mut self,
        command: PictureCommand,
        metrics: Option<&dyn PictureMetrics>,
        frame_step: u32,
    ) {
        if command.delay > 0 && command.action != PictureAction::ResetDelay {
            self.queue_delayed(command);
            return;
        }
        let (lo, hi) = id_range(command.ids);
        match command.action {
            PictureAction::Show { source, change } => {
                for id in show_range(lo, hi) {
                    self.show(id, source.clone(), &change, metrics, frame_step);
                }
            }
            PictureAction::Move(change) => {
                self.move_range(lo, hi, &change, metrics, frame_step);
            }
            // Game.exe orders a range low first before every operation, Erase included: a
            // descending range erases all of `[min, max]`.
            PictureAction::Erase { duration } => self.erase_range(lo, hi, duration),
            PictureAction::Effect(effect) => self.apply_effect_range(lo, hi, effect),
            PictureAction::ResetDelay => self.reset_delay_range(lo, hi),
        }
    }

    /// Moves where picture `id` is drawn by `(dx, dy)` pixels, leaving its motion as it is:
    /// for a front end's copy of the pictures for one frame. An ID with no picture shown is
    /// left alone.
    pub fn shift_look(&mut self, id: i32, dx: i32, dy: i32) {
        if let Some(picture) = self.shown.get_mut(&id) {
            picture.look.x = picture.look.x.saturating_add(dx);
            picture.look.y = picture.look.y.saturating_add(dy);
        }
    }

    /// Queues `command` for its delay. A delayed Show already holds the effects later
    /// commands give its pictures (or those of a picture erased this tick). A delayed Move
    /// or Erase is queued only for the IDs of its range that have a slot now.
    fn queue_delayed(&mut self, command: PictureCommand) {
        if matches!(
            command.action,
            PictureAction::Move(_) | PictureAction::Erase { .. }
        ) {
            for ids in self.occupied_runs(id_range(command.ids)) {
                let mut queued = command.clone();
                queued.ids = ids;
                self.pending.push((command.delay, queued));
            }
            return;
        }
        if matches!(command.action, PictureAction::Show { .. }) {
            let (lo, hi) = id_range(command.ids);
            for id in show_range(lo, hi) {
                if self.shown.contains_key(&id) || self.pending_effects.contains_key(&id) {
                    continue;
                }
                let inherited = self.erased_in_tick.get(&id).copied();
                if inherited.is_some() && self.erased_masks.contains(&id) {
                    self.pending_masks.insert(id);
                }
                self.pending_effects
                    .insert(id, inherited.unwrap_or((PictureEffects::default(), 0)));
            }
        }
        self.pending.push((command.delay, command));
    }

    /// The IDs of `lo..=hi` that have a slot (a picture shown, one a delayed Show waits
    /// for, or one erased and still held), as contiguous runs. It walks the slots, not the
    /// range, which can be large.
    fn occupied_runs(&self, (lo, hi): (i32, i32)) -> Vec<(i32, i32)> {
        let ids: std::collections::BTreeSet<i32> = (self.shown.range(lo..=hi).map(|(&id, _)| id))
            .chain(self.pending_effects.range(lo..=hi).map(|(&id, _)| id))
            .chain(self.erased_in_tick.range(lo..=hi).map(|(&id, _)| id))
            .chain(self.erased_slots.range(lo..=hi).map(|(&id, _)| id))
            .collect();
        let mut runs: Vec<(i32, i32)> = Vec::new();
        for id in ids {
            match runs.last_mut() {
                Some((_, last)) if last.checked_add(1) == Some(id) => *last = id,
                _ => runs.push((id, id)),
            }
        }
        runs
    }

    /// Moves the shown pictures of `lo..=hi`.
    fn move_range(
        &mut self,
        lo: i32,
        hi: i32,
        change: &PictureChange,
        metrics: Option<&dyn PictureMetrics>,
        frame_step: u32,
    ) {
        let (camera, legacy) = (self.camera, self.legacy_move);
        for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
            // A legacy (v2.x) Move has no header link bit, and the move
            // function of 3.3x games ignores it: the change is applied
            // as given and the picture keeps its link.
            if legacy || change.preserve_link {
                move_picture(picture, change, metrics, frame_step);
            } else {
                let linked = change.linked_for(picture.link_to_scroll, camera);
                move_picture(picture, &linked, metrics, frame_step);
                picture.link_to_scroll = change.link_to_scroll;
            }
        }
    }

    /// Erases the pictures of `lo..=hi`: at once, keeping their effects for a Show this
    /// tick when asked, or fading out over `duration` frames.
    fn erase_range(&mut self, lo: i32, hi: i32, duration: u32) {
        if duration == 0 {
            let ids: Vec<i32> = self.shown.range(lo..=hi).map(|(&id, _)| id).collect();
            for id in ids {
                if let Some(picture) = self.shown.remove(&id) {
                    // A 0-frame Erase takes the picture off its character at once.
                    self.attachments.forget(id);
                    self.empty_slot(id, picture);
                }
            }
            return;
        }
        for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
            let to = PictureLook {
                opacity: 0,
                ..picture.target()
            };
            picture.transition(to, duration);
            picture.erasing = true;
        }
    }

    /// Empties slot `id` of `picture`, a 0-frame Erase: its effects and drawing order wait for a
    /// Show of the same frame when the era keeps them, and its last state stays readable for
    /// command 124 when the era keeps that.
    fn empty_slot(&mut self, id: i32, mut picture: Picture) {
        if self.keep_erased_effects {
            self.erased_in_tick
                .insert(id, (picture.effects, picture.z_order));
            if picture.mask_enabled {
                self.erased_masks.insert(id);
            } else {
                self.erased_masks.remove(&id);
            }
        } else {
            picture.effects = PictureEffects::default();
            picture.z_order = 0;
        }
        if self.keep_erased_slots {
            picture.filters.clear();
            self.erased_slots.insert(id, picture);
        }
    }

    /// Gives `effect` to the pictures of `lo..=hi`: those shown, those a delayed Show
    /// waits for, and those erased this tick when their effects are kept.
    fn apply_effect_range(&mut self, lo: i32, hi: i32, effect: PictureEffect) {
        if let PictureEffect::IdCopy {
            source,
            remove_source,
        } = effect
        {
            self.copy_picture(lo, hi, source, remove_source);
            return;
        }
        for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
            apply_effect_to_shown(picture, effect);
        }
        for (effects, z_order) in self.pending_effects.range_mut(lo..=hi).map(|(_, e)| e) {
            apply_effect_to(effects, z_order, effect);
        }
        if self.keep_erased_effects {
            for (effects, z_order) in self.erased_in_tick.range_mut(lo..=hi).map(|(_, e)| e) {
                apply_effect_to(effects, z_order, effect);
            }
        }
    }

    /// Clones the shown picture `source` onto every ID of `lo..=hi`, erasing `source` at once
    /// first when `remove_source`. Nothing happens when `source` is not shown or is the only
    /// ID of the range.
    fn copy_picture(&mut self, lo: i32, hi: i32, source: i32, remove_source: bool) {
        let Some(cloned) = self.shown.get(&source).cloned() else {
            return;
        };
        if lo == source && hi == source {
            return;
        }
        if remove_source {
            self.erase_range(source, source, 0);
        }
        for id in show_range(lo, hi) {
            self.erased_slots.remove(&id);
            self.shown.insert(id, cloned.clone());
        }
    }

    /// Drops the pending commands of `lo..=hi`. Only the IDs inside the range lose their
    /// pending commands; a queued range that overlaps keeps its outside parts.
    fn reset_delay_range(&mut self, lo: i32, hi: i32) {
        let queued = std::mem::take(&mut self.pending);
        for (delay, pending) in queued {
            let (a, b) = id_range(pending.ids);
            if b < lo || a > hi {
                self.pending.push((delay, pending));
                continue;
            }
            if a < lo {
                let mut below = pending.clone();
                below.ids = (a, lo.saturating_sub(1));
                self.pending.push((delay, below));
            }
            if b > hi {
                let mut above = pending;
                above.ids = (hi.saturating_add(1), b);
                self.pending.push((delay, above));
            }
        }
        let queued = &self.pending;
        self.pending_effects.retain(|id, _| {
            queued.iter().any(|(_, command)| {
                matches!(command.action, PictureAction::Show { .. }) && command.targets(*id)
            })
        });
        let waiting = &self.pending_effects;
        self.pending_masks.retain(|id| waiting.contains_key(id));
    }

    /// Shows picture `id`. A picture already shown under that ID changes
    /// from its current look, a motion under way first stepped `frame_step` frames
    /// ([`Picture::advance_motion_before_interrupt`]); a new one fades in from transparent over the
    /// change's duration (provisional, not confirmed), its free transform
    /// corners in place at once (Game.exe sets both ends).
    ///
    /// Over a picture shown before, a free transform starts from the old
    /// picture's box or corners; a show without one ends it
    /// ([`Picture::end_free_transform`]).
    pub(super) fn show(
        &mut self,
        id: i32,
        source: PictureSource,
        change: &PictureChange,
        metrics: Option<&dyn PictureMetrics>,
        frame_step: u32,
    ) {
        self.request_screenshot_for(&source);
        let restarts = self.restarts_transition(id);
        // The link conversion of the setter, against
        // the linked state of the picture shown under this ID, if any.
        self.erased_slots.remove(&id);
        let was_linked = self.shown.get(&id).is_some_and(|p| p.link_to_scroll);
        let shifted = change.linked_for(was_linked, self.camera);
        let change = &shifted;
        // A picture fading out (command 150 erase with a duration) is brought back by a new show
        // as a new picture would appear, not left to finish its erase: a save screen that fades
        // its pictures out, saves, and shows them again a few frames later, inside the fade. It
        // keeps its effects, drawing order and age, as a show over a shown picture does.
        let waiting = self.pending_effects.remove(&id);
        let waiting_mask = self.pending_masks.remove(&id);
        let revived = self
            .shown
            .get(&id)
            .filter(|picture| picture.erasing)
            .map(|picture| (picture.effects, picture.z_order, picture.shown_at));
        let revived_mask = self
            .shown
            .get(&id)
            .is_some_and(|picture| picture.erasing && picture.mask_enabled);
        if revived.is_some() {
            self.shown.remove(&id);
        }
        let mut picture = match self.shown.remove(&id) {
            Some(mut picture) => {
                // A video under the ID that is another file starts afresh; the same one, shown
                // again to move or fade it, plays on.
                if picture.source != source {
                    picture.effects.reset_video_playback();
                }
                // Once, before anything reads the current look.
                picture.advance_motion_before_interrupt(frame_step);
                if change.free_transform.is_none() {
                    picture.end_free_transform();
                } else if picture.look.free_transform.is_none() {
                    picture.look.free_transform = Some(picture.box_corners(metrics));
                }
                picture.source = source.clone();
                move_picture_from_current(&mut picture, change, metrics);
                if restarts {
                    // `change` is already link-converted, and not yet added to the position.
                    picture.restart_transition_at(change.x.unwrap_or(0), change.y.unwrap_or(0));
                }
                picture
            }
            None => {
                let erased_mask = self.erased_masks.remove(&id);
                let mask_enabled = if revived.is_some() {
                    revived_mask
                } else if waiting.is_some() {
                    waiting_mask
                } else {
                    erased_mask && self.erased_in_tick.contains_key(&id)
                };
                let (effects, z_order) = revived.map_or_else(
                    || {
                        let erased = self.erased_in_tick.remove(&id);
                        waiting.or(erased).unwrap_or((PictureEffects::default(), 0))
                    },
                    |(effects, z_order, _)| (effects, z_order),
                );
                let mut full =
                    change.apply_to(&PictureLook::default(), change.free_transform.is_none());
                full.free_transform = change.free_transform;
                // A new picture's video starts at natural speed and full volume, whatever
                // command 290 gave the ID while its Show waited.
                let mut effects = effects;
                effects.reset_video_playback();
                let mut picture = Picture {
                    source: source.clone(),
                    anchor: change.anchor.unwrap_or_default(),
                    blend: change.blend.unwrap_or_default(),
                    divisions: (1, 1),
                    pattern: change.pattern.unwrap_or(1),
                    link_to_scroll: false,
                    nearest_scaling: false,
                    look: PictureLook { opacity: 0, ..full },
                    screen_camera_axes: (0, 0),
                    effects,
                    filters: Vec::new(),
                    z_order,
                    duration: 0,
                    mask_enabled,
                    motion: None,
                    erasing: false,
                    typing: None,
                    ticked_since_show: false,
                    shown_at: revived.map_or(self.next_shown, |(_, _, at)| at),
                };
                if change.free_transform.is_none() {
                    picture.take_camera_axes(change);
                }
                if revived.is_none() {
                    self.next_shown = self.next_shown.saturating_add(1);
                }
                picture.transition(full, change.duration);
                picture
            }
        };
        picture.typing = self.typing_for(&source);
        picture.ticked_since_show = false;
        picture.source = source;
        // A Show replaces the picture's image, filters and all.
        picture.filters.clear();
        picture.link_to_scroll = change.link_to_scroll;
        picture.nearest_scaling = self.next_picture_nearest;
        if let Some(divisions) = change.divisions {
            picture.divisions = divisions;
        }
        self.shown.insert(id, picture);
    }

    /// Notes, once, that `source` is a capture of the screen (`<SCREENSHOT>`, `<MAP_SCREENSHOT>`)
    /// the front end has to take for the picture shown from it.
    fn request_screenshot_for(&mut self, source: &PictureSource) {
        if let PictureSource::File(name) = source
            && matches!(name.as_str(), "<SCREENSHOT>" | "<MAP_SCREENSHOT>")
            && !self.screenshot_requests.contains(name)
        {
            self.screenshot_requests.push(name.clone());
        }
    }

    /// Picture Behavior Ver 1 ([`Self::set_show_preserves_motion`] off): whether a Show of
    /// any source restarts the transition of picture `id`
    /// ([`Picture::restart_transition_at`]). It does when the picture is not fading out,
    /// whether or not the source is the one already shown.
    fn restarts_transition(&self, id: i32) -> bool {
        self.show_resets_motion && self.shown.get(&id).is_some_and(|picture| !picture.erasing)
    }
}

/// The IDs `ids` names, low first.
fn id_range(ids: (i32, i32)) -> (i32, i32) {
    (ids.0.min(ids.1), ids.0.max(ids.1))
}

/// The IDs a Show of `lo..=hi` shows: at most [`MAX_SHOW_RANGE`] from `lo`.
fn show_range(lo: i32, hi: i32) -> std::ops::RangeInclusive<i32> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "an `i32` widened to `i64` plus the constant 100,000 cannot overflow"
    )]
    let shown_hi = (i64::from(lo) + MAX_SHOW_RANGE - 1).min(i64::from(hi));
    lo..=i32::try_from(shown_hi).unwrap_or(hi)
}

/// `effect` on a shown picture: a filter joins a file picture's stack, which a filter
/// reset and an effect reset empty; a One pattern switch writes the picture's pattern; the
/// rest is [`apply_effect_to`].
fn apply_effect_to_shown(picture: &mut Picture, effect: PictureEffect) {
    match effect {
        PictureEffect::Filter(filter) => picture.push_filter(filter),
        PictureEffect::ResetFilters => picture.filters.clear(),
        _ => {
            if effect == PictureEffect::ResetEffects {
                picture.filters.clear();
            }
            if let Some(pattern) =
                apply_effect_to(&mut picture.effects, &mut picture.z_order, effect)
            {
                picture.pattern = pattern;
            }
        }
    }
}

/// `effect` on one picture's effects and Z order: a Z order change sets the order, the
/// others change the effects. Returns the pattern a One switch it starts writes. A slot
/// that waits for a Show takes no pattern or filter: the Show brings its own pattern and
/// starts with no filter.
fn apply_effect_to(
    effects: &mut PictureEffects,
    z_order: &mut i32,
    effect: PictureEffect,
) -> Option<i32> {
    match effect {
        PictureEffect::ZOrder(z) => {
            *z_order = z;
            None
        }
        _ => effects.apply(effect),
    }
}

/// Command 150 Move on one picture: a motion under way is first stepped `frame_step`
/// frames ([`Picture::advance_motion_before_interrupt`]), then the move starts from
/// there ([`move_picture_from_current`]). A picture fading out takes no move.
pub(super) fn move_picture(
    picture: &mut Picture,
    change: &PictureChange,
    metrics: Option<&dyn PictureMetrics>,
    frame_step: u32,
) {
    // A picture fading out (command 150 erase) is not brought back by a
    // move: only a new show does.
    if picture.erasing {
        return;
    }
    picture.advance_motion_before_interrupt(frame_step);
    move_picture_from_current(picture, change, metrics);
}

/// Applies a move's settings to a picture from its current look: anchor, blend and
/// pattern at once, the look over the duration. A Show over a shown picture ends here
/// too.
///
/// Free transform: the corners start from the current
/// ones, or from the picture's box ([`Picture::box_corners`]) when it was
/// not free-transformed; relative corners are added to the current ones.
/// A move without corners keeps a free transform and shifts its corners
/// ([`shifted_corners`]) from where they are over the new duration.
fn move_picture_from_current(
    picture: &mut Picture,
    change: &PictureChange,
    metrics: Option<&dyn PictureMetrics>,
) {
    let corners = change
        .free_transform
        .filter(|_| picture.takes_free_transform());
    let start = corners.map(|_| {
        let start = picture
            .look
            .free_transform
            .unwrap_or_else(|| picture.box_corners(metrics));
        picture.look.free_transform = Some(start);
        start
    });
    if let Some(anchor) = change.anchor {
        picture.anchor = anchor;
    }
    if let Some(blend) = change.blend {
        picture.blend = blend;
    }
    if let Some(pattern) = change.pattern {
        picture.pattern = pattern;
    }
    // An interrupted move starts from where the picture is now, and a relative position adds to
    // that, not to the destination it never reached. What the change leaves out still ends where
    // the interrupted move was taking it.
    let mut base = picture.target();
    if change.relative {
        (base.x, base.y) = (picture.look.x, picture.look.y);
    }
    let mut to = change.apply_to(&base, corners.is_none());
    // Corners leave the position alone, and with it what it follows.
    if corners.is_none() {
        picture.take_camera_axes(change);
    }
    if let (Some(corners), Some(start)) = (corners, start) {
        to.free_transform = Some(if change.relative {
            map_corners(start, corners, |start, shift| {
                (
                    start.0.saturating_add(shift.0),
                    start.1.saturating_add(shift.1),
                )
            })
        } else {
            corners
        });
    }
    if corners.is_none()
        && let Some(current) = picture.look.free_transform
    {
        to.free_transform = Some(shifted_corners(current, change));
    }
    picture.transition(to, change.duration);
}

/// The corners a plain move gives a free transform picture at `current`: all four shifted by the
/// move's position, which is added when relative, and otherwise puts their middle
/// ([`corner_middle`]) on it. An axis the move leaves unchanged does not shift.
fn shifted_corners(current: Corners, change: &PictureChange) -> Corners {
    let (middle_x, middle_y) = if change.relative {
        (0, 0)
    } else {
        corner_middle(current)
    };
    let shift = (
        change.x.map_or(0, |x| x.saturating_sub(middle_x)),
        change.y.map_or(0, |y| y.saturating_sub(middle_y)),
    );
    offset_corners(current, shift)
}

/// The middle of `corners`: each coordinate's sum over 4, truncated toward
/// zero (Game.exe's `(sum + (sum >> 31 & 3)) >> 2`).
pub(super) fn corner_middle(corners: Corners) -> (i32, i32) {
    let middle = |pick: fn(&(i32, i32)) -> i32| {
        let sum: i64 = corners.iter().map(|c| i64::from(pick(c))).sum();
        i32::try_from(sum / 4).unwrap_or(0)
    };
    (middle(|c| c.0), middle(|c| c.1))
}

/// `value` truncated toward zero, saturating at `i32`'s bounds (NaN is 0),
/// as Game.exe's `cvttsd2si` casts.
pub(super) fn trunc_to_i32(value: f64) -> i32 {
    // `as` from a float truncates and saturates, which is the intent.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0, which is the `cvttsd2si` behavior mirrored here"
    )]
    let truncated = value as i32;
    truncated
}

/// `value * percent / 100` in `i64`, saturated to `i32`'s bounds.
pub(super) fn percent_of(value: i32, percent: i32) -> i32 {
    let product = i64::from(value)
        .saturating_mul(i64::from(percent))
        .checked_div(i64::from(FULL_PERCENT))
        .unwrap_or(0);
    i32::try_from(product).unwrap_or(if product < 0 { i32::MIN } else { i32::MAX })
}
