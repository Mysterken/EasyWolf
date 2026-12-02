//! The web / PWA package: the web player's files from `easywolf-web.zip`, the game as a
//! `game.zip` of stored (uncompressed) entries for HTTP Range streaming, a patched
//! `manifest.webmanifest` and an `index.html` that boots `game.zip` by itself. A creator's
//! manifest ([`WebPackMeta`]) also sets the page's description, link-preview and search tags, its
//! theme colors and a splash image the page shows until the engine has drawn its first frame.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::compress::{self, CompressProfile};
use crate::discovery::{Game, IconKind, PACK_CONFIG_FILE};
use crate::error::{PackError, Result};
use crate::icon;
use crate::zip::{EntryOptions, ZipArchive, ZipWriter};

/// The name of the game archive the page boots.
pub const GAME_ZIP: &str = "game.zip";
/// The `name` of the meta tag the page reads when `?stream=` is absent.
pub const AUTOBOOT_META: &str = "easywolf-autoboot";

/// Escapes `text` for HTML text and attribute values.
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// The `name` of the meta tags the page reads for its splash image.
pub const SPLASH_META: &str = "easywolf-splash";
/// The `name` of the meta tag that holds the splash's background color.
pub const SPLASH_BG_META: &str = "easywolf-splash-bg";
/// The `name` of the meta tag that holds the splash's minimum display time, in milliseconds.
pub const SPLASH_MS_META: &str = "easywolf-splash-ms";
/// The `name` of the meta tag with the creator's title, which the page keeps over the game's own.
pub const TITLE_META: &str = "easywolf-title";
/// The `name` of the meta tag with the creator's description, which the page keeps.
pub const DESCRIPTION_META: &str = "easywolf-description";
/// The `name` of the meta tag with the creator's links, a JSON array of `{label, url}`.
pub const LINKS_META: &str = "easywolf-links";
/// The splash image the package holds next to `index.html`.
pub const SPLASH_FILE: &str = "splash.png";
/// The splash background when the creator names none.
pub const DEFAULT_SPLASH_BACKGROUND: &str = "#08090c";
/// The longest splash time the page honours, in milliseconds.
pub const MAX_SPLASH_MS: u32 = 5000;
/// The most creator links kept.
const MAX_LINKS: usize = 8;
/// The `id` of the page's JSON-LD `<script>`.
const SCHEMA_ID: &str = "easywolf-game-schema";

/// What a creator's manifest says of the web page. The default changes nothing of what the
/// package did before: the game's title, the player's own tags and colors, no splash.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebPackMeta {
    /// The page's title (`<title>`, `og:title`, `twitter:title`, the PWA's names, JSON-LD `name`),
    /// instead of the game's own.
    pub title: Option<String>,
    /// The description (`description`, `og:description`, `twitter:description`, the PWA's and
    /// JSON-LD `description`).
    pub description: Option<String>,
    /// The author (`<meta name="author">` and JSON-LD `author`).
    pub author: Option<String>,
    /// The `theme-color` (`#RRGGBB`) of the page and the PWA.
    pub theme_color: Option<String>,
    /// The PWA's `background_color`, and the splash's background (`#RRGGBB`).
    pub background_color: Option<String>,
    /// The splash image, written as [`SPLASH_FILE`] next to `index.html`.
    pub splash_bytes: Option<Vec<u8>>,
    /// How long the splash shows at least, in milliseconds (at most [`MAX_SPLASH_MS`]).
    pub splash_duration_ms: u32,
    /// The creator's links as `(label, url)`: those that are `http://` or `https://` are kept, up
    /// to eight, in a meta tag for the page's footer and Settings to read.
    pub links: Vec<(String, String)>,
}

