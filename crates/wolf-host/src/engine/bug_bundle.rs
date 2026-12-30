//! The developer "time machine" and one-click bug bundles (`.ewbug.zip`).
//!
//! While Developer Mode records ([`EngineHost::set_developer_recording_enabled`]), every tick
//! keeps the input the game saw ([`InputRing`]) and every [`PRE_STATE_INTERVAL_TICKS`] ticks a
//! savestate of the game before the tick runs, two of them at a time. A bug bundle
//! ([`EngineHost::build_bug_bundle`]) holds the state now, the older of the two states, the input
//! from that state to now, a screenshot and the diagnostic report: a headless tool restores the
//! older state and replays the input to watch the bug happen again (`replay_state --pre`).
//!
//! | file | what it holds |
//! |------|---------------|
//! | `manifest.json` | the game, the ticks, and how to replay ([`BUG_BUNDLE_SCHEMA_VERSION`]) |
//! | `state.ewstate` | the savestate of the frame the bundle was taken on |
//! | `pre_state.ewstate` | the rolling savestate 3 to 6 seconds earlier, when one was taken |
//! | `screenshot.png` | the game's frame, without the overlay |
//! | `report.txt` | the diagnostic report |
//! | `recent_input.jsonl`, `recent_mouse.jsonl` | the input from `input_tick_base` on, tick 0 being that tick |
//! | `start/…` | the save files the game was loaded from, as they were read; none for a new game |
//! | `start_state.ewstate` | the savestate of the first tick after that load, or of the new game |
//! | `start_input.jsonl`, `start_mouse.jsonl` | every input since, tick 0 being that state's |
//! | `previous_start/…` | the same for the start before it, up to the latest start |
//!
//! The last four are the long recording ([`start`]).

mod start;

pub use start::{START_RECORDING_MAX_BYTES, START_RECORDING_MAX_TICKS, StartAction};

use std::fmt::Write as _;
use std::io;

use self::start::{Origin, Segment, StartRecording};

use super::input_ring::InputRing;
use super::savestate::deflate_state;
use super::*;

/// The version of `manifest.json`'s layout.
pub const BUG_BUNDLE_SCHEMA_VERSION: u32 = 1;
/// How many ticks apart the rolling pre-states are taken (3 seconds at 60 ticks a second).
pub const PRE_STATE_INTERVAL_TICKS: u64 = 180;

/// The bundle's `manifest.json`.
pub const BUNDLE_MANIFEST: &str = "manifest.json";
/// The bundle's state of the frame it was taken on.
pub const BUNDLE_STATE: &str = "state.ewstate";
/// The bundle's earlier state, the replay's start.
pub const BUNDLE_PRE_STATE: &str = "pre_state.ewstate";
/// The bundle's screenshot.
pub const BUNDLE_SCREENSHOT: &str = "screenshot.png";
/// The bundle's diagnostic report.
pub const BUNDLE_REPORT: &str = "report.txt";
/// The bundle's keys, as `run_scenario`'s `input.jsonl`.
pub const BUNDLE_INPUT: &str = "recent_input.jsonl";
/// The bundle's pointer, as `run_scenario`'s `mouse.jsonl`.
pub const BUNDLE_MOUSE: &str = "recent_mouse.jsonl";
/// The folder of the latest start's save files.
pub const BUNDLE_START_FOLDER: &str = "start/";
/// The folder of the start before the latest, with its own state and input.
pub const BUNDLE_PREVIOUS_START_FOLDER: &str = "previous_start/";
/// The latest start's savestate.
pub const BUNDLE_START_STATE: &str = "start_state.ewstate";
/// The latest start's keys and actions.
pub const BUNDLE_START_INPUT: &str = "start_input.jsonl";
/// The latest start's pointer.
pub const BUNDLE_START_MOUSE: &str = "start_mouse.jsonl";

/// What Developer Mode records: the input ring and the two newest pre-states (uncompressed
/// `EWSTATE` states, deflated only when a bundle takes one).
#[derive(Debug, Default)]
pub(super) struct DeveloperRecording {
    inputs: InputRing,
    older: Option<(u64, Vec<u8>)>,
    latest: Option<(u64, Vec<u8>)>,
    start: StartRecording,
}

