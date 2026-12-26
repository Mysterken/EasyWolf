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
//! The joystick's knob lies at any fraction of a pixel, so it has no images: the GPU draws the
//! whole stick from its shapes ([`crate::hud::joystick_shapes`]), and a move of the finger writes
//! those shapes and nothing else. The buttons around it keep their images, drawn over the stick.
//!
//! Buttons whose halos overlap (the row arrangement) share a patch, as blending them apart would
//! round differently from drawing them together. Where a button reaches into the square of a cross
//! or an octagon, or the pad into the buttons', that patch draws both, as the drawing of a whole
//! cluster does. A joystick there is drawn by the GPU in each square it reaches, its buttons over
//! it.

use wolf_host::DpadStyle;

use crate::gpu_layout::{
    BUTTON_REACH, DPAD_REACH, HudState, JOYSTICK_REACH, PixelRect, REGION_SLACK, custom_regions,
    hud_regions, mask_of,
};
use crate::hud::custom::{ItemView, draw_item};
use crate::hud::{
    DpadView, STICK_SHAPES, StickShape, draw_button, draw_dpad_at, joystick_shapes, label,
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

    /// A new joystick, drawn from `stick`'s shapes.
    fn stick(&mut self, stick: &Stick) -> Self::Image;

    /// Gives `image`, a joystick, other shapes.
    fn set_stick(&mut self, image: &Self::Image, stick: &Stick);
}

/// A joystick as the GPU draws it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stick {
    /// The square it is drawn in, on the screen.
    pub rect: PixelRect,
    /// Its shapes, in the pixels of `rect`.
    pub shapes: [StickShape; STICK_SHAPES],
    /// What every shape's alpha is multiplied by.
    pub opacity: f32,
}

impl Stick {
    /// The stick on `circle`, in the pixels of `rect`, pulled as `knob` says.
    fn new(rect: PixelRect, circle: Circle, knob: Option<(f64, f64)>, opacity: f32) -> Self {
        Self {
            rect,
            shapes: joystick_shapes(&circle, knob),
            opacity,
        }
    }
}