/// `text` when it holds something besides whitespace, trimmed.
fn non_blank(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

/// `color` as lowercase `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`; `None` for anything else, so
/// that nothing but a color reaches a style or a tag.
fn clean_color(color: &Option<String>) -> Option<String> {
    let text = non_blank(color)?;
    let digits = text.strip_prefix('#')?;
    (matches!(digits.len(), 3 | 4 | 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

/// The links of `meta` as the JSON of [`LINKS_META`]; `None` when none is usable.
fn links_json(links: &[(String, String)]) -> Option<String> {
    let kept: Vec<serde_json::Value> = links
        .iter()
        .filter_map(|(label, url)| {
            let url = url.trim();
            let lower = url.to_ascii_lowercase();
            let web = lower.starts_with("https://") || lower.starts_with("http://");
            let label: String = label.trim().chars().take(32).collect();
            (web && !label.is_empty()
                && !url.contains(|c: char| c.is_whitespace() || c.is_control()))
            .then(|| serde_json::json!({ "label": label, "url": url }))
        })
        .take(MAX_LINKS)
        .collect();
    (!kept.is_empty()).then(|| serde_json::Value::Array(kept).to_string())
}

/// Where the tag that starts at `start` (a `<`) ends, just after its `>`: a `>` inside a quoted
/// value does not end it.
fn tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, ch) in html[start..].char_indices() {
        match (quote, ch) {
            (None, '"' | '\'') => quote = Some(ch),
            (Some(open), _) if open == ch => quote = None,
            (None, '>') => return Some(start + offset + 1),
            _ => {}
        }
    }
    None
}

/// The `(start, end)` of every `<meta ...>` tag of `html`, with the tag lowercased. A tag inside
/// an HTML comment (the page's own notes quote some) is no tag.
fn meta_tags(html: &str) -> Vec<(usize, usize, String)> {
    let lower = html.to_ascii_lowercase();
    let mut tags = Vec::new();
    let mut at = 0;
    while let Some(start) = lower[at..].find("<meta").map(|found| at + found) {
        // The last comment opened before the tag decides whether the tag is in it.
        let in_comment = lower[..start]
            .rfind("<!--")
            .is_some_and(|open| !lower[open..start].contains("-->"));
        let Some(end) = tag_end(html, start) else {
            break;
        };
        if !in_comment {
            tags.push((start, end, lower[start..end].to_string()));
        }
        at = end;
    }
    tags
}

/// Whether the lowercased tag `tag` has the attribute `attribute` set to `value`.
fn has_attribute(tag: &str, attribute: &str, value: &str) -> bool {
    [
        format!("{attribute}=\"{value}\""),
        format!("{attribute}='{value}'"),
    ]
    .iter()
    .any(|pattern| tag.contains(pattern.as_str()))
}

/// Removes every `<meta name="...">` tag of `html` whose name is one of `names`, with the line
/// break that ends its line.
fn without_metas(html: &str, names: &[&str]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    for (start, end, tag) in meta_tags(html) {
        if !names.iter().any(|name| has_attribute(&tag, "name", name)) {
            continue;
        }
        out.push_str(&html[at..start]);
        at = end;
        if html[at..].starts_with("\r\n") {
            at += 2;
        } else if html[at..].starts_with('\n') {
            at += 1;
        }
    }
    out.push_str(&html[at..]);
    out
}

/// Where new head content goes: before `</head>`, else before `<body`, else the start.
fn head_end(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    lower
        .find("</head>")
        .or_else(|| lower.find("<body"))
        .unwrap_or(0)
}

/// Sets the `content` of the meta tag whose `key.0` attribute is `key.1` to `content` (escaped),
/// adding the tag at the end of the head when the page has none.
fn set_meta(html: &mut String, key: (&str, &str), content: &str) {
    let tag = format!(
        "<meta {}=\"{}\" content=\"{}\">",
        key.0,
        key.1,
        escape_html(content)
    );
    let found = meta_tags(html)
        .into_iter()
        .find(|(_, _, lower)| has_attribute(lower, key.0, &key.1.to_ascii_lowercase()));
    match found {
        Some((start, end, _)) => html.replace_range(start..end, &tag),
        None => {
            let at = head_end(html);
            html.insert_str(at, &format!("{tag}\n"));
        }
    }
}

/// The JSON-LD of the page with the creator's `name`, `description` and `author`, as the text
/// of its `<script>`: a `<`, `>` or `&` of a value cannot close the tag.
fn schema_text(existing: Option<&str>, title: Option<&str>, meta: &WebPackMeta) -> String {
    let mut value = existing
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| {
            serde_json::json!({
                "@context": "https://schema.org",
                "@type": "VideoGame",
                "gamePlatform": "Web Browser",
                "applicationCategory": "Game",
                "operatingSystem": "Any",
            })
        });
    if let Some(object) = value.as_object_mut() {
        for (key, text) in [
            ("name", title),
            ("description", non_blank(&meta.description)),
            ("author", non_blank(&meta.author)),
        ] {
            if let Some(text) = text {
                object.insert(key.into(), text.into());
            }
        }
    }
    serde_json::to_string_pretty(&value)
        .unwrap_or_default()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

/// Sets `name`, `description` and `author` in the page's JSON-LD `<script>`, adding the script
/// when the page has none.
fn patch_schema(html: &mut String, title: Option<&str>, meta: &WebPackMeta) {
    let lower = html.to_ascii_lowercase();
    let marker = format!("id=\"{SCHEMA_ID}\"");
    let body = lower.find(&marker).and_then(|at| {
        let open = lower[..at].rfind("<script")?;
        let start = tag_end(html, open)?;
        let end = start + lower[start..].find("</script>")?;
        Some(start..end)
    });
    match body {
        Some(range) => {
            let text = schema_text(Some(&html[range.clone()]), title, meta);
            html.replace_range(range, &format!("\n{text}\n  "));
        }
        None => {
            let text = schema_text(None, title, meta);
            let script = format!(
                "<script id=\"{SCHEMA_ID}\" type=\"application/ld+json\">\n{text}\n</script>\n"
            );
            let at = head_end(html);
            html.insert_str(at, &script);
        }
    }
}

/// `html` with `<title>` set to `title` and `<meta name="easywolf-autoboot" content="game.zip">`
/// in the head (an earlier such tag is replaced).
#[must_use]
pub fn patch_index_html(html: &str, title: &str) -> String {
    patch_index_html_with(html, title, &WebPackMeta::default())
}

/// [`patch_index_html`] and what `meta` says: `og:title` / `twitter:title` / JSON-LD `name` when
/// it names a title; the description, author and theme-color tags when it gives them; the
/// splash tags ([`SPLASH_META`], [`SPLASH_BG_META`], [`SPLASH_MS_META`]) when it holds a splash
/// image; the creator's title, description and links for the page's script to keep. Every value
/// is escaped for its place (HTML attribute, JSON); patching a patched page changes nothing more.
#[must_use]
pub fn patch_index_html_with(html: &str, title: &str, meta: &WebPackMeta) -> String {
    // What an earlier patch wrote and this one does not write again goes; what it writes again is
    // replaced where it stands, so that a patched page patches to itself.
    let links = links_json(&meta.links);
    let splash = meta.splash_bytes.is_some();
    let stale: Vec<&str> = [
        (AUTOBOOT_META, false),
        (SPLASH_META, splash),
        (SPLASH_BG_META, splash),
        (SPLASH_MS_META, splash),
        (TITLE_META, non_blank(&meta.title).is_some()),
        (DESCRIPTION_META, non_blank(&meta.description).is_some()),
        (LINKS_META, links.is_some()),
    ]
    .into_iter()
    .filter_map(|(name, written)| (!written).then_some(name))
    .collect();
    let html = without_metas(html, &stale);
    let meta_title = non_blank(&meta.title);
    let escaped = escape_html(title);
    let lower = html.to_ascii_lowercase();

    let mut out = html.clone();
    let title_tag = format!("<title>{escaped}</title>");
    match (lower.find("<title"), lower.find("</title>")) {
        (Some(open), Some(close)) if open < close => {
            out.replace_range(open..close + "</title>".len(), &title_tag);
        }
        _ => {
            let at = head_end(&out);
            out.insert_str(at, &format!("{title_tag}\n"));
        }
    }
    let mut tags: Vec<((&str, &str), &str)> = Vec::new();
    if let Some(text) = meta_title {
        tags.extend([
            (("property", "og:title"), text),
            (("name", "twitter:title"), text),
            (("name", TITLE_META), text),
        ]);
    }
    if let Some(text) = non_blank(&meta.description) {
        tags.extend([
            (("name", "description"), text),
            (("property", "og:description"), text),
            (("name", "twitter:description"), text),
            (("name", DESCRIPTION_META), text),
        ]);
    }
    if let Some(text) = non_blank(&meta.author) {
        tags.push((("name", "author"), text));
    }
    let theme = clean_color(&meta.theme_color);
    if let Some(color) = &theme {
        tags.push((("name", "theme-color"), color));
    }
    for (key, content) in tags {
        set_meta(&mut out, key, content);
    }
    if meta_title.is_some()
        || non_blank(&meta.description).is_some()
        || non_blank(&meta.author).is_some()
    {
        patch_schema(&mut out, meta_title, meta);
    }
    if let Some(links) = &links {
        set_meta(&mut out, ("name", LINKS_META), links);
    }
    if splash {
        let background = clean_color(&meta.background_color)
            .unwrap_or_else(|| DEFAULT_SPLASH_BACKGROUND.to_string());
        let duration = meta.splash_duration_ms.min(MAX_SPLASH_MS).to_string();
        set_meta(&mut out, ("name", SPLASH_META), SPLASH_FILE);
        set_meta(&mut out, ("name", SPLASH_BG_META), &background);
        set_meta(&mut out, ("name", SPLASH_MS_META), &duration);
    }
    let autoboot = format!("<meta name=\"{AUTOBOOT_META}\" content=\"{GAME_ZIP}\">");
    let at = head_end(&out);
    out.insert_str(at, &format!("{autoboot}\n"));
    out
}

/// `manifest.webmanifest` with `name` and `short_name` set to `title`.
///
/// # Errors
/// [`PackError::Malformed`] when `json` is not a JSON object.
pub fn patch_manifest_json(json: &str, title: &str) -> Result<String> {
    patch_manifest_json_with(json, title, &WebPackMeta::default())
}

/// [`patch_manifest_json`] and the `description`, `theme_color` and `background_color` of `meta`
/// when it gives them.
///
/// # Errors
/// As [`patch_manifest_json`].
pub fn patch_manifest_json_with(json: &str, title: &str, meta: &WebPackMeta) -> Result<String> {
    let mut value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| PackError::malformed("manifest.webmanifest", error.to_string()))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| PackError::malformed("manifest.webmanifest", "not a JSON object"))?;
    object.insert("name".into(), title.into());
    object.insert("short_name".into(), title.into());
    if let Some(text) = non_blank(&meta.description) {
        object.insert("description".into(), text.into());
    }
    if let Some(color) = clean_color(&meta.theme_color) {
        object.insert("theme_color".into(), color.into());
    }
    if let Some(color) = clean_color(&meta.background_color) {
        object.insert("background_color".into(), color.into());
    }
    let mut text = serde_json::to_string_pretty(&value)
        .map_err(|error| PackError::malformed("manifest.webmanifest", error.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Writes the game archive: `Data/...` and the game's `.wolf` archives, `Game.ini` and the
/// creator's `easywolf.toml` (when there is one) at the root, every entry stored (so Range requests read single entries) with UTF-8 names.
///
/// # Errors
/// I/O errors, and [`PackError::Unsupported`] for more than 65 534 files or 4 GiB.
pub fn write_game_zip<W: Write>(game: &Game, out: W) -> Result<W> {
    write_game_zip_with_compress(game, out, CompressProfile::None)
}

/// [`write_game_zip`] with the PNGs stored as `profile` optimizes them (the game's own files are
/// only read).
///
/// # Errors
/// As [`write_game_zip`].
pub fn write_game_zip_with_compress<W: Write>(
    game: &Game,
    out: W,
    profile: CompressProfile,
) -> Result<W> {
    let mut writer = ZipWriter::new(out);
    writer.add("Game.ini", &game.game_ini_bytes()?, EntryOptions::stored(1))?;
    if let Some(bytes) = game.pack_config_bytes()? {
        writer.add(PACK_CONFIG_FILE, &bytes, EntryOptions::stored(1))?;
    }
    let mut files = game.data_files()?;
    files.extend(game.archive_files());
    files.sort_by(|a, b| a.path.cmp(&b.path));
    for file in files {
        let data = fs::read(&file.source).map_err(|source| PackError::io(&file.source, source))?;
        let data = compress::optimize_asset_bytes(&file.path, &data, profile);
        writer.add(&file.path, &data, EntryOptions::stored(1))?;
    }
    if let Some((path, bytes)) = game.version_record()? {
        writer.add(&path, &bytes, EntryOptions::stored(1))?;
    }
    writer.finish()
}

/// A path out of the template archive that is safe to create under the output folder.
fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split('/').filter(|part| !part.is_empty()) {
        if part == ".." || part == "." || part.contains(['\\', ':', '\0']) {
            return None;
        }
        path.push(part);
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

/// Builds `<out_dir>/<title>-web/` from the template `easywolf-web.zip` and the game; returns
/// that folder. An earlier folder of the name is replaced.
///
/// # Errors
/// [`PackError::Malformed`] for a template without an `index.html`, I/O and image errors.
pub fn assemble_web(game: &Game, template: &[u8], out_dir: &Path) -> Result<PathBuf> {
    assemble_web_with_compress(game, template, out_dir, CompressProfile::None)
}

/// [`assemble_web`] with the PNGs of `game.zip` optimized as `profile` says.
///
/// # Errors
/// As [`assemble_web`].
pub fn assemble_web_with_compress(
    game: &Game,
    template: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
) -> Result<PathBuf> {
    assemble_web_with_meta(game, template, out_dir, profile, &WebPackMeta::default())
}

/// [`assemble_web_with_compress`] with what `meta` says of the page: its title and tags, the PWA
/// manifest's names and colors, and a `splash.png` next to `index.html`.
///
/// # Errors
/// As [`assemble_web`].
pub fn assemble_web_with_meta(
    game: &Game,
    template: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
    meta: &WebPackMeta,
) -> Result<PathBuf> {
    let archive = ZipArchive::parse(template)?;
    // The template may keep its files in one wrapper folder.
    let prefix = archive
        .entries()
        .iter()
        .filter(|entry| entry.name == "index.html" || entry.name.ends_with("/index.html"))
        .min_by_key(|entry| entry.name.len())
        .map(|entry| entry.name.trim_end_matches("index.html").to_string())
        .ok_or_else(|| PackError::malformed("template web package", "no index.html"))?;

    let title = non_blank(&meta.title).map_or_else(|| game.label(), str::to_string);
    let own_icon = game.icon();
    let root = crate::desktop::prepare_output(out_dir, &format!("{}-web", game.safe_name()), game)?;
    for entry in archive.entries() {
        let Some(relative) = entry.name.strip_prefix(&prefix) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Some(relative) = safe_relative(relative) else {
            return Err(PackError::malformed(
                "template web package",
                format!("unsafe path {}", entry.name),
            ));
        };
        let mut data = archive.read(entry)?;
        match relative.to_string_lossy().as_ref() {
            "index.html" => {
                data = patch_index_html_with(&String::from_utf8_lossy(&data), &title, meta)
                    .into_bytes();
            }
            "manifest.webmanifest" => {
                data = patch_manifest_json_with(&String::from_utf8_lossy(&data), &title, meta)?
                    .into_bytes();
            }
            name @ ("icon-192.png" | "icon-512.png") if own_icon.kind == IconKind::Custom => {
                let side = if name == "icon-192.png" { 192 } else { 512 };
                data = icon::resize_png(&own_icon.png, side, side)?;
            }
            _ => {}
        }
        let target = root.join(&relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| PackError::io(parent, source))?;
        }
        fs::write(&target, data).map_err(|source| PackError::io(&target, source))?;
    }
    if let Some(splash) = &meta.splash_bytes {
        let path = root.join(SPLASH_FILE);
        fs::write(&path, splash).map_err(|source| PackError::io(&path, source))?;
    }
    let zip_path = root.join(GAME_ZIP);
    let file = fs::File::create(&zip_path).map_err(|source| PackError::io(&zip_path, source))?;
    let mut buffered = write_game_zip_with_compress(game, BufWriter::new(file), profile)?;
    buffered
        .flush()
        .map_err(|source| PackError::io(&zip_path, source))?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::fixture::make_game;
    use crate::icon::{decode_png, encode_png, generic_icon};

    const INDEX: &str = "<!doctype html>\n<html>\n<head>\n  <meta charset=\"utf-8\">\n  <TITLE>EasyWolf</TITLE>\n</head>\n<body></body>\n</html>\n";

    fn template() -> Vec<u8> {
        template_with(INDEX)
    }

    fn template_with(index: &str) -> Vec<u8> {
        let mut zip = ZipWriter::new(Vec::new());
        let plain = EntryOptions::deflated();
        zip.add("index.html", index.as_bytes(), plain).unwrap();
        zip.add(
            "manifest.webmanifest",
            br##"{"name":"EasyWolf RPG Player","short_name":"EasyWolf","start_url":"./index.html","theme_color":"#121212","background_color":"#000000"}"##,
            plain,
        )
        .unwrap();
        zip.add(
            "icon-192.png",
            &encode_png(&generic_icon(192)).unwrap(),
            plain,
        )
        .unwrap();
        zip.add(
            "icon-512.png",
            &encode_png(&generic_icon(512)).unwrap(),
            plain,
        )
        .unwrap();
        zip.add("sw.js", b"// sw", plain).unwrap();
        zip.add("pkg/wolf_web_bg.wasm", &[0, 97, 115, 109], plain)
            .unwrap();
        zip.add("assets/soundfont.sf2", &[1; 10], plain).unwrap();
        zip.finish().unwrap()
    }

    #[test]
    fn the_page_gets_a_title_and_the_autoboot_tag() {
        let out = patch_index_html(INDEX, "A <b>&\"game\"");
        assert!(
            out.contains("<title>A &lt;b&gt;&amp;&quot;game&quot;</title>"),
            "{out}"
        );
        assert_eq!(out.matches("easywolf-autoboot").count(), 1);
        assert!(out.contains("<meta name=\"easywolf-autoboot\" content=\"game.zip\">\n</head>"));
        assert!(!out.contains("EasyWolf</"), "the old title is gone");
        // Patching twice changes nothing more.
        assert_eq!(patch_index_html(&out, "A <b>&\"game\""), out);
        // A page without a title or head still gets both.
        let bare = patch_index_html("<body>hi</body>", "T");
        assert!(bare.contains("<title>T</title>") && bare.contains("content=\"game.zip\""));
        // A stale autoboot tag is replaced, not duplicated.
        let stale =
            "<head><meta name=\"easywolf-autoboot\" content=\"old.zip\"><title>x</title></head>";
        let fresh = patch_index_html(stale, "T");
        assert_eq!(fresh.matches("easywolf-autoboot").count(), 1);
        assert!(!fresh.contains("old.zip"));
    }

    #[test]
    fn the_manifest_is_renamed_and_other_keys_stay() {
        let text = patch_manifest_json(
            r#"{"name":"a","start_url":"./index.html","icons":[1]}"#,
            "魔女の家",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["name"], "魔女の家");
        assert_eq!(value["short_name"], "魔女の家");
        assert_eq!(value["start_url"], "./index.html");
        assert_eq!(value["icons"][0], 1);
        assert!(patch_manifest_json("[]", "t").is_err());
        assert!(patch_manifest_json("nope", "t").is_err());
    }

    #[test]
    fn game_zip_stores_everything_with_utf8_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, false);
        let bytes = write_game_zip(&Game::discover(&root).unwrap(), Vec::new()).unwrap();
        let zip = ZipArchive::parse(&bytes).unwrap();
        let names: Vec<&str> = zip.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Game.ini",
                "Data/BasicData/Game.dat",
                "Data/MapData/Map001.mps",
                "Data/Sound/日本語/ほげ.ogg",
                "extra.WOLF"
            ]
        );
        for entry in zip.entries() {
            assert_eq!(
                entry.method, 0,
                "{} must be stored for Range reads",
                entry.name
            );
            assert_eq!(entry.flags & 0x0800, 0x0800);
            assert_eq!(entry.compressed_size, entry.size);
        }
        assert_eq!(
            zip.read(zip.find("Game.ini").unwrap()).unwrap(),
            b"[DEFAULT]\r\nStart=7\r\n"
        );
    }

    #[test]
    fn a_web_package_is_assembled_from_the_template() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, true);
        let out = dir.path().join("exports");
        let game = Game::discover(&root).unwrap();
        let site = assemble_web(&game, &template(), &out).unwrap();
        assert_eq!(site, out.canonicalize().unwrap().join("My Game Part 2-web"));

        let index = fs::read_to_string(site.join("index.html")).unwrap();
        assert!(index.contains("<title>My Game: Part 2</title>"));
        assert!(index.contains("name=\"easywolf-autoboot\" content=\"game.zip\""));
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(site.join("manifest.webmanifest")).unwrap()).unwrap();
        assert_eq!(manifest["short_name"], "My Game: Part 2");
        assert_eq!(
            decode_png(&fs::read(site.join("icon-192.png")).unwrap())
                .unwrap()
                .dimensions(),
            (192, 192)
        );
        assert_eq!(
            decode_png(&fs::read(site.join("icon-512.png")).unwrap())
                .unwrap()
                .dimensions(),
            (512, 512)
        );
        assert_ne!(
            fs::read(site.join("icon-192.png")).unwrap(),
            icon::resize_png(&encode_png(&generic_icon(192)).unwrap(), 192, 192).unwrap(),
            "the game's own icon replaced it"
        );
        assert_eq!(fs::read(site.join("sw.js")).unwrap(), b"// sw");
        assert!(
            site.join("pkg/wolf_web_bg.wasm").is_file()
                && site.join("assets/soundfont.sf2").is_file()
        );
        let game_zip = fs::read(site.join(GAME_ZIP)).unwrap();
        assert!(
            ZipArchive::parse(&game_zip)
                .unwrap()
                .find("Data/BasicData/Game.dat")
                .is_some()
        );

        // Packaging again replaces the folder.
        fs::write(site.join("stale.txt"), b"x").unwrap();
        assemble_web(&game, &template(), &out).unwrap();
        assert!(!site.join("stale.txt").exists());
    }

    #[test]
    fn templates_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, false);
        let game = Game::discover(&root).unwrap();
        let mut zip = ZipWriter::new(Vec::new());
        zip.add("readme.txt", b"x", EntryOptions::deflated())
            .unwrap();
        assert!(assemble_web(&game, &zip.finish().unwrap(), dir.path()).is_err());
        assert!(assemble_web(&game, b"nope", dir.path()).is_err());

        // A wrapper folder is stripped; a path that climbs out is refused.
        let mut wrapped = ZipWriter::new(Vec::new());
        wrapped
            .add(
                "site/index.html",
                INDEX.as_bytes(),
                EntryOptions::deflated(),
            )
            .unwrap();
        wrapped
            .add("site/manifest.webmanifest", b"{}", EntryOptions::deflated())
            .unwrap();
        let site = assemble_web(&game, &wrapped.finish().unwrap(), &dir.path().join("o")).unwrap();
        assert!(site.join("index.html").is_file());
        let mut evil = ZipWriter::new(Vec::new());
        evil.add("index.html", INDEX.as_bytes(), EntryOptions::deflated())
            .unwrap();
        evil.add("../escape.txt", b"x", EntryOptions::deflated())
            .unwrap();
        assert!(assemble_web(&game, &evil.finish().unwrap(), &dir.path().join("o2")).is_err());
        assert!(!dir.path().join("escape.txt").exists());
        assert_eq!(safe_relative("a/b.txt"), Some(PathBuf::from("a/b.txt")));
        assert_eq!(safe_relative("a/../b"), None);
        assert_eq!(safe_relative("c:evil"), None);
    }

    fn png_game() -> (tempfile::TempDir, Game) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        make_game(&root, true);
        crate::compress::fixture::add_pngs(&root);
        let game = Game::discover(&root).unwrap();
        (dir, game)
    }

    #[test]
    fn game_zip_holds_optimized_pngs_when_asked() {
        use crate::compress::fixture::{color_type, noisy_png};
        let (_dir, game) = png_game();
        let original = noisy_png();
        let rgba = |png: &[u8]| image::load_from_memory(png).unwrap().to_rgba8();
        let read = |zip: &[u8], name: &str| {
            let archive = ZipArchive::parse(zip).unwrap();
            archive.read(archive.find(name).unwrap()).unwrap()
        };

        let plain = write_game_zip(&game, Vec::new()).unwrap();
        assert_eq!(read(&plain, "Data/Pic/Face.png"), original);
        for profile in [CompressProfile::Lossless, CompressProfile::Lossy] {
            let zip = write_game_zip_with_compress(&game, Vec::new(), profile).unwrap();
            let archive = ZipArchive::parse(&zip).unwrap();
            assert!(
                archive.entries().iter().all(|entry| entry.method == 0),
                "entries stay stored"
            );
            let face = read(&zip, "Data/Pic/Face.png");
            let tiles = read(&zip, "Data/MapChip/Tiles.png");
            assert!(face.len() < original.len() && tiles.len() < original.len());
            assert_eq!(rgba(&tiles), rgba(&original));
            assert_eq!(color_type(&tiles), 6);
            if profile == CompressProfile::Lossy {
                assert_eq!(color_type(&face), 3);
            } else {
                assert_eq!(rgba(&face), rgba(&original));
            }
            assert_eq!(
                read(&zip, "Data/BasicData/Game.dat"),
                read(&plain, "Data/BasicData/Game.dat")
            );
        }
        assert_eq!(
            fs::read(game.root.join("Data/Pic/Face.png")).unwrap(),
            original,
            "the game's own files are not touched"
        );
    }

    #[test]
    fn a_web_package_can_hold_compressed_pngs() {
        let (dir, game) = png_game();
        let root = assemble_web_with_compress(
            &game,
            &template(),
            &dir.path().join("out"),
            CompressProfile::Lossy,
        )
        .unwrap();
        let bytes = fs::read(root.join(GAME_ZIP)).unwrap();
        let zip = ZipArchive::parse(&bytes).unwrap();
        let face = zip.read(zip.find("Data/Pic/Face.png").unwrap()).unwrap();
        assert!(face.len() < crate::compress::fixture::noisy_png().len());
        assert_eq!(crate::compress::fixture::color_type(&face), 3);
    }

    #[test]
    fn a_web_game_zip_keeps_the_record_of_the_games_build() {
        use crate::discovery::fixture::{add_versioned_exe, make_packed_game};
        let dir = tempfile::tempdir().unwrap();
        let loose = dir.path().join("loose");
        make_game(&loose, true);
        add_versioned_exe(&loose);
        let packed = dir.path().join("packed");
        make_packed_game(&packed);
        for (root, path, expected) in [
            (loose, "Data/easywolf-exe-version.txt", b"3.346\n"),
            (packed, "easywolf-exe-version.txt", b"3.396\n"),
        ] {
            let game = Game::discover(&root).unwrap();
            let bytes = write_game_zip(&game, Vec::new()).unwrap();
            let zip = ZipArchive::parse(&bytes).unwrap();
            let entry = zip.find(path).unwrap_or_else(|| panic!("no {path}"));
            assert_eq!(zip.read(entry).unwrap(), expected);
        }
    }

    #[test]
    fn the_game_zip_carries_the_manifest_at_its_root_or_none() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, false);
        let manifest = |game: &Game, out: &str| {
            let site = assemble_web(game, &template(), &dir.path().join(out)).unwrap();
            let bytes = fs::read(site.join(GAME_ZIP)).unwrap();
            let zip = ZipArchive::parse(&bytes).unwrap();
            let entry = zip.find("easywolf.toml")?;
            assert_eq!(entry.method, 0, "stored for Range reads");
            Some(zip.read(entry).unwrap())
        };
        let mut game = Game::discover(&root).unwrap();
        assert_eq!(manifest(&game, "none"), None);
        game.pack_config_override = Some(b"preset = \"kiosk\"\n".to_vec());
        assert_eq!(
            manifest(&game, "override"),
            Some(b"preset = \"kiosk\"\n".to_vec())
        );
        fs::write(root.join("easywolf.toml"), b"preset = \"full\"\n").unwrap();
        let own = Game::discover(&root).unwrap();
        assert_eq!(manifest(&own, "own"), Some(b"preset = \"full\"\n".to_vec()));
    }

    /// The page the packer patches in production: the web player's own `index.html`.
    const REAL_INDEX: &str = include_str!("../../wolf-web/index.html");

    fn meta_content(html: &str, attribute: &str, value: &str) -> Vec<String> {
        meta_tags(html)
            .into_iter()
            .filter(|(_, _, tag)| has_attribute(tag, attribute, value))
            .map(|(start, end, _)| {
                let tag = &html[start..end];
                let at = tag.find("content=\"").unwrap() + "content=\"".len();
                tag[at..at + tag[at..].find('"').unwrap()].to_string()
            })
            .collect()
    }

    fn schema_of(html: &str) -> serde_json::Value {
        let open = html.find("id=\"easywolf-game-schema\"").unwrap();
        let start = open + html[open..].find('>').unwrap() + 1;
        let end = start + html[start..].find("</script>").unwrap();
        serde_json::from_str(&html[start..end]).unwrap()
    }

    fn branded() -> WebPackMeta {
        WebPackMeta {
            title: Some("Dark \"Pixel\" <RPG> & Co".into()),
            description: Some("A dark pixel RPG. </script><b>x</b> 'quoted' & more".into()),
            author: Some("Studio <Name> & \"Friends\"".into()),
            theme_color: Some("#E11D48".into()),
            background_color: Some("#08090C".into()),
            ..WebPackMeta::default()
        }
    }

    #[test]
    fn the_real_page_gets_seo_open_graph_and_json_ld_from_the_manifest() {
        let meta = branded();
        let out = patch_index_html_with(REAL_INDEX, "Page Title", &meta);
        assert!(out.contains("<title>Page Title</title>"));
        let title = "Dark &quot;Pixel&quot; &lt;RPG&gt; &amp; Co";
        let description =
            "A dark pixel RPG. &lt;/script&gt;&lt;b&gt;x&lt;/b&gt; &#39;quoted&#39; &amp; more";
        for (attribute, name, expected) in [
            ("property", "og:title", title),
            ("name", "twitter:title", title),
            ("name", "description", description),
            ("property", "og:description", description),
            ("name", "twitter:description", description),
            (
                "name",
                "author",
                "Studio &lt;Name&gt; &amp; &quot;Friends&quot;",
            ),
            ("name", "theme-color", "#e11d48"),
        ] {
            assert_eq!(
                meta_content(&out, attribute, name),
                [expected],
                "{attribute}={name} is set once"
            );
        }
        // Tags the manifest did not name stay as the template has them.
        assert_eq!(meta_content(&out, "property", "og:image"), ["icon-192.png"]);
        assert_eq!(
            meta_content(&out, "name", "easywolf-autoboot"),
            ["game.zip"]
        );
        assert_eq!(
            meta_content(&out, "name", TITLE_META),
            [title],
            "the page keeps the creator's title over the game's own"
        );
        assert_eq!(meta_content(&out, "name", DESCRIPTION_META), [description]);

        // JSON-LD: values round-trip through JSON, and nothing in them can close the script.
        let schema = schema_of(&out);
        assert_eq!(schema["name"], "Dark \"Pixel\" <RPG> & Co");
        assert_eq!(
            schema["description"],
            "A dark pixel RPG. </script><b>x</b> 'quoted' & more"
        );
        assert_eq!(schema["author"], "Studio <Name> & \"Friends\"");
        assert_eq!(schema["@type"], "VideoGame", "the rest of the script stays");
        assert_eq!(schema["gamePlatform"], "Web Browser");
        assert_eq!(
            out.matches("</script>").count(),
            REAL_INDEX.matches("</script>").count()
        );
        assert!(!out.contains("</script><b>"));
        assert_eq!(out.matches("application/ld+json").count(), 1);

        // The page's own comment, which quotes the autoboot tag, is left as it is.
        assert!(out.contains("<meta name=\"easywolf-autoboot\" content=\"game.zip\"> in the head"));
        // Patching again changes nothing more.
        assert_eq!(patch_index_html_with(&out, "Page Title", &meta), out);
    }

    #[test]
    fn a_default_meta_leaves_the_templates_tags_alone() {
        let plain = patch_index_html_with(REAL_INDEX, "T", &WebPackMeta::default());
        assert_eq!(plain, patch_index_html(REAL_INDEX, "T"));
        for (attribute, name) in [
            ("name", "description"),
            ("property", "og:title"),
            ("name", "theme-color"),
            ("name", "twitter:description"),
        ] {
            assert_eq!(
                meta_content(&plain, attribute, name),
                meta_content(REAL_INDEX, attribute, name),
                "{name}"
            );
        }
        assert_eq!(schema_of(&plain), schema_of(REAL_INDEX));
        for name in [
            SPLASH_META,
            SPLASH_BG_META,
            SPLASH_MS_META,
            TITLE_META,
            LINKS_META,
        ] {
            assert!(!plain.contains(&format!("<meta name=\"{name}\"")), "{name}");
        }
    }

    #[test]
    fn missing_tags_are_added_and_a_bad_schema_is_replaced() {
        let bare = "<html><head><title>x</title></head><body></body></html>";
        let out = patch_index_html_with(bare, "T", &branded());
        assert_eq!(meta_content(&out, "name", "description").len(), 1);
        assert_eq!(meta_content(&out, "property", "og:title").len(), 1);
        assert_eq!(meta_content(&out, "name", "theme-color"), ["#e11d48"]);
        assert_eq!(schema_of(&out)["author"], "Studio <Name> & \"Friends\"");
        let broken = "<head><script id=\"easywolf-game-schema\" type=\"application/ld+json\">{nope</script></head>";
        let out = patch_index_html_with(broken, "T", &branded());
        assert_eq!(schema_of(&out)["name"], "Dark \"Pixel\" <RPG> & Co");
        // A `>` inside an attribute value does not end the tag.
        let tricky = "<head><meta name=\"description\" content=\"a > b\"><title>x</title></head>";
        let out = patch_index_html_with(tricky, "T", &branded());
        assert_eq!(meta_content(&out, "name", "description").len(), 1);
        assert!(!out.contains("a > b"));
        // Blank values are no values.
        let blank = WebPackMeta {
            title: Some("  ".into()),
            description: Some(String::new()),
            ..WebPackMeta::default()
        };
        assert_eq!(
            patch_index_html_with(bare, "T", &blank),
            patch_index_html(bare, "T")
        );
    }

    #[test]
    fn only_colors_reach_the_page_and_the_splash_time_is_clamped() {
        for bad in [
            "red", "#12", "#12345", "#gg0000", "url(x)", "#fff;x", "", "\"><x>",
        ] {
            assert_eq!(clean_color(&Some(bad.into())), None, "{bad:?}");
        }
        assert_eq!(clean_color(&Some(" #ABC ".into())), Some("#abc".into()));
        assert_eq!(
            clean_color(&Some("#AABBCCDD".into())),
            Some("#aabbccdd".into())
        );
        let meta = WebPackMeta {
            theme_color: Some("red".into()),
            background_color: Some("\"><script>".into()),
            splash_bytes: Some(vec![1]),
            splash_duration_ms: 60_000,
            ..WebPackMeta::default()
        };
        let out = patch_index_html_with(REAL_INDEX, "T", &meta);
        assert_eq!(meta_content(&out, "name", "theme-color"), ["#121212"]);
        assert_eq!(meta_content(&out, "name", SPLASH_BG_META), ["#08090c"]);
        assert_eq!(meta_content(&out, "name", SPLASH_MS_META), ["5000"]);
        assert_eq!(meta_content(&out, "name", SPLASH_META), ["splash.png"]);
    }

    #[test]
    fn only_web_links_are_kept_up_to_eight() {
        let link = |label: &str, url: &str| (label.to_string(), url.to_string());
        let mut links = vec![
            link("Site", "https://example.com/a?b=1&c=2"),
            link("Old", "HTTP://example.com"),
            link("Script", "javascript:alert(1)"),
            link("File", "file:///etc/passwd"),
            link("Space", "https://exa mple.com"),
            link("", "https://example.com"),
            link(
                "Long label that is longer than thirty-two chars",
                "https://example.com/long",
            ),
        ];
        links.extend((0..10).map(|n| link(&format!("L{n}"), "https://example.com/n")));
        let json: serde_json::Value = serde_json::from_str(&links_json(&links).unwrap()).unwrap();
        let kept = json.as_array().unwrap();
        assert_eq!(kept.len(), 8);
        assert_eq!(kept[0]["url"], "https://example.com/a?b=1&c=2");
        assert_eq!(kept[1]["url"], "HTTP://example.com");
        assert_eq!(kept[2]["label"], "Long label that is longer than t");
        assert_eq!(links_json(&[link("x", "ftp://a")]), None);
        let out = patch_index_html_with(
            REAL_INDEX,
            "T",
            &WebPackMeta {
                links: links.clone(),
                ..WebPackMeta::default()
            },
        );
        let stored = meta_content(&out, "name", LINKS_META);
        assert_eq!(stored.len(), 1);
        assert!(stored[0].contains("&quot;label&quot;") && stored[0].contains("&amp;c=2"));
        assert!(!out.contains("javascript:"));
    }

    #[test]
    fn the_manifest_gets_the_description_and_colors() {
        let json = r##"{"name":"a","short_name":"a","theme_color":"#121212","background_color":"#000000","icons":[1]}"##;
        let text = patch_manifest_json_with(json, "魔女の家", &branded()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["name"], "魔女の家");
        assert_eq!(value["short_name"], "魔女の家");
        assert_eq!(
            value["description"],
            "A dark pixel RPG. </script><b>x</b> 'quoted' & more"
        );
        assert_eq!(value["theme_color"], "#e11d48");
        assert_eq!(value["background_color"], "#08090c");
        assert_eq!(value["icons"][0], 1);
        // Nothing given: the template's colors stay and no description appears.
        let plain: serde_json::Value = serde_json::from_str(
            &patch_manifest_json_with(json, "t", &WebPackMeta::default()).unwrap(),
        )
        .unwrap();
        assert_eq!(plain["theme_color"], "#121212");
        assert!(plain.get("description").is_none());
        assert!(patch_manifest_json_with("[]", "t", &branded()).is_err());
    }

    #[test]
    fn a_branded_web_package_has_the_tags_the_manifest_and_the_splash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("g");
        make_game(&root, true);
        let game = Game::discover(&root).unwrap();
        let splash = encode_png(&generic_icon(48)).unwrap();
        let meta = WebPackMeta {
            splash_bytes: Some(splash.clone()),
            splash_duration_ms: 1200,
            links: vec![("Site".into(), "https://example.com".into())],
            ..branded()
        };
        let site = assemble_web_with_meta(
            &game,
            &template_with(REAL_INDEX),
            &dir.path().join("out"),
            CompressProfile::None,
            &meta,
        )
        .unwrap();
        let index = fs::read_to_string(site.join("index.html")).unwrap();
        // The creator's title wins over the game's own.
        assert!(index.contains("<title>Dark &quot;Pixel&quot; &lt;RPG&gt; &amp; Co</title>"));
        assert_eq!(schema_of(&index)["name"], "Dark \"Pixel\" <RPG> & Co");
        assert_eq!(fs::read(site.join(SPLASH_FILE)).unwrap(), splash);
        assert_eq!(meta_content(&index, "name", SPLASH_META), ["splash.png"]);
        assert_eq!(meta_content(&index, "name", SPLASH_BG_META), ["#08090c"]);
        assert_eq!(meta_content(&index, "name", SPLASH_MS_META), ["1200"]);
        assert_eq!(
            meta_content(&index, "name", "easywolf-autoboot"),
            ["game.zip"]
        );
        assert_eq!(meta_content(&index, "name", LINKS_META).len(), 1);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(site.join("manifest.webmanifest")).unwrap()).unwrap();
        assert_eq!(manifest["name"], "Dark \"Pixel\" <RPG> & Co");
        assert_eq!(manifest["short_name"], "Dark \"Pixel\" <RPG> & Co");
        assert_eq!(manifest["theme_color"], "#e11d48");
        assert_eq!(manifest["background_color"], "#08090c");
        assert!(
            manifest["description"]
                .as_str()
                .unwrap()
                .starts_with("A dark pixel RPG.")
        );
        assert!(site.join(GAME_ZIP).is_file());

        // Without a splash there is no splash file, and the game's title is the page's.
        let plain = assemble_web_with_meta(
            &game,
            &template_with(REAL_INDEX),
            &dir.path().join("plain"),
            CompressProfile::None,
            &WebPackMeta::default(),
        )
        .unwrap();
        assert!(!plain.join(SPLASH_FILE).exists());
        let index = fs::read_to_string(plain.join("index.html")).unwrap();
        assert!(index.contains("<title>My Game: Part 2</title>"));
        assert!(!index.contains(&format!("<meta name=\"{SPLASH_META}\"")));
    }
}
