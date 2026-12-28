//! `--pack`: turns a WOLF RPG game folder into standalone builds (Windows, Linux, macOS, Android,
//! Web) by repacking the released `EasyWolf` runtimes with [`wolf_packer`]. The command line runs it
//! headlessly ([`run_cli`]); the shelf's Export sheet runs it on a worker thread ([`spawn`]).
//!
//! The builds' `easywolf.toml` is settled here ([`wolf_host::pack_config`]): the one the Export
//! sheet edited, else `--config`, else the game's own, with `--preset` over it. It is read,
//! checked and written out again, and [`wolf_packer`] carries those bytes. What the manifest's
//! `[branding]`, `[platform.android.features]` and splash say of a package is handed to
//! [`wolf_packer`] in its own terms ([`desktop::DesktopPackOptions`], [`apk::ApkPackMeta`],
//! [`web::WebPackMeta`]), which knows nothing of the manifest's format.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use wolf_core::KeyRequirements;
use wolf_host::game_controls::ControlsScanner;
use wolf_host::pack_config::{
    BrandingConfig, PackConfig, PackPreset, PackWarning, SplashConfig, TargetPlatform,
};
use wolf_packer::apk::{self, ApkPackMeta};
use wolf_packer::compress::CompressProfile;
use wolf_packer::desktop::{self, DesktopPackOptions};
use wolf_packer::discovery::Game;
use wolf_packer::sign::{CREATOR_KEY_FILE, SigningKey};
use wolf_packer::web::{self, WebPackMeta};

pub use crate::templates::Arch;
use crate::templates::{Fetch, Http, Offline, Source, Templates};
use crate::unpack::{self, Scope, Unpacked};

/// A platform a game can be packaged for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// `Game.exe` (the 64-bit Windows runtime with the game's icon) beside the game's files.
    Windows,
    /// `Game` and a `.desktop` entry beside the game's files.
    Linux,
    /// A `<Title>.app` bundle.
    MacOs,
    /// A signed `.apk` with the game inside.
    Android,
    /// A static site (a PWA) that boots the game by itself.
    Web,
}

impl Target {
    /// Every target, in the order the sheet lists them.
    pub const ALL: [Self; 5] = [
        Self::Windows,
        Self::Linux,
        Self::MacOs,
        Self::Android,
        Self::Web,
    ];

    /// The platform whose part of a manifest a build of this target follows.
    pub const fn platform(self) -> TargetPlatform {
        match self {
            Self::Windows | Self::Linux | Self::MacOs => TargetPlatform::Desktop,
            Self::Android => TargetPlatform::Android,
            Self::Web => TargetPlatform::Web,
        }
    }

    /// The spelling of `--targets`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::MacOs => "macos",
            Self::Android => "android",
            Self::Web => "web",
        }
    }

    /// What the player is told.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Linux => "Linux",
            Self::MacOs => "macOS",
            Self::Android => "Android",
            Self::Web => "Web",
        }
    }

    /// The release file this target is made from on processor `arch`: the Windows and Linux
    /// runtimes come once per architecture, the others are one file for all.
    ///
    /// # Errors
    /// A sentence: the release has no runtime of that target for `arch` (Linux on x86).
    pub fn artifact(self, arch: Arch) -> Result<&'static str, String> {
        match self {
            Self::Windows => Ok(arch.windows_artifact()),
            Self::Linux => arch.linux_artifact(),
            Self::MacOs => Ok("easywolf-macos-universal.zip"),
            Self::Android => Ok("easywolf-android.apk"),
            Self::Web => Ok("easywolf-web.zip"),
        }
    }
}

/// The release file of the macOS runtime as a bare binary, which a template folder may hold
/// instead of the zip.
const MACOS_BINARY: &str = "easywolf-macos-universal";

/// `text` (`windows,linux`, or `all`) as targets, in the order of [`Target::ALL`], each once.
///
/// # Errors
/// A sentence naming the spelling that is none.
pub fn parse_targets(text: &str) -> Result<Vec<Target>, String> {
    let mut wanted = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        if part.eq_ignore_ascii_case("all") {
            wanted.extend(Target::ALL);
            continue;
        }
        let target = Target::ALL
            .into_iter()
            .find(|target| target.name().eq_ignore_ascii_case(part))
            .ok_or_else(|| {
                format!("\"{part}\" is not a target (windows, linux, macos, android, web, all)")
            })?;
        wanted.push(target);
    }
    if wanted.is_empty() {
        return Err("no target named (windows, linux, macos, android, web, all)".to_owned());
    }
    Ok(Target::ALL
        .into_iter()
        .filter(|target| wanted.contains(target))
        .collect())
}

/// How hard the release's assets are recompressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Compress {
    /// The original files (the fastest).
    #[default]
    None,
    /// Lossless PNG.
    Lossless,
    /// Lossless PNG, and a lossless audio remux in the desktop builds when `ffmpeg` is on the `PATH`.
    Balanced,
    /// 8-bit PNG.
    Lossy,
}

impl From<Compress> for CompressProfile {
    fn from(compress: Compress) -> Self {
        match compress {
            Compress::None => Self::None,
            Compress::Lossless => Self::Lossless,
            Compress::Balanced => Self::Balanced,
            Compress::Lossy => Self::Lossy,
        }
    }
}

/// What a packaging run is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRequest {
    /// The game's folder, or its `.zip`, `.7z` or `.rar` archive (unpacked to a temporary folder
    /// for the run).
    pub game: PathBuf,
    /// The title to give it, when it is not the game's own.
    pub title: Option<String>,
    /// The platforms.
    pub targets: Vec<Target>,
    /// Where the builds go.
    pub out: PathBuf,
    /// The compression profile.
    pub compress: Compress,
    /// The processor of the Windows and Linux runtimes.
    pub arch: Arch,
    /// Where the templates come from.
    pub source: Source,
    /// The Android signing key (PEM) of the creator's own; `None` for the automatic creator key.
    pub android_key: Option<PathBuf>,
    /// Where the automatic creator key is kept (`creator-signing.pem`).
    pub creator_key: Option<PathBuf>,
    /// The `easywolf.toml` the builds get, in place of the game's own.
    pub config: Option<PathBuf>,
    /// A SoundFont (`.sf2`) for the MIDI music of a game whose folder holds none.
    pub soundfont: Option<PathBuf>,
    /// The preset of the builds' manifest, over the one its file names.
    pub preset: Option<PackPreset>,
    /// The builds' manifest itself, as the Export sheet's distribution profile made it: over
    /// `config` and `preset` when there is one.
    pub manifest: Option<PackConfig>,
    /// Carry the manifest inside the Windows and Linux executables instead of beside them
    /// (`--embed-config`); the macOS bundle keeps the file.
    pub embed_config: bool,
    /// Put the save files of the game's folder in the builds too (`--include-saves`). Without
    /// it they are left out, and the run names them.
    pub include_saves: bool,
}

/// What a run made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// What was made: the target and its output path.
    pub done: Vec<(Target, PathBuf)>,
    /// The targets that failed, and why.
    pub failed: Vec<(Target, String)>,
    /// Things the creator should know.
    pub notes: Vec<String>,
    /// What in the manifest will not do what it seems to, for the platforms built.
    pub warnings: Vec<String>,
}

impl Outcome {
    /// One line for a banner: what was made and what failed.
    pub fn summary(&self) -> String {
        let mut lines: Vec<String> = self
            .done
            .iter()
            .map(|(target, path)| format!("{}: {}", target.label(), plain_path(path).display()))
            .collect();
        lines.extend(
            self.failed
                .iter()
                .map(|(target, error)| format!("{} failed: {error}", target.label())),
        );
        lines.extend(self.notes.iter().cloned());
        lines.extend(self.warnings.iter().map(|text| format!("warning: {text}")));
        lines.join("\n")
    }
}

