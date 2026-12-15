//! Diagnostics: the fault log, frame and audio telemetry, and the HUD statistics.

use super::*;

impl EngineHost {
    /// The behavior anomalies the events counted since the last call, cleared.
    pub fn take_anomalies(&mut self) -> AnomalyCounters {
        std::mem::take(&mut self.anomalies)
    }

    /// `command` with where it is: the common event's name, or the map
    /// event.
    pub fn describe(&self, command: &UnsupportedCommand) -> String {
        let place = match command.common_event {
            Some(id) => {
                let name = self.events.world.common_events.get(id);
                format!(
                    "common event {id} \"{}\"",
                    name.map_or("?", |c| c.name.as_str())
                )
            }
            None => format!(
                "map {} event {}",
                command.scope.map_id, command.scope.event_id
            ),
        };
        format!(
            "command {} {:?} at line {} of {place}",
            command.opcode, command.int_args, command.index
        )
    }

    /// Notes a defect at the hero's tile on the current map: warns of it,
    /// keeps it in [`Self::faults`] and, with an [`Self::error_log_path`],
    /// appends a line to that file. A log that cannot be written is
    /// reported on the warning sink once and then left alone.
    pub fn record_fault(&mut self, category: FaultCategory, message: impl Into<String>) {
        let fault = EngineFault {
            tick: self.tick_count,
            map_id: self.events.map_id,
            tile: (self.player.tile_x, self.player.tile_y),
            category,
            message: message.into(),
        };
        (self.warn)(&fault.message);
        if let Some(path) = self.error_log_path.clone() {
            let line = fault.log_line(&log_timestamp());
            let written = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| writeln!(file, "{line}"));
            if let Err(error) = written {
                self.error_log_path = None;
                (self.warn)(&format!(
                    "error log {} not written: {error}",
                    path.display()
                ));
            }
        }
        self.faults.push(fault);
    }

    /// Every defect met so far, oldest first.
    pub fn faults(&self) -> &[EngineFault] {
        &self.faults
    }

    /// Sends the warnings to `sink` instead of stderr (the browser's
    /// console, where stderr is discarded).
    pub fn set_warning_sink(&mut self, sink: WarningSink) {
        self.warn = sink;
    }

    /// Sets what the output stream reports of its timing (the overlay's audio delay, the panel's
    /// engine and audio tabs); `None` for a front end whose stream reports nothing.
    pub fn set_audio_telemetry(&mut self, telemetry: Option<AudioTelemetry>) {
        self.audio_telemetry = telemetry;
    }

    /// Notes that `ticks` simulation ticks took `spent` in all, `now` being
    /// any monotonic clock of the front end, for the overlay's tick time and
    /// frame rate. Both are read over a window of half a second: when one has passed, the
    /// frame rate, the mean tick and the mean draw ([`Self::record_draw`]) of the window are
    /// published. Until the first window has published them, each tick time (draw time) shows
    /// as it comes.
    pub fn record_ticks(&mut self, now: Duration, ticks: u32, spent: Duration) {
        if ticks == 0 {
            return;
        }
        let window = &mut self.perf_window;
        if !window.ticks_published {
            self.perf.tick_us = duration_us(spent) / u64::from(ticks);
        }
        let start = *window.start.get_or_insert(now);
        window.ticks = window.ticks.saturating_add(ticks);
        window.tick_us = window.tick_us.saturating_add(duration_us(spent));
        let elapsed = now.saturating_sub(start);
        if elapsed < PERF_WINDOW {
            return;
        }
        // Tick counts over half a second are far below f32's exact range.
        #[allow(clippy::cast_precision_loss)]
        let fps = window.ticks as f32 / elapsed.as_secs_f32();
        self.perf.fps = fps;
        self.perf.tick_us = window.tick_us / u64::from(window.ticks.max(1));
        if window.draws > 0 {
            self.perf.draw_us = window.draw_us / u64::from(window.draws);
            window.draws_published = true;
        }
        *window = PerfWindow {
            start: Some(now),
            ticks_published: true,
            draws_published: window.draws_published,
            ..PerfWindow::default()
        };
    }

    /// Sets what the overlay shows of a streamed game's download; `None`
    /// for a game that is not streamed.
    pub fn set_stream_progress(&mut self, progress: Option<StreamProgress>) {
        self.stream = progress;
    }

    /// Sets the pacing figures the overlay shows under the frame rate, measured
    /// by the front end ([`crate::pacing::PacingStats::hud`]); `None` for a front
    /// end that does not measure them.
    pub fn set_pacing(&mut self, pacing: Option<wolf_render::PacingHud>) {
        self.perf.pacing = pacing;
    }

    /// Notes that drawing the last frame took `spent`. It counts toward the mean draw of the
    /// half-second window that [`Self::record_ticks`] publishes; until a window has published
    /// one, it shows as it is.
    pub fn record_draw(&mut self, spent: Duration) {
        let window = &mut self.perf_window;
        window.draws = window.draws.saturating_add(1);
        window.draw_us = window.draw_us.saturating_add(duration_us(spent));
        if !window.draws_published {
            self.perf.draw_us = duration_us(spent);
        }
    }

    /// Ends the phases of a frame: the render took `render_us` in all (`None` without a clock,
    /// which publishes nothing), its scene preparation and windows counted apart; the ticks
    /// counted since the last render are the frame's simulation, and start again from zero.
    pub(super) fn publish_phases(&mut self, render_us: Option<u64>) {
        let work = std::mem::take(&mut self.phase_work);
        self.perf.phases = render_us.map(|total| PhaseTimes {
            render_us: total
                .saturating_sub(work.scene_prep_us)
                .saturating_sub(work.ui_us),
            ..work
        });
    }

    /// Adds `spent`, what the front end took to compose its overlays over the last frame (the
    /// settings, the HUD), to the frame's UI phase.
    pub fn record_ui_overlay(&mut self, spent: Duration) {
        if let Some(phases) = &mut self.perf.phases {
            phases.ui_us = phases.ui_us.saturating_add(duration_us(spent));
        }
    }

    /// Where the last frame's time went, phase by phase; `None` before the first render, and
    /// where the engine has no clock (the browser).
    pub fn phase_times(&self) -> Option<PhaseTimes> {
        self.perf.phases
    }

    /// The figures the window-resolution HUD prints ([`wolf_render::overlay::render_hud`]): the
    /// rate the host measures, the time of a tick and of a draw, and with `with_heap` the
    /// resident memory where the platform reports it (reading it costs a system call).
    pub fn overlay_stats(&self, with_heap: bool) -> wolf_render::overlay::HudStats {
        let fps = self.perf.fps;
        // Tick rates are far below f32's exact integer range.
        #[allow(clippy::cast_precision_loss)]
        let target_fps = self.target_fps as f32;
        wolf_render::overlay::HudStats {
            fps,
            frame_time_ms: if fps > 0.0 { 1000.0 / fps } else { 0.0 },
            tick_time_us: self.perf.tick_us,
            draw_time_us: self.perf.draw_us,
            heap_bytes: if with_heap {
                crate::process_memory::ProcessMemory::current()
                    .and_then(|memory| usize::try_from(memory.rss).ok())
            } else {
                None
            },
            audio_latency_ms: self.audio_telemetry.map(|telemetry| telemetry.latency_ms),
            low_1_pct_fps: self.perf.pacing.and_then(|pacing| {
                wolf_render::overlay::HudStats::low_1_pct_from_p99_us(pacing.present_p99_us)
            }),
            target_fps,
        }
    }

    /// The figures of the overlay's memory line: the process as the kernel reports it (none
    /// where it cannot be read), the decoded pictures against their budget, and the glyphs the
    /// font caches hold.
    pub(super) fn hud_memory(&self) -> wolf_render::MemoryStats {
        const MIB: f32 = 1024.0 * 1024.0;
        #[allow(clippy::cast_precision_loss)]
        let mib = |bytes: usize| bytes as f32 / MIB;
        let process = crate::process_memory::ProcessMemory::current();
        #[allow(clippy::cast_precision_loss)]
        let process_mib = |bytes: u64| bytes as f32 / MIB;
        wolf_render::MemoryStats {
            vm_rss_mib: process.map(|memory| process_mib(memory.rss)),
            vm_hwm_mib: process.map(|memory| process_mib(memory.hwm)),
            texture_used_mib: mib(self
                .picture_textures
                .values()
                .map(crate::texture_cache::texture_bytes)
                .sum()),
            texture_budget_mib: self.picture_budget.limit().map(mib),
            texture_evictions: self.picture_budget.evictions(),
            glyph_cache_count: self.fonts.borrow().glyph_cache_count(),
        }
    }

    /// Sets the volume sliders and the `SoundFont` the panel's audio tab shows; `None` for a
    /// front end that has none.
    pub fn set_audio_levels(&mut self, levels: Option<AudioLevels>, soundfont: Option<String>) {
        self.audio_levels = levels;
        self.soundfont_name = soundfont;
    }

    /// Draws the developer panel over the whole `canvas`, a window-sized overlay, from the live
    /// state; nothing is read, allocated or written while no tab is open. The game frame
    /// ([`Self::presentation`]) never carries the panel.
    pub fn render_diagnostic_overlay(&self, canvas: &mut OverlayCanvas<'_>) {
        if !self.hud.is_open() {
            return;
        }
        self.with_hud_view(|view| self.hud.render_overlay(canvas, view));
    }
}
