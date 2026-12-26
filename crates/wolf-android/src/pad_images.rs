//! The gamepad's masks, drawn once per look and kept as textures.
//!
//! Each patch of the pad (the directional control, each button, each control of the player's own
//! layout) has every way it can look drawn ahead: the arrows held, a button held or not. A patch
//! with two looks (a button) keeps an image of each, and a press only picks the other texture.
//! One with more (the directional control) keeps a single texture and, for each look, the
//! rectangle that differs from the first one drawn: a new direction copies that rectangle into
//! the texture. Neither draws anything. A patch keeps at most [`KEPT_BUDGET`] of those
//! rectangles; past it (a very large pad whose control and buttons meet) a look is drawn when it
//! happens. The looks of a new layout are drawn one a frame after the
//! one on screen, so no frame draws them all. A patch whose place, size, opacity or style changes
//! drops its images and leaves the others as they are.
//!
//! The joystick's knob lies at any fraction of a pixel, so its pictures cannot be prepared: the
//! base is kept, and a move draws the knob alone over it, in the square it left and the one it
//! reaches.
//!
//! Buttons whose halos overlap (the row arrangement) share a patch, as blending them apart would
//! round differently from drawing them together. Where a button reaches into the directional
//! control's square, or the control into the buttons', that patch draws both, as the drawing of a
//! whole cluster does.

use wolf_host::DpadStyle;

use crate::gpu_layout::{
    BUTTON_REACH, DPAD_REACH, HudState, JOYSTICK_REACH, PixelRect, REGION_SLACK, backdrops,
    custom_regions, draw_over, hud_regions, mask_from, mask_of,
};
use crate::hud::custom::{ItemView, draw_item};
use crate::hud::{
    DpadView, draw_button, draw_dpad_at, draw_joystick_base, draw_joystick_knob, knob_reach, label,
};
use crate::input::{Circle, DpadDirections, HudLayout, PadMode, TouchControl};

/// The most bytes of changed rectangles one patch keeps.
const KEPT_BUDGET: usize = 8 << 20;

/// Where the images go: the GPU's textures, or plain memory in the tests.
pub(crate) trait MaskStore {
    /// One image of a patch.
    type Image;

    /// A new image of `rect.width` x `rect.height` texels holding `mask`, to be shown at `rect`.
    fn create(&mut self, rect: PixelRect, mask: &[u8]) -> Self::Image;

    /// Replaces the texels of `area` (in the image's own pixels) with `mask`.
    fn write(&mut self, image: &Self::Image, area: PixelRect, mask: &[u8]);
}

/// What one patch draws, apart from what the fingers hold.
#[derive(Debug, Clone, PartialEq)]
enum Art {
    /// What the standard pad draws in this patch: the directional control, buttons in the order
    /// of [`TouchControl::BUTTONS`], or both where they meet; circles from the drawing's origin.
    Pad {
        dpad: Option<Circle>,
        style: DpadStyle,
        circles: [Option<Circle>; 4],
        mode: PadMode,
        alpha: f32,
    },
    /// One control of the player's own layout, at rest.
    Item { view: ItemView, style: DpadStyle },
}

/// A patch: where it is on the screen and what it draws there.
#[derive(Debug, Clone, PartialEq)]
struct PatchSpec {
    rect: PixelRect,
    /// The patch's first pixel in the coordinates the circles of `art` are in.
    offset: (i32, i32),
    art: Art,
}

/// How a patch is held now.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    /// A look that can be prepared: the arrows held in the low four bits and the standard
    /// buttons held in the high four; of the player's own control, its arrows or whether it is
    /// active.
    Rest(u8),
    /// The joystick's knob pulled to where a finger is, and the buttons held.
    Knob(f64, f64, u8),
}

fn direction_bits(d: DpadDirections) -> u8 {
    u8::from(d.up) | u8::from(d.down) << 1 | u8::from(d.left) << 2 | u8::from(d.right) << 3
}

fn directions(bits: u8) -> DpadDirections {
    DpadDirections {
        up: bits & 1 != 0,
        down: bits & 2 != 0,
        left: bits & 4 != 0,
        right: bits & 8 != 0,
    }
}

fn is_joystick(style: DpadStyle) -> bool {
    matches!(style, DpadStyle::Joystick | DpadStyle::DynamicJoystick)
}