/// What the sheet shows of a game before it is packaged.
#[derive(Debug, Clone)]
pub struct GameInfo {
    /// The game's own title.
    pub title: String,
    /// "Data folder, 2 .wolf archives, 143 MB".
    pub summary: String,
    /// Its icon as PNG.
    pub icon_png: Vec<u8>,
    /// What packaging reads: the game's folder, or the archive it is unpacked from.
    pub root: PathBuf,
    /// The folder name the builds are kept under.
    pub safe_name: String,
    /// The text of the game's own `easywolf.toml`, when it has one that can be read (an
    /// archive's too).
    pub manifest: Option<String>,
    /// The folder the game's `easywolf.toml` is kept in: the game's folder; `None` for an
    /// archive, which is not written into.
    pub manifest_dir: Option<PathBuf>,
}

fn size_text(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= 1024 * MB {
        format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64)
    } else {
        format!("{} MB", bytes.div_ceil(MB).max(1))
    }
}

/// The summary line of a game: "Data folder, 2 files, .wolf archives: 1, 143 MB".
fn summary_of(data_files: Option<usize>, archives: usize, bytes: u64) -> String {
    let mut parts = Vec::new();
    if let Some(files) = data_files {
        parts.push(format!("Data folder, {files} files"));
    }
    if archives > 0 {
        parts.push(format!(".wolf archives: {archives}"));
    }
    parts.push(size_text(bytes));
    parts.join(", ")
}

/// The game at `path` as a [`Game`]: a folder is read where it is; a `.zip`, `.7z` or `.rar`
/// archive is unpacked (as `scope` says) first, and the [`Unpacked`] that is returned with it
/// holds the files: it must outlive every use of the game.
fn open_game(path: &Path, scope: Scope) -> Result<(Game, Option<Unpacked>), String> {
    if unpack::is_archive(path) {
        let unpacked = unpack::unpack(path, scope)?;
        let game = Game::discover(&unpacked.root).map_err(|error| error.to_string())?;
        Ok((game, Some(unpacked)))
    } else {
        let game = Game::discover(path).map_err(|error| error.to_string())?;
        Ok((game, None))
    }
}

/// What the game at `path` (a folder, or a `.zip`, `.7z` or `.rar` archive) is.
///
/// # Errors
/// A sentence: the path is no folder or archive, or holds no WOLF RPG game.
pub fn inspect(path: &Path) -> Result<GameInfo, String> {
    let (game, unpacked) = open_game(path, Scope::Preview)?;
    let summary = match &unpacked {
        // The archive was only partly unpacked: its listing tells what it holds.
        Some(unpacked) => {
            let stats = unpacked.stats;
            summary_of(
                (game.data_dir.is_some() || stats.data_files > 0).then_some(stats.data_files),
                stats.archives,
                stats.bytes,
            )
        }
        None => {
            let files = game.data_files().map_err(|error| error.to_string())?;
            let archives = game.archive_files();
            let bytes: u64 = files
                .iter()
                .chain(&archives)
                .filter_map(|file| std::fs::metadata(&file.source).ok())
                .map(|meta| meta.len())
                .sum();
            summary_of(
                game.data_dir.is_some().then_some(files.len()),
                archives.len(),
                bytes,
            )
        }
    };
    let manifest =
        (game.pack_config.as_deref()).and_then(|path| std::fs::read_to_string(path).ok());
    Ok(GameInfo {
        title: game.label(),
        summary,
        icon_png: game.icon().png,
        safe_name: game.safe_name(),
        manifest,
        manifest_dir: unpacked.is_none().then(|| game.root.clone()),
        // The temporary folder of an archive is gone when this returns: the archive is the source.
        root: if unpacked.is_some() {
            path.to_path_buf()
        } else {
            game.root
        },
    })
}

/// Where a game's builds go when the creator says nothing: `EasyWolf-Exports/<name>` on the
/// Desktop when there is one in `home`, else beside the game's folder.
pub fn default_out_dir(game_root: &Path, safe_name: &str, home: Option<&Path>) -> PathBuf {
    let base = home
        .map(|home| home.join("Desktop"))
        .filter(|desktop| desktop.is_dir())
        .or_else(|| game_root.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    plain_path(&base.join("EasyWolf-Exports").join(safe_name))
}

/// `path` as a person writes it: without the `\\?\` form Windows gives a resolved path.
pub fn plain_path(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        // Only a drive letter has a plain form; a volume GUID does not.
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The manifest of a run's builds: the one the Export sheet made, else the file of `--config`,
/// else the game's own, with the preset of `--preset`; `--preset` without a file makes one. `None`
/// when there is none of these: the builds then have no manifest.
///
/// # Errors
/// A sentence: the file cannot be read as text.
pub fn pack_config(request: &PackRequest, game: &Game) -> Result<Option<PackConfig>, String> {
    if let Some(manifest) = &request.manifest {
        return Ok(Some(manifest.clone()));
    }
    let file = request.config.as_deref().or(game.pack_config.as_deref());
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let mut config = file
        .map(read)
        .transpose()?
        .map(|text| PackConfig::parse(&text));
    if let Some(preset) = request.preset {
        config.get_or_insert_default().preset = preset;
    }
    Ok(config)
}

/// What the key input commands of `game` read; `None` when that cannot be told without opening
/// its archives, or there is nothing to read.
fn key_requirements(game: &Game) -> Option<KeyRequirements> {
    let data = game.data_dir.as_deref()?;
    if !game.archives.is_empty() {
        return None;
    }
    let mut scanner = ControlsScanner::new(wolf_host::open_dir_files(data));
    scanner.step(usize::MAX)
}

/// The warnings of `config` that concern one of `targets`. The game is only scanned when what it
/// reads can change them.
fn pack_warnings(config: &PackConfig, game: &Game, targets: &[Target]) -> Vec<PackWarning> {
    let built = |warning: &PackWarning| {
        targets
            .iter()
            .any(|target| target.platform() == warning.platform())
    };
    let mut warnings = config.validate(None);
    let by_reads = |warning: &PackWarning| *warning == PackWarning::TouchSoftlock && built(warning);
    if warnings.iter().any(by_reads) {
        warnings = config.validate(key_requirements(game));
    }
    warnings.retain(built);
    warnings
}

/// Settles the builds' manifest and hands it to the packer with `game`. Returns what to warn the
/// creator of, and the manifest itself (`None` when the builds have none).
fn apply_pack_config(
    request: &PackRequest,
    game: &mut Game,
) -> Result<(Vec<String>, Option<PackConfig>), String> {
    let Some(config) = pack_config(request, game)? else {
        return Ok((Vec::new(), None));
    };
    let warnings = pack_warnings(&config, game, &request.targets);
    game.pack_config_override = Some(config.to_toml().into_bytes());
    let warnings = warnings.iter().map(ToString::to_string).collect();
    Ok((warnings, Some(config)))
}

/// The longest splash image the packer takes: it ships in every Android and Web build.
const MAX_SPLASH_BYTES: u64 = 8 * 1024 * 1024;

/// The title the manifest's `branding.window_title` gives the builds' labels, unless the request
/// names a title of its own.
fn window_title<'a>(request: &PackRequest, config: Option<&'a PackConfig>) -> Option<&'a str> {
    if request
        .title
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty())
    {
        return None;
    }
    let title = config?.branding.window_title.as_deref()?.trim();
    (!title.is_empty()).then_some(title)
}

/// The splash image of `branding`, read from the game's folder: a PNG or a JPEG.
///
/// # Errors
/// A sentence when the image cannot be read, is too large or is neither a PNG nor a JPEG.
fn read_splash(game: &Game, branding: &BrandingConfig) -> Result<Option<Vec<u8>>, String> {
    let Some(image) = branding.splash.image.as_deref() else {
        return Ok(None);
    };
    let relative = SplashConfig::sanitize_image(image).ok_or_else(|| {
        format!("branding splash_image \"{image}\" is not a path inside the game's folder")
    })?;
    let path = game.root.join(&relative);
    let size = std::fs::metadata(&path)
        .map_err(|error| format!("splash image {}: {error}", path.display()))?
        .len();
    if size > MAX_SPLASH_BYTES {
        return Err(format!(
            "splash image {relative} is {size} bytes; the most is {MAX_SPLASH_BYTES}"
        ));
    }
    let bytes = read(&path)?;
    let png = bytes.starts_with(&[0x89, b'P', b'N', b'G']);
    if !png && !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(format!(
            "splash image {relative} is not a PNG or JPEG image"
        ));
    }
    Ok(Some(bytes))
}

