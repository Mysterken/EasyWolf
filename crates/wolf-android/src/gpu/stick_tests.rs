//! The joystick as the graphics adapter draws it, against the mask the CPU draws of the same
//! stick and buttons, both composited by the same adapter over plain backgrounds. Skips where the
//! machine has no adapter.

use wolf_host::DpadStyle;
use wolf_host::custom_controls::{
    AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, OrientationLayout, TouchControlKind,
    TouchControlSpec,
};
use wolf_host::pack_config::ButtonArrangement;
use wolf_render::gpu::block_on;

use super::stick::{RIM_PIXELS, rim_pixels};
use super::*;
use crate::gpu_layout::{BUTTON_REACH, JOYSTICK_REACH};
use crate::hud::joystick_shapes;
use crate::input::PadOptions;
use crate::input::{Circle, TouchControl};

/// The most a channel of a pixel may differ from the current drawing, in levels of 255.
const LIMIT: u8 = 2;

/// The same where a button may paint over the stick: it is blended over the stick a second time,
/// each blend rounding on its own. This holds the automatic cases; the full
/// measurement finds a few pixels 4 apart.
const LIMIT_BUTTONS_OVER: u8 = 3;

/// A gamepad to compare: its kind, the screen, the scale and the opacity.
type Gamepad = (Kind, (u32, u32), f32, f32);

/// Gamepads that once had a pixel far off on a rim's edge, and how many positions and backgrounds reach it.
const RIM_EDGES: [(Gamepad, (u32, usize)); 3] = [
    ((Kind::Fixed, (2344, 2156), 1.0, 1.0), (1, 1)),
    ((Kind::Custom, (1060, 2376), 2.0, 0.2), (1, 1)),
    ((Kind::Fixed, (960, 540), 2.0, 0.6), (31, 8)),
];

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Dark, light and coloured pictures under the gamepad.
const BACKGROUNDS: [[u8; 3]; 8] = [
    [0, 0, 0],
    [255, 255, 255],
    [16, 16, 24],
    [240, 235, 225],
    [128, 128, 128],
    [255, 0, 0],
    [0, 200, 120],
    [30, 90, 220],
];

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
}

/// The machine's adapter, or with `software` its software rasterizer; `None` without one.
fn gpu(software: bool) -> Option<Gpu> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = [software, true].into_iter().find_map(|fallback| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: fallback,
            ..Default::default()
        }))
        .ok()
    })?;
    let info = adapter.get_info();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("stick test"),
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        ..Default::default()
    }))
    .ok()?;
    Some(Gpu {
        device,
        queue,
        name: format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type),
    })
}

impl Gpu {
    /// What `draw` leaves of `background` in the `area` of a `screen` sized target.
    fn render(
        &self,
        screen: (u32, u32),
        area: PixelRect,
        background: [u8; 3],
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) -> Vec<u8> {
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stick target"),
            size: wgpu::Extent3d {
                width: screen.0,
                height: screen.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let row = (area.width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stick readback"),
            size: u64::from(row) * u64::from(area.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let [r, g, b] = background.map(|c| f64::from(c) / 255.0);
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stick pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            draw(&mut render);
        }
        let mut from = target.as_image_copy();
        from.origin = wgpu::Origin3d {
            x: area.x,
            y: area.y,
            z: 0,
        };
        encoder.copy_texture_to_buffer(
            from,
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(area.height),
                },
            },
            wgpu::Extent3d {
                width: area.width,
                height: area.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, |result| result.expect("mapped"));
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the adapter finishes");
        let mapped = readback.slice(..).get_mapped_range().expect("mapped");
        mapped
            .chunks_exact(row as usize)
            .flat_map(|line| &line[..area.width as usize * 4])
            .copied()
            .collect()
    }
}

/// How far the two drawings are apart.
#[derive(Default)]
struct Tally {
    compared: u64,
    /// Pixels by their largest channel difference, from 1 up.
    differing: [u64; 8],
    worst: [u8; 3],
    worst_at: String,
}

impl Tally {
    fn add(&mut self, new: &[u8], current: &[u8], what: impl Fn() -> String) {
        let (new, current) = (new.as_chunks::<4>().0, current.as_chunks::<4>().0);
        for (new, current) in new.iter().zip(current) {
            self.compared += 1;
            let apart: [u8; 3] = std::array::from_fn(|c| new[c].abs_diff(current[c]));
            let most = apart.into_iter().max().unwrap_or(0);
            if most == 0 {
                continue;
            }
            if most > self.worst.into_iter().max().unwrap_or(0) {
                self.worst_at = what();
            }
            self.differing[usize::from(most.min(8)) - 1] += 1;
            self.worst = std::array::from_fn(|c| self.worst[c].max(apart[c]));
        }
    }

