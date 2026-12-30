//! The desktop packages: a Windows folder (`Game.exe` with the game's icon), a standalone Linux
//! folder, and a macOS `.app` bundle, all built from the released `EasyWolf` executables.
//!
//! ```text
//! <Title>/                Windows            <Title>/               Linux
//!   Game.exe  Game.ini      Data/ ...          Game  icon.png  <slug>.desktop
//!   Data/ ...  *.wolf  docs                    Game.ini  Data/ ...  *.wolf  docs
//!
//! <Title>.app/Contents/   macOS
//!   Info.plist  MacOS/Game  Resources/{icon.png, icon.icns, Game.ini, Data/ ..., *.wolf, docs}
//! ```
//!
//! The creator's `easywolf.toml`, when there is one, goes beside `Game.ini`. With
//! [`DesktopPackOptions::embed_config`] the Windows and Linux builds carry it inside the
//! executable instead (a `RT_RCDATA` resource, an `EWCFG1` trailer), so that a player cannot
//! override it by dropping a file beside the game; the macOS bundle always keeps the file, as
//! appending bytes to a Mach-O image would break its code signature.

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

use crate::compress::{self, CompressProfile};
use crate::discovery::{Game, PACK_CONFIG_FILE, ReleaseFile};
use crate::error::{PackError, Result, to_u32};
use crate::icon;
use crate::pe_rsrc;
use crate::sanitize::{has_forbidden_extension, slug_of};
use crate::zip::ZipArchive;

/// Makes `<out_dir>/<name>` an empty folder: an earlier file or folder of the name is removed.
/// The output must lie outside the game's own folder.
pub(crate) fn prepare_output(out_dir: &Path, name: &str, game: &Game) -> Result<PathBuf> {
    fs::create_dir_all(out_dir).map_err(|source| PackError::io(out_dir, source))?;
    let base = fs::canonicalize(out_dir).map_err(|source| PackError::io(out_dir, source))?;
    let release = base.join(name);
    if release.starts_with(&game.root) || game.root.starts_with(&release) {
        return Err(PackError::NotAGame(format!(
            "the output {} would overlap the game's own folder {}",
            release.display(),
            game.root.display()
        )));
    }
    match fs::symlink_metadata(&release) {
        Ok(meta) if meta.is_dir() => {
            fs::remove_dir_all(&release).map_err(|source| PackError::io(&release, source))?
        }
        Ok(_) => fs::remove_file(&release).map_err(|source| PackError::io(&release, source))?,
        Err(_) => {}
    }
    fs::create_dir_all(&release).map_err(|source| PackError::io(&release, source))?;
    Ok(release)
}

/// What a desktop release gets on top of the runtime and the game's files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopPackOptions {
    /// Carry the manifest inside the executable (Windows, Linux) instead of beside it. Without a
    /// manifest there is nothing to carry; macOS ignores it.
    pub embed_config: bool,
    /// The marketing version: `CFBundleShortVersionString` of the macOS bundle.
    pub version: Option<String>,
    /// The build number: `CFBundleVersion` of the macOS bundle.
    pub version_code: Option<u32>,
}

impl DesktopPackOptions {
    /// The manifest bytes to embed in an executable: `None` unless embedding is asked for and
    /// `game` has a manifest.
    fn embedded_manifest(&self, game: &Game) -> Result<Option<Vec<u8>>> {
        if self.embed_config {
            game.pack_config_bytes()
        } else {
            Ok(None)
        }
    }
}

/// The last 8 bytes of an executable that carries an embedded manifest (Linux).
pub const ELF_TRAILER_MAGIC: [u8; 8] = *b"EWCFG1\0\0";
/// The length of the trailer after its payload: length, CRC-32, magic.
pub const ELF_TRAILER_LEN: usize = 16;

/// `exe` with `payload` appended as `[payload][len: u32 LE][crc32: u32 LE][EWCFG1\0\0]`. A
/// trailer the executable already has is replaced.
///
/// # Errors
/// [`PackError::Unsupported`] for a payload of 4 GiB or more.
pub fn append_elf_trailer(exe: &[u8], payload: &[u8]) -> Result<Vec<u8>> {
    let len = to_u32(payload.len(), "embedded manifest")?;
    let base = elf_trailer_range(exe).map_or(exe, |range| &exe[..range.start]);
    let mut out = Vec::with_capacity(base.len() + payload.len() + ELF_TRAILER_LEN);
    out.extend_from_slice(base);
    out.extend_from_slice(payload);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&crc32fast::hash(payload).to_le_bytes());
    out.extend_from_slice(&ELF_TRAILER_MAGIC);
    Ok(out)
}

/// Where the payload of the trailer of `exe` lies, `None` without a valid trailer (a missing
/// magic, a length that does not fit, a CRC-32 that does not match).
fn elf_trailer_range(exe: &[u8]) -> Option<std::ops::Range<usize>> {
    let end = exe.len().checked_sub(ELF_TRAILER_LEN)?;
    let trailer = &exe[end..];
    if trailer[8..] != ELF_TRAILER_MAGIC {
        return None;
    }
    let len = usize::try_from(u32::from_le_bytes(trailer[..4].try_into().ok()?)).ok()?;
    let crc = u32::from_le_bytes(trailer[4..8].try_into().ok()?);
    let start = end.checked_sub(len)?;
    (crc32fast::hash(&exe[start..end]) == crc).then_some(start..end)
}

