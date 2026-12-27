//! Plays a game twice from the same inputs, once telling repeated frames
//! (`EngineHost::set_repeated_frames_detected`) and once not, and compares every frame shown: the
//! screen of the first run is updated only when its frame generation moves, as a front end does.
//!
//! ```text
//! repeat_check DATA_DIR [--ticks N]
//! ```
//!
//! The inputs are fixed by the tick: the confirm key now and then, a direction held for a while,
//! the cancel key for the menu. Prints how many frames were left out, and fails at the first
//! stale frame. A game whose two runs differ from each other (one that reads the real clock)
//! cannot be judged this way and is reported as such.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use wolf_core::InputSnapshot;
use wolf_host::{AssetLoader, EngineHost, GameFiles, open_dir_files};
use wolf_render::FrameBuffer;
use wolf_tools::game_data;

/// The ticks of a run unless `--ticks` says otherwise: two minutes of the game.
const TICKS: u32 = 7200;

/// The inputs of `tick`.
fn input(tick: u32) -> InputSnapshot {
    // A direction for half a second in every two, a different one each time.
    let walking = tick % 120 < 30;
    let direction = (tick / 120).wrapping_mul(7) % 4;
    InputSnapshot {
        up: walking && direction == 0,
        down: walking && direction == 1,
        left: walking && direction == 2,
        right: walking && direction == 3,
        action: tick % 45 == 44,
        cancel: tick % 900 == 700,
        ..InputSnapshot::default()
    }
}

fn host(data_dir: &std::path::Path, detects_repeats: bool) -> Result<EngineHost, String> {
    let files: Arc<dyn GameFiles> = open_dir_files(data_dir);
    let loaded = AssetLoader::load_from(Some(files));
    game_data::require_game(&loaded, data_dir)?;
    let mut host = EngineHost::new(loaded);
    host.use_high_res_ui();
    host.set_repeated_frames_detected(detects_repeats);
    Ok(host)
}

fn same(a: &FrameBuffer, b: &FrameBuffer) -> bool {
    (a.width, a.height) == (b.width, b.height) && a.pixels == b.pixels
}

/// Plays both runs; the number of frames left out.
fn play(data_dir: &std::path::Path, ticks: u32) -> Result<u32, String> {
    let mut skipping = host(data_dir, true)?;
    let mut drawing = host(data_dir, false)?;
    let mut screen = FrameBuffer::new(0, 0);
    let mut generation = None;
    let mut left_out = 0;
    for tick in 0..ticks {
        for host in [&mut skipping, &mut drawing] {
            host.input = input(tick);
            host.step();
            host.render();
        }
        if !same(skipping.shown_frame(), drawing.shown_frame()) {
            return Err(format!(
                "tick {tick}: the two runs differ from each other, not judged"
            ));
        }
        let now = skipping.frame_generation();
        if generation == Some(now) {
            left_out += 1;
        } else {
            screen = skipping.shown_frame().clone();
            generation = Some(now);
        }
        if !same(&screen, drawing.shown_frame()) {
            return Err(format!("tick {tick}: STALE, a changed frame was left out"));
        }
    }
    Ok(left_out)
}

fn parse(args: &[String]) -> Result<(PathBuf, u32), String> {
    let mut data_dir = None;
    let mut ticks = TICKS;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--ticks" {
            ticks = args
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or("--ticks takes a number")?;
        } else if arg.starts_with("--") || data_dir.is_some() {
            return Err(format!("unexpected argument {arg}"));
        } else {
            data_dir = Some(PathBuf::from(arg));
        }
    }
    Ok((
        data_dir.ok_or("usage: repeat_check DATA_DIR [--ticks N]")?,
        ticks,
    ))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = parse(&args)
        .and_then(|(data_dir, ticks)| play(&data_dir, ticks).map(|left_out| (ticks, left_out)));
    match result {
        Ok((ticks, left_out)) => {
            println!("same at all {ticks} frames; {left_out} left out");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("repeat_check: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blank_project_looks_the_same_both_ways() {
        let data = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        if !data.is_dir() {
            return;
        }
        assert!(play(&data, 300).expect("no stale frame") > 100);
    }

    #[test]
    fn the_command_line_is_read() {
        let args = |list: &[&str]| list.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse(&args(&["Data", "--ticks", "3"])),
            Ok((PathBuf::from("Data"), 3))
        );
        assert!(parse(&args(&[])).is_err());
        assert!(parse(&args(&["Data", "--fast"])).is_err());
    }
}
