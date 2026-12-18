//! Writes an engine-written seed slot: loads a native save into the engine as the slot game does
//! (command 220), applies edits to the engine's state, and saves the slot again (command 220,
//! the E2 native writer).
//!
//! ```text
//! write_seed SRC OUT [--data DIR] [--map ID,X,Y] [--hero X,Y] [--var N=V]... [--cdb TYPE,ROW,FIELD=V]... [--erase-picture ID]...
//! ```
//!
//! `SRC` is a native `SaveDataNN.sav` of a game under the reference-games folder (`--data` names the game's
//! `Data` folder when `SRC` lies elsewhere); the other `.sav` files of its folder are given to the
//! engine too. `OUT` is the file to write, named as the slot (`SaveDataNN.sav`), or a folder to
//! write it in. `--map ID,X,Y` transfers the hero to tile (X, Y) of map ID, by running command 130
//! as an event would and waiting until it is over, before the other edits (`--hero` then moves the
//! hero on that map); the slot must then come out as a rebuilt native save (`NativeRebuilt`).
//! `--hero X,Y` moves the hero to a tile of the saved map, `--var N=V` sets `V[N]`,
//! `--cdb TYPE,ROW,FIELD=V` sets a cell of the changeable database (a number, or text for a string
//! field). `--erase-picture ID` erases picture ID as an event does (command 150, erase, at once)
//! after the load, the transfer and the other edits, just before the save: the state of a save a
//! player makes once the map's own events have run (a transfer cuts an autorun event short, and a
//! picture it would have erased stays); the picture counts are printed. The fields of the written stream that differ from `SRC` are printed: the edits should be
//! the only ones. Exits 1, writing nothing, when the engine cannot write the slot as a native save
//! (it would fall back to its own snapshot format) or a load, a transfer or an edit does not apply.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::interpreter::{
    ControlInput, OPCODE_PICTURE, OPCODE_SAVE_LOAD, OPCODE_TRANSFER, TRANSFER_TARGET_HERO,
};
use wolf_core::save::NativeSave;
use wolf_core::variables::EventScope;
use wolf_core::{DbCell, DbKind, InputSnapshot, MemorySaves, SaveFiles, SaveWrite};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;
use wolf_tools::game_data;

/// The most ticks the load may take to reach the saved map.
const LOAD_LIMIT: u32 = 1200;
/// Ticks the title takes to start before the load command is given.
const BOOT_TICKS: u32 = 5;
const SAVE_MODE_SAVE: i32 = 0;
const SAVE_MODE_LOAD: i32 = 1;

struct Options {
    src: PathBuf,
    out: PathBuf,
    data: Option<PathBuf>,
    map: Option<(u32, i32, i32)>,
    hero: Option<(i32, i32)>,
    vars: Vec<(u32, i32)>,
    cdb: Vec<CdbEdit>,
    erase_pictures: Vec<i32>,
}

struct CdbEdit {
    type_index: i32,
    row: i32,
    field: i32,
    value: String,
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut paths = Vec::new();
    let (mut data, mut map, mut hero) = (None, None, None);
    let (mut vars, mut cdb, mut erase_pictures) = (Vec::new(), Vec::new(), Vec::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--data" => data = Some(PathBuf::from(value("--data")?)),
            "--map" => map = Some(parse_map(&value("--map")?)?),
            "--hero" => hero = Some(parse_pair(&value("--hero")?)?),
            "--var" => vars.push(parse_var(&value("--var")?)?),
            "--cdb" => cdb.push(parse_cdb(&value("--cdb")?)?),
            "--erase-picture" => {
                let id = value("--erase-picture")?;
                erase_pictures.push(
                    id.trim()
                        .parse()
                        .map_err(|_| format!("--erase-picture {id:?}: not a picture id"))?,
                );
            }
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            path => paths.push(PathBuf::from(path)),
        }
    }
    let [src, out] = <[PathBuf; 2]>::try_from(paths)
        .map_err(|_| "expected SRC and OUT, see the module documentation".to_owned())?;
    Ok(Options {
        src,
        out,
        data,
        map,
        hero,
        vars,
        cdb,
        erase_pictures,
    })
}