/// The manifest embedded in `exe_bytes` by [`append_elf_trailer`], `None` when there is none or
/// its CRC-32 does not match.
#[must_use]
pub fn read_elf_trailer(exe_bytes: &[u8]) -> Option<Vec<u8>> {
    elf_trailer_range(exe_bytes).map(|range| exe_bytes[range].to_vec())
}

fn copy_file(file: &ReleaseFile, destination: &Path) -> Result<()> {
    let target = destination.join(&file.path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|source| PackError::io(parent, source))?;
    }
    fs::copy(&file.source, &target).map_err(|source| PackError::io(&file.source, source))?;
    Ok(())
}

/// Writes what is the game's into `destination`: `Game.ini` (the game's, else the default one),
/// the `Data` folder without junk, the `.wolf` archives, SoundFont files, the documents and, when
/// `loose_manifest` is set, the creator's `easywolf.toml`, when there is one.
fn copy_game_files(game: &Game, destination: &Path, loose_manifest: bool) -> Result<()> {
    let ini = destination.join("Game.ini");
    fs::write(&ini, game.game_ini_bytes()?).map_err(|source| PackError::io(&ini, source))?;
    for file in game
        .data_files()?
        .iter()
        .chain(&game.archive_files())
        .chain(&game.soundfont_files())
        .chain(&game.doc_files())
        .chain(&game.outside_saves())
    {
        copy_file(file, destination)?;
    }
    if let Some((path, bytes)) = game.version_record()? {
        let record = destination.join(path);
        fs::write(&record, bytes).map_err(|source| PackError::io(&record, source))?;
    }
    if loose_manifest && let Some(bytes) = game.pack_config_bytes()? {
        let manifest = destination.join(PACK_CONFIG_FILE);
        fs::write(&manifest, bytes).map_err(|source| PackError::io(&manifest, source))?;
    }
    Ok(())
}

/// Optimizes the copied `Data/` folder of `destination` in place (the game's own files are never
/// touched: the copy is).
fn compress_copied(destination: &Path, profile: CompressProfile) -> Result<()> {
    let data = destination.join("Data");
    if profile != CompressProfile::None && data.is_dir() {
        compress::optimize_data_dir(&data, profile)?;
    }
    Ok(())
}

/// Fails when the top level of `folder` holds a script, a log or a debug file.
fn check_clean(folder: &Path) -> Result<()> {
    let entries = fs::read_dir(folder).map_err(|source| PackError::io(folder, source))?;
    let bad: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| has_forbidden_extension(name))
        .collect();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(PackError::malformed(
            "release folder",
            format!("holds files that do not belong there: {}", bad.join(", ")),
        ))
    }
}

fn write_executable(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| PackError::io(parent, source))?;
    }
    fs::write(path, bytes).map_err(|source| PackError::io(path, source))?;
    make_executable(path)
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|source| PackError::io(path, source))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// The Windows release: `Game.exe` (the template with the game's icon in its resources) beside
/// the game's files, in `<out_dir>/<title>/`. Returns that folder.
///
/// # Errors
/// PE, image and I/O errors.
pub fn assemble_windows(game: &Game, template_exe: &[u8], out_dir: &Path) -> Result<PathBuf> {
    assemble_windows_with_compress(game, template_exe, out_dir, CompressProfile::None)
}

/// [`assemble_windows`] with the copied `Data/` folder compressed as `profile` says.
///
/// # Errors
/// As [`assemble_windows`].
pub fn assemble_windows_with_compress(
    game: &Game,
    template_exe: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
) -> Result<PathBuf> {
    assemble_windows_with_options(
        game,
        template_exe,
        out_dir,
        profile,
        &DesktopPackOptions::default(),
    )
}

/// [`assemble_windows_with_compress`] with `options`: an embedded manifest goes into `Game.exe`
/// as `RT_RCDATA` id 1 and no loose `easywolf.toml` is written.
///
/// # Errors
/// As [`assemble_windows`].
pub fn assemble_windows_with_options(
    game: &Game,
    template_exe: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
    options: &DesktopPackOptions,
) -> Result<PathBuf> {
    let release = prepare_output(out_dir, &game.safe_name(), game)?;
    let own = game.icon();
    let embedded = options.embedded_manifest(game)?;
    let exe = pe_rsrc::inject_resources(template_exe, &own.ico, embedded.as_deref())?;
    write_executable(&release.join("Game.exe"), &exe)?;
    copy_game_files(game, &release, embedded.is_none())?;
    compress_copied(&release, profile)?;
    check_clean(&release)?;
    Ok(release)
}

/// The `FreeDesktop` launcher entry of the Linux release, run from the release folder.
#[must_use]
pub fn desktop_entry(title: &str) -> String {
    let name: String = title
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec=./Game\nIcon=icon\nTerminal=false\nCategories=Game;\n"
    )
}

/// The Linux release: `Game`, `icon.png`, `<slug>.desktop` beside the game's files, in
/// `<out_dir>/<title>-linux/`, so that it never replaces the Windows release (`<out_dir>/<title>/`)
/// of the same run. Returns that folder.
///
/// # Errors
/// I/O errors.
pub fn assemble_linux(game: &Game, template_binary: &[u8], out_dir: &Path) -> Result<PathBuf> {
    assemble_linux_with_compress(game, template_binary, out_dir, CompressProfile::None)
}