/// The looks of a directional control of `style`, in the order they are prepared in.
fn dpad_rest_looks(style: DpadStyle) -> &'static [u8] {
    match style {
        DpadStyle::Automatic | DpadStyle::Cross4Way => &[0, 1, 2, 4, 8],
        DpadStyle::Octagon8Way => &[0, 1, 2, 4, 8, 5, 9, 6, 10],
        DpadStyle::Joystick | DpadStyle::DynamicJoystick => &[0],
    }
}

impl PatchSpec {
    /// The looks to prepare. Where the directional control and buttons share a patch, a
    /// direction with two buttons or more is drawn when it first happens.
    fn rest_looks(&self) -> Vec<u8> {
        match &self.art {
            Art::Pad {
                dpad,
                style,
                circles,
                ..
            } => {
                let members = member_bits(circles);
                let mut held: Vec<u8> = (0..16).filter(|bits| bits & !members == 0).collect();
                held.sort_by_key(|bits| bits.count_ones());
                let arrows = dpad.map_or(&[0][..], |_| dpad_rest_looks(*style));
                held.iter()
                    .flat_map(|&held| arrows.iter().map(move |&arrows| (arrows, held)))
                    .filter(|&(arrows, held)| arrows == 0 || held.count_ones() <= 1)
                    .map(|(arrows, held)| arrows | held << 4)
                    .collect()
            }
            Art::Item { view, style } if view.item.is_dpad() => dpad_rest_looks(*style).to_vec(),
            Art::Item { .. } => vec![0, 1],
        }
    }

    /// The stick's circle and opacity, in the drawing's coordinates, for a patch where the knob
    /// is the last thing drawn and so can be drawn over a kept base.
    fn stick(&self) -> Option<(Circle, f32)> {
        match &self.art {
            Art::Pad {
                dpad: Some(circle),
                style,
                circles,
                alpha,
                ..
            } if is_joystick(*style) && member_bits(circles) == 0 => Some((*circle, *alpha)),
            Art::Item { view, style } if view.item.is_dpad() && is_joystick(*style) => {
                Some((view.item.circle, view.alpha))
            }
            _ => None,
        }
    }

    /// The mask of the patch held as `look` says.
    fn mask(&self, look: Look) -> Vec<u8> {
        #[cfg(test)]
        DRAWINGS.with(|count| count.set(count.get() + 1));
        let (bits, knob) = match look {
            Look::Rest(bits) => (bits, None),
            Look::Knob(x, y, held) => (held << 4, Some((x, y))),
        };
        let view = DpadView {
            directions: directions(bits),
            knob,
        };
        mask_of(self.rect, self.offset, |canvas| match &self.art {
            Art::Pad {
                dpad,
                style,
                circles,
                mode,
                alpha,
            } => {
                canvas.set_alpha(*alpha);
                if let Some(circle) = dpad {
                    draw_dpad_at(canvas, circle, *style, &view);
                }
                for (at, control) in TouchControl::BUTTONS.into_iter().enumerate() {
                    if let Some(circle) = circles[at] {
                        let held = bits & (0x10 << at) != 0;
                        draw_button(canvas, circle, label(*mode, control), held);
                    }
                }
            }
            Art::Item { view: item, style } => {
                let mut held = item.clone();
                if held.item.is_dpad() {
                    held.dpad = view;
                } else {
                    held.active = bits != 0;
                }
                draw_item(canvas, &held, *style);
            }
        })
    }

    /// The square of the patch the knob pulled to `(x, y)` paints in, in the patch's own pixels.
    fn knob_area(&self, stick: Circle, (x, y): (f64, f64)) -> Option<PixelRect> {
        let reach = knob_reach(stick.radius);
        let (x, y) = (
            stick.x + x - f64::from(self.offset.0),
            stick.y + y - f64::from(self.offset.1),
        );
        PixelRect::clipped(
            x - reach,
            y - reach,
            x + reach,
            y + reach,
            (self.rect.width, self.rect.height),
        )
    }
}

