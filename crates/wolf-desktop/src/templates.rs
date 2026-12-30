//! The release templates `--pack` repacks: where they are cached, how they are downloaded from
//! the GitHub release and how they are checked against its `SHA256SUMS.txt`.
//!
//! A template is one of the files the release publishes (`easywolf-windows-x86_64.exe`,
//! `easywolf-android.apk`, ...): the runtime itself, which holds no game. The Windows and Linux
//! ones come once per [`Arch`] (`--arch`). It comes from a folder
//! the creator names (`--template-dir`, no network), from the cache of an earlier run, or from the
//! release, in that order. Nothing is cached before its SHA-256 matches the release's list, and a
//! cached file is used again only while it still matches.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The checksum list the release publishes beside its files.
pub const SUMS_FILE: &str = "SHA256SUMS.txt";

/// The environment variable that names the release tag, as `--release-tag`.
pub const RELEASE_TAG_ENV: &str = "EASYWOLF_RELEASE_TAG";

/// Where the release files are published.
const DOWNLOADS: &str = "https://github.com/Mysterken/EasyWolf/releases/download";

/// The answer that names the newest release.
const LATEST_RELEASE: &str = "https://api.github.com/repos/Mysterken/EasyWolf/releases/latest";

/// The most bytes one download may be: the biggest template is an APK of a few tens of MB.
const MAX_TEMPLATE_BYTES: u64 = 512 * 1024 * 1024;

/// The most bytes the checksum list or the release answer may be.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// How long one download may take in all.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);

/// The processor a desktop template is built for, as `--arch` names it. macOS (one universal zip),
/// Android (one APK) and Web (one zip) have a single release file whatever the architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Arch {
    /// 64-bit Intel/AMD.
    #[default]
    X86_64,
    /// 32-bit Intel/AMD (Windows only).
    X86,
    /// 64-bit ARM.
    Arm64,
}

impl Arch {
    /// The spelling of `--arch`, in the order the help lists them.
    pub const NAMES: [(&'static str, Self); 3] = [
        ("x86_64", Self::X86_64),
        ("x86", Self::X86),
        ("arm64", Self::Arm64),
    ];

    /// The Windows runtime the release publishes for this architecture.
    pub const fn windows_artifact(self) -> &'static str {
        match self {
            Self::X86_64 => "easywolf-windows-x86_64.exe",
            Self::X86 => "easywolf-windows-x86.exe",
            Self::Arm64 => "easywolf-windows-arm64.exe",
        }
    }

    /// The Linux runtime the release publishes for this architecture.
    ///
    /// # Errors
    /// A sentence: the release has no 32-bit Linux runtime.
    pub fn linux_artifact(self) -> Result<&'static str, String> {
        match self {
            Self::X86_64 => Ok("easywolf-linux-x86_64"),
            Self::Arm64 => Ok("easywolf-linux-arm64"),
            Self::X86 => Err(
                "there is no 32-bit (x86) Linux runtime: use --arch x86_64 or arm64 for Linux"
                    .to_owned(),
            ),
        }
    }
}

/// The operating systems whose cache folder differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheOs {
    /// `$XDG_CACHE_HOME`, else `~/.cache`.
    Linux,
    /// `%LOCALAPPDATA%`.
    Windows,
    /// `~/Library/Caches`.
    MacOs,
}

impl CacheOs {
    /// The system the program runs on.
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// The folder the templates are cached in: `<cache>/easywolf/templates`, the cache being the
/// operating system's. `None` when the system names no such place.
pub fn cache_root(os: CacheOs, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Some(user_cache_dir(os, env)?.join("templates"))
}

/// `<cache>/easywolf`, where everything this program can make again is kept. `None` when the
/// system names no cache folder.
pub fn user_cache_dir(os: CacheOs, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let given = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    let base = match os {
        CacheOs::Windows => PathBuf::from(given("LOCALAPPDATA")?),
        CacheOs::MacOs => PathBuf::from(given("HOME")?).join("Library/Caches"),
        CacheOs::Linux => match given("XDG_CACHE_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(given("HOME")?).join(".cache"),
        },
    };
    Some(base.join("easywolf"))
}

/// Whether `tag` can be a folder name and a part of a URL: letters, digits and `.`, `-`, `_`, `+`.
///
/// # Errors
/// A sentence for the creator when it cannot.
pub fn check_tag(tag: &str) -> Result<(), String> {
    let plain = !tag.is_empty()
        && tag.len() <= 100
        && !tag.starts_with('.')
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    if plain {
        Ok(())
    } else {
        Err(format!(
            "\"{tag}\" is not a release tag (letters, digits and . - _ + only)"
        ))
    }
}

/// The SHA-256 of `bytes` in lower-case hexadecimal.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut text = String::with_capacity(64);
    for byte in digest {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The digest `sums` (`<hex>  <name>` lines, a `*` before the name allowed) lists for `name`.
pub fn digest_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (digest, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        let hex = digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit());
        (hex && file == name).then(|| digest.to_ascii_lowercase())
    })
}

