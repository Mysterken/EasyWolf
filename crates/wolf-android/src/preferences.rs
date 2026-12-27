//! The player's settings as the app holds them: [`SettingsStore`] keeps the [`Settings`] read from
//! the settings file and builds the rows the settings screen shows ([`SettingsRow`]). A new
//! setting is a new field of [`Settings`] and a new row here.

use std::path::{Path, PathBuf};

use wolf_host::pack_config::SettingsPolicy;
use wolf_host::{Settings, SoundFontChoice};

use crate::launcher_scene::{LauncherEvent, RowChoice, SettingsRow};
use crate::location::SharedFolderState;
use crate::soundfonts::delete_copy;

/// What the SoundFont row says while the SoundFont the app carries plays.
const BUILTIN_VALUE: &str = "Built-in (microGM)";

/// The SoundFont file the player chose, as it lies in the app's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenSoundFont {
    /// The name the player picked it by.
    pub name: String,
    /// Where the copy lives.
    pub path: PathBuf,
    /// Size of the copy, in bytes.
    pub bytes: u64,
}

/// The settings and where they are kept.
#[derive(Debug)]
pub struct SettingsStore {
    file: PathBuf,
    soundfonts_dir: PathBuf,
    settings: Settings,
}

impl SettingsStore {
    /// The settings in `file`; the defaults when it is missing or corrupt. `soundfonts_dir` is
    /// where the SoundFont they name is kept.
    pub fn load(file: PathBuf, soundfonts_dir: PathBuf) -> Self {
        let settings = Settings::load(&file);
        Self {
            file,
            soundfonts_dir,
            settings,
        }
    }