#[cfg(test)]
thread_local! {
    /// How many whole patches this thread has drawn.
    static DRAWINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The texels of `area` in a mask `width` texels wide.
fn cut(mask: &[u8], width: u32, area: PixelRect) -> Vec<u8> {
    let row = width as usize * 2;
    let line = area.width as usize * 2;
    let mut out = Vec::with_capacity(area.area() * 2);
    for y in area.y as usize..(area.y + area.height) as usize {
        let start = y * row + area.x as usize * 2;
        out.extend_from_slice(&mask[start..start + line]);
    }
    out
}

/// The black and the white canvas a mask was made from, as far as a mask tells them apart: its
/// gray over black, and over white that plus what it leaves uncovered. Both are in the red
/// channel alone, the one [`mask_from`] reads; the channels blend apart from one another, so
/// drawing on goes as on the canvases themselves.
fn backdrops_of(mask: &[u8]) -> (Vec<u32>, Vec<u32>) {
    mask.as_chunks::<2>()
        .0
        .iter()
        .map(|texel| {
            let (gray, coverage) = (texel[0], texel[1]);
            let white = gray.saturating_add(255 - coverage);
            (u32::from(gray) << 16, u32::from(white) << 16)
        })
        .unzip()
}

/// The smallest rectangle outside which two masks `width` texels wide are the same; `None` when
/// they are the same everywhere.
fn differing(a: &[u8], b: &[u8], width: u32) -> Option<PixelRect> {
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for (at, (a, b)) in a
        .as_chunks::<2>()
        .0
        .iter()
        .zip(b.as_chunks::<2>().0)
        .enumerate()
    {
        if a != b {
            #[allow(clippy::cast_possible_truncation)]
            let at = at as u32;
            let (x, y) = (at % width, at / width);
            let (x0, y0, x1, y1) = bounds.unwrap_or((x, y, x, y));
            bounds = Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)));
        }
    }
    bounds.map(|(x0, y0, x1, y1)| PixelRect {
        x: x0,
        y: y0,
        width: x1 - x0 + 1,
        height: y1 - y0 + 1,
    })
}

/// The smallest rectangle holding both.
fn union(a: PixelRect, b: PixelRect) -> PixelRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    PixelRect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// The joystick while a finger is on it: the mask of the base alone, and the image the knob is
/// drawn into.
struct Live<T> {
    base: Vec<u8>,
    image: T,
    /// The knob the image shows and the square it painted; `None` while it shows the base alone.
    knob: Option<((f64, f64), PixelRect)>,
}

/// Where a look differs from the first one drawn, and what it has there.
struct Change {
    bits: u8,
    /// `None` for a look with the same pixels.
    area: Option<PixelRect>,
    mask: Vec<u8>,
}

/// The one texture of a patch with more than two looks, and what it takes to show any of them.
struct Shared<T> {
    image: T,
    /// The mask first drawn, and its look.
    base: Vec<u8>,
    base_bits: u8,
    changes: Vec<Change>,
    /// The look the texture holds and where that differs from the base.
    holds: (u8, Option<PixelRect>),
}

impl<T> Shared<T> {
    /// The bytes of the kept rectangles.
    fn kept(&self) -> usize {
        self.changes.iter().map(|c| c.mask.len()).sum()
    }
}

struct Patch<T> {
    spec: PatchSpec,
    /// The images of a patch with two looks, by [`Look::Rest`] bits.
    images: Vec<(u8, T)>,
    /// What a patch with more looks keeps instead.
    shared: Option<Shared<T>>,
    live: Option<Live<T>>,
    /// The image of a knob that buttons are drawn over, drawn whole at every move, and what it
    /// shows.
    whole: Option<(T, Look)>,
    /// Which image is on screen.
    look: Look,
}

impl<T> Patch<T> {
    fn image(&self) -> Option<&T> {
        match self.look {
            Look::Rest(bits) => match &self.shared {
                Some(shared) => Some(&shared.image),
                None => self
                    .images
                    .iter()
                    .find(|(of, _)| *of == bits)
                    .map(|(_, image)| image),
            },
            Look::Knob(..) => match &self.live {
                Some(live) => Some(&live.image),
                None => self.whole.as_ref().map(|(image, _)| image),
            },
        }
    }

