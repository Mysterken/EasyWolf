//! `EasyWolf` desktop runner.
//!
//! Usage: `wolf-desktop [DATA_DIR]`. Without an argument the data directory
//! comes from `EASYWOLF_DATA_DIR`, a `Data` folder (or `Data.wolf`) beside the
//! executable, or the probed defaults; missing assets are replaced by
//! synthetic stand-ins. Characters move in the game's own unit (half tiles in
//! the Sample Game); `EASYWOLF_WHOLE_TILE_STEP=1` moves whole tiles instead
//! (a debug override).
//! `EASYWOLF_RENDERER` picks the presentation backend: `wgpu`, `softbuffer`,
//! or `auto` (the default: wgpu, falling back to softbuffer).

mod app;
mod asset_loader;
mod audio;
mod engine;
mod icon;
mod input_map;
mod midi;
mod pointer_map;
mod scaler;
mod text_entry;
mod wgpu_presenter;

use std::path::PathBuf;

use winit::event_loop::EventLoop;

use app::DesktopApp;
use audio::DesktopAudio;

/// Initial window size as a multiple of the logical resolution.
const DEFAULT_SCALE: u32 = 2;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let explicit_dir = std::env::args_os().nth(1).map(PathBuf::from);
    if let Some(dir) = &explicit_dir
        && !asset_loader::is_data_dir(dir)
    {
        eprintln!(
            "warning: {} has no BasicData/, MapData/ or Data.wolf; searching elsewhere",
            dir.display()
        );
    }
    let data_dir = asset_loader::discover_data_dir(explicit_dir.as_deref());
    let loaded = asset_loader::load_from(data_dir.as_deref());

    println!("Booting EasyWolf Desktop...");
    match &data_dir {
        Some(dir) => println!("  Data:        {}", dir.display()),
        None => println!("  Data:        none found"),
    }
    if !loaded.synthetic.is_empty() {
        println!("  Synthetic:   {}", loaded.synthetic.join(", "));
    }
    println!("  Title:       {}", loaded.title);
    println!(
        "  Resolution:  {}x{}",
        loaded.resolution_width, loaded.resolution_height
    );
    println!("  Target FPS:  {}", loaded.fps);
    println!(
        "  Map size:    {}x{} (layers: {})",
        loaded.map.width, loaded.map.height, loaded.map.layer_count
    );
    println!(
        "  Events:      {} ({} character sheets loaded)",
        loaded.map.events.len(),
        loaded.event_textures.len()
    );
    println!(
        "  Spawn point: ({}, {})",
        loaded.player_start.0, loaded.player_start.1
    );

    let title = loaded.title.clone();
    let icon = icon::discover_window_icon(data_dir.as_deref());
    let fps = loaded.fps;
    let mut host = engine::desktop_host(loaded, data_dir.as_deref());
    engine::load_fonts(&mut host, data_dir.as_deref());
    println!("  Fonts:       {}", fonts_summary(&host));
    // A new run rolls new numbers; tests keep the default seed.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events.world.random = wolf_core::SeededRandom::new(seed);
    // The game's own movement unit (half tiles in the Sample Game),
    // unless the debug override asks for whole tiles.
    let whole_tiles = std::env::var_os(engine::WHOLE_TILE_STEP_VAR).is_some_and(|v| v == "1");
    let half_tiles = engine::configure_step_unit(&mut host, whole_tiles);
    if whole_tiles {
        println!(
            "  Movement:    whole tiles ({}=1)",
            engine::WHOLE_TILE_STEP_VAR
        );
    } else if half_tiles {
        println!("  Movement:    the game's unit (half tiles)");
    } else {
        println!("  Movement:    the game's unit (whole tiles)");
    }
    let audio = DesktopAudio::new(data_dir);
    println!(
        "  Audio:       {}",
        if audio.has_output() {
            "default output device"
        } else {
            "none (silent)"
        }
    );
    match audio.soundfont_path() {
        Some(path) => println!("  SoundFont:   {}", path.display()),
        None => println!("  SoundFont:   none found (MIDI music skipped)"),
    }
    host.set_audio(Box::new(audio));
    let mut app = DesktopApp::new(host, title, icon, fps, DEFAULT_SCALE);
    EventLoop::new()?.run_app(&mut app)?;
    Ok(())
}

/// The fonts text is drawn with, for the boot log: each slot's family, the
/// fallback's, or the built-in bitmap font when none was found.
fn fonts_summary(host: &wolf_host::EngineHost) -> String {
    let fonts = host.fonts.borrow();
    let mut loaded: Vec<String> = fonts
        .loaded_slots()
        .into_iter()
        .map(|slot| format!("{slot}: {}", fonts.font_name(slot).unwrap_or("?")))
        .collect();
    if let Some(name) = fonts.fallback_name() {
        loaded.push(format!("fallback: {name}"));
    }
    if loaded.is_empty() {
        format!(
            "none found for \"{}\" (built-in bitmap font)",
            host.font_name(0)
        )
    } else {
        loaded.join(", ")
    }
}