/// How a template is fetched: the network, or a test's table.
pub trait Fetch {
    /// The body of `url`, at most `limit` bytes.
    ///
    /// # Errors
    /// A sentence for the creator.
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, String>;
}

/// HTTPS to the release, with rustls and the operating system's trust roots.
pub struct Http {
    agent: ureq::Agent,
}

impl Http {
    /// A client that follows the redirects GitHub answers downloads with, and only over HTTPS.
    pub fn new() -> Self {
        Self::bounded(DOWNLOAD_TIMEOUT, "easywolf-packer")
    }

    /// Like [`Self::new`], for a request that names itself `user_agent` and gives up after
    /// `timeout`.
    pub fn bounded(timeout: Duration, user_agent: &str) -> Self {
        let certs: Vec<ureq::tls::Certificate<'static>> = rustls_native_certs::load_native_certs()
            .certs
            .iter()
            .map(|cert| ureq::tls::Certificate::from_der(cert.as_ref()).to_owned())
            .collect();
        // `ring` stays the provider on purpose: the suggested replacement needs a C toolchain
        // and brings licenses the dependency policy does not allow.
        #[expect(deprecated, reason = "ring has no post-quantum key exchange")]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .root_certs(ureq::tls::RootCerts::new_with_certs(&certs))
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(true)
            .timeout_global(Some(timeout))
            .user_agent(user_agent)
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl Fetch for Http {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| format!("could not download {url}: {error}"))?;
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|error| format!("could not read {url}: {error}"))
    }
}

/// No network at all: what a template folder is read with.
pub struct Offline;

impl Fetch for Offline {
    fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, String> {
        Err(format!("not downloading {url}: a template folder is used"))
    }
}

/// Where the templates come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A folder holding the release files, read as they are (`--template-dir`).
    Dir(PathBuf),
    /// The release called `tag`, or the newest when `None`, through the cache.
    Release {
        /// The tag (`v0.1.0-alpha`).
        tag: Option<String>,
    },
}

/// The templates of one run.
pub struct Templates<F: Fetch> {
    source: Source,
    cache: Option<PathBuf>,
    fetch: F,
    resolved: RefCell<Option<String>>,
}

impl<F: Fetch> Templates<F> {
    /// The templates from `source`, cached below `cache` (when the system has a cache folder).
    pub fn new(source: Source, cache: Option<PathBuf>, fetch: F) -> Self {
        Self {
            source,
            cache,
            fetch,
            resolved: RefCell::new(None),
        }
    }

    /// The tag to use: the given one, else the newest release, else (offline) the newest tag the
    /// cache holds `artifact` of.
    fn tag(&self, artifact: &str) -> Result<String, String> {
        if let Some(tag) = self.resolved.borrow().clone() {
            return Ok(tag);
        }
        let tag = match &self.source {
            Source::Release { tag: Some(tag) } => {
                check_tag(tag)?;
                tag.clone()
            }
            _ => match self.latest_tag() {
                Ok(tag) => tag,
                Err(error) => self.newest_cached_tag(artifact).ok_or_else(|| {
                    format!(
                        "{error}; no cached template to fall back on (pass --release-tag, or \
                         --template-dir with the release files)"
                    )
                })?,
            },
        };
        *self.resolved.borrow_mut() = Some(tag.clone());
        Ok(tag)
    }

