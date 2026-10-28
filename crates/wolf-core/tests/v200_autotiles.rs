//! The autotile rule of command 242 against the editor's own patterns in
//! The v2 game's maps (`.targets/mad_father`, not checked in; skipped when
//! absent): recomputing a cell from its neighbours gives what is stored for all but
//! the few cells the editor left stale.

use std::path::PathBuf;

use wolf_core::map_edit::TileGrid;
use wolf_parsers::WolfMap;

#[test]
fn stored_autotile_patterns_match_the_connection_rule() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mad_father/Data/MapData");
    if !dir.is_dir() {
        eprintln!("skipped: {} not found", dir.display());
        return;
    }
    let (mut checked, mut differing) = (0_usize, 0_usize);
    let mut examples = Vec::new();
    for entry in std::fs::read_dir(dir).expect("MapData") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "mps") {
            continue;
        }
        let map = WolfMap::from_bytes(&std::fs::read(&path).expect("read")).expect("parse");
        if map.tiles.is_empty() {
            continue;
        }
        let (width, height) = (map.width as usize, map.height as usize);
        let mut tiles = map.tiles.clone();
        let mut grid = TileGrid {
            tiles: &mut tiles,
            width: map.width as i32,
            height: map.height as i32,
        };
        for layer in 0..map.layer_count as usize {
            for y in 0..height {
                for x in 0..width {
                    let stored = map.tiles[(layer * height + y) * width + x];
                    if stored / 100_000 < 2 || stored == u32::MAX {
                        continue;
                    }
                    grid.reconnect(layer, i32::try_from(x).unwrap(), i32::try_from(y).unwrap());
                    checked += 1;
                    let now = grid.tiles[(layer * height + y) * width + x];
                    if now != stored {
                        differing += 1;
                        if examples.len() < 12 {
                            examples.push(format!(
                                "{} L{layer} ({x},{y}) stored {stored} computed {now}",
                                path.display()
                            ));
                        }
                    }
                }
            }
        }
    }
    // The editor stores a stale pattern where a base tile was placed beside an
    // autotile after it was painted (about 3 % of the cells), so a few cells
    // differ whatever the rule.
    assert!(checked > 1000);
    assert!(
        differing * 20 <= checked,
        "{differing} of {checked} differ:\n{}",
        examples.join("\n")
    );
}
