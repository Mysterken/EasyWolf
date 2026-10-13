//! `EasyWolf` desktop runner.
//!
//! Usage: `wolf-desktop [DATA_DIR]`. Without an argument the data directory
//! comes from `EASYWOLF_DATA_DIR` or the probed defaults; missing assets are
//! replaced by synthetic stand-ins.

mod app;
mod asset_loader;
mod audio;
mod engine;
mod input_map;
mod midi;
mod scaler;
mod timestep;

use std::path::PathBuf;

use winit::event_loop::EventLoop;

use app::DesktopApp;
use asset_loader::AssetLoader;
use audio::DesktopAudio;
use engine::EngineHost;

/// Initial window size as a multiple of the logical resolution.
const DEFAULT_SCALE: u32 = 2;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let explicit_dir = std::env::args_os().nth(1).map(PathBuf::from);
    if let Some(dir) = &explicit_dir
        && !AssetLoader::is_data_dir(dir)
    {
        eprintln!(
            "warning: {} has no BasicData/ or MapData/; searching elsewhere",
            dir.display()
        );
    }
    let loaded = AssetLoader::load(explicit_dir.as_deref());

    println!("Booting EasyWolf Desktop...");
    match &loaded.data_dir {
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
    let fps = loaded.fps;
    let mut host = EngineHost::new(loaded);
    // A new run rolls new numbers; tests keep the default seed.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events.world.random = wolf_core::SeededRandom::new(seed);
    let audio = DesktopAudio::new(host.data_dir.clone());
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
    let mut app = DesktopApp::new(host, title, fps, DEFAULT_SCALE);
    EventLoop::new()?.run_app(&mut app)?;
    Ok(())
}