    /// Draws the look `bits` if it is not kept yet; returns whether it did.
    fn prepare<S: MaskStore<Image = T>>(&mut self, store: &mut S, bits: u8) -> bool {
        if self.spec.rest_looks().len() > 2 {
            return self.prepare_shared(store, bits);
        }
        if self.images.iter().any(|(of, _)| *of == bits) {
            return false;
        }
        let mask = self.spec.mask(Look::Rest(bits));
        self.images
            .push((bits, store.create(self.spec.rect, &mask)));
        true
    }

    fn prepare_shared<S: MaskStore<Image = T>>(&mut self, store: &mut S, bits: u8) -> bool {
        let Some(shared) = &mut self.shared else {
            let base = self.spec.mask(Look::Rest(bits));
            self.shared = Some(Shared {
                image: store.create(self.spec.rect, &base),
                base,
                base_bits: bits,
                changes: Vec::new(),
                holds: (bits, None),
            });
            return true;
        };
        if bits == shared.base_bits || shared.changes.iter().any(|c| c.bits == bits) {
            return false;
        }
        let mask = self.spec.mask(Look::Rest(bits));
        let width = self.spec.rect.width;
        let area = differing(&shared.base, &mask, width);
        shared.changes.push(Change {
            bits,
            area,
            mask: area.map_or_else(Vec::new, |area| cut(&mask, width, area)),
        });
        // The oldest go first; the newest is about to be shown or just prepared.
        while shared.kept() > KEPT_BUDGET && shared.changes.len() > 1 {
            shared.changes.remove(0);
        }
        true
    }

    /// Copies the look `bits`, already kept, into the shared texture: the rectangle the look it
    /// held changed, back to the base, then the one the new look changes.
    fn copy_into_texture<S: MaskStore<Image = T>>(&mut self, store: &mut S, bits: u8) {
        let width = self.spec.rect.width;
        let Some(shared) = &mut self.shared else {
            return;
        };
        if shared.holds.0 == bits {
            return;
        }
        let change = shared.changes.iter().find(|c| c.bits == bits);
        let new = change.and_then(|c| c.area);
        if let Some(old) = shared.holds.1.filter(|&old| Some(old) != new) {
            store.write(&shared.image, old, &cut(&shared.base, width, old));
        }
        if let (Some(change), Some(area)) = (change, new) {
            store.write(&shared.image, area, &change.mask);
        }
        shared.holds = (bits, new);
    }

    /// Whether there is room to keep one more look without dropping another.
    fn has_room(&self) -> bool {
        let next = self.spec.rect.area() * 2;
        self.shared
            .as_ref()
            .is_none_or(|shared| shared.kept() + next <= KEPT_BUDGET)
    }

    /// Draws the stick's base and its image    /// Draws the stick's base and its image if there are none; returns whether it did.
    fn prepare_stick<S: MaskStore<Image = T>>(&mut self, store: &mut S) -> bool {
        let Some((stick, alpha)) = self.spec.stick().filter(|_| self.live.is_none()) else {
            return false;
        };
        let (mut black, mut white) = backdrops(self.spec.rect);
        draw_over(
            &mut black,
            &mut white,
            self.spec.rect,
            self.spec.offset,
            |canvas| {
                canvas.set_alpha(alpha);
                draw_joystick_base(canvas, &stick);
            },
        );
        let base = mask_from(&black, &white);
        let image = store.create(self.spec.rect, &base);
        self.live = Some(Live {
            base,
            image,
            knob: None,
        });
        true
    }

    /// Draws the knob pulled to `knob` into the live image: the square it left and the one it
    /// reaches, over the base.
    fn move_knob<S: MaskStore<Image = T>>(&mut self, store: &mut S, knob: (f64, f64)) {
        self.prepare_stick(store);
        let spec = &self.spec;
        let (Some((stick, alpha)), Some(live)) = (spec.stick(), self.live.as_mut()) else {
            return;
        };
        if live.knob.is_some_and(|(shown, _)| shown == knob) {
            return;
        }
        let reached = spec.knob_area(stick, knob);
        let left = live.knob.map(|(_, area)| area);
        let Some(area) = [left, reached].into_iter().flatten().reduce(union) else {
            return;
        };
        let (mut black, mut white) = backdrops_of(&cut(&live.base, spec.rect.width, area));
        // The area's place in the patch is on the patch's own offset.
        #[allow(clippy::cast_possible_wrap)]
        let offset = (spec.offset.0 + area.x as i32, spec.offset.1 + area.y as i32);
        draw_over(&mut black, &mut white, area, offset, |canvas| {
            canvas.set_alpha(alpha);
            draw_joystick_knob(canvas, &stick, Some(knob));
        });
        store.write(&live.image, area, &mask_from(&black, &white));
        live.knob = reached.map(|area| (knob, area));
    }

