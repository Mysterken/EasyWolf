//! Command 300 calls the LAST common event that carries a name, and an unnamed event is never
//! callable by name (stage D5). Skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

fn host_of(data: &str) -> Option<EngineHost> {
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(data);
    if !data_dir.is_dir() {
        eprintln!("skipped: {} not found", data_dir.display());
        return None;
    }
    let loaded = AssetLoader::load_from(Some(open_dir_files(&data_dir)));
    Some(EngineHost::new(loaded))
}

#[test]
fn mayoroba_draws_the_slot_list_with_its_own_event_not_the_template() {
    let Some(host) = host_of("mayoroba/Data") else {
        return;
    };
    let events = &host.events.world.common_events;
    // CE 94 is the editor template's, CE 241 the game's own; the table keeps the later one.
    assert_eq!(
        events
            .by_name("X[移]セーブ・ロード画面描画")
            .map(|event| event.id),
        Some(241)
    );
    assert!(
        events
            .get(94)
            .is_some_and(|event| event.name == "X[移]セーブ・ロード画面描画")
    );
    assert!(events.by_name("").is_none());
}
