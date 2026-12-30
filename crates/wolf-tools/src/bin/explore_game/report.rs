//! The report of a run: captures, the JSON and the printed summary.

use crate::bot::Bot;
use crate::{ExploreReport, FaultReport, MapReport, ROUTE_TICK_LIMIT, Stop};
use std::path::Path;
use std::time::Duration;
use wolf_render::FrameBuffer;
use wolf_tools::verify_support;

impl Bot {
    pub(crate) fn capture(&mut self, dir: &Path, index: usize) {
        self.host.render();
        let visit = &self.visits[index];
        let name = format!("map{:03}_{}.png", visit.id, sanitize(&visit.name));
        let path = dir.join(name);
        match save_png(&path, self.host.presentation()) {
            Ok(()) => println!("[tick {}] saved {}", self.ticks, path.display()),
            Err(why) => eprintln!("could not save the render: {why}"),
        }
    }

    /// The run as [`ExploreReport`].
    pub(crate) fn report(&self, stop: &Stop, elapsed: Duration) -> ExploreReport {
        let seconds = elapsed.as_secs_f64().max(1e-9);
        ExploreReport {
            target_name: self.title.clone(),
            data_dir: self.options.data_dir.display().to_string(),
            stop: format!("{stop:?}"),
            ticks: self.ticks,
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            fps: self.ticks as f64 / seconds,
            fast_sim: self.options.fast_sim,
            branch_snapshots: self.options.branch_snapshots,
            backtracks: self.backtracks,
            maps_visited: self.visits.len(),
            maps_skipped: self.skipped_maps.len(),
            maps: self
                .visits
                .iter()
                .map(|visit| MapReport {
                    id: visit.id,
                    name: visit.name.clone(),
                    reachable_tiles: visit.reachable,
                    events: visit.events,
                    first_tick: visit.first_tick,
                })
                .collect(),
            transitions: self.transitions.len(),
            messages_read: self.messages,
            choices_answered: self.choices_answered,
            texts_checked: self.texts_checked,
            skipped_opcodes: self.host.skipped().len(),
            anomalies: self.anomalies.clone(),
            missing_assets: self.host.missing_pictures().len()
                + self.host.missing_images().len()
                + self.host.missing_sprites().len(),
            glyph_warnings: self.glyph_warnings.clone(),
            faults: self.unique_faults().iter().map(|(_, count)| count).sum(),
            unique_faults: self.unique_faults().len(),
            warnings: self.unique_warnings().len(),
            fault_list: self
                .unique_faults()
                .into_iter()
                .map(|(fault, count)| FaultReport {
                    category: fault.category.to_string(),
                    map_id: fault.map_id,
                    tile: fault.tile,
                    tick: fault.tick,
                    count,
                    message: fault.message.clone(),
                })
                .collect(),
            failure: self.failure.clone(),
            native_save_ok: self.native_save_ok,
            native_save_skip: self.native_save_skip.clone(),
            status: if self.failed() { "FAIL" } else { "PASS" }.to_owned(),
        }
    }