    fn latest_tag(&self) -> Result<String, String> {
        let body = self.fetch.get(LATEST_RELEASE, MAX_TEXT_BYTES)?;
        let answer: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|error| format!("the release answer: {error}"))?;
        let tag = answer
            .get("tag_name")
            .and_then(serde_json::Value::as_str)
            .ok_or("the release answer names no tag")?;
        check_tag(tag)?;
        Ok(tag.to_owned())
    }

    /// The tag folder of the cache that holds `artifact` and was written last.
    fn newest_cached_tag(&self, artifact: &str) -> Option<String> {
        let root = self.cache.as_ref()?;
        fs::read_dir(root)
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().join(artifact).is_file())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                check_tag(&name).ok()?;
                let written = entry.metadata().ok()?.modified().ok()?;
                Some((written, name))
            })
            .max()
            .map(|(_, name)| name)
    }

    /// The path of the template file `artifact`, downloaded and verified when it is not at hand.
    /// `say` is told what is happening (a download starts).
    ///
    /// # Errors
    /// A sentence for the creator: the file is missing, cannot be downloaded or fails its check.
    pub fn template(&self, artifact: &str, say: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
        match &self.source {
            Source::Dir(dir) => from_dir(dir, artifact),
            Source::Release { .. } => self.release_template(artifact, say),
        }
    }

    fn release_template(
        &self,
        artifact: &str,
        say: &mut dyn FnMut(&str),
    ) -> Result<PathBuf, String> {
        let cache = self.cache.as_ref().ok_or(
            "this system names no cache folder for the templates; use --template-dir".to_owned(),
        )?;
        let tag = self.tag(artifact)?;
        let folder = cache.join(&tag);
        let file = folder.join(artifact);
        let sums_path = folder.join(SUMS_FILE);
        if let (Ok(bytes), Ok(sums)) = (fs::read(&file), fs::read_to_string(&sums_path))
            && digest_of(&sums, artifact).is_some_and(|digest| digest == sha256_hex(&bytes))
        {
            return Ok(file);
        }
        say(&format!("Downloading {artifact} ({tag})..."));
        let sums_bytes = self
            .fetch
            .get(&format!("{DOWNLOADS}/{tag}/{SUMS_FILE}"), MAX_TEXT_BYTES)?;
        let sums = String::from_utf8(sums_bytes)
            .map_err(|_| format!("{SUMS_FILE} of {tag} is not text"))?;
        let expected = digest_of(&sums, artifact)
            .ok_or_else(|| format!("{SUMS_FILE} of {tag} lists no {artifact}"))?;
        let bytes = self
            .fetch
            .get(&format!("{DOWNLOADS}/{tag}/{artifact}"), MAX_TEMPLATE_BYTES)?;
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(format!(
                "{artifact} of {tag} does not match {SUMS_FILE} (expected {expected}, got {actual}); \
                 it was not kept"
            ));
        }
        fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let partial = folder.join(format!("{artifact}.partial"));
        fs::write(&partial, &bytes).map_err(|error| format!("{}: {error}", partial.display()))?;
        fs::rename(&partial, &file).map_err(|error| format!("{}: {error}", file.display()))?;
        // The list is kept last: a file without its list is downloaded again.
        fs::write(&sums_path, sums).map_err(|error| format!("{}: {error}", sums_path.display()))?;
        Ok(file)
    }
}