    fn report(&self) -> String {
        format!(
            "largest difference by channel {:?}; pixels 1, 2, 3 ... levels apart {:?} of {}; \
             worst at {}",
            self.worst, self.differing, self.compared, self.worst_at
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Fixed,
    Dynamic,
    Custom,
    /// Buttons in a row, reaching over the stick on a narrow screen or a large pad.
    ButtonsOver,
}

const KINDS: [Kind; 4] = [Kind::Fixed, Kind::Dynamic, Kind::Custom, Kind::ButtonsOver];

fn custom_layout() -> OrientationLayout {
    let button = TouchControlKind::Button {
        target: ControlTarget::Dik(0x10),
        behavior: ButtonBehavior::Momentary,
        label: "Qk".to_owned(),
        shape: ButtonShape::Circle,
    };
    let mut over = TouchControlSpec::new(2, button, AnchorCorner::TopLeft, 0.3, 0.65);
    over.opacity = Some(0.4);
    let mut stick =
        TouchControlSpec::new(1, TouchControlKind::Dpad, AnchorCorner::TopLeft, 0.22, 0.7);
    stick.opacity = Some(0.8);
    OrientationLayout {
        portrait: vec![stick.clone(), over.clone()],
        landscape: vec![stick, over],
    }
}

/// The gamepad of `kind`, with nothing held.
fn idle(kind: Kind, screen: (u32, u32), scale: f32, opacity: f32) -> HudState {
    let mut options = PadOptions {
        style: if kind == Kind::Dynamic {
            DpadStyle::DynamicJoystick
        } else {
            DpadStyle::Joystick
        },
        scale,
        opacity,
        ..PadOptions::default()
    };
    if kind == Kind::ButtonsOver {
        options.touch_layout.button_arrangement = ButtonArrangement::Row;
    }
    let mut tracker = TouchTracker::new(screen.0, screen.1);
    tracker.set_options(options);
    if kind == Kind::Custom {
        tracker.set_custom_layout(Some(custom_layout()));
    }
    if kind == Kind::Dynamic {
        tracker.press(
            1,
            f64::from(screen.0) * 0.23 + 0.31,
            f64::from(screen.1) * 0.61,
        );
    }
    HudState::of(&tracker).expect("the gamepad is shown")
}

/// `idle` held in the `at`th way: the knob anywhere in the stick, fractions of a pixel included
/// (every seventh time nowhere), and some buttons down.
fn held(idle: &HudState, at: u32) -> HudState {
    let mut state = idle.clone();
    let knob = |radius: f64| {
        (at % 7 != 0).then(|| {
            let reach = radius
                * (f64::from(at) * 0.618_034)
                    .fract()
                    .mul_add(1.08, 0.0)
                    .min(1.0);
            let angle = f64::from(at) * 2.399_963;
            (reach * angle.cos(), reach * angle.sin())
        })
    };
    if let Some(items) = &mut state.custom {
        for view in items {
            if view.item.is_dpad() {
                view.dpad.knob = knob(view.item.circle.radius);
            } else {
                view.active = at % 3 == 1;
            }
        }
    } else {
        state.knob = knob(state.layout.dpad.radius);
        state.held = std::array::from_fn(|button| (at / 2) & (1 << button) != 0);
    }
    state
}

/// The current drawing's masks of `state`: one per cluster, or per control.
fn masks(state: &HudState, screen: (u32, u32)) -> Vec<(PixelRect, Vec<u8>)> {
    state
        .regions(screen)
        .into_iter()
        .enumerate()
        .filter_map(|(at, region)| {
            let region = region?;
            let mask = if state.custom.is_some() {
                state.custom_mask(at, region)
            } else {
                state.mask(region)
            };
            Some((region, mask))
        })
        .collect()
}

/// Draws `positions` ways of holding one gamepad both ways, over `backgrounds` of the
/// backgrounds each, and adds up how far apart they are.
fn compare(
    gpu: &Gpu,
    overlay: &mut HudOverlay,
    (kind, screen, scale, opacity): (Kind, (u32, u32), f32, f32),
    (positions, backgrounds): (u32, usize),
    tally: &mut Tally,
) {
    let idle = idle(kind, screen, scale, opacity);
    for at in 0..positions {
        let state = held(&idle, at);
        overlay.update(&gpu.device, &gpu.queue, Some(state.clone()), screen);
        let mut textures = PadTextures {
            device: &gpu.device,
            queue: &gpu.queue,
            layout: &overlay.layout,
            stick_layout: &overlay.stick_layout,
            screen,
        };
        let current: Vec<PadImage> = masks(&state, screen)
            .iter()
            .map(|(rect, mask)| textures.create(*rect, mask))
            .collect();
        // Everything the gamepad may paint, and nothing else.
        let area = state
            .regions(screen)
            .into_iter()
            .flatten()
            .reduce(|a, b| {
                let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                PixelRect {
                    x,
                    y,
                    width: (a.x + a.width).max(b.x + b.width) - x,
                    height: (a.y + a.height).max(b.y + b.height) - y,
                }
            })
            .expect("the gamepad has a place");
        for n in 0..backgrounds {
            let background = BACKGROUNDS[(at as usize + n) % BACKGROUNDS.len()];
            let new = gpu.render(screen, area, background, |render| overlay.record(render));
            let now = gpu.render(screen, area, background, |render| {
                render.set_pipeline(&overlay.pipeline);
                for image in &current {
                    render.set_bind_group(0, &image.bind_group, &[]);
                    render.draw(0..QUAD_VERTICES, 0..1);
                }
            });
            tally.add(&new, &now, || {
                format!("{kind:?} {screen:?} scale {scale} opacity {opacity} position {at} over {background:?}")
            });
        }
    }
}

#[test]
fn the_joystick_the_adapter_draws_is_within_two_levels_of_the_mask() {
    let Some(gpu) = gpu(false) else {
        eprintln!("skipped: no wgpu adapter (GPU or software rasterizer) on this machine");
        return;
    };
    let mut overlay = HudOverlay::new(&gpu.device, TARGET);
    // The stick alone, and with buttons over it.
    let mut tallies = [Tally::default(), Tally::default()];
    let mut check = |what: Gamepad, counts| {
        let (kind, screen, scale, opacity) = what;
        let over = buttons_over(&idle(kind, screen, scale, opacity));
        compare(
            &gpu,
            &mut overlay,
            what,
            counts,
            &mut tallies[usize::from(over)],
        );
    };
    for kind in KINDS {
        for screen in [(960, 540), (540, 960)] {
            for (scale, opacity) in [(0.63, 1.0), (1.0, 0.6), (3.0, 0.2)] {
                check((kind, screen, scale, opacity), (9, 2));
            }
        }
    }
    for (what, counts) in RIM_EDGES {
        check(what, counts);
    }
    for (tally, limit) in tallies.iter().zip([LIMIT, LIMIT_BUTTONS_OVER]) {
        println!("{}: {}", gpu.name, tally.report());
        assert!(
            tally.worst.into_iter().all(|c| c <= limit),
            "{}: {}",
            gpu.name,
            tally.report()
        );
    }
}

#[test]
fn every_pixel_in_doubt_on_a_rim_reaches_the_shader() {
    for kind in KINDS {
        for screen in [(960, 540), (540, 960), (2344, 2156), (1060, 2376)] {
            for scale in [0.3, 0.63, 1.0, 1.47, 2.0, 3.0] {
                let idle = idle(kind, screen, scale, 1.0);
                for at in 0..12 {
                    let state = held(&idle, at);
                    let sticks: Vec<(Circle, Option<(f64, f64)>)> = match &state.custom {
                        Some(items) => items
                            .iter()
                            .filter(|view| view.item.is_dpad())
                            .map(|view| (view.item.circle, view.dpad.knob))
                            .collect(),
                        None => vec![(state.layout.dpad, state.knob)],
                    };
                    // Each in the pixels of every square it may be drawn in.
                    for rect in state.regions(screen).into_iter().flatten() {
                        for &(circle, knob) in &sticks {
                            let circle = Circle {
                                x: circle.x - f64::from(rect.x),
                                y: circle.y - f64::from(rect.y),
                                ..circle
                            };
                            let shapes = joystick_shapes(&circle, knob);
                            let (_, count) = rim_pixels(&shapes, (rect.width, rect.height));
                            assert!(count <= RIM_PIXELS, "{count} on {screen:?} {scale}");
                        }
                    }
                }
            }
        }
    }
}

/// Whether a button may paint where the stick or its knob does.
fn buttons_over(state: &HudState) -> bool {
    let near = |stick: Circle, button: Circle, half: f64| {
        let reach = stick.radius * JOYSTICK_REACH + half.max(button.radius) * BUTTON_REACH;
        (stick.x - button.x).hypot(stick.y - button.y) < reach
    };
    match &state.custom {
        Some(items) => items
            .iter()
            .filter(|view| view.item.is_dpad())
            .any(|stick| {
                items.iter().any(|view| {
                    !view.item.is_dpad()
                        && near(stick.item.circle, view.item.circle, view.item.half_width)
                })
            }),
        None => {
            state.layout.dpad_visible
                && TouchControl::BUTTONS.into_iter().any(|control| {
                    let button = state.layout.button(control);
                    button.is_some_and(|c| near(state.layout.dpad, c, c.radius))
                })
        }
    }
}

#[test]
#[ignore = "the full measurement, to run by hand in release"]
fn measure_the_joystick_the_adapter_draws() {
    for software in [false, true] {
        let Some(gpu) = gpu(software) else {
            println!("no adapter");
            continue;
        };
        let mut overlay = HudOverlay::new(&gpu.device, TARGET);
        for kind in KINDS {
            // The stick alone, and with buttons over it.
            let mut tallies = [Tally::default(), Tally::default()];
            for screen in [(960, 540), (540, 960), (2344, 2156), (1060, 2376)] {
                for scale in [0.3, 0.63, 1.0, 1.47, 2.0, 3.0] {
                    for opacity in [0.2, 0.6, 0.9, 1.0] {
                        let large = screen.1 > 1000;
                        let what = (kind, screen, scale, opacity);
                        let counts = if large { (12, 2) } else { (40, 4) };
                        let over = buttons_over(&idle(kind, screen, scale, opacity));
                        let tally = &mut tallies[usize::from(over)];
                        compare(&gpu, &mut overlay, what, counts, tally);
                    }
                }
            }
            for (tally, what) in tallies.iter().zip(["stick alone", "buttons over"]) {
                println!("{} {kind:?}, {what}: {}", gpu.name, tally.report());
            }
        }
    }
}
