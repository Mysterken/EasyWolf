//! The arithmetic of the GPU presenter, apart from the GPU: where the frame
//! lands on the screen, which source pixel each screen pixel shows, and the
//! patches of screen the gamepad is drawn on. Everything here mirrors what the
//! softbuffer path does ([`blit_framebuffer`](wolf_host::scaler::blit_framebuffer),
//! [`draw_hud`](crate::hud::draw_hud)), so the tests can hold the two to the
//! same result on any host.
//!
//! # Colour
//!
//! The softbuffer path puts the frame's bytes on the screen as they are, and
//! blends the gamepad over them in that encoded space. The GPU path does the
//! same: it draws into a non-sRGB surface, so nothing is converted, and it
//! blends the gamepad with a plain alpha blend. (An sRGB surface would blend in
//! linear light and the gamepad would look brighter.)
//!
//! # The gamepad as a mask
//!
//! The gamepad's layers are grays: dark glass under white highlights. Composited over any
//! picture they come to `picture * (1 - a) + c` for one coverage `a` and one premultiplied gray
//! `c` per pixel. Drawing the gamepad with the very code the CPU path uses over black leaves `c`
//! in each pixel, and over white leaves `255 * (1 - a) + c`, so the two drawings give both: the
//! mask holds `c` and `a` in two bytes a pixel, and the GPU blends `c` by `a` premultiplied. The
//! mask is drawn only for the screen areas the two clusters (directional control, buttons) can
//! touch, and again only when the gamepad's state changes.

use wolf_render::FrameBuffer;

use crate::hud::custom::{ItemView, draw_item};
use crate::hud::{Canvas, DpadView, draw_controls};
use crate::input::{Circle, DpadDirections, HudLayout, TouchControl, TouchTracker};
use wolf_host::scaler::Viewport;
use wolf_host::{DpadStyle, FilterMode, PortraitPosition, ScaleMode};

/// What the frame shader reads: where the frame is drawn and how big it and
/// the target are. Matches `FrameUniforms` in `frame.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameUniforms {
    /// The frame's place on the target: x, y, width, height in pixels.
    pub viewport: [u32; 4],
    /// The frame texture's width and height.
    pub source: [u32; 2],
    /// The target's width and height.
    pub target: [u32; 2],
    /// 0 reads the texel the CPU blit copies ([`FILTER_NEAREST`]), 1 samples the texture with the
    /// bilinear filter ([`FILTER_LINEAR`]), 2 samples it with the seams between texels smoothed
    /// only ([`FILTER_SHARP_BILINEAR`]), 3 draws the arcade monitor ([`FILTER_CRT`]) and 4 the
    /// handheld's LCD grid ([`FILTER_LCD`]).
    pub filter: u32,
    /// How the frame texture's bytes are ordered: [`CHANNELS_BGR`] for a frame the CPU drew
    /// ([`pack_frame`]'s softbuffer words), [`CHANNELS_RGB`] for one the scene renderer drew and
    /// the presenter copied in VRAM.
    pub channels: u32,
    /// The scene's size in the game's own pixels, which the retro filters follow when the
    /// texture holds a frame drawn at the display's resolution; 0 for the texture's size.
    pub logical_source: [u32; 2],
}

/// The size in display pixels a scene of `logical` game pixels is shown at on a `screen`, as
/// `scale_mode` and `portrait` place it: the size to draw a frame at so it is shown texel for
/// pixel. Each side is at least 1 and at most `max_edge`, the device's largest texture side.
pub fn display_size(
    logical: (u32, u32),
    screen: (u32, u32),
    scale_mode: ScaleMode,
    portrait: PortraitPosition,
    max_edge: u32,
) -> (u32, u32) {
    let v = Viewport::for_mode(
        scale_mode, portrait, logical.0, logical.1, screen.0, screen.1,
    );
    let max_edge = max_edge.max(1);
    (v.width.clamp(1, max_edge), v.height.clamp(1, max_edge))
}

/// [`FrameUniforms::channels`] of a frame packed by [`pack_frame`]: blue, green, red.
pub const CHANNELS_BGR: u32 = 0;
/// [`FrameUniforms::channels`] of a frame the scene renderer drew: red, green, blue.
pub const CHANNELS_RGB: u32 = 1;

/// [`FrameUniforms::filter`] of [`FilterMode::Nearest`].
pub const FILTER_NEAREST: u32 = 0;
/// [`FrameUniforms::filter`] of [`FilterMode::Linear`].
pub const FILTER_LINEAR: u32 = 1;
/// [`FrameUniforms::filter`] of [`FilterMode::SharpBilinear`].
pub const FILTER_SHARP_BILINEAR: u32 = 2;
/// [`FrameUniforms::filter`] of [`FilterMode::CrtScanlines`].
pub const FILTER_CRT: u32 = 3;
/// [`FrameUniforms::filter`] of [`FilterMode::LcdGrid`].
pub const FILTER_LCD: u32 = 4;

impl FrameUniforms {
    /// A `source` sized frame shown on a `target` sized screen as `scale_mode` and `portrait`
    /// place it ([`Viewport::for_mode`]), read without filtering.
    pub fn new(
        source: (u32, u32),
        target: (u32, u32),
        scale_mode: ScaleMode,
        portrait: PortraitPosition,
    ) -> Self {
        let v = Viewport::for_mode(scale_mode, portrait, source.0, source.1, target.0, target.1);
        Self {
            viewport: [v.x, v.y, v.width, v.height],
            source: [source.0, source.1],
            target: [target.0, target.1],
            filter: FILTER_NEAREST,
            channels: CHANNELS_BGR,
            logical_source: [0; 2],
        }
    }

    /// The same placement read from a texture holding red, green, blue when `rgb` (a frame the
    /// scene renderer drew), else blue, green, red.
    #[must_use]
    pub const fn with_rgb(mut self, rgb: bool) -> Self {
        self.channels = if rgb { CHANNELS_RGB } else { CHANNELS_BGR };
        self
    }

    /// The same placement with the retro filters following a scene of `size` game pixels.
    #[must_use]
    pub const fn with_logical_source(mut self, size: (u32, u32)) -> Self {
        self.logical_source = [size.0, size.1];
        self
    }