/// `artifact` in the creator's folder; checked against a `SHA256SUMS.txt` there when it has one
/// that lists the file.
fn from_dir(dir: &Path, artifact: &str) -> Result<PathBuf, String> {
    let file = dir.join(artifact);
    let bytes = fs::read(&file).map_err(|error| {
        format!(
            "{}: {error} (the folder of --template-dir holds the release files by their release names)",
            file.display()
        )
    })?;
    if let Ok(sums) = fs::read_to_string(dir.join(SUMS_FILE))
        && let Some(expected) = digest_of(&sums, artifact)
        && expected != sha256_hex(&bytes)
    {
        return Err(format!(
            "{} does not match {SUMS_FILE} beside it",
            file.display()
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_server_that_never_answers_is_given_up_on() {
        use super::Fetch as _;
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/", silent.local_addr().unwrap());
        let began = std::time::Instant::now();
        let http = super::Http::bounded(std::time::Duration::from_millis(300), "EasyWolf");
        assert!(http.get(&url, 16).is_err());
        assert!(began.elapsed() < std::time::Duration::from_secs(20));
    }

    use std::cell::Cell;
    use std::collections::HashMap;

    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn each_architecture_has_its_own_release_files() {
        assert_eq!(Arch::default(), Arch::X86_64);
        let windows: Vec<_> = Arch::NAMES
            .iter()
            .map(|(_, a)| a.windows_artifact())
            .collect();
        assert_eq!(
            windows,
            [
                "easywolf-windows-x86_64.exe",
                "easywolf-windows-x86.exe",
                "easywolf-windows-arm64.exe"
            ]
        );
        assert_eq!(Arch::X86_64.linux_artifact(), Ok("easywolf-linux-x86_64"));
        assert_eq!(Arch::Arm64.linux_artifact(), Ok("easywolf-linux-arm64"));
        let error = Arch::X86.linux_artifact().unwrap_err();
        assert!(error.contains("x86") && error.contains("Linux"), "{error}");
    }

    const TAG: &str = "v0.1.0-alpha";
    const FILE: &str = "easywolf-web.zip";

    /// A table of URLs and what they answer, counting the requests.
    struct Fake {
        answers: HashMap<String, Vec<u8>>,
        calls: Cell<usize>,
    }

    impl Fake {
        fn release(files: &[(&str, &[u8])], listed: &[(&str, &str)]) -> Self {
            let mut answers = HashMap::new();
            for (name, bytes) in files {
                answers.insert(format!("{DOWNLOADS}/{TAG}/{name}"), bytes.to_vec());
            }
            let sums: String = listed
                .iter()
                .map(|(digest, name)| format!("{digest}  {name}\n"))
                .collect();
            answers.insert(format!("{DOWNLOADS}/{TAG}/{SUMS_FILE}"), sums.into_bytes());
            answers.insert(
                LATEST_RELEASE.to_owned(),
                format!("{{\"tag_name\":\"{TAG}\"}}").into_bytes(),
            );
            Self {
                answers,
                calls: Cell::new(0),
            }
        }
    }

    impl Fetch for &Fake {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, String> {
            self.calls.set(self.calls.get() + 1);
            self.answers
                .get(url)
                .cloned()
                .ok_or_else(|| format!("offline: {url}"))
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-tpl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn release_templates<'a>(
        cache: &Path,
        fake: &'a Fake,
        tag: Option<&str>,
    ) -> Templates<&'a Fake> {
        Templates::new(
            Source::Release {
                tag: tag.map(str::to_owned),
            },
            Some(cache.to_path_buf()),
            fake,
        )
    }

    #[test]
    fn the_cache_folder_follows_the_system() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        assert_eq!(
            cache_root(
                CacheOs::Linux,
                &env(&[("XDG_CACHE_HOME", "/xdg"), ("HOME", "/home/a")])
            ),
            Some(PathBuf::from("/xdg/easywolf/templates"))
        );
        assert_eq!(
            cache_root(
                CacheOs::Linux,
                &env(&[("XDG_CACHE_HOME", " "), ("HOME", "/home/a")])
            ),
            Some(PathBuf::from("/home/a/.cache/easywolf/templates"))
        );
        assert_eq!(
            cache_root(
                CacheOs::Windows,
                &env(&[("LOCALAPPDATA", "C:\\Users\\a\\AppData\\Local")])
            ),
            Some(
                PathBuf::from("C:\\Users\\a\\AppData\\Local")
                    .join("easywolf")
                    .join("templates")
            )
        );
        assert_eq!(
            cache_root(CacheOs::MacOs, &env(&[("HOME", "/Users/a")])),
            Some(PathBuf::from("/Users/a/Library/Caches/easywolf/templates"))
        );
        assert_eq!(cache_root(CacheOs::Linux, &env(&[])), None);
    }

    #[test]
    fn a_tag_must_be_a_plain_name() {
        assert!(check_tag("v0.1.0-alpha").is_ok());
        assert!(check_tag("dev-12+x_y").is_ok());
        for bad in ["", "..", ".hidden", "a/b", "a\\b", "v1 2", "v1?x=1", "é"] {
            assert!(check_tag(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_sums_list_is_read_by_file_name() {
        let hex = "a".repeat(64);
        let other = "B".repeat(64);
        let sums = format!("{hex}  easywolf-web.zip\n{other} *easywolf-android.apk\nnot a line\n");
        assert_eq!(digest_of(&sums, "easywolf-web.zip"), Some(hex));
        assert_eq!(
            digest_of(&sums, "easywolf-android.apk"),
            Some("b".repeat(64))
        );
        assert_eq!(digest_of(&sums, "easywolf-linux-x86_64"), None);
        assert_eq!(digest_of("abc  easywolf-web.zip", "easywolf-web.zip"), None);
    }

    #[test]
    fn sha256_matches_the_known_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_download_is_verified_cached_and_then_used_offline() {
        let cache = scratch("download");
        let bytes: &[u8] = b"PK template";
        let digest = sha256_hex(bytes);
        let fake = Fake::release(&[(FILE, bytes)], &[(&digest, FILE)]);
        let mut said = Vec::new();
        let path = release_templates(&cache, &fake, Some(TAG))
            .template(FILE, &mut |text| said.push(text.to_owned()))
            .unwrap();
        assert_eq!(path, cache.join(TAG).join(FILE));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(said.len(), 1);
        assert_eq!(fake.calls.get(), 2, "the list and the file");

        // A second run finds both on disk: no request at all.
        let offline = Fake::release(&[], &[]);
        let again = release_templates(&cache, &offline, Some(TAG))
            .template(FILE, &mut |_| panic!("nothing is downloaded"))
            .unwrap();
        assert_eq!(again, path);
        assert_eq!(offline.calls.get(), 0);
    }

    #[test]
    fn a_file_that_fails_its_check_is_not_kept() {
        let cache = scratch("mismatch");
        let wrong = "0".repeat(64);
        let fake = Fake::release(&[(FILE, b"tampered")], &[(&wrong, FILE)]);
        let error = release_templates(&cache, &fake, Some(TAG))
            .template(FILE, &mut |_| {})
            .unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert!(!cache.join(TAG).join(FILE).exists());
        assert!(!cache.join(TAG).join(SUMS_FILE).exists());
    }

    #[test]
    fn a_file_the_list_omits_is_refused() {
        let cache = scratch("omitted");
        let digest = sha256_hex(b"x");
        let fake = Fake::release(&[(FILE, b"x")], &[(&digest, "other.zip")]);
        let error = release_templates(&cache, &fake, Some(TAG))
            .template(FILE, &mut |_| {})
            .unwrap_err();
        assert!(error.contains("lists no"), "{error}");
    }

    #[test]
    fn a_cached_file_that_changed_is_downloaded_again() {
        let cache = scratch("changed");
        let bytes: &[u8] = b"good";
        let digest = sha256_hex(bytes);
        let fake = Fake::release(&[(FILE, bytes)], &[(&digest, FILE)]);
        let templates = release_templates(&cache, &fake, Some(TAG));
        let path = templates.template(FILE, &mut |_| {}).unwrap();
        fs::write(&path, b"damaged").unwrap();
        let path = templates.template(FILE, &mut |_| {}).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn the_newest_release_names_the_tag_when_none_is_given() {
        let cache = scratch("latest");
        let digest = sha256_hex(b"x");
        let fake = Fake::release(&[(FILE, b"x")], &[(&digest, FILE)]);
        let path = release_templates(&cache, &fake, None)
            .template(FILE, &mut |_| {})
            .unwrap();
        assert_eq!(path, cache.join(TAG).join(FILE));
    }

    #[test]
    fn offline_the_newest_cached_tag_is_used() {
        let cache = scratch("fallback");
        let folder = cache.join("v0.0.9");
        fs::create_dir_all(&folder).unwrap();
        let bytes: &[u8] = b"cached";
        fs::write(folder.join(FILE), bytes).unwrap();
        fs::write(
            folder.join(SUMS_FILE),
            format!("{}  {FILE}\n", sha256_hex(bytes)),
        )
        .unwrap();
        let down = Fake::release(&[], &[]);
        let down = Fake {
            answers: HashMap::new(),
            calls: down.calls,
        };
        let path = release_templates(&cache, &down, None)
            .template(FILE, &mut |_| panic!("no download"))
            .unwrap();
        assert_eq!(path, folder.join(FILE));

        let empty = scratch("fallback-empty");
        let error = release_templates(&empty, &down, None)
            .template(FILE, &mut |_| {})
            .unwrap_err();
        assert!(error.contains("--template-dir"), "{error}");
    }

    #[test]
    fn a_template_folder_is_read_without_the_network() {
        let dir = scratch("dir");
        fs::write(dir.join(FILE), b"local").unwrap();
        let fake = Fake::release(&[], &[]);
        let templates = Templates::new(Source::Dir(dir.clone()), None, &fake);
        assert_eq!(
            templates.template(FILE, &mut |_| {}).unwrap(),
            dir.join(FILE)
        );
        assert_eq!(fake.calls.get(), 0);
        let error = templates
            .template("easywolf-android.apk", &mut |_| {})
            .unwrap_err();
        assert!(error.contains("easywolf-android.apk"), "{error}");
    }

    #[test]
    fn a_template_folder_with_a_list_is_checked_against_it() {
        let dir = scratch("dir-sums");
        fs::write(dir.join(FILE), b"local").unwrap();
        fs::write(dir.join(SUMS_FILE), format!("{}  {FILE}\n", "1".repeat(64))).unwrap();
        let fake = Fake::release(&[], &[]);
        let error = Templates::new(Source::Dir(dir.clone()), None, &fake)
            .template(FILE, &mut |_| {})
            .unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        fs::write(
            dir.join(SUMS_FILE),
            format!("{}  {FILE}\n", sha256_hex(b"local")),
        )
        .unwrap();
        assert!(
            Templates::new(Source::Dir(dir), None, &fake)
                .template(FILE, &mut |_| {})
                .is_ok()
        );
    }
}
