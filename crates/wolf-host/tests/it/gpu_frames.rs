//! Whole host frames drawn on the GPU match the CPU rasterizer.
//!
//! Two hosts of the same synthetic game run the same ticks; one has a `GpuRenderer` attached
//! (any adapter, a software one included; skipped without one). Each frame of the GPU host,
//! read back, must match the CPU host's within the rounding of the blend unit and of layers
//! composited by source-over: the map and its characters, file pictures stretched and turned,
//! text and window pictures, the message window, the UI scale's enlargement, a transition, and a
//! map zoomed in (a map zoomed out the GPU host leaves to the CPU). Universal: no Game.exe behaviour is confirmed
//! or changed here; the CPU rasterizer is the oracle.

use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
use wolf_core::text_codes::expand;
use wolf_host::{AssetLoader, EngineHost, MemoryFiles, open_memory_files};
use wolf_parsers::EventCommand;
use wolf_render::FrameBuffer;
use wolf_render::gpu::{CpuFallback, GpuRenderer, headless_device};

use crate::support::{command, command_with_strings};

/// A PNG of `width` x `height` pixels in a pattern with translucent and transparent pixels.
fn patterned_png(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let v = x.wrapping_mul(31) ^ y.wrapping_mul(17) ^ seed.wrapping_mul(97);
        let alpha = match v % 5 {
            0 => 0,
            1 => 128,
            _ => 255,
        };
        let byte = |n: u32| u8::try_from(n & 0xFF).unwrap_or(0);
        image::Rgba([
            byte(v.wrapping_mul(7)),
            byte(v.wrapping_mul(13)),
            byte(v.wrapping_mul(3) + 40),
            alpha,
        ])
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn host() -> EngineHost {
    let mut memory = MemoryFiles::new();
    memory.insert("Picture/A.png", patterned_png(40, 32, 1));
    memory.insert("Picture/B.png", patterned_png(23, 37, 2));
    memory.insert("Picture/Skin.png", patterned_png(24, 24, 3));
    let mut game = AssetLoader::load_from(None);
    game.files = Some(open_memory_files(memory));
    EngineHost::new(game)
}

/// The pair of hosts, the second drawing on the GPU; `None` without any adapter.
fn hosts(high_res_ui: bool) -> Option<(EngineHost, EngineHost)> {
    let (device, queue) = headless_device()?;
    let (mut cpu, mut gpu) = (host(), host());
    if high_res_ui {
        cpu.use_high_res_ui();
        gpu.use_high_res_ui();
    }
    gpu.attach_gpu_renderer(GpuRenderer::new(&device, &queue));
    Some((cpu, gpu))
}

fn show(host: &mut EngineHost, id: i32, source: PictureSource, change: PictureChange) {
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show { source, change },
    });
}

fn at(x: i32, y: i32) -> PictureChange {
    PictureChange {
        x: Some(x),
        y: Some(y),
        ..PictureChange::default()
    }
}

fn file(name: &str) -> PictureSource {
    PictureSource::File(name.to_owned())
}

fn text(raw: &str) -> PictureSource {
    PictureSource::Text(expand(raw, |_, _| None))
}

/// File pictures stretched, mirrored, tinted, faded and turned, text pictures and a window
/// picture, in the scene's layers and over it.
fn show_pictures(host: &mut EngineHost) {
    show(host, 1, file("Picture/A.png"), at(8, 8));
    let stretched = PictureChange {
        zoom_width: Some(150),
        zoom_height: Some(-80),
        color: Some([120, 70, 100]),
        opacity: Some(200),
        ..at(60, 30)
    };
    show(host, 2, file("Picture/B.png"), stretched);
    show(host, 3, text("GPU frame"), at(20, 120));
    let window = PictureSource::Window {
        file: "Picture/Skin.png".to_owned(),
        width: 90,
        height: 40,
    };
    let faded = PictureChange {
        opacity: Some(180),
        ..at(150, 60)
    };
    show(host, 4, window, faded);
    let turned = PictureChange {
        angle: Some(900),
        ..at(200, 150)
    };
    show(host, 5, file("Picture/A.png"), turned);
    show(host, 100_001, text("late"), at(250, 10));
    // A map-object picture, inside the scene (Ver 2: under the panorama).
    show(host, -7, file("Picture/B.png"), at(100, 100));
}

