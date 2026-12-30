//! Scripts built from a save golden: the plan of actions after a load, and the seed save.

use crate::DEFAULT_TAP_HOLD_MS;
use crate::options::Options;
use crate::results::json_escape;
use crate::script::{CheckpointSpec, Op, Script, Step, parse_script};
use crate::targets::{OPT_IN_TARGETS, TARGETS, find_script, target_folder};
use std::path::{Path, PathBuf};
use wolf_core::{MemorySaves, SaveFiles};
use wolf_tools::golden_support::{SceneClass, read_burst_info};

/// The folder of a game's catalog under its reference-games folder.
pub(crate) const SAVE_GOLDENS_DIR: &str = "save_goldens";

/// Where the renders of a catalog checkpoint go, one folder per checkpoint, under the game's folder.
pub(crate) const SAVE_GOLDEN_RENDERS: &str = "renders_save";

/// The wait before the title when the game's scripts have none to copy.
pub(crate) const SAVE_GOLDEN_BOOT_MS: u32 = 1200;

/// The wait for the slot list after Continue.
pub(crate) const SAVE_GOLDEN_SLOTS_MS: u32 = 800;

/// The wait after choosing Data 1 until the loaded map has settled (the load fade, then the map at rest);
/// the burst scoring absorbs the rest through `--tick-slack`.
pub(crate) const SAVE_GOLDEN_SETTLE_MS: u32 = 1800;

/// The native capture does not sleep through the load (`--emit-plan`): it waits in the frames. These are the
/// timeouts that only end a hang: the title (the UTF-8 3.x game's opening takes about 9 s), the slot list opening
/// (about 2.5 s) and the map load's fade out and in.
pub(crate) const SAVE_GOLDEN_TITLE_SETTLE_TIMEOUT_MS: u32 = 30_000;

pub(crate) const SAVE_GOLDEN_SLOTS_SETTLE_TIMEOUT_MS: u32 = 10_000;

pub(crate) const SAVE_GOLDEN_TRANSITION_TIMEOUT_MS: u32 = 15_000;

/// The length of the native burst a checkpoint cuts out of the frames before its request.
pub(crate) const SAVE_GOLDEN_BURST_MS: u32 = 350;

/// One checkpoint of a game's save-state catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveGolden {
    /// The checkpoint's folder name, which also names its checkpoint and its target.
    pub(crate) name: String,
    /// The game's reference-games folder.
    pub(crate) folder: String,
    /// `<folder>/save_goldens/<name>`: the saves and the native burst.
    pub(crate) dir: PathBuf,
}

/// A target name that is one path component: no separators, drives, `.` or `..`.
pub(crate) fn plain_name(name: &str) -> bool {
    !(name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', ':']))
}

/// The reference-games folder an alias, or a folder name, stands for: a reference game, a script of one,
/// else a folder of `targets` itself.
pub(crate) fn game_folder(targets: &Path, name: &str) -> Option<String> {
    target_folder(name)
        .map(str::to_owned)
        .or_else(|| (plain_name(name) && targets.join(name).is_dir()).then(|| name.to_owned()))
}

/// The reference game's alias whose reference-games folder is `folder`.
pub(crate) fn game_alias(folder: &str) -> Option<&'static str> {
    TARGETS
        .iter()
        .chain(&OPT_IN_TARGETS)
        .find(|(_, name)| *name == folder)
        .map(|(alias, _)| *alias)
}

