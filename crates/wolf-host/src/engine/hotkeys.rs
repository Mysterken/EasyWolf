//! Player hotkeys and the diagnostic HUD controls: the F12 title reset and the HUD scroll keys.

use super::*;

impl EngineHost {
    /// Restarts the game as it began (command 174): events, variables,
    /// party, screen effects and databases are reset, every sound stops, and the hero is
    /// back where a new game starts, facing down. The system variables are
    /// those `Game.dat` gave.
    pub fn return_to_title(&mut self) {
        self.record_action(StartAction::Title);
        self.go_to_title();
    }

    /// [`Self::return_to_title`] as the game's own command 174 does it, which a replay does by
    /// itself.
    pub(super) fn go_to_title(&mut self) {
        self.record_title_start();
        self.collect_history();
        self.history.push(crate::history::HistoryEntry::Title);
        self.title_returns = self.title_returns.wrapping_add(1);
        self.reset_developer_recording();
        // What a finger or a screen probe still had to do belongs to the game that ends.
        self.drop_pending_input();
        // So does a transfer waiting for its map, which would move the hero later.
        self.pending_transfer = None;
        self.pending_follow_up = None;
        // The player's own switches are not the game's to reset.
        let no_clip = self.events.world.no_clip;
        let window_active = self.window_active();
        self.events.reset_game();
        self.events.world.no_clip = no_clip;
        let info = self.start.system_info;
        let variables = &mut self.events.world.variables;
        info.apply(variables);
        info.apply_window_defaults(variables);
        variables
            .system
            .insert(SYSTEM_WINDOW_ACTIVE, i32::from(window_active));
        // Whether a new game starts the play time over is not confirmed; see `PlayTime`.
        self.play_time.new_game(variables);
        self.frozen_frame = None;
        self.text_entry = None;
        // The party is the game's again, so the hero shows the boot graphic and no follower
        // of the game left behind stays on the title.
        self.player_texture = self.start.player_texture.clone();
        self.leader_layout = self.start.player_layout;
        self.leader_sprite = String::new();
        self.leader_waiting = false;
        self.follower_sprites = Default::default();
        self.follower_layouts = Default::default();
        self.follower_waiting = Default::default();
        self.follower_textures = Default::default();
        self.mixer.stop_all(self.audio.as_ref());
        let (x, y) = self.start.at;
        match self.start.map_id {
            Some(map_id) => {
                // The game starts over, so the title's map is built from its file even when
                // it is the one shown: nothing its events changed stays. It is placed first,
                // for a map that cannot be read.
                if self.events.map_id == map_id {
                    self.player.warp_to(HalfPoint::of_tile(x, y));
                    self.events.reset_actors(&self.map.events);
                    self.events.map_id = UNKNOWN_MAP_ID;
                }
                self.transfer_waiting(map_id, HalfPoint::of_tile(x, y), FollowUp::ReturnToTitle);
            }
            None => {
                self.player.warp_to(HalfPoint::of_tile(x, y));
                self.events.reset_actors(&self.map.events);
                self.finish_return_to_title();
            }
        }
    }

    /// Forgets what a finger, a tap or a screen probe still had to do.
    pub(super) fn drop_pending_input(&mut self) {
        self.cancel_tap_to_walk();
        self.last_tap_walk = None;
        self.tap_ring = None;
        self.event_was_running = false;
        self.mouse_hold = 0;
        self.choice_touch_row = None;
        self.touch_map = TouchMap::None;
        self.probe_replay = None;
        self.swipe_queue.clear();
        self.swipe_gap = false;
        self.assist_pulse = (false, false);
        self.drag = DragMode::Idle;
        self.drag_at = None;
        self.failed_probe_root = None;
    }

    /// The player's F12: back to the title as command 174 does it, and
    /// system variable 120 reads 1 so the title's events can tell.
    pub fn soft_reset(&mut self) {
        self.record_action(StartAction::SoftReset);
        self.go_to_title();
        self.record_reset(RESET_BY_F12);
    }

    /// Writes system variable 120 ([`SYSTEM_RESET_HISTORY`]) after a reset
    /// set the system variables back to their boot values.
    pub(super) fn record_reset(&mut self, by: i32) {
        self.events
            .world
            .variables
            .system
            .insert(SYSTEM_RESET_HISTORY, by);
    }

    /// What a return to the title does once the hero is on the start map.
    pub(super) fn finish_return_to_title(&mut self) {
        // The hero's route of the game left behind does not go on at the title.
        self.events.hero.cancel_forced_route();
        self.events.map_id = self.start.map_id.unwrap_or(UNKNOWN_MAP_ID);
        self.events.refresh_map_loop();
        self.player.facing = Direction::Down;
        self.update_camera();
    }

    /// How many lines the open tab of the developer panel scrolls through, for
    /// [`DiagnosticHud::handle_drag`] and [`DiagnosticHud::handle_scroll`]; 0 while closed.
    pub(crate) fn hud_scroll_extent(&self) -> u32 {
        if !self.hud.is_open() {
            return 0;
        }
        self.with_hud_view(|view| {
            if self.hud.is_external() {
                // The rows the Slint panel lists; a card with little room across lists more.
                let rows = self.hud.snapshot(view, self.hud.is_narrow()).rows.len();
                u32::try_from(rows).unwrap_or(u32::MAX)
            } else {
                self.hud.scroll_extent(view)
            }
        })
    }

    /// The open tab of the developer panel as data for the Slint panel
    /// ([`wolf_render::HudSnapshot`]); empty while closed. `narrow` puts a label and its figure on
    /// a row of their own.
    pub fn hud_snapshot(&self, narrow: bool) -> wolf_render::HudSnapshot {
        if !self.hud.is_open() {
            return wolf_render::HudSnapshot::default();
        }
        self.with_hud_view(|view| self.hud.snapshot(view, narrow))
    }

