//! The web player's side of the diagnostics: the panic hook that keeps a crash report in the
//! browser's storage, and the "Export Logs" download of `easywolf.log`.
//!
//! The text is [`wolf_host::session_log`] and [`wolf_host::crash_report`]; this module only
//! chooses where it goes. A page cannot write a file by itself, so an export is a download of a
//! text blob, and a crash report is kept in `localStorage` for the next load to put at the top of
//! the next export (the page that crashed cannot be asked anything).

use wolf_text::tr;
use std::sync::Arc;

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Blob, BlobPropertyBag, Document, HtmlAnchorElement, Url};
use wolf_host::crash_report::{self, CrashSink};
use wolf_host::session_log::{self, ExportHeader};

/// The name of the downloaded log.
pub const LOG_FILE: &str = "easywolf.log";

/// Where a crash report waits in `localStorage` for the next export.
pub const CRASH_KEY: &str = "easywolf:crash";

fn header(game: Option<String>) -> ExportHeader {
    let platform = web_sys::window()
        .and_then(|window| window.navigator().user_agent().ok())
        .unwrap_or_else(|| "web".to_owned());
    #[allow(clippy::cast_possible_truncation)]
    let unix = (js_sys::Date::now() / 1000.0) as i64;
    ExportHeader {
        app: format!("EasyWolf {} (web)", env!("CARGO_PKG_VERSION")),
        platform,
        game,
        exported_at: Some(format!(
            "{} UTC",
            wolf_host::calendar::Civil::from_unix(unix, 0).date_and_minute()
        )),
    }
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// Installs the panic hook: a report goes to the console and to `localStorage` ([`CRASH_KEY`]).
pub fn install_panic_hook() {
    let sink: Arc<CrashSink> = Arc::new(|text: &str| {
        web_sys::console::error_1(&JsValue::from_str(text));
        if let Some(storage) = local_storage() {
            // A full storage costs the stored copy only: the console has it.
            let _ = storage.set_item(CRASH_KEY, text);
        }
    });
    // A page has no user name to hide: its paths are the server's.
    crash_report::install_panic_hook(header(None), Vec::new(), sink);
}

/// The text of the download: the log, with the crash of the last load on top.
pub fn export_text(game: Option<String>) -> String {
    let previous = local_storage().and_then(|storage| {
        let text = storage.get_item(CRASH_KEY).ok().flatten();
        // Taken once: the next export does not repeat it.
        let _ = storage.remove_item(CRASH_KEY);
        text
    });
    session_log::export_text(&header(game), previous.as_deref(), &[])
}

/// Hands `text` to the browser as a download named [`LOG_FILE`].
///
/// # Errors
///
/// The browser refused to make the blob or the link.
pub fn download(document: &Document, text: &str) -> Result<(), JsValue> {
    download_as(document, LOG_FILE, text)
}

/// The name of the download a copy of the developer panel becomes when the clipboard is refused.
pub const HUD_FILE: &str = "easywolf-hud.txt";
/// The name of the download of a copied report.
pub const REPORT_FILE: &str = "easywolf-hud-report.txt";

/// Hands `text` to the browser as a download named `name`.
///
/// # Errors
///
/// The browser refused to make the blob or the link.
pub fn download_as(document: &Document, name: &str, text: &str) -> Result<(), JsValue> {
    let parts = js_sys::Array::of1(&JsValue::from_str(text));
    let options = BlobPropertyBag::new();
    options.set_type("text/plain;charset=utf-8");
    let blob = Blob::new_with_str_sequence_and_options(&parts, &options)?;
    let url = Url::create_object_url_with_blob(&blob)?;
    let anchor: HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
    anchor.set_href(&url);
    anchor.set_download(name);
    anchor.set_hidden(true);
    let body = document.body().ok_or("the page has no body")?;
    body.append_child(&anchor)?;
    anchor.click();
    body.remove_child(&anchor)?;
    // The download has started by now; the blob is not needed.
    Url::revoke_object_url(&url)
}

/// What "Export Logs" does on the page: downloads the log and returns the line the settings show.
pub fn export_logs(document: &Document, game: Option<String>) -> String {
    match download(document, &export_text(game)) {
        Ok(()) => tr::messages_downloaded(LOG_FILE),
        Err(_) => tr::messages_could_not_start_the_download().to_owned(),
    }
}

/// Starts `navigator.clipboard.writeText(text)`; false when the page has no clipboard or the call
/// threw. The browser answers later: a refusal then becomes the download `file`.
fn write_clipboard(document: &Document, text: &str, file: &'static str) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let navigator = JsValue::from(window.navigator());
    let Ok(clipboard) = js_sys::Reflect::get(&navigator, &JsValue::from_str("clipboard")) else {
        return false;
    };
    if clipboard.is_undefined() || clipboard.is_null() {
        return false;
    }
    let Ok(write) = js_sys::Reflect::get(&clipboard, &JsValue::from_str("writeText"))
        .and_then(|write| write.dyn_into::<js_sys::Function>())
    else {
        return false;
    };
    let Ok(promise) = write.call1(&clipboard, &JsValue::from_str(text)) else {
        return false;
    };
    if let Ok(promise) = promise.dyn_into::<js_sys::Promise>() {
        let document = document.clone();
        let text = text.to_owned();
        let refused = wasm_bindgen::closure::Closure::once(move |_: JsValue| {
            let _ = download_as(&document, file, &text);
        });
        let _ = promise.catch(&refused);
        refused.forget();
    }
    true
}

/// What the developer panel's copy buttons do on the page: the clipboard, or a download when the
/// browser has none or refuses it. Returns the word for the chip.
pub fn copy_text(document: &Document, text: &str, report: bool) -> &'static str {
    let file = if report { REPORT_FILE } else { HUD_FILE };
    if write_clipboard(document, text, file) {
        return "Copied";
    }
    match download_as(document, file, text) {
        Ok(()) => "Saved",
        Err(_) => "Failed",
    }
}
