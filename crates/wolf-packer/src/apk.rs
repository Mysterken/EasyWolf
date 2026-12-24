//! Repacking `easywolf-android.apk` into a standalone game: a patched manifest, the game's
//! files as `assets/Data/`, replaced launcher icons, `zipalign`-style alignment and both
//! signatures an Android device checks (v1 JAR signature and APK Signature Scheme v2), all in
//! pure Rust.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use sha2::{Digest, Sha256};
use wolf_parsers::pe_version::EXE_VERSION_RECORD;

use crate::axml::{
    INTERNET, MANAGE_EXTERNAL_STORAGE, ManifestPatch, PatchReport, SENSOR_LANDSCAPE, VIBRATE,
    patch_manifest,
};
use crate::compress::{self, CompressProfile};
use crate::discovery::{Game, PACK_CONFIG_FILE};
use crate::error::{PackError, Result, to_u32};
use crate::icon;
use crate::sign::{SigningKey, base64_encode};
use crate::zip::{EntryOptions, ZipArchive, ZipWriter};

/// `APK Sig Block 42`.
const SIGNING_BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";
/// The id of the APK Signature Scheme v2 block.
pub const V2_BLOCK_ID: u32 = 0x7109_871a;
/// ECDSA with SHA2-256 (signature algorithm id of the v2 block); the signature is a DER `(r, s)`.
pub const SIGNATURE_ECDSA_SHA256: u32 = 0x0201;
const CHUNK: usize = 1 << 20;
/// Files that are stored uncompressed, as `aapt` does: formats that are compressed already.
const STORED_SUFFIXES: [&str; 29] = [
    "jpg", "jpeg", "png", "gif", "wav", "mp2", "mp3", "ogg", "aac", "mpg", "mpeg", "mid", "midi",
    "smf", "jet", "rtttl", "imy", "xmf", "mp4", "m4a", "m4v", "3gp", "3gpp", "3g2", "3gpp2", "amr",
    "wma", "wolf", "sf2",
];

/// What goes into an asset entry.
#[derive(Clone, Debug)]
pub enum AssetData {
    /// A file read when it is written.
    Path(PathBuf),
    /// Bytes in memory.
    Bytes(Vec<u8>),
}

/// One file added to the APK.
#[derive(Clone, Debug)]
pub struct ApkAsset {
    /// The entry name (`assets/Data/...`).
    pub name: String,
    /// Its content.
    pub data: AssetData,
}

/// What to make of the template APK.
#[derive(Clone, Debug)]
pub struct ApkSpec {
    /// The application id (`com.easywolf.game.<slug>_<hash6>`).
    pub package: String,
    /// The app's label: the game's title.
    pub label: String,
    /// The game's icon as PNG; `None` keeps the template's launcher icons.
    pub icon_png: Option<Vec<u8>>,
    /// The files to add.
    pub assets: Vec<ApkAsset>,
}

impl ApkSpec {
    /// The spec of `game`: its id and title, its own icon when it has one, `Data/` and the
    /// `.wolf` archives as `assets/Data/...`, its SoundFont as `assets/soundfont.sf2` (and
    /// `assets/Data/soundfont.sf2` unless the game has that file), the creator's manifest,
    /// when there is one, as `assets/easywolf.toml`, and the sorted list of the `Data/` entries
    /// as `assets/easywolf-asset-index.txt` ([`ASSET_INDEX_ASSET`]).
    ///
    /// # Errors
    /// I/O errors walking the game.
    pub fn for_game(game: &Game) -> Result<Self> {
        Self::for_game_with_compress(game, CompressProfile::None)
    }

    /// [`ApkSpec::for_game`] with the PNGs of `Data/` optimized as `profile` says. An optimized
    /// PNG is held in memory as [`AssetData::Bytes`]; the game's files are only read.
    ///
    /// # Errors
    /// I/O errors walking or reading the game.
    pub fn for_game_with_compress(game: &Game, profile: CompressProfile) -> Result<Self> {
        let mut assets: BTreeMap<String, ApkAsset> = BTreeMap::new();
        fn add(assets: &mut BTreeMap<String, ApkAsset>, name: String, source: &Path) {
            assets.insert(
                name.clone(),
                ApkAsset {
                    name,
                    data: AssetData::Path(source.to_path_buf()),
                },
            );
        }
        for file in game.data_files()? {
            let name = format!("assets/{}", file.path);
            if profile != CompressProfile::None && file.path.to_ascii_lowercase().ends_with(".png")
            {
                let original =
                    fs::read(&file.source).map_err(|source| PackError::io(&file.source, source))?;
                let optimized = compress::optimize_png(&file.path, &original, profile);
                if optimized.len() < original.len() {
                    assets.insert(
                        name.clone(),
                        ApkAsset {
                            name,
                            data: AssetData::Bytes(optimized),
                        },
                    );
                    continue;
                }
            }
            add(&mut assets, name, &file.source);
        }
        for file in game.archive_files() {
            add(
                &mut assets,
                format!("assets/Data/{}", file.path),
                &file.source,
            );
        }
        if let Some(font) = game.soundfont_files().first() {
            add(
                &mut assets,
                "assets/soundfont.sf2".to_string(),
                &font.source,
            );
            if !assets.contains_key("assets/Data/soundfont.sf2") {
                add(
                    &mut assets,
                    "assets/Data/soundfont.sf2".to_string(),
                    &font.source,
                );
            }
        }
        if let Some((_, bytes)) = game.version_record()? {
            // The archives are under `assets/Data/` too.
            let name = format!("assets/Data/{EXE_VERSION_RECORD}");
            assets.insert(
                name.clone(),
                ApkAsset {
                    name,
                    data: AssetData::Bytes(bytes),
                },
            );
        }
        let index = asset_index(assets.keys().map(String::as_str));
        assets.insert(
            ASSET_INDEX_ASSET.to_owned(),
            ApkAsset {
                name: ASSET_INDEX_ASSET.to_owned(),
                data: AssetData::Bytes(index.into_bytes()),
            },
        );
        if let Some(bytes) = game.pack_config_bytes()? {
            let name = format!("assets/{PACK_CONFIG_FILE}");
            assets.insert(
                name.clone(),
                ApkAsset {
                    name,
                    data: AssetData::Bytes(bytes),
                },
            );
        }
        let own = game.icon();
        Ok(Self {
            package: game.package_id(),
            label: game.label(),
            icon_png: (own.kind == crate::discovery::IconKind::Custom).then_some(own.png),
            assets: assets.into_values().collect(),
        })
    }
}

/// The entry holding the list of the game's files, one `Data`-relative path per line, sorted. The
/// app reads it to find a file or a folder by a name that differs in case from the one the APK
/// stores, which an asset lookup would not.
pub const ASSET_INDEX_ASSET: &str = "assets/easywolf-asset-index.txt";

/// The text of [`ASSET_INDEX_ASSET`] for the entry names `names`: those under `assets/Data/`,
/// without that prefix, sorted and joined by `\n`.
fn asset_index<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut paths: Vec<&str> = names
        .filter_map(|name| name.strip_prefix("assets/Data/"))
        .collect();
    paths.sort_unstable();
    paths.join("\n")
}

/// The entry [`ApkPackMeta::splash_bytes`] is written to; the app shows it while it starts.
pub const SPLASH_ASSET: &str = "assets/splash.png";

