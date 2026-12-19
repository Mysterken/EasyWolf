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

use std::fmt::Write as _;
use std::io;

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

/// What Developer Mode records: the input ring and the two newest pre-states (uncompressed
/// `EWSTATE` states, deflated only when a bundle takes one).
#[derive(Debug, Default)]
pub(super) struct DeveloperRecording {
    inputs: InputRing,
    older: Option<(u64, Vec<u8>)>,
    latest: Option<(u64, Vec<u8>)>,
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
        if enabled {
            self.developer_recording.get_or_insert_with(Box::default);
        } else {
            self.developer_recording = None;
        }
    }

    /// Whether Developer Mode's recording is on.
    pub fn developer_recording_enabled(&self) -> bool {
        self.developer_recording.is_some()
    }

    /// Forgets the recorded input and pre-states (the game went back to its title or was put
    /// back by a savestate); the recording stays on.
    pub(super) fn reset_developer_recording(&mut self) {
        if let Some(recording) = &mut self.developer_recording {
            recording.clear();
        }
    }

    /// Records the tick about to run: a pre-state when one is due, then the input.
    pub(super) fn record_developer_tick(&mut self) {
        let tick = self.tick_count;
        let Some(recording) = &self.developer_recording else {
            return;
        };
        let raw = recording
            .pre_state_due(tick)
            .then(|| self.capture_state_raw());
        let input = self.input;
        if let Some(recording) = &mut self.developer_recording {
            if let Some(raw) = raw {
                recording.older = recording.latest.take();
                recording.latest = Some((tick, raw));
            }
            recording.inputs.record(tick, &input);
        }
    }

    /// The tick of the pre-state a bug bundle would start its replay from.
    pub fn pre_state_tick(&self) -> Option<u64> {
        self.developer_recording
            .as_ref()
            .and_then(|recording| recording.pre_state())
            .map(|(tick, _)| tick)
    }

    /// The recorded keys as `input.jsonl` ([`InputRing::recent_input_jsonl`]); empty while
    /// Developer Mode does not record.
    pub fn recent_input_jsonl(&self, since_tick: Option<u64>) -> String {
        self.developer_recording
            .as_ref()
            .map(|recording| recording.inputs.recent_input_jsonl(since_tick))
            .unwrap_or_default()
    }

    /// The recorded pointer as `mouse.jsonl` ([`InputRing::recent_mouse_jsonl`]); empty while
    /// Developer Mode does not record.
    pub fn recent_mouse_jsonl(&self, since_tick: Option<u64>) -> String {
        self.developer_recording
            .as_ref()
            .map(|recording| recording.inputs.recent_mouse_jsonl(since_tick))
            .unwrap_or_default()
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