    /// [`Self::load`] for a game with a pack manifest: the manifest's defaults, the file over
    /// them, the manifest's locks over all ([`SettingsPolicy::resolve_settings`]). An unpackaged
    /// policy reads the file as [`Self::load`] does.
    pub fn load_with_policy(
        file: PathBuf,
        soundfonts_dir: PathBuf,
        policy: &SettingsPolicy,
    ) -> Self {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => Some(text),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    log::warn!(
                        "cannot read {}: {error}; using the defaults",
                        file.display()
                    );
                }
                None
            }
        };
        Self {
            settings: policy.resolve_settings(text.as_deref()),
            file,
            soundfonts_dir,
        }
    }

    /// Returns the path of the settings file.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Returns the folder that holds the chosen sound fonts.
    pub fn soundfonts_dir(&self) -> &Path {
        &self.soundfonts_dir
    }

    /// Returns the settings in force.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Takes `settings` as the current ones, as a job has written them to the file.
    pub fn set(&mut self, settings: Settings) {
        self.settings = settings;
    }

    /// Takes `settings` as the current ones and writes them to the file, as the player changed
    /// them in the game.
    ///
    /// # Errors
    ///
    /// The file cannot be written; the settings are the current ones all the same, and the
    /// message is for the log.
    pub fn save_settings(&mut self, mut settings: Settings) -> Result<(), String> {
        // The stars and the games folder are the library's, not the modal's: its copy may be older
        // than the last choice.
        settings.favorites.clone_from(&self.settings.favorites);
        settings
            .shared_games_dir
            .clone_from(&self.settings.shared_games_dir);
        // Likewise what the update checks wrote: the app's, not the modal's.
        settings.keep_update_state_from(&self.settings);
        let saved = settings
            .save(&self.file)
            .map_err(|error| format!("The settings could not be saved: {error}"));
        self.settings = settings;
        saved
    }

    /// Whether the player was asked once about the shared folder.
    pub fn shared_folder_asked(&self) -> bool {
        self.settings.shared_folder_asked
    }

    /// Writes down that the question about the shared folder was asked. Idempotent.
    ///
    /// # Errors
    ///
    /// The setting cannot be saved; the message is for the log.
    pub fn set_shared_folder_asked(&mut self) -> Result<(), String> {
        if self.settings.shared_folder_asked {
            return Ok(());
        }
        let mut settings = self.settings.clone();
        settings.shared_folder_asked = true;
        settings
            .save(&self.file)
            .map_err(|error| format!("The shared folder answer could not be saved: {error}"))?;
        self.settings = settings;
        Ok(())
    }

    /// Stars the game `slug`, or unstars it when it is starred, and writes the file. Returns
    /// whether the game is starred now.
    ///
    /// # Errors
    ///
    /// The file cannot be written; the message is for the player. The star is then kept for this
    /// run only.
    pub fn toggle_favorite(&mut self, slug: &str) -> Result<bool, String> {
        let mut settings = self.settings.clone();
        let starred = !settings.is_favorite(slug);
        settings.set_favorite(slug, starred);
        let saved = settings
            .save(&self.file)
            .map_err(|error| format!("The favorite could not be saved: {error}"));
        self.settings = settings;
        saved.map(|()| starred)
    }

    /// Writes down that the automatic update check ran at `epoch` (Unix seconds).
    ///
    /// # Errors
    ///
    /// The file cannot be written; the time holds for this run all the same, and the message is
    /// for the log.
    pub fn set_last_update_check(&mut self, epoch: u64) -> Result<(), String> {
        let mut settings = self.settings.clone();
        settings.last_update_check_epoch = epoch;
        let saved = settings
            .save(&self.file)
            .map_err(|error| format!("The update check time could not be saved: {error}"));
        self.settings = settings;
        saved
    }

    /// Writes down the tag of the newer release a check found (empty for none).
    ///
    /// # Errors
    ///
    /// The file cannot be written; the message is for the log.
    pub fn set_known_update(&mut self, tag: String) -> Result<(), String> {
        let mut settings = self.settings.clone();
        settings.known_update_tag = tag;
        self.keep(settings)
    }

    /// Writes down the tag of the release whose line the player dismissed.
    ///
    /// # Errors
    ///
    /// The file cannot be written; the dismissal holds for this run all the same.
    pub fn set_dismissed_update(&mut self, tag: String) -> Result<(), String> {
        let mut settings = self.settings.clone();
        settings.dismissed_update_tag = tag;
        self.keep(settings)
    }

    fn keep(&mut self, settings: Settings) -> Result<(), String> {
        let saved = settings
            .save(&self.file)
            .map_err(|error| format!("The settings could not be saved: {error}"));
        self.settings = settings;
        saved
    }

    /// Keeps the folder the player chose for the games (`None`: the default one) and writes the
    /// file.
    ///
    /// # Errors
    ///
    /// The file cannot be written; the message is for the player. The choice holds for this run.
    pub fn set_shared_games_dir(&mut self, dir: Option<String>) -> Result<(), String> {
        let mut settings = self.settings.clone();
        settings.shared_games_dir = dir;
        let saved = settings
            .save(&self.file)
            .map_err(|error| format!("The folder could not be saved: {error}"));
        self.settings = settings;
        saved
    }

    /// The SoundFont file the player chose, if the setting names one and the file is there. A
    /// file that has vanished is the built-in choice again, as the engine plays it.
    pub fn chosen_soundfont(&self) -> Option<ChosenSoundFont> {
        let SoundFontChoice::File(name) = &self.settings.soundfont else {
            return None;
        };
        let path = self.soundfonts_dir.join(name);
        let meta = std::fs::metadata(&path)
            .ok()
            .filter(std::fs::Metadata::is_file)?;
        Some(ChosenSoundFont {
            name: name.clone(),
            path,
            bytes: meta.len(),
        })
    }

    /// The rows of the settings screen, as the settings are now.
    pub fn rows(&self) -> Vec<SettingsRow> {
        let chosen = self.chosen_soundfont();
        let mut choices = vec![RowChoice {
            label: "Choose a file",
            event: LauncherEvent::ChooseSoundFont,
            detail: None,
        }];
        if chosen.is_some() {
            choices.push(RowChoice {
                label: "Use the built-in one",
                event: LauncherEvent::UseBuiltinSoundFont,
                detail: Some("Soundfont: Built-in (microGM)"),
            });
        }
        let value = chosen.map_or_else(
            || BUILTIN_VALUE.to_owned(),
            |chosen| format!("{} ({})", chosen.name, size_label(chosen.bytes)),
        );
        vec![SettingsRow {
            label: "Soundfont",
            value,
            choices,
            tap: None,
        }]
    }

    /// Goes back to the SoundFont the app carries: the setting is saved, then the copy is
    /// deleted. The copy stays when the setting cannot be saved.
    ///
    /// # Errors
    ///
    /// The setting cannot be saved; the message is for the player.
    pub fn use_builtin(&mut self) -> Result<(), String> {
        let mut settings = self.settings.clone();
        let previous = std::mem::replace(&mut settings.soundfont, SoundFontChoice::Builtin);
        settings
            .save(&self.file)
            .map_err(|error| format!("The setting could not be saved: {error}"))?;
        self.settings = settings;
        if let SoundFontChoice::File(name) = previous {
            delete_copy(&self.soundfonts_dir, &name);
        }
        Ok(())
    }
}

