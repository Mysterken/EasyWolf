//! The app over a real library holding two games of one suggested name.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use pretty_assertions::{assert_eq, assert_ne};
use wolf_host::library::test_support::namesakes;

use super::*;

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-android-identities-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn app(&self) -> MobileApp {
        let library = crate::library::DiskLibrary {
            location: Box::new(crate::location::AppFolders::new(Some(self.0.clone()))),
            key_file: None,
            legacy: None,
            paths: Some(wolf_host::library::LibraryPaths::in_root(
                &self.0.join("internal"),
            )),
            with_audio: false,
            registry: Rc::default(),
            platform: Rc::new(wolf_host::library::SilentPlatform),
            patches: None,
        };
        let mut app = MobileApp::launcher(Box::new(library));
        app.set_settings(
            self.0.join("internal/settings.ini"),
            self.0.join("Soundfonts"),
        );
        app.on_resize(PhysicalSize::new(W, H));
        app
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn slugs(app: &MobileApp) -> Vec<String> {
    let scene = app.scene().unwrap();
    scene.games().iter().map(|game| game.slug.clone()).collect()
}

#[test]
fn two_games_of_one_name_each_keep_the_star_they_shared() {
    let root = Root::new();
    namesakes(&root.0.join("Games"));
    root.write("internal/settings.ini", b"favorite=game\n");
    let app = root.app();
    let slugs = slugs(&app);
    assert_eq!(slugs.len(), 2);
    assert_ne!(slugs[0], slugs[1]);
    let favorites = &app.settings.as_ref().unwrap().settings().favorites;
    assert!(
        slugs.iter().all(|slug| favorites.contains(slug)),
        "{favorites:?}"
    );
}