/// What a creator's manifest changes in the APK, on top of [`ApkSpec`]. The default changes
/// nothing: the sensor-landscape orientation, `INTERNET` and `VIBRATE` kept, no version, no
/// splash, the package of the spec.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApkPackMeta {
    /// The application id, instead of the spec's `com.easywolf.game.<slug>_<hash6>`: reverse-domain
    /// segments, `[A-Za-z][A-Za-z0-9_]*`, at least two.
    pub package_id: Option<String>,
    /// `android:versionName`.
    pub version_name: Option<String>,
    /// `android:versionCode`.
    pub version_code: Option<u32>,
    /// `android:screenOrientation` of the activities (`6` sensorLandscape, `0` landscape, `1`
    /// portrait, `10` fullSensor); `None` for sensor landscape.
    pub orientation_code: Option<i32>,
    /// Remove `android.permission.INTERNET`.
    pub strip_internet: bool,
    /// Remove `android.permission.VIBRATE`.
    pub strip_vibrate: bool,
    /// The splash image, stored as [`SPLASH_ASSET`] (4-byte aligned).
    pub splash_bytes: Option<Vec<u8>>,
}

impl ApkPackMeta {
    /// The permissions the manifest patch removes: the storage one always, the others by choice.
    fn removed_permissions(&self) -> Vec<&'static str> {
        let mut removed = vec![MANAGE_EXTERNAL_STORAGE];
        if self.strip_internet {
            removed.push(INTERNET);
        }
        if self.strip_vibrate {
            removed.push(VIBRATE);
        }
        removed
    }
}

/// Whether `id` is an Android application id: two or more dot-separated segments, each a letter
/// followed by letters, digits and underscores.
fn valid_package_id(id: &str) -> bool {
    let mut segments = 0;
    for segment in id.split('.') {
        let mut chars = segment.chars();
        let ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ok {
            return false;
        }
        segments += 1;
    }
    segments >= 2
}

/// What [`build_apk`] did.
#[derive(Clone, Debug)]
pub struct ApkReport {
    /// The application id written to the manifest.
    pub package: String,
    /// Entries in the finished APK.
    pub entries: usize,
    /// Launcher icon files that were replaced.
    pub icons_replaced: usize,
    /// What the manifest patch changed.
    pub manifest: PatchReport,
}

fn is_signature_file(name: &str) -> bool {
    let upper = name.to_uppercase();
    upper.starts_with("META-INF/")
        && !upper["META-INF/".len()..].contains('/')
        && ["MANIFEST.MF", ".SF", ".RSA", ".DSA", ".EC"]
            .iter()
            .any(|tail| upper.ends_with(tail))
}

fn is_launcher_icon(name: &str) -> bool {
    name.starts_with("res/mipmap-")
        && name.ends_with(".png")
        && name
            .rsplit('/')
            .next()
            .is_some_and(|file| file.starts_with("ic_launcher"))
}

fn is_native_library(name: &str) -> bool {
    name.starts_with("lib/") && name.ends_with(".so")
}

fn asset_options(name: &str) -> EntryOptions {
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_lowercase())
        .unwrap_or_default();
    if STORED_SUFFIXES.contains(&extension.as_str()) {
        EntryOptions::stored(4)
    } else {
        EntryOptions::deflated()
    }
}

/// The pixel size of a PNG from its header.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || png[..8] != [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return None;
    }
    let read = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    Some((read(16), read(20)))
}

/// The launcher icon replacing `name` (a template PNG of the same size). A foreground layer
/// keeps the picture inside the 66/108 safe zone of an adaptive icon.
fn launcher_icon(name: &str, template: &[u8], game_png: &[u8]) -> Result<Vec<u8>> {
    let (width, height) = png_size(template)
        .ok_or_else(|| PackError::malformed("launcher icon", format!("{name} is not a PNG")))?;
    if !name.contains("foreground") {
        return icon::resize_png(game_png, width, height);
    }
    let inner_w = (width * 66 / 108).max(1);
    let inner_h = (height * 66 / 108).max(1);
    let scaled = icon::decode_png(&icon::resize_png(game_png, inner_w, inner_h)?)?;
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 0]));
    image::imageops::overlay(
        &mut canvas,
        &scaled,
        i64::from((width - inner_w) / 2),
        i64::from((height - inner_h) / 2),
    );
    icon::encode_png(&canvas)
}

// --- v1 (JAR) signature ---------------------------------------------------------------------

/// Appends `line` and CRLF, wrapped at 72 bytes with continuation lines that begin with a space.
fn push_wrapped(out: &mut Vec<u8>, line: &str) {
    let mut budget = 72usize;
    let mut used = 0usize;
    let mut buffer = [0u8; 4];
    for ch in line.chars() {
        let encoded = ch.encode_utf8(&mut buffer).as_bytes();
        if used + encoded.len() > budget {
            out.extend_from_slice(b"\r\n ");
            budget = 71;
            used = 0;
        }
        out.extend_from_slice(encoded);
        used += encoded.len();
    }
    out.extend_from_slice(b"\r\n");
}

fn sha256_base64(data: &[u8]) -> String {
    base64_encode(&Sha256::digest(data))
}

