use super::*;
use pretty_assertions::assert_eq;
use wolf_render::test_font::{TEST_GLYPHS, synthetic_font_named, synthetic_font_with_tables};

/// An empty folder of fonts, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("ew-japanese-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn put(&self, file: &str, bytes: &[u8]) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn chosen(&self, system: &System) -> Option<String> {
        choose(std::slice::from_ref(&self.0), system.candidates)
            .map(|face| face.name().unwrap().to_owned())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A face with Japanese letters that names itself `name`.
fn face(name: &str) -> Vec<u8> {
    synthetic_font_named(name, name, "Face")
}

/// A font collection of the faces of `names`, as a `.ttc` holds them.
fn collection(names: &[&str]) -> Vec<u8> {
    let fonts: Vec<Vec<u8>> = names.iter().map(|name| face(name)).collect();
    let mut at = 12 + 4 * fonts.len();
    let mut out = b"ttcf\x00\x01\x00\x00".to_vec();
    out.extend(u32::try_from(fonts.len()).unwrap().to_be_bytes());
    for font in &fonts {
        out.extend(u32::try_from(at).unwrap().to_be_bytes());
        at += font.len().next_multiple_of(4);
    }
    for mut font in fonts {
        // Table offsets count from the start of the file.
        let start = u32::try_from(out.len()).unwrap();
        for table in 0..usize::from(u16::from_be_bytes([font[4], font[5]])) {
            let field = 12 + 16 * table + 8;
            let offset = u32::from_be_bytes(font[field..field + 4].try_into().unwrap()) + start;
            font[field..field + 4].copy_from_slice(&offset.to_be_bytes());
        }
        font.resize(font.len().next_multiple_of(4), 0);
        out.extend(font);
    }
    out
}

#[test]
fn every_file_of_every_system_is_found_by_the_face_it_asks_for() {
    for system in [WINDOWS, ANDROID, MACOS, LINUX] {
        for (at, candidate) in system.candidates.iter().enumerate() {
            let folder = Folder::new("every");
            let name = candidate.faces.first().copied().unwrap_or("Some Gothic");
            folder.put(candidate.file, &face(name));
            assert_eq!(folder.chosen(&system).as_deref(), Some(name), "{at}");
        }
    }
}

#[test]
fn the_japanese_face_of_a_cjk_collection_is_taken() {
    for (system, file) in [
        (ANDROID, "NotoSansCJK-Regular.ttc"),
        (LINUX, "opentype/noto/NotoSansCJK-Regular.ttc"),
    ] {
        let folder = Folder::new("cjk");
        folder.put(
            file,
            &collection(&["Noto Sans CJK KR", "Noto Sans CJK JP", "Noto Sans CJK SC"]),
        );
        assert_eq!(folder.chosen(&system).as_deref(), Some("Noto Sans CJK JP"));
    }
}

#[test]
fn windows_takes_the_full_width_faces_yu_gothic_first() {
    let folder = Folder::new("windows");
    folder.put("msgothic.ttc", &collection(&["MS UI Gothic", "MS Gothic"]));
    assert_eq!(folder.chosen(&WINDOWS).as_deref(), Some("MS Gothic"));
    folder.put("meiryo.ttc", &collection(&["Meiryo", "Meiryo UI"]));
    assert_eq!(folder.chosen(&WINDOWS).as_deref(), Some("Meiryo"));
    folder.put(
        "YuGothM.ttc",
        &collection(&["Yu Gothic UI Regular", "Yu Gothic Medium"]),
    );
    assert_eq!(folder.chosen(&WINDOWS).as_deref(), Some("Yu Gothic Medium"));
}

#[test]
fn a_file_without_the_wanted_face_or_japanese_letters_is_passed_over() {
    let folder = Folder::new("passed-over");
    folder.put(
        "NotoSansCJK-Regular.ttc",
        &collection(&["Noto Sans CJK SC"]),
    );
    let latin: Vec<_> = TEST_GLYPHS.into_iter().filter(|g| g.c.is_ascii()).collect();
    folder.put(
        "MTLmr3m.ttf",
        &synthetic_font_with_tables("Latin", &latin, 800, Vec::new()),
    );
    folder.put("NotoSansCJKjp-Regular.otf", b"not a font");
    assert_eq!(folder.chosen(&ANDROID), None);
    folder.put("DroidSansJapanese.ttf", &face("Droid Sans Japanese"));
    assert_eq!(
        folder.chosen(&ANDROID).as_deref(),
        Some("Droid Sans Japanese")
    );
}

#[test]
fn a_system_without_a_japanese_font_has_none() {
    let folder = Folder::new("none");
    for system in [WINDOWS, ANDROID, MACOS, LINUX] {
        assert_eq!(folder.chosen(&system), None);
    }
}