/// Steps both hosts once and renders them.
fn step_both(cpu: &mut EngineHost, gpu: &mut EngineHost) {
    cpu.step();
    gpu.step();
    cpu.render();
    gpu.render();
}

/// The GPU host's frame, read back.
fn gpu_frame(host: &EngineHost) -> FrameBuffer {
    host.gpu_frame()
        .expect("the GPU drew the frame")
        .read_back()
        .expect("a frame")
}

/// Pixels of `gpu` more than `tolerance` off `cpu` (any channel), and the worst difference.
fn pixels_off(gpu: &FrameBuffer, cpu: &FrameBuffer, tolerance: u8) -> (usize, u8) {
    assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height));
    let mut worst = 0;
    let off = gpu
        .pixels
        .iter()
        .zip(&cpu.pixels)
        .filter(|(g, c)| {
            let d =
                g.r.abs_diff(c.r)
                    .max(g.g.abs_diff(c.g))
                    .max(g.b.abs_diff(c.b))
                    .max(g.a.abs_diff(c.a));
            worst = worst.max(d);
            d > tolerance
        })
        .count();
    (off, worst)
}

/// The frames match within the rounding of two blends, but for the few edge texels a turned
/// picture's f32 coordinates may pick differently (at most 0.5 % of the frame).
fn assert_matches(cpu: &EngineHost, gpu: &EngineHost, what: &str) {
    let on_gpu = gpu_frame(gpu);
    let on_cpu = cpu.presentation();
    let (off, worst) = pixels_off(&on_gpu, on_cpu, 3);
    let total = on_cpu.pixels.len();
    assert!(
        off * 200 <= total,
        "{what}: {off} of {total} pixels differ by more than 3 (worst {worst})"
    );
    eprintln!("{what}: {off} of {total} pixels differ by more than 3 (worst {worst})");
}

fn message(text: &str) -> EventCommand {
    command_with_strings(101, &[], &[text])
}

fn scene_with_pictures_and_a_message(high_res_ui: bool) {
    let Some((mut cpu, mut gpu)) = hosts(high_res_ui) else {
        return;
    };
    for host in [&mut cpu, &mut gpu] {
        show_pictures(host);
    }
    step_both(&mut cpu, &mut gpu);
    assert_matches(&cpu, &gpu, "the map scene and its pictures");
    for host in [&mut cpu, &mut gpu] {
        crate::support::start(host, &[message("Hello from the GPU frame.")]);
    }
    for _ in 0..30 {
        step_both(&mut cpu, &mut gpu);
    }
    assert!(gpu.events.shown_message().is_some(), "the message shows");
    assert_matches(&cpu, &gpu, "the message window over the scene");
    let hud = gpu.gpu_hud().expect("a renderer");
    assert_eq!(hud.fallback, None);
    assert!(hud.stats.instances > 0 && hud.gpu_frames >= 31);
    // Zoomed in (with the UI scale, the zoom measures the scene, not the enlarged target).
    for host in [&mut cpu, &mut gpu] {
        host.events.world.map_zoom.change(100, 90, 170, 0);
    }
    step_both(&mut cpu, &mut gpu);
    assert_matches(&cpu, &gpu, "the scene zoomed in under the message");
}

#[test]
fn a_scene_with_pictures_and_a_message_matches_the_cpu() {
    scene_with_pictures_and_a_message(false);
}

#[test]
fn the_ui_scale_enlargement_matches_the_cpu() {
    scene_with_pictures_and_a_message(true);
}