/// `META-INF/MANIFEST.MF`, `CERT.SF` and `CERT.EC` for entries with these `(name, SHA-256)`.
fn v1_signature_files(
    entries: &[(String, [u8; 32])],
    key: &SigningKey,
) -> [(&'static str, Vec<u8>); 3] {
    let mut manifest = b"Manifest-Version: 1.0\r\nCreated-By: EasyWolf packer\r\n\r\n".to_vec();
    let mut sections = Vec::with_capacity(entries.len());
    for (name, digest) in entries {
        let mut section = Vec::new();
        push_wrapped(&mut section, &format!("Name: {name}"));
        push_wrapped(
            &mut section,
            &format!("SHA-256-Digest: {}", base64_encode(digest)),
        );
        section.extend_from_slice(b"\r\n");
        manifest.extend_from_slice(&section);
        sections.push((name, section));
    }
    let mut signature_file = format!(
        "Signature-Version: 1.0\r\nCreated-By: EasyWolf packer\r\nSHA-256-Digest-Manifest: {}\r\nX-Android-APK-Signed: 2\r\n\r\n",
        sha256_base64(&manifest)
    )
    .into_bytes();
    for (name, section) in &sections {
        push_wrapped(&mut signature_file, &format!("Name: {name}"));
        push_wrapped(
            &mut signature_file,
            &format!("SHA-256-Digest: {}", sha256_base64(section)),
        );
        signature_file.extend_from_slice(b"\r\n");
    }
    let block = key.pkcs7_signature(&signature_file);
    [
        ("META-INF/MANIFEST.MF", manifest),
        ("META-INF/CERT.SF", signature_file),
        ("META-INF/CERT.EC", block),
    ]
}

// --- v2 signing block -----------------------------------------------------------------------

fn length_prefixed(parts: &[&[u8]]) -> Vec<u8> {
    let total: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = Vec::with_capacity(total + 4);
    out.extend_from_slice(&u32::try_from(total).unwrap_or(u32::MAX).to_le_bytes());
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// The chunk digests of one section: SHA-256 of `0xa5`, the chunk length and the chunk.
fn push_chunk_digest(digests: &mut Vec<u8>, chunk: &[u8]) {
    let mut hash = Sha256::new();
    hash.update([0xa5]);
    hash.update(u32::try_from(chunk.len()).unwrap_or(u32::MAX).to_le_bytes());
    hash.update(chunk);
    digests.extend_from_slice(&hash.finalize());
}

/// Writes the signing block, the central directory and the end record after the entries of
/// `writer`, and returns the finished APK's output.
fn finish_with_v2<S: Read + Write + Seek>(writer: ZipWriter<S>, key: &SigningKey) -> Result<S> {
    let contents_len = writer.position();
    let central = writer.central_directory()?;
    // The end record as the digest sees it: its directory offset is where the block starts.
    let digest_end = writer.end_record(central.len(), contents_len)?;
    let mut out = writer.into_inner();
    let io = |source| PackError::io(Path::new("<apk output>"), source);

    let mut chunk_digests = Vec::new();
    let mut count = 0u32;
    out.seek(SeekFrom::Start(0)).map_err(io)?;
    let mut remaining = contents_len;
    let mut buffer = vec![0u8; CHUNK];
    while remaining > 0 {
        let take = usize::try_from(remaining.min(CHUNK as u64)).unwrap_or(CHUNK);
        out.read_exact(&mut buffer[..take]).map_err(io)?;
        push_chunk_digest(&mut chunk_digests, &buffer[..take]);
        count += 1;
        remaining -= take as u64;
    }
    for section in [&central[..], &digest_end[..]] {
        for chunk in section.chunks(CHUNK) {
            push_chunk_digest(&mut chunk_digests, chunk);
            count += 1;
        }
    }
    let mut top = Sha256::new();
    top.update([0x5a]);
    top.update(count.to_le_bytes());
    top.update(&chunk_digests);
    let content_digest = top.finalize();

    let algorithm = SIGNATURE_ECDSA_SHA256.to_le_bytes();
    let digest_record = length_prefixed(&[&algorithm, &length_prefixed(&[&content_digest])]);
    let digests = length_prefixed(&[&digest_record]);
    let certificates = length_prefixed(&[&length_prefixed(&[key.certificate_der()])]);
    let attributes = length_prefixed(&[]);
    let signed_data_content = [&digests[..], &certificates[..], &attributes[..]].concat();
    let signed_data = length_prefixed(&[&signed_data_content]);
    let signature = key.sign_sha256(&signed_data_content);
    let signature_record = length_prefixed(&[&algorithm, &length_prefixed(&[&signature])]);
    let signatures = length_prefixed(&[&signature_record]);
    let public_key = length_prefixed(&[key.public_key_der()]);
    let signer = length_prefixed(&[&signed_data, &signatures, &public_key]);
    let value = length_prefixed(&[&signer]);

    let pair_len = 4 + value.len() as u64;
    let mut block = Vec::with_capacity(value.len() + 48);
    let size_field = pair_len + 8 + 8 + 16; // pair (length field + id + value), size again, magic
    block.extend_from_slice(&size_field.to_le_bytes());
    block.extend_from_slice(&pair_len.to_le_bytes());
    block.extend_from_slice(&V2_BLOCK_ID.to_le_bytes());
    block.extend_from_slice(&value);
    block.extend_from_slice(&size_field.to_le_bytes());
    block.extend_from_slice(SIGNING_BLOCK_MAGIC);

    let final_end = {
        let mut end = digest_end.clone();
        let offset = to_u32(
            usize::try_from(contents_len + block.len() as u64).unwrap_or(usize::MAX),
            "APK",
        )?;
        end[16..20].copy_from_slice(&offset.to_le_bytes());
        end
    };
    out.seek(SeekFrom::Start(contents_len)).map_err(io)?;
    out.write_all(&block).map_err(io)?;
    out.write_all(&central).map_err(io)?;
    out.write_all(&final_end).map_err(io)?;
    out.flush().map_err(io)?;
    Ok(out)
}

// --- the build ------------------------------------------------------------------------------

/// Makes the standalone APK of `spec` from the template APK `template`, written to `out`
/// (which must be empty and positioned at its start).
///
/// The result has the patched manifest, the game's assets, replaced launcher icons, every
/// stored entry aligned to 4 bytes (`lib/*.so` to 4096) and a v1 and a v2 signature.
///
/// # Errors
/// [`PackError::Malformed`] for a template that is not an APK with an `AndroidManifest.xml`,
/// duplicate asset names, I/O and signing errors.
pub fn build_apk<S: Read + Write + Seek>(
    template: &[u8],
    spec: &ApkSpec,
    key: &SigningKey,
    out: S,
) -> Result<(S, ApkReport)> {
    build_apk_with_meta(template, spec, &ApkPackMeta::default(), key, out)
}

/// Appends `data` as `name` and records its digest for the v1 signature.
fn put<S: Read + Write + Seek>(
    writer: &mut ZipWriter<S>,
    digests: &mut Vec<(String, [u8; 32])>,
    name: &str,
    data: &[u8],
    options: EntryOptions,
) -> Result<()> {
    writer.add(name, data, options)?;
    digests.push((name.to_string(), Sha256::digest(data).into()));
    Ok(())
}

/// The template entry names that the spec's assets (and the splash) replace.
fn overridden_names<'a>(
    spec: &'a ApkSpec,
    meta: &ApkPackMeta,
) -> Result<std::collections::HashSet<&'a str>> {
    let mut overridden = std::collections::HashSet::new();
    for asset in &spec.assets {
        if !overridden.insert(asset.name.as_str()) {
            return Err(PackError::malformed(
                "assets",
                format!("{} is listed twice", asset.name),
            ));
        }
    }
    // The splash replaces an entry of the name, in the template or among the assets.
    if meta.splash_bytes.is_some() {
        overridden.insert(SPLASH_ASSET);
    }
    Ok(overridden)
}

/// Writes the spec's assets, then the splash image, into `writer`.
fn write_assets<S: Read + Write + Seek>(
    writer: &mut ZipWriter<S>,
    digests: &mut Vec<(String, [u8; 32])>,
    spec: &ApkSpec,
    meta: &ApkPackMeta,
) -> Result<()> {
    for asset in &spec.assets {
        if meta.splash_bytes.is_some() && asset.name == SPLASH_ASSET {
            continue;
        }
        let data = match &asset.data {
            AssetData::Bytes(bytes) => bytes.clone(),
            AssetData::Path(path) => {
                fs::read(path).map_err(|source| PackError::io(path, source))?
            }
        };
        put(
            writer,
            digests,
            &asset.name,
            &data,
            asset_options(&asset.name),
        )?;
    }
    if let Some(splash) = &meta.splash_bytes {
        put(
            writer,
            digests,
            SPLASH_ASSET,
            splash,
            asset_options(SPLASH_ASSET),
        )?;
    }
    Ok(())
}