/// Every checkpoint folder of `folder`'s catalog under `targets`, by name; none when it has no catalog.
pub(crate) fn catalog_of(targets: &Path, folder: &str) -> Vec<SaveGolden> {
    let dir = targets.join(folder).join(SAVE_GOLDENS_DIR);
    let mut found: Vec<SaveGolden> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| plain_name(name))
        .map(|name| SaveGolden {
            dir: dir.join(&name),
            folder: folder.to_owned(),
            name,
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The catalog checkpoint a `--target` names: `<checkpoint>` found in any game's catalog, or
/// `<game>/<checkpoint>`. `Ok(None)` when no catalog holds it, an error when two games do.
pub(crate) fn find_save_golden(targets: &Path, alias: &str) -> Step<Option<SaveGolden>> {
    let found: Vec<SaveGolden> = match alias.split_once('/') {
        Some((game, name)) => {
            if !plain_name(name) {
                return Err(format!("{alias:?} is not <game>/<checkpoint>"));
            }
            game_folder(targets, game)
                .into_iter()
                .flat_map(|folder| catalog_of(targets, &folder))
                .filter(|save| save.name == name)
                .collect()
        }
        None if plain_name(alias) => std::fs::read_dir(targets)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .flat_map(|entry| catalog_of(targets, &entry.file_name().to_string_lossy()))
            .filter(|save| save.name == alias)
            .collect(),
        None => Vec::new(),
    };
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        several => Err(format!(
            "checkpoint {alias:?} is in several catalogs ({}); name it <game>/<checkpoint>",
            several
                .iter()
                .map(|save| save.folder.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Replaces each `--save-goldens GAME` by the catalog's checkpoints (`<game folder>/<checkpoint>`, sorted)
/// at the end of the option list of targets. A game without checkpoints is returned as a skip note, not an error:
/// the recipe passes on a checkout without the games.
pub(crate) fn expand_save_goldens(
    targets: &Path,
    options: &mut Options,
) -> Step<Vec<(String, String)>> {
    let mut skipped = Vec::new();
    for game in std::mem::take(&mut options.save_goldens) {
        let folder = game_folder(targets, &game).ok_or_else(|| {
            format!(
                "--save-goldens {game:?}: not a reference game or a folder of {}",
                targets.display()
            )
        })?;
        let catalog = catalog_of(targets, &folder);
        if catalog.is_empty() {
            skipped.push((
                format!("--save-goldens {game}"),
                format!(
                    "no checkpoints in {}",
                    targets.join(&folder).join(SAVE_GOLDENS_DIR).display()
                ),
            ));
        }
        for save in catalog {
            let alias = format!("{}/{}", save.folder, save.name);
            if !options.targets.contains(&alias) {
                options.targets.push(alias);
            }
        }
    }
    Ok(skipped)
}

/// Whether `dir` holds a native frame (`NAME.png`) or burst (`NAME/burst.json`) for checkpoint `name`.
pub(crate) fn has_golden(dir: &Path, name: &str) -> bool {
    dir.join(format!("{name}.png")).is_file() || read_burst_info(dir, name).is_some()
}

/// What a checkpoint does after the load settles, named by its folder's suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveAction {
    /// `_static`, or no suffix: the idle map.
    Static,
    /// `_talk<N>`: the action key `N` times, into a message window.
    Talk(u32),
    /// `_step<N>`: `N` steps the way the hero faces in the save.
    Step(u32),
    /// `_menu`: the menu key once.
    Menu,
}

/// The replay has no frames to wait on, so it sleeps: how long a step tap is held (8 ticks at 45 UPS) and the
/// wait after it for the hero to arrive and the scene to rest. The native plan counts the update counter and waits
/// in the frames instead ([`action_plan`]); the hold is only its fallback for a build with no counter to read.
pub(crate) const SAVE_GOLDEN_STEP_HOLD_MS: u32 = 180;

pub(crate) const SAVE_GOLDEN_STEP_WAIT_MS: u32 = 1800;

/// The replay's wait after each action key of a talk checkpoint, for the typewriter text to finish.
pub(crate) const SAVE_GOLDEN_TALK_WAIT_MS: u32 = 1200;

/// The replay's wait after the menu key, for the menu to slide in.
pub(crate) const SAVE_GOLDEN_MENU_WAIT_MS: u32 = 1500;

/// Logic updates of one tile at the standard speed (4); the native plan holds a step key for this many.
pub(crate) const SAVE_GOLDEN_STEP_TICKS: u32 = 8;

/// The timeout that only ends a hang of the native plan's wait after an action key.
pub(crate) const SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS: u32 = 5000;

impl SaveAction {
    /// The action a checkpoint `name` ends in: `_static`, `_talk[N]`, `_step[N]` or `_menu`, `N >= 1`
    /// (1 when omitted). Any other name is a static checkpoint.
    pub(crate) fn of(name: &str) -> Self {
        let Some((_, suffix)) = name.rsplit_once('_') else {
            return Self::Static;
        };
        let counted = |word: &str| {
            let digits = suffix.strip_prefix(word)?;
            if digits.is_empty() {
                return Some(1);
            }
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u32>().ok().map(|n| n.max(1))
        };
        if suffix == "menu" {
            Self::Menu
        } else if let Some(n) = counted("talk") {
            Self::Talk(n)
        } else if let Some(n) = counted("step") {
            Self::Step(n)
        } else {
            Self::Static
        }
    }

    /// What the checkpoint's scene shows.
    pub(crate) fn class(self) -> SceneClass {
        match self {
            Self::Static | Self::Step(_) => SceneClass::Static,
            Self::Talk(_) | Self::Menu => SceneClass::Text,
        }
    }
}

/// The arrow key that walks the way a hero faces (numpad direction: 2 down, 4 left, 6 right, 8 up).
pub(crate) fn facing_key(direction: i16) -> Step<&'static str> {
    match direction {
        2 => Ok("down"),
        4 => Ok("left"),
        6 => Ok("right"),
        8 => Ok("up"),
        other => Err(format!("the hero faces {other}, not 2, 4, 6 or 8")),
    }
}

/// The key that walks the way the hero of `save`'s Data 1 faces.
pub(crate) fn saved_facing_key(save: &SaveGolden) -> Step<&'static str> {
    let path = save.dir.join("SaveData01.sav");
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let stream = wolf_core::save::NativeSave::parse(&bytes)
        .map_err(|why| format!("{}: {why:?}", path.display()))?
        .native_stream()
        .map_err(|why| format!("{}: {why:?}", path.display()))?;
    facing_key(stream.hero_block.hero.direction).map_err(|why| format!("{}: {why}", path.display()))
}

/// The script a catalog checkpoint takes its timing from: the game's `<alias>_load.toml`, else its `<alias>.toml`,
/// else the defaults.
pub(crate) fn save_golden_base(save: &SaveGolden, scripts: &[PathBuf]) -> Step<Script> {
    game_alias(&save.folder)
        .into_iter()
        .flat_map(|alias| [format!("{alias}_load"), alias.to_owned()])
        .map(|name| find_script(scripts, &name))
        .find_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some(parse_script(&text).map_err(|why| format!("{}: {why}", path.display())))
        })
        .unwrap_or_else(|| parse_script(""))
}

/// The tap hold of a game's own scripts: that of the first tap of `base`.
pub(crate) fn save_golden_hold(base: &Script) -> u32 {
    base.steps
        .iter()
        .find_map(|op| match op {
            Op::Tap(_, hold) => Some(*hold),
            _ => None,
        })
        .unwrap_or(DEFAULT_TAP_HOLD_MS)
}

/// What a checkpoint does once the load has settled, for its `action`: the keys and the waits after each.
/// The replay ([`save_golden_script`]) sleeps through the waits; the native plan ([`save_golden_plan`]) presses
/// the same keys in the same order but waits in the frames ([`action_plan`]).
pub(crate) fn save_action_ops(save: &SaveGolden, action: SaveAction, hold: u32) -> Step<Vec<Op>> {
    let tap = |key: &str, hold: u32| Op::Tap(key.to_owned(), hold);
    let mut ops = Vec::new();
    match action {
        SaveAction::Static => {}
        SaveAction::Talk(n) => {
            for _ in 0..n {
                ops.extend([tap("z", hold), Op::Wait(SAVE_GOLDEN_TALK_WAIT_MS)]);
            }
        }
        SaveAction::Step(n) => {
            let key = saved_facing_key(save)?;
            for _ in 0..n {
                ops.extend([
                    tap(key, SAVE_GOLDEN_STEP_HOLD_MS),
                    Op::Wait(SAVE_GOLDEN_STEP_WAIT_MS),
                ]);
            }
        }
        SaveAction::Menu => {
            ops.extend([tap("x", hold), Op::Wait(SAVE_GOLDEN_MENU_WAIT_MS)]);
        }
    }
    Ok(ops)
}

/// The script that loads a catalog checkpoint: title, Continue, Data 1, the settle wait, the keys its
/// suffix asks for ([`SaveAction`]), one checkpoint.
/// The timing keys (`native_ups`, grab times, key release latency), the first wait and the tap hold are
/// the game's own: those of its `<alias>_load.toml`, else of its `<alias>.toml`, else the defaults.
pub(crate) fn save_golden_script(save: &SaveGolden, scripts: &[PathBuf]) -> Step<Script> {
    let base = save_golden_base(save, scripts)?;
    let boot = base.steps.iter().find_map(|op| match op {
        Op::Wait(ms) => Some(*ms),
        _ => None,
    });
    let hold = save_golden_hold(&base);
    let action = SaveAction::of(&save.name);
    let mut steps = vec![
        Op::Wait(boot.unwrap_or(SAVE_GOLDEN_BOOT_MS)),
        // The title's cursor starts on Continue: `System.sav` records a last save.
        Op::Tap("z".to_owned(), hold),
        Op::Wait(SAVE_GOLDEN_SLOTS_MS),
        // Data 1 is under the slot list's cursor.
        Op::Tap("z".to_owned(), hold),
        Op::Wait(SAVE_GOLDEN_SETTLE_MS),
    ];
    steps.extend(save_action_ops(save, action, hold)?);
    steps.push(Op::Checkpoint(CheckpointSpec {
        name: save.name.clone(),
        class: action.class(),
        masks: Vec::new(),
        settle_ms: None,
    }));
    Ok(Script {
        steps,
        seed_save: None,
        goldens_dir: None,
        captured_with: None,
        ..base
    })
}

/// One step of the plan the native capture plays against Game.exe (`--emit-plan`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlanStep {
    /// Waits until the scene is drawn and still: the title, the slot list. With `cycle` a scene that only pulses
    /// through states it has shown (the slot list's selection highlight, which pulses for as long as it is up)
    /// is at rest too; a title that cycled could be an opening cutscene's loop, so it is not asked for there.
    WaitSettle { timeout_ms: u32, cycle: bool },
    /// Waits for a map load: the fade out, the dark while it runs, the fade in, the rest.
    WaitTransition { timeout_ms: u32 },
    /// Holds a key down for `ticks` logic updates (the update counter's advance), then releases it: one tile of
    /// walking is 8 of them at the standard speed, whatever the host's frame rate. `fallback_ms` is the wall-clock
    /// hold of a build whose counter is not known.
    HoldTicks {
        key: String,
        ticks: u32,
        fallback_ms: u32,
    },
    Tap {
        key: String,
        hold_ms: u32,
        /// The tap is repeated until a frame changes.
        expect_change: bool,
    },
    Checkpoint {
        name: String,
        class: SceneClass,
        burst_ms: u32,
    },
}