/// What the Shared folder row says while the shared folder is off.
pub const SHARED_OFF_VALUE: &str = "Off, tap to allow";
/// What it says on a device older than Android 11.
pub const SHARED_OLD_ANDROID_VALUE: &str = "Needs Android 11 or newer";
/// What it says when the system names no external storage.
pub const SHARED_UNAVAILABLE_VALUE: &str = "Not available on this device";

/// The Shared folder row for `state`, or `None` where the build has no shared folder. Off is the
/// only state a tap does something in: it opens the system's page where access is allowed.
pub fn shared_folder_row(state: &SharedFolderState) -> Option<SettingsRow> {
    let (value, tap) = match state {
        SharedFolderState::Hidden => return None,
        SharedFolderState::NeedsAndroid11 => (SHARED_OLD_ANDROID_VALUE.to_owned(), None),
        SharedFolderState::Unavailable => (SHARED_UNAVAILABLE_VALUE.to_owned(), None),
        SharedFolderState::Off(_) => (
            SHARED_OFF_VALUE.to_owned(),
            Some(LauncherEvent::AllowSharedFolder),
        ),
        SharedFolderState::On(games) => (format!("On: {}", games.display()), None),
    };
    Some(SettingsRow {
        label: "Shared folder",
        value,
        choices: Vec::new(),
        tap,
    })
}