    /// The same placement with the frame sampled by `filter`.
    #[must_use]
    pub fn with_filter(mut self, filter: FilterMode) -> Self {
        self.filter = match filter {
            FilterMode::Nearest => FILTER_NEAREST,
            FilterMode::Linear => FILTER_LINEAR,
            FilterMode::SharpBilinear => FILTER_SHARP_BILINEAR,
            FilterMode::CrtScanlines => FILTER_CRT,
            FilterMode::LcdGrid => FILTER_LCD,
        };
        self
    }

    /// True when the frame covers no pixel: nothing is drawn.
    pub fn is_empty(&self) -> bool {
        self.viewport[2] == 0 || self.viewport[3] == 0
    }

    /// The viewport as the scaler states it.
    pub fn viewport(&self) -> Viewport {
        let [x, y, width, height] = self.viewport;
        Viewport {
            x,
            y,
            width,
            height,
        }
    }

    /// The source pixel under the screen pixel `(x, y)`, `None` in the black
    /// margins. This is the shader's integer arithmetic (`x * source / width`,
    /// the blit's), written once more for the tests.
    pub fn texel_at(&self, x: u32, y: u32) -> Option<(u32, u32)> {
        let [vx, vy, vw, vh] = self.viewport;
        let [sw, sh] = self.source;
        if vw == 0 || vh == 0 || x < vx || y < vy || x >= vx + vw || y >= vy + vh {
            return None;
        }
        let tx = ((x - vx) * sw / vw).min(sw.saturating_sub(1));
        let ty = ((y - vy) * sh / vh).min(sh.saturating_sub(1));
        Some((tx, ty))
    }
}

/// Packs `frame` for the frame texture (`Rgba8Unorm`) into `out`, replacing
/// its contents: the bytes of softbuffer's `0x00RRGGBB` pixel in memory order,
/// which is also what the launcher's pixels are, so the shader reads both the
/// same way (it puts the texture's red where blue is expected). `None` when
/// `frame` holds fewer pixels than its size says.
pub fn pack_frame(frame: &FrameBuffer, out: &mut Vec<u8>) -> Option<()> {
    let count = (frame.width as usize).checked_mul(frame.height as usize)?;
    let pixels = frame.pixels.get(..count)?;
    out.clear();
    out.resize(count.checked_mul(4)?, 0);
    let (texels, _) = out.as_chunks_mut::<4>();
    for (texel, color) in texels.iter_mut().zip(pixels) {
        *texel = [color.b, color.g, color.r, 0xFF];
    }
    Some(())
}

/// A rectangle of screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    /// Left edge, in pixels from the surface's left.
    pub x: u32,
    /// Top edge, in pixels from the surface's top.
    pub y: u32,
    /// Width, in pixels.
    pub width: u32,
    /// Height, in pixels.
    pub height: u32,
}

