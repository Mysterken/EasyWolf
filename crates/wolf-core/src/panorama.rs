//! Map panoramas (遠景画像): the background image a map's settings pick,
//! drawn beneath the tilemap.

use crate::audio::{MAP_SETTINGS_TYPE, system_cell};
use crate::database::{Databases, DbCell};

/// `SysDatabase` type 13, the panorama list.
pub const PANORAMA_IMAGE_TYPE: usize = 13;

/// A panorama as the game draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPanoramaSpec {
    /// The panorama image file name.
    pub file: String,
    /// Auto-scroll per tick, in 1/8 pixels.
    pub speed_x: i32,
    /// Vertical auto-scroll per tick, in 1/8 pixels.
    pub speed_y: i32,
    /// 0 fixed, 1 scrolls with the map, `n > 1` at `2 / n` of the map's speed.
    pub scroll_flag: i32,
}

/// Map settings field holding the panorama number (遠景番号).
const PANORAMA_NUMBER_FIELD: i32 = 4;
/// Map settings field holding the panorama file for number -3 (遠景ﾌｧｲﾙ名).
const PANORAMA_FILE_FIELD: i32 = 7;
/// Panorama number: none, the screen behind the tilemap stays black.
pub const PANORAMA_NONE: i32 = -1;
/// Panorama number of a map's settings: keep the panorama shown.
pub const PANORAMA_KEEP: i32 = -2;
/// Panorama number: the file the map's settings name (field 7).
pub const PANORAMA_FROM_FILENAME: i32 = -3;

/// The panorama a map's settings pick, with the number system variable 66
/// ([`crate::SYSTEM_PANORAMA_NUMBER`]) holds once it is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanoramaPick {
    /// The value of system variable 66: [`PANORAMA_NONE`] when no panorama
    /// is shown (a row the list does not have, a blank file), the list row,
    /// or [`PANORAMA_FROM_FILENAME`].
    pub number: i32,
    /// The panorama drawn; `None` clears it.
    pub spec: Option<MapPanoramaSpec>,
}

impl PanoramaPick {
    /// A pick of `number` showing `spec`; a pick that shows nothing reads
    /// [`PANORAMA_NONE`].
    fn new(number: i32, spec: Option<MapPanoramaSpec>) -> Self {
        let number = if spec.is_some() {
            number
        } else {
            PANORAMA_NONE
        };
        Self { number, spec }
    }
}

/// The panorama map `map_id`'s settings pick:
/// `None` keeps the current one, `Some(None)` clears it.
pub fn map_panorama(databases: &Databases, map_id: u32) -> Option<Option<MapPanoramaSpec>> {
    map_panorama_pick(databases, map_id).map(|pick| pick.spec)
}

/// The panorama map `map_id`'s settings pick and the number it leaves in
/// system variable 66; `None` when the settings keep the current panorama
/// ([`PANORAMA_KEEP`]) or the map has no settings row.
///
/// A list row the list does not have, or a [`PANORAMA_FROM_FILENAME`] map
/// with no file field, clears the panorama: Game.exe drops the loaded
/// handle before it loads the new one (`fog_layer.md` addendum, confirmed on
/// `v3.691`).
pub fn map_panorama_pick(databases: &Databases, map_id: u32) -> Option<PanoramaPick> {
    let row = i32::try_from(map_id).ok()?;
    let DbCell::Int(number) =
        system_cell(databases, MAP_SETTINGS_TYPE, row, PANORAMA_NUMBER_FIELD)?
    else {
        return None;
    };
    let spec = match number {
        PANORAMA_KEEP => return None,
        PANORAMA_FROM_FILENAME => {
            match system_cell(databases, MAP_SETTINGS_TYPE, row, PANORAMA_FILE_FIELD) {
                Some(DbCell::Str(raw)) => panorama_from_field(&raw),
                _ => None,
            }
        }
        n => panorama_by_number(databases, n),
    };
    Some(PanoramaPick::new(number, spec))
}

