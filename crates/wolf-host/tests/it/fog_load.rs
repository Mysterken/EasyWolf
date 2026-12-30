//! The fog (system variables 61 to 65) and a native load: a save of the `0x7D` layout holds the
//! fog variables in its system record, and the load brings them back. A title that shows the fog
//! (variable 61 names a row of the system database's fog list) leaves it when it loads a save made
//! with no fog, while a save made with a fog on shows that fog again, with the speeds it was
//! saved with.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::MemorySaves;
use wolf_core::fog::{
    SYSTEM_FOG_BLEND, SYSTEM_FOG_NUMBER, SYSTEM_FOG_OPACITY, SYSTEM_FOG_SPEED_X, SYSTEM_FOG_SPEED_Y,
};
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::{DbDataEntry, DbFieldSchema, DbType, DbValueIndex, WolfDatabase, WolfString};

use crate::support;

/// The save magic of the layout whose system record holds the fog.
const FOG_LAYOUT: u16 = 0x7D;
/// The row of the fog list that names the dust image.
const FOG_ROW: i32 = 0;
/// The speeds the dust's row gives, in eighths of a pixel a tick.
const DUST_SPEED: (i32, i32) = (20, -30);
/// The fog image, as large as the screen.
const FOG_SIZE: (u32, u32) = (320, 240);
/// The side of the squares of the dust, in pixels.
const SQUARE: u32 = 16;
/// Pixels of the map the dust changes, at the least (a quarter of the screen is dust).
const DUST_CHANGES_AT_LEAST: usize = 300;
/// The fog number of a game that shows none.
const NO_FOG: i32 = -1;

/// A `FOG_SIZE` PNG of opaque white squares on a transparent ground, in a checker.
fn dust_png() -> Vec<u8> {
    let mut image = image::RgbaImage::new(FOG_SIZE.0, FOG_SIZE.1);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        if (x / SQUARE + y / SQUARE).is_multiple_of(2) {
            *pixel = image::Rgba([255, 255, 255, 255]);
        }
    }
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("a PNG in memory");
    bytes
}

/// The system database of a game whose fog list has one row, [`FOG_ROW`]: the dust image with its
/// speeds.
fn fog_database() -> WolfDatabase {
    let field = |name: &str, value_index| DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    };
    let mut types: Vec<DbType> = (0..=wolf_core::PANORAMA_IMAGE_TYPE)
        .map(|n| DbType {
            name: WolfString::new(format!("Type {n}")),
            description: WolfString::default(),
            fields: Vec::new(),
            data: Vec::new(),
            name_source: 0,
            index_infos: Vec::new(),
        })
        .collect();
    let list = &mut types[wolf_core::PANORAMA_IMAGE_TYPE];
    list.fields = vec![
        field("File", DbValueIndex::String(0)),
        field("Speed X", DbValueIndex::Int(0)),
        field("Speed Y", DbValueIndex::Int(1)),
        field("Link", DbValueIndex::Int(2)),
    ];
    list.data = vec![DbDataEntry {
        name: WolfString::default(),
        int_values: vec![DUST_SPEED.0, DUST_SPEED.1, 0],
        string_values: vec![WolfString::new("Fog/dust.png")],
    }];
    WolfDatabase {
        is_utf8: true,
        types,
    }
}

/// A session of a game with the dust image and the fog list, saving to (and loading from) `saves`
/// when given.
fn session(saves: Option<Rc<MemorySaves>>) -> (EngineHost, Rc<MemorySaves>) {
    let mut files = MemoryFiles::new();
    files.insert("Fog/dust.png", dust_png());
    let (mut host, own_saves) = support::native_host_as(files, FOG_LAYOUT);
    host.events.world.databases.system = Some(fog_database().into());
    // The list is one of the game's files, which a load reads again.
    host.events.world.databases_at_boot = Some(Rc::new(host.events.world.databases.clone()));
    let saves = saves.unwrap_or(own_saves);
    host.set_save_files(saves.clone());
    (host, saves)
}