/// `bytes` for a row: "148.4 MB", "12 KB", "999 B".
fn size_label(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    match bytes {
        1_000_000.. => format!("{:.1} MB", bytes as f64 / 1e6),
        1_000.. => format!("{} KB", (bytes + 500) / 1_000),
        _ => format!("{bytes} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicU32, Ordering};
    use wolf_host::SoundFontChoice;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-preferences-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn store(&self) -> SettingsStore {
            SettingsStore::load(self.0.join("settings.ini"), self.0.join("Soundfonts"))
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_packaged_game_reads_its_file_between_the_manifests_defaults_and_locks() {
        use wolf_host::pack_config::{PackConfig, TargetPlatform};
        let temp = TempDir::new();
        let manifest = "preset = \"full\"\n[defaults]\nmaster_volume = 40\nse_volume = 30\n\
                        [platform.android.locked]\nbgm_volume = 10\n";
        let policy = PackConfig::parse(manifest).resolve(TargetPlatform::Android);
        let load = || {
            SettingsStore::load_with_policy(
                temp.0.join("settings.ini"),
                temp.0.join("Soundfonts"),
                &policy,
            )
        };
        // A new player starts from the manifest's defaults, under its locks.
        let fresh = load();
        assert_eq!(fresh.settings().master_volume, 40);
        assert_eq!(fresh.settings().se_volume, 30);
        assert_eq!(fresh.settings().bgm_volume, 10);
        // What the player saved wins over a default, never over a lock.
        temp.write("settings.ini", b"se_volume=55\nbgm_volume=90\n");
        let saved = load();
        assert_eq!(saved.settings().master_volume, 40);
        assert_eq!(saved.settings().se_volume, 55);
        assert_eq!(saved.settings().bgm_volume, 10, "the lock holds");
        // With no manifest the file reads as it always has.
        let unpackaged = SettingsStore::load_with_policy(
            temp.0.join("settings.ini"),
            temp.0.join("Soundfonts"),
            &SettingsPolicy::unpackaged(TargetPlatform::Android),
        );
        assert_eq!(unpackaged.settings(), temp.store().settings());
    }

    #[test]
    fn a_favorite_is_kept_in_the_file_and_toggles_back() {
        let temp = TempDir::new();
        let mut store = temp.store();
        assert_eq!(store.toggle_favorite("a-game"), Ok(true));
        assert!(temp.store().settings().is_favorite("a-game"));
        assert_eq!(store.toggle_favorite("a-game"), Ok(false));
        assert!(!temp.store().settings().is_favorite("a-game"));
    }

    #[test]
    fn the_settings_modal_cannot_drop_the_favorites() {
        let temp = TempDir::new();
        let mut store = temp.store();
        // The modal was opened before the star: its copy holds none.
        let stale = store.settings().clone();
        store.toggle_favorite("a-game").unwrap();
        let mut edited = stale;
        edited.ui_scale = wolf_host::settings::UiSize::Large.scale();
        store.save_settings(edited).unwrap();
        let again = temp.store();
        assert!(again.settings().is_favorite("a-game"));
        assert!((again.settings().ui_scale - 1.2).abs() < f32::EPSILON);
    }

    #[test]
    fn the_chosen_games_folder_is_kept_and_cleared_and_the_modal_cannot_drop_it() {
        let temp = TempDir::new();
        let mut store = temp.store();
        assert_eq!(store.settings().shared_games_dir, None);
        store
            .set_shared_games_dir(Some("/sd/Games".to_owned()))
            .unwrap();
        assert_eq!(
            temp.store().settings().shared_games_dir.as_deref(),
            Some("/sd/Games")
        );
        // The modal was opened before the choice: its copy holds none.
        store.save_settings(Settings::default()).unwrap();
        assert_eq!(
            temp.store().settings().shared_games_dir.as_deref(),
            Some("/sd/Games")
        );
        store.set_shared_games_dir(None).unwrap();
        assert_eq!(temp.store().settings().shared_games_dir, None);
    }

    fn labels(row: &SettingsRow) -> Vec<&'static str> {
        row.choices.iter().map(|choice| choice.label).collect()
    }

    #[test]
    fn a_new_install_uses_the_built_in_soundfont_and_offers_to_choose_a_file() {
        let temp = TempDir::new();
        let store = temp.store();
        assert_eq!(store.chosen_soundfont(), None);
        let rows = store.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "Soundfont");
        assert_eq!(rows[0].value, "Built-in (microGM)");
        assert_eq!(labels(&rows[0]), ["Choose a file"]);
        assert_eq!(rows[0].choices[0].event, LauncherEvent::ChooseSoundFont);
    }

    #[test]
    fn a_chosen_file_shows_its_name_and_size_and_offers_the_built_in_one() {
        let temp = TempDir::new();
        temp.write("settings.ini", b"soundfont=file:Piano.sf2\n");
        temp.write("Soundfonts/Piano.sf2", &vec![0; 2_600_000]);
        let store = temp.store();
        let chosen = store.chosen_soundfont().unwrap();
        assert_eq!(chosen.name, "Piano.sf2");
        assert_eq!(chosen.path, temp.0.join("Soundfonts/Piano.sf2"));
        assert_eq!(chosen.bytes, 2_600_000);
        let rows = store.rows();
        assert_eq!(rows[0].value, "Piano.sf2 (2.6 MB)");
        assert_eq!(labels(&rows[0]), ["Choose a file", "Use the built-in one"]);
        assert_eq!(rows[0].choices[1].event, LauncherEvent::UseBuiltinSoundFont);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size_label(0), "0 B");
        assert_eq!(size_label(999), "999 B");
        assert_eq!(size_label(12_345), "12 KB");
        assert_eq!(size_label(999_999), "1000 KB");
        assert_eq!(size_label(1_000_000), "1.0 MB");
        assert_eq!(size_label(148_398_306), "148.4 MB");
    }

    #[test]
    fn a_chosen_file_that_vanished_shows_the_built_in_one_again() {
        let temp = TempDir::new();
        temp.write("settings.ini", b"soundfont=file:Gone.sf2\n");
        let store = temp.store();
        assert_eq!(store.chosen_soundfont(), None);
        let rows = store.rows();
        assert_eq!(rows[0].value, "Built-in (microGM)");
        assert_eq!(labels(&rows[0]), ["Choose a file"]);
        // A folder of that name is no SoundFont either.
        std::fs::create_dir_all(temp.0.join("Soundfonts/Gone.sf2")).unwrap();
        assert_eq!(temp.store().chosen_soundfont(), None);
    }

    #[test]
    fn a_hostile_name_in_the_file_is_the_built_in_choice() {
        let temp = TempDir::new();
        temp.write("outside.sf2", b"x");
        temp.write("settings.ini", b"soundfont=file:../outside.sf2\n");
        assert_eq!(temp.store().chosen_soundfont(), None);
    }

    #[test]
    fn going_back_to_the_built_in_one_saves_it_and_deletes_the_copy() {
        let temp = TempDir::new();
        temp.write("settings.ini", b"soundfont=file:Piano.sf2\nfuture=1\n");
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        temp.write("Soundfonts/Other.sf2", b"sf2");
        let mut store = temp.store();
        store.use_builtin().unwrap();
        assert_eq!(store.chosen_soundfont(), None);
        assert_eq!(store.rows()[0].value, "Built-in (microGM)");
        assert!(!temp.0.join("Soundfonts/Piano.sf2").exists());
        assert!(
            temp.0.join("Soundfonts/Other.sf2").exists(),
            "only its own copy"
        );
        let saved = std::fs::read_to_string(temp.0.join("settings.ini")).unwrap();
        assert!(saved.contains("soundfont=builtin\n"), "{saved}");
        assert!(
            saved.ends_with("future=1\n"),
            "the unknown key is kept: {saved}"
        );
        // And the next start finds it so.
        assert_eq!(temp.store().settings().soundfont, SoundFontChoice::Builtin);
    }

    #[test]
    fn a_setting_that_cannot_be_saved_changes_nothing() {
        let temp = TempDir::new();
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        // The settings are read from a file, then the file's place is taken by a folder.
        temp.write("settings.ini", b"soundfont=file:Piano.sf2\n");
        let mut store = temp.store();
        std::fs::remove_file(temp.0.join("settings.ini")).unwrap();
        std::fs::create_dir_all(temp.0.join("settings.ini/inside")).unwrap();
        let why = store.use_builtin().unwrap_err();
        assert!(why.contains("could not be saved"), "{why}");
        assert!(
            temp.0.join("Soundfonts/Piano.sf2").exists(),
            "the copy stays"
        );
        assert_eq!(
            store.settings().soundfont,
            SoundFontChoice::File("Piano.sf2".into()),
            "the choice is as it was"
        );
    }

    #[test]
    fn settings_a_job_wrote_become_the_stores_and_survive_a_new_instance() {
        let temp = TempDir::new();
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        let mut store = temp.store();
        let chosen = Settings::parse("soundfont=file:Piano.sf2\n");
        chosen.save(&temp.0.join("settings.ini")).unwrap();
        store.set(chosen);
        assert_eq!(store.rows()[0].value, "Piano.sf2 (3 B)");
        assert_eq!(temp.store().rows()[0].value, "Piano.sf2 (3 B)");
    }

    #[test]
    fn the_shared_folder_row_has_one_text_per_state_and_only_off_acts_on_a_tap() {
        let games = PathBuf::from("/sd/EasyWolf/Games");
        assert_eq!(shared_folder_row(&SharedFolderState::Hidden), None);
        for (state, value, tap) in [
            (
                SharedFolderState::Off(games.clone()),
                "Off, tap to allow",
                Some(LauncherEvent::AllowSharedFolder),
            ),
            (
                SharedFolderState::On(games.clone()),
                "On: /sd/EasyWolf/Games",
                None,
            ),
            (
                SharedFolderState::NeedsAndroid11,
                "Needs Android 11 or newer",
                None,
            ),
            (
                SharedFolderState::Unavailable,
                "Not available on this device",
                None,
            ),
        ] {
            let row = shared_folder_row(&state).unwrap();
            assert_eq!(row.label, "Shared folder");
            assert_eq!(row.value, value);
            assert_eq!(row.tap, tap, "{state:?}");
            assert!(row.choices.is_empty(), "{state:?}: no dialog");
        }
    }

    #[test]
    fn the_answered_question_is_kept_in_the_file_and_nothing_else_changes() {
        let temp = TempDir::new();
        temp.write("Soundfonts/Piano.sf2", b"sf2");
        let mut store = temp.store();
        let chosen = Settings::parse("soundfont=file:Piano.sf2\n");
        chosen.save(&temp.0.join("settings.ini")).unwrap();
        store.set(chosen);
        assert!(!store.shared_folder_asked());
        store.set_shared_folder_asked().unwrap();
        assert!(store.shared_folder_asked());
        store.set_shared_folder_asked().unwrap();
        let again = temp.store();
        assert!(again.shared_folder_asked());
        assert_eq!(
            again.rows()[0].value,
            "Piano.sf2 (3 B)",
            "the choice is as it was"
        );
    }
}