impl DeveloperRecording {
    fn clear(&mut self) {
        self.inputs.clear();
        self.older = None;
        self.latest = None;
    }

    /// Whether a pre-state is due before tick `tick` runs.
    fn pre_state_due(&self, tick: u64) -> bool {
        self.latest
            .as_ref()
            .is_none_or(|&(at, _)| tick >= at.saturating_add(PRE_STATE_INTERVAL_TICKS))
    }

    /// The pre-state a bundle starts its replay from: the older one when the input ring still
    /// reaches back to it, else the newer.
    fn pre_state(&self) -> Option<(u64, &[u8])> {
        let covered =
            |&&(at, _): &&(u64, Vec<u8>)| self.inputs.first_tick().is_some_and(|first| first <= at);
        self.older
            .as_ref()
            .filter(covered)
            .or(self.latest.as_ref())
            .map(|(at, raw)| (*at, raw.as_slice()))
    }
}

/// What a bundle or a savestate file gave ([`extract_state_from_bundle`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleExtract {
    /// The savestate to restore.
    pub state: Vec<u8>,
    /// The state is the bundle's `pre_state.ewstate`.
    pub from_pre_state: bool,
    /// The bytes were a bug bundle (else a savestate file).
    pub from_bundle: bool,
    /// The bundle's `manifest.json`.
    pub manifest: Option<String>,
    /// The bundle's `recent_input.jsonl`.
    pub recent_input: Option<String>,
    /// The bundle's `recent_mouse.jsonl`.
    pub recent_mouse: Option<String>,
}

/// Whether `bytes` are a ZIP archive (a bug bundle) rather than a savestate.
pub fn is_bug_bundle(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

/// The savestate `bytes` hold: a `.ewbug.zip` bundle's `state.ewstate` (`pre_state.ewstate`
/// with `use_pre_state`) and the bundle's other text files, or a `.ewstate` file as it is.
///
/// # Errors
///
/// The bundle does not read or lacks the state asked for, or `use_pre_state` is asked of a
/// savestate file.
pub fn extract_state_from_bundle(
    bytes: &[u8],
    use_pre_state: bool,
) -> Result<BundleExtract, String> {
    if !is_bug_bundle(bytes) {
        if use_pre_state {
            return Err("a savestate file holds no pre-state: pass a .ewbug.zip bundle".to_owned());
        }
        return Ok(BundleExtract {
            state: bytes.to_vec(),
            from_pre_state: false,
            from_bundle: false,
            manifest: None,
            recent_input: None,
            recent_mouse: None,
        });
    }
    let entries = crate::sideload::read_zip_directory(bytes).map_err(|error| error.to_string())?;
    let read = |name: &str| -> Result<Option<Vec<u8>>, String> {
        entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| {
                crate::sideload::read_zip_entry(bytes, entry).map_err(|error| error.to_string())
            })
            .transpose()
    };
    let text = |name: &str| -> Result<Option<String>, String> {
        Ok(read(name)?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    };
    let name = if use_pre_state {
        BUNDLE_PRE_STATE
    } else {
        BUNDLE_STATE
    };
    let state = read(name)?.ok_or_else(|| format!("the bundle has no {name}"))?;
    Ok(BundleExtract {
        state,
        from_pre_state: use_pre_state,
        from_bundle: true,
        manifest: text(BUNDLE_MANIFEST)?,
        recent_input: text(BUNDLE_INPUT)?,
        recent_mouse: text(BUNDLE_MOUSE)?,
    })
}

/// A bundle's start, latest or earlier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleStart {
    /// The savestate of the first tick.
    pub state: Vec<u8>,
    /// The save files, named as the game folder names them.
    pub saves: Vec<(String, Vec<u8>)>,
    /// The keys and actions (`start_input.jsonl`); `None` when the recording gave up.
    pub input: Option<String>,
    /// The pointer (`start_mouse.jsonl`).
    pub mouse: Option<String>,
}