/// What the manifest asks of a Windows, Linux or macOS build.
fn desktop_options(request: &PackRequest, config: Option<&PackConfig>) -> DesktopPackOptions {
    DesktopPackOptions {
        embed_config: request.embed_config,
        version: config.and_then(|config| config.branding.version.clone()),
        version_code: config.and_then(|config| config.branding.version_code),
    }
}

/// What the manifest asks of the APK: its id, version, orientation, permissions and splash.
/// `title` is a label the manifest gives, which must not move the default application id (it
/// hashes the label: an app updated under a new id is another app).
fn apk_meta(
    game: &Game,
    config: Option<&PackConfig>,
    title: Option<&str>,
) -> Result<ApkPackMeta, String> {
    let Some(config) = config else {
        return Ok(ApkPackMeta::default());
    };
    let branding = &config.branding;
    let features = config.android_features.resolve(config.preset);
    Ok(ApkPackMeta {
        package_id: branding
            .package_id
            .clone()
            .or_else(|| title.map(|_| game.package_id())),
        version_name: branding.version.clone(),
        version_code: branding.version_code,
        orientation_code: Some(features.orientation.manifest_code()),
        strip_internet: !features.internet,
        strip_vibrate: !features.vibrate,
        splash_bytes: read_splash(game, branding)?,
    })
}

/// What the manifest asks of the web page: its title, description, author, colors, splash and
/// links.
fn web_meta(
    game: &Game,
    config: Option<&PackConfig>,
    title: Option<&str>,
) -> Result<WebPackMeta, String> {
    let Some(config) = config else {
        return Ok(WebPackMeta::default());
    };
    let branding = &config.branding;
    Ok(WebPackMeta {
        title: title.map(str::to_owned),
        description: branding.description.clone(),
        author: branding.author.clone(),
        theme_color: branding.accent_color.as_ref().map(|color| color.to_hex()),
        background_color: branding
            .splash
            .background
            .as_ref()
            .map(|color| color.to_hex()),
        splash_bytes: read_splash(game, branding)?,
        splash_duration_ms: branding.splash.duration_or_default(),
        links: branding
            .links
            .iter()
            .map(|link| (link.label.clone(), link.url.clone()))
            .collect(),
    })
}

/// What a run tells the creator about `--embed-config`, which not every build can honour.
fn embed_notes(request: &PackRequest, config: Option<&PackConfig>) -> Vec<String> {
    let built = |target: Target| request.targets.contains(&target);
    let mut notes = Vec::new();
    if !request.embed_config {
        return notes;
    }
    if config.is_none() && (built(Target::Windows) || built(Target::Linux)) {
        notes.push("--embed-config: the game has no easywolf.toml to embed".to_owned());
    }
    if built(Target::MacOs) {
        notes.push(
            "--embed-config: the macOS bundle keeps easywolf.toml as a file, to keep its \
             signature valid"
                .to_owned(),
        );
    }
    notes
}

/// What a run tells the creator about the game's save files: which were left out, or which of
/// the included ones a build cannot take.
fn save_notes(game: &Game, request: &PackRequest) -> Option<String> {
    let left = game.saves_left_out();
    if !left.is_empty() {
        return Some(format!(
            "Left out the save files (--include-saves packs them): {}",
            left.join(", ")
        ));
    }
    let outside: Vec<String> = game
        .outside_saves()
        .into_iter()
        .map(|file| file.path)
        .collect();
    let cannot = |target: &Target| matches!(target, Target::Android | Target::Web);
    (!outside.is_empty() && request.targets.iter().any(cannot)).then(|| {
        format!(
            "Android and Web builds take only the save files inside Data, not: {}",
            outside.join(", ")
        )
    })
}

/// Makes one target.
fn make<F: Fetch>(
    target: Target,
    game: &Game,
    request: &PackRequest,
    config: Option<&PackConfig>,
    templates: &Templates<F>,
    say: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let failed = |error: wolf_packer::error::PackError| error.to_string();
    let profile = CompressProfile::from(request.compress);
    let template = match templates.template(target.artifact(request.arch)?, say) {
        Ok(path) => path,
        // A template folder may hold the macOS runtime as the bare binary the zip contains.
        Err(error) if target == Target::MacOs => match &request.source {
            Source::Dir(dir) if dir.join(MACOS_BINARY).is_file() => dir.join(MACOS_BINARY),
            _ => return Err(error),
        },
        Err(error) => return Err(error),
    };
    say(&format!("Packaging for {}...", target.label()));
    let options = desktop_options(request, config);
    let title = window_title(request, config);
    match target {
        Target::Windows => desktop::assemble_windows_with_options(
            game,
            &read(&template)?,
            &request.out,
            profile,
            &options,
        ),
        Target::Linux => desktop::assemble_linux_with_options(
            game,
            &read(&template)?,
            &request.out,
            profile,
            &options,
        ),
        Target::MacOs => {
            let bytes = read(&template)?;
            let binary = if template.extension().is_some_and(|ext| ext == "zip") {
                desktop::macos_binary_from_zip(&bytes).map_err(failed)?
            } else {
                bytes
            };
            desktop::assemble_macos_with_options(game, &binary, &request.out, profile, &options)
        }
        Target::Web => {
            let meta = web_meta(game, config, title)?;
            web::assemble_web_with_meta(game, &read(&template)?, &request.out, profile, &meta)
        }
        Target::Android => {
            let key = match (&request.android_key, &request.creator_key) {
                (Some(path), _) => SigningKey::from_files(path, None),
                (None, Some(path)) => SigningKey::load_or_create(path),
                (None, None) => SigningKey::generate(),
            }
            .map_err(failed)?;
            let output = request.out.join(format!("{}.apk", game.safe_name()));
            let meta = apk_meta(game, config, title)?;
            // The manifest's title is the app's label; the folder and file names stay the game's.
            let titled = title.map(|title| Game {
                title: Some(title.to_owned()),
                ..game.clone()
            });
            let source = titled.as_ref().unwrap_or(game);
            apk::package_apk_with_meta(source, &template, &key, &output, profile, &meta)
                .map(|_| output)
        }
    }
    .map_err(failed)
}

/// Gives a game whose folder holds no SoundFont the one the creator named.
fn add_soundfont(game: &mut Game, soundfont: Option<&Path>) -> Result<(), String> {
    let Some(path) = soundfont else {
        return Ok(());
    };
    if !path.is_file() {
        return Err(format!("{}: the SoundFont is not a file", path.display()));
    }
    if game.soundfonts.is_empty() {
        game.soundfonts.push(path.to_path_buf());
    }
    Ok(())
}

/// Packages the game of `request` for each of its targets. A target that fails does not stop the
/// others; it is listed in [`Outcome::failed`]. `say` is told what is happening.
///
/// # Errors
/// A sentence when the game cannot be read at all.
pub fn run<F: Fetch>(
    request: &PackRequest,
    templates: &Templates<F>,
    say: &mut dyn FnMut(&str),
) -> Result<Outcome, String> {
    if request.targets.is_empty() {
        return Err("no platform chosen".to_owned());
    }
    // An archive's files are deleted when `_unpacked` is dropped: it lives until the run ends.
    let (mut game, _unpacked) = open_game(&request.game, Scope::Release)?;
    add_soundfont(&mut game, request.soundfont.as_deref())?;
    game.include_saves = request.include_saves;
    if let Some(title) = request.title.as_deref().filter(|t| !t.trim().is_empty()) {
        game.title = Some(title.to_owned());
    }
    let (warnings, config) = apply_pack_config(request, &mut game)?;
    let mut outcome = Outcome {
        warnings,
        notes: embed_notes(request, config.as_ref()),
        ..Outcome::default()
    };
    outcome.notes.extend(save_notes(&game, request));
    // Before anything is written, so that the creator can still stop the run.
    for warning in &outcome.warnings {
        eprintln!("warning: easywolf.toml: {warning}");
    }
    for &target in &request.targets {
        match make(target, &game, request, config.as_ref(), templates, say) {
            Ok(path) => outcome.done.push((target, path)),
            Err(error) => outcome.failed.push((target, error)),
        }
    }
    Ok(outcome)
}

