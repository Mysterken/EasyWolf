//! The creator's pack manifest (`easywolf.toml`) of the game the page plays, and the
//! [`SettingsPolicy`] it puts on the browser: found at the game's root (beside `Data/`, where
//! `wolf-packer` writes it into `game.zip`) or inside the data folder, in a streamed archive, a
//! dropped `.zip` or a dropped folder. A game with none is unpackaged and nothing changes.
//!
//! Everything here is plain data in and out, so it runs under `cargo test` like the rest.

use std::sync::Arc;

use wolf_host::pack_config::{PACK_CONFIG_FILE, PackConfig, SettingsPolicy, TargetPlatform};
use wolf_host::sideload::{DataRoot, RootKind, find_data_root, normalize_path, read_zip_file_from};
use wolf_parsers::ByteSource;
use wolf_render::HudKey;

/// The browser's policy of the manifest `bytes` (`None`: there is none). Bytes that are not
/// UTF-8 are read as far as they make sense; what the parser cannot read is ignored.
pub fn policy_of(bytes: Option<&[u8]>) -> SettingsPolicy {
    bytes.map_or_else(
        || SettingsPolicy::unpackaged(TargetPlatform::Web),
        |bytes| PackConfig::parse(&String::from_utf8_lossy(bytes)).resolve(TargetPlatform::Web),
    )
}

/// The folder a game's root files sit in: the one around an unpacked `Data` folder, else the
/// data root itself (the folder of a `Data.wolf`, or the container's root).
fn game_root(root: &DataRoot) -> &str {
    if root.kind != RootKind::Loose {
        return &root.prefix;
    }
    let inner = root.prefix.strip_suffix('/').unwrap_or(&root.prefix);
    inner.rfind('/').map_or("", |at| &root.prefix[..=at])
}

/// Where the manifest is among the container entries `names` (as the container names them, any
/// separator): `easywolf.toml` at the game's root, else inside its data folder. Names are
/// compared ignoring ASCII case. `None` when there is none.
pub fn manifest_index<S: AsRef<str>>(names: &[S]) -> Option<usize> {
    let normalized: Vec<Option<String>> = names
        .iter()
        .map(|name| normalize_path(name.as_ref()))
        .collect();
    let root = find_data_root(normalized.iter().flatten().map(String::as_str));
    let candidates = [
        format!("{}{PACK_CONFIG_FILE}", game_root(&root)),
        format!("{}{PACK_CONFIG_FILE}", root.prefix),
    ];
    candidates.iter().find_map(|wanted| {
        normalized.iter().position(|name| {
            name.as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
        })
    })
}

/// The manifest inside the `.zip` `source`, reading only the archive's directory and that entry;
/// `None` when it has none, or is no `.zip` (a `.7z` or `.rar` dropped game is played
/// unpackaged).
pub fn zip_manifest(source: Arc<dyn ByteSource>) -> Option<Vec<u8>> {
    read_zip_file_from(source, |names| manifest_index(names))
}

/// The files of a dropped folder worth reading, `needed` ([`crate::sideload::needed_entries`]),
/// with the manifest among `paths` added: it lies beside the `Data` folder, which the game's own
/// files do not need. Nothing is added to a folder that holds no game.
pub fn with_manifest(paths: &[String], mut needed: Vec<u32>) -> Vec<u32> {
    if needed.is_empty() {
        return needed;
    }
    let found = manifest_index(paths).and_then(|index| u32::try_from(index).ok());
    if let Some(index) = found.filter(|index| !needed.contains(index)) {
        needed.push(index);
        needed.sort_unstable();
    }
    needed
}

