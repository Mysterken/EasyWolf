// crates/wolf-web/src/sideload.rs
//! A game dropped on the page: a `.zip`, `.7z` or `.rar` archive or an unpacked folder of any
//! shape. The reading of both lives in [`wolf_host::sideload`], which the
//! desktop and Android front ends share; it is re-exported here.

pub use wolf_host::sideload::*;

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wolf_host::sideload::test_support::zip;

    /// The Sample Game's `Data` folder (`.targets`, not checked in).
    fn sample_game_files() -> Option<Vec<(String, Vec<u8>)>> {
        let data =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        let Ok(dir) = std::fs::read_dir(data.join("BasicData")) else {
            eprintln!("skipped: {} not found", data.display());
            return None;
        };
        Some(
            dir.flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    Some((
                        format!("Sample/Data/BasicData/{name}"),
                        std::fs::read(entry.path()).ok()?,
                    ))
                })
                .collect(),
        )
    }

    #[test]
    fn a_dropped_7z_or_rar_is_taken_like_a_zip() {
        use wolf_host::archive_fixtures::{rar5, sevenz};
        let files = [
            ("Game/Data/BasicData/Game.dat", vec![1, 2, 3]),
            ("Game/Data/MapData/Map001.mps", vec![4; 500]),
            ("Game/readme.txt", b"hi".to_vec()),
        ];
        for (kind, bytes) in [("7z", sevenz(&files, true)), ("rar", rar5(&files, true))] {
            let mut game = crate::WebGame::new();
            assert_eq!(game.take_zip(&bytes).unwrap(), 2, "{kind}");
            assert!(
                game.take_zip(&bytes[..bytes.len() / 2]).is_err(),
                "{kind} cut"
            );
        }
    }

    #[test]
    fn a_dropped_zip_boots_the_web_game_with_its_title() {
        let Some(files) = sample_game_files() else {
            return;
        };
        let entries: Vec<(&[u8], &[u8], bool)> = files
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice(), true))
            .collect();
        let mut game = crate::WebGame::new();
        assert_eq!(game.title(), None);
        let count = game.take_zip(&zip(&entries)).unwrap();
        assert_eq!(count as usize, files.len());
        assert_eq!(game.file_count(), files.len());
        assert!(game.title().is_some_and(|title| !title.is_empty()));
        // A game dropped replaces the files added one by one.
        game.add_file("Late.bin", vec![1]);
        assert_eq!(game.file_count(), files.len());
        let served = game.game_files().expect("files");
        assert!(served.read("BasicData/Game.dat").is_some());
        assert!(served.read("Late.bin").is_none());
    }

    #[test]
    fn a_dropped_folder_is_the_same_game_as_its_zip() {
        let Some(files) = sample_game_files() else {
            return;
        };
        let (paths, payloads): (Vec<String>, Vec<Vec<u8>>) = files.into_iter().unzip();
        let mut game = crate::WebGame::new();
        let count = game.take_entries(paths, payloads).unwrap();
        assert!(count > 0);
        assert!(game.title().is_some());
        // A game with no Game.dat has no title.
        let mut other = crate::WebGame::new();
        other
            .take_entries(vec!["x/readme.txt".to_owned()], vec![vec![1]])
            .unwrap();
        assert_eq!(other.title(), None);
        assert_eq!(other.file_count(), 1);
    }

    #[test]
    fn dropped_entries_must_pair_up() {
        let mut game = crate::WebGame::new();
        let error = game
            .take_entries(vec!["a".to_owned(), "b".to_owned()], vec![vec![1]])
            .unwrap_err();
        assert_eq!(error.to_string(), "2 paths for 1 files");
        assert!(game.take_entries(Vec::new(), Vec::new()).is_err());
        assert!(game.take_zip(b"nope").is_err());
        assert_eq!(game.title(), None);
        assert_eq!(game.icon(), None);
    }
}