/// Makes `slot` show `new`: the stick already there only has its shapes written, and only when
/// they changed.
fn show_stick<S: MaskStore>(store: &mut S, slot: &mut Option<Quad<S::Image>>, new: Stick) {
    if let Some(Quad::Stick { stick, image }) = slot {
        if *stick != new {
            store.set_stick(image, &new);
            *stick = new;
        }
    } else {
        let image = store.stick(&new);
        *slot = Some(Quad::Stick { stick: new, image });
    }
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

    /// The mask of the patch held as `bits` says: the arrows held in the low four bits and the
    /// standard buttons held in the high four; of the player's own control, its arrows or whether
    /// it is active.
    fn mask(&self, bits: u8) -> Vec<u8> {
        #[cfg(test)]
        DRAWINGS.with(|count| count.set(count.get() + 1));
        let view = DpadView {
            directions: directions(bits),
            knob: None,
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
    /// The images of a patch with two looks, by their bits.
    images: Vec<(u8, T)>,
    /// What a patch with more looks keeps instead.
    shared: Option<Shared<T>>,
    /// The look on screen.
    look: u8,
}

impl<T> Patch<T> {
    fn image(&self) -> Option<&T> {
        match &self.shared {
            Some(shared) => Some(&shared.image),
            None => self
                .images
                .iter()
                .find(|(of, _)| *of == self.look)
                .map(|(_, image)| image),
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
        let mask = self.spec.mask(bits);
        self.images
            .push((bits, store.create(self.spec.rect, &mask)));
        true
    }

    fn prepare_shared<S: MaskStore<Image = T>>(&mut self, store: &mut S, bits: u8) -> bool {
        let Some(shared) = &mut self.shared else {
            let base = self.spec.mask(bits);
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
        let mask = self.spec.mask(bits);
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

    fn show<S: MaskStore<Image = T>>(&mut self, store: &mut S, look: u8) {
        self.prepare(store, look);
        self.copy_into_texture(store, look);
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

/// One quad of the pad, as planned.
#[expect(
    clippy::large_enum_variant,
    reason = "a handful of slots, gone as soon as they are shown"
)]
enum Planned {
    /// A patch of images, held as its bits say.
    Patch(PatchSpec, u8),
    Stick(Stick),
    /// The images of the quad at this place in the plan, again, cut to this rectangle.
    Again(usize, PixelRect),
}

/// The bits of the look of a cross or an octagon held as `directions` says, with the standard
/// buttons `held`.
fn dpad_bits(directions: DpadDirections, held: u8) -> u8 {
    direction_bits(directions) | held << 4
}

/// [`plan`] for the player's own layout: one quad per control.
fn custom_patches(
    items: &[ItemView],
    style: DpadStyle,
    screen: (u32, u32),
) -> Vec<Option<Planned>> {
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
            if view.item.is_dpad() && is_joystick(style) {
                let stick = Stick::new(rect, rest.item.circle, view.dpad.knob, view.alpha);
                return Some(Planned::Stick(stick));
            }
            let bits = if view.item.is_dpad() {
                dpad_bits(view.dpad.directions, 0)
            } else {
                u8::from(view.active)
            };
            let spec = PatchSpec {
                rect,
                offset: (0, 0),
                art: Art::Item { view: rest, style },
            };
            Some(Planned::Patch(spec, bits))
        })
        .collect()
}

/// The standard pad on a screen: what its quads are made from.
struct Standard<'a> {
    state: &'a HudState,
    screen: (u32, u32),
    /// The buttons held, as bits of [`TouchControl::BUTTONS`].
    held: u8,
}

/// A circle moved into the pixels of `region`, as the drawing of a whole cluster moves it, so
/// that every pixel is worked out from the same numbers as there.
fn moved(c: Circle, region: PixelRect) -> Circle {
    Circle {
        x: c.x - f64::from(region.x),
        y: c.y - f64::from(region.y),
        radius: c.radius,
    }
}

impl Standard<'_> {
    fn button(&self, at: usize) -> Option<Circle> {
        self.state.layout.button(TouchControl::BUTTONS[at])
    }

    /// The buttons that reach into `rect`.
    fn inside(&self, rect: PixelRect) -> u8 {
        (0..4).fold(0, |bits, at| {
            let inside = self
                .button(at)
                .is_some_and(|c| reaches(c, BUTTON_REACH, rect));
            bits | u8::from(inside) << at
        })
    }

    /// A patch over `rect` of `dpad` and the buttons of `members`, their circles moved into
    /// `origin`'s pixels.
    fn patch(
        &self,
        rect: PixelRect,
        dpad: Option<Circle>,
        members: u8,
        origin: PixelRect,
    ) -> Planned {
        #[allow(clippy::cast_possible_wrap)]
        let offset = (
            rect.x as i32 - origin.x as i32,
            rect.y as i32 - origin.y as i32,
        );
        let art = Art::Pad {
            dpad: dpad.map(|c| moved(c, origin)),
            style: self.state.layout.style,
            circles: std::array::from_fn(|at| {
                self.button(at)
                    .filter(|_| members & (1 << at) != 0)
                    .map(|c| moved(c, origin))
            }),
            mode: self.state.layout.mode,
            alpha: self.state.alpha,
        };
        let spec = PatchSpec { rect, offset, art };
        let held = self.held & members;
        let arrows = dpad.map_or(DpadDirections::default(), |_| self.state.dpad);
        Planned::Patch(spec, dpad_bits(arrows, held))
    }

    /// The patch of each group of buttons, in the cluster's rectangle.
    fn groups(&self, cluster: PixelRect) -> impl Iterator<Item = Option<Planned>> + '_ {
        button_groups(&self.state.layout)
            .into_iter()
            .map(move |members| {
                let mut bounds: Option<(f64, f64, f64, f64)> = None;
                for at in (0..4).filter(|at| members & (1 << at) != 0) {
                    if let Some(Circle { x, y, radius }) = self.button(at) {
                        let reach = radius * BUTTON_REACH + REGION_SLACK;
                        let (x0, y0, x1, y1) = (x - reach, y - reach, x + reach, y + reach);
                        bounds = Some(match bounds {
                            None => (x0, y0, x1, y1),
                            Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
                        });
                    }
                }
                let (x0, y0, x1, y1) = bounds?;
                let rect = PixelRect::clipped(x0, y0, x1, y1, self.screen)?;
                Some(self.patch(rect, None, members, cluster))
            })
    }

    /// The quads of a cross or an octagon: the control's square and the buttons'.
    fn with_pad(
        &self,
        dpad: Option<PixelRect>,
        cluster: Option<PixelRect>,
    ) -> Vec<Option<Planned>> {
        let circle = self.state.layout.dpad;
        // The buttons that reach into the control's square are drawn there too.
        let mut quads =
            vec![dpad.map(|rect| self.patch(rect, Some(circle), self.inside(rect), rect))];
        let Some(cluster) = cluster else {
            return quads;
        };
        if dpad.is_some() && reaches(circle, DPAD_REACH, cluster) {
            // The control reaches into the buttons' rectangle: one patch draws them all.
            let all = (0..4).fold(0, |bits, at| {
                bits | u8::from(self.button(at).is_some()) << at
            });
            quads.push(Some(self.patch(cluster, Some(circle), all, cluster)));
        } else {
            quads.extend(self.groups(cluster));
        }
        quads
    }

    /// The quads of a joystick: the stick in its own square, the buttons that reach into it over
    /// it, the stick again where it reaches into the buttons' square, then the buttons. The
    /// places stay the same whether there is a stick or not, so the buttons keep their images
    /// while the dynamic joystick comes and goes.
    fn with_stick(
        &self,
        dpad: Option<PixelRect>,
        cluster: Option<PixelRect>,
    ) -> Vec<Option<Planned>> {
        const FIRST_GROUP: usize = 6;
        let circle = self.state.layout.dpad;
        let stick = |rect: PixelRect| {
            let stick = Stick::new(rect, moved(circle, rect), self.state.knob, self.state.alpha);
            Planned::Stick(stick)
        };
        let groups = button_groups(&self.state.layout);
        let mut quads = vec![dpad.map(stick)];
        quads.extend(groups.iter().enumerate().map(|(at, &members)| {
            let rect = dpad.filter(|&rect| members & self.inside(rect) != 0)?;
            Some(Planned::Again(FIRST_GROUP + at, rect))
        }));
        quads.push(
            cluster
                .filter(|&rect| dpad.is_some() && reaches(circle, JOYSTICK_REACH, rect))
                .map(stick),
        );
        if let Some(cluster) = cluster {
            quads.extend(self.groups(cluster));
        }
        quads
    }
}