/// The latest start of the bundle `bytes`, or the one before it.
///
/// # Errors
///
/// The bundle does not read, or holds no such start.
pub fn extract_start_from_bundle(bytes: &[u8], previous: bool) -> Result<BundleStart, String> {
    let entries = crate::sideload::read_zip_directory(bytes).map_err(|error| error.to_string())?;
    let folder = if previous {
        BUNDLE_PREVIOUS_START_FOLDER
    } else {
        ""
    };
    let saves_folder = if previous {
        BUNDLE_PREVIOUS_START_FOLDER
    } else {
        BUNDLE_START_FOLDER
    };
    let read = |name: &str| -> Result<Option<Vec<u8>>, String> {
        entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| {
                crate::sideload::read_zip_entry(bytes, entry).map_err(|error| error.to_string())
            })
            .transpose()
    };
    let text = |name: &str| -> Result<Option<String>, String> {
        Ok(read(&format!("{folder}{name}"))?
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    };
    let state = read(&format!("{folder}{BUNDLE_START_STATE}"))?.ok_or_else(|| {
        let which = if previous { "earlier start" } else { "start" };
        format!("the bundle holds no {which}: see `start` in its manifest.json")
    })?;
    let own = [BUNDLE_START_STATE, BUNDLE_START_INPUT, BUNDLE_START_MOUSE];
    let mut saves = Vec::new();
    for entry in &entries {
        let Some(name) = entry.name.strip_prefix(saves_folder) else {
            continue;
        };
        if !own.contains(&name) {
            let data =
                crate::sideload::read_zip_entry(bytes, entry).map_err(|error| error.to_string())?;
            saves.push((name.to_owned(), data));
        }
    }
    Ok(BundleStart {
        state,
        saves,
        input: text(BUNDLE_START_INPUT)?,
        mouse: text(BUNDLE_START_MOUSE)?,
    })
}

/// The name of the file at the end of `path`.
fn save_file_base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The entries of a start: the save files below `saves_folder`, the state and the input below
/// `folder`. A file name that would leave its folder is left out.
fn start_entries(segment: &Segment, saves_folder: &str, folder: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    if let Some(files) = segment.origin.files() {
        for (name, bytes) in files {
            if let Some(name) = crate::sideload::normalize_path(&name.replace('\\', "/")) {
                out.push((format!("{saves_folder}{name}"), bytes.clone()));
            }
        }
    }
    out.push((
        format!("{folder}{BUNDLE_START_STATE}"),
        segment.state.clone(),
    ));
    if segment.complete {
        out.push((
            format!("{folder}{BUNDLE_START_INPUT}"),
            segment.input_jsonl().into_bytes(),
        ));
        out.push((
            format!("{folder}{BUNDLE_START_MOUSE}"),
            segment.mouse_jsonl().into_bytes(),
        ));
    }
    out
}

/// A start as `manifest.json` describes it.
fn start_json(segment: &Segment) -> String {
    let kind = match segment.origin {
        Origin::Save(_) => "save",
        Origin::Test(_) => "test_start",
        Origin::NewGame { .. } => "new_game",
        Origin::Moment(_) => "moment",
    };
    // The key's save is in no slot of the player's: the file the game reads with it, too.
    let system = match &segment.origin {
        Origin::Test(files) => {
            let name = files
                .iter()
                .map(|(name, _)| save_file_base_name(name))
                .find(|name| name.eq_ignore_ascii_case("System.sav"))
                .map_or_else(|| "null".to_owned(), json_string);
            format!(", \"system\": {name}")
        }
        _ => String::new(),
    };
    let save = segment
        .save_name()
        .map_or_else(|| "null".to_owned(), json_string);
    format!(
        "{{\"kind\": \"{kind}\", \"save\": {save}, \"tick\": {}, \"ticks\": {}, \"complete\": {}{system}}}",
        segment.tick, segment.ticks, segment.complete
    )
}

/// `text` as a JSON string.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `value` as JSON: the number, or `null`.
fn json_option(value: Option<u64>) -> String {
    value.map_or_else(|| "null".to_owned(), |n| n.to_string())
}

/// The seconds since 1970 now; the browser has no clock to read without a script.
#[cfg(not(target_arch = "wasm32"))]
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(target_arch = "wasm32")]
fn unix_now() -> u64 {
    0
}