    pub(crate) fn print(&self, stop: &Stop, elapsed: Duration) {
        let seconds = elapsed.as_secs_f64().max(1e-9);
        let label = self.options.target.as_deref().unwrap_or("custom");
        println!("\n=== Autonomous Exploration Summary ===");
        println!(
            "[TARGET] {} [{label}] ({})",
            self.title,
            self.options.data_dir.display()
        );
        if !self.skipped_maps.is_empty() {
            println!(
                "maps skipped: {} (missing tileset image)",
                self.skipped_maps.len()
            );
        }
        println!(
            "[TICKS] {} simulation ticks in {:.1}s ({:.0} FPS)",
            self.ticks,
            seconds,
            self.ticks as f64 / seconds
        );
        println!("[MAPS VISITED] {} distinct maps:", self.visits.len());
        for visit in &self.visits {
            println!(
                "  * Map {} ({}) -> {} reachable tiles, {} events triggered (first at tick {})",
                visit.id, visit.name, visit.reachable, visit.events, visit.first_tick
            );
        }
        println!("[TRANSITIONS]");
        if self.transitions.is_empty() {
            println!("  * none");
        }
        for t in &self.transitions {
            println!(
                "  * Map {} -> Map {} at ({}, {}) (tick {})",
                t.from, t.to, t.at.0, t.at.1, t.tick
            );
        }
        println!(
            "[DIALOGUE] {} message(s) read, {} choice(s) answered, {} text(s) checked",
            self.messages, self.choices_answered, self.texts_checked
        );
        if self.options.fast_sim || self.options.branch_snapshots > 0 {
            println!(
                "[MODES] fast-sim {}, branch snapshots {} ({} backtrack(s), {} left)",
                self.options.fast_sim,
                self.options.branch_snapshots,
                self.backtracks,
                self.snapshots.len()
            );
        }
        match &self.native_save_skip {
            None => println!("[NATIVE SAVE] written as a Game.exe save and loaded back"),
            Some(why) => println!("[NATIVE SAVE] fell back to the engine snapshot: {why}"),
        }
        if !self.glyph_warnings.is_empty() {
            println!(
                "[WARNINGS] {} text(s) with characters no loaded font covers (see above)",
                self.glyph_warnings.len()
            );
        }
        if self.options.fuzz {
            println!("[FUZZ] seed {}", self.options.seed);
        }
        println!("[INVARIANTS]");
        println!("  * Skipped opcodes: {}", self.host.skipped().len());
        if !self.anomalies.is_empty() {
            println!(
                "  * Behavior anomalies: {}",
                verify_support::format_anomalies(&self.anomalies)
            );
        }
        println!(
            "  * Missing assets: {}",
            self.host.missing_pictures().len()
                + self.host.missing_images().len()
                + self.host.missing_sprites().len()
        );
        println!(
            "  * Route wait hangs: {}",
            usize::from(self.route_streak >= ROUTE_TICK_LIMIT)
        );
        let warnings = self.unique_warnings();
        if !warnings.is_empty() {
            println!("[WARNINGS] {} unique:", warnings.len());
            for (fault, count) in &warnings {
                println!(
                    "  * [{}] Map {}, tick {}{}: {}",
                    fault.category,
                    fault.map_id,
                    fault.tick,
                    if *count > 1 {
                        format!(" (x{count})")
                    } else {
                        String::new()
                    },
                    fault.message
                );
            }
        }
        let unique = self.unique_faults();
        if !unique.is_empty() {
            println!(
                "[ERRORS] {} fault(s), {} unique:",
                unique.iter().map(|(_, count)| count).sum::<usize>(),
                unique.len()
            );
            for (fault, count) in &unique {
                println!(
                    "  * [{}] Map {} at ({}, {}), tick {}{}: {}",
                    fault.category,
                    fault.map_id,
                    fault.tile.0,
                    fault.tile.1,
                    fault.tick,
                    if *count > 1 {
                        format!(" (x{count})")
                    } else {
                        String::new()
                    },
                    fault.message
                );
            }
            if let Some(path) = &self.options.log_errors {
                println!("  * logged to {}", path.display());
            }
        }
        match (&self.failure, stop) {
            (Some(why), _) => println!("[STATUS] FAILURE - {why}"),
            (None, _) if !unique.is_empty() => println!(
                "[STATUS] FAILURE - {} unique fault(s) found while fuzzing",
                unique.len()
            ),
            (None, Stop::Complete) => {
                println!("[STATUS] SUCCESS - All quality gates passed!");
            }
            (None, Stop::OutOfTicks) => println!(
                "[STATUS] SUCCESS - tick budget spent with {} of {} maps discovered; all quality gates passed",
                self.visits.len(),
                self.options.max_maps
            ),
            (None, _) => println!(
                "[STATUS] SUCCESS - nothing reachable left to try with {} of {} maps discovered; all quality gates passed",
                self.visits.len(),
                self.options.max_maps
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Input and images
// ---------------------------------------------------------------------------

/// A file-name-safe form of a map name.
pub(crate) fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect()
}

pub(crate) fn save_png(path: &Path, frame: &FrameBuffer) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    image::RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba_bytes())
        .ok_or("a frame holds width x height pixels")?
        .save(path)
        .map_err(|error| format!("{}: {error}", path.display()))
}