impl PlanStep {
    pub(crate) fn json(&self) -> String {
        match self {
            Self::WaitSettle { timeout_ms, cycle } => {
                let cycle = if *cycle { ",\"cycle\":true" } else { "" };
                format!("{{\"op\":\"wait_settle\",\"timeout_ms\":{timeout_ms}{cycle}}}")
            }
            Self::WaitTransition { timeout_ms } => format!(
                "{{\"op\":\"wait_transition\",\"phase\":\"dip_and_rise\",\"timeout_ms\":{timeout_ms}}}"
            ),
            Self::HoldTicks {
                key,
                ticks,
                fallback_ms,
            } => format!(
                "{{\"op\":\"hold_ticks\",\"key\":\"{}\",\"ticks\":{ticks},\"hold_ms\":{fallback_ms}}}",
                json_escape(key)
            ),
            Self::Tap {
                key,
                hold_ms,
                expect_change,
            } => {
                let key = json_escape(key);
                let expect = if *expect_change {
                    ",\"expect_change\":true"
                } else {
                    ""
                };
                format!("{{\"op\":\"tap\",\"key\":\"{key}\",\"hold_ms\":{hold_ms}{expect}}}")
            }
            Self::Checkpoint {
                name,
                class,
                burst_ms,
            } => format!(
                "{{\"op\":\"checkpoint\",\"name\":\"{}\",\"class\":\"{}\",\"burst_ms\":{burst_ms}}}",
                json_escape(name),
                class.label()
            ),
        }
    }
}