/// The map argument of command 130 for map `id`.
fn target_arg(id: u32) -> Result<i32, String> {
    i32::try_from(id).map_err(|_| format!("--map: map id {id} is too large"))
}

fn parse_map(text: &str) -> Result<(u32, i32, i32), String> {
    let (id, tile) = text
        .split_once(',')
        .ok_or_else(|| format!("{text:?}: expected ID,X,Y"))?;
    let id = id.trim().parse().map_err(|_| format!("{text:?}: bad ID"))?;
    let (x, y) = parse_pair(tile).map_err(|_| format!("{text:?}: expected ID,X,Y"))?;
    Ok((id, x, y))
}

fn parse_pair(text: &str) -> Result<(i32, i32), String> {
    let number = |s: &str| {
        s.trim()
            .parse::<i32>()
            .map_err(|_| format!("{text:?}: not a number"))
    };
    let (x, y) = text
        .split_once(',')
        .ok_or_else(|| format!("{text:?}: expected X,Y"))?;
    Ok((number(x)?, number(y)?))
}

fn parse_var(text: &str) -> Result<(u32, i32), String> {
    let (n, value) = text
        .split_once('=')
        .ok_or_else(|| format!("{text:?}: expected N=V"))?;
    let n = n.trim().parse().map_err(|_| format!("{text:?}: bad N"))?;
    let value = value
        .trim()
        .parse()
        .map_err(|_| format!("{text:?}: bad V"))?;
    Ok((n, value))
}

fn parse_cdb(text: &str) -> Result<CdbEdit, String> {
    let (address, value) = text
        .split_once('=')
        .ok_or_else(|| format!("{text:?}: expected TYPE,ROW,FIELD=V"))?;
    let index = |s: &str| {
        s.trim()
            .parse::<i32>()
            .map_err(|_| format!("{text:?}: bad index"))
    };
    let parts: Vec<_> = address.split(',').collect();
    let [type_index, row, field] = parts[..] else {
        return Err(format!("{text:?}: expected TYPE,ROW,FIELD=V"));
    };
    Ok(CdbEdit {
        type_index: index(type_index)?,
        row: index(row)?,
        field: index(field)?,
        value: value.to_owned(),
    })
}

/// The `Data` folder of the game `src` lies in: `<game>/Data` for a path below
/// `<game>/`.
fn data_folder_of(src: &Path) -> Option<PathBuf> {
    let parts: Vec<_> = src.components().collect();
    let at = parts
        .iter()
        .position(|part| part.as_os_str() == ".targets")?;
    let game: PathBuf = parts.get(..=at + 1)?.iter().collect();
    Some(game_data::data_dir(&game))
}

/// The slot of a `SaveDataNN.sav` file name.
fn slot_of(file: &str) -> Option<i32> {
    file.strip_prefix("SaveData")?
        .strip_suffix(".sav")?
        .parse()
        .ok()
}

