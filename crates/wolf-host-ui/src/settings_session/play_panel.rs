//! The two panels a player opens over a running game, "Save anywhere" and "Message history".
//! They stop the game as the Settings window does. What they ask of the game is done in
//! [`SettingsSession::sync_host`], between two ticks.

use std::thread::JoinHandle;
use wolf_text::tr;

use wolf_host::EngineHost;
use wolf_host::calendar::Civil;
use wolf_host::engine::{CapturedMoment, GoBackError};
use wolf_host::history::HistoryEntry;
use wolf_host::moments::{self, MomentFiles, MomentKind};
use wolf_host::overlay_layer::OverlayLayer;
use wolf_host::settings::SettingsNav;

use super::SettingsSession;
use crate::slint_overlay::PointerPhase;
use crate::slint_panel::{HistoryLine, MomentLine, PanelContent, PanelEvent, SlintPanel};

/// Which panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayPanelKind {
    /// "Save anywhere".
    SaveAnywhere,
    /// "Message history".
    Messages,
}

/// What a yes does.
#[derive(Debug, Clone)]
enum Question {
    Remove(String),
    GoBackUnkept(String),
}

impl Question {
    fn words(&self) -> (&'static str, &'static str) {
        match self {
            Self::Remove(_) => (
                tr::panels_remove_this_moment_it_cannot(),
                tr::panels_remove(),
            ),
            Self::GoBackUnkept(_) => (tr::panels_the_place_where_you_are(), tr::panels_go_back()),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct PlayPanels {
    /// The player plays with fingers.
    touch_screen: bool,
    open: Option<PlayPanelKind>,
    view: Option<SlintPanel>,
    store: Option<Box<dyn MomentFilesDebug>>,
    /// The time, in milliseconds since 1970, and the seconds local time is ahead of UTC.
    clock: (u64, i32),
    /// The rows' file names, in the order shown.
    names: Vec<String>,
    events: Vec<PanelEvent>,
    question: Option<Question>,
    notice: String,
    blocker: String,
    focused: Option<usize>,
    /// The rows are to be read again.
    stale: bool,
    saving: Option<Saving>,
}

/// A moment taken and not yet in its file.
#[derive(Debug)]
struct Saving {
    created_ms: u64,
    encoding: Encoding,
}

/// The picture and the compression of a moment, which take longer than a press should hold
/// the game: a thread does them, except in the browser, which has none.
#[derive(Debug)]
enum Encoding {
    Thread(JoinHandle<Vec<u8>>),
    Done(Vec<u8>),
}

impl Encoding {
    fn start(taken: CapturedMoment) -> Self {
        if cfg!(target_arch = "wasm32") {
            Self::Done(taken.encode())
        } else {
            Self::Thread(std::thread::spawn(move || taken.encode()))
        }
    }

    fn is_done(&self) -> bool {
        match self {
            Self::Thread(thread) => thread.is_finished(),
            Self::Done(_) => true,
        }
    }

    /// The file's content; waits for it. Empty where the thread failed.
    fn finish(self) -> Vec<u8> {
        match self {
            Self::Thread(thread) => thread.join().unwrap_or_default(),
            Self::Done(bytes) => bytes,
        }
    }
}

impl Drop for PlayPanels {
    /// A moment the player saved is written before the game goes.
    fn drop(&mut self) {
        self.finish_saving(true);
    }
}

impl PlayPanels {
    /// Up or down: scrolls the history, or moves down the column of moments.
    fn step(&mut self, down: bool) {
        if self.open == Some(PlayPanelKind::Messages) {
            if let Some(view) = &self.view {
                view.scroll_rows(if down { -1.0 } else { 1.0 });
            }
        } else if self.question.is_none() {
            // The button, then each row's "Continue here".
            let last = 2 * self.names.len();
            self.focused = Some(match (self.focused, down) {
                (None, _) => 0,
                (Some(0), true) => last.min(1),
                (Some(at), true) if at + 2 <= last => at + 2,
                (Some(at), false) if at > 2 => at - 2,
                (Some(at), false) if at > 0 => 0,
                (Some(at), _) => at,
            });
        }
    }

    /// Writes the moment being saved once it is encoded, or now with `wait`. True when it did.
    fn finish_saving(&mut self, wait: bool) -> bool {
        if !self
            .saving
            .as_ref()
            .is_some_and(|saving| wait || saving.encoding.is_done())
        {
            return false;
        }
        let Some((saving, files)) = self.saving.take().zip(self.store.as_ref()) else {
            return false;
        };
        let bytes = saving.encoding.finish();
        let written = (!bytes.is_empty())
            .then(|| moments::add(&**files, saving.created_ms, MomentKind::Player, &bytes));
        let notice = match written {
            Some(Ok(_)) => tr::panels_saved(),
            failed => {
                log::warn!("a moment is not saved: {failed:?}");
                tr::panels_this_moment_could_not_be()
            }
        };
        notice.clone_into(&mut self.notice);
        self.stale = true;
        true
    }

    /// Presses the control a pad or a keyboard has selected.
    fn press_focused(&mut self) {
        let Some(at) = self.focused else {
            return;
        };
        let event = if self.question.is_some() {
            PanelEvent::Answer(at == 1)
        } else if at == 0 {
            PanelEvent::Save
        } else if (at - 1) % 2 == 0 {
            PanelEvent::Open((at - 1) / 2)
        } else {
            PanelEvent::Remove((at - 1) / 2)
        };
        self.events.push(event);
    }

    pub(super) fn open_panel(&self) -> Option<PlayPanelKind> {
        self.open
    }

    /// The wheel or a finger's scroll on the open panel; false without one.
    pub(super) fn scroll(&self, x: i32, y: i32, delta_x: f32, delta_y: f32) -> bool {
        if let Some(view) = &self.view {
            view.wheel(x, y, delta_x, delta_y);
        }
        self.open.is_some()
    }

    /// Draws the open panel into `layer`; false without one.
    pub(super) fn compose(
        &mut self,
        layer: &mut OverlayLayer,
        width: u32,
        height: u32,
        ui_scale: f32,
    ) -> bool {
        let (Some(_), Some(view)) = (self.open, &mut self.view) else {
            return false;
        };
        view.compose(layer, width, height, ui_scale);
        true
    }
}

/// [`MomentFiles`] that says what it is in a log.
pub trait MomentFilesDebug: MomentFiles + std::fmt::Debug {}

impl<T: MomentFiles + std::fmt::Debug> MomentFilesDebug for T {}

/// "12 min played", "3 h 12 min played".
fn played(ms: u64) -> String {
    let minutes = ms / 60_000;
    if minutes < 60 {
        tr::panels_minutes_played(minutes)
    } else {
        tr::panels_hours_played(minutes / 60, minutes % 60)
    }
}

/// "Today 18:42", "Yesterday 09:10", or the date and time, for a moment made at `then_ms`.
fn when(then_ms: u64, (now_ms, offset): (u64, i32)) -> String {
    let at = |ms: u64| Civil::from_unix(i64::try_from(ms / 1000).unwrap_or(0), offset);
    let then = at(then_ms);
    let time = then.date_and_minute();
    let clock = time.rsplit(' ').next().unwrap_or_default();
    if then.date() == at(now_ms).date() {
        tr::panels_today_at(clock)
    } else if then.date() == at(now_ms.saturating_sub(86_400_000)).date() {
        tr::panels_yesterday_at(clock)
    } else {
        time
    }
}

/// The picture of a moment as width, height and RGB bytes.
fn decode_picture(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .ok()?;
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut bytes).ok()?;
    let rgb = info.color_type == png::ColorType::Rgb && info.bit_depth == png::BitDepth::Eight;
    let small = info.width <= moments::PICTURE_SIDE && info.height <= moments::PICTURE_SIDE;
    bytes.truncate(info.buffer_size());
    (rgb && small).then_some((info.width, info.height, bytes))
}

/// The rows of the moments in `files`, with their file names.
fn rows(
    files: &dyn MomentFiles,
    host: &EngineHost,
    clock: (u64, i32),
) -> (Vec<String>, Vec<MomentLine>) {
    moments::list(files)
        .into_iter()
        .map(|(name, created, kind)| {
            let mut line = MomentLine {
                when: when(created, clock),
                automatic: kind == MomentKind::Automatic,
                ..MomentLine::default()
            };
            let bytes = files.read(&name).unwrap_or_default();
            if let Ok(moment) = moments::parse(&bytes) {
                line.played = played(moment.header.play_ms);
                line.picture = decode_picture(moment.picture);
            }
            if let Some(problem) = host.moment_problem(&bytes) {
                problem.message().clone_into(&mut line.problem);
            }
            (name, line)
        })
        .unzip()
}

/// An entry of the history as its row shows it.
fn history_row(entry: &HistoryEntry) -> HistoryLine {
    let speaker = match entry {
        HistoryEntry::Message { speaker, .. } => speaker.clone().unwrap_or_default(),
        _ => String::new(),
    };
    let note = matches!(entry, HistoryEntry::WentBack | HistoryEntry::Title);
    HistoryLine {
        speaker,
        text: entry.line(),
        note,
        choice: matches!(entry, HistoryEntry::Choice(_)),
    }
}

impl SettingsSession {
    /// Says the player plays with fingers: every button of the two panels is then large.
    pub fn set_touch_screen(&mut self, touch_screen: bool) {
        self.panels.touch_screen = touch_screen;
    }

    /// Where the running game's moments are kept; `None` leaves "Save anywhere" out.
    pub fn set_moment_files(&mut self, files: Option<Box<dyn MomentFilesDebug>>) {
        self.panels.finish_saving(true);
        self.quick_bar.set_moments_kept(files.is_some());
        self.panels.store = files;
        self.panels.stale = true;
        self.push_panel_rows();
    }

    /// The time now, in milliseconds since 1970, and the seconds local time is ahead of UTC:
    /// what a new moment is stamped with and the rows are told from.
    pub fn set_moment_time(&mut self, now_ms: u64, utc_offset: i32) {
        self.panels.clock = (now_ms, utc_offset);
    }

    /// The time last told by [`Self::set_moment_time`].
    pub fn moment_time(&self) -> (u64, i32) {
        self.panels.clock
    }

    /// Whether this build and game have `panel`: what its button and keys are shown for.
    pub fn panel_allowed(&self, panel: PlayPanelKind) -> bool {
        match panel {
            PlayPanelKind::SaveAnywhere => {
                self.policy.save_anywhere_enabled() && self.panels.store.is_some()
            }
            PlayPanelKind::Messages => self.policy.message_history_enabled(),
        }
    }

    /// Opens `panel`; false when it cannot be opened here.
    pub fn open_panel(&mut self, panel: PlayPanelKind) -> bool {
        if !self.panel_allowed(panel) || self.is_open() {
            return false;
        }
        let panels = &mut self.panels;
        panels.open = Some(panel);
        panels.question = None;
        panels.notice.clear();
        panels.blocker.clear();
        panels.focused = None;
        panels.events.clear();
        panels.stale = true;
        true
    }

    /// The key or button of `panel`: opens it, or closes it when it is the one open. False when
    /// it cannot be opened here, so the press is the game's.
    pub fn toggle_panel(&mut self, panel: PlayPanelKind) -> bool {
        if self.panel() == Some(panel) {
            self.close_panel();
            return true;
        }
        self.open_panel(panel)
    }

    /// Shows the "Save anywhere" and "Messages" rows of the settings of a running game.
    pub(super) fn push_panel_rows(&mut self) {
        let save = self.in_game && self.panel_allowed(PlayPanelKind::SaveAnywhere);
        let messages = self.in_game && self.panel_allowed(PlayPanelKind::Messages);
        if let Some(slint) = &mut self.slint {
            slint.set_panel_rows(save, messages);
        }
    }

    /// The panel open, if any.
    pub fn panel(&self) -> Option<PlayPanelKind> {
        self.panels.open
    }

    /// Closes the panel.
    pub fn close_panel(&mut self) {
        self.panels.open = None;
        self.panels.view = None;
        self.panels.question = None;
        self.layer_is_slint = false;
        self.quick_bar_drawn = None;
        self.hud_drawn = None;
    }

    /// A pad or key on the panel. True when one is open, which takes every one.
    pub(super) fn panel_nav(&mut self, nav: SettingsNav) -> bool {
        if self.panels.open.is_none() {
            return false;
        }
        let panels = &mut self.panels;
        match nav {
            SettingsNav::Back => {
                if panels.question.take().is_some() {
                    panels.focused = None;
                } else {
                    self.close_panel();
                }
            }
            SettingsNav::Up => panels.step(false),
            SettingsNav::Down => panels.step(true),
            SettingsNav::Left | SettingsNav::Right => {
                let right = nav == SettingsNav::Right;
                if panels.question.is_some() {
                    panels.focused = Some(usize::from(right));
                } else if let Some(at) = panels.focused.filter(|&at| at > 0) {
                    // Between a row's two buttons.
                    let first = at - (at - 1) % 2;
                    panels.focused = Some(first + usize::from(right));
                }
            }
            SettingsNav::Confirm => panels.press_focused(),
            SettingsNav::NextTab | SettingsNav::PrevTab | SettingsNav::ResetDefaults => {}
        }
        true
    }

    /// A pointer on the panel. True when one is open, which takes every one.
    pub(super) fn panel_pointer(&mut self, x: i32, y: i32, phase: PointerPhase) -> bool {
        if self.panels.open.is_none() {
            return false;
        }
        if let Some(view) = &self.panels.view {
            view.pointer(x, y, phase);
        }
        true
    }

    /// Does what the panel asked for and brings it up to date with `host`.
    pub(super) fn serve_panel(&mut self, host: &mut EngineHost) {
        self.panels.finish_saving(false);
        if self.panels.open.is_none() {
            return;
        }
        let mut events = std::mem::take(&mut self.panels.events);
        if let Some(view) = &self.panels.view {
            events.extend(view.take_events());
        }
        for event in events {
            self.panel_event(event, host);
        }
        self.refresh_panel(host);
    }

    /// Writes a moment whose encoding has ended while the game stands still, where no tick
    /// serves the panel.
    pub(super) fn finish_saving(&mut self, host: &EngineHost) {
        if self.panels.finish_saving(false) {
            self.refresh_panel(host);
        }
    }

    /// Whether a moment is still being saved: the front end keeps composing until it is.
    pub(super) fn is_saving(&self) -> bool {
        self.panels.saving.is_some()
    }

    /// Brings the open panel up to date with `host`.
    fn refresh_panel(&mut self, host: &EngineHost) {
        let Some(open) = self.panels.open else {
            return;
        };
        let touch = self.panels.touch_screen;
        let view = self.panels.view.get_or_insert_with(SlintPanel::new);
        if std::mem::take(&mut self.panels.stale) {
            match (open, &self.panels.store) {
                (PlayPanelKind::Messages, _) => {
                    view.set_history(host.history().entries().map(history_row));
                    view.scroll_to_newest();
                }
                (PlayPanelKind::SaveAnywhere, Some(files)) => {
                    let (names, lines) = rows(&**files, host, self.panels.clock);
                    self.panels.names = names;
                    view.set_moments(&lines);
                }
                (PlayPanelKind::SaveAnywhere, None) => {}
            }
        }
        let light = self.settings.theme_mode.is_light(self.system_light);
        view.set_theme(light, &self.policy);
        self.panels.blocker = host
            .moment_blocker()
            .map_or_else(String::new, |blocker| blocker.message().to_owned());
        let (question, yes) = self
            .panels
            .question
            .as_ref()
            .map_or(("", ""), Question::words);
        view.set_content(&PanelContent {
            messages: open == PlayPanelKind::Messages,
            blocker: self.panels.blocker.clone(),
            notice: self.panels.notice.clone(),
            question: question.to_owned(),
            yes: yes.to_owned(),
            focused: self.panels.focused,
            touch,
        });
    }

    fn panel_event(&mut self, event: PanelEvent, host: &mut EngineHost) {
        let named = |names: &[String], at: usize| names.get(at).cloned();
        match event {
            PanelEvent::Close => self.close_panel(),
            PanelEvent::Save => self.save_moment(host),
            PanelEvent::Open(at) => {
                if let Some(name) = named(&self.panels.names, at) {
                    self.go_back(host, name, false);
                }
            }
            PanelEvent::Remove(at) => {
                if let Some(name) = named(&self.panels.names, at) {
                    self.panels.question = Some(Question::Remove(name));
                    self.panels.notice.clear();
                    self.panels.focused = self.panels.focused.map(|_| 0);
                }
            }
            PanelEvent::Answer(yes) => {
                let question = self.panels.question.take();
                self.panels.focused = None;
                match question.filter(|_| yes) {
                    Some(Question::Remove(name)) => {
                        if let Some(files) = &self.panels.store
                            && let Err(error) = files.remove(&name)
                        {
                            log::warn!("a moment is not removed: {error}");
                            tr::panels_this_moment_could_not_be_2()
                                .clone_into(&mut self.panels.notice);
                        }
                        self.panels.stale = true;
                    }
                    Some(Question::GoBackUnkept(name)) => self.go_back(host, name, true),
                    None => {}
                }
            }
        }
    }

    fn save_moment(&mut self, host: &mut EngineHost) {
        // A second press while the first moment is being written adds nothing.
        if self.panels.store.is_none() || self.panels.saving.is_some() {
            return;
        }
        let now = self.panels.clock.0;
        // A blocker shows under the button, which takes no press while there is one.
        let Ok(taken) = host.capture_moment(now) else {
            return;
        };
        self.panels.saving = Some(Saving {
            created_ms: now,
            encoding: Encoding::start(taken),
        });
        tr::panels_saving().clone_into(&mut self.panels.notice);
    }

    fn go_back(&mut self, host: &mut EngineHost, name: String, even_unkept: bool) {
        self.panels.finish_saving(true);
        let Some(files) = &self.panels.store else {
            return;
        };
        match host.go_back_to_moment(&**files, &name, self.panels.clock.0, even_unkept) {
            Ok(()) => {
                // The state brought the settings of its own time: the player's go on again.
                self.applied = None;
                self.synced_sys_audio = None;
                self.close_panel();
            }
            Err(GoBackError::NotKept) => {
                self.panels.question = Some(Question::GoBackUnkept(name));
                self.panels.focused = self.panels.focused.map(|_| 0);
            }
            Err(error) => {
                error.to_string().clone_into(&mut self.panels.notice);
                self.panels.stale = true;
            }
        }
    }
}

#[cfg(test)]
mod tests;