/// A message from a packaging worker.
#[derive(Debug)]
pub enum Update {
    /// What the worker is doing.
    Progress(String),
    /// The run ended.
    Done(Result<Outcome, String>),
}

/// A packaging run on a worker thread.
pub struct Job {
    updates: Receiver<Update>,
}

impl Job {
    /// What the worker has said since the last call.
    pub fn poll(&self) -> Vec<Update> {
        self.updates.try_iter().collect()
    }
}

/// Starts `request` on a worker thread, with templates cached below `cache`.
pub fn spawn(request: PackRequest, cache: Option<PathBuf>) -> Job {
    let (sender, updates) = channel();
    std::thread::spawn(move || work(&request, cache, &sender));
    Job { updates }
}

fn work(request: &PackRequest, cache: Option<PathBuf>, sender: &Sender<Update>) {
    let mut say = |text: &str| {
        let _ = sender.send(Update::Progress(text.to_owned()));
    };
    let result = run_with_network(request, cache, &mut say);
    let _ = sender.send(Update::Done(result));
}

/// [`run`] with the network a request needs: none for a template folder, HTTPS for the release.
fn run_with_network(
    request: &PackRequest,
    cache: Option<PathBuf>,
    say: &mut dyn FnMut(&str),
) -> Result<Outcome, String> {
    match &request.source {
        Source::Dir(_) => run(
            request,
            &Templates::new(request.source.clone(), cache, Offline),
            say,
        ),
        Source::Release { .. } => run(
            request,
            &Templates::new(request.source.clone(), cache, Http::new()),
            say,
        ),
    }
}

/// Where the automatic Android key is kept below `data_home`.
pub fn creator_key_path(data_home: Option<&Path>) -> Option<PathBuf> {
    data_home.map(|home| home.join("easywolf").join(CREATOR_KEY_FILE))
}

/// The folder-opening program of the system and what it is given, for "Open Output Folder".
pub fn open_command(folder: &Path) -> (&'static str, Vec<std::ffi::OsString>) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    (program, vec![folder.as_os_str().to_owned()])
}

/// Opens `folder` in the system's file manager.
///
/// # Errors
/// A sentence when the program cannot be started.
pub fn open_folder(folder: &Path) -> Result<(), String> {
    let (program, args) = open_command(folder);
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(drop)
        .map_err(|error| format!("could not open {}: {error}", folder.display()))
}