/// The quads `state` has on a `screen` sized screen, back to front.
fn plan(state: &HudState, screen: (u32, u32)) -> Vec<Option<Planned>> {
    let style = state.layout.style;
    if let Some(items) = &state.custom {
        return custom_patches(items, style, screen);
    }
    let [dpad, cluster] = hud_regions(&state.layout, screen);
    let standard = Standard {
        state,
        screen,
        held: (0..4).fold(0, |bits, at| bits | u8::from(state.held[at]) << at),
    };
    if is_joystick(style) {
        standard.with_stick(dpad, cluster)
    } else {
        standard.with_pad(dpad, cluster)
    }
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

/// One quad of the pad.
enum Quad<T> {
    Patch(Patch<T>),
    Stick { stick: Stick, image: T },
    Again(usize, PixelRect),
}

/// A quad to draw.
pub(crate) struct Drawn<'a, T> {
    /// Where the image lies on the screen.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the GPU's images hold their own place")
    )]
    pub rect: PixelRect,
    /// The part of the screen it is cut to.
    pub cut: Option<PixelRect>,
    pub image: &'a T,
}

/// The gamepad's quads and their images.
pub(crate) struct PadImages<T> {
    quads: Vec<Option<Quad<T>>>,
    /// The state the quads show.
    shown: Option<(HudState, (u32, u32))>,
    /// Some patch still has an image to prepare.
    pending: bool,
    visible: bool,
}