/// What the native capture does after the load, for `action`: the keys of [`save_action_ops`], but each awaited in
/// the frames, not slept. A message window and a menu are at rest when the prompt arrow and the cursor pulse
/// through states they have shown (`cycle`), and so is a map with light auras (the UTF-8 3.x game's): a step is held for the
/// ticks of its tile and then awaited at rest the same way.
/// `facing` is asked for only by a step: the key that walks the way the hero of the save faces.
pub(crate) fn action_plan(
    action: SaveAction,
    hold: u32,
    facing: impl FnOnce() -> Step<&'static str>,
) -> Step<Vec<PlanStep>> {
    let tap = |key: &str| PlanStep::Tap {
        key: key.to_owned(),
        hold_ms: hold,
        expect_change: false,
    };
    let rest = |cycle| PlanStep::WaitSettle {
        timeout_ms: SAVE_GOLDEN_ACTION_SETTLE_TIMEOUT_MS,
        cycle,
    };
    let mut steps = Vec::new();
    match action {
        SaveAction::Static => {}
        SaveAction::Talk(n) => {
            for _ in 0..n {
                steps.extend([tap("z"), rest(true)]);
            }
        }
        SaveAction::Step(n) => {
            let key = facing()?;
            for _ in 0..n {
                steps.extend([
                    PlanStep::HoldTicks {
                        key: key.to_owned(),
                        ticks: SAVE_GOLDEN_STEP_TICKS,
                        fallback_ms: SAVE_GOLDEN_STEP_HOLD_MS,
                    },
                    rest(true),
                ]);
            }
        }
        SaveAction::Menu => steps.extend([tap("x"), rest(true)]),
    }
    Ok(steps)
}