/// Whether the developer panel's key `key` does anything: the keys that open a tab of the panel
/// (`F1`, `F3`, `F4` / `F9`) are the game's when the panel is closed and the pack has no
/// Developer HUD (`hud_allowed` false, [`wolf_host_ui::SettingsSession::hud_allowed`]); the
/// keys of an open panel always work, so it can be closed.
pub fn hud_key_allowed(key: HudKey, panel_open: bool, hud_allowed: bool) -> bool {
    let opens = matches!(key, HudKey::Engine | HudKey::Pictures | HudKey::Variables);
    panel_open || hud_allowed || !opens
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::pack_config::PackPreset;
    use wolf_host::sideload::test_support::zip;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_manifest_beside_data_is_found_in_every_layout() {
        // `wolf-packer`'s `game.zip`: `Data/...` and the manifest at the root.
        let packed = names(&["Game.ini", "easywolf.toml", "Data/BasicData/Game.dat"]);
        assert_eq!(manifest_index(&packed), Some(1));
        // A dropped folder with a wrapper, any letter case and separator.
        let dropped = names(&[
            "MyGame\\Data\\BasicData\\Game.dat",
            "MyGame\\EasyWolf.TOML",
            "MyGame\\Game.exe",
        ]);
        assert_eq!(manifest_index(&dropped), Some(1));
        // A game packed in `Data.wolf`: the manifest beside the archive.
        let archived = names(&["Rel/Data.wolf", "Rel/easywolf.toml"]);
        assert_eq!(manifest_index(&archived), Some(1));
        // Inside the data folder, when there is none at the root.
        let inside = names(&["Data/BasicData/Game.dat", "Data/easywolf.toml"]);
        assert_eq!(manifest_index(&inside), Some(1));
        // The root's wins over the data folder's.
        let both = names(&[
            "Data/easywolf.toml",
            "Data/BasicData/Game.dat",
            "easywolf.toml",
        ]);
        assert_eq!(manifest_index(&both), Some(2));
    }

    #[test]
    fn a_manifest_of_another_folder_is_not_the_games() {
        let elsewhere = names(&["Data/BasicData/Game.dat", "Tools/easywolf.toml"]);
        assert_eq!(manifest_index(&elsewhere), None);
        assert_eq!(manifest_index(&names(&["Data/BasicData/Game.dat"])), None);
    }

    #[test]
    fn the_manifest_of_a_dropped_zip_is_read() {
        let archive = zip(&[
            (b"Data/BasicData/Game.dat", b"game", false),
            (b"easywolf.toml", b"preset = \"kiosk\"\n", true),
        ]);
        let manifest_of = |archive: Vec<u8>| zip_manifest(Arc::new(archive));
        let bytes = manifest_of(archive).expect("a manifest");
        assert_eq!(bytes, b"preset = \"kiosk\"\n");
        let policy = policy_of(Some(&bytes));
        assert_eq!(policy.platform(), TargetPlatform::Web);
        assert_eq!(policy.preset(), PackPreset::Kiosk);
        assert!(!policy.settings_menu_enabled());
        let bare = zip(&[(b"Data/BasicData/Game.dat", b"game", false)]);
        assert_eq!(manifest_of(bare), None);
        assert_eq!(manifest_of(b"not a zip".to_vec()), None);
    }

    #[test]
    fn no_manifest_is_the_unpackaged_policy() {
        assert_eq!(
            policy_of(None),
            SettingsPolicy::unpackaged(TargetPlatform::Web)
        );
        let web_only = policy_of(Some(
            b"preset = \"full\"\n[platform.web.ui]\ndev_hud = false\n",
        ));
        assert!(!web_only.dev_hud_enabled(), "the web table applies");
        assert!(web_only.settings_menu_enabled());
    }

    #[test]
    fn a_dropped_folder_reads_its_manifest_too() {
        let paths = names(&[
            "G/Data/BasicData/Game.dat",
            "G/readme.txt",
            "G/easywolf.toml",
        ]);
        let needed = crate::sideload::needed_entries(&paths)
            .into_iter()
            .map(|index| u32::try_from(index).unwrap())
            .collect();
        assert_eq!(with_manifest(&paths, needed), vec![0, 2]);
        // A folder with no game stays refused.
        let no_game = names(&["easywolf.toml", "notes.txt"]);
        assert_eq!(with_manifest(&no_game, Vec::new()), Vec::<u32>::new());
    }

    #[test]
    fn the_panels_keys_are_the_games_without_a_developer_hud() {
        for key in [HudKey::Engine, HudKey::Pictures, HudKey::Variables] {
            assert!(!hud_key_allowed(key, false, false), "{key:?} opens nothing");
            assert!(hud_key_allowed(key, false, true), "{key:?} with the HUD");
            assert!(
                hud_key_allowed(key, true, false),
                "{key:?} on an open panel"
            );
        }
        assert!(hud_key_allowed(HudKey::Close, false, false));
        assert!(hud_key_allowed(HudKey::PageNext, false, false));
    }
}