impl<T> Default for PadImages<T> {
    fn default() -> Self {
        Self {
            quads: Vec::new(),
            shown: None,
            pending: false,
            visible: false,
        }
    }
}

impl<T> PadImages<T> {
    /// Shows `state` on a `screen` sized screen; `None` hides the gamepad and keeps its images.
    /// A call that draws no patch anew also prepares one image, so the images of a layout are
    /// drawn over the frames that follow it.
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
            self.quads.clear();
        }
        let plan = plan(&state, screen);
        self.quads.truncate(plan.len());
        self.quads.resize_with(plan.len(), || None);
        let mut drawn_anew = false;
        for (slot, planned) in self.quads.iter_mut().zip(plan) {
            match planned {
                None => *slot = None,
                Some(Planned::Again(of, cut)) => *slot = Some(Quad::Again(of, cut)),
                Some(Planned::Stick(new)) => show_stick(store, slot, new),
                Some(Planned::Patch(spec, look)) => {
                    if !matches!(slot, Some(Quad::Patch(patch)) if patch.spec == spec) {
                        drawn_anew = true;
                        *slot = Some(Quad::Patch(Patch {
                            spec,
                            images: Vec::new(),
                            shared: None,
                            look,
                        }));
                    }
                    if let Some(Quad::Patch(patch)) = slot {
                        patch.show(store, look);
                    }
                }
            }
        }
        self.shown = Some((state, screen));
        // While a layout is being changed (a slider dragged) nothing is prepared for it.
        self.pending = true;
        if !drawn_anew {
            self.pending = self.prepare_one(store);
        }
    }

    #[cfg(test)]
    fn patches(&self) -> impl Iterator<Item = &Patch<T>> {
        self.quads.iter().flatten().filter_map(|quad| match quad {
            Quad::Patch(patch) => Some(patch),
            _ => None,
        })
    }

    /// Draws one missing image; returns whether there may be more.
    fn prepare_one<S: MaskStore<Image = T>>(&mut self, store: &mut S) -> bool {
        for quad in self.quads.iter_mut().flatten() {
            let Quad::Patch(patch) = quad else {
                continue;
            };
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

    /// The quads to draw now, back to front; none while the gamepad is hidden.
    pub(crate) fn drawn(&self) -> impl Iterator<Item = Drawn<'_, T>> {
        self.quads
            .iter()
            .flatten()
            .filter(|_| self.visible)
            .filter_map(|quad| match quad {
                Quad::Patch(patch) => Some(Drawn {
                    rect: patch.spec.rect,
                    cut: None,
                    image: patch.image()?,
                }),
                Quad::Stick { stick, image } => Some(Drawn {
                    rect: stick.rect,
                    cut: None,
                    image,
                }),
                Quad::Again(of, cut) => match self.quads.get(*of)? {
                    Some(Quad::Patch(patch)) => Some(Drawn {
                        rect: patch.spec.rect,
                        cut: Some(*cut),
                        image: patch.image()?,
                    }),
                    _ => None,
                },
            })
    }

    /// Bytes held, by the GPU and by the CPU: two a texel of every texture; on the CPU the
    /// shared textures' base and changes.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> (usize, usize) {
        self.patches().fold((0, 0), |(gpu, cpu), patch| {
            let images = patch.images.len() + usize::from(patch.shared.is_some());
            let kept = patch
                .shared
                .as_ref()
                .map_or(0, |shared| shared.base.len() + shared.kept());
            (gpu + images * patch.spec.rect.area() * 2, cpu + kept)
        })
    }
}

#[cfg(test)]
mod tests;