#[test]
fn a_screenshot_picture_and_a_transition_read_the_gpu_frame() {
    let Some((mut cpu, mut gpu)) = hosts(false) else {
        return;
    };
    for host in [&mut cpu, &mut gpu] {
        show_pictures(host);
    }
    step_both(&mut cpu, &mut gpu);
    // `<SCREENSHOT>` captures the frame last drawn: the GPU host reads it back.
    for host in [&mut cpu, &mut gpu] {
        show(host, 50, file("<SCREENSHOT>"), at(0, 0));
    }
    step_both(&mut cpu, &mut gpu);
    let (shot_cpu, shot_gpu) = (
        &cpu.picture_textures["<SCREENSHOT>"],
        &gpu.picture_textures["<SCREENSHOT>"],
    );
    assert_eq!(
        (shot_cpu.width, shot_cpu.height),
        (shot_gpu.width, shot_gpu.height)
    );
    assert_matches(&cpu, &gpu, "a screenshot picture over the scene");
    // A plain crossfade of 30 frames: freeze (161), then run it (162); the frozen frame is the
    // GPU's last, read back.
    for host in [&mut cpu, &mut gpu] {
        host.events.world.transition.set(-1, 30, false);
        crate::support::start(host, &[command(161, &[]), command(162, &[])]);
    }
    for tick in 0..12 {
        step_both(&mut cpu, &mut gpu);
        if gpu.gpu_frame().is_some() {
            assert_matches(&cpu, &gpu, &format!("transition tick {tick}"));
        }
    }
}

#[test]
fn a_zoomed_in_map_matches_the_cpu_and_a_zoomed_out_one_is_drawn_by_it() {
    let Some((mut cpu, mut gpu)) = hosts(false) else {
        return;
    };
    for host in [&mut cpu, &mut gpu] {
        show_pictures(host);
        host.events.world.map_zoom.change(140, 100, 150, 0);
    }
    step_both(&mut cpu, &mut gpu);
    assert_matches(&cpu, &gpu, "a map zoomed in");
    for host in [&mut cpu, &mut gpu] {
        host.events.world.map_zoom.change(160, 120, 60, 0);
    }
    step_both(&mut cpu, &mut gpu);
    assert!(
        gpu.gpu_frame().is_none(),
        "the CPU drew the zoomed-out frame"
    );
    assert_eq!(gpu.gpu_hud().unwrap().fallback, Some(CpuFallback::Zoom));
    assert!(
        cpu.presentation() == gpu.presentation(),
        "the oracle's own frame"
    );
    for host in [&mut cpu, &mut gpu] {
        host.events.world.map_zoom.change(160, 120, 100, 0);
    }
    step_both(&mut cpu, &mut gpu);
    assert!(
        gpu.gpu_frame().is_some(),
        "back on the GPU once the zoom ends"
    );
    assert_matches(&cpu, &gpu, "after the zoom");
}

/// The official sample's title and first map, on both hosts, tick by tick (Tier 2, pinned
/// `sample_ja` 3.736): every frame the GPU drew matches the CPU's. Skipped when the sample is
/// not installed.
#[test]
fn the_ja_sample_draws_the_same_frames_on_the_gpu() {
    use std::sync::Arc;
    use wolf_core::InputSnapshot;
    use wolf_host::open_dir_files;
    let Some(data) = crate::fixtures::path("sample_ja/Data") else {
        return;
    };
    let Some((device, queue)) = headless_device() else {
        return;
    };
    let boot = || {
        let files = open_dir_files(&data);
        let mut host = EngineHost::new(AssetLoader::load_from(Some(Arc::clone(&files))));
        host.use_high_res_ui();
        host
    };
    let (mut cpu, mut gpu) = (boot(), boot());
    gpu.attach_gpu_renderer(GpuRenderer::new(&device, &queue));
    let mut compared = 0;
    for tick in 0..240 {
        for host in [&mut cpu, &mut gpu] {
            host.input = InputSnapshot {
                action: tick % 10 < 2,
                ..InputSnapshot::default()
            };
        }
        step_both(&mut cpu, &mut gpu);
        if gpu.gpu_frame().is_some() {
            assert_matches(&cpu, &gpu, &format!("sample_ja tick {tick}"));
            compared += 1;
        } else {
            assert!(cpu.presentation() == gpu.presentation(), "tick {tick}");
            let fallback = gpu.gpu_hud().and_then(|hud| hud.fallback);
            eprintln!("sample_ja tick {tick}: drawn by the CPU ({fallback:?})");
        }
    }
    assert!(compared > 0, "the GPU drew no frame");
}
