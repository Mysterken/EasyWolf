//! Reading saved variables without loading the save (command 221).
//!
//! Game.exe opens the save file named by the command, and reads one
//! variable from the variables stored in it (numbers, the original
//! strings). A file that is missing reads as 0 or `""`. The engine writes no
//! save files yet; a host that can read them installs a [`SaveFiles`].

use std::fmt;
use std::rc::Rc;

/// The file 221 reads when no file name is given: slot `n` is
/// `Save/SaveData<nn>.sav`.
pub const DEFAULT_SAVE_PATH: &str = "Save/SaveData";

/// Save files the host can read.
pub trait SaveFiles {
    /// The number variable `var` (a variable reference, as in the event)
    /// stored in `file`; `None` when there is no such file.
    fn int(&self, file: &str, var: i32) -> Option<i32>;
    /// The string variable `var` stored in `file`; `None` when there is no
    /// such file.
    fn string(&self, file: &str, var: i32) -> Option<String>;
}

/// The host's [`SaveFiles`], if it installed one; without one, every save
/// file is missing. It holds no game state, so any two compare equal.
#[derive(Clone, Default)]
pub struct Saves(Option<Rc<dyn SaveFiles>>);

impl Saves {
    pub fn new(files: Rc<dyn SaveFiles>) -> Self {
        Self(Some(files))
    }

    /// Number variable `var` of the save file for `slot` and `path`
    /// ([`save_file_name`]). A negative slot, a missing file, and the self
    /// variables of map events (`1100000+`) and common events
    /// (`1600000+`) read as 0.
    pub fn int(&self, slot: i32, path: &str, var: i32) -> i32 {
        if is_map_self(var) || is_common_self(var) {
            return 0;
        }
        save_file_name(slot, path)
            .and_then(|file| self.0.as_ref()?.int(&file, var))
            .unwrap_or(0)
    }

    /// String variable `var` of the save file for `slot` and `path`. A
    /// negative slot (Game.exe also shows an error), a missing file, and
    /// the common self variables read as `""`.
    pub fn string(&self, slot: i32, path: &str, var: i32) -> String {
        if is_common_self(var) {
            return String::new();
        }
        save_file_name(slot, path)
            .and_then(|file| self.0.as_ref()?.string(&file, var))
            .unwrap_or_default()
    }
}

impl fmt::Debug for Saves {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Saves(installed)"
        } else {
            "Saves(none)"
        })
    }
}

impl PartialEq for Saves {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Saves {}

/// The save file Game.exe opens for `slot`: `path` itself for slot 0,
/// `path` and the slot as two digits plus `.sav` above (`"%s%.2i.sav"`); `None` for a negative slot. Game.exe compares the names
/// in lower case.
pub fn save_file_name(slot: i32, path: &str) -> Option<String> {
    match slot {
        ..0 => None,
        0 => Some(path.to_owned()),
        n => Some(format!("{path}{n:02}.sav")),
    }
}

fn is_map_self(var: i32) -> bool {
    (1_100_000..1_200_000).contains(&var)
}

fn is_common_self(var: i32) -> bool {
    (1_600_000..1_700_000).contains(&var)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// `Save/System.sav`, where every number is 4 and every string "Hero".
    struct OneFile;

    impl SaveFiles for OneFile {
        fn int(&self, file: &str, _var: i32) -> Option<i32> {
            (file == "Save/System.sav").then_some(4)
        }

        fn string(&self, file: &str, _var: i32) -> Option<String> {
            (file == "Save/System.sav").then(|| "Hero".into())
        }
    }

    #[test]
    fn file_names_follow_the_slot() {
        assert_eq!(
            save_file_name(0, "Save/System.sav").as_deref(),
            Some("Save/System.sav")
        );
        assert_eq!(
            save_file_name(1, DEFAULT_SAVE_PATH).as_deref(),
            Some("Save/SaveData01.sav")
        );
        assert_eq!(
            save_file_name(123, DEFAULT_SAVE_PATH).as_deref(),
            Some("Save/SaveData123.sav")
        );
        assert_eq!(save_file_name(-1, DEFAULT_SAVE_PATH), None);
    }

    #[test]
    fn missing_files_read_as_zero_and_empty() {
        let saves = Saves::default();
        assert_eq!(saves.int(0, "Save/System.sav", 2_000_000), 0);
        assert_eq!(saves.string(0, "Save/System.sav", 3_000_000), "");
        let saves = Saves::new(Rc::new(OneFile));
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 2_000_000), 0);
    }

    #[test]
    fn present_files_are_read() {
        let saves = Saves::new(Rc::new(OneFile));
        assert_eq!(saves.int(0, "Save/System.sav", 2_000_000), 4);
        assert_eq!(saves.string(0, "Save/System.sav", 3_000_000), "Hero");
        // Self variables are never read from the file.
        assert_eq!(saves.int(0, "Save/System.sav", 1_100_000), 0);
        assert_eq!(saves.int(0, "Save/System.sav", 1_600_000), 0);
        assert_eq!(saves.string(0, "Save/System.sav", 1_600_005), "");
        assert_eq!(saves.int(-1, "Save/System.sav", 2_000_000), 0);
    }
}