/// The plan the native capture plays for a catalog checkpoint. The load is awaited in the frames, not slept:
/// the title, the slot list and the map load each have their own wait; the keys, their hold and the action of the
/// checkpoint's name are those of [`save_golden_script`], the replay of the same checkpoint.
pub(crate) fn save_golden_plan(save: &SaveGolden, scripts: &[PathBuf]) -> Step<Vec<PlanStep>> {
    let base = save_golden_base(save, scripts)?;
    let hold = save_golden_hold(&base);
    let action = SaveAction::of(&save.name);
    let tap = |key: &str, expect_change: bool, hold_ms: u32| PlanStep::Tap {
        key: key.to_owned(),
        hold_ms,
        expect_change,
    };
    let mut steps = vec![
        PlanStep::WaitSettle {
            timeout_ms: SAVE_GOLDEN_TITLE_SETTLE_TIMEOUT_MS,
            cycle: false,
        },
        // Neither load tap is a sure thing at the first press: each is repeated until a frame changes.
        tap("z", true, hold),
        PlanStep::WaitSettle {
            timeout_ms: SAVE_GOLDEN_SLOTS_SETTLE_TIMEOUT_MS,
            cycle: true,
        },
        tap("z", true, hold),
        PlanStep::WaitTransition {
            timeout_ms: SAVE_GOLDEN_TRANSITION_TIMEOUT_MS,
        },
    ];
    steps.extend(action_plan(action, hold, || saved_facing_key(save))?);
    steps.push(PlanStep::Checkpoint {
        name: save.name.clone(),
        class: action.class(),
        burst_ms: SAVE_GOLDEN_BURST_MS,
    });
    Ok(steps)
}

