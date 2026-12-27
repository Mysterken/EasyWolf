//! The look for a newer release on the shelf, against a stand-in for the network: no test asks
//! GitHub anything.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use wolf_host::update_check::{MAX_ANSWER_BYTES, UpdateStatus};
use wolf_host_ui::{ModalSpot, SettingsPresentation, SettingsTab};

use super::*;

const T: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

/// What the stand-in answers, how often it was asked and the pages opened.
struct Stand {
    answer: Arc<Mutex<Option<String>>>,
    asked: Arc<AtomicUsize>,
    opened: Rc<RefCell<Vec<String>>>,
}

impl Stand {
    fn answering(answer: Option<&str>) -> Self {
        Self {
            answer: Arc::new(Mutex::new(answer.map(str::to_owned))),
            asked: Arc::default(),
            opened: Rc::default(),
        }
    }

    fn set(&self, answer: Option<&str>) {
        *self.answer.lock().unwrap() = answer.map(str::to_owned);
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn releases(&self) -> Releases {
        let (answer, asked) = (Arc::clone(&self.answer), Arc::clone(&self.asked));
        let opened = Rc::clone(&self.opened);
        Releases {
            fetch: Arc::new(move || {
                asked.fetch_add(1, Ordering::SeqCst);
                answer.lock().unwrap().clone()
            }),
            open: Box::new(move |url| {
                opened.borrow_mut().push(url.to_owned());
                Ok(())
            }),
        }
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "easywolf-shelf-update-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store(root: &Path) -> SettingsStore {
    SettingsStore::new(root.join("settings.ini"))
}

fn shelf(root: &Path, stand: &Stand) -> Shelf {
    Shelf::new(
        disk_library(root.to_path_buf(), Rc::new(ContainerRegistry::default())),
        store(root),
    )
    .with_releases(stand.releases())
}

/// Lets the check that is under way finish.
fn finish(shelf: &mut Shelf) {
    for _ in 0..2000 {
        shelf.poll_updates();
        if !shelf.updates.is_running() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the check never finished");
}

fn auto(shelf: &mut Shelf, now: u64) {
    shelf.auto_check_updates(now);
    finish(shelf);
}

const NEWER: &str = r#"{"tag_name":"v99.0.0","html_url":"https://evil.example/x"}"#;
const LINE: &str = "EasyWolf 99.0.0 is available";

fn line(shelf: &Shelf) -> Option<String> {
    shelf.screen.update_line()
}

fn press_check(shelf: &mut Shelf) {
    let size = (1280, 4800);
    shelf.open_settings();
    shelf.session.open_tab(SettingsTab::System);
    shelf
        .session
        .set_presentation(SettingsPresentation::SideDrawer);
    shelf.session.compose(size.0, size.1, &HudStats::default());
    let at = shelf
        .session
        .modal_spot(size.0, size.1, ModalSpot::CheckUpdates)
        .unwrap();
    shelf.modal_press(at, size);
    shelf.modal_release(at, size);
}

#[test]
fn the_library_asks_once_a_day_and_remembers_what_it_learned() {
    let root = scratch("daily");
    let stand = Stand::answering(Some(NEWER));
    let mut first = shelf(&root, &stand);
    assert_eq!(line(&first), None);
    auto(&mut first, T);
    assert_eq!(stand.asked(), 1);
    assert_eq!(line(&first).as_deref(), Some(LINE));
    auto(&mut first, T + DAY - 1);
    assert_eq!(stand.asked(), 1);

    // The next start the same day asks nothing, and still names the version.
    let mut second = shelf(&root, &stand);
    assert_eq!(line(&second).as_deref(), Some(LINE));
    auto(&mut second, T + 5);
    assert_eq!(stand.asked(), 1);
    auto(&mut second, T + DAY);
    assert_eq!(stand.asked(), 2);
    assert_eq!(store(&root).load().last_update_check_epoch, T + DAY);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn turned_off_nothing_is_asked_but_the_button_still_asks() {
    let root = scratch("off");
    std::fs::write(
        root.join("settings.ini"),
        "auto_check_updates=0\nknown_update=v99.0.0\n",
    )
    .unwrap();
    let stand = Stand::answering(Some(NEWER));
    let mut shelf = shelf(&root, &stand);
    auto(&mut shelf, T);
    assert_eq!((stand.asked(), line(&shelf)), (0, None));
    press_check(&mut shelf);
    finish(&mut shelf);
    assert_eq!(stand.asked(), 1);
    assert_eq!(line(&shelf).as_deref(), Some(LINE));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_automatic_check_that_fails_says_nothing_and_a_pressed_one_says_so() {
    let root = scratch("fail");
    let stand = Stand::answering(None);
    let mut shelf = shelf(&root, &stand);
    auto(&mut shelf, T);
    assert_eq!(shelf.session.update_status(), &UpdateStatus::Unknown);
    assert_eq!(line(&shelf), None);
    assert!(!shelf.screen.has_message());
    press_check(&mut shelf);
    finish(&mut shelf);
    assert_eq!(shelf.session.update_status(), &UpdateStatus::Failed);
    assert_eq!(stand.asked(), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_bad_oversized_early_older_or_equal_answer_shows_no_line() {
    let current = wolf_host::update_check::APP_VERSION;
    let huge = format!(
        r#"{{"tag_name":"v99.0.0","body":"{}"}}"#,
        "x".repeat(MAX_ANSWER_BYTES)
    );
    let equal = format!(r#"{{"tag_name":"v{current}"}}"#);
    for (name, answer) in [
        ("text", "<html>no</html>"),
        ("cut", r#"{"tag_name":"v99.0.0""#),
        ("huge", huge.as_str()),
        ("early", r#"{"tag_name":"v99.0.0-rc.1"}"#),
        ("older", r#"{"tag_name":"v0.0.1"}"#),
        ("equal", equal.as_str()),
    ] {
        let root = scratch(name);
        let stand = Stand::answering(Some(answer));
        let mut shelf = shelf(&root, &stand);
        auto(&mut shelf, T);
        assert_eq!(line(&shelf), None, "{name}");
        assert!(!shelf.screen.has_message(), "{name}");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn a_dismissed_version_stays_away_and_a_later_one_shows() {
    let root = scratch("dismiss");
    let stand = Stand::answering(Some(NEWER));
    let mut first = shelf(&root, &stand);
    auto(&mut first, T);
    first.handle(LauncherUiEvent::DismissUpdate);
    assert_eq!(line(&first), None);
    assert_eq!(store(&root).load().dismissed_update_tag, "v99.0.0");

    // An edit in the settings does not bring it back.
    press_check(&mut first);
    finish(&mut first);
    first.session.close();
    first.flush_settings();
    assert_eq!(line(&first), None);

    let mut second = shelf(&root, &stand);
    auto(&mut second, T + DAY);
    assert_eq!(line(&second), None);
    stand.set(Some(r#"{"tag_name":"v99.1.0"}"#));
    auto(&mut second, T + 2 * DAY);
    assert_eq!(
        line(&second).as_deref(),
        Some("EasyWolf 99.1.0 is available")
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_setting_changed_after_the_check_keeps_what_the_check_wrote() {
    let root = scratch("keep");
    let stand = Stand::answering(Some(NEWER));
    let mut shelf = shelf(&root, &stand);
    shelf.open_settings();
    auto(&mut shelf, T);
    let mut edited = shelf.session.settings().clone();
    edited.haptics = !edited.haptics;
    shelf.session.adopt(edited);
    shelf.store_settings();
    let kept = store(&root).load();
    assert_eq!(kept.last_update_check_epoch, T);
    assert_eq!(kept.known_update_tag, "v99.0.0");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn view_opens_the_projects_release_page_and_never_an_address_of_the_answer() {
    let root = scratch("view");
    let stand = Stand::answering(Some(NEWER));
    let mut shelf = shelf(&root, &stand);
    auto(&mut shelf, T);
    shelf.handle(LauncherUiEvent::ViewUpdate);
    assert_eq!(
        *stand.opened.borrow(),
        ["https://github.com/mysterken/EasyWolf/releases/tag/v99.0.0"]
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_slow_network_holds_up_nothing() {
    let root = scratch("slow");
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let mut shelf = shelf(&root, &Stand::answering(None));
    shelf = shelf.with_releases(Releases {
        fetch: Arc::new(move || {
            wait.lock().unwrap().recv().ok()?;
            Some(NEWER.to_owned())
        }),
        open: Box::new(|_| Ok(())),
    });
    let began = std::time::Instant::now();
    shelf.auto_check_updates(T);
    assert!(!shelf.poll_updates());
    let mut buffer = vec![0; 1280 * 720];
    shelf.render(&mut buffer, 1280, 720);
    assert_eq!(shelf.pump(), None);
    assert!(began.elapsed() < Duration::from_secs(5));
    assert_eq!(line(&shelf), None);
    go.send(()).unwrap();
    finish(&mut shelf);
    assert_eq!(line(&shelf).as_deref(), Some(LINE));
    let _ = std::fs::remove_dir_all(root);
}