    fn draw_whole<S: MaskStore<Image = T>>(&mut self, store: &mut S, look: Look) {
        let size = PixelRect {
            x: 0,
            y: 0,
            ..self.spec.rect
        };
        match &mut self.whole {
            Some((_, shown)) if *shown == look => {}
            Some((image, shown)) => {
                store.write(image, size, &self.spec.mask(look));
                *shown = look;
            }
            None => {
                let image = store.create(self.spec.rect, &self.spec.mask(look));
                self.whole = Some((image, look));
            }
        }
    }

    fn show<S: MaskStore<Image = T>>(&mut self, store: &mut S, look: Look) {
        match look {
            Look::Rest(bits) => {
                self.prepare(store, bits);
                self.copy_into_texture(store, bits);
            }
            Look::Knob(x, y, _) if self.spec.stick().is_some() => self.move_knob(store, (x, y)),
            Look::Knob(..) => self.draw_whole(store, look),
        }
        self.look = look;
    }
}

/// The buttons `circles` holds, as bits of [`TouchControl::BUTTONS`].
fn member_bits(circles: &[Option<Circle>; 4]) -> u8 {
    (0..4).fold(0, |bits, at| bits | u8::from(circles[at].is_some()) << at)
}

/// The buttons of `layout` that paint over one another, each group with the buttons it holds as
/// bits of [`TouchControl::BUTTONS`]; a button that touches no other is a group of its own.
fn button_groups(layout: &HudLayout) -> [u8; 4] {
    let circles = TouchControl::BUTTONS.map(|control| layout.button(control));
    let mut groups = [0_u8; 4];
    for (at, group) in groups.iter_mut().enumerate() {
        *group = u8::from(circles[at].is_some()) << at;
    }
    for a in 0..4 {
        for b in a + 1..4 {
            let (Some(one), Some(other)) = (circles[a], circles[b]) else {
                continue;
            };
            // Each paints as far as its halo and half a pixel of smoothing.
            let apart = BUTTON_REACH * (one.radius + other.radius) + 2.0;
            if one.distance_to(other.x, other.y) >= apart {
                continue;
            }
            let joined = groups.iter().filter(|g| *g & (1 << a | 1 << b) != 0);
            let joined = joined.fold(0, |all, g| all | g);
            for group in &mut groups {
                if *group & joined != 0 {
                    *group = 0;
                }
            }
            groups[joined.trailing_zeros() as usize] = joined;
        }
    }
    groups
}

/// How the directional control of `style` is held as `view` says, with the standard buttons
/// `held`.
fn dpad_look(style: DpadStyle, view: &DpadView, held: u8) -> Look {
    match view.knob {
        Some((x, y)) if is_joystick(style) => Look::Knob(x, y, held),
        _ if is_joystick(style) => Look::Rest(held << 4),
        _ => Look::Rest(direction_bits(view.directions) | held << 4),
    }
}

/// [`plan`] for the player's own layout: one patch per control.
fn custom_patches(
    items: &[ItemView],
    style: DpadStyle,
    screen: (u32, u32),
) -> Vec<Option<(PatchSpec, Look)>> {
    items
        .iter()
        .zip(custom_regions(items, style, screen))
        .map(|(view, rect)| {
            let rect = rect?;
            let mut rest = view.clone();
            rest.active = false;
            rest.dpad = DpadView::default();
            rest.item.circle.x -= f64::from(rect.x);
            rest.item.circle.y -= f64::from(rect.y);
            let look = if view.item.is_dpad() {
                dpad_look(style, &view.dpad, 0)
            } else {
                Look::Rest(u8::from(view.active))
            };
            let art = Art::Item { view: rest, style };
            let spec = PatchSpec {
                rect,
                offset: (0, 0),
                art,
            };
            Some((spec, look))
        })
        .collect()
}