/// [`build_apk`] with what `meta` changes: the package, the version, the orientation, the
/// permissions removed and a splash image.
///
/// # Errors
/// As [`build_apk`], and [`PackError::Malformed`] for a package id that is not an application id.
pub fn build_apk_with_meta<S: Read + Write + Seek>(
    template: &[u8],
    spec: &ApkSpec,
    meta: &ApkPackMeta,
    key: &SigningKey,
    out: S,
) -> Result<(S, ApkReport)> {
    let package = match meta.package_id.as_deref() {
        Some(id) if !valid_package_id(id) => {
            return Err(PackError::malformed(
                "package id",
                format!("{id:?} is not an Android application id"),
            ));
        }
        Some(id) => id,
        None => spec.package.as_str(),
    };
    let archive = ZipArchive::parse(template)?;
    let manifest_entry = archive
        .find("AndroidManifest.xml")
        .ok_or_else(|| PackError::malformed("template APK", "no AndroidManifest.xml"))?;
    let removed = meta.removed_permissions();
    let (manifest, manifest_report) = patch_manifest(
        &archive.read(manifest_entry)?,
        &ManifestPatch {
            package,
            label: &spec.label,
            orientation: Some(meta.orientation_code.map_or(SENSOR_LANDSCAPE, |code| {
                u32::from_ne_bytes(code.to_ne_bytes())
            })),
            remove_permissions: &removed,
            version_name: meta.version_name.as_deref(),
            version_code: meta.version_code,
        },
    )?;

    let overridden = overridden_names(spec, meta)?;

    let mut writer = ZipWriter::new(out);
    let mut digests: Vec<(String, [u8; 32])> = Vec::new();
    put(
        &mut writer,
        &mut digests,
        "AndroidManifest.xml",
        &manifest,
        EntryOptions::deflated(),
    )?;
    let mut icons_replaced = 0;
    for entry in archive.entries() {
        let name = entry.name.as_str();
        if entry.is_dir()
            || is_signature_file(name)
            || name == "AndroidManifest.xml"
            || overridden.contains(name)
        {
            continue;
        }
        let data = archive.read(entry)?;
        if let (true, Some(png)) = (is_launcher_icon(name), &spec.icon_png) {
            put(
                &mut writer,
                &mut digests,
                name,
                &launcher_icon(name, &data, png)?,
                EntryOptions::stored(4),
            )?;
            icons_replaced += 1;
            continue;
        }
        let align = if entry.method != 0 {
            1
        } else if is_native_library(name) {
            4096
        } else {
            4
        };
        writer.copy_entry(&archive, entry, align)?;
        digests.push((name.to_string(), Sha256::digest(&data).into()));
    }
    write_assets(&mut writer, &mut digests, spec, meta)?;
    for (name, data) in v1_signature_files(&digests, key) {
        writer.add(name, &data, EntryOptions::deflated())?;
    }
    let entries = writer.entry_count();
    let out = finish_with_v2(writer, key)?;
    Ok((
        out,
        ApkReport {
            package: package.to_string(),
            entries,
            icons_replaced,
            manifest: manifest_report,
        },
    ))
}

/// Packages `game` from the template APK file `template` into `output`, signed with `key`.
///
/// # Errors
/// As [`build_apk`], and I/O errors on the files.
pub fn package_apk(
    game: &Game,
    template: &Path,
    key: &SigningKey,
    output: &Path,
) -> Result<ApkReport> {
    package_apk_with_compress(game, template, key, output, CompressProfile::None)
}

/// [`package_apk`] with the PNGs of `Data/` optimized as `profile` says.
///
/// # Errors
/// As [`package_apk`].
pub fn package_apk_with_compress(
    game: &Game,
    template: &Path,
    key: &SigningKey,
    output: &Path,
    profile: CompressProfile,
) -> Result<ApkReport> {
    package_apk_with_meta(
        game,
        template,
        key,
        output,
        profile,
        &ApkPackMeta::default(),
    )
}