impl EngineHost {
    /// Starts or stops Developer Mode's recording: the input ring and the rolling pre-states.
    /// Turning it off forgets what was recorded; turning it on again while on keeps it.
    pub fn set_developer_recording_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.developer_recording = None;
        } else if self.developer_recording.is_none() {
            let mut recording = Box::<DeveloperRecording>::default();
            // Switched on before the first tick, this is a new game; later, the start is not
            // known until the next load or return to the title.
            if self.tick_count == 0 {
                recording
                    .start
                    .begin_next_tick(Origin::NewGame { from_title: false });
            }
            self.developer_recording = Some(recording);
        }
        self.sync_load_copy();
    }

    /// Whether Developer Mode's recording is on.
    #[cfg(test)]
    pub(crate) fn developer_recording_enabled(&self) -> bool {
        self.developer_recording.is_some()
    }

    /// Forgets the recorded input and pre-states of the last seconds (the game went back to its
    /// title or was put back by a savestate); the recording stays on.
    pub(super) fn reset_developer_recording(&mut self) {
        if let Some(recording) = &mut self.developer_recording {
            recording.clear();
        }
    }

    /// Asks command 220 for a copy of what it loads, only while Developer Mode records.
    pub(super) fn sync_load_copy(&mut self) {
        let copy = &mut self.events.world.load_copy;
        copy.wanted = self.developer_recording.is_some();
        copy.files = None;
    }

    /// The game loaded a save: it starts again with the next tick.
    pub(super) fn record_loaded_game(&mut self) {
        let files = self.events.world.load_copy.files.take();
        if let (Some(recording), Some(files)) = (&mut self.developer_recording, files) {
            recording.start.begin_next_tick(Origin::Save(files));
        }
    }

    /// The load just seen was the developer's "Start a test here".
    pub(super) fn mark_test_start(&mut self) {
        if let Some(recording) = &mut self.developer_recording {
            recording.start.mark_pending_test();
        }
    }

    /// The game went back to its title: a new game, unless a load follows.
    pub(super) fn record_title_start(&mut self) {
        if let Some(recording) = &mut self.developer_recording {
            recording
                .start
                .begin_next_tick(Origin::NewGame { from_title: true });
        }
    }

    /// The player went back to a saved moment: the game starts again from it with the next tick.
    pub(super) fn record_moment_start(&mut self) {
        let files = self.events.world.saves.system_files();
        if let Some(recording) = &mut self.developer_recording {
            recording.start.begin_next_tick(Origin::Moment(files));
        }
    }

    /// Records something done to the game from outside its keys.
    pub(super) fn record_action(&mut self, action: StartAction) {
        if let Some(recording) = &mut self.developer_recording {
            recording.start.record_action(action);
        }
    }

    /// Does `action` again, as a replay of `start_input.jsonl` does.
    pub fn apply_start_action(&mut self, action: &StartAction) {
        match action {
            StartAction::SoftReset => self.soft_reset(),
            StartAction::Title => self.return_to_title(),
            // Command 1000 restarts the replay by itself.
            StartAction::Restart => {}
            StartAction::Text(key) => self.text_entry_key(key.clone()),
            StartAction::Choice(row) => {
                self.events.set_choice_cursor(*row);
            }
        }
    }

    /// The input the game sees on the tick about to run, for the long recording.
    pub(super) fn record_start_input(&mut self, input: &InputSnapshot) {
        if let Some(recording) = &mut self.developer_recording {
            recording.start.record_input(input);
        }
    }

    /// Forgets the starts too: a restored savestate puts the game where no start leads.
    pub(super) fn forget_recorded_starts(&mut self) {
        if let Some(recording) = &mut self.developer_recording {
            recording.start.forget();
        }
    }

    /// Records the tick about to run: a pre-state when one is due, then the input.
    pub(super) fn record_developer_tick(&mut self) {
        let tick = self.tick_count;
        let Some(recording) = &self.developer_recording else {
            return;
        };
        let due = recording.pre_state_due(tick);
        let starting = recording.start.is_pending();
        let raw = (due || starting).then(|| self.capture_state_raw());
        let input = self.input;
        if let Some(recording) = &mut self.developer_recording {
            if let Some(raw) = raw.as_ref().filter(|_| starting) {
                recording.start.begin(deflate_state(raw), tick);
            }
            if let Some(raw) = raw.filter(|_| due) {
                recording.older = recording.latest.take();
                recording.latest = Some((tick, raw));
            }
            recording.inputs.record(tick, &input);
        }
    }

    /// The tick of the pre-state a bug bundle would start its replay from.
    #[cfg(test)]
    pub(crate) fn pre_state_tick(&self) -> Option<u64> {
        self.developer_recording
            .as_ref()
            .and_then(|recording| recording.pre_state())
            .map(|(tick, _)| tick)
    }

    /// The recorded keys as `input.jsonl` ([`InputRing::recent_input_jsonl`]); empty while
    /// Developer Mode does not record.
    pub(crate) fn recent_input_jsonl(&self, since_tick: Option<u64>) -> String {
        self.developer_recording
            .as_ref()
            .map(|recording| recording.inputs.recent_input_jsonl(since_tick))
            .unwrap_or_default()
    }

    /// The recorded pointer as `mouse.jsonl` ([`InputRing::recent_mouse_jsonl`]); empty while
    /// Developer Mode does not record.
    pub(crate) fn recent_mouse_jsonl(&self, since_tick: Option<u64>) -> String {
        self.developer_recording
            .as_ref()
            .map(|recording| recording.inputs.recent_mouse_jsonl(since_tick))
            .unwrap_or_default()
    }

    /// The long recording's limit, for the tests.
    #[cfg(test)]
    fn limit_start_recording(&mut self, ticks: u64, bytes: usize) {
        if let Some(recording) = &mut self.developer_recording {
            recording.start.limits = start::Limits { ticks, bytes };
        }
    }

    /// A bug bundle of the game now (`.ewbug.zip`: `manifest.json`, `state.ewstate`,
    /// `pre_state.ewstate`, `screenshot.png`, `report.txt`, `recent_input.jsonl` and
    /// `recent_mouse.jsonl`; see [`BUG_BUNDLE_SCHEMA_VERSION`]): `report_text` is the
    /// diagnostic report, `screenshot_png` the game's frame as a PNG file, `engine_version` the
    /// front end's version.
    ///
    /// # Errors
    ///
    /// The archive cannot be written (a file too large for ZIP without ZIP64).
    pub fn build_bug_bundle(
        &self,
        report_text: &str,
        screenshot_png: &[u8],
        engine_version: &str,
    ) -> io::Result<Vec<u8>> {
        self.build_bug_bundle_at(report_text, screenshot_png, engine_version, unix_now())
    }

    /// [`Self::build_bug_bundle`] stamped `unix_seconds` (seconds since 1970, UTC).
    ///
    /// # Errors
    ///
    /// As [`Self::build_bug_bundle`].
    pub fn build_bug_bundle_at(
        &self,
        report_text: &str,
        screenshot_png: &[u8],
        engine_version: &str,
        unix_seconds: u64,
    ) -> io::Result<Vec<u8>> {
        let recording = self.developer_recording.as_deref();
        let pre_state = recording.and_then(DeveloperRecording::pre_state);
        let first_input = recording.and_then(|recording| recording.inputs.first_tick());
        let base = pre_state.map(|(tick, _)| tick).or(first_input);
        let manifest = self.bundle_manifest(&ManifestFacts {
            engine_version,
            unix_seconds,
            pre_state_tick: pre_state.map(|(tick, _)| tick),
            input_tick_base: base,
            input_complete: base
                .zip(first_input)
                .is_some_and(|(base, first)| first <= base),
        });
        let mut files: Vec<(&str, Vec<u8>)> = vec![
            (BUNDLE_MANIFEST, manifest.into_bytes()),
            (BUNDLE_STATE, self.capture_state_bytes()),
        ];
        if let Some((_, raw)) = pre_state {
            files.push((BUNDLE_PRE_STATE, deflate_state(raw)));
        }
        files.push((BUNDLE_SCREENSHOT, screenshot_png.to_vec()));
        files.push((BUNDLE_REPORT, report_text.as_bytes().to_vec()));
        files.push((BUNDLE_INPUT, self.recent_input_jsonl(base).into_bytes()));
        files.push((BUNDLE_MOUSE, self.recent_mouse_jsonl(base).into_bytes()));
        let mut files: Vec<(String, Vec<u8>)> = files
            .into_iter()
            .map(|(name, bytes)| (name.to_owned(), bytes))
            .collect();
        if let Some(recording) = recording {
            if let Some(current) = &recording.start.current {
                files.extend(start_entries(current, BUNDLE_START_FOLDER, ""));
            }
            if let Some(previous) = &recording.start.previous {
                let folder = BUNDLE_PREVIOUS_START_FOLDER;
                files.extend(start_entries(previous, folder, folder));
            }
        }
        let stamp = i64::try_from(unix_seconds).unwrap_or(i64::MAX);
        let mut zip = crate::zip_writer::ZipWriter::new(Vec::new());
        for (name, bytes) in &files {
            zip.add_file(name, stamp, &mut bytes.as_slice())?;
        }
        zip.finish()
    }

    /// `manifest.json`'s text.
    fn bundle_manifest(&self, facts: &ManifestFacts<'_>) -> String {
        let info = &self.start.system_info;
        let (width, height) = self.resolution();
        let replay_ticks = facts
            .input_tick_base
            .map(|base| self.tick_count.saturating_sub(base));
        let switches = format!(
            "{{\"touch_navigation\": {}, \"probe_taps\": {}, \"tap_to_walk\": {}, \
             \"tap_interact\": {}, \"tap_assist\": {}, \"two_finger_cancel\": {}, \"no_clip\": {}}}",
            self.touch_navigation,
            self.probe_taps,
            self.tap_to_walk,
            self.tap_interact,
            self.tap_assist,
            self.two_finger_cancel,
            self.events.world.no_clip
        );
        let start = self.developer_recording.as_deref().map(|r| &r.start);
        let latest = start
            .and_then(|start| start.current.as_ref())
            .map_or_else(|| "{\"kind\": \"unknown\"}".to_owned(), start_json);
        let earlier = start
            .and_then(|start| start.previous.as_ref())
            .map_or_else(|| "null".to_owned(), start_json);
        let fields = [
            ("schema_version", BUG_BUNDLE_SCHEMA_VERSION.to_string()),
            ("engine_version", json_string(facts.engine_version)),
            (
                "timestamp_utc",
                json_string(&utc_timestamp(facts.unix_seconds)),
            ),
            ("game_title", json_string(&self.start.title)),
            ("adjusted_version", info.adjusted_version.to_string()),
            ("footer_byte", info.footer_byte.to_string()),
            ("screen_size", format!("[{width}, {height}]")),
            ("tick", self.tick_count.to_string()),
            ("pre_state_tick", json_option(facts.pre_state_tick)),
            ("map_id", self.events.map_id.to_string()),
            (
                "hero_tile",
                format!("[{}, {}]", self.player.tile_x, self.player.tile_y),
            ),
            ("input_tick_base", json_option(facts.input_tick_base)),
            ("input_ticks", json_string("relative to input_tick_base")),
            ("input_complete", facts.input_complete.to_string()),
            ("replay_ticks", json_option(replay_ticks)),
            ("host_switches", switches),
            ("start", latest),
            ("previous_start", earlier),
            (
                "system_language",
                json_string(self.events.world.variables.system_language.name()),
            ),
        ];
        let body: Vec<String> = fields
            .iter()
            .map(|(key, value)| format!("  \"{key}\": {value}"))
            .collect();
        format!("{{\n{}\n}}\n", body.join(",\n"))
    }
}

/// What `manifest.json` says that the host does not know by itself.
struct ManifestFacts<'a> {
    engine_version: &'a str,
    unix_seconds: u64,
    pre_state_tick: Option<u64>,
    input_tick_base: Option<u64>,
    input_complete: bool,
}

#[cfg(test)]
mod tests;