/// The patches `state` has on a `screen` sized screen and how each is held, back to front.
fn plan(state: &HudState, screen: (u32, u32)) -> Vec<Option<(PatchSpec, Look)>> {
    let style = state.layout.style;
    let signed = |rect: PixelRect| {
        #[allow(clippy::cast_possible_wrap)]
        (rect.x as i32, rect.y as i32)
    };
    if let Some(items) = &state.custom {
        return custom_patches(items, style, screen);
    }

    let [dpad, buttons] = hud_regions(&state.layout, screen);
    // The circles are moved as the whole cluster's drawing moves them, so that every pixel is
    // worked out from the same numbers as there.
    let moved = |c: Circle, region: PixelRect| Circle {
        x: c.x - f64::from(region.x),
        y: c.y - f64::from(region.y),
        radius: c.radius,
    };
    let alpha = state.alpha;
    let held = (0..4).fold(0_u8, |bits, at| bits | u8::from(state.held[at]) << at);
    let view = DpadView {
        directions: state.dpad,
        knob: state.knob,
    };
    let button = |at: usize| state.layout.button(TouchControl::BUTTONS[at]);
    // The circles of the buttons `members` holds, moved to `region`'s origin.
    let circles = |members: u8, region: PixelRect| -> [Option<Circle>; 4] {
        std::array::from_fn(|at| {
            button(at)
                .filter(|_| members & (1 << at) != 0)
                .map(|c| moved(c, region))
        })
    };
    let pad = |dpad_circle, members, region| Art::Pad {
        dpad: dpad_circle,
        style,
        circles: circles(members, region),
        mode: state.layout.mode,
        alpha,
    };

    let mut patches = vec![dpad.map(|rect| {
        // The buttons that reach into the control's square are drawn there too.
        let members = (0..4).fold(0_u8, |bits, at| {
            let inside = button(at).is_some_and(|c| reaches(c, BUTTON_REACH, rect));
            bits | u8::from(inside) << at
        });
        let spec = PatchSpec {
            rect,
            offset: (0, 0),
            art: pad(Some(moved(state.layout.dpad, rect)), members, rect),
        };
        (spec, dpad_look(style, &view, held & members))
    })];

    let Some(cluster) = buttons else {
        return patches;
    };
    let reach = if is_joystick(style) {
        JOYSTICK_REACH
    } else {
        DPAD_REACH
    };
    if dpad.is_some() && reaches(state.layout.dpad, reach, cluster) {
        // The control reaches into the buttons' rectangle: one patch draws them all.
        let members = (0..4).fold(0_u8, |bits, at| bits | u8::from(button(at).is_some()) << at);
        let spec = PatchSpec {
            rect: cluster,
            offset: (0, 0),
            art: pad(Some(moved(state.layout.dpad, cluster)), members, cluster),
        };
        patches.push(Some((spec, dpad_look(style, &view, held & members))));
        return patches;
    }
    for members in button_groups(&state.layout) {
        let patch = Some(members).filter(|&m| m != 0).and_then(|members| {
            let mut bounds: Option<(f64, f64, f64, f64)> = None;
            for at in (0..4).filter(|at| members & (1 << at) != 0) {
                if let Some(Circle { x, y, radius }) = button(at) {
                    let reach = radius * BUTTON_REACH + REGION_SLACK;
                    let (x0, y0, x1, y1) = (x - reach, y - reach, x + reach, y + reach);
                    bounds = Some(match bounds {
                        None => (x0, y0, x1, y1),
                        Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
                    });
                }
            }
            let (x0, y0, x1, y1) = bounds?;
            let rect = PixelRect::clipped(x0, y0, x1, y1, screen)?;
            let (rx, ry) = signed(rect);
            let (cx, cy) = signed(cluster);
            let spec = PatchSpec {
                rect,
                offset: (rx - cx, ry - cy),
                art: pad(None, members, cluster),
            };
            Some((spec, Look::Rest((held & members) << 4)))
        });
        patches.push(patch);
    }
    patches
}

/// Whether what `circle` paints, `factor` radii far, may touch `rect`.
fn reaches(circle: Circle, factor: f64, rect: PixelRect) -> bool {
    let reach = circle.radius * factor + 1.0;
    let (x, y) = (f64::from(rect.x), f64::from(rect.y));
    circle.x + reach > x
        && circle.x - reach < x + f64::from(rect.width)
        && circle.y + reach > y
        && circle.y - reach < y + f64::from(rect.height)
}