/// [`package_apk_with_compress`] with what `meta` changes in the APK.
///
/// # Errors
/// As [`build_apk_with_meta`], and I/O errors on the files.
pub fn package_apk_with_meta(
    game: &Game,
    template: &Path,
    key: &SigningKey,
    output: &Path,
    profile: CompressProfile,
    meta: &ApkPackMeta,
) -> Result<ApkReport> {
    let template_bytes = fs::read(template).map_err(|source| PackError::io(template, source))?;
    let spec = ApkSpec::for_game_with_compress(game, profile)?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|source| PackError::io(parent, source))?;
    }
    let partial = output.with_extension("apk.partial");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&partial)
        .map_err(|source| PackError::io(&partial, source))?;
    let result = build_apk_with_meta(&template_bytes, &spec, meta, key, file);
    match result {
        Ok((file, report)) => {
            drop(file);
            fs::rename(&partial, output).map_err(|source| PackError::io(output, source))?;
            Ok(report)
        }
        Err(error) => {
            let _ = fs::remove_file(&partial);
            Err(error)
        }
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)] // the synthetic images are tiny
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::axml::{Value, fixture::template_manifest};
    use crate::icon::{decode_png, encode_png, generic_icon};
    use crate::sign::tests::{test_key, verify};

    fn template_apk() -> Vec<u8> {
        let mut zip = ZipWriter::new(Vec::new());
        let plain = EntryOptions::stored(1);
        zip.add(
            "AndroidManifest.xml",
            &template_manifest(true),
            EntryOptions::deflated(),
        )
        .unwrap();
        zip.add("resources.arsc", &[7; 1001], plain).unwrap();
        zip.add("classes.dex", &[3; 5000], EntryOptions::deflated())
            .unwrap();
        zip.add("lib/arm64-v8a/libwolf.so", &[9; 777], plain)
            .unwrap();
        zip.add(
            "res/mipmap-mdpi-v4/ic_launcher.png",
            &encode_png(&generic_icon(48)).unwrap(),
            plain,
        )
        .unwrap();
        zip.add(
            "res/mipmap-xxhdpi-v4/ic_launcher_foreground.png",
            &encode_png(&generic_icon(324)).unwrap(),
            plain,
        )
        .unwrap();
        zip.add("assets/soundfont.sf2", &[5; 333], plain).unwrap();
        zip.add("META-INF/OLD.SF", b"old", plain).unwrap();
        zip.add("META-INF/OLD.RSA", b"old", plain).unwrap();
        zip.add(
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\r\n\r\n",
            plain,
        )
        .unwrap();
        zip.add(
            "META-INF/com/android/build/gradle/app-metadata.properties",
            b"keep",
            plain,
        )
        .unwrap();
        zip.finish().unwrap()
    }

    fn spec() -> ApkSpec {
        ApkSpec {
            package: "com.easywolf.game.my_game_1a2b3c".into(),
            label: "星降る庭".into(),
            icon_png: Some(encode_png(&generic_icon(128)).unwrap()),
            assets: vec![
                ApkAsset {
                    name: "assets/Data/BasicData/Game.dat".into(),
                    data: AssetData::Bytes(vec![1; 3000]),
                },
                ApkAsset {
                    name: "assets/Data/日本語/ほげ.ogg".into(),
                    data: AssetData::Bytes(vec![2; 99]),
                },
                ApkAsset {
                    name: "assets/Data/Data.wolf".into(),
                    data: AssetData::Bytes(vec![4; 10]),
                },
            ],
        }
    }

    fn build() -> (Vec<u8>, ApkReport) {
        let (cursor, report) = build_apk(
            &template_apk(),
            &spec(),
            &test_key(),
            Cursor::new(Vec::new()),
        )
        .unwrap();
        (cursor.into_inner(), report)
    }

    fn offset_of(bytes: &[u8], payload: &[u8]) -> usize {
        payload.as_ptr() as usize - bytes.as_ptr() as usize
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    fn u64_at(bytes: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
    }

    fn lp(bytes: &[u8], at: usize) -> (&[u8], usize) {
        let len = u32_at(bytes, at) as usize;
        (&bytes[at + 4..at + 4 + len], at + 4 + len)
    }

    #[test]
    fn entries_are_aligned_flagged_utf8_and_replaced_as_the_spec_says() {
        let (apk, report) = build();
        let zip = ZipArchive::parse(&apk).unwrap();
        assert_eq!(report.entries, zip.entries().len());
        assert_eq!(report.icons_replaced, 2);
        assert_eq!(report.manifest.permissions_removed, 1);
        for entry in zip.entries() {
            assert_eq!(
                entry.flags & 0x0800,
                0x0800,
                "{} lacks the UTF-8 flag",
                entry.name
            );
            if entry.method == 0 {
                let start = offset_of(&apk, zip.raw(entry).unwrap());
                let align = if entry.name.starts_with("lib/") {
                    4096
                } else {
                    4
                };
                assert_eq!(start % align, 0, "{} starts at {start}", entry.name);
            }
        }
        // The local headers carry the UTF-8 flag too.
        for entry in zip.entries() {
            let start = offset_of(&apk, zip.raw(entry).unwrap());
            let name_len = entry.name.len();
            let local = (0..start)
                .rev()
                .find(|&at| {
                    apk[at..].starts_with(b"PK\x03\x04")
                        && u32_at(&apk, at + 18) == entry.compressed_size
                        && &apk[at + 30..at + 30 + name_len] == entry.name.as_bytes()
                })
                .unwrap();
            assert_eq!(apk[local + 6..local + 8], [0x00, 0x08], "{}", entry.name);
        }
        let japanese = zip.find("assets/Data/日本語/ほげ.ogg").unwrap();
        assert_eq!(zip.read(japanese).unwrap(), vec![2; 99]);
        assert_eq!(japanese.method, 0, ".ogg is stored");
        assert_eq!(
            zip.find("assets/Data/BasicData/Game.dat").unwrap().method,
            8,
            ".dat is deflated"
        );
        assert_eq!(zip.find("assets/Data/Data.wolf").unwrap().method, 0);
        assert_eq!(zip.find("resources.arsc").unwrap().method, 0);
        assert!(zip.find("META-INF/OLD.SF").is_none() && zip.find("META-INF/OLD.RSA").is_none());
        assert!(
            zip.find("META-INF/com/android/build/gradle/app-metadata.properties")
                .is_some()
        );
        for name in [
            "META-INF/MANIFEST.MF",
            "META-INF/CERT.SF",
            "META-INF/CERT.EC",
        ] {
            assert!(zip.find(name).is_some(), "{name}");
        }
        // Untouched entries survive byte for byte.
        assert_eq!(
            zip.read(zip.find("classes.dex").unwrap()).unwrap(),
            vec![3; 5000]
        );
        assert_eq!(
            zip.read(zip.find("lib/arm64-v8a/libwolf.so").unwrap())
                .unwrap(),
            vec![9; 777]
        );
        assert_eq!(
            zip.read(zip.find("assets/soundfont.sf2").unwrap()).unwrap(),
            vec![5; 333]
        );
    }

    #[test]
    fn manifest_and_icons_are_patched() {
        let (apk, _) = build();
        let zip = ZipArchive::parse(&apk).unwrap();
        let manifest =
            crate::axml::Axml::parse(&zip.read(zip.find("AndroidManifest.xml").unwrap()).unwrap())
                .unwrap();
        let elements = manifest.elements();
        let attr = |element: &str, name: &str| {
            elements
                .iter()
                .find(|e| e.name == element)
                .and_then(|e| e.attributes.iter().find(|(n, _)| n == name))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            attr("manifest", "package"),
            Some(Value::Str("com.easywolf.game.my_game_1a2b3c".into()))
        );
        assert_eq!(
            attr("application", "label"),
            Some(Value::Str("星降る庭".into()))
        );
        assert_eq!(attr("activity", "screenOrientation"), Some(Value::Int(6)));
        assert!(!elements.iter().any(|e| {
            e.attributes
                .iter()
                .any(|(_, v)| *v == Value::Str(crate::axml::MANAGE_EXTERNAL_STORAGE.into()))
        }));

        let small = decode_png(
            &zip.read(zip.find("res/mipmap-mdpi-v4/ic_launcher.png").unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(small.dimensions(), (48, 48));
        let foreground = decode_png(
            &zip.read(
                zip.find("res/mipmap-xxhdpi-v4/ic_launcher_foreground.png")
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(foreground.dimensions(), (324, 324));
        assert_eq!(
            foreground.get_pixel(2, 2).0[3],
            0,
            "the safe-zone margin is transparent"
        );
        assert!(foreground.get_pixel(162, 162).0[3] > 0);
    }

    #[test]
    fn the_v2_signing_block_is_where_android_looks_and_verifies() {
        let (apk, _) = build();
        let key = test_key();
        let eocd = apk.len() - 22;
        assert_eq!(&apk[eocd..eocd + 4], b"PK\x05\x06");
        let cd_offset = u32_at(&apk, eocd + 16) as usize;
        let cd_size = u32_at(&apk, eocd + 12) as usize;
        assert_eq!(
            &apk[cd_offset..cd_offset + 4],
            b"PK\x01\x02",
            "the central directory starts at the offset in the end record"
        );
        assert_eq!(cd_offset + cd_size, eocd);
        // The block ends right before the central directory with its magic.
        assert_eq!(&apk[cd_offset - 16..cd_offset], b"APK Sig Block 42");
        let size_field = u64_at(&apk, cd_offset - 24) as usize;
        let block_start = cd_offset - (size_field + 8);
        assert_eq!(u64_at(&apk, block_start) as usize, size_field);
        let pair_len = u64_at(&apk, block_start + 8) as usize;
        assert_eq!(u32_at(&apk, block_start + 16), V2_BLOCK_ID);
        let value = &apk[block_start + 20..block_start + 16 + pair_len];

        // Recompute the content digest the way the scheme defines it, from the finished file.
        let mut end_record = apk[eocd..].to_vec();
        end_record[16..20].copy_from_slice(&(block_start as u32).to_le_bytes());
        let mut digests = Vec::new();
        let mut count = 0u32;
        for section in [&apk[..block_start], &apk[cd_offset..eocd], &end_record[..]] {
            for chunk in section.chunks(CHUNK) {
                push_chunk_digest(&mut digests, chunk);
                count += 1;
            }
        }
        let mut top = Sha256::new();
        top.update([0x5a]);
        top.update(count.to_le_bytes());
        top.update(&digests);
        let expected = top.finalize();

        let (signers, _) = lp(value, 0);
        let (signer, _) = lp(signers, 0);
        let (signed_data, after) = lp(signer, 0);
        let (signatures, after) = lp(signer, after);
        let (public_key, _) = lp(signer, after);
        assert_eq!(public_key, key.public_key_der());
        let (digests_field, next) = lp(signed_data, 0);
        let (certificates, _) = lp(signed_data, next);
        let (record, _) = lp(digests_field, 0);
        assert_eq!(SIGNATURE_ECDSA_SHA256, 0x0201);
        assert_eq!(u32_at(record, 0), 0x0201);
        assert_eq!(
            lp(record, 4).0,
            expected.as_slice(),
            "the digest in the block is the file's"
        );
        assert_eq!(lp(certificates, 0).0, key.certificate_der());
        let (signature_record, _) = lp(signatures, 0);
        assert_eq!(u32_at(signature_record, 0), SIGNATURE_ECDSA_SHA256);
        let signature = lp(signature_record, 4).0;
        assert!(
            verify(&key, signed_data, signature),
            "the signature covers the signed data"
        );
        // Every entry still reads through the shifted-free central directory.
        let zip = ZipArchive::parse(&apk).unwrap();
        for entry in zip.entries() {
            zip.read(entry).unwrap();
        }
        assert_eq!(zip.central_directory_offset(), cd_offset);
    }

    #[test]
    fn the_v1_signature_files_describe_every_entry() {
        let (apk, _) = build();
        let key = test_key();
        let zip = ZipArchive::parse(&apk).unwrap();
        let read = |name: &str| zip.read(zip.find(name).unwrap()).unwrap();
        let manifest = read("META-INF/MANIFEST.MF");
        let signature_file = String::from_utf8(read("META-INF/CERT.SF")).unwrap();
        assert!(manifest.starts_with(b"Manifest-Version: 1.0\r\n"));
        assert!(signature_file.contains(&format!(
            "SHA-256-Digest-Manifest: {}",
            sha256_base64(&manifest)
        )));
        assert!(signature_file.contains("X-Android-APK-Signed: 2"));
        let manifest_text = String::from_utf8(manifest.clone())
            .unwrap()
            .replace("\r\n ", "");
        for entry in zip.entries() {
            if entry.name.starts_with("META-INF/CERT.") || entry.name == "META-INF/MANIFEST.MF" {
                continue;
            }
            let digest = sha256_base64(&zip.read(entry).unwrap());
            assert!(
                manifest_text.contains(&format!(
                    "Name: {}\r\nSHA-256-Digest: {digest}\r\n",
                    entry.name
                )),
                "{} missing or wrong in MANIFEST.MF",
                entry.name
            );
        }
        // No physical line is longer than 72 bytes.
        assert!(manifest.split(|b| *b == b'\n').all(|line| line.len() <= 73));
        // Each section digest in the .SF is that of the section in the manifest.
        let long = "assets/Data/日本語/ほげ.ogg";
        let start = String::from_utf8(manifest.clone())
            .unwrap()
            .find(&format!("Name: {long}"))
            .unwrap();
        let section_end = manifest[start..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap()
            + 4;
        let section = &manifest[start..start + section_end];
        assert!(
            signature_file
                .replace("\r\n ", "")
                .contains(&format!("SHA-256-Digest: {}", sha256_base64(section)))
        );
        // CERT.EC (PKCS#7, ECDSA with SHA-256) carries the certificate and the signature of CERT.SF.
        let pkcs7 = read("META-INF/CERT.EC");
        assert!(
            pkcs7
                .windows(key.certificate_der().len())
                .any(|w| w == key.certificate_der())
        );
        let expected_signature = key.sign_sha256(signature_file.as_bytes());
        assert!(
            pkcs7
                .windows(expected_signature.len())
                .any(|w| w == expected_signature.as_slice())
        );
        assert!(verify(&key, signature_file.as_bytes(), &expected_signature));
    }

    #[test]
    fn long_names_wrap_at_72_bytes_on_character_boundaries() {
        let mut out = Vec::new();
        push_wrapped(&mut out, &format!("Name: {}", "日本語".repeat(20)));
        let text = String::from_utf8(out.clone()).unwrap();
        assert!(out.split(|b| *b == b'\n').all(|line| line.len() <= 73));
        assert_eq!(
            text.replace("\r\n ", "").trim_end(),
            format!("Name: {}", "日本語".repeat(20))
        );
    }

    #[test]
    fn builds_are_reproducible_and_templates_are_checked() {
        assert_eq!(build().0, build().0);
        let key = test_key();
        let empty = ZipWriter::new(Vec::new()).finish().unwrap();
        assert!(build_apk(&empty, &spec(), &key, Cursor::new(Vec::new())).is_err());
        assert!(build_apk(b"not a zip", &spec(), &key, Cursor::new(Vec::new())).is_err());
        let mut twice = spec();
        twice.assets.push(twice.assets[0].clone());
        assert!(build_apk(&template_apk(), &twice, &key, Cursor::new(Vec::new())).is_err());
        // Without a game icon the template's launcher icons stay.
        let mut plain = spec();
        plain.icon_png = None;
        let (cursor, report) =
            build_apk(&template_apk(), &plain, &key, Cursor::new(Vec::new())).unwrap();
        assert_eq!(report.icons_replaced, 0);
        let apk = cursor.into_inner();
        let zip = ZipArchive::parse(&apk).unwrap();
        let kept = zip
            .read(zip.find("res/mipmap-mdpi-v4/ic_launcher.png").unwrap())
            .unwrap();
        assert_eq!(kept, encode_png(&generic_icon(48)).unwrap());
    }

    #[test]
    fn a_game_becomes_an_apk_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("my game");
        crate::discovery::fixture::make_game(&root, true);
        let template = dir.path().join("easywolf-android.apk");
        fs::write(&template, template_apk()).unwrap();
        let output = dir.path().join("out").join("game.apk");
        let report = package_apk(
            &Game::discover(&root).unwrap(),
            &template,
            &test_key(),
            &output,
        )
        .unwrap();
        assert!(
            report.package.starts_with("com.easywolf.game.my_game_"),
            "{}",
            report.package
        );
        assert_eq!(report.icons_replaced, 2);
        let apk = fs::read(&output).unwrap();
        let zip = ZipArchive::parse(&apk).unwrap();
        assert!(zip.find("assets/Data/BasicData/Game.dat").is_some());
        assert!(zip.find("assets/Data/日本語/ほげ.ogg").is_none());
        assert!(zip.find("assets/Data/Sound/日本語/ほげ.ogg").is_some());
        assert!(zip.find("assets/Data/extra.WOLF").is_some());
        assert_eq!(
            zip.read(zip.find("assets/soundfont.sf2").unwrap()).unwrap(),
            b"sf2"
        );
        assert_eq!(
            zip.read(zip.find("assets/Data/soundfont.sf2").unwrap())
                .unwrap(),
            b"sf2"
        );
        assert!(
            zip.find("assets/Data/Thumbs.db").is_none()
                && zip.find("assets/Data/run.bat").is_none()
        );
        assert!(!output.with_extension("apk.partial").exists());
    }

    fn index_lines(spec: &ApkSpec) -> Vec<String> {
        let AssetData::Bytes(bytes) = asset(spec, ASSET_INDEX_ASSET) else {
            panic!("the index is held in memory");
        };
        String::from_utf8(bytes.clone())
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_asset_index_lists_the_data_entries_sorted_and_without_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        crate::discovery::fixture::make_game(&root, true);
        let spec = ApkSpec::for_game(&Game::discover(&root).unwrap()).unwrap();
        let lines = index_lines(&spec);
        let mut expected: Vec<String> = spec
            .assets
            .iter()
            .filter_map(|a| a.name.strip_prefix("assets/Data/").map(str::to_owned))
            .collect();
        expected.sort();
        assert_eq!(lines, expected);
        assert!(lines.contains(&"BasicData/Game.dat".to_owned()));
        assert!(lines.contains(&"soundfont.sf2".to_owned()));
        // The entries outside `Data/` are not game files.
        assert!(
            lines
                .iter()
                .all(|line| !line.contains("easywolf-asset-index") && line != "splash.png")
        );
        assert!(spec.assets.iter().any(|a| a.name == ASSET_INDEX_ASSET));
    }

    #[test]
    fn the_asset_index_is_written_to_the_assets_root_of_the_apk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        crate::discovery::fixture::make_game(&root, true);
        let spec = ApkSpec::for_game(&Game::discover(&root).unwrap()).unwrap();
        let (cursor, _) =
            build_apk(&template_apk(), &spec, &test_key(), Cursor::new(Vec::new())).unwrap();
        let apk = cursor.into_inner();
        let zip = ZipArchive::parse(&apk).unwrap();
        assert!(zip.find("assets/Data/easywolf-asset-index.txt").is_none());
        let text = zip.read(zip.find(ASSET_INDEX_ASSET).unwrap()).unwrap();
        assert_eq!(text, index_lines(&spec).join("\n").into_bytes());
    }

    #[test]
    fn an_index_of_no_data_entries_is_empty() {
        assert_eq!(asset_index(["assets/splash.png"].into_iter()), "");
        assert_eq!(
            asset_index(["assets/Data/b", "assets/Data/B", "assets/Data/a/c"].into_iter()),
            "B\na/c\nb"
        );
    }

    fn png_game(root: &Path) -> Game {
        crate::discovery::fixture::make_game(root, true);
        crate::compress::fixture::add_pngs(root);
        Game::discover(root).unwrap()
    }

    fn asset<'a>(spec: &'a ApkSpec, name: &str) -> &'a AssetData {
        &spec.assets.iter().find(|a| a.name == name).unwrap().data
    }

    #[test]
    fn optimized_pngs_become_in_memory_assets_and_the_rest_stay_paths() {
        use crate::compress::fixture::{color_type, noisy_png};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        let game = png_game(&root);
        let original = noisy_png();

        let plain = ApkSpec::for_game(&game).unwrap();
        assert!(matches!(
            asset(&plain, "assets/Data/Pic/Face.png"),
            AssetData::Path(_)
        ));
        let none = ApkSpec::for_game_with_compress(&game, CompressProfile::None).unwrap();
        assert!(matches!(
            asset(&none, "assets/Data/Pic/Face.png"),
            AssetData::Path(_)
        ));

        for profile in [CompressProfile::Lossless, CompressProfile::Lossy] {
            let spec = ApkSpec::for_game_with_compress(&game, profile).unwrap();
            assert_eq!(spec.assets.len(), plain.assets.len());
            let AssetData::Bytes(face) = asset(&spec, "assets/Data/Pic/Face.png") else {
                panic!("an optimized PNG is held in memory");
            };
            let AssetData::Bytes(tiles) = asset(&spec, "assets/Data/MapChip/Tiles.png") else {
                panic!("an optimized PNG is held in memory");
            };
            assert!(face.len() < original.len() && tiles.len() < original.len());
            let rgba = |png: &[u8]| image::load_from_memory(png).unwrap().to_rgba8();
            assert_eq!(rgba(tiles), rgba(&original));
            assert_eq!(color_type(tiles), 6);
            assert_eq!(
                color_type(face),
                if profile == CompressProfile::Lossy {
                    3
                } else {
                    6
                }
            );
            assert!(matches!(
                asset(&spec, "assets/Data/BasicData/Game.dat"),
                AssetData::Path(_)
            ));
        }
        assert_eq!(fs::read(root.join("Data/Pic/Face.png")).unwrap(), original);
    }

    #[test]
    fn a_compressed_apk_holds_the_smaller_pngs() {
        let dir = tempfile::tempdir().unwrap();
        let game = png_game(&dir.path().join("game"));
        let template = dir.path().join("easywolf-android.apk");
        fs::write(&template, template_apk()).unwrap();
        let output = dir.path().join("out/game.apk");
        package_apk_with_compress(
            &game,
            &template,
            &test_key(),
            &output,
            CompressProfile::Lossy,
        )
        .unwrap();
        let apk = fs::read(&output).unwrap();
        let zip = ZipArchive::parse(&apk).unwrap();
        let face = zip
            .read(zip.find("assets/Data/Pic/Face.png").unwrap())
            .unwrap();
        let tiles = zip
            .read(zip.find("assets/Data/MapChip/Tiles.png").unwrap())
            .unwrap();
        let original = crate::compress::fixture::noisy_png();
        assert!(face.len() < original.len() && tiles.len() < original.len());
        assert_eq!(crate::compress::fixture::color_type(&face), 3);
        assert_eq!(crate::compress::fixture::color_type(&tiles), 6);
        assert!(zip.find("assets/Data/BasicData/Game.dat").is_some());
    }

    #[test]
    fn an_apk_keeps_the_record_of_the_games_build() {
        use crate::discovery::fixture::{add_versioned_exe, make_packed_game};
        let dir = tempfile::tempdir().unwrap();
        let loose = dir.path().join("loose");
        crate::discovery::fixture::make_game(&loose, true);
        add_versioned_exe(&loose);
        let packed = dir.path().join("packed");
        make_packed_game(&packed);
        for (root, expected) in [(loose, "3.346\n"), (packed, "3.396\n")] {
            let spec = ApkSpec::for_game(&Game::discover(&root).unwrap()).unwrap();
            let name = "assets/Data/easywolf-exe-version.txt";
            let found = spec.assets.iter().find(|a| a.name == name);
            assert!(
                matches!(&found.map(|a| &a.data), Some(AssetData::Bytes(b)) if b == expected.as_bytes()),
                "{name}"
            );
        }
    }

    #[test]
    fn an_apk_carries_the_manifest_as_an_asset_or_none() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        crate::discovery::fixture::make_game(&root, false);
        let template = dir.path().join("easywolf-android.apk");
        fs::write(&template, template_apk()).unwrap();
        let manifest = |game: &Game, name: &str| {
            let output = dir.path().join(name);
            package_apk(game, &template, &test_key(), &output).unwrap();
            let apk = fs::read(&output).unwrap();
            // Signed with the manifest inside: it is one of the entries the v1 signature lists.
            let zip = ZipArchive::parse(&apk).unwrap();
            let listed = zip.read(zip.find("META-INF/MANIFEST.MF").unwrap()).unwrap();
            let listed =
                String::from_utf8_lossy(&listed).contains("Name: assets/easywolf.toml\r\n");
            let bytes = zip
                .find("assets/easywolf.toml")
                .map(|entry| zip.read(entry).unwrap());
            assert_eq!(listed, bytes.is_some());
            bytes
        };
        let mut game = Game::discover(&root).unwrap();
        assert_eq!(manifest(&game, "none.apk"), None);
        game.pack_config_override = Some(b"preset = \"kiosk\"\n".to_vec());
        assert_eq!(
            manifest(&game, "override.apk"),
            Some(b"preset = \"kiosk\"\n".to_vec())
        );
        fs::write(root.join("easywolf.toml"), b"preset = \"full\"\n").unwrap();
        let own = Game::discover(&root).unwrap();
        assert_eq!(
            manifest(&own, "own.apk"),
            Some(b"preset = \"full\"\n".to_vec())
        );
    }

    fn build_with(meta: &ApkPackMeta, spec: &ApkSpec) -> Result<(Vec<u8>, ApkReport)> {
        build_apk_with_meta(
            &template_apk(),
            spec,
            meta,
            &test_key(),
            Cursor::new(Vec::new()),
        )
        .map(|(cursor, report)| (cursor.into_inner(), report))
    }

    fn manifest_elements(apk: &[u8]) -> Vec<crate::axml::Element> {
        let zip = ZipArchive::parse(apk).unwrap();
        let bytes = zip.read(zip.find("AndroidManifest.xml").unwrap()).unwrap();
        crate::axml::Axml::parse(&bytes).unwrap().elements()
    }

    fn element_attr(elements: &[crate::axml::Element], element: &str, name: &str) -> Option<Value> {
        elements
            .iter()
            .find(|e| e.name == element)
            .and_then(|e| e.attributes.iter().find(|(n, _)| n == name))
            .map(|(_, value)| value.clone())
    }

    fn permissions(elements: &[crate::axml::Element]) -> Vec<Value> {
        elements
            .iter()
            .filter(|e| e.name == "uses-permission")
            .filter_map(|e| element_attr(std::slice::from_ref(e), "uses-permission", "name"))
            .collect()
    }

    #[test]
    fn the_default_meta_changes_nothing() {
        let (plain, plain_report) = build();
        let (same, report) = build_with(&ApkPackMeta::default(), &spec()).unwrap();
        assert_eq!(report.package, plain_report.package);
        assert_eq!(report.entries, plain_report.entries);
        let (a, b) = (
            ZipArchive::parse(&plain).unwrap(),
            ZipArchive::parse(&same).unwrap(),
        );
        let names = |zip: &ZipArchive| -> Vec<String> {
            zip.entries().iter().map(|e| e.name.clone()).collect()
        };
        assert_eq!(names(&a), names(&b));
        assert_eq!(
            a.read(a.find("AndroidManifest.xml").unwrap()).unwrap(),
            b.read(b.find("AndroidManifest.xml").unwrap()).unwrap()
        );
        assert!(b.find(SPLASH_ASSET).is_none());
        // The template's INTERNET permission stays; the storage one goes, as ever.
        assert_eq!(
            permissions(&manifest_elements(&same)),
            [Value::Str("android.permission.INTERNET".into())]
        );
    }

    #[test]
    fn the_meta_sets_the_package_version_orientation_and_permissions() {
        let meta = ApkPackMeta {
            package_id: Some("com.studio.my_game".into()),
            version_name: Some("1.4.2".into()),
            version_code: Some(14),
            orientation_code: Some(1),
            strip_internet: true,
            strip_vibrate: true,
            splash_bytes: None,
        };
        let (apk, report) = build_with(&meta, &spec()).unwrap();
        assert_eq!(report.package, "com.studio.my_game");
        assert_eq!(report.manifest.permissions_removed, 2);
        assert!(report.manifest.version_name_set && report.manifest.version_code_set);
        let elements = manifest_elements(&apk);
        assert_eq!(
            element_attr(&elements, "manifest", "package"),
            Some(Value::Str("com.studio.my_game".into()))
        );
        assert_eq!(
            element_attr(&elements, "manifest", "versionName"),
            Some(Value::Str("1.4.2".into()))
        );
        assert_eq!(
            element_attr(&elements, "manifest", "versionCode"),
            Some(Value::Int(14))
        );
        assert_eq!(
            element_attr(&elements, "activity", "screenOrientation"),
            Some(Value::Int(1))
        );
        assert_eq!(permissions(&elements), Vec::<Value>::new());
        // The provider's authority follows the new package.
        assert_eq!(
            element_attr(&elements, "provider", "authorities"),
            Some(Value::Str("com.studio.my_game.fileprovider".into()))
        );
        for code in [0, 10, 6] {
            let meta = ApkPackMeta {
                orientation_code: Some(code),
                ..ApkPackMeta::default()
            };
            let (apk, _) = build_with(&meta, &spec()).unwrap();
            assert_eq!(
                element_attr(&manifest_elements(&apk), "activity", "screenOrientation"),
                Some(Value::Int(code as u32))
            );
        }
        // Only INTERNET, or only VIBRATE (the template has none): one at a time.
        let internet = ApkPackMeta {
            strip_internet: true,
            ..ApkPackMeta::default()
        };
        let (apk, report) = build_with(&internet, &spec()).unwrap();
        assert_eq!(report.manifest.permissions_removed, 2);
        assert!(permissions(&manifest_elements(&apk)).is_empty());
        let vibrate = ApkPackMeta {
            strip_vibrate: true,
            ..ApkPackMeta::default()
        };
        let (_, report) = build_with(&vibrate, &spec()).unwrap();
        assert_eq!(report.manifest.permissions_removed, 1);
    }

    #[test]
    fn a_package_id_that_is_no_application_id_is_refused() {
        for id in [
            "",
            "game",
            "com..game",
            "com.1game",
            "com.my-game",
            "com.game.",
            "é.game",
        ] {
            let meta = ApkPackMeta {
                package_id: Some(id.into()),
                ..ApkPackMeta::default()
            };
            assert!(build_with(&meta, &spec()).is_err(), "{id:?}");
        }
        for id in ["a.b", "com.studio.My_Game2", "Com.A_b.c9"] {
            assert!(valid_package_id(id), "{id}");
        }
    }

    #[test]
    fn the_splash_is_stored_aligned_and_signed() {
        let splash = encode_png(&generic_icon(64)).unwrap();
        let meta = ApkPackMeta {
            splash_bytes: Some(splash.clone()),
            ..ApkPackMeta::default()
        };
        let (apk, plain) = (build_with(&meta, &spec()).unwrap().0, build().0);
        let zip = ZipArchive::parse(&apk).unwrap();
        let entry = zip.find(SPLASH_ASSET).unwrap();
        assert_eq!(zip.read(entry).unwrap(), splash);
        assert_eq!(entry.method, 0, "a PNG is stored");
        assert_eq!(offset_of(&apk, zip.raw(entry).unwrap()) % 4, 0);
        assert_eq!(
            zip.entries().len(),
            ZipArchive::parse(&plain).unwrap().entries().len() + 1
        );
        let listed = zip.read(zip.find("META-INF/MANIFEST.MF").unwrap()).unwrap();
        assert!(String::from_utf8_lossy(&listed).contains("Name: assets/splash.png\r\n"));
        assert!(
            ZipArchive::parse(&plain)
                .unwrap()
                .find(SPLASH_ASSET)
                .is_none()
        );

        // A splash replaces an entry of the name from the spec, and none is added twice.
        let mut crowded = spec();
        crowded.assets.push(ApkAsset {
            name: SPLASH_ASSET.into(),
            data: AssetData::Bytes(vec![0; 5]),
        });
        let (apk, _) = build_with(&meta, &crowded).unwrap();
        let zip = ZipArchive::parse(&apk).unwrap();
        assert_eq!(
            zip.entries()
                .iter()
                .filter(|e| e.name == SPLASH_ASSET)
                .count(),
            1
        );
        assert_eq!(zip.read(zip.find(SPLASH_ASSET).unwrap()).unwrap(), splash);
    }

    #[test]
    fn package_apk_with_meta_writes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        crate::discovery::fixture::make_game(&root, false);
        let template = dir.path().join("easywolf-android.apk");
        fs::write(&template, template_apk()).unwrap();
        let game = Game::discover(&root).unwrap();
        let meta = ApkPackMeta {
            package_id: Some("org.example.demo".into()),
            version_code: Some(3),
            splash_bytes: Some(vec![0x89, b'P', b'N', b'G']),
            ..ApkPackMeta::default()
        };
        let output = dir.path().join("out/demo.apk");
        let report = package_apk_with_meta(
            &game,
            &template,
            &test_key(),
            &output,
            CompressProfile::None,
            &meta,
        )
        .unwrap();
        assert_eq!(report.package, "org.example.demo");
        let apk = fs::read(&output).unwrap();
        assert!(
            ZipArchive::parse(&apk)
                .unwrap()
                .find(SPLASH_ASSET)
                .is_some()
        );
        assert_eq!(
            element_attr(&manifest_elements(&apk), "manifest", "versionCode"),
            Some(Value::Int(3))
        );
        // A refused package id leaves no partial file behind.
        let bad = ApkPackMeta {
            package_id: Some("nope".into()),
            ..ApkPackMeta::default()
        };
        let output = dir.path().join("out/bad.apk");
        assert!(
            package_apk_with_meta(
                &game,
                &template,
                &test_key(),
                &output,
                CompressProfile::None,
                &bad
            )
            .is_err()
        );
        assert!(!output.exists() && !output.with_extension("apk.partial").exists());
    }
}