fn set_fog(host: &mut EngineHost, number: i32) {
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_FOG_NUMBER, number);
}

/// The fog variables, 61 to 65.
fn fog_of(host: &EngineHost) -> [i32; 5] {
    [
        SYSTEM_FOG_NUMBER,
        SYSTEM_FOG_SPEED_X,
        SYSTEM_FOG_SPEED_Y,
        SYSTEM_FOG_BLEND,
        SYSTEM_FOG_OPACITY,
    ]
    .map(|n| host.events.world.variables.system_var(n))
}

fn frame(host: &mut EngineHost) -> Vec<u8> {
    host.render();
    host.presentation().to_rgba_bytes()
}

/// The pixels that differ between two frames of the same size.
fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    (0..a.len() / 4)
        .filter(|&i| a[4 * i..4 * i + 4] != b[4 * i..4 * i + 4])
        .count()
}

#[test]
fn the_title_shows_the_fog_and_a_load_of_a_save_without_one_leaves_without_it() {
    // The save: made by a session with no fog.
    let (mut first, saves) = session(None);
    support::run(&mut first, 5);
    let saved_fog = fog_of(&first);
    assert_eq!(saved_fog[0], NO_FOG, "the game starts with no fog");
    let clear = frame(&mut first);
    support::save_to(&mut first, 1);
    support::assert_native_write(&first);

    // The title: the fog number names the dust's row and the dust is on the screen.
    let (mut title, _) = session(Some(saves));
    set_fog(&mut title, FOG_ROW);
    support::run(&mut title, 5);
    assert!(title.fog().is_drawn(), "no dust on the title");
    let dusty = frame(&mut title);
    let apart = pixels_apart(&clear, &dusty);
    assert!(apart >= DUST_CHANGES_AT_LEAST, "{apart} dust pixels");

    // The save holds no fog; the load brings that back, and the layer draws nothing.
    support::load_from(&mut title, 1);
    support::run(&mut title, 5);
    assert_eq!(
        fog_of(&title),
        saved_fog,
        "the fog variables after the load"
    );
    assert!(!title.fog().is_drawn(), "the dust is still drawn");
}

#[test]
fn a_save_made_with_the_dust_on_shows_it_again_after_its_load() {
    let (mut host, saves) = session(None);
    support::run(&mut host, 5);
    // No dust on the map as it is first saved, into slot 1.
    let saved_fog = fog_of(&host);
    let clear = frame(&mut host);
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);

    // An event turns the dust on (variable 61), the game saves into slot 4.
    set_fog(&mut host, FOG_ROW);
    support::run(&mut host, 5);
    assert!(host.fog().is_drawn());
    let with_dust = fog_of(&host);
    assert_eq!(with_dust[0], FOG_ROW);
    assert_eq!((with_dust[1], with_dust[2]), DUST_SPEED, "the row's speeds");
    let dusty = frame(&mut host);
    assert!(
        pixels_apart(&clear, &dusty) >= DUST_CHANGES_AT_LEAST,
        "the dust changes the map's frame"
    );
    support::save_to(&mut host, 4);
    assert!(wolf_core::SaveFiles::read(&*saves, "Save/SaveData04.sav").is_some());

    // The fog goes off, then slot 4 loads: the dust is back, with the speeds it was saved with.
    set_fog(&mut host, NO_FOG);
    support::run(&mut host, 5);
    assert!(!host.fog().is_drawn());
    support::load_from(&mut host, 4);
    support::run(&mut host, 5);
    assert_eq!(fog_of(&host), with_dust);
    assert!(host.fog().is_drawn(), "the dust is not drawn again");
    let again = frame(&mut host);
    assert!(pixels_apart(&clear, &again) >= DUST_CHANGES_AT_LEAST);

    // The slot made without the dust, loaded over it, takes the dust off again.
    support::load_from(&mut host, 1);
    support::run(&mut host, 5);
    assert_eq!(fog_of(&host), saved_fog);
    assert!(!host.fog().is_drawn());
}
