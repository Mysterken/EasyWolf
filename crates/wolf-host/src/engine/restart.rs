//! The restart with launch arguments (command 1000, sub-operation 6): a full boot of the game
//! from another basic data folder, in the host that runs it.

use super::*;
use crate::{AssetLoader, use_basic_folder};

/// The folders `-basic` and `-basic2` name in the launch arguments `arguments`, in the order
/// they are tried. A value may be quoted.
fn basic_folder_arguments(arguments: &str) -> Vec<String> {
    let mut words = Vec::new();
    // `Some` once a word has begun, so `""` is a word.
    let mut word: Option<String> = None;
    let mut quoted = false;
    for c in arguments.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    ["-basic", "-basic2"]
        .into_iter()
        .filter_map(|flag| {
            let at = words.iter().position(|w| w.eq_ignore_ascii_case(flag))?;
            words.get(at + 1).filter(|value| !value.is_empty()).cloned()
        })
        .collect()
}

impl EngineHost {
    /// Starts the game again as a new process given `arguments` would: everything the game
    /// holds is let go and read again, from the folder the arguments name (else `BasicData`).
    /// What the front end installed stays, and so do the saves and the files the game wrote.
    /// A host without game files has nothing to boot and goes on.
    pub(super) fn restart_with_arguments(&mut self, arguments: &str) {
        let Some(current) = self.boot_files.clone() else {
            return;
        };
        let base = current.without_basic_folder().unwrap_or(current);
        let folders = basic_folder_arguments(arguments);
        let folders: Vec<&str> = folders.iter().map(String::as_str).collect();
        let loaded = AssetLoader::load_from(Some(use_basic_folder(base, &folders)));
        self.videos.silence(self.audio.as_ref());
        self.mixer.stop_all(self.audio.as_ref());
        let audio = std::mem::replace(&mut self.audio, Box::new(NullAudio));
        let prep = EnginePrep::new(&loaded);
        let fresh = Self::build(loaded, prep, audio);
        let old = std::mem::replace(self, fresh);
        self.adopt_host_settings(old);
    }

    /// Takes from `old` what its front end set on it, which a new boot does not read from the
    /// game.
    fn adopt_host_settings(&mut self, mut old: EngineHost) {
        // Before anything moves out of `old`, which this borrows whole.
        let window_active = old.window_active();
        #[cfg(feature = "gpu")]
        if let Some(renderer) = old.detach_gpu_renderer() {
            self.attach_gpu_renderer(renderer);
        }
        // The developer's recording goes on through a restart, which it marks.
        self.developer_recording = old.developer_recording.take();
        self.reset_developer_recording();
        self.record_action(StartAction::Restart);
        self.sync_load_copy();
        // The saves and the files the game wrote, with the voice they speak with.
        let capacities = self.events.world.databases.bank_capacities();
        self.events.world.strings = std::mem::take(&mut old.events.world.strings);
        self.events.world.saves =
            std::mem::take(&mut old.events.world.saves).with_bank_capacities(capacities);
        self.events
            .world
            .variables
            .keep_random(&old.events.world.random());
        self.events
            .world
            .variables
            .keep_clock_tape(old.events.world.variables.clock_tape());
        self.speech = std::mem::take(&mut old.speech);
        // What the player was told is theirs to read on.
        old.collect_history();
        self.history = std::mem::take(&mut old.history);
        if let Some(clock) = old.clock.take() {
            self.set_clock(clock);
        }
        self.events.world.variables.system_language = old.events.world.variables.system_language;
        if old.events.step_unit != old.game_step_unit {
            self.events.step_unit = old.events.step_unit;
        }
        self.input = old.input;
        self.warn = old.warn;
        self.error_log_path = old.error_log_path;
        self.stream = old.stream;
        self.audio_telemetry = old.audio_telemetry;
        self.soundfont_name = old.soundfont_name;
        self.videos.mode = old.videos.mode;
        // The fonts the front end loaded; the game's metrics measure with this engine.
        std::mem::swap(&mut *self.fonts.borrow_mut(), &mut *old.fonts.borrow_mut());
        self.game_fonts = old.game_fonts;
        self.system_fonts = old.system_fonts;
        self.hud = old.hud;
        self.perf = old.perf;
        self.interactive_text_input = old.interactive_text_input;
        self.tap_to_walk = old.tap_to_walk;
        self.frame_interpolation = old.frame_interpolation;
        self.subpixel_scrolling = old.subpixel_scrolling;
        self.camera_smoothing = old.camera_smoothing;
        self.events.compat.host_locale = old.events.compat.host_locale;
        self.tap_interact = old.tap_interact;
        self.tap_dash_mode = old.tap_dash_mode;
        self.tap_assist = old.tap_assist;
        self.two_finger_cancel = old.two_finger_cancel;
        self.long_press_ms = old.long_press_ms;
        self.swipe_step_mm = old.swipe_step_mm;
        self.margin_taps = old.margin_taps;
        self.show_collision = old.show_collision;
        self.show_event_ids = old.show_event_ids;
        self.probe_taps = old.probe_taps;
        self.replay_ticks_per_step = old.replay_ticks_per_step;
        self.haptics = old.haptics;
        self.touch_navigation = old.touch_navigation;
        self.audio_levels = old.audio_levels;
        self.events.world.no_clip = old.events.world.no_clip;
        self.set_texture_budget(old.picture_budget.limit());
        self.set_repeated_frames_detected(old.motion.repeated.is_some());
        self.set_trace_ring_enabled(old.trace_ring.is_some());
        self.set_window_active(window_active);
        self.title_returns = old.title_returns.wrapping_add(1);
        self.set_ui_scale(old.ui_scale);
        self.set_extend_aspect(old.extend_aspect);
    }
}

#[cfg(test)]
mod tests {
    use super::basic_folder_arguments;

    #[test]
    fn launch_arguments_name_the_basic_folders_in_order() {
        assert_eq!(
            basic_folder_arguments(r#"-basic2 "B Data" -x -basic A"#),
            ["A", "B Data"]
        );
        assert!(basic_folder_arguments(r#"-basic "" -basic2"#).is_empty());
    }
}