/// [`assemble_linux`] with the copied `Data/` folder compressed as `profile` says.
///
/// # Errors
/// As [`assemble_linux`].
pub fn assemble_linux_with_compress(
    game: &Game,
    template_binary: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
) -> Result<PathBuf> {
    assemble_linux_with_options(
        game,
        template_binary,
        out_dir,
        profile,
        &DesktopPackOptions::default(),
    )
}

/// [`assemble_linux_with_compress`] with `options`: an embedded manifest is appended to `Game`
/// as an `EWCFG1` trailer ([`append_elf_trailer`]) and no loose `easywolf.toml` is written.
///
/// # Errors
/// As [`assemble_linux`].
pub fn assemble_linux_with_options(
    game: &Game,
    template_binary: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
    options: &DesktopPackOptions,
) -> Result<PathBuf> {
    let name = game.safe_name();
    let release = prepare_output(out_dir, &format!("{name}-linux"), game)?;
    let embedded = options.embedded_manifest(game)?;
    let binary = match &embedded {
        Some(payload) => Cow::Owned(append_elf_trailer(template_binary, payload)?),
        None => Cow::Borrowed(template_binary),
    };
    write_executable(&release.join("Game"), &binary)?;
    copy_game_files(game, &release, embedded.is_none())?;
    compress_copied(&release, profile)?;
    let png = release.join("icon.png");
    fs::write(&png, game.icon().png).map_err(|source| PackError::io(&png, source))?;
    write_executable(
        &release.join(format!("{}.desktop", slug_of(&name))),
        desktop_entry(&name).as_bytes(),
    )?;
    check_clean(&release)?;
    Ok(release)
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The `Info.plist` of the macOS bundle of the game called `title`.
#[must_use]
pub fn info_plist(title: &str) -> String {
    info_plist_with_version(title, None, None)
}

/// [`info_plist`] with `CFBundleShortVersionString` set to `version` and `CFBundleVersion` to
/// `version_code` when they are given (`1.0.0` otherwise).
#[must_use]
pub fn info_plist_with_version(
    title: &str,
    version: Option<&str>,
    version_code: Option<u32>,
) -> String {
    let name = escape_xml(title);
    let short_version = version.map_or_else(
        || "1.0.0".to_string(),
        |text| escape_xml(&text.replace(char::is_control, " ")),
    );
    let bundle_version = version_code.map_or_else(|| "1.0.0".to_string(), |code| code.to_string());
    let entries = [
        ("CFBundleExecutable", "Game".to_string()),
        (
            "CFBundleIdentifier",
            format!("com.easywolf.game.{}", slug_of(title)),
        ),
        ("CFBundleName", name.clone()),
        ("CFBundleDisplayName", name),
        ("CFBundlePackageType", "APPL".to_string()),
        ("CFBundleVersion", bundle_version),
        ("CFBundleShortVersionString", short_version),
        ("CFBundleIconFile", "icon".to_string()),
        ("NSHighResolutionCapable", String::new()),
    ];
    let body: String = entries
        .iter()
        .map(|(key, value)| match *key {
            "NSHighResolutionCapable" => format!("    <key>{key}</key>\n    <true/>\n"),
            _ => format!("    <key>{key}</key>\n    <string>{value}</string>\n"),
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n{body}</dict>\n</plist>\n"
    )
}

/// An `.icns` file holding `png` at 128 and 256 pixels (and 512 when the source is that large),
/// each as a PNG chunk.
///
/// # Errors
/// [`PackError::Image`] for an undecodable PNG.
pub fn icns(png: &[u8]) -> Result<Vec<u8>> {
    let source = icon::decode_png(png)?;
    let largest = source.width().max(source.height());
    let mut chunks = Vec::new();
    for (kind, size) in [(b"ic07", 128u32), (b"ic08", 256), (b"ic09", 512)] {
        if size > largest.max(128) {
            continue;
        }
        let data = icon::resize_png(png, size, size)?;
        chunks.extend_from_slice(kind);
        chunks.extend_from_slice(
            &u32::try_from(data.len() + 8)
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        chunks.extend_from_slice(&data);
    }
    let mut out = b"icns".to_vec();
    out.extend_from_slice(
        &u32::try_from(chunks.len() + 8)
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    );
    out.extend_from_slice(&chunks);
    Ok(out)
}

/// The macOS release: `<out_dir>/<title>.app` with the executable in `Contents/MacOS/Game`
/// and the game's files in `Contents/Resources/`. Returns the bundle folder.
///
/// # Errors
/// I/O and image errors.
pub fn assemble_macos(game: &Game, template_binary: &[u8], out_dir: &Path) -> Result<PathBuf> {
    assemble_macos_with_compress(game, template_binary, out_dir, CompressProfile::None)
}

/// [`assemble_macos`] with the copied `Data/` folder compressed as `profile` says.
///
/// # Errors
/// As [`assemble_macos`].
pub fn assemble_macos_with_compress(
    game: &Game,
    template_binary: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
) -> Result<PathBuf> {
    assemble_macos_with_options(
        game,
        template_binary,
        out_dir,
        profile,
        &DesktopPackOptions::default(),
    )
}

/// [`assemble_macos_with_compress`] with `options`: the bundle's version strings are set. The
/// manifest stays a file in `Contents/Resources/` whatever `embed_config` says: the Mach-O image
/// is never changed, which keeps Apple's code signing and notarization valid.
///
/// # Errors
/// As [`assemble_macos`].
pub fn assemble_macos_with_options(
    game: &Game,
    template_binary: &[u8],
    out_dir: &Path,
    profile: CompressProfile,
    options: &DesktopPackOptions,
) -> Result<PathBuf> {
    let name = game.safe_name();
    let app = prepare_output(out_dir, &format!("{name}.app"), game)?;
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    fs::create_dir_all(&resources).map_err(|source| PackError::io(&resources, source))?;
    write_executable(&contents.join("MacOS").join("Game"), template_binary)?;
    copy_game_files(game, &resources, true)?;
    compress_copied(&resources, profile)?;
    let own = game.icon();
    for (file, bytes) in [
        ("icon.png", own.png.clone()),
        ("icon.icns", icns(&own.png)?),
    ] {
        let path = resources.join(file);
        fs::write(&path, bytes).map_err(|source| PackError::io(&path, source))?;
    }
    let plist = contents.join("Info.plist");
    let text = info_plist_with_version(&name, options.version.as_deref(), options.version_code);
    fs::write(&plist, text).map_err(|source| PackError::io(&plist, source))?;
    check_clean(&resources)?;
    check_clean(&contents.join("MacOS"))?;
    Ok(app)
}

/// The executable inside `easywolf-macos-universal.zip`: the file under `Contents/MacOS/` of an
/// `.app` in it, else the first Mach-O file.
///
/// # Errors
/// [`PackError::Malformed`] when the archive holds no executable.
pub fn macos_binary_from_zip(zip: &[u8]) -> Result<Vec<u8>> {
    const MACH_O: [[u8; 4]; 5] = [
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xca, 0xfe, 0xba, 0xbe],
        [0xbe, 0xba, 0xfe, 0xca],
        [0xce, 0xfa, 0xed, 0xfe],
    ];
    let archive = ZipArchive::parse(zip)?;
    let inside_app = archive
        .entries()
        .iter()
        .find(|e| !e.is_dir() && e.name.contains(".app/Contents/MacOS/"));
    if let Some(entry) = inside_app {
        return archive.read(entry);
    }
    for entry in archive.entries().iter().filter(|e| !e.is_dir()) {
        let data = archive.read(entry)?;
        if data.len() > 4 && MACH_O.iter().any(|magic| data.starts_with(magic)) {
            return Ok(data);
        }
    }
    Err(PackError::malformed(
        "template macOS package",
        "no executable found",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::fixture::make_game;
    use crate::pe_rsrc::{extract_icon_entries, minimal_pe};
    use crate::zip::{EntryOptions, ZipWriter};

    fn game(with_exe: bool) -> (tempfile::TempDir, Game) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("src game");
        make_game(&root, with_exe);
        let game = Game::discover(&root).unwrap();
        (dir, game)
    }

    fn listing(folder: &Path) -> Vec<String> {
        fn walk(folder: &Path, prefix: &str, out: &mut Vec<String>) {
            let mut entries: Vec<_> = fs::read_dir(folder).unwrap().map(|e| e.unwrap()).collect();
            entries.sort_by_key(fs::DirEntry::file_name);
            for entry in entries {
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                if entry.path().is_dir() {
                    walk(&entry.path(), &format!("{name}/"), out);
                } else {
                    out.push(name);
                }
            }
        }
        let mut out = Vec::new();
        walk(folder, "", &mut out);
        out
    }

    const GAME_FILES: [&str; 6] = [
        "Data/BasicData/Game.dat",
        "Data/MapData/Map001.mps",
        "Data/Sound/日本語/ほげ.ogg",
        "Game.ini",
        "Readme.txt",
        "extra.WOLF",
    ];

    #[test]
    fn windows_release_has_the_exe_with_the_games_icon_and_only_release_files() {
        let (dir, game) = game(true);
        let out = dir.path().join("out");
        let release = assemble_windows(&game, &minimal_pe(false), &out).unwrap();
        assert_eq!(release.file_name().unwrap(), "My Game Part 2");
        let mut expected: Vec<String> = GAME_FILES.iter().map(ToString::to_string).collect();
        expected.extend(["Game.exe".to_string(), "font.sf2".to_string()]);
        expected.sort();
        let mut found = listing(&release);
        found.sort();
        assert_eq!(found, expected);
        let exe = fs::read(release.join("Game.exe")).unwrap();
        let icons = extract_icon_entries(&exe).unwrap().unwrap();
        let own = extract_icon_entries(&fs::read(game.game_exe.as_ref().unwrap()).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(icons, own, "the repacked exe shows the game's own icon");
        assert_eq!(
            fs::read(release.join("Game.ini")).unwrap(),
            b"[DEFAULT]\r\nStart=7\r\n"
        );
        assert_eq!(
            fs::read(release.join("Data/Sound/日本語/ほげ.ogg")).unwrap(),
            b"ogg"
        );
    }

    #[test]
    fn a_game_without_an_exe_gets_the_generic_icon_and_default_ini() {
        let (dir, game) = game(false);
        fs::remove_file(game.root.join("Game.ini")).unwrap();
        let game = Game::discover(&game.root).unwrap();
        let release = assemble_windows(&game, &minimal_pe(true), &dir.path().join("out")).unwrap();
        let exe = fs::read(release.join("Game.exe")).unwrap();
        let icons = extract_icon_entries(&exe).unwrap().unwrap();
        assert_eq!(icons.len(), icon::ICO_SIZES.len());
        assert_eq!(
            fs::read(release.join("Game.ini")).unwrap(),
            crate::discovery::DEFAULT_GAME_INI.as_bytes()
        );
    }

    #[test]
    fn windows_and_linux_releases_share_an_output_folder_without_replacing_each_other() {
        let (dir, game) = game(true);
        let out = dir.path().join("out");
        let windows = assemble_windows(&game, &minimal_pe(false), &out).unwrap();
        let linux = assemble_linux(&game, b"\x7fELFbinary", &out).unwrap();
        assert_ne!(windows, linux);
        assert_eq!(windows.file_name().unwrap(), "My Game Part 2");
        assert_eq!(linux.file_name().unwrap(), "My Game Part 2-linux");
        assert!(
            windows.join("Game.exe").is_file(),
            "the Windows build survives"
        );
        assert!(linux.join("Game").is_file());
    }

    #[test]
    fn linux_release_layout() {
        let (dir, game) = game(true);
        let release = assemble_linux(&game, b"\x7fELFbinary", &dir.path().join("out")).unwrap();
        let found = listing(&release);
        for name in [
            "Game",
            "icon.png",
            "my-game-part-2.desktop",
            "Game.ini",
            "Readme.txt",
            "extra.WOLF",
            "Data/BasicData/Game.dat",
        ] {
            assert!(
                found.iter().any(|f| f == name),
                "missing {name} in {found:?}"
            );
        }
        assert!(
            !found
                .iter()
                .any(|f| f.contains("Log.txt") || f.ends_with(".bat") || f.contains("DS_Store"))
        );
        assert!(
            fs::read(release.join("icon.png"))
                .unwrap()
                .starts_with(b"\x89PNG")
        );
        assert_eq!(fs::read(release.join("Game")).unwrap(), b"\x7fELFbinary");
        let entry = fs::read_to_string(release.join("my-game-part-2.desktop")).unwrap();
        assert!(
            entry.contains("Name=My Game Part 2\n")
                && entry.contains("Exec=./Game\n")
                && entry.contains("Icon=icon\n")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in ["Game", "my-game-part-2.desktop"] {
                assert_eq!(
                    fs::metadata(release.join(name))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o755,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn macos_bundle_layout_and_plist() {
        let (dir, game) = game(true);
        let app = assemble_macos(
            &game,
            &[0xcf, 0xfa, 0xed, 0xfe, 1, 2],
            &dir.path().join("out"),
        )
        .unwrap();
        assert_eq!(app.file_name().unwrap(), "My Game Part 2.app");
        let contents = app.join("Contents");
        assert_eq!(
            fs::read(contents.join("MacOS/Game")).unwrap(),
            [0xcf, 0xfa, 0xed, 0xfe, 1, 2]
        );
        for name in [
            "Game.ini",
            "Readme.txt",
            "extra.WOLF",
            "icon.png",
            "icon.icns",
            "Data/BasicData/Game.dat",
        ] {
            assert!(contents.join("Resources").join(name).exists(), "{name}");
        }
        let plist = fs::read_to_string(contents.join("Info.plist")).unwrap();
        assert!(plist.contains("<key>CFBundleExecutable</key>\n    <string>Game</string>"));
        assert!(plist.contains("com.easywolf.game.my-game-part-2"));
        assert!(plist.contains("<string>My Game Part 2</string>"));
        let icns = fs::read(contents.join("Resources/icon.icns")).unwrap();
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize,
            icns.len()
        );
        assert_eq!(&icns[8..12], b"ic07");
    }

    #[test]
    fn the_plist_escapes_titles() {
        let plist = info_plist("A & B <1>");
        assert!(plist.contains("A &amp; B &lt;1&gt;"));
        assert!(!plist.contains("A & B"));
    }

    #[test]
    fn the_mac_binary_is_found_in_the_template_zip() {
        let mut zip = ZipWriter::new(Vec::new());
        zip.add("readme.txt", b"hi", EntryOptions::deflated())
            .unwrap();
        zip.add(
            "EasyWolf.app/Contents/Info.plist",
            b"<plist/>",
            EntryOptions::deflated(),
        )
        .unwrap();
        zip.add(
            "EasyWolf.app/Contents/MacOS/easywolf",
            &[0xca, 0xfe, 0xba, 0xbe, 9],
            EntryOptions::deflated(),
        )
        .unwrap();
        assert_eq!(
            macos_binary_from_zip(&zip.finish().unwrap()).unwrap(),
            [0xca, 0xfe, 0xba, 0xbe, 9]
        );

        let mut bare = ZipWriter::new(Vec::new());
        bare.add(
            "easywolf",
            &[0xcf, 0xfa, 0xed, 0xfe, 7],
            EntryOptions::deflated(),
        )
        .unwrap();
        assert_eq!(
            macos_binary_from_zip(&bare.finish().unwrap()).unwrap(),
            [0xcf, 0xfa, 0xed, 0xfe, 7]
        );
        let mut none = ZipWriter::new(Vec::new());
        none.add("a.txt", b"text", EntryOptions::deflated())
            .unwrap();
        assert!(macos_binary_from_zip(&none.finish().unwrap()).is_err());
    }

    #[test]
    fn outputs_overlapping_the_game_are_refused_and_old_outputs_replaced() {
        let (dir, game) = game(true);
        assert!(assemble_linux(&game, b"x", &game.root).is_err());
        assert!(assemble_linux(&game, b"x", &game.root.join("Data")).is_err());
        // A game whose release name is its own folder's name must not replace itself (the
        // Windows release is the one named exactly after the game).
        let plain = dir.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("Data.wolf"), b"x").unwrap();
        let plain_game = Game::discover(&plain).unwrap();
        assert!(assemble_windows(&plain_game, &minimal_pe(false), dir.path()).is_err());
        assert!(plain.join("Data.wolf").exists());
        assert!(game.root.join("Game.ini").exists(), "the game is untouched");

        let out = dir.path().join("out");
        let release = assemble_linux(&game, b"x", &out).unwrap();
        fs::write(release.join("stale"), b"old").unwrap();
        let again = assemble_linux(&game, b"x", &out).unwrap();
        assert_eq!(release, again);
        assert!(!again.join("stale").exists());
    }

    #[test]
    fn the_icns_matches_the_source_size() {
        let small = icon::encode_png(&icon::generic_icon(64)).unwrap();
        let big = icon::encode_png(&icon::generic_icon(512)).unwrap();
        let kinds = |icns: &[u8]| {
            let mut at = 8;
            let mut found = Vec::new();
            while at < icns.len() {
                found.push(String::from_utf8_lossy(&icns[at..at + 4]).into_owned());
                at += u32::from_be_bytes(icns[at + 4..at + 8].try_into().unwrap()) as usize;
            }
            found
        };
        assert_eq!(kinds(&icns(&small).unwrap()), ["ic07"]);
        assert_eq!(kinds(&icns(&big).unwrap()), ["ic07", "ic08", "ic09"]);
    }

    fn png_game() -> (tempfile::TempDir, Game) {
        let (dir, game) = game(true);
        crate::compress::fixture::add_pngs(&game.root);
        let game = Game::discover(&game.root).unwrap();
        (dir, game)
    }

    fn assert_compressed(data: &Path, profile: CompressProfile, source: &Path) {
        use crate::compress::fixture::{color_type, noisy_png};
        let original = noisy_png();
        assert_eq!(
            fs::read(source.join("Data/Pic/Face.png")).unwrap(),
            original
        );
        let face = fs::read(data.join("Pic/Face.png")).unwrap();
        let tiles = fs::read(data.join("MapChip/Tiles.png")).unwrap();
        assert!(face.len() < original.len() && tiles.len() < original.len());
        let rgba = |png: &[u8]| image::load_from_memory(png).unwrap().to_rgba8();
        assert_eq!(
            rgba(&tiles),
            rgba(&original),
            "tile sheets stay pixel-exact"
        );
        assert_eq!(color_type(&tiles), 6);
        match profile {
            CompressProfile::Lossy => assert_eq!(color_type(&face), 3),
            _ => assert_eq!(rgba(&face), rgba(&original)),
        }
        assert_eq!(fs::read(data.join("BasicData/Game.dat")).unwrap().len(), {
            fs::read(source.join("Data/BasicData/Game.dat"))
                .unwrap()
                .len()
        });
    }

    #[test]
    fn the_windows_release_can_hold_lossless_pngs() {
        let (dir, game) = png_game();
        let release = assemble_windows_with_compress(
            &game,
            &minimal_pe(false),
            &dir.path().join("out"),
            CompressProfile::Lossless,
        )
        .unwrap();
        assert_compressed(&release.join("Data"), CompressProfile::Lossless, &game.root);
    }

    #[test]
    fn the_linux_release_can_hold_lossy_pngs() {
        let (dir, game) = png_game();
        let release = assemble_linux_with_compress(
            &game,
            b"\x7fELFbinary",
            &dir.path().join("out"),
            CompressProfile::Lossy,
        )
        .unwrap();
        assert_compressed(&release.join("Data"), CompressProfile::Lossy, &game.root);
    }

    #[test]
    fn the_macos_bundle_can_hold_compressed_pngs() {
        let (dir, game) = png_game();
        let app = assemble_macos_with_compress(
            &game,
            b"binary",
            &dir.path().join("out"),
            CompressProfile::Balanced,
        )
        .unwrap();
        assert_compressed(
            &app.join("Contents/Resources/Data"),
            CompressProfile::Balanced,
            &game.root,
        );
    }

    #[test]
    fn the_plain_assemblers_and_the_none_profile_copy_pngs_unchanged() {
        let (dir, game) = png_game();
        let original = crate::compress::fixture::noisy_png();
        let plain = assemble_linux(&game, b"bin", &dir.path().join("plain")).unwrap();
        let none = assemble_windows_with_compress(
            &game,
            &minimal_pe(false),
            &dir.path().join("none"),
            CompressProfile::None,
        )
        .unwrap();
        for release in [plain, none] {
            assert_eq!(
                fs::read(release.join("Data/Pic/Face.png")).unwrap(),
                original
            );
            assert_eq!(
                fs::read(release.join("Data/MapChip/Tiles.png")).unwrap(),
                original
            );
        }
    }

    #[test]
    fn a_desktop_release_keeps_the_record_of_the_games_build() {
        use crate::discovery::fixture::{add_versioned_exe, make_packed_game};
        let dir = tempfile::tempdir().unwrap();
        let loose = dir.path().join("loose");
        make_game(&loose, true);
        add_versioned_exe(&loose);
        let packed = dir.path().join("packed");
        make_packed_game(&packed);
        for (root, path, expected) in [
            (loose, "Data/easywolf-exe-version.txt", "3.346\n"),
            (packed, "easywolf-exe-version.txt", "3.396\n"),
        ] {
            let game = Game::discover(&root).unwrap();
            let out = dir.path().join("out");
            let release = assemble_linux(&game, b"\x7fELFbinary", &out).unwrap();
            assert_eq!(
                fs::read_to_string(release.join(path)).unwrap_or_default(),
                expected,
                "{path}"
            );
        }
    }

    /// Every desktop release of `game`, and the folder its manifest belongs in.
    fn manifest_folders(game: &Game, out: &Path) -> [PathBuf; 3] {
        [
            assemble_windows(game, &minimal_pe(false), &out.join("windows")).unwrap(),
            assemble_linux(game, b"elf", &out.join("linux")).unwrap(),
            assemble_macos(game, b"mach-o", &out.join("macos"))
                .unwrap()
                .join("Contents/Resources"),
        ]
    }

    #[test]
    fn every_desktop_release_carries_the_manifest_or_none() {
        let (dir, mut found) = game(true);
        for release in manifest_folders(&found, &dir.path().join("none")) {
            assert!(
                !release.join("easywolf.toml").exists(),
                "{}",
                release.display()
            );
        }

        fs::write(found.root.join("easywolf.toml"), b"preset = \"minimal\"\n").unwrap();
        found = Game::discover(&found.root).unwrap();
        for release in manifest_folders(&found, &dir.path().join("own")) {
            assert_eq!(
                fs::read(release.join("easywolf.toml")).unwrap(),
                b"preset = \"minimal\"\n",
                "{}",
                release.display()
            );
        }

        found.pack_config_override = Some(b"preset = \"kiosk\"\n".to_vec());
        for release in manifest_folders(&found, &dir.path().join("override")) {
            assert_eq!(
                fs::read(release.join("easywolf.toml")).unwrap(),
                b"preset = \"kiosk\"\n",
                "{}",
                release.display()
            );
        }
    }

    fn embedding() -> DesktopPackOptions {
        DesktopPackOptions {
            embed_config: true,
            ..DesktopPackOptions::default()
        }
    }

    fn game_with_manifest(text: &[u8]) -> (tempfile::TempDir, Game) {
        let (dir, mut found) = game(true);
        found.pack_config_override = Some(text.to_vec());
        (dir, found)
    }

    #[test]
    fn a_windows_release_can_carry_the_manifest_in_the_exe_instead_of_a_file() {
        let (dir, found) = game_with_manifest(b"preset = \"kiosk\"\n");
        let profile = CompressProfile::None;
        let release = assemble_windows_with_options(
            &found,
            &minimal_pe(true),
            &dir.path().join("embed"),
            profile,
            &embedding(),
        )
        .unwrap();
        let exe = fs::read(release.join("Game.exe")).unwrap();
        assert_eq!(
            pe_rsrc::read_rcdata(&exe, pe_rsrc::RCDATA_MANIFEST_ID),
            Some(b"preset = \"kiosk\"\n".to_vec())
        );
        assert!(!release.join("easywolf.toml").exists(), "no loose copy");
        assert!(release.join("Game.ini").is_file());
        let own = extract_icon_entries(&fs::read(found.game_exe.as_ref().unwrap()).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(extract_icon_entries(&exe).unwrap().unwrap(), own);

        // Off (the default): the file is written and the exe holds no resource of the kind.
        let plain = assemble_windows_with_compress(
            &found,
            &minimal_pe(false),
            &dir.path().join("plain"),
            profile,
        )
        .unwrap();
        assert!(plain.join("easywolf.toml").is_file());
        let exe = fs::read(plain.join("Game.exe")).unwrap();
        assert_eq!(pe_rsrc::read_rcdata(&exe, 1), None);

        // Nothing to embed: no resource and no file.
        let (dir, none) = game(true);
        let bare = assemble_windows_with_options(
            &none,
            &minimal_pe(false),
            &dir.path().join("o"),
            profile,
            &embedding(),
        )
        .unwrap();
        assert_eq!(
            pe_rsrc::read_rcdata(&fs::read(bare.join("Game.exe")).unwrap(), 1),
            None
        );
        assert!(!bare.join("easywolf.toml").exists());
    }

    #[test]
    fn the_elf_trailer_round_trips_and_a_bad_crc_is_refused() {
        let exe = b"\x7fELF-binary-bytes";
        let payload = b"[ui]\nsettings_menu = false\n";
        let embedded = append_elf_trailer(exe, payload).unwrap();
        assert_eq!(embedded.len(), exe.len() + payload.len() + ELF_TRAILER_LEN);
        assert!(embedded.starts_with(exe));
        assert!(embedded.ends_with(b"EWCFG1\0\0"));
        assert_eq!(read_elf_trailer(&embedded), Some(payload.to_vec()));
        // The layout: length and CRC-32, little endian, before the magic.
        let tail = &embedded[embedded.len() - ELF_TRAILER_LEN..];
        assert_eq!(
            u32::from_le_bytes(tail[..4].try_into().unwrap()) as usize,
            payload.len()
        );
        assert_eq!(
            u32::from_le_bytes(tail[4..8].try_into().unwrap()),
            crc32fast::hash(payload)
        );

        // A flipped payload byte, a flipped CRC byte, or a changed length: refused.
        let mut flipped = embedded.clone();
        flipped[exe.len() + 3] ^= 0x01;
        assert_eq!(read_elf_trailer(&flipped), None);
        let mut bad_crc = embedded.clone();
        let at = embedded.len() - 9;
        bad_crc[at] ^= 0xff;
        assert_eq!(read_elf_trailer(&bad_crc), None);
        let mut too_long = embedded.clone();
        let at = embedded.len() - ELF_TRAILER_LEN;
        too_long[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read_elf_trailer(&too_long), None);
        // No magic, too short, empty.
        assert_eq!(read_elf_trailer(exe), None);
        assert_eq!(read_elf_trailer(b"EWCFG1\0\0"), None);
        assert_eq!(read_elf_trailer(b""), None);
        // An empty payload is a payload.
        assert_eq!(
            read_elf_trailer(&append_elf_trailer(exe, b"").unwrap()),
            Some(Vec::new())
        );
        // Appending to an executable that has a trailer replaces it.
        let again = append_elf_trailer(&embedded, b"new").unwrap();
        assert_eq!(read_elf_trailer(&again), Some(b"new".to_vec()));
        assert_eq!(again.len(), exe.len() + 3 + ELF_TRAILER_LEN);
        for len in 0..embedded.len() {
            let _ = read_elf_trailer(&embedded[..len]);
        }
    }

    #[test]
    fn a_linux_release_can_carry_the_manifest_as_a_trailer_instead_of_a_file() {
        let (dir, found) = game_with_manifest(b"preset = \"minimal\"\n");
        let release = assemble_linux_with_options(
            &found,
            b"\x7fELFbinary",
            &dir.path().join("embed"),
            CompressProfile::None,
            &embedding(),
        )
        .unwrap();
        let exe = fs::read(release.join("Game")).unwrap();
        assert!(exe.starts_with(b"\x7fELFbinary"));
        assert_eq!(
            read_elf_trailer(&exe),
            Some(b"preset = \"minimal\"\n".to_vec())
        );
        assert!(!release.join("easywolf.toml").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(release.join("Game"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        let plain = assemble_linux(&found, b"\x7fELFbinary", &dir.path().join("plain")).unwrap();
        assert_eq!(fs::read(plain.join("Game")).unwrap(), b"\x7fELFbinary");
        assert!(plain.join("easywolf.toml").is_file());
        // Nothing to embed: the binary is the template's.
        let (dir, none) = game(true);
        let bare = assemble_linux_with_options(
            &none,
            b"\x7fELFbinary",
            &dir.path().join("o"),
            CompressProfile::None,
            &embedding(),
        )
        .unwrap();
        assert_eq!(fs::read(bare.join("Game")).unwrap(), b"\x7fELFbinary");
    }

    #[test]
    fn a_macos_bundle_keeps_the_manifest_a_file_and_the_binary_untouched() {
        let (dir, found) = game_with_manifest(b"preset = \"commercial\"\n");
        let binary = [0xcf, 0xfa, 0xed, 0xfe, 1, 2];
        let options = DesktopPackOptions {
            version: Some("2.1.0 & <beta>".to_string()),
            version_code: Some(42),
            ..embedding()
        };
        let app = assemble_macos_with_options(
            &found,
            &binary,
            &dir.path().join("out"),
            CompressProfile::None,
            &options,
        )
        .unwrap();
        let contents = app.join("Contents");
        assert_eq!(fs::read(contents.join("MacOS/Game")).unwrap(), binary);
        assert_eq!(
            fs::read(contents.join("Resources/easywolf.toml")).unwrap(),
            b"preset = \"commercial\"\n"
        );
        let plist = fs::read_to_string(contents.join("Info.plist")).unwrap();
        assert!(plist.contains(
            "<key>CFBundleShortVersionString</key>\n    <string>2.1.0 &amp; &lt;beta&gt;</string>"
        ));
        assert!(plist.contains("<key>CFBundleVersion</key>\n    <string>42</string>"));
    }

    #[test]
    fn the_plist_versions_default_to_1_0_0_and_are_set_independently() {
        let plain = info_plist("T");
        assert_eq!(plain, info_plist_with_version("T", None, None));
        assert_eq!(plain.matches("<string>1.0.0</string>").count(), 2);
        let version = info_plist_with_version("T", Some("3.2"), None);
        assert!(version.contains("CFBundleShortVersionString</key>\n    <string>3.2</string>"));
        assert!(version.contains("CFBundleVersion</key>\n    <string>1.0.0</string>"));
        let code = info_plist_with_version("T", None, Some(7));
        assert!(code.contains("CFBundleVersion</key>\n    <string>7</string>"));
        assert!(code.contains("CFBundleShortVersionString</key>\n    <string>1.0.0</string>"));
        let control = info_plist_with_version("T", Some("1\n2"), None);
        assert!(control.contains("<string>1 2</string>"));
    }
}