fn run(options: &Options) -> Result<(), String> {
    let file = options
        .src
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("SRC has no file name")?
        .to_owned();
    let slot = slot_of(&file).ok_or_else(|| format!("{file}: not a SaveDataNN.sav slot"))?;
    let out = if options.out.is_dir() || options.out.to_string_lossy().ends_with('/') {
        options.out.join(&file)
    } else {
        options.out.clone()
    };
    if out.file_name().and_then(|name| name.to_str()) != Some(file.as_str()) {
        return Err(format!(
            "OUT must be named as the slot ({file}) or be a folder"
        ));
    }
    let data_dir = options
        .data
        .clone()
        .or_else(|| data_folder_of(&options.src))
        .ok_or("SRC is not below .targets/<game>/: give --data DIR")?;
    if !data_dir.is_dir() {
        return Err(format!("{}: not a folder", data_dir.display()));
    }

    let loaded = AssetLoader::load_from(Some(open_dir_files(&data_dir)));
    game_data::require_complete(&loaded, &data_dir)?;
    let mut host = EngineHost::new(loaded);
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let saves = Rc::new(MemorySaves::new());
    let src_dir = options.src.parent().unwrap_or(Path::new("."));
    for entry in std::fs::read_dir(src_dir)
        .map_err(|e| format!("{}: {e}", src_dir.display()))?
        .filter_map(Result::ok)
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sav") {
            let bytes = std::fs::read(entry.path()).map_err(|e| format!("{name}: {e}"))?;
            saves.write(&format!("Save/{name}"), &bytes);
        }
    }
    host.set_save_files(saves.clone());
    let src_bytes = std::fs::read(&options.src).map_err(|e| format!("{file}: {e}"))?;
    let map = NativeSave::parse(&src_bytes)
        .map_err(|e| format!("{file}: not a native save: {e}"))?
        .native_state()
        .map_err(|e| format!("{file}: no state stream: {e:?}"))?
        .map
        .id;
    let map = u32::try_from(map).map_err(|_| format!("{file}: saved map id {map}"))?;

    // The slot game's load: command 220 as the title's load entry runs it, then the engine
    // places the hero and the map events (the host handles the signal).
    for _ in 0..BOOT_TICKS {
        host.step();
    }
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    let command = |mode, slot| EventCommand {
        command_type: OPCODE_SAVE_LOAD,
        int_args: vec![mode, slot],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    host.input = InputSnapshot::default();
    host.events
        .interpreter
        .start(scope, &[command(SAVE_MODE_LOAD, slot)]);
    for tick in 0.. {
        if host.events.map_id == map {
            break;
        }
        if tick >= LOAD_LIMIT {
            return Err(format!("the load did not reach map {map}"));
        }
        host.step();
    }
    println!(
        "loaded {file}: map {map}, hero tile ({}, {})",
        host.player.tile_x, host.player.tile_y
    );

    let mut map = map;
    if let Some((target, x, y)) = options.map {
        // Command 130 as an event runs it (the hero, the tile in tiles, no transition), so the
        // map, its events and the camera are those of a real transfer.
        let transfer = EventCommand {
            command_type: OPCODE_TRANSFER,
            int_args: vec![TRANSFER_TARGET_HERO, x, y, target_arg(target)?, 0],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let before = host.events.world.variables.globals.clone();
        host.events.interpreter.start(scope, &[transfer]);
        let mut took = 0;
        for tick in 0.. {
            let settled = host.events.map_id == target
                && !host.events.interpreter.is_running()
                && !host
                    .events
                    .world
                    .screen_transition
                    .holds_events(&host.events.world.transition);
            if settled {
                break;
            }
            if tick >= LOAD_LIMIT {
                return Err(format!("--map: the transfer did not reach map {target}"));
            }
            host.step();
            took = tick + 1;
        }
        map = target;
        println!(
            "transferred to map {target} in {took} ticks, hero tile ({}, {})",
            host.player.tile_x, host.player.tile_y
        );
        // Whatever else the map's events did while the transfer ran is part of the state saved.
        let globals = &host.events.world.variables.globals;
        let mut changed: Vec<_> = globals
            .iter()
            .filter(|&(n, value)| before.get(&n).copied().unwrap_or(0) != *value)
            .map(|(n, &value)| (n, before.get(&n).copied().unwrap_or(0), value))
            .collect();
        changed.sort_unstable();
        for (n, from, to) in changed {
            println!("  while it ran: V[{n}] {from} -> {to}");
        }
        if (host.player.tile_x, host.player.tile_y) != (x, y) {
            return Err(format!("--map: the hero is not at ({x}, {y})"));
        }
    }

    apply_edits(&mut host, options, map)?;

    // The load's screen transition holds the event interpreters: the save command
    // runs on the first tick it is over.
    let mut held = 0;
    while host
        .events
        .world
        .screen_transition
        .holds_events(&host.events.world.transition)
    {
        if held >= LOAD_LIMIT || host.events.map_id != map {
            return Err(format!(
                "the screen transition of the load did not end on map {map}"
            ));
        }
        host.step();
        held += 1;
    }
    println!("the load's transition held the events for {held} ticks");
    if !options.erase_pictures.is_empty() {
        let shown = host.events.world.pictures.len();
        let left = erase_pictures(&mut host, scope, &options.erase_pictures)?;
        println!(
            "erased pictures {:?}: {shown} shown -> {left}",
            options.erase_pictures
        );
    }
    let stamp = || {
        saves
            .list("Save")
            .into_iter()
            .find(|info| info.name == format!("Save/{file}"))
            .and_then(|info| info.modified)
    };
    let before = stamp();
    host.events
        .interpreter
        .start(scope, &[command(SAVE_MODE_SAVE, slot)]);
    host.events
        .interpreter
        .resume(&ControlInput::NONE, &mut host.events.world);
    if stamp() == before {
        return Err("the engine did not write the slot".to_owned());
    }
    if let Some((how, report)) = host.events.world.saves.last_write() {
        println!("write: {how:?}");
        for line in report.differences() {
            println!("  not in the stream: {line}");
        }
        if options.map.is_some() && !matches!(how, SaveWrite::NativeRebuilt) {
            return Err(format!(
                "--map: the slot was written as {how:?}, not NativeRebuilt"
            ));
        }
    }
    let written = saves
        .read(&format!("Save/{file}"))
        .ok_or("the engine wrote no slot")?;
    let encoding = host.events.world.text_encoding;
    let stream = |bytes: &[u8]| {
        NativeSave::parse(bytes)
            .map(|save| save.with_encoding(encoding))
            .map_err(|e| e.to_string())?
            .native_stream()
            .map_err(|e| format!("{e:?}"))
    };
    let new = match stream(&written) {
        Ok(new) => new,
        Err(why) => {
            return Err(format!(
                "the writer fell back to the snapshot (the written slot is no native save: {why})"
            ));
        }
    };
    println!(
        "pictures: {} shown by the engine, {} in the seed (SRC {})",
        host.events.world.pictures.len(),
        new.pictures.len(),
        stream(&src_bytes).map_or(0, |old| old.pictures.len())
    );
    let old = stream(&src_bytes).map_err(|why| format!("{file}: {why}"))?;
    let differences = old.differences(&new);
    println!("fields that differ from SRC ({}):", differences.len());
    for name in &differences {
        println!("  {name}");
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&out, &written).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("wrote {} ({} bytes)", out.display(), written.len());
    Ok(())
}

/// Erases each picture of `ids` with command 150 (erase, at once), as an event does, and gives the
/// number of pictures left shown. A picture that is not shown, or stays, is an error.
fn erase_pictures(host: &mut EngineHost, scope: EventScope, ids: &[i32]) -> Result<usize, String> {
    /// Header of command 150: the erase operation.
    const ERASE: i32 = 2;
    for &id in ids {
        if host.events.world.pictures.get(id).is_none() {
            return Err(format!("--erase-picture {id}: no such picture is shown"));
        }
        let erase = EventCommand {
            command_type: OPCODE_PICTURE,
            int_args: vec![ERASE, id, 0],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        host.events.interpreter.start(scope, &[erase]);
        host.events
            .interpreter
            .resume(&ControlInput::NONE, &mut host.events.world);
        if host.events.world.pictures.get(id).is_some() {
            return Err(format!("--erase-picture {id}: the picture stayed"));
        }
    }
    Ok(host.events.world.pictures.len())
}

fn apply_edits(host: &mut EngineHost, options: &Options, map: u32) -> Result<(), String> {
    if let Some((x, y)) = options.hero {
        let before = (host.player.tile_x, host.player.tile_y);
        host.transfer(map, x, y)
            .map_err(|e| format!("--hero {x},{y}: {e:?}"))?;
        println!("hero tile {before:?} -> ({x}, {y})");
    }
    for &(n, value) in &options.vars {
        let globals = &mut host.events.world.variables.globals;
        let before = globals.insert(n, value).unwrap_or(0);
        println!("V[{n}] {before} -> {value}");
    }
    for edit in &options.cdb {
        let address = wolf_core::database::DbAddress {
            type_name: None,
            type_index: edit.type_index,
            data_name: None,
            data_index: edit.row,
            field_name: None,
            field_index: edit.field,
        };
        let name = format!("CDB[{},{},{}]", edit.type_index, edit.row, edit.field);
        let databases = &mut host.events.world.databases;
        let before = databases
            .get(DbKind::Variable, &address)
            .ok_or_else(|| format!("{name}: no such cell"))?;
        let after = match &before {
            DbCell::Int(_) => DbCell::Int(
                edit.value
                    .parse()
                    .map_err(|_| format!("{name}: {:?} is not a number", edit.value))?,
            ),
            DbCell::Str(_) => DbCell::Str(edit.value.clone()),
        };
        if !databases.set(DbKind::Variable, &address, after.clone()) {
            return Err(format!("{name}: the cell cannot be set"));
        }
        println!("{name} {before:?} -> {after:?}");
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args).and_then(|options| run(&options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("write_seed: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_options_are_read() {
        let o = parse_args(&args(&[
            "a/SaveData01.sav",
            "out/",
            "--map",
            "2,5,6",
            "--hero",
            "3,4",
            "--var",
            "10=-5",
            "--var",
            "11=2",
            "--cdb",
            "2,1,0=hello",
            "--erase-picture",
            "5000",
            "--erase-picture",
            "7",
        ]))
        .unwrap();
        assert_eq!(o.map, Some((2, 5, 6)));
        assert_eq!(o.hero, Some((3, 4)));
        assert_eq!(o.vars, [(10, -5), (11, 2)]);
        assert_eq!(o.cdb.len(), 1);
        assert_eq!(
            (o.cdb[0].type_index, o.cdb[0].row, o.cdb[0].field),
            (2, 1, 0)
        );
        assert_eq!(o.cdb[0].value, "hello");
        assert_eq!(o.erase_pictures, [5000, 7]);
    }

    #[test]
    fn a_picture_is_erased_by_command_150_and_one_not_shown_is_refused() {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};

        let mut host = EngineHost::new(AssetLoader::load_from(None));
        let scope = EventScope {
            map_id: 0,
            event_id: 0,
        };
        for id in [5000, 7] {
            host.events.world.pictures.apply(PictureCommand {
                ids: (id, id),
                delay: 0,
                action: PictureAction::Show {
                    source: PictureSource::File("Picture/Black.png".to_owned()),
                    change: PictureChange::default(),
                },
            });
        }
        assert_eq!(host.events.world.pictures.len(), 2);
        assert_eq!(erase_pictures(&mut host, scope, &[5000]), Ok(1));
        assert!(host.events.world.pictures.get(5000).is_none());
        assert!(host.events.world.pictures.get(7).is_some());
        assert!(erase_pictures(&mut host, scope, &[5000]).is_err());
        assert_eq!(host.events.world.pictures.len(), 1);
    }

    #[test]
    fn bad_options_are_refused() {
        for bad in [
            &["a", "b", "--hero", "3"][..],
            &["a", "b", "--map", "2,5"],
            &["a", "b", "--map", "x,5,6"],
            &["a", "b", "--var", "x=1"],
            &["a", "b", "--cdb", "1,2=3"],
            &["a", "b", "--erase-picture", "x"],
            &["a", "b", "--erase-picture"],
            &["a", "b", "--nope"],
            &["a"],
        ] {
            assert!(parse_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_game_is_found_from_the_path_and_the_slot_from_the_name() {
        assert_eq!(
            data_folder_of(Path::new(
                ".targets/v300_utf8/load_seed/Save/SaveData01.sav"
            )),
            Some(PathBuf::from(".targets/v300_utf8/Data"))
        );
        assert_eq!(data_folder_of(Path::new("/tmp/SaveData01.sav")), None);
        assert_eq!(slot_of("SaveData03.sav"), Some(3));
        assert_eq!(slot_of("System.sav"), None);
    }
}