    /// Applies a panel key a front end mapped; true when the panel took it, so the game must not
    /// see it. Like [`DiagnosticHud::handle`], but the scroll keys stop at the end of the list.
    pub fn hud_key(&mut self, key: wolf_render::HudKey) -> bool {
        match key {
            wolf_render::HudKey::ScrollUp if self.hud.is_open() => self.hud_scroll(-1),
            wolf_render::HudKey::ScrollDown if self.hud.is_open() => self.hud_scroll(1),
            _ => self.hud.handle(key),
        }
    }

    /// A finger or pointer moved `dy` pixels down since the panel last scrolled; see
    /// [`DiagnosticHud::handle_drag`]. True when it scrolled.
    pub fn hud_drag(&mut self, dy: i32) -> bool {
        let extent = self.hud_scroll_extent();
        self.hud.handle_drag(dy, extent)
    }

    /// A finger or pointer moved `dx` pixels to the right since the panel last panned; see
    /// [`DiagnosticHud::handle_pan`]. `max_pan` is how many characters the rows overflow the card
    /// (`wolf_host_ui::SettingsSession::hud_max_pan`). True when it panned.
    pub fn hud_pan(&mut self, dx: i32, max_pan: u32) -> bool {
        self.hud.handle_pan(dx, max_pan)
    }

    /// The mouse wheel moved `lines` lines, positive toward the end of the list; see
    /// [`DiagnosticHud::handle_scroll`]. True while the panel is open.
    pub fn hud_scroll(&mut self, lines: i32) -> bool {
        let extent = self.hud_scroll_extent();
        self.hud.handle_scroll(lines, extent)
    }

    /// The text the panel's copy buttons put on the clipboard: the open tab, or with `report` a
    /// whole bug report (the engine, pictures, audio, events, the variables that are set, the
    /// faults and the newest lines of the session log). The player's folder is hidden as in
    /// "Export Logs". `None` for the tab while no tab is open.
    pub fn hud_copy_text(&self, report: bool) -> Option<String> {
        let text = self.with_hud_view(|view| {
            if report {
                Some(DiagnosticHud::report_text(view))
            } else {
                self.hud.export_text(view)
            }
        })?;
        let text = if report {
            let mut full = format!(
                "EasyWolf {} ({} {})\nTick {}\n\n{text}\n## Recent log\n",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH,
                self.tick_count,
            );
            for line in crate::session_log::recent_lines(HUD_REPORT_LOG_LINES) {
                full.push_str(&line);
                full.push('\n');
            }
            full
        } else {
            text
        };
        let homes: Vec<String> = ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .collect();
        Some(crate::session_log::sanitize(&text, &homes))
    }

    /// Builds the panel's read-only view of the live state and hands it to `f`.
    pub(super) fn with_hud_view<R>(&self, f: impl FnOnce(&HudView<'_>) -> R) -> R {
        let memory = self.hud_memory();
        let (warnings, faults): (Vec<&EngineFault>, Vec<&EngineFault>) = self
            .faults
            .iter()
            .partition(|fault| fault.category.is_warning());
        let newest = |list: &[&EngineFault]| -> Vec<String> {
            list.iter()
                .rev()
                .take(HUD_RECENT_FAULTS)
                .rev()
                .map(|fault| fault.summary())
                .collect()
        };
        let recent_faults = newest(&faults);
        let recent_warnings = newest(&warnings);
        let recent_trace = self.recent_trace();
        let view = HudView {
            runner: &self.events,
            player: &self.player,
            perf: PerfStats {
                ticks: self.tick_count,
                memory: Some(memory),
                gpu: self.gpu_hud(),
                ..self.perf
            },
            audio: AudioStatus {
                telemetry: self.audio_telemetry,
                bgm: self.mixer.bgm(),
                bgs: self.mixer.bgs(0),
                se_voices: self.audio.active_sounds(),
                levels: self.audio_levels,
                soundfont: self.soundfont_name.as_deref(),
            },
            textures: Some(&self.picture_textures),
            stream: self.stream,
            fault_count: faults.len(),
            recent_faults: &recent_faults,
            warning_count: warnings.len(),
            recent_warnings: &recent_warnings,
            system: Some(&self.start.system_info),
            recent_trace: &recent_trace,
        };
        f(&view)
    }

    /// Attaches the developer trace ring to the event world, or takes it off. Turning it on
    /// leaves a sink someone else attached in place (the ring then stays empty); turning it off
    /// detaches only the ring itself. Calling it again with the same switch re-attaches the ring
    /// if the world lost it, and is otherwise a no-op.
    pub fn set_trace_ring_enabled(&mut self, enabled: bool) {
        let trace = &mut self.events.world.trace;
        if enabled {
            let tick = self.tick_count;
            let (_, handle) = self.trace_ring.get_or_insert_with(|| {
                let mut sink = TraceRingSink::new();
                sink.set_tick(tick);
                let ring = Rc::new(RefCell::new(sink));
                let handle = wolf_core::TraceHandle::new(ring.clone());
                (ring, handle)
            });
            if !trace.is_on() {
                *trace = handle.clone();
            }
        } else if let Some((_, handle)) = self.trace_ring.take()
            && trace.shares(&handle)
        {
            *trace = wolf_core::TraceHandle::off();
        }
    }

    /// The trace ring's lines, oldest first; empty while it is off.
    pub(crate) fn recent_trace(&self) -> Vec<String> {
        self.trace_ring
            .as_ref()
            .map_or_else(Vec::new, |(ring, _)| ring.borrow().lines())
    }
}
