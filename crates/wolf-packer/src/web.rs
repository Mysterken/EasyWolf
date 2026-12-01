//! The web / PWA package: the web player's files from `easywolf-web.zip`, the game as a
//! `game.zip` of stored (uncompressed) entries for HTTP Range streaming, a patched
//! `manifest.webmanifest` and an `index.html` that boots `game.zip` by itself.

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

/// Removes every `<meta ... name="easywolf-autoboot" ...>` tag of `html`.
fn without_autoboot(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(start) = lower[at..].find("<meta").map(|found| at + found) {
        let Some(end) = lower[start..].find('>').map(|found| start + found + 1) else {
            break;
        };
        out.push_str(&html[at..start]);
        if !lower[start..end].contains(AUTOBOOT_META) {
            out.push_str(&html[start..end]);
        }
        at = end;
        if !lower[start..end].contains(AUTOBOOT_META) {
            continue;
        }
        // The tag's own line break goes with it.
        if html[at..].starts_with("\r\n") {
            at += 2;
        } else if html[at..].starts_with('\n') {
            at += 1;
        }
    }
    out.push_str(&html[at..]);
    out
}

/// `html` with `<title>` set to `title` and `<meta name="easywolf-autoboot" content="game.zip">`
/// in the head (an earlier such tag is replaced).
#[must_use]
pub fn patch_index_html(html: &str, title: &str) -> String {
    let html = without_autoboot(html);
    let escaped = escape_html(title);
    let meta = format!("<meta name=\"{AUTOBOOT_META}\" content=\"{GAME_ZIP}\">");
    let lower = html.to_ascii_lowercase();

    let mut out = html.clone();
    let title_tag = format!("<title>{escaped}</title>");
    match (lower.find("<title"), lower.find("</title>")) {
        (Some(open), Some(close)) if open < close => {
            out.replace_range(open..close + "</title>".len(), &title_tag);
        }
        _ => {
            let lower = out.to_ascii_lowercase();
            let at = lower
                .find("</head>")
                .or_else(|| lower.find("<body"))
                .unwrap_or(0);
            out.insert_str(at, &format!("{title_tag}\n"));
        }
    }
    let lower = out.to_ascii_lowercase();
    let at = lower
        .find("</head>")
        .or_else(|| lower.find("<body"))
        .unwrap_or(0);
    out.insert_str(at, &format!("{meta}\n"));
    out
}

/// `manifest.webmanifest` with `name` and `short_name` set to `title`.
///
/// # Errors
/// [`PackError::Malformed`] when `json` is not a JSON object.
pub fn patch_manifest_json(json: &str, title: &str) -> Result<String> {
    let mut value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| PackError::malformed("manifest.webmanifest", error.to_string()))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| PackError::malformed("manifest.webmanifest", "not a JSON object"))?;
    object.insert("name".into(), title.into());
    object.insert("short_name".into(), title.into());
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
    let archive = ZipArchive::parse(template)?;
    // The template may keep its files in one wrapper folder.
    let prefix = archive
        .entries()
        .iter()
        .filter(|entry| entry.name == "index.html" || entry.name.ends_with("/index.html"))
        .min_by_key(|entry| entry.name.len())
        .map(|entry| entry.name.trim_end_matches("index.html").to_string())
        .ok_or_else(|| PackError::malformed("template web package", "no index.html"))?;

    let title = game.label();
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
                data = patch_index_html(&String::from_utf8_lossy(&data), &title).into_bytes()
            }
            "manifest.webmanifest" => {
                data = patch_manifest_json(&String::from_utf8_lossy(&data), &title)?.into_bytes();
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
        let mut zip = ZipWriter::new(Vec::new());
        let plain = EntryOptions::deflated();
        zip.add("index.html", INDEX.as_bytes(), plain).unwrap();
        zip.add(
            "manifest.webmanifest",
            br#"{"name":"EasyWolf RPG Player","short_name":"EasyWolf","start_url":"./index.html"}"#,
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
}