/// Runs a packaging request from the command line and prints where each build went.
///
/// # Errors
/// A sentence when the game cannot be read or a target fails.
pub fn run_cli(request: &PackRequest, cache: Option<PathBuf>) -> Result<(), String> {
    let outcome = run_with_network(request, cache, &mut |text| println!("{text}"))?;
    for (target, path) in &outcome.done {
        println!("{}: {}", target.label(), plain_path(path).display());
    }
    for note in &outcome.notes {
        println!("note: {note}");
    }
    if outcome.failed.is_empty() {
        println!("Done: {}", plain_path(&request.out).display());
        Ok(())
    } else {
        Err(outcome
            .failed
            .iter()
            .map(|(target, error)| format!("{} failed: {error}", target.label()))
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::templates::{SUMS_FILE, sha256_hex};
    use pretty_assertions::assert_eq;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A game folder with a loose `Data/BasicData` file.
    fn fake_game(root: &Path) -> PathBuf {
        let game = root.join("My Game");
        fs::create_dir_all(game.join("Data/BasicData")).unwrap();
        fs::write(game.join("Data/BasicData/Game.dat"), b"not a real Game.dat").unwrap();
        fs::write(game.join("Data/BasicData/note.txt"), b"x").unwrap();
        game
    }

    fn request(
        game: PathBuf,
        out: PathBuf,
        templates: PathBuf,
        targets: Vec<Target>,
    ) -> PackRequest {
        PackRequest {
            game,
            title: Some("Fancy Title".to_owned()),
            targets,
            out,
            compress: Compress::None,
            arch: Arch::X86_64,
            source: Source::Dir(templates),
            android_key: None,
            creator_key: None,
            soundfont: None,
            include_saves: false,
            config: None,
            preset: None,
            manifest: None,
            embed_config: false,
        }
    }

    struct NoNetwork;
    impl Fetch for NoNetwork {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, String> {
            panic!("no request expected: {url}")
        }
    }

    #[test]
    fn a_resolved_windows_path_is_shown_plain() {
        for (from, to) in [
            (r"\\?\C:\Games\Out", r"C:\Games\Out"),
            (r"\\?\UNC\host\share\Out", r"\\host\share\Out"),
            (r"\\?\Volume{a}\Out", r"\\?\Volume{a}\Out"),
            ("/home/p/Out", "/home/p/Out"),
        ] {
            assert_eq!(plain_path(Path::new(from)), PathBuf::from(to), "{from}");
        }
    }

    #[test]
    fn targets_parse_in_the_sheets_order_without_repeats() {
        assert_eq!(
            parse_targets("web, windows,Windows"),
            Ok(vec![Target::Windows, Target::Web])
        );
        assert_eq!(parse_targets("all"), Ok(Target::ALL.to_vec()));
        assert!(parse_targets("windows,beos").unwrap_err().contains("beos"));
        assert!(parse_targets(" , ").is_err());
    }

    #[test]
    fn every_target_has_a_distinct_release_file() {
        let names: std::collections::HashSet<_> = Target::ALL
            .iter()
            .map(|target| target.artifact(Arch::X86_64).unwrap())
            .collect();
        assert_eq!(names.len(), 5);
    }

    #[test]
    fn the_architecture_picks_the_windows_and_linux_runtimes() {
        let windows = |arch| Target::Windows.artifact(arch);
        assert_eq!(windows(Arch::X86_64), Ok("easywolf-windows-x86_64.exe"));
        assert_eq!(windows(Arch::X86), Ok("easywolf-windows-x86.exe"));
        assert_eq!(windows(Arch::Arm64), Ok("easywolf-windows-arm64.exe"));
        let linux = |arch| Target::Linux.artifact(arch);
        assert_eq!(linux(Arch::X86_64), Ok("easywolf-linux-x86_64"));
        assert_eq!(linux(Arch::Arm64), Ok("easywolf-linux-arm64"));
        let error = linux(Arch::X86).unwrap_err();
        assert!(error.contains("Linux") && error.contains("x86"), "{error}");
        // One file for all processors.
        for arch in [Arch::X86_64, Arch::X86, Arch::Arm64] {
            assert_eq!(
                Target::MacOs.artifact(arch),
                Ok("easywolf-macos-universal.zip")
            );
            assert_eq!(Target::Android.artifact(arch), Ok("easywolf-android.apk"));
            assert_eq!(Target::Web.artifact(arch), Ok("easywolf-web.zip"));
        }
        assert_eq!(Arch::default(), Arch::X86_64);
    }

    #[test]
    fn the_compression_profiles_map_one_to_one() {
        assert_eq!(CompressProfile::from(Compress::None), CompressProfile::None);
        assert_eq!(
            CompressProfile::from(Compress::Lossless),
            CompressProfile::Lossless
        );
        assert_eq!(
            CompressProfile::from(Compress::Balanced),
            CompressProfile::Balanced
        );
        assert_eq!(
            CompressProfile::from(Compress::Lossy),
            CompressProfile::Lossy
        );
    }

    #[test]
    fn a_folder_without_a_game_is_refused() {
        let root = scratch("nogame");
        let error = inspect(&root).unwrap_err();
        assert!(!error.is_empty());
    }

    #[test]
    fn a_game_is_described_for_the_sheet() {
        let root = scratch("inspect");
        let game = fake_game(&root);
        let info = inspect(&game).unwrap();
        assert!(info.summary.contains("Data folder"), "{}", info.summary);
        assert!(info.summary.contains("MB"), "{}", info.summary);
        assert!(!info.icon_png.is_empty());
        assert!(!info.title.is_empty());
    }

    #[test]
    fn the_default_output_prefers_the_desktop_then_the_games_parent() {
        let root = scratch("outdir");
        let game = root.join("games/G");
        fs::create_dir_all(&game).unwrap();
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        assert_eq!(
            default_out_dir(&game, "G", Some(&home)),
            root.join("games/EasyWolf-Exports/G")
        );
        fs::create_dir_all(home.join("Desktop")).unwrap();
        assert_eq!(
            default_out_dir(&game, "G", Some(&home)),
            home.join("Desktop/EasyWolf-Exports/G")
        );
    }

    #[test]
    fn a_web_build_is_made_from_a_template_folder_offline() {
        let root = scratch("web");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        // A template with the one file the packer needs.
        let mut writer = wolf_packer::zip::ZipWriter::new(Vec::new());
        writer
            .add(
                "index.html",
                b"<html><head><title>x</title></head></html>",
                wolf_packer::zip::EntryOptions::stored(0),
            )
            .unwrap();
        let zip = writer.finish().unwrap();
        fs::write(
            templates.join(Target::Web.artifact(Arch::X86_64).unwrap()),
            &zip,
        )
        .unwrap();
        fs::write(
            templates.join(SUMS_FILE),
            format!(
                "{}  {}\n",
                sha256_hex(&zip),
                Target::Web.artifact(Arch::X86_64).unwrap()
            ),
        )
        .unwrap();
        let out = root.join("out");
        let request = request(game, out.clone(), templates.clone(), vec![Target::Web]);
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        let (target, path) = &outcome.done[0];
        assert_eq!(*target, Target::Web);
        // The packer canonicalizes the output folder (`/private/var` on macOS, `\\?\` on Windows).
        assert!(path.starts_with(out.canonicalize().unwrap()));
        assert!(path.join("index.html").is_file());
        assert!(path.join("game.zip").is_file());
        let index = fs::read_to_string(path.join("index.html")).unwrap();
        assert!(index.contains("Fancy Title"), "the typed title is used");
    }

    #[test]
    fn the_given_soundfont_reaches_a_game_that_has_none_and_never_replaces_its_own() {
        let root = scratch("soundfont");
        let (game, templates, _) = game_with_png(&root);
        let given = root.join("given.sf2");
        fs::write(&given, b"given").unwrap();
        let source = Templates::new(Source::Dir(templates.clone()), None, NoNetwork);
        let build = |name: &str, soundfont: &Path| {
            let mut request = request(
                game.clone(),
                root.join(name),
                templates.clone(),
                vec![Target::Linux],
            );
            request.soundfont = Some(soundfont.to_path_buf());
            run(&request, &source, &mut |_| {})
        };

        let outcome = build("given", &given).unwrap();
        assert_eq!(
            fs::read(outcome.done[0].1.join("given.sf2")).unwrap(),
            b"given"
        );

        fs::write(game.join("own.sf2"), b"own").unwrap();
        let outcome = build("own", &given).unwrap();
        assert!(outcome.done[0].1.join("own.sf2").is_file());
        assert!(!outcome.done[0].1.join("given.sf2").exists());

        fs::remove_file(game.join("own.sf2")).unwrap();
        let error = build("missing", &root.join("no.sf2")).unwrap_err();
        assert!(error.contains("no.sf2"), "{error}");
    }

    #[test]
    fn a_run_names_the_saves_it_left_out_and_packs_them_when_asked() {
        let root = scratch("saves");
        let (game, templates, _) = game_with_png(&root);
        for save in ["Data/Save/SaveData01.sav", "Save/System.sav"] {
            fs::create_dir_all(game.join(save).parent().unwrap()).unwrap();
            fs::write(game.join(save), b"save").unwrap();
        }
        let source = Templates::new(Source::Dir(templates.clone()), None, NoNetwork);
        let build = |include: bool, name: &str| {
            let mut request = request(
                game.clone(),
                root.join(name),
                templates.clone(),
                vec![Target::Linux],
            );
            request.include_saves = include;
            run(&request, &source, &mut |_| {}).unwrap()
        };

        let outcome = build(false, "without");
        let release = &outcome.done[0].1;
        assert!(!release.join("Data/Save/SaveData01.sav").exists());
        assert!(!release.join("Save/System.sav").exists());
        assert_eq!(
            outcome.notes,
            ["Left out the save files (--include-saves packs them): \
              Data/Save/SaveData01.sav, Save/System.sav"]
        );

        let outcome = build(true, "with");
        let release = &outcome.done[0].1;
        assert!(release.join("Data/Save/SaveData01.sav").is_file());
        assert!(release.join("Save/System.sav").is_file());
        assert!(outcome.notes.is_empty(), "{:?}", outcome.notes);
    }

    #[test]
    fn one_target_failing_does_not_stop_the_others() {
        let root = scratch("partial");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        let request = request(
            game,
            root.join("out"),
            templates.clone(),
            vec![Target::Windows, Target::Linux],
        );
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, Target::Windows);
        assert!(outcome.failed[0].1.contains("easywolf-windows-x86_64.exe"));
        assert_eq!(outcome.done.len(), 1);
        assert!(outcome.done[0].1.join("Game").is_file());
        assert!(outcome.summary().contains("Windows failed"));
    }

    /// A valid PNG of `size` x `size` pixels with a metadata chunk, which a lossless run drops.
    fn png_with_metadata(size: u32) -> Vec<u8> {
        use image::ImageEncoder as _;
        let mut raw = Vec::new();
        let image = image::RgbaImage::from_fn(size, size, |x, y| {
            image::Rgba([(x % 4) as u8 * 60, (y % 4) as u8 * 60, 7, 255])
        });
        image::codecs::png::PngEncoder::new_with_quality(
            &mut raw,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(image.as_raw(), size, size, image::ExtendedColorType::Rgba8)
        .unwrap();
        // A text chunk after the header (length, type, data, CRC; the CRC is not checked here).
        let text = b"Comment\0a comment that carries nothing a game shows";
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&u32::try_from(text.len()).unwrap().to_be_bytes());
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(text);
        let mut crc = Vec::from(&b"tEXt"[..]);
        crc.extend_from_slice(text);
        chunk.extend_from_slice(&png_crc(&crc).to_be_bytes());
        raw.splice(33..33, chunk);
        raw
    }

    fn png_crc(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    /// The game of `fake_game` with a PNG added, and the Linux template it needs.
    fn game_with_png(root: &Path) -> (PathBuf, PathBuf, Vec<u8>) {
        let game = fake_game(root);
        let png = png_with_metadata(64);
        fs::create_dir_all(game.join("Data/BasicData")).unwrap();
        fs::write(game.join("Data/BasicData/pic.png"), &png).unwrap();
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        (game, templates, png)
    }

    #[test]
    fn a_compression_profile_is_applied_to_the_build() {
        let root = scratch("compress");
        let (game, templates, png) = game_with_png(&root);
        let source = Templates::new(Source::Dir(templates.clone()), None, NoNetwork);
        let size_of = |profile: Compress, name: &str| {
            let mut request = request(
                game.clone(),
                root.join(name),
                templates.clone(),
                vec![Target::Linux],
            );
            request.compress = profile;
            let outcome = run(&request, &source, &mut |_| {}).unwrap();
            assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
            assert!(outcome.notes.is_empty(), "{:?}", outcome.notes);
            fs::read(outcome.done[0].1.join("Data/BasicData/pic.png")).unwrap()
        };
        assert_eq!(size_of(Compress::None, "none"), png, "none keeps the file");
        let lossless = size_of(Compress::Lossless, "lossless");
        assert!(
            lossless.len() < png.len(),
            "{} < {}",
            lossless.len(),
            png.len()
        );
        // The pixels are the same.
        let decode = |bytes: &[u8]| image::load_from_memory(bytes).unwrap().to_rgba8();
        assert_eq!(decode(&lossless), decode(&png));
        // The game's own folder is never touched.
        assert_eq!(fs::read(game.join("Data/BasicData/pic.png")).unwrap(), png);
    }

    #[test]
    fn every_target_is_made_with_the_profile_of_the_request() {
        // Windows, macOS and the Web fail on a fake template before they compress anything; the
        // Linux build shows the profile is passed on (the test above), and a note is no longer made.
        let root = scratch("profile-note");
        let (game, templates, _) = game_with_png(&root);
        let mut request = request(
            game,
            root.join("out"),
            templates.clone(),
            vec![Target::Linux],
        );
        request.compress = Compress::Lossy;
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(
            outcome
                .notes
                .iter()
                .all(|note| !note.contains("not applied"))
        );
    }

    #[test]
    fn a_linux_build_for_x86_fails_cleanly_and_the_others_go_on() {
        let root = scratch("linux-x86");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        let mut request = request(
            game,
            root.join("out"),
            templates.clone(),
            vec![Target::Windows, Target::Linux],
        );
        request.arch = Arch::X86;
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        let linux = outcome
            .failed
            .iter()
            .find(|(target, _)| *target == Target::Linux)
            .unwrap();
        assert!(linux.1.contains("no 32-bit"), "{}", linux.1);
        // Windows was asked for its own x86 file, not the x86_64 one.
        let windows = outcome
            .failed
            .iter()
            .find(|(target, _)| *target == Target::Windows)
            .unwrap();
        assert!(
            windows.1.contains("easywolf-windows-x86.exe"),
            "{}",
            windows.1
        );
    }

    #[test]
    fn the_arm64_runtime_is_the_one_a_linux_build_is_made_from() {
        let root = scratch("linux-arm64");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(templates.join("easywolf-linux-arm64"), b"\x7fELF arm").unwrap();
        let mut request = request(
            game,
            root.join("out"),
            templates.clone(),
            vec![Target::Linux],
        );
        request.arch = Arch::Arm64;
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        assert_eq!(
            fs::read(outcome.done[0].1.join("Game")).unwrap(),
            b"\x7fELF arm"
        );
    }

    /// The files of a loose game as a ZIP archive, below the folder `MyGame/`.
    fn game_zip() -> Vec<u8> {
        use wolf_host::sideload::test_support::zip;
        zip(&[
            (
                &b"MyGame/Data/BasicData/Game.dat"[..],
                &b"not a real Game.dat"[..],
                true,
            ),
            (b"MyGame/Data/BasicData/note.txt", b"x", true),
            (b"MyGame/Game.ini", b"[Game]\r\n", true),
            (b"MyGame/Readme.txt", b"read me", true),
        ])
    }

    #[test]
    fn an_archive_is_described_for_the_sheet_and_named_as_the_source() {
        let root = scratch("inspect-zip");
        let archive = root.join("Archive Name.zip");
        fs::write(&archive, game_zip()).unwrap();
        let info = inspect(&archive).unwrap();
        assert_eq!(info.root, archive, "the archive, not its temporary folder");
        assert!(
            info.summary.contains("Data folder, 2 files"),
            "{}",
            info.summary
        );
        assert!(info.summary.contains("MB"), "{}", info.summary);
        assert!(!info.icon_png.is_empty());
        assert_eq!(info.safe_name, "MyGame");
        // The output goes beside the archive, not into a folder that is gone.
        assert_eq!(
            default_out_dir(&info.root, &info.safe_name, None),
            root.join("EasyWolf-Exports/MyGame")
        );
    }

    #[test]
    fn an_archive_is_packaged_like_a_folder_and_its_files_are_removed_after() {
        let root = scratch("pack-zip");
        let archive = root.join("g.zip");
        fs::write(&archive, game_zip()).unwrap();
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        let request = request(
            archive.clone(),
            root.join("out"),
            templates.clone(),
            vec![Target::Linux],
        );
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        let build = &outcome.done[0].1;
        assert!(build.starts_with(root.join("out").canonicalize().unwrap()));
        assert!(build.join("Game").is_file());
        assert!(build.join("Data/BasicData/Game.dat").is_file());
        assert!(build.join("Data/BasicData/note.txt").is_file());
        assert!(build.join("Game.ini").is_file());
        assert!(build.join("Readme.txt").is_file());
        assert!(archive.is_file(), "the archive itself is left alone");
    }

    #[test]
    fn an_archive_without_a_game_is_refused_before_any_template_is_needed() {
        use wolf_host::sideload::test_support::zip;
        let root = scratch("zip-nogame");
        let archive = root.join("none.zip");
        fs::write(&archive, zip(&[(&b"readme.txt"[..], &b"hi"[..], true)])).unwrap();
        let error = inspect(&archive).unwrap_err();
        assert!(error.contains("No WOLF RPG game"), "{error}");
        let request = request(archive, root.join("out"), root.clone(), vec![Target::Web]);
        let templates = Templates::new(Source::Dir(root.clone()), None, NoNetwork);
        assert!(run(&request, &templates, &mut |_| {}).is_err());
    }

    /// A Linux build of the game at `game` as `adjust` asks for it: the outcome, and the text
    /// of the manifest the build got.
    fn linux_build_with(
        root: &Path,
        game: &Path,
        out: &str,
        adjust: impl FnOnce(&mut PackRequest),
    ) -> (Outcome, Option<String>) {
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        let mut request = request(
            game.to_path_buf(),
            root.join(out),
            templates.clone(),
            vec![Target::Linux],
        );
        adjust(&mut request);
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        let manifest = fs::read_to_string(
            outcome.done[0]
                .1
                .join(wolf_packer::discovery::PACK_CONFIG_FILE),
        );
        (outcome, manifest.ok())
    }

    #[test]
    fn the_packer_and_the_host_agree_on_the_manifests_name() {
        assert_eq!(
            wolf_packer::discovery::PACK_CONFIG_FILE,
            wolf_host::pack_config::PACK_CONFIG_FILE
        );
    }

    #[test]
    fn a_game_without_a_manifest_gets_none_unless_a_preset_is_asked_for() {
        let root = scratch("config-none");
        let game = fake_game(&root);
        let (outcome, manifest) = linux_build_with(&root, &game, "plain", |_| {});
        assert_eq!(manifest, None);
        assert!(outcome.warnings.is_empty());
        let (_, manifest) = linux_build_with(&root, &game, "preset", |request| {
            request.preset = Some(PackPreset::Commercial);
        });
        assert_eq!(
            manifest,
            Some(PackConfig::from_preset(PackPreset::Commercial).to_toml())
        );
        assert!(
            !game.join("easywolf.toml").exists(),
            "the game is untouched"
        );
    }

    #[test]
    fn the_games_manifest_is_rewritten_and_the_flags_go_over_it() {
        let root = scratch("config-own");
        let game = fake_game(&root);
        let own = "# mine\npreset = \"minimal\"\nunknown = 1\n[locked]\nmaster_volume = 40\n";
        fs::write(game.join("easywolf.toml"), own).unwrap();
        let built = |out: &str, adjust: &dyn Fn(&mut PackRequest)| {
            let (_, manifest) = linux_build_with(&root, &game, out, |request| adjust(request));
            manifest.unwrap()
        };
        assert_eq!(
            built("own", &|_| {}),
            "schema = 1\npreset = \"minimal\"\n\n[locked]\nmaster_volume = 40\n"
        );
        // `--preset` replaces the preset and nothing else.
        assert_eq!(
            built("preset", &|request| request.preset =
                Some(PackPreset::Kiosk)),
            "schema = 1\npreset = \"kiosk\"\n\n[locked]\nmaster_volume = 40\n"
        );
        // `--config` replaces the game's file; without a preset line it is commercial.
        let other = root.join("other.toml");
        fs::write(&other, "[ui]\nquick_bar = false\n").unwrap();
        assert_eq!(
            built("config", &|request| request.config = Some(other.clone())),
            "schema = 1\npreset = \"commercial\"\n\n[ui]\nquick_bar = false\n"
        );
        assert_eq!(
            built("both", &|request| {
                request.config = Some(other.clone());
                request.preset = Some(PackPreset::Full);
            }),
            "schema = 1\npreset = \"full\"\n\n[ui]\nquick_bar = false\n"
        );
        assert_eq!(fs::read_to_string(game.join("easywolf.toml")).unwrap(), own);
    }

    #[test]
    fn a_config_that_cannot_be_read_stops_the_run_before_any_build() {
        let root = scratch("config-missing");
        let mut request = request(
            fake_game(&root),
            root.join("out"),
            root.clone(),
            vec![Target::Linux],
        );
        request.config = Some(root.join("absent.toml"));
        let source = Templates::new(Source::Dir(root.clone()), None, NoNetwork);
        let error = run(&request, &source, &mut |_| {}).unwrap_err();
        assert!(error.contains("absent.toml"), "{error}");
        assert!(!root.join("out").exists());
    }

    #[test]
    fn only_the_warnings_of_the_platforms_built_are_given() {
        let root = scratch("config-warnings");
        let game = fake_game(&root);
        let manifest = "[platform.android.locked]\npad_layout = \"off\"\ntap_to_walk = false\n\
                        [platform.desktop.locked]\nhud_mode = \"minimal\"\n";
        fs::write(game.join("easywolf.toml"), manifest).unwrap();
        let (outcome, _) = linux_build_with(&root, &game, "linux", |_| {});
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].starts_with("desktop: "));
        assert!(outcome.summary().contains("warning: desktop: dev_hud"));
        let found = Game::discover(&game).unwrap();
        let config = PackConfig::parse(manifest);
        assert_eq!(
            pack_warnings(&config, &found, &[Target::Android]),
            [PackWarning::TouchSoftlock]
        );
        assert_eq!(pack_warnings(&config, &found, &[Target::Web]), []);
    }

    #[test]
    fn a_manifest_in_an_archive_goes_into_the_builds_and_the_sheets_preview() {
        use wolf_host::sideload::test_support::zip;
        let root = scratch("config-zip");
        let archive = root.join("g.zip");
        let bytes = zip(&[
            (&b"MyGame/Data/BasicData/Game.dat"[..], &b"x"[..], true),
            (b"MyGame/easywolf.toml", b"preset = \"kiosk\"\n", true),
            (b"MyGame/other.toml", b"preset = \"full\"\n", true),
        ]);
        fs::write(&archive, bytes).unwrap();
        let (outcome, manifest) = linux_build_with(&root, &archive, "out", |_| {});
        assert_eq!(
            manifest,
            Some(PackConfig::from_preset(PackPreset::Kiosk).to_toml())
        );
        assert!(!outcome.done[0].1.join("other.toml").exists());
        let (preview, _unpacked) = open_game(&archive, Scope::Preview).unwrap();
        assert_eq!(
            preview.pack_config_bytes().unwrap(),
            Some(b"preset = \"kiosk\"\n".to_vec())
        );
    }

    #[test]
    fn no_target_is_an_error_and_so_is_no_game() {
        let root = scratch("empty");
        let templates = Templates::new(Source::Dir(root.clone()), None, NoNetwork);
        let none = request(fake_game(&root), root.join("o"), root.clone(), Vec::new());
        assert!(run(&none, &templates, &mut |_| {}).is_err());
        let missing = request(
            root.join("nope"),
            root.join("o"),
            root.clone(),
            vec![Target::Web],
        );
        assert!(run(&missing, &templates, &mut |_| {}).is_err());
    }

    #[test]
    fn the_worker_reports_progress_and_the_end() {
        let root = scratch("job");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        let job = spawn(
            request(game, root.join("out"), templates, vec![Target::Linux]),
            None,
        );
        let mut seen = Vec::new();
        for _ in 0..200 {
            seen.extend(job.poll());
            if seen.iter().any(|update| matches!(update, Update::Done(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            seen.iter()
                .any(|u| matches!(u, Update::Progress(text) if text.contains("Linux")))
        );
        let Some(Update::Done(Ok(outcome))) =
            seen.into_iter().find(|u| matches!(u, Update::Done(_)))
        else {
            panic!("the worker did not finish");
        };
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    }

    #[test]
    fn the_creator_key_lives_in_the_data_home() {
        assert_eq!(
            creator_key_path(Some(Path::new("/d"))),
            Some(PathBuf::from("/d/easywolf/creator-signing.pem"))
        );
        assert_eq!(creator_key_path(None), None);
    }

    #[test]
    fn the_folder_opener_is_the_systems() {
        let (program, args) = open_command(Path::new("/x"));
        assert!(["xdg-open", "open", "explorer"].contains(&program));
        assert_eq!(args, vec![std::ffi::OsString::from("/x")]);
    }

    const BRANDED: &str = "preset = \"commercial\"\n\
        [branding]\n\
        accent_color = \"#e11d48\"\n\
        window_title = \"Dark Pixel RPG\"\n\
        description = \"A dark pixel RPG.\"\n\
        author = \"Studio Name\"\n\
        package_id = \"com.studio.darkpixel\"\n\
        version = \"1.2.3\"\n\
        version_code = 12\n\
        splash_image = \"splash.png\"\n\
        splash_background = \"#102030\"\n\
        splash_duration_ms = 1500\n\
        [[branding.links]]\n\
        label = \"Website\"\n\
        url = \"https://example.com\"\n\
        [platform.android.features]\n\
        orientation = \"portrait\"\n\
        vibrate = false\n";

    fn png_bytes() -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(b"splash");
        bytes
    }

    fn branded_game(name: &str) -> (PathBuf, Game, PackConfig) {
        let root = scratch(name);
        let folder = fake_game(&root);
        fs::write(folder.join("splash.png"), png_bytes()).unwrap();
        let game = Game::discover(&folder).unwrap();
        (root, game, PackConfig::parse(BRANDED))
    }

    #[test]
    fn the_android_meta_is_what_the_manifest_says() {
        let (_, game, config) = branded_game("meta-apk");
        let meta = apk_meta(&game, Some(&config), Some("Dark Pixel RPG")).unwrap();
        assert_eq!(meta.package_id.as_deref(), Some("com.studio.darkpixel"));
        assert_eq!(meta.version_name.as_deref(), Some("1.2.3"));
        assert_eq!(meta.version_code, Some(12));
        assert_eq!(meta.orientation_code, Some(1), "portrait");
        assert!(meta.strip_internet, "commercial has no INTERNET by default");
        assert!(meta.strip_vibrate);
        assert_eq!(meta.splash_bytes, Some(png_bytes()));

        // No manifest: nothing changes. The full preset keeps both permissions.
        assert_eq!(apk_meta(&game, None, None).unwrap(), ApkPackMeta::default());
        let full = PackConfig::from_preset(PackPreset::Full);
        let meta = apk_meta(&game, Some(&full), None).unwrap();
        assert!(!meta.strip_internet && !meta.strip_vibrate);
        assert_eq!(meta.orientation_code, Some(6), "sensor landscape");
        assert_eq!(meta.package_id, None);
        let switched = PackConfig::parse(
            "preset = \"commercial\"\n[platform.android.features]\ninternet = true\nvibrate = true\norientation = \"auto\"\n",
        );
        let meta = apk_meta(&game, Some(&switched), None).unwrap();
        assert!(!meta.strip_internet && !meta.strip_vibrate);
        assert_eq!(meta.orientation_code, Some(10));
    }

    #[test]
    fn a_title_of_the_manifest_does_not_move_the_default_application_id() {
        let (_, game, _) = branded_game("meta-id");
        let config = PackConfig::parse("[branding]\nwindow_title = \"Another Name\"\n");
        let titled = apk_meta(&game, Some(&config), Some("Another Name")).unwrap();
        assert_eq!(titled.package_id, Some(game.package_id()));
        let untitled = apk_meta(&game, Some(&config), None).unwrap();
        assert_eq!(untitled.package_id, None);
        // An id of the manifest wins over both.
        let own = PackConfig::parse("[branding]\npackage_id = \"org.example.game\"\n");
        let meta = apk_meta(&game, Some(&own), Some("T")).unwrap();
        assert_eq!(meta.package_id.as_deref(), Some("org.example.game"));
    }

    #[test]
    fn the_window_title_is_the_manifests_unless_the_request_names_one() {
        let root = scratch("meta-title");
        let game = fake_game(&root);
        let mut request = request(game, root.join("out"), root.join("t"), vec![Target::Web]);
        request.title = None;
        let config = PackConfig::parse(BRANDED);
        assert_eq!(
            window_title(&request, Some(&config)),
            Some("Dark Pixel RPG")
        );
        assert_eq!(window_title(&request, None), None);
        request.title = Some("  ".to_owned());
        assert_eq!(
            window_title(&request, Some(&config)),
            Some("Dark Pixel RPG")
        );
        request.title = Some("Typed".to_owned());
        assert_eq!(
            window_title(&request, Some(&config)),
            None,
            "the typed one wins"
        );
        let none = PackConfig::parse("preset = \"full\"\n");
        request.title = None;
        assert_eq!(window_title(&request, Some(&none)), None);
    }

    #[test]
    fn the_web_meta_is_what_the_manifest_says() {
        let (_, game, config) = branded_game("meta-web");
        let meta = web_meta(&game, Some(&config), Some("Dark Pixel RPG")).unwrap();
        assert_eq!(meta.title.as_deref(), Some("Dark Pixel RPG"));
        assert_eq!(meta.description.as_deref(), Some("A dark pixel RPG."));
        assert_eq!(meta.author.as_deref(), Some("Studio Name"));
        assert_eq!(meta.theme_color.as_deref(), Some("#e11d48"));
        assert_eq!(meta.background_color.as_deref(), Some("#102030"));
        assert_eq!(meta.splash_bytes, Some(png_bytes()));
        assert_eq!(meta.splash_duration_ms, 1500);
        assert_eq!(
            meta.links,
            [("Website".to_owned(), "https://example.com".to_owned())]
        );
        assert_eq!(web_meta(&game, None, None).unwrap(), WebPackMeta::default());
    }

    #[test]
    fn the_desktop_options_carry_the_flag_and_the_version() {
        let (root, _, config) = branded_game("meta-desktop");
        let mut request = request(root.join("My Game"), root.join("o"), root.join("t"), vec![]);
        let options = desktop_options(&request, Some(&config));
        assert!(!options.embed_config);
        assert_eq!(options.version.as_deref(), Some("1.2.3"));
        assert_eq!(options.version_code, Some(12));
        request.embed_config = true;
        assert_eq!(
            desktop_options(&request, None),
            DesktopPackOptions {
                embed_config: true,
                version: None,
                version_code: None
            }
        );
    }

    #[test]
    fn a_splash_that_is_missing_or_no_image_is_an_error_not_a_silent_omission() {
        let (_, game, _) = branded_game("meta-splash");
        let with =
            |image: &str| PackConfig::parse(&format!("[branding]\nsplash_image = \"{image}\"\n"));
        assert!(
            read_splash(&game, &with("nope.png").branding)
                .unwrap_err()
                .contains("nope.png")
        );
        fs::write(game.root.join("text.png"), b"hello").unwrap();
        let error = read_splash(&game, &with("text.png").branding).unwrap_err();
        assert!(error.contains("not a PNG or JPEG"), "{error}");
        fs::write(game.root.join("photo.jpg"), [0xff, 0xd8, 0xff, 0xe0, 1]).unwrap();
        assert!(
            read_splash(&game, &with("photo.jpg").branding)
                .unwrap()
                .is_some()
        );
        // A path out of the game's folder never reaches the packer.
        let escaping = with("../outside.png");
        assert_eq!(escaping.branding.splash.image, None);
        assert_eq!(read_splash(&game, &escaping.branding).unwrap(), None);
        // No splash set: none read.
        assert_eq!(
            read_splash(&game, &PackConfig::parse("").branding).unwrap(),
            None
        );
    }

    #[test]
    fn embed_config_notes_say_what_cannot_be_embedded() {
        let root = scratch("meta-notes");
        let game = fake_game(&root);
        let mut request = request(
            game,
            root.join("o"),
            root.join("t"),
            vec![Target::Windows, Target::Linux, Target::MacOs, Target::Web],
        );
        let config = PackConfig::parse(BRANDED);
        assert!(embed_notes(&request, Some(&config)).is_empty(), "flag off");
        request.embed_config = true;
        let notes = embed_notes(&request, Some(&config));
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("macOS"), "{notes:?}");
        let notes = embed_notes(&request, None);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("no easywolf.toml"), "{notes:?}");
        request.targets = vec![Target::Web];
        assert!(embed_notes(&request, None).is_empty());
    }

    #[test]
    fn a_linux_build_embeds_the_manifest_when_asked_and_leaves_no_loose_file() {
        let root = scratch("embed-linux");
        let game = fake_game(&root);
        fs::write(game.join("easywolf.toml"), BRANDED).unwrap();
        let (outcome, loose) = linux_build_with(&root, &game, "embedded", |request| {
            request.embed_config = true;
        });
        assert_eq!(loose, None, "no loose easywolf.toml");
        assert!(outcome.notes.is_empty(), "{:?}", outcome.notes);
        let exe = fs::read(outcome.done[0].1.join("Game")).unwrap();
        assert!(exe.starts_with(b"\x7fELF fake"));
        let embedded =
            String::from_utf8(wolf_packer::desktop::read_elf_trailer(&exe).unwrap()).unwrap();
        assert_eq!(embedded, PackConfig::parse(BRANDED).to_toml());
        // Without the flag the file is written and the binary is the template's.
        let (outcome, loose) = linux_build_with(&root, &game, "loose", |_| {});
        assert_eq!(loose.as_deref(), Some(embedded.as_str()));
        let exe = fs::read(outcome.done[0].1.join("Game")).unwrap();
        assert_eq!(exe, b"\x7fELF fake");
        // Nothing to embed: a note, and the binary is untouched.
        let bare = scratch("embed-linux-bare");
        let game = fake_game(&bare);
        let (outcome, loose) = linux_build_with(&bare, &game, "out", |request| {
            request.embed_config = true;
        });
        assert_eq!(loose, None);
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        let exe = fs::read(outcome.done[0].1.join("Game")).unwrap();
        assert_eq!(exe, b"\x7fELF fake");
    }

    #[test]
    fn a_web_build_carries_the_manifests_branding_and_splash() {
        let root = scratch("web-branded");
        let game = fake_game(&root);
        fs::write(game.join("easywolf.toml"), BRANDED).unwrap();
        fs::write(game.join("splash.png"), png_bytes()).unwrap();
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        let mut writer = wolf_packer::zip::ZipWriter::new(Vec::new());
        let stored = wolf_packer::zip::EntryOptions::stored(0);
        writer
            .add(
                "index.html",
                b"<html><head><title>x</title></head><body></body></html>",
                stored,
            )
            .unwrap();
        writer
            .add("manifest.webmanifest", br#"{"name":"EasyWolf"}"#, stored)
            .unwrap();
        let zip = writer.finish().unwrap();
        let artifact = Target::Web.artifact(Arch::X86_64).unwrap();
        fs::write(templates.join(artifact), &zip).unwrap();
        fs::write(
            templates.join(SUMS_FILE),
            format!("{}  {artifact}\n", sha256_hex(&zip)),
        )
        .unwrap();
        let mut request = request(game, root.join("out"), templates.clone(), vec![Target::Web]);
        request.title = None;
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        let site = &outcome.done[0].1;
        let index = fs::read_to_string(site.join("index.html")).unwrap();
        assert!(index.contains("<title>Dark Pixel RPG</title>"), "{index}");
        assert!(index.contains("content=\"A dark pixel RPG.\""), "{index}");
        assert!(
            index.contains("name=\"easywolf-splash-ms\" content=\"1500\""),
            "{index}"
        );
        assert_eq!(fs::read(site.join("splash.png")).unwrap(), png_bytes());
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(site.join("manifest.webmanifest")).unwrap()).unwrap();
        assert_eq!(manifest["theme_color"], "#e11d48");
        assert_eq!(manifest["name"], "Dark Pixel RPG");

        // A splash that does not exist fails the web build, with the reason.
        fs::remove_file(request.game.join("splash.png")).unwrap();
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert_eq!(outcome.failed.len(), 1);
        assert!(
            outcome.failed[0].1.contains("splash image"),
            "{:?}",
            outcome.failed
        );
    }
}