/// The gamepad's patches and their images.
pub(crate) struct PadImages<T> {
    patches: Vec<Option<Patch<T>>>,
    /// The state the patches show.
    shown: Option<(HudState, (u32, u32))>,
    /// Some patch still has an image to prepare.
    pending: bool,
    visible: bool,
}

impl<T> Default for PadImages<T> {
    fn default() -> Self {
        Self {
            patches: Vec::new(),
            shown: None,
            pending: false,
            visible: false,
        }
    }
}

impl<T> PadImages<T> {
    /// Shows `state` on a `screen` sized screen; `None` hides the gamepad and keeps its images.
    /// A call that changes no patch's place or look also prepares one image, so the images of a
    /// layout are drawn over the frames that follow it.
    pub(crate) fn update<S: MaskStore<Image = T>>(
        &mut self,
        store: &mut S,
        state: Option<HudState>,
        screen: (u32, u32),
    ) {
        let Some(state) = state else {
            self.visible = false;
            return;
        };
        self.visible = true;
        if self
            .shown
            .as_ref()
            .is_some_and(|(shown, on)| *shown == state && *on == screen)
        {
            if self.pending {
                self.pending = self.prepare_one(store);
            }
            return;
        }
        // An image is placed on the screen it was made for, so none outlives that screen: a patch
        // may keep its place and size through a change of it.
        if self.shown.as_ref().is_some_and(|(_, on)| *on != screen) {
            self.patches.clear();
        }
        let plan = plan(&state, screen);
        self.patches.truncate(plan.len());
        self.patches.resize_with(plan.len(), || None);
        let mut drawn_anew = false;
        for (slot, planned) in self.patches.iter_mut().zip(plan) {
            let Some((spec, look)) = planned else {
                *slot = None;
                continue;
            };
            if slot.as_ref().is_none_or(|patch| patch.spec != spec) {
                drawn_anew = true;
                *slot = Some(Patch {
                    spec,
                    images: Vec::new(),
                    shared: None,
                    live: None,
                    whole: None,
                    look,
                });
            }
            if let Some(patch) = slot {
                patch.show(store, look);
            }
        }
        self.shown = Some((state, screen));
        // While a layout is being changed (a slider dragged) nothing is prepared for it.
        self.pending = true;
        if !drawn_anew {
            self.pending = self.prepare_one(store);
        }
    }

    /// Draws one missing image; returns whether there may be more.
    fn prepare_one<S: MaskStore<Image = T>>(&mut self, store: &mut S) -> bool {
        for patch in self.patches.iter_mut().flatten() {
            if patch.prepare_stick(store) {
                return true;
            }
            for bits in patch.spec.rest_looks() {
                if patch.has_room() && patch.prepare(store, bits) {
                    return true;
                }
            }
        }
        false
    }

    /// Lets go of every image (the pad's screen is gone).
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The images to draw now, back to front; none while the gamepad is hidden.
    pub(crate) fn drawn(&self) -> impl Iterator<Item = (PixelRect, &T)> {
        self.patches
            .iter()
            .flatten()
            .filter(|_| self.visible)
            .filter_map(|patch| Some((patch.spec.rect, patch.image()?)))
    }

    /// Bytes held, by the GPU and by the CPU: two a texel of every texture; on the CPU the
    /// shared textures' base and changes, and a stick's base.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> (usize, usize) {
        self.patches
            .iter()
            .flatten()
            .fold((0, 0), |(gpu, cpu), patch| {
                let images = patch.images.len()
                    + usize::from(patch.live.is_some())
                    + usize::from(patch.shared.is_some())
                    + usize::from(patch.whole.is_some());
                let stick = patch.live.as_ref().map_or(0, |live| live.base.len());
                let kept = patch
                    .shared
                    .as_ref()
                    .map_or(0, |shared| shared.base.len() + shared.kept());
                (
                    gpu + images * patch.spec.rect.area() * 2,
                    cpu + stick + kept,
                )
            })
    }
}

#[cfg(test)]
mod tests;