impl PixelRect {
    /// The rectangle `[x0, x1) x [y0, y1)` cut to the `screen`; `None` if
    /// nothing of it is left.
    fn clipped(x0: f64, y0: f64, x1: f64, y1: f64, screen: (u32, u32)) -> Option<Self> {
        let clamp = |v: f64, limit: u32| v.clamp(0.0, f64::from(limit));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (x0, y0, x1, y1) = (
            clamp(x0.floor(), screen.0) as u32,
            clamp(y0.floor(), screen.1) as u32,
            clamp(x1.ceil(), screen.0) as u32,
            clamp(y1.ceil(), screen.1) as u32,
        );
        (x1 > x0 && y1 > y0).then_some(Self {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }

    /// Pixels in the rectangle.
    pub fn area(&self) -> usize {
        self.width as usize * self.height as usize
    }

    /// True if the screen pixel `(x, y)` is inside.
    pub fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

/// How far past a circle's or an arm's edge the gamepad paints, in pixels, beyond
/// the halo of a held control: a border and the rounding of the pixel grid.
const REGION_SLACK: f64 = 3.0;

/// The halo of a held button reaches `radius * 1.18` from its center (`hud.rs`).
const BUTTON_REACH: f64 = 1.18;

/// The halo of a held D-pad arm is `radius * 0.05` wide, around arms that
/// reach `radius` from the center (`hud.rs`).
const DPAD_REACH: f64 = 1.05;

/// The joystick's knob, pulled to the base's rim, reaches its radius plus the knob's
/// (`0.38`) and the knob's halo (`1.18` times that) (`hud.rs`).
const JOYSTICK_REACH: f64 = 1.0 + 0.38 * 1.18;

/// The screen areas the directional control and the four buttons of `layout` can paint on a
/// `screen` sized screen, held or not: the control's square (none for drag to walk) and the box
/// around the diamond of buttons.
pub fn hud_regions(layout: &HudLayout, screen: (u32, u32)) -> [Option<PixelRect>; 2] {
    let factor = if matches!(
        layout.style,
        DpadStyle::Joystick | DpadStyle::DynamicJoystick
    ) {
        JOYSTICK_REACH
    } else {
        DPAD_REACH
    };
    let reach = layout.dpad.radius * factor + REGION_SLACK;
    let dpad = layout.dpad_visible.then(|| {
        PixelRect::clipped(
            layout.dpad.x - reach,
            layout.dpad.y - reach,
            layout.dpad.x + reach,
            layout.dpad.y + reach,
            screen,
        )
    });
    let dpad = dpad.flatten();
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    for control in TouchControl::BUTTONS {
        if let Some(Circle { x, y, radius }) = layout.button(control) {
            let reach = radius * BUTTON_REACH + REGION_SLACK;
            let (x0, y0, x1, y1) = (x - reach, y - reach, x + reach, y + reach);
            bounds = Some(match bounds {
                None => (x0, y0, x1, y1),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
            });
        }
    }
    let buttons = bounds.and_then(|(x0, y0, x1, y1)| PixelRect::clipped(x0, y0, x1, y1, screen));
    [dpad, buttons]
}

/// The screen area each control of the player's own layout can paint, held or not, in the order
/// of `items`: one patch per control, so a finger on one button redraws that button's mask
/// alone. A control that cannot be seen has none.
pub(crate) fn custom_regions(
    items: &[ItemView],
    style: DpadStyle,
    screen: (u32, u32),
) -> Vec<Option<PixelRect>> {
    let joystick = matches!(style, DpadStyle::Joystick | DpadStyle::DynamicJoystick);
    items
        .iter()
        .map(|view| {
            let reach = match (view.item.is_dpad(), joystick) {
                (false, _) => BUTTON_REACH,
                (true, true) => JOYSTICK_REACH,
                (true, false) => DPAD_REACH,
            };
            let (x0, y0, x1, y1) = view.item.bounds(reach);
            PixelRect::clipped(
                x0 - REGION_SLACK,
                y0 - REGION_SLACK,
                x1 + REGION_SLACK,
                y1 + REGION_SLACK,
                screen,
            )
        })
        .collect()
}

/// Everything the gamepad's look depends on besides the screen's size (which
/// the layout follows): two equal states draw the same mask.
#[derive(Debug, Clone, PartialEq)]
pub struct HudState {
    /// Where the pad is drawn.
    pub layout: HudLayout,
    /// What the standard translucency is multiplied by (the player's opacity setting).
    pub alpha: f32,
    /// The arrows held on the directional control.
    pub dpad: DpadDirections,
    /// Where the finger pulls the joystick's knob, if one is on the control.
    pub knob: Option<(f64, f64)>,
    /// Which of [`TouchControl::BUTTONS`] are held.
    pub held: [bool; 4],
    /// The player's own layout as it is drawn, one entry per control; `None` for the standard
    /// pad.
    pub(crate) custom: Option<Vec<ItemView>>,
}

impl HudState {
    /// The gamepad as it is drawn now; `None` while it is hidden.
    pub fn of(tracker: &TouchTracker) -> Option<Self> {
        let DpadView { directions, knob } = DpadView::of(tracker);
        tracker.shows_controls().then(|| Self {
            layout: *tracker.layout(),
            alpha: tracker.options().alpha_factor(),
            dpad: directions,
            knob,
            held: TouchControl::BUTTONS.map(|control| tracker.is_held(control)),
            custom: tracker.custom_items(),
        })
    }

    /// The screen areas the gamepad has a patch for on a `screen` sized screen: the D-pad's and
    /// the buttons' ([`hud_regions`]), or one for each control of the player's own layout.
    pub fn regions(&self, screen: (u32, u32)) -> Vec<Option<PixelRect>> {
        match &self.custom {
            Some(items) => custom_regions(items, self.layout.style, screen),
            None => hud_regions(&self.layout, screen).to_vec(),
        }
    }

    /// Which patches must be drawn again when the pad goes from `shown` (`None`: nothing is on
    /// the GPU yet) to this state, one flag per patch of [`Self::regions`]. A change of layout or
    /// of opacity redraws all, as the masks carry both; a finger moving on the D-pad redraws only
    /// its mask, one on a button only the buttons'; of the player's own layout only the controls
    /// that changed.
    pub fn patches_to_redraw(&self, shown: Option<&Self>, patches: usize) -> Vec<bool> {
        let Some(before) = shown else {
            return vec![true; patches];
        };
        match (&before.custom, &self.custom) {
            (Some(was), Some(now)) if before.layout.style == self.layout.style => {
                (0..patches).map(|at| was.get(at) != now.get(at)).collect()
            }
            (None, None) => {
                let layout_changed = before.layout != self.layout || before.alpha != self.alpha;
                vec![
                    layout_changed || before.dpad != self.dpad || before.knob != self.knob,
                    layout_changed || before.held != self.held,
                ]
            }
            _ => vec![true; patches],
        }
    }

    fn is_held(&self, control: TouchControl) -> bool {
        TouchControl::BUTTONS
            .iter()
            .position(|&c| c == control)
            .is_some_and(|index| self.held[index])
    }

    /// The gamepad over `region`, two bytes per pixel, rows from the top: the premultiplied
    /// gray and the coverage (see the module's notes), found from the gamepad drawn over black
    /// and over white by the code the softbuffer path draws it with.
    pub fn mask(&self, region: PixelRect) -> Vec<u8> {
        let (dx, dy) = (f64::from(region.x), f64::from(region.y));
        let moved = |c: Circle| Circle {
            x: c.x - dx,
            y: c.y - dy,
            radius: c.radius,
        };
        let layout = HudLayout {
            dpad: moved(self.layout.dpad),
            confirm: moved(self.layout.confirm),
            cancel: moved(self.layout.cancel),
            sub: moved(self.layout.sub),
            dash: moved(self.layout.dash),
            ..self.layout
        };
        let view = DpadView {
            directions: self.dpad,
            knob: self.knob,
        };
        mask_of(region, |canvas| {
            canvas.set_alpha(self.alpha);
            draw_controls(canvas, &layout, &view, |c| self.is_held(c));
        })
    }

    /// The control `index` of the player's own layout over `region`, as [`Self::mask`] holds
    /// the standard pad; empty (nothing covered) for a control the layout does not have.
    pub fn custom_mask(&self, index: usize, region: PixelRect) -> Vec<u8> {
        let Some(view) = self.custom.as_deref().and_then(|items| items.get(index)) else {
            return vec![0; region.area() * 2];
        };
        let mut moved = view.clone();
        moved.item.circle.x -= f64::from(region.x);
        moved.item.circle.y -= f64::from(region.y);
        mask_of(region, |canvas| {
            draw_item(canvas, &moved, self.layout.style)
        })
    }
}

/// The gray and the coverage of what `draw` paints on a `region` sized canvas, two bytes per
/// pixel: drawn over black and over white, which tells the two apart.
fn mask_of(region: PixelRect, draw: impl Fn(&mut Canvas<'_>)) -> Vec<u8> {
    let draw_over = |backdrop: u32| {
        let mut pixels = vec![backdrop; region.area()];
        if let Some(mut canvas) = Canvas::new(&mut pixels, region.width, region.height) {
            draw(&mut canvas);
        }
        // The red byte of `0x00RRGGBB`.
        pixels
            .into_iter()
            .map(|p| p.to_le_bytes()[2])
            .collect::<Vec<u8>>()
    };
    let over_black = draw_over(0);
    let over_white = draw_over(0x00FF_FFFF);
    over_black
        .into_iter()
        .zip(over_white)
        .flat_map(|(gray, white)| {
            // `white = 255 * (1 - a) + gray`, so `a = 255 - (white - gray)`.
            let coverage = 255u8.saturating_sub(white.saturating_sub(gray));
            [gray, coverage]
        })
        .collect()
}

/// The surface format to draw into: `Rgba8Unorm` or `Bgra8Unorm`, which put the
/// bytes on the screen as they are. `None` when only converting (sRGB) formats
/// are offered, which would change the gamepad's look: the CPU path stays.
pub fn pick_surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat::{Bgra8Unorm, Rgba8Unorm};
    [Rgba8Unorm, Bgra8Unorm]
        .into_iter()
        .find(|format| formats.contains(format))
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)]
mod tests {
    use super::*;
    use crate::hud::draw_hud;
    use pretty_assertions::assert_eq;
    use wolf_host::custom_controls::OrientationLayout;
    use wolf_host::scaler::{blit_framebuffer, blit_framebuffer_mode, to_surface_pixel};
    use wolf_render::Color;

    /// The inner display both ways, the outer one, and the screens the scaler's own
    /// tests worry about: whole-number fits, fractional fits and a screen smaller than
    /// the frame.
    const SCREENS: [(u32, u32); 9] = [
        (2344, 2156),
        (2156, 2344),
        (1060, 2376),
        (2400, 1080),
        (1080, 2400),
        (640, 480),
        (1280, 960),
        (500, 300),
        (97, 53),
    ];

    /// A frame whose every pixel differs from its neighbours.
    fn frame() -> FrameBuffer {
        let mut frame = FrameBuffer::new(640, 480);
        for y in 0..480usize {
            for x in 0..640usize {
                frame.pixels[y * 640 + x] = Color::rgb(
                    (x * 7 + y) as u8,
                    (x / 3 + y * 5) as u8,
                    ((x ^ y) * 3) as u8,
                );
            }
        }
        frame
    }

    /// What the frame shader puts on the screen, pixel by pixel.
    fn shaded(frame: &FrameBuffer, screen: (u32, u32), portrait: PortraitPosition) -> Vec<u32> {
        let uniforms = FrameUniforms::new(
            (frame.width, frame.height),
            screen,
            ScaleMode::AspectFit,
            portrait,
        );
        let mut packed = Vec::new();
        pack_frame(frame, &mut packed).unwrap();
        let mut out = Vec::with_capacity(screen.0 as usize * screen.1 as usize);
        for y in 0..screen.1 {
            for x in 0..screen.0 {
                out.push(match uniforms.texel_at(x, y) {
                    None => 0,
                    Some((tx, ty)) => {
                        let i = (ty * frame.width + tx) as usize * 4;
                        // The texture's red holds blue; the shader swaps them back.
                        let [r, g, b] = [packed[i + 2], packed[i + 1], packed[i]];
                        u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
                    }
                });
            }
        }
        out
    }

    #[test]
    fn the_frame_shader_shows_what_the_blit_shows() {
        let frame = frame();
        for screen in SCREENS {
            let mut blit = vec![0xDEAD_BEEF; screen.0 as usize * screen.1 as usize];
            let viewport = blit_framebuffer(&frame, &mut blit, screen.0, screen.1);
            let uniforms = FrameUniforms::new(
                (640, 480),
                screen,
                ScaleMode::AspectFit,
                PortraitPosition::Center,
            );
            assert_eq!(uniforms.viewport(), viewport, "{screen:?}");
            assert!(
                shaded(&frame, screen, PortraitPosition::Center) == blit,
                "{screen:?}: pixels differ"
            );
        }
    }

    #[test]
    fn the_frame_shader_shows_what_the_top_aligned_blit_shows() {
        let frame = frame();
        for screen in SCREENS {
            for mode in [ScaleMode::AspectFit, ScaleMode::IntegerScale] {
                let mut blit = vec![0xDEAD_BEEF; screen.0 as usize * screen.1 as usize];
                let viewport = blit_framebuffer_mode(
                    mode,
                    PortraitPosition::Top,
                    &frame,
                    &mut blit,
                    screen.0,
                    screen.1,
                );
                let uniforms = FrameUniforms::new((640, 480), screen, mode, PortraitPosition::Top);
                assert_eq!(uniforms.viewport(), viewport, "{mode:?} {screen:?}");
                if mode == ScaleMode::AspectFit {
                    assert!(
                        shaded(&frame, screen, PortraitPosition::Top) == blit,
                        "{screen:?}: pixels differ"
                    );
                }
            }
        }
    }

    #[test]
    fn a_portrait_screen_pins_the_frame_under_the_top_margin_and_a_landscape_one_does_not() {
        let at = |w, h, portrait| {
            FrameUniforms::new((640, 480), (w, h), ScaleMode::AspectFit, portrait).viewport()
        };
        // The cover display: 2 % of 2376 is 48 px; the frame is full width, 795 px high.
        let top = at(1060, 2376, PortraitPosition::Top);
        assert_eq!((top.x, top.y, top.width, top.height), (0, 48, 1060, 795));
        assert_eq!(
            at(1060, 2376, PortraitPosition::Center).y,
            790,
            "centered as before"
        );
        // Landscape and square-ish screens are centered whatever the choice.
        for (w, h) in [(2400, 1080), (2344, 2156), (1920, 1440)] {
            assert_eq!(
                at(w, h, PortraitPosition::Top),
                at(w, h, PortraitPosition::Center),
                "{w}x{h}"
            );
        }
    }

    #[test]
    fn the_phones_screens_letterbox_as_before() {
        // The scaler's rules on the phone's two displays. A whole-number fit has to cover
        // 65 % of the screen: 3x (1920 x 1440) covers 55 % of the inner display, so
        // it is fitted by the fraction that just fits instead: 2344 / 640 = 3.6625,
        // 2156 / 640 = 3.36875; on the outer display the fit is 1060 / 640 = 1.65625.
        let viewport = |w, h| {
            FrameUniforms::new(
                (640, 480),
                (w, h),
                ScaleMode::AspectFit,
                PortraitPosition::Center,
            )
            .viewport()
        };
        let at = |x, y, width, height| Viewport {
            x,
            y,
            width,
            height,
        };
        assert_eq!(viewport(2344, 2156), at(0, 199, 2344, 1758));
        assert_eq!(viewport(2156, 2344), at(0, 363, 2156, 1617));
        assert_eq!(viewport(1060, 2376), at(0, 790, 1060, 795));
        // 2x (1280 x 960) covers 47 % of a 2400 x 1080 phone: fractional again, 2.25x.
        assert_eq!(viewport(2400, 1080), at(480, 0, 1440, 1080));
        // A screen the whole-number scale fills is shown at that scale.
        assert_eq!(viewport(1920, 1440), at(0, 0, 1920, 1440));
    }

    #[test]
    fn an_empty_frame_or_screen_draws_nothing() {
        assert!(
            FrameUniforms::new(
                (0, 0),
                (100, 100),
                ScaleMode::AspectFit,
                PortraitPosition::Center
            )
            .is_empty()
        );
        assert!(
            FrameUniforms::new(
                (640, 480),
                (0, 100),
                ScaleMode::AspectFit,
                PortraitPosition::Center
            )
            .is_empty()
        );
        assert_eq!(
            FrameUniforms::new(
                (640, 480),
                (0, 100),
                ScaleMode::AspectFit,
                PortraitPosition::Center
            )
            .texel_at(0, 0),
            None
        );
    }

    #[test]
    fn the_scale_mode_places_the_frame() {
        let screen = (2400, 1080);
        let place = |mode| FrameUniforms::new((640, 480), screen, mode, PortraitPosition::Center);
        assert_eq!(
            place(ScaleMode::AspectFit).viewport(),
            Viewport::fit(640, 480, 2400, 1080)
        );
        // 2x in the middle of the screen, black around it.
        let integer = place(ScaleMode::IntegerScale);
        assert_eq!(integer.viewport.map(u64::from), [560, 60, 1280, 960]);
        assert_eq!(integer.texel_at(559, 500), None);
        assert_eq!(integer.texel_at(560, 60), Some((0, 0)));
        assert_eq!(integer.texel_at(1839, 1019), Some((639, 479)));
        // Every source pixel is the same size on the screen.
        assert_eq!(integer.texel_at(562, 62), Some((1, 1)));
        // The stretched frame covers the screen and its corners are the frame's.
        let stretch = place(ScaleMode::Stretch);
        assert_eq!(stretch.viewport, [0, 0, 2400, 1080]);
        assert_eq!(stretch.texel_at(0, 0), Some((0, 0)));
        assert_eq!(stretch.texel_at(2399, 1079), Some((639, 479)));
        assert_eq!(stretch.texel_at(1200, 540), Some((320, 240)));
    }

    #[test]
    fn a_frame_drawn_at_the_display_size_is_placed_texel_for_pixel() {
        let modes = [
            ScaleMode::AspectFit,
            ScaleMode::IntegerScale,
            ScaleMode::Stretch,
        ];
        let portraits = [PortraitPosition::Center, PortraitPosition::Top];
        for screen in SCREENS {
            for logical in [(320, 240), (640, 480), (854, 480), (800, 608)] {
                for (scale, portrait) in modes
                    .into_iter()
                    .flat_map(|s| portraits.into_iter().map(move |p| (s, p)))
                {
                    let game = FrameUniforms::new(logical, screen, scale, portrait);
                    let size = display_size(logical, screen, scale, portrait, 16_384);
                    let shown = FrameUniforms::new(size, screen, scale, portrait);
                    if game.is_empty() {
                        continue;
                    }
                    let what = format!("{logical:?} on {screen:?}, {scale:?} {portrait:?}");
                    assert_eq!(shown.viewport(), game.viewport(), "{what}");
                    assert_eq!(size, (game.viewport[2], game.viewport[3]), "{what}");
                }
            }
        }
    }

    #[test]
    fn the_display_size_stays_within_the_devices_textures() {
        let (scale, portrait) = (ScaleMode::Stretch, PortraitPosition::Center);
        assert_eq!(
            display_size((320, 240), (4000, 3000), scale, portrait, 2048),
            (2048, 2048)
        );
        assert_eq!(
            display_size((320, 240), (0, 0), scale, portrait, 2048),
            (1, 1)
        );
    }

    #[test]
    fn the_logical_source_changes_only_its_field() {
        let screen = (2400, 1080);
        let plain = FrameUniforms::new(
            (1440, 1080),
            screen,
            ScaleMode::AspectFit,
            PortraitPosition::Center,
        );
        assert_eq!(plain.logical_source, [0, 0]);
        let logical = plain.with_logical_source((320, 240));
        assert_eq!(logical.logical_source, [320, 240]);
        assert_eq!(logical.with_logical_source((0, 0)), plain);
        assert_eq!(size_of::<FrameUniforms>(), 48);
    }

    #[test]
    fn the_filter_mode_sets_only_the_filter_flag() {
        let nearest = FrameUniforms::new(
            (640, 480),
            (2400, 1080),
            ScaleMode::AspectFit,
            PortraitPosition::Center,
        );
        assert_eq!(nearest.filter, FILTER_NEAREST);
        let linear = nearest.with_filter(FilterMode::Linear);
        assert_eq!(linear.filter, FILTER_LINEAR);
        assert_eq!(
            FrameUniforms {
                filter: FILTER_NEAREST,
                ..linear
            },
            nearest
        );
        assert_eq!(linear.with_filter(FilterMode::Nearest), nearest);
    }

    #[test]
    fn a_frame_the_scene_renderer_drew_is_read_red_first() {
        let cpu = FrameUniforms::new(
            (640, 480),
            (1920, 1080),
            ScaleMode::default(),
            PortraitPosition::default(),
        );
        assert_eq!(cpu.channels, CHANNELS_BGR, "pack_frame's blue, green, red");
        let gpu = cpu.with_rgb(true);
        assert_eq!(gpu.channels, CHANNELS_RGB);
        assert_eq!(
            FrameUniforms {
                channels: CHANNELS_BGR,
                ..gpu
            },
            cpu
        );
        assert_eq!(gpu.with_rgb(false), cpu);
    }

    #[test]
    fn the_launcher_texture_is_shown_one_to_one() {
        // The launcher is drawn at the screen's size, so the same shader shows it
        // untouched.
        for screen in SCREENS {
            let uniforms = FrameUniforms::new(
                screen,
                screen,
                ScaleMode::AspectFit,
                PortraitPosition::Center,
            );
            assert_eq!(
                uniforms.viewport(),
                Viewport::fit(screen.0, screen.1, screen.0, screen.1)
            );
            for (x, y) in [
                (0, 0),
                (screen.0 - 1, screen.1 - 1),
                (screen.0 / 2, screen.1 / 3),
            ] {
                assert_eq!(uniforms.texel_at(x, y), Some((x, y)), "{screen:?}");
            }
        }
    }

    #[test]
    fn a_packed_frame_is_the_scalers_pixel_in_memory_order() {
        let mut frame = FrameBuffer::new(2, 1);
        frame.pixels = vec![Color::rgba(1, 2, 3, 4), Color::rgb(250, 0, 9)];
        let mut out = vec![7; 99];
        pack_frame(&frame, &mut out).unwrap();
        assert_eq!(out, vec![3, 2, 1, 255, 9, 0, 250, 255]);
        for (texel, color) in out.chunks(4).zip(&frame.pixels) {
            assert_eq!(
                u32::from_le_bytes([texel[0], texel[1], texel[2], 0]),
                to_surface_pixel(*color)
            );
        }
        frame.pixels.pop();
        assert_eq!(
            pack_frame(&frame, &mut out),
            None,
            "fewer pixels than its size"
        );
    }

    const BACKDROP: u32 = 0x0020_4060;

    /// The gamepad blended over `base` as the GPU does it: the mask's premultiplied gray over
    /// the picture by the mask's coverage.
    fn composited(base: u32, gray: u8, coverage: u8) -> u32 {
        let (gray, a) = (u32::from(gray), u32::from(coverage));
        let mix = |shift: u32| {
            let below = (base >> shift) & 0xFF;
            ((255 * gray + below * (255 - a) + 127) / 255).min(255) << shift
        };
        mix(16) | mix(8) | mix(0)
    }

    /// A tracker for `screen` with some controls held.
    fn tracker(screen: (u32, u32), held: &[TouchControl]) -> TouchTracker {
        tracker_with(screen, held, crate::input::PadOptions::default())
    }

    /// The gamepads the player can make: the standard one, a big opaque left-handed one, and a
    /// small faint one.
    fn pad_options() -> [crate::input::PadOptions; 3] {
        use crate::input::PadOptions;
        [
            PadOptions::default(),
            PadOptions {
                opacity: 1.0,
                scale: 1.4,
                left_handed: true,
                ..PadOptions::default()
            },
            PadOptions {
                opacity: 0.1,
                scale: 0.6,
                ..PadOptions::default()
            },
        ]
    }

    fn tracker_with(
        screen: (u32, u32),
        held: &[TouchControl],
        options: crate::input::PadOptions,
    ) -> TouchTracker {
        let mut tracker = TouchTracker::new(screen.0, screen.1);
        tracker.set_options(options);
        for (id, control) in (1u64..).zip(held) {
            let layout = *tracker.layout();
            let (x, y) = match control {
                TouchControl::Dpad => (layout.dpad.x + layout.dpad.radius * 0.6, layout.dpad.y),
                other => {
                    let c = layout.button(*other).unwrap();
                    (c.x, c.y)
                }
            };
            tracker.press(id, x, y);
        }
        tracker
    }

    /// Holds the GPU's masks for `tracker` to the softbuffer path's drawing of the same
    /// gamepad on a `screen` sized screen.
    fn assert_masks_match(screen: (u32, u32), tracker: &TouchTracker, what: &str) {
        let mut cpu = vec![BACKDROP; screen.0 as usize * screen.1 as usize];
        draw_hud(&mut cpu, screen.0, screen.1, tracker);

        let state = HudState::of(tracker).expect("the gamepad is shown");
        let patches: Vec<(usize, PixelRect)> = state
            .regions(screen)
            .into_iter()
            .enumerate()
            .filter_map(|(at, region)| Some((at, region?)))
            .collect();
        let regions: Vec<PixelRect> = patches.iter().map(|&(_, region)| region).collect();
        let mut gpu = vec![BACKDROP; cpu.len()];
        for &(at, region) in &patches {
            let mask = if state.custom.is_some() {
                state.custom_mask(at, region)
            } else {
                state.mask(region)
            };
            assert_eq!(mask.len(), region.area() * 2);
            for ry in 0..region.height {
                for rx in 0..region.width {
                    let at = ((region.y + ry) * screen.0 + region.x + rx) as usize;
                    let texel = (ry * region.width + rx) as usize * 2;
                    gpu[at] = composited(BACKDROP, mask[texel], mask[texel + 1]);
                }
            }
        }
        let mut worst = 0;
        let mut differing = 0usize;
        for (i, (a, b)) in cpu.iter().zip(&gpu).enumerate() {
            if a == b {
                continue;
            }
            differing += 1;
            for shift in [0, 8, 16] {
                let (a, b) = ((a >> shift) & 0xFF, (b >> shift) & 0xFF);
                worst = worst.max(a.abs_diff(b));
            }
            let (x, y) = (i as u32 % screen.0, i as u32 / screen.0);
            assert!(
                regions.iter().any(|r| r.contains(x, y)) || a == &BACKDROP,
                "{screen:?} {what}: the gamepad paints ({x}, {y}) outside its regions"
            );
        }
        // Both blend in 8 bits, in a different order, and each translucent layer (glass, pane,
        // rim, glyph, specular ring, hub) rounds once more, in the two drawings the mask is made
        // from. The glass is a faint blue-tinted gray and the mask holds one gray, so blue is a
        // few levels off at full opacity: six levels apart at most.
        assert!(
            worst <= 6,
            "{screen:?} {what}: {worst} levels apart on {differing} pixels"
        );
    }

    #[test]
    fn the_gamepad_masks_land_where_the_softbuffer_gamepad_is_drawn() {
        let states: [&[TouchControl]; 4] = [
            &[],
            &[TouchControl::Dpad],
            &[TouchControl::Confirm, TouchControl::Dash],
            &[TouchControl::Dpad, TouchControl::Cancel, TouchControl::Sub],
        ];
        for (screen, options) in [(2344, 2156), (2156, 2344), (1060, 2376), (2400, 1080)]
            .into_iter()
            .flat_map(|screen| pad_options().into_iter().map(move |o| (screen, o)))
        {
            for held in states {
                let tracker = tracker_with(screen, held, options);
                assert_masks_match(screen, &tracker, &format!("{held:?}"));
            }
        }
    }

    #[test]
    fn the_masks_of_every_directional_style_match_the_softbuffer_gamepad() {
        for style in [
            DpadStyle::Cross4Way,
            DpadStyle::Octagon8Way,
            DpadStyle::Joystick,
            DpadStyle::DynamicJoystick,
        ] {
            for screen in [(2400, 1080), (1080, 2400), (2344, 2156)] {
                for finger in [
                    None,
                    Some((0.0, 0.8)),
                    Some((135.0, 0.5)),
                    Some((300.0, 3.0)),
                ] {
                    let mut tracker = TouchTracker::new(screen.0, screen.1);
                    tracker.set_options(crate::input::PadOptions {
                        style,
                        ..crate::input::PadOptions::default()
                    });
                    if let Some((degrees, fraction)) = finger {
                        let d = tracker.layout().dpad;
                        let angle = f64::to_radians(degrees);
                        tracker.press(1, d.x + d.radius * 0.5, d.y);
                        tracker.moved(
                            1,
                            d.x + angle.cos() * d.radius * fraction,
                            d.y + angle.sin() * d.radius * fraction,
                        );
                    }
                    assert_masks_match(screen, &tracker, &format!("{style:?} {finger:?}"));
                }
            }
        }
    }

    #[test]
    fn a_dark_glass_layer_is_dark_in_the_mask() {
        // The gamepad's glass tints what is under it darker where only the glass is.
        let tracker = tracker((2400, 1080), &[]);
        let state = HudState::of(&tracker).unwrap();
        let [_, buttons] = hud_regions(&state.layout, (2400, 1080)).map(Option::unwrap);
        let mask = state.mask(buttons);
        let c = state.layout.cancel;
        let (rx, ry) = (
            (c.x - c.radius * 0.8 - f64::from(buttons.x)) as u32,
            (c.y - f64::from(buttons.y)) as u32,
        );
        let texel = (ry * buttons.width + rx) as usize * 2;
        let (gray, coverage) = (mask[texel], mask[texel + 1]);
        assert!(coverage > 0, "the glass covers");
        let bright_backdrop = 0x00F0_F0F0;
        let over = composited(bright_backdrop, gray, coverage);
        assert!(over < bright_backdrop, "the glass darkens a bright picture");
        let dark_backdrop = 0x0010_1010;
        assert!(
            composited(dark_backdrop, gray, coverage) > dark_backdrop,
            "and the pane lightens a dark one"
        );
    }

    #[test]
    fn the_regions_hold_every_pixel_the_gamepad_changes() {
        for (screen, options) in [
            (2344, 2156),
            (2156, 2344),
            (1060, 2376),
            (2400, 1080),
            (480, 640),
        ]
        .into_iter()
        .flat_map(|screen| pad_options().into_iter().map(move |o| (screen, o)))
        {
            let tracker = tracker_with(
                screen,
                &[
                    TouchControl::Dpad,
                    TouchControl::Confirm,
                    TouchControl::Cancel,
                    TouchControl::Sub,
                    TouchControl::Dash,
                ],
                options,
            );
            let mut cpu = vec![BACKDROP; screen.0 as usize * screen.1 as usize];
            draw_hud(&mut cpu, screen.0, screen.1, &tracker);
            let regions = hud_regions(tracker.layout(), screen);
            let regions: Vec<PixelRect> = regions.into_iter().flatten().collect();
            for (i, pixel) in cpu.iter().enumerate() {
                if *pixel != BACKDROP {
                    let (x, y) = (i as u32 % screen.0, i as u32 / screen.0);
                    assert!(
                        regions.iter().any(|r| r.contains(x, y)),
                        "{screen:?}: ({x}, {y}) is painted outside the regions"
                    );
                }
            }
        }
    }

    #[test]
    fn the_regions_are_small_and_on_the_screen() {
        for screen in [(2344, 2156), (2156, 2344), (1060, 2376)] {
            let layout = HudLayout::new(screen.0, screen.1);
            let regions = hud_regions(&layout, screen);
            let total: usize = regions.iter().flatten().map(PixelRect::area).sum();
            for r in regions.iter().flatten() {
                assert!(r.x + r.width <= screen.0 && r.y + r.height <= screen.1);
            }
            // Half a megabyte of masks at most (the buttons' box is mostly empty corners),
            // not a screen's 5 million pixels.
            assert!(total < 600_000, "{screen:?}: {total}");
        }
    }

    #[test]
    fn regions_off_the_screen_are_dropped() {
        let layout = HudLayout::new(2344, 2156);
        assert_eq!(hud_regions(&layout, (0, 0)), [None, None]);
        // A layout made for another size is cut, not rejected.
        let [dpad, buttons] = hud_regions(&layout, (300, 300));
        assert!(dpad.is_none_or(|r| r.x + r.width <= 300));
        assert!(buttons.is_none_or(|r| r.x + r.width <= 300));
    }

    #[test]
    fn the_gamepad_state_follows_what_is_held() {
        let idle = tracker((2344, 2156), &[]);
        let held = tracker((2344, 2156), &[TouchControl::Dash]);
        assert_eq!(HudState::of(&idle), HudState::of(&idle));
        assert_ne!(HudState::of(&idle), HudState::of(&held));
        assert_ne!(
            HudState::of(&idle),
            HudState::of(&tracker((2156, 2344), &[])),
            "the layout is part of the state"
        );
        let mut hidden = tracker((2344, 2156), &[]);
        hidden.set_enabled(false);
        assert_eq!(HudState::of(&hidden), None);
        // The player's settings are part of the state, and a hidden layout shows nothing.
        for options in &pad_options()[1..] {
            assert_ne!(
                HudState::of(&idle),
                HudState::of(&tracker_with((2344, 2156), &[], *options))
            );
        }
        let mut faint = tracker((2344, 2156), &[]);
        faint.set_options(crate::input::PadOptions {
            opacity: 0.9,
            ..crate::input::PadOptions::default()
        });
        assert_ne!(
            HudState::of(&idle),
            HudState::of(&faint),
            "the opacity alone"
        );
        let mut gone = tracker((2344, 2156), &[]);
        gone.set_options(crate::input::PadOptions {
            layout: wolf_host::PadLayout::Off,
            ..crate::input::PadOptions::default()
        });
        assert_eq!(HudState::of(&gone), None, "an off layout shows nothing");
        // A smaller pad is drawn smaller than the standard one.
        let mut compact = tracker((2344, 2156), &[]);
        compact.set_options(crate::input::PadOptions {
            scale: 0.6,
            ..crate::input::PadOptions::default()
        });
        let (standard, compact) = (
            HudState::of(&idle).unwrap(),
            HudState::of(&compact).expect("the small pad is drawn"),
        );
        assert!(compact.layout.dpad.radius < standard.layout.dpad.radius);
    }

    /// A layout of every kind of control, spread so that no two touch: the D-pad, a round
    /// button, a pill, a toggling button, each at a size and opacity of its own.
    fn custom_layout() -> OrientationLayout {
        use wolf_host::custom_controls::{
            AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, TouchControlKind,
            TouchControlSpec,
        };
        let button = |id, nx, ny, shape, behavior| {
            let kind = TouchControlKind::Button {
                target: ControlTarget::Dik(0x10),
                behavior,
                label: "Qk".to_owned(),
                shape,
            };
            TouchControlSpec::new(id, kind, AnchorCorner::TopLeft, nx, ny)
        };
        let mut faint = button(4, 0.62, 0.55, ButtonShape::Circle, ButtonBehavior::Toggle);
        faint.opacity = Some(0.2);
        faint.scale = 1.6;
        let list = vec![
            TouchControlSpec::new(1, TouchControlKind::Dpad, AnchorCorner::TopLeft, 0.2, 0.7),
            button(2, 0.45, 0.2, ButtonShape::Circle, ButtonBehavior::Momentary),
            button(3, 0.75, 0.3, ButtonShape::Pill, ButtonBehavior::Momentary),
            faint,
        ];
        OrientationLayout {
            portrait: list.clone(),
            landscape: list,
        }
    }

    #[test]
    fn the_masks_of_the_players_own_layout_match_the_softbuffer_drawing() {
        for style in [DpadStyle::Cross4Way, DpadStyle::Joystick] {
            for screen in [(2400, 1080), (1080, 2400)] {
                for held in [&[1u32][..], &[], &[2, 3], &[2, 3, 4]] {
                    let mut tracker = TouchTracker::new(screen.0, screen.1);
                    tracker.set_options(crate::input::PadOptions {
                        style,
                        ..crate::input::PadOptions::default()
                    });
                    tracker.set_custom_layout(Some(custom_layout()));
                    for (finger, id) in (1u64..).zip(held) {
                        let item = tracker.custom_pad().unwrap().item(*id).unwrap().clone();
                        let reach = if item.is_dpad() {
                            0.6 * item.circle.radius
                        } else {
                            0.0
                        };
                        tracker.press(finger, item.circle.x + reach, item.circle.y);
                    }
                    assert_masks_match(screen, &tracker, &format!("custom {style:?} {held:?}"));
                }
            }
        }
    }

    #[test]
    fn a_held_custom_button_redraws_only_its_own_patch() {
        let screen = (2400, 1080);
        let mut tracker = TouchTracker::new(screen.0, screen.1);
        tracker.set_custom_layout(Some(custom_layout()));
        let idle = HudState::of(&tracker).unwrap();
        let item = tracker.custom_pad().unwrap().item(3).unwrap().clone();
        tracker.press(1, item.circle.x, item.circle.y);
        let held = HudState::of(&tracker).unwrap();
        let patches = idle.regions(screen).len();
        assert_eq!(patches, 4);
        assert_eq!(
            held.patches_to_redraw(Some(&idle), patches),
            vec![false, false, true, false]
        );
        assert_eq!(held.patches_to_redraw(None, patches), vec![true; 4]);
        // Going back to the standard pad redraws everything.
        tracker.set_custom_layout(None);
        let standard = HudState::of(&tracker).unwrap();
        assert_eq!(standard.patches_to_redraw(Some(&held), 2), vec![true, true]);
    }

    #[test]
    fn a_held_control_changes_the_mask_only_in_its_region() {
        let screen = (2344, 2156);
        let idle = HudState::of(&tracker(screen, &[])).unwrap();
        let held = HudState::of(&tracker(screen, &[TouchControl::Dpad])).unwrap();
        let [dpad, buttons] = hud_regions(&idle.layout, screen).map(Option::unwrap);
        assert_ne!(idle.mask(dpad), held.mask(dpad));
        assert_eq!(idle.mask(buttons), held.mask(buttons));
    }

    #[test]
    fn only_non_converting_surface_formats_are_taken() {
        use wgpu::TextureFormat::{
            Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb, Rgba16Float,
        };
        assert_eq!(
            pick_surface_format(&[Rgba8UnormSrgb, Bgra8Unorm, Rgba8Unorm]),
            Some(Rgba8Unorm)
        );
        assert_eq!(
            pick_surface_format(&[Bgra8UnormSrgb, Bgra8Unorm]),
            Some(Bgra8Unorm)
        );
        assert_eq!(pick_surface_format(&[Rgba8UnormSrgb, Bgra8UnormSrgb]), None);
        assert_eq!(pick_surface_format(&[Rgba16Float]), None);
        assert_eq!(pick_surface_format(&[]), None);
    }
}