/// The plan of `save` as one line of JSON: `{"target", "checkpoint", "steps"}`, the file the native capture
/// reads (`--rust-plan`). `target` is the game's alias (`sample`, `v300_utf8`), else its folder.
pub(crate) fn save_golden_plan_json(save: &SaveGolden, scripts: &[PathBuf]) -> Step<String> {
    let steps: Vec<String> = save_golden_plan(save, scripts)?
        .iter()
        .map(PlanStep::json)
        .collect();
    Ok(format!(
        "{{\"target\":\"{}\",\"checkpoint\":\"{}\",\"steps\":[{}]}}",
        json_escape(game_alias(&save.folder).unwrap_or(&save.folder)),
        json_escape(&save.name),
        steps.join(",")
    ))
}

/// The saved game a script starts from (`seed_save`): the files Game.exe is given in its `Save/`.
#[derive(Debug, Clone)]
pub(crate) struct SeedSave {
    /// `<target>/<seed_save>/Save`, where the oracle reads the same files from.
    pub(crate) dir: PathBuf,
    /// Every `*.sav` of it, by file name.
    pub(crate) files: Vec<(String, Vec<u8>)>,
}

impl SeedSave {
    /// The seed of `script` under the target folder `root`; `None` for a script without the key.
    pub(crate) fn load(root: &Path, script: &Script) -> Step<Option<Self>> {
        let Some(folder) = &script.seed_save else {
            return Ok(None);
        };
        let dir = root.join(folder).join("Save");
        let entries = std::fs::read_dir(&dir)
            .map_err(|error| format!("seed_save: {}: {error}", dir.display()))?;
        let mut files = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".sav") && entry.path().is_file() {
                let bytes = std::fs::read(entry.path())
                    .map_err(|error| format!("seed_save: {name}: {error}"))?;
                files.push((name, bytes));
            }
        }
        files.sort();
        let seed = Self { dir, files };
        // A game may keep its system data under another name or none; `System.sav` alone holds no save.
        if seed.files.is_empty()
            || (seed.bytes("System.sav").is_some()
                && !seed
                    .files
                    .iter()
                    .any(|(name, _)| name.starts_with("SaveData")))
        {
            return Err(format!(
                "seed_save: {} needs a *.sav file, and a SaveData*.sav beside System.sav",
                seed.dir.display()
            ));
        }
        Ok(Some(seed))
    }

    /// The seed of a catalog checkpoint: its `SaveData01.sav` (Data 1, the slot the load path chooses) and `System.sav`.
    pub(crate) fn from_checkpoint(save: &SaveGolden) -> Step<Self> {
        let files = ["SaveData01.sav", "System.sav"]
            .into_iter()
            .map(|name| {
                let path = save.dir.join(name);
                std::fs::read(&path)
                    .map(|bytes| (name.to_owned(), bytes))
                    .map_err(|error| format!("{}: {error}", path.display()))
            })
            .collect::<Step<Vec<_>>>()?;
        Ok(Self {
            dir: save.dir.clone(),
            files,
        })
    }

    /// The bytes of the seed's `file`.
    pub(crate) fn bytes(&self, file: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|(name, _)| name == file)
            .map(|(_, bytes)| bytes.as_slice())
    }
}

/// The replay's in-memory saves: empty, or holding the seed's files as `Save/<name>` before the first tick.
pub(crate) fn seeded_saves(seed: Option<&SeedSave>) -> MemorySaves {
    let saves = MemorySaves::new();
    for (name, bytes) in seed.map_or(&[][..], |seed| seed.files.as_slice()) {
        saves.write(&format!("Save/{name}"), bytes);
    }
    saves
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------