/// The panorama of row `number` of the panorama list (`SysDatabase` type
/// 13); `None` for a negative number, a row the list does not have and a
/// row that names no file.
pub fn panorama_by_number(databases: &Databases, number: i32) -> Option<MapPanoramaSpec> {
    if number < 0 {
        return None;
    }
    let list = i32::try_from(PANORAMA_IMAGE_TYPE).ok()?;
    let DbCell::Str(file) = system_cell(databases, list, number, 0)? else {
        return None;
    };
    let int = |field, default| match system_cell(databases, list, number, field) {
        Some(DbCell::Int(v)) => v,
        _ => default,
    };
    (!file.is_empty()).then(|| MapPanoramaSpec {
        file,
        speed_x: int(1, 0),
        speed_y: int(2, 0),
        scroll_flag: int(3, 1),
    })
}

/// The panorama map settings field 7 names: `file`, `speed_x`, `speed_y`
/// and `scroll_flag`, one per line; `None` for a blank file.
fn panorama_from_field(raw: &str) -> Option<MapPanoramaSpec> {
    let mut lines = raw.lines();
    let file = lines.next().unwrap_or_default().trim().to_owned();
    let mut int = |default| {
        lines
            .next()
            .and_then(|line| line.trim().parse().ok())
            .unwrap_or(default)
    };
    let (speed_x, speed_y, scroll_flag) = (int(0), int(0), int(1));
    (!file.is_empty()).then_some(MapPanoramaSpec {
        file,
        speed_x,
        speed_y,
        scroll_flag,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{db_type, field, row as test_row};
    use pretty_assertions::assert_eq;
    use wolf_parsers::{DbDataEntry, DbType, DbValueIndex, WolfDatabase};

    fn row(ints: &[i32], strings: &[&str]) -> DbDataEntry {
        test_row(ints.to_vec(), strings)
    }

    /// Map settings with the panorama number (field 4, int slot 3) and the
    /// panorama file (field 7, string slot 1), and a panorama list at type 13.
    fn databases(maps: Vec<DbDataEntry>, panoramas: Vec<DbDataEntry>) -> Databases {
        let mut types: Vec<DbType> = (0..=PANORAMA_IMAGE_TYPE)
            .map(|n| db_type(&format!("Type {n}"), Vec::new(), Vec::new()))
            .collect();
        types[0] = db_type(
            "Map Settings",
            vec![
                field("Map Filename", 0, DbValueIndex::String(0)),
                field("BGM", 0, DbValueIndex::Int(0)),
                field("BGS", 0, DbValueIndex::Int(1)),
                field("Loop", 0, DbValueIndex::Int(2)),
                field("Panorama Number", 0, DbValueIndex::Int(3)),
                field("BGM File", 0, DbValueIndex::String(1)),
                field("Unused", 0, DbValueIndex::Int(4)),
                field("Panorama File", 0, DbValueIndex::String(2)),
            ],
            maps,
        );
        types[PANORAMA_IMAGE_TYPE] = db_type(
            "Panorama",
            vec![
                field("File", 0, DbValueIndex::String(0)),
                field("Speed X", 0, DbValueIndex::Int(0)),
                field("Speed Y", 0, DbValueIndex::Int(1)),
                field("Scroll", 0, DbValueIndex::Int(2)),
            ],
            panoramas,
        );
        Databases {
            system: Some(
                WolfDatabase {
                    is_utf8: true,
                    types,
                }
                .into(),
            ),
            ..Databases::default()
        }
    }

    fn map_row(panorama: i32, file: &str) -> DbDataEntry {
        row(&[0, 0, 0, panorama, 0], &["a.mps", "", file])
    }

    fn spec(file: &str, speed_x: i32, speed_y: i32, scroll_flag: i32) -> MapPanoramaSpec {
        MapPanoramaSpec {
            file: file.to_owned(),
            speed_x,
            speed_y,
            scroll_flag,
        }
    }

    #[test]
    fn minus_one_disables_the_panorama() {
        let dbs = databases(vec![map_row(-1, "")], vec![]);
        assert_eq!(map_panorama(&dbs, 0), Some(None));
    }

    #[test]
    fn minus_two_keeps_the_current_panorama() {
        let dbs = databases(vec![map_row(-2, "")], vec![]);
        assert_eq!(map_panorama(&dbs, 0), None);
    }

    #[test]
    fn minus_three_names_a_file_with_default_speed_and_scroll() {
        let dbs = databases(vec![map_row(-3, "Fog/sky.png")], vec![]);
        assert_eq!(
            map_panorama(&dbs, 0),
            Some(Some(spec("Fog/sky.png", 0, 0, 1)))
        );
    }

    #[test]
    fn parses_multiline_custom_panorama_string() {
        let dbs = databases(
            vec![map_row(-3, "Picture/EVE_OP_Train.png\r\n0\r\n0\r\n0")],
            vec![],
        );
        assert_eq!(
            map_panorama(&dbs, 0),
            Some(Some(spec("Picture/EVE_OP_Train.png", 0, 0, 0)))
        );
    }

    #[test]
    fn multiline_panorama_reads_speed_and_scroll_lines() {
        let dbs = databases(vec![map_row(-3, "Fog/sky.png\n4\n-8\n2")], vec![]);
        assert_eq!(
            map_panorama(&dbs, 0),
            Some(Some(spec("Fog/sky.png", 4, -8, 2)))
        );
    }

    #[test]
    fn minus_three_with_a_blank_first_line_disables_the_panorama() {
        let dbs = databases(vec![map_row(-3, "  \r\n1\r\n1\r\n1")], vec![]);
        assert_eq!(map_panorama(&dbs, 0), Some(None));
    }

    #[test]
    fn minus_three_with_an_empty_file_disables_the_panorama() {
        let dbs = databases(vec![map_row(-3, "")], vec![]);
        assert_eq!(map_panorama(&dbs, 0), Some(None));
    }

    #[test]
    fn a_list_number_reads_the_panorama_row() {
        let dbs = databases(
            vec![map_row(0, ""), map_row(1, "")],
            vec![
                row(&[0, 0, 0], &["Fog/a.png"]),
                row(&[4, -8, 2], &["Fog/b.png"]),
            ],
        );
        assert_eq!(
            map_panorama(&dbs, 0),
            Some(Some(spec("Fog/a.png", 0, 0, 0)))
        );
        assert_eq!(
            map_panorama(&dbs, 1),
            Some(Some(spec("Fog/b.png", 4, -8, 2)))
        );
    }

    #[test]
    fn a_list_row_with_no_file_disables_the_panorama() {
        let dbs = databases(vec![map_row(0, "")], vec![row(&[1, 1, 1], &[""])]);
        assert_eq!(map_panorama(&dbs, 0), Some(None));
    }

    #[test]
    fn a_list_number_past_the_list_clears_the_panorama() {
        let dbs = databases(vec![map_row(5, "")], vec![row(&[0, 0, 0], &["Fog/a.png"])]);
        assert_eq!(map_panorama(&dbs, 0), Some(None));
        assert_eq!(
            map_panorama_pick(&dbs, 0),
            Some(PanoramaPick {
                number: PANORAMA_NONE,
                spec: None
            })
        );
    }

    #[test]
    fn a_pick_carries_the_number_variable_66_holds() {
        let dbs = databases(
            vec![map_row(1, ""), map_row(-3, "Fog/sky.png"), map_row(-1, "")],
            vec![
                row(&[0, 0, 0], &["Fog/a.png"]),
                row(&[4, -8, 2], &["Fog/b.png"]),
            ],
        );
        let number = |map| map_panorama_pick(&dbs, map).map(|pick| pick.number);
        assert_eq!(number(0), Some(1));
        assert_eq!(number(1), Some(PANORAMA_FROM_FILENAME));
        assert_eq!(number(2), Some(PANORAMA_NONE));
    }

    #[test]
    fn panorama_by_number_reads_the_list_row() {
        let dbs = databases(vec![], vec![row(&[4, -8, 2], &["Fog/b.png"])]);
        assert_eq!(
            panorama_by_number(&dbs, 0),
            Some(spec("Fog/b.png", 4, -8, 2))
        );
        assert_eq!(panorama_by_number(&dbs, 1), None);
        assert_eq!(panorama_by_number(&dbs, PANORAMA_NONE), None);
    }

    #[test]
    fn a_number_below_minus_three_disables_the_panorama() {
        let dbs = databases(vec![map_row(-9, "")], vec![]);
        assert_eq!(map_panorama(&dbs, 0), Some(None));
    }

    #[test]
    fn a_map_without_settings_keeps_the_current_panorama() {
        let dbs = databases(vec![map_row(-1, "")], vec![]);
        assert_eq!(map_panorama(&dbs, 7), None);
        assert_eq!(map_panorama(&Databases::default(), 0), None);
    }
}
