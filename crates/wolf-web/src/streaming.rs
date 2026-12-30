//! A game streamed from a remote ZIP archive with HTTP range requests: the
//! archive's central directory is read from its tail ([`fetch_archive_index`]),
//! and the entries a game needs are fetched, one range each, and unpacked
//! into a [`StreamingVfs`] ([`hydrate_tier1_boot`]).

use js_sys::{Array, Promise, Reflect, Uint8Array};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use wasm_bindgen_futures::{JsFuture, future_to_promise, spawn_local};
use web_sys::{
    Cache, CacheStorage, Headers, Request, RequestCache, RequestInit, Response, Storage,
};
use wolf_core::{SceneDependencies, extract_scene_dependencies};
use wolf_host::ContainerRegistry;
use wolf_host::GameFiles;
use wolf_host::sideload::{
    SideloadError, ZipEntry, locate_zip_directory, parse_zip_directory, read_zip_entry_slice,
};
use wolf_host::streaming::{
    StreamingIndex, StreamingVfs, boot_visual_paths, map_visual_paths, start_map_path,
    target_map_path,
};
pub use wolf_host::streaming::{boot_font_paths, tier1_core_paths};
use wolf_parsers::WolfMap;
use wolf_render::{StreamProgress, StreamState};

use crate::platform::method;

/// How much of the archive's end is fetched first: the end record, and the
/// central directory when it is short enough.
pub const TAIL_LEN: u64 = 65_536;

/// The first and last byte of the archive's tail, for an archive of `total`
/// bytes; `None` for an empty archive.
pub fn tail_range(total: u64) -> Option<(u64, u64)> {
    let last = total.checked_sub(1)?;
    Some((total.saturating_sub(TAIL_LEN), last))
}

/// The `Range` header value for bytes `start` to `end`, both included.
pub fn range_header(start: u64, end: u64) -> String {
    format!("bytes={start}-{end}")
}

/// What reading an archive's central directory takes after its tail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryPlan {
    /// The directory was in the tail: its entries, and where it starts.
    Listed(Vec<ZipEntry>, u64),
    /// The directory starts before the tail: fetch bytes `start` to `end`
    /// and read `count` entries from them ([`parse_zip_directory`]).
    Fetch {
        /// First byte to fetch, included.
        start: u64,
        /// Last byte to fetch, included.
        end: u64,
        /// Number of directory entries to read.
        count: u16,
    },
}

/// How to read the central directory of an archive of `total` bytes, given
/// `tail`, its last bytes.
///
/// # Errors
///
/// `tail` holds no end record, the archive is a ZIP64 one, or the directory
/// lies outside the archive.
pub fn plan_directory(tail: &[u8], total: u64) -> Result<DirectoryPlan, SideloadError> {
    let broken = || SideloadError::new("the ZIP archive is damaged or incomplete");
    let location = locate_zip_directory(tail)?;
    let directory_end = location
        .offset
        .checked_add(location.size)
        .filter(|&end| end <= total)
        .ok_or_else(broken)?;
    let tail_start = total.saturating_sub(tail.len() as u64);
    if location.offset >= tail_start {
        let from = usize::try_from(location.offset - tail_start).map_err(|_| broken())?;
        let to = usize::try_from(directory_end - tail_start).map_err(|_| broken())?;
        let directory = tail.get(from..to).ok_or_else(broken)?;
        return parse_zip_directory(directory, location.count)
            .map(|entries| DirectoryPlan::Listed(entries, location.offset));
    }
    Ok(DirectoryPlan::Fetch {
        start: location.offset,
        end: directory_end.saturating_sub(1),
        count: location.count,
    })
}

/// `error` in a line: the message of a JavaScript `Error`, else what it
/// prints as (not its stack, which `{error:?}` would give).
fn describe_error(error: &JsValue) -> String {
    Reflect::get(error, &"message".into())
        .ok()
        .and_then(|message| message.as_string())
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"))
}

fn js_error(error: &SideloadError) -> JsValue {
    JsValue::from_str(&error.to_string())
}

/// How soon the browser should serve a fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchPriority {
    /// What the game waits for.
    Auto,
    /// Ahead of need: the browser serves it after the rest (the Fetch
    /// Priority API's `priority: "low"`).
    Low,
}

/// Bytes `start` to `end` (both included; a server clamps `end` to the end
/// of the file) of the file at `url`.
///
/// # Errors
///
/// As [`fetch_range_with_priority`].
pub async fn fetch_range(url: &str, start: u64, end: u64) -> Result<Vec<u8>, JsValue> {
    fetch_range_with_priority(url, start, end, FetchPriority::Auto).await
}

/// [`fetch_range`] at `priority`.
///
/// # Errors
///
/// The request fails, or the server answers with anything but `206 Partial
/// Content` (a server that ignores `Range` would send the whole archive).
pub async fn fetch_range_with_priority(
    url: &str,
    start: u64,
    end: u64,
    priority: FetchPriority,
) -> Result<Vec<u8>, JsValue> {
    let headers = Headers::new()?;
    headers.set("Range", &range_header(start, end))?;
    let init = RequestInit::new();
    init.set_headers(&headers);
    // The browser's HTTP cache keeps one entry for the whole archive, which every range of it
    // shares; on a large archive Chrome can give a range up there
    // (`ERR_CACHE_OPERATION_NOT_SUPPORTED`), and the game does not start. What is fetched is kept
    // by [`PersistentCache`] anyway.
    init.set_cache(RequestCache::NoStore);
    if priority == FetchPriority::Low {
        // web-sys has no binding for the Fetch Priority option yet; a
        // browser without it ignores the property.
        Reflect::set(&init, &"priority".into(), &"low".into())?;
    }
    let request = Request::new_with_str_and_init(url, &init)?;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let response: Response = JsFuture::from(window.fetch_with_request(&request))
        .await?
        .dyn_into()?;
    if response.status() != 206 {
        return Err(JsValue::from_str(&format!(
            "{url}: expected 206 Partial Content for {}, got {}",
            range_header(start, end),
            response.status()
        )));
    }
    let buffer = JsFuture::from(response.array_buffer()?).await?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

/// Where a streamed archive comes from: its URL, and the browser's
/// persistent cache in front of it when there is one.
#[derive(Debug, Clone)]
pub struct Remote {
    /// The archive's URL.
    pub url: String,
    /// The persistent cache in front of the URL, when the browser offers one.
    pub cache: Option<PersistentCache>,
}

/// Every cache this player keeps starts with this.
const CACHE_PREFIX: &str = "easywolf:";
/// The layout of what a cache holds; a new layout gets a new name.
const CACHE_LAYOUT: &str = "v1";
/// A cache key is never fetched, only looked up, so it needs no real host.
const CACHE_ORIGIN: &str = "https://easywolf.invalid";

/// `url` as a cache name's slug: lower-case letters, digits and `-`, so that
/// [`cache_name`] can append what tells one version of the archive from
/// another after a `.`.
pub fn cache_slug(url: &str) -> String {
    let mut slug = String::new();
    for c in url.chars() {
        let c = if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '-'
        };
        if c != '-' || !slug.ends_with('-') {
            slug.push(c);
        }
    }
    slug.trim_matches('-').to_owned()
}

/// The name of the cache for the archive at `url` of `total_size` bytes. The
/// size is part of it: an archive of another length is another game build,
/// and starts a cache of its own ([`is_stale_cache`] finds the old one).
pub fn cache_name(url: &str, total_size: u64) -> String {
    format!(
        "{CACHE_PREFIX}{}.{total_size}:{CACHE_LAYOUT}",
        cache_slug(url)
    )
}

/// Whether the cache `name` is one of an earlier version of the archive at
/// `url`: [`cache_name`] of another size, whose entries describe other files.
pub fn is_stale_cache(name: &str, url: &str, current: &str) -> bool {
    name != current && name.starts_with(&format!("{CACHE_PREFIX}{}.", cache_slug(url)))
}

/// `path` percent-encoded, keeping the `/` between folders: what follows
/// the host of a cache key. `?` and `#` would otherwise end the path.
fn percent_encode(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The key of the unpacked entry at `path` (a path of the `Data` folder).
pub fn entry_key(path: &str) -> String {
    format!("{CACHE_ORIGIN}/data/{}", percent_encode(path))
}

/// The key of the archive's index for an archive of `total_size` bytes.
pub fn index_key(total_size: u64) -> String {
    format!("{CACHE_ORIGIN}/index/{total_size}")
}

/// The bytes that make an archive's index again without the network: its
/// tail and, when the central directory was longer than the tail, the
/// directory ([`read_index_blob`]).
pub fn index_blob(tail: &[u8], directory: &[u8]) -> Vec<u8> {
    let tail_len = u64::try_from(tail.len()).unwrap_or(u64::MAX);
    let mut blob = Vec::with_capacity(8 + tail.len() + directory.len());
    blob.extend_from_slice(&tail_len.to_le_bytes());
    blob.extend_from_slice(tail);
    blob.extend_from_slice(directory);
    blob
}

/// The entries of an archive of `total` bytes and where its central directory
/// starts, from `blob` ([`index_blob`]).
///
/// # Errors
///
/// `blob` is not one, or what it holds is not the index of an archive of
/// `total` bytes.
pub fn read_index_blob(blob: &[u8], total: u64) -> Result<(Vec<ZipEntry>, u64), SideloadError> {
    let damaged = || SideloadError::new("the cached ZIP index is damaged");
    let (len, rest) = blob.split_first_chunk::<8>().ok_or_else(damaged)?;
    let tail_len = usize::try_from(u64::from_le_bytes(*len)).map_err(|_| damaged())?;
    let (tail, directory) = rest.split_at_checked(tail_len).ok_or_else(damaged)?;
    match plan_directory(tail, total)? {
        DirectoryPlan::Listed(entries, start) => Ok((entries, start)),
        DirectoryPlan::Fetch { start, count, .. } => {
            Ok((parse_zip_directory(directory, count)?, start))
        }
    }
}

/// Whether `bytes`, found in the cache for `entry`, are all of it.
fn is_whole(entry: &ZipEntry, bytes: &[u8]) -> bool {
    u64::try_from(bytes.len()).is_ok_and(|len| len == entry.size())
}

/// The browser's persistent storage (the Cache API) for one archive: what was
/// fetched and unpacked in an earlier visit is served from it, the archive's
/// index included, so that a game played before starts without the network.
/// Every failure (a full disk, a private window, a browser without it) leaves
/// the game on the network, with nothing said to the player.
#[derive(Debug, Clone)]
pub struct PersistentCache {
    cache: Cache,
}

impl PersistentCache {
    /// Opens the cache of the archive at `url` of `total_size` bytes, and
    /// deletes those of its other sizes. `None` when the browser has no
    /// Cache API, or refuses it (a private window, blocked site data).
    pub async fn open(url: &str, total_size: u64) -> Option<Self> {
        let window = web_sys::window()?;
        let caches: CacheStorage = Reflect::get(&window, &"caches".into())
            .ok()
            .filter(|caches| !caches.is_undefined() && !caches.is_null())?
            .dyn_into()
            .ok()?;
        let name = cache_name(url, total_size);
        if let Ok(names) = JsFuture::from(caches.keys()).await {
            for old in Array::from(&names)
                .iter()
                .filter_map(|old| old.as_string())
                .filter(|old| is_stale_cache(old, url, &name))
            {
                let _ = JsFuture::from(caches.delete(&old)).await;
            }
        }
        let cache: Cache = JsFuture::from(caches.open(&name))
            .await
            .ok()?
            .dyn_into()
            .ok()?;
        Some(Self { cache })
    }

    /// The bytes stored under `key`.
    async fn read(&self, key: &str) -> Option<Vec<u8>> {
        let hit = JsFuture::from(self.cache.match_with_str(key)).await.ok()?;
        let response: Response = hit.dyn_into().ok()?;
        let buffer = JsFuture::from(response.array_buffer().ok()?).await.ok()?;
        Some(Uint8Array::new(&buffer).to_vec())
    }

    /// Stores `bytes` under `key`; a store that fails is of no interest.
    async fn write(&self, key: &str, bytes: &[u8]) {
        let mut body = bytes.to_vec();
        if let Ok(response) = Response::new_with_opt_u8_array(Some(&mut body)) {
            let _ = JsFuture::from(self.cache.put_with_str(key, &response)).await;
        }
    }

    /// The unpacked entry at `path`, if an earlier visit stored it.
    pub async fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.read(&entry_key(path)).await
    }

    /// Stores the unpacked entry at `path`.
    pub async fn put(&self, path: &str, bytes: &[u8]) {
        self.write(&entry_key(path), bytes).await;
    }

    /// [`Self::get`] for each of `paths` at once.
    async fn get_many(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        let lookups = Array::new();
        for path in paths {
            let (cache, path) = (self.clone(), path.clone());
            lookups.push(&future_to_promise(async move {
                Ok(cache.get(&path).await.map_or(JsValue::UNDEFINED, |bytes| {
                    Uint8Array::from(bytes.as_slice()).into()
                }))
            }));
        }
        match JsFuture::from(Promise::all(&lookups)).await {
            Ok(found) => Array::from(&found)
                .iter()
                .map(|bytes| (!bytes.is_undefined()).then(|| Uint8Array::new(&bytes).to_vec()))
                .collect(),
            Err(_) => paths.iter().map(|_| None).collect(),
        }
    }

    /// The index stored for an archive of `total_size` bytes
    /// ([`index_blob`]).
    pub async fn get_index(&self, total_size: u64) -> Option<Vec<u8>> {
        self.read(&index_key(total_size)).await
    }

    /// Stores the index of an archive of `total_size` bytes.
    pub async fn put_index(&self, total_size: u64, bytes: &[u8]) {
        self.write(&index_key(total_size), bytes).await;
    }
}

/// The index of the ZIP archive at `url`, which is `total_archive_size` bytes
/// long: one range request for its last 64 KiB, and a second when the central
/// directory is longer than that. With `cache`, an index stored by an earlier
/// visit is used instead of the requests, and a fetched one is stored.
///
/// # Errors
///
/// A request fails, or the bytes are not a ZIP archive.
pub async fn fetch_archive_index(
    url: &str,
    total_archive_size: u64,
    cache: Option<&PersistentCache>,
) -> Result<StreamingIndex, JsValue> {
    let (entries, directory_start) = fetch_archive_entries(url, total_archive_size, cache).await?;
    Ok(StreamingIndex::new(entries, total_archive_size).with_directory_start(directory_start))
}

/// [`fetch_archive_index`] before the index is made: every entry of the archive (those outside
/// the `Data` folder too, such as the root's `easywolf.toml`) and where its central directory
/// starts.
///
/// # Errors
///
/// As [`fetch_archive_index`].
pub async fn fetch_archive_entries(
    url: &str,
    total_archive_size: u64,
    cache: Option<&PersistentCache>,
) -> Result<(Vec<ZipEntry>, u64), JsValue> {
    if let Some(cache) = cache
        && let Some(blob) = cache.get_index(total_archive_size).await
        && let Ok(listed) = read_index_blob(&blob, total_archive_size)
    {
        return Ok(listed);
    }
    let (start, end) = tail_range(total_archive_size)
        .ok_or_else(|| JsValue::from_str("the ZIP archive is empty"))?;
    let tail = fetch_range(url, start, end).await?;
    let (entries, directory_start, directory) = match plan_directory(&tail, total_archive_size)
        .map_err(|e| js_error(&e))?
    {
        DirectoryPlan::Listed(entries, directory_start) => (entries, directory_start, Vec::new()),
        DirectoryPlan::Fetch { start, end, count } => {
            let directory = fetch_range(url, start, end).await?;
            let entries = parse_zip_directory(&directory, count).map_err(|e| js_error(&e))?;
            (entries, start, directory)
        }
    };
    if let Some(cache) = cache {
        let (cache, blob) = (cache.clone(), index_blob(&tail, &directory));
        spawn_local(async move { cache.put_index(total_archive_size, &blob).await });
    }
    Ok((entries, directory_start))
}

/// Two ranges of the archive this close or closer (bytes between the end of
/// one and the start of the next) are fetched as one request: a few KB read
/// for nothing cost less than a round trip.
pub const COALESCE_GAP: u64 = 32 * 1024;
/// A merged request never grows past this, unless a single range is longer:
/// a long run of small neighbours is fetched in several requests, in
/// parallel, rather than as one the game waits for.
pub const MAX_MERGED_LEN: u64 = 4 * 1024 * 1024;

/// One of the ranges asked for, inside a [`MergedRange`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Its place among the ranges asked for.
    pub index: usize,
    /// First byte of the range, included.
    pub start: u64,
    /// Included.
    pub end: u64,
}

/// Bytes `start` to `end` (included) of the archive, which hold every range
/// of `parts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedRange {
    /// First byte of the merged range, included.
    pub start: u64,
    /// Last byte of the merged range, included.
    pub end: u64,
    /// By start.
    pub parts: Vec<Part>,
}

/// Merges `ranges` (first and last byte, both included) that lie
/// [`COALESCE_GAP`] bytes or less apart, or overlap, into as few requests as
/// the archive order allows, none longer than [`MAX_MERGED_LEN`] unless one
/// range is. The result is in archive order; the input's order is kept in each
/// [`Part::index`].
pub fn coalesce_ranges(ranges: &[(u64, u64)]) -> Vec<MergedRange> {
    let mut order: Vec<usize> = (0..ranges.len()).collect();
    order.sort_by_key(|&index| ranges[index]);
    let mut merged: Vec<MergedRange> = Vec::new();
    for index in order {
        let (start, end) = ranges[index];
        let part = Part { index, start, end };
        if let Some(last) = merged.last_mut() {
            let gap = start.saturating_sub(last.end.saturating_add(1));
            let grown = end.max(last.end).saturating_sub(last.start);
            if gap <= COALESCE_GAP && grown < MAX_MERGED_LEN {
                last.end = last.end.max(end);
                last.parts.push(part);
                continue;
            }
        }
        merged.push(MergedRange {
            start,
            end,
            parts: vec![part],
        });
    }
    merged
}

impl MergedRange {
    /// The bytes of each part, out of `fetched`, the bytes of the merged
    /// range: `(index, bytes)` for each part. A server clamps a range that
    /// reaches past the end of the archive, so a part may come back cut
    /// short; one that lies wholly past what came back has no bytes (`None`).
    pub fn parts_of(&self, fetched: Vec<u8>) -> Vec<(usize, Option<Vec<u8>>)> {
        if let [only] = self.parts.as_slice() {
            return vec![(only.index, Some(fetched))];
        }
        self.parts
            .iter()
            .map(|part| {
                let from = usize::try_from(part.start - self.start).ok();
                let len = usize::try_from(part.end - part.start + 1).ok();
                let bytes = from.zip(len).and_then(|(from, len)| {
                    let to = from.saturating_add(len).min(fetched.len());
                    fetched.get(from..to).filter(|bytes| !bytes.is_empty())
                });
                (part.index, bytes.map(<[u8]>::to_vec))
            })
            .collect()
    }
}

/// Fetches `ranges` at `priority`: each result is its bytes, or why it
/// failed (one failure does not stop the others). Ranges close together in
/// the archive are fetched with one request ([`coalesce_ranges`]) and cut
/// apart; the requests run in parallel.
async fn fetch_ranges(
    url: &str,
    ranges: &[(u64, u64)],
    priority: FetchPriority,
) -> Vec<Result<Vec<u8>, JsValue>> {
    let merged = coalesce_ranges(ranges);
    let fetches = Array::new();
    for range in &merged {
        let (url, start, end) = (url.to_owned(), range.start, range.end);
        fetches.push(&future_to_promise(async move {
            // Settles with [bytes] or [error] so `Promise.all` waits for all.
            let outcome = match fetch_range_with_priority(&url, start, end, priority).await {
                Ok(bytes) => Array::of1(&Uint8Array::from(bytes.as_slice())),
                Err(error) => Array::of2(&error, &JsValue::NULL),
            };
            Ok(outcome.into())
        }));
    }
    let settled = match JsFuture::from(Promise::all(&fetches)).await {
        Ok(settled) => Array::from(&settled),
        Err(error) => return ranges.iter().map(|_| Err(error.clone())).collect(),
    };
    let mut results: Vec<Result<Vec<u8>, JsValue>> = ranges
        .iter()
        .map(|_| Err(JsValue::from_str("the range was not fetched")))
        .collect();
    for (range, outcome) in merged.iter().zip(settled.iter()) {
        let outcome = Array::from(&outcome);
        if outcome.length() != 1 {
            let error = outcome.get(0);
            for part in &range.parts {
                results[part.index] = Err(error.clone());
            }
            continue;
        }
        let fetched = Uint8Array::new(&outcome.get(0)).to_vec();
        for (index, bytes) in range.parts_of(fetched) {
            results[index] = bytes.ok_or_else(|| {
                JsValue::from_str(&format!(
                    "{}: the range came back short",
                    range_header(range.start, range.end)
                ))
            });
        }
    }
    results
}

/// Stores in `vfs` those of `paths` that the persistent cache holds whole,
/// each with its outcome in `outcomes`; the others are returned, to be
/// fetched.
async fn take_cached(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    paths: &[String],
    outcomes: &mut Vec<(String, Result<(), JsValue>)>,
) -> Vec<String> {
    let Some(cache) = &remote.cache else {
        return paths.to_vec();
    };
    let mut wanted = Vec::new();
    for (path, found) in paths.iter().zip(cache.get_many(paths).await) {
        let whole =
            found.filter(|bytes| index.get(path).is_some_and(|entry| is_whole(entry, bytes)));
        match whole {
            Some(bytes) => {
                vfs.insert(path, bytes);
                outcomes.push((path.clone(), Ok(())));
            }
            None => wanted.push(path.clone()),
        }
    }
    wanted
}

/// Gets the entries at `paths`: those the persistent cache holds from it, the
/// others fetched in parallel at `priority`, unpacked, stored in `vfs` and
/// written to the cache in the background. An entry whose bytes the range cut
/// short (a local header with a long extra field) is fetched again whole
/// ([`StreamingIndex::full_range_for`]). Each path ends stored, or failed
/// with a claim on it given up ([`StreamingVfs::release`]). A path the
/// archive lacks fails.
async fn fetch_entries(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    paths: &[String],
    priority: FetchPriority,
) -> Vec<(String, Result<(), JsValue>)> {
    let mut outcomes = Vec::with_capacity(paths.len());
    let wanted = take_cached(remote, index, vfs, paths, &mut outcomes).await;
    let ranges: Vec<(u64, u64)> = wanted
        .iter()
        .map(|path| index.range_for(path).unwrap_or((0, 0)))
        .collect();
    let fetched = fetch_ranges(&remote.url, &ranges, priority).await;
    for (path, fetched) in wanted.iter().zip(fetched) {
        let outcome = store_entry(remote, index, vfs, path, fetched, priority).await;
        if outcome.is_err() {
            vfs.release(path);
        }
        outcomes.push((path.clone(), outcome));
    }
    outcomes
}

/// Unpacks `fetched`, the range of the entry at `path`, into `vfs`.
async fn store_entry(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    path: &str,
    fetched: Result<Vec<u8>, JsValue>,
    priority: FetchPriority,
) -> Result<(), JsValue> {
    let entry = index
        .get(path)
        .ok_or_else(|| JsValue::from_str(&format!("{path}: not in the archive")))?;
    let mut slice = fetched?;
    let bytes = match read_zip_entry_slice(&slice, entry) {
        Ok(bytes) => bytes,
        Err(short) => {
            let (start, end) = index
                .full_range_for(path)
                .filter(|&range| Some(range) != index.range_for(path))
                .ok_or_else(|| js_error(&short))?;
            slice = fetch_range_with_priority(&remote.url, start, end, priority).await?;
            read_zip_entry_slice(&slice, entry).map_err(|e| js_error(&e))?
        }
    };
    let to_cache = remote.cache.clone().map(|cache| (cache, bytes.clone()));
    vfs.insert(path, bytes);
    if let Some((cache, bytes)) = to_cache {
        let path = path.to_owned();
        spawn_local(async move { cache.put(&path, &bytes).await });
    }
    Ok(())
}

/// Fetches the entries at `paths`, unpacks them and stores them in `vfs`;
/// those already fetched are skipped. Returns how many were stored.
///
/// # Errors
///
/// A request fails or an entry does not unpack; the entries fetched meanwhile
/// are kept.
pub async fn hydrate(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    paths: &[String],
) -> Result<usize, JsValue> {
    let wanted = vfs.missing_from(paths.iter().map(String::as_str));
    let outcomes = fetch_entries(remote, index, vfs, &wanted, FetchPriority::Auto).await;
    let stored = outcomes.len();
    outcomes
        .into_iter()
        .try_for_each(|(_, outcome)| outcome)
        .map(|()| stored)
}

/// Fetches what the game needs to start on its title screen without
/// stand-ins: the core `.dat` files ([`tier1_core_paths`]), the map a new
/// game starts on (which the system database names), then the images it is
/// drawn with ([`boot_visual_paths`]): the tileset, the event sheets and
/// pictures of that map, the hero's sheet, the window images and the shadow
/// sprites. Returns how many files were stored.
///
/// A game whose system database gives no starting position gets no map here.
///
/// # Errors
///
/// As [`hydrate`].
pub async fn hydrate_tier1_boot(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    registry: &ContainerRegistry,
) -> Result<usize, JsValue> {
    let mut stored = hydrate(remote, index, vfs, &tier1_core_paths(index, registry)).await?;
    if let Some(map) = start_map_path(vfs, index) {
        stored += hydrate(remote, index, vfs, &[map]).await?;
    }
    stored += hydrate(remote, index, vfs, &boot_visual_paths(vfs, index)).await?;
    Ok(stored)
}

/// Fetches map `map_id` and what it is drawn with ([`map_visual_paths`]), at
/// the priority of what the player waits for, so that a transfer held for it
/// ([`wolf_host::EngineHost::pending_transfer`]) can go on.
///
/// # Errors
///
/// The archive holds no such map or it does not parse, or as [`hydrate`].
pub async fn hydrate_transfer_target(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    map_id: u32,
) -> Result<(), JsValue> {
    let missing = |what: &str| JsValue::from_str(&format!("map {map_id}: {what}"));
    let path = target_map_path(vfs, index, map_id).ok_or_else(|| missing("not in the archive"))?;
    hydrate(remote, index, vfs, std::slice::from_ref(&path)).await?;
    let map = vfs
        .read(&path)
        .and_then(|bytes| WolfMap::from_bytes(&bytes).ok())
        .ok_or_else(|| missing("does not parse"))?;
    hydrate(
        remote,
        index,
        vfs,
        &map_visual_paths(vfs, index, &map, Some(map_id)),
    )
    .await?;
    Ok(())
}

/// The files to fetch for `deps` (a map's): those the archive holds
/// ([`StreamingIndex::resolve_dependencies`]) that are neither fetched nor
/// being fetched. The files are claimed ([`StreamingVfs::claim_missing`]), so
/// a second call for the same scene returns none of them.
pub fn prefetch_queue(
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    deps: &SceneDependencies,
) -> Vec<String> {
    let wanted = index.resolve_dependencies(&vfs.planning(), deps);
    vfs.claim_missing(wanted.iter().map(String::as_str))
}

/// The files the engine asked for since the last call that must be fetched
/// now: those the archive holds and nothing fetches yet
/// ([`StreamingVfs::take_demanded`]). They are claimed
/// ([`StreamingVfs::claim_missing`]), so that the engine asking again every
/// frame while they download does not fetch them again.
pub fn demanded_queue(vfs: &StreamingVfs) -> Vec<String> {
    let demanded = vfs.take_demanded();
    vfs.claim_missing(demanded.iter().map(String::as_str))
}

/// What the maps `deps` transfers to refer to (their character sheets,
/// pictures and sounds), for those of them that are fetched and parse. Their
/// own transfers are not followed: one map ahead is adjacent.
pub fn adjacent_map_dependencies(
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    deps: &SceneDependencies,
) -> SceneDependencies {
    let transfers = SceneDependencies {
        transfer_map_ids: deps.transfer_map_ids.clone(),
        ..SceneDependencies::default()
    };
    let mut adjacent = SceneDependencies::default();
    let planning = vfs.planning();
    for path in index.resolve_dependencies(&planning, &transfers) {
        let Some(map) = planning
            .read(&path)
            .and_then(|bytes| WolfMap::from_bytes(&bytes).ok())
        else {
            continue;
        };
        let theirs = extract_scene_dependencies(&map);
        adjacent.character_sheets.extend(theirs.character_sheets);
        adjacent.pictures.extend(theirs.pictures);
        adjacent.audio_files.extend(theirs.audio_files);
    }
    adjacent
}

/// Fetches in the background what the scene `deps` (a map's) refers to and is
/// not here yet: the maps it transfers to and its own character sheets,
/// pictures and sounds, then, once those maps are in, the files they refer to.
/// Every fetch is at low priority, and a file that fails is reported to the
/// console and left to be asked for again. Returns how many files were
/// stored.
pub async fn prefetch_scene_dependencies(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    deps: &SceneDependencies,
) -> usize {
    let mut stored =
        fetch_in_background(remote, index, vfs, prefetch_queue(index, vfs, deps)).await;
    let adjacent = adjacent_map_dependencies(index, vfs, deps);
    stored += fetch_in_background(remote, index, vfs, prefetch_queue(index, vfs, &adjacent)).await;
    stored
}

async fn fetch_in_background(
    remote: &Remote,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    queue: Vec<String>,
) -> usize {
    let outcomes = fetch_entries(remote, index, vfs, &queue, FetchPriority::Low).await;
    let mut stored = 0;
    for (path, outcome) in outcomes {
        match outcome {
            Ok(()) => stored += 1,
            Err(error) => crate::audio::warn(&format!(
                "prefetch of {path} failed: {}",
                describe_error(&error)
            )),
        }
    }
    stored
}

/// How the fetch of a held transfer's map is going.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransferFetch {
    #[default]
    /// The fetch is still running.
    Fetching,
    /// The map arrived and can be used.
    Ready,
    /// The fetch failed.
    Failed,
}

/// What a runner does about the transfer its host is holding.
#[derive(Debug)]
pub enum GuardAction {
    /// Nothing to do.
    Idle,
    /// Fetch `map_id` and report in `status`.
    Fetch {
        /// The map to fetch.
        map_id: u32,
        /// Where the fetch reports how it is going.
        status: Rc<Cell<TransferFetch>>,
    },
    /// The map is here: let the host carry the transfer out.
    Resume,
    /// The fetch failed: let the host drop the transfer.
    GiveUp,
}

/// Follows the transfer a host holds for a map still downloading: one fetch
/// per held transfer, then its resumption. A fetch that fails is not the end
/// of the transfer: as for any file ([`FetchBackoff`]), the guard waits
/// [`RETRY_AFTER_FRAMES`] frames and fetches again, [`MAX_RETRIES`] times at
/// most, before it gives the transfer up, so that a hiccup of the network
/// does not cost the player the transfer.
#[derive(Debug, Default)]
pub struct TransferGuard {
    map_id: Option<u32>,
    status: Rc<Cell<TransferFetch>>,
    backoff: FetchBackoff,
    /// A fetch failed and the wait before the next one runs.
    waiting: bool,
    /// The wait is over: the next step fetches again.
    due: bool,
}

impl TransferGuard {
    /// What the backoff counts the held transfer's failures under.
    const KEY: &'static str = "transfer";

    /// Counts a frame of the wait before a new fetch. Call once a frame,
    /// however many times [`Self::next`] is called in it.
    pub fn tick(&mut self) {
        if !self.backoff.tick().is_empty() {
            self.due = true;
        }
    }

    /// The next step, for `pending` the map the host waits for (if any).
    pub fn next(&mut self, pending: Option<u32>) -> GuardAction {
        let Some(map_id) = pending else {
            *self = Self::default();
            return GuardAction::Idle;
        };
        if self.map_id != Some(map_id) {
            *self = Self {
                map_id: Some(map_id),
                ..Self::default()
            };
            return self.fetch(map_id);
        }
        match self.status.get() {
            TransferFetch::Fetching => GuardAction::Idle,
            TransferFetch::Ready => GuardAction::Resume,
            TransferFetch::Failed if self.due => {
                self.waiting = false;
                self.due = false;
                self.status = Rc::default();
                self.fetch(map_id)
            }
            TransferFetch::Failed if self.waiting => GuardAction::Idle,
            TransferFetch::Failed => match self.backoff.failed(Self::KEY) {
                Verdict::RetryIn(_) => {
                    self.waiting = true;
                    GuardAction::Idle
                }
                Verdict::GiveUp => GuardAction::GiveUp,
            },
        }
    }

    fn fetch(&mut self, map_id: u32) -> GuardAction {
        self.status = Rc::default();
        GuardAction::Fetch {
            map_id,
            status: self.status.clone(),
        }
    }
}

/// Tells a host when to prefetch: once on the map it boots on and once on
/// each map it is transferred to.
#[derive(Debug, Default)]
pub struct PrefetchTrigger {
    last: Option<u32>,
}

impl PrefetchTrigger {
    /// Whether the game is on a map [`Self::entered`] has not seen it on
    /// last, for `map_id` the map on screen.
    pub fn entered(&mut self, map_id: u32) -> bool {
        self.last.replace(map_id) != Some(map_id)
    }
}

/// How many frames a file that failed to fetch waits before it is asked for
/// again (three seconds at 60 frames a second).
pub const RETRY_AFTER_FRAMES: u32 = 180;
/// How many times a file that keeps failing is asked for again.
pub const MAX_RETRIES: u8 = 3;

/// What to do about a fetch that failed ([`FetchBackoff::failed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Ask again in this many frames.
    RetryIn(u32),
    /// It failed too often: leave it for the session.
    GiveUp,
}

#[derive(Debug, Default)]
struct Failures {
    /// How many times it was asked for again.
    retries: u8,
    /// Frames until it may be asked for again; `None` when it is not waiting.
    waiting: Option<u32>,
}

/// The files whose fetch failed, with the frames each waits before the next
/// try ([`RETRY_AFTER_FRAMES`]) and how many tries it had
/// ([`MAX_RETRIES`]): a glitch of the network costs a few seconds, a file the
/// server cannot give does not make the player download it every frame.
#[derive(Debug, Default)]
pub struct FetchBackoff {
    files: HashMap<String, Failures>,
}

impl FetchBackoff {
    /// Notes that the fetch of `path` failed: when to try again, or that it
    /// is not worth it.
    pub fn failed(&mut self, path: &str) -> Verdict {
        let failures = self.files.entry(path.to_owned()).or_default();
        if failures.retries >= MAX_RETRIES {
            failures.waiting = None;
            return Verdict::GiveUp;
        }
        failures.waiting = Some(RETRY_AFTER_FRAMES);
        Verdict::RetryIn(RETRY_AFTER_FRAMES)
    }

    /// Notes that `path` was fetched: its failures are forgotten.
    pub fn succeeded(&mut self, path: &str) {
        self.files.remove(path);
    }

    /// Counts a frame down for every waiting file, and returns those whose
    /// wait is over, sorted by path: they may be asked for again.
    pub fn tick(&mut self) -> Vec<String> {
        let mut due = Vec::new();
        for (path, failures) in &mut self.files {
            let Some(frames) = failures.waiting else {
                continue;
            };
            if frames <= 1 {
                failures.waiting = None;
                failures.retries += 1;
                due.push(path.clone());
            } else {
                failures.waiting = Some(frames - 1);
            }
        }
        due.sort();
        due
    }
}

/// How many fetches the game waits for are running (what the engine asked
/// for, the map of a held transfer, the scene about to be entered): the
/// background saturator leaves the network to them.
#[derive(Debug, Clone, Default)]
pub struct UrgentFetches(Rc<Cell<u32>>);

/// One urgent fetch under way; it ends when this is dropped.
#[derive(Debug)]
pub struct UrgentFetch(Rc<Cell<u32>>);

impl UrgentFetches {
    /// Marks one more urgent fetch as running; it ends when the returned guard drops.
    pub fn begin(&self) -> UrgentFetch {
        self.0.set(self.0.get().saturating_add(1));
        UrgentFetch(self.0.clone())
    }

    /// Returns how many urgent fetches are running.
    pub fn count(&self) -> u32 {
        self.0.get()
    }
}

impl Drop for UrgentFetch {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// A game streamed from `url`, shared by the page's runner and its
/// background fetches.
#[derive(Debug, Clone)]
pub struct StreamingSource {
    /// The archive's origin and cache.
    pub remote: Remote,
    /// The archive's entry index.
    pub index: Rc<StreamingIndex>,
    /// The virtual file system reading through the index.
    pub vfs: Arc<StreamingVfs>,
    /// The files that failed to be fetched when the engine asked for them.
    pub backoff: Rc<RefCell<FetchBackoff>>,
    /// The fetches the player waits for, which the saturator yields to.
    pub urgent: UrgentFetches,
}

impl StreamingSource {
    /// Starts fetching what `deps` refers to without waiting for it
    /// ([`prefetch_scene_dependencies`]).
    pub fn prefetch(&self, deps: SceneDependencies) {
        let source = self.clone();
        let urgent = self.urgent.begin();
        spawn_local(async move {
            let stored =
                prefetch_scene_dependencies(&source.remote, &source.index, &source.vfs, &deps)
                    .await;
            log::debug!("prefetched {stored} files");
            drop(urgent);
        });
    }

    /// Notes how the fetch of each of `outcomes` went. A file that failed is
    /// reported and kept claimed ([`StreamingVfs::claim_missing`]), so that
    /// asking for it again does not fetch it again at once; [`FetchBackoff`]
    /// gives the claim up in a few seconds ([`Self::release_due`]), a few
    /// times at most.
    fn settle(&self, outcomes: Vec<(String, Result<(), JsValue>)>) {
        for (path, outcome) in outcomes {
            let Err(error) = outcome else {
                self.backoff.borrow_mut().succeeded(&path);
                continue;
            };
            self.vfs.claim_missing([path.as_str()]);
            let verdict = self.backoff.borrow_mut().failed(&path);
            let error = describe_error(&error);
            crate::audio::warn(&match verdict {
                Verdict::RetryIn(frames) => format!(
                    "{path} could not be fetched ({error}); trying again in {frames} frames"
                ),
                Verdict::GiveUp => format!("{path} could not be fetched ({error}); giving up"),
            });
        }
    }

    /// Counts a frame for the files that failed and lets those whose wait is
    /// over be asked for again.
    pub fn release_due(&self) {
        for path in self.backoff.borrow_mut().tick() {
            self.vfs.release(&path);
        }
    }

    /// Starts fetching, without waiting, the files the engine asked for that
    /// were not here ([`demanded_queue`]): what the scan of a scene did not
    /// foresee. Call once a frame. A file that fails is handled by
    /// `Self::settle`.
    pub fn fetch_demanded(&self) {
        self.release_due();
        let queue = demanded_queue(&self.vfs);
        if queue.is_empty() {
            return;
        }
        let source = self.clone();
        let urgent = self.urgent.begin();
        spawn_local(async move {
            let outcomes = fetch_entries(
                &source.remote,
                &source.index,
                &source.vfs,
                &queue,
                FetchPriority::Auto,
            )
            .await;
            source.settle(outcomes);
            drop(urgent);
        });
    }
}

impl StreamingSource {
    /// Fetches map `map_id` and its images without waiting for them
    /// ([`hydrate_transfer_target`]); `status` tells how it went.
    pub fn hydrate_transfer(&self, map_id: u32, status: Rc<Cell<TransferFetch>>) {
        let source = self.clone();
        let urgent = self.urgent.begin();
        spawn_local(async move {
            let fetched =
                hydrate_transfer_target(&source.remote, &source.index, &source.vfs, map_id).await;
            if let Err(error) = &fetched {
                crate::audio::warn(&format!(
                    "map {map_id} could not be fetched: {}",
                    describe_error(error)
                ));
            }
            status.set(if fetched.is_ok() {
                TransferFetch::Ready
            } else {
                TransferFetch::Failed
            });
            drop(urgent);
        });
    }
}

/// The compressed bytes a saturator batch starts at.
pub const BUDGET_START: u64 = 512 * 1024;
/// The fewest compressed bytes a batch takes: below it requests are all
/// round trip.
pub const BUDGET_FLOOR: u64 = 256 * 1024;
/// The most compressed bytes a batch takes, so that it is over soon and never
/// holds up the player's own fetches long.
pub const BUDGET_CEILING: u64 = 4 * 1024 * 1024;
/// What a fast batch adds to the budget.
pub const BUDGET_STEP: u64 = 512 * 1024;
/// A batch that took less than this (milliseconds) shows a link with room.
pub const FAST_BATCH_MS: f64 = 200.0;
/// A batch that took more than this (milliseconds) shows a slow or congested
/// link.
pub const SLOW_BATCH_MS: f64 = 750.0;
/// The saturator starts nothing in an idle period with less than this left
/// (milliseconds): a fetch's bookkeeping would run past it.
pub const IDLE_MIN_MS: f64 = 5.0;
/// The longest the browser may put the saturator off (`requestIdleCallback`'s
/// `timeout`, milliseconds), so a busy page still saturates.
pub const IDLE_TIMEOUT_MS: u32 = 2000;
/// How long the saturator waits before it looks again when a fetch is under
/// way or the player's fetches have the network (milliseconds).
const BUSY_RECHECK_MS: i32 = 250;
/// How long it waits when it is paused or stalled.
const PAUSED_RECHECK_MS: i32 = 2000;
/// How long it waits after a batch before the next one when nobody else needs
/// the network: about a frame.
const PIPELINE_DELAY_MS: i32 = 16;
/// Without a batch for this long (milliseconds) the saturator is starved: a
/// page that draws every frame leaves idle periods shorter than
/// [`IDLE_MIN_MS`], which `didTimeout` never rescues in time.
pub const STARVATION_MS: f64 = 300.0;

/// Whether the saturator is starved at `now_ms`, its last batch having been
/// over at `last_batch_ms` (wall-clock milliseconds).
pub fn is_starved(now_ms: f64, last_batch_ms: f64) -> bool {
    now_ms - last_batch_ms > STARVATION_MS
}

/// The idle time the saturator counts on ([`usable_idle_ms`]), but at least
/// [`IDLE_MIN_MS`] when it is `starved` ([`is_starved`]) or in `turbo` mode,
/// which does not wait for idle periods.
pub fn idle_for_step(time_remaining_ms: f64, did_timeout: bool, starved: bool, turbo: bool) -> f64 {
    let usable = usable_idle_ms(time_remaining_ms, did_timeout);
    if starved || turbo {
        usable.max(IDLE_MIN_MS)
    } else {
        usable
    }
}

/// How long the saturator waits after a batch, with `urgent` fetches of the
/// player under way: it yields the network to them, else it carries on at
/// once (`PIPELINE_DELAY_MS`, or none in `turbo` mode).
pub fn continuation_delay_ms(urgent: u32, turbo: bool) -> i32 {
    if urgent > 0 {
        BUSY_RECHECK_MS
    } else if turbo {
        0
    } else {
        PIPELINE_DELAY_MS
    }
}

/// The idle time the saturator counts on: what the browser reports, but at
/// least [`IDLE_MIN_MS`] once the browser ran the callback because its
/// timeout ran out (`IdleDeadline.didTimeout`). A page busy drawing every frame
/// has no idle time to report, and without this the saturator would never
/// start a batch; one small batch every [`IDLE_TIMEOUT_MS`] is what it is
/// owed.
pub fn usable_idle_ms(time_remaining_ms: f64, did_timeout: bool) -> f64 {
    if did_timeout {
        time_remaining_ms.max(IDLE_MIN_MS)
    } else {
        time_remaining_ms
    }
}

/// How many compressed bytes the saturator's next batch takes. It grows by
/// [`BUDGET_STEP`] after a batch that was over within [`FAST_BATCH_MS`], halves
/// after one that took more than [`SLOW_BATCH_MS`] (or failed), and stays
/// between [`BUDGET_FLOOR`] and [`BUDGET_CEILING`]: additive increase,
/// multiplicative decrease, driven by how long the last batch took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteBudget(u64);

impl ByteBudget {
    /// Creates a budget at its starting value.
    pub fn new() -> Self {
        Self(BUDGET_START)
    }

    /// The budget of a turbo download ([`ArchiveSaturator::set_turbo`]): the
    /// ceiling, whatever the batches took.
    pub fn turbo() -> Self {
        Self(BUDGET_CEILING)
    }

    /// The bytes the next batch takes.
    pub fn bytes(self) -> u64 {
        self.0
    }

    /// The budget after a batch that took `elapsed_ms`.
    pub fn after_batch(self, elapsed_ms: f64) -> Self {
        Self(if elapsed_ms < FAST_BATCH_MS {
            (self.0 + BUDGET_STEP).min(BUDGET_CEILING)
        } else if elapsed_ms > SLOW_BATCH_MS {
            (self.0 / 2).max(BUDGET_FLOOR)
        } else {
            self.0
        })
    }
}

impl Default for ByteBudget {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the network may be spent on files the player has not asked for:
/// not when the browser is offline, the player asked it to save data, or the
/// connection is a slow one (`navigator.connection.effectiveType` of `2g` or
/// `3g`). A browser that does not say is taken to be on a good connection.
pub fn connection_allows_saturation(
    online: bool,
    save_data: bool,
    effective_type: Option<&str>,
) -> bool {
    online && !save_data && !matches!(effective_type, Some("slow-2g" | "2g" | "3g"))
}

/// What the saturator does when the browser offers it an idle period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaturatorStep {
    /// Every file is here.
    Done,
    /// The connection is not one to spend on files nobody waits for.
    Pause,
    /// Not now: a fetch of its own or of the player's is under way, or the
    /// idle period is too short.
    Yield,
    /// Fetch a batch ([`ByteBudget`] bytes of files).
    Fetch,
}

/// The saturator's decision, for a game of which `cached` of `total` files
/// are here, `in_flight` its own batch under way, `urgent` fetches the player
/// waits for, and an idle period with `time_remaining_ms` left.
pub fn saturator_step(
    cached: usize,
    total: usize,
    connection_ok: bool,
    in_flight: bool,
    urgent: u32,
    time_remaining_ms: f64,
) -> SaturatorStep {
    if cached >= total {
        SaturatorStep::Done
    } else if !connection_ok {
        SaturatorStep::Pause
    } else if in_flight || urgent > 0 || time_remaining_ms < IDLE_MIN_MS {
        SaturatorStep::Yield
    } else {
        SaturatorStep::Fetch
    }
}

type IdleCallback = Closure<dyn FnMut(JsValue)>;

/// The saturator's browser-facing state: its place in the schedule, and
/// what it last did.
struct Saturator {
    source: StreamingSource,
    /// The archive's files in archive order, so that a batch is a run of
    /// neighbours ([`coalesce_ranges`]).
    order: Vec<String>,
    state: Cell<StreamState>,
    in_flight: Cell<bool>,
    /// The bytes of the next batch, adjusted by how long each one took.
    budget: Cell<ByteBudget>,
    stopped: Cell<bool>,
    /// When the last batch was over (`Date.now()`), or the saturator started.
    last_batch_time: Cell<f64>,
    /// A download of the whole game as fast as the link allows: full-size
    /// batches back to back, in no idle period, on any connection but none.
    turbo: Cell<bool>,
    /// The next timer's call carries on a batch pipeline and needs no idle
    /// period to be waited for.
    pipelined: Cell<bool>,
    callback: RefCell<Option<IdleCallback>>,
    /// The `requestIdleCallback` handle, or the `setTimeout` one, waiting.
    idle: RefCell<Option<JsValue>>,
    timer: Cell<Option<i32>>,
}

/// Fetches, in the background, every file of the archive the game has not
/// asked for yet, until all of them are stored: the last tier of fetches
/// ([`FetchPriority::Low`], in batches of a [`ByteBudget`] of bytes that the
/// link's speed sets, only in idle periods of the page and on a connection fit
/// for it). Once it has them all the game needs
/// the network no more. Persisting to the browser's cache is done by the
/// fetches themselves (`fetch_entries`).
pub struct ArchiveSaturator {
    shared: Rc<Saturator>,
}

impl ArchiveSaturator {
    /// Starts saturating the archive of `source`.
    pub fn start(source: StreamingSource) -> Self {
        let order = source
            .index
            .paths_by_offset()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let shared = Rc::new(Saturator {
            source,
            order,
            state: Cell::new(StreamState::Downloading),
            in_flight: Cell::new(false),
            budget: Cell::new(ByteBudget::new()),
            stopped: Cell::new(false),
            last_batch_time: Cell::new(js_sys::Date::now()),
            turbo: Cell::new(false),
            pipelined: Cell::new(false),
            callback: RefCell::new(None),
            idle: RefCell::new(None),
            timer: Cell::new(None),
        });
        let weak = Rc::downgrade(&shared);
        *shared.callback.borrow_mut() = Some(Closure::new(move |deadline: JsValue| {
            if let Some(shared) = weak.upgrade() {
                Saturator::run(&shared, &deadline);
            }
        }));
        Saturator::wait(&shared, 0);
        Self { shared }
    }

    /// What the saturator is doing.
    pub fn state(&self) -> StreamState {
        self.shared.state.get()
    }

    /// How far the archive is stored, for the overlay.
    pub fn progress(&self) -> StreamProgress {
        let (_, _, cached_bytes, total_bytes) = self
            .shared
            .source
            .vfs
            .saturation_metrics(&self.shared.source.index);
        StreamProgress {
            cached_bytes,
            total_bytes,
            state: self.state(),
        }
    }

    /// Turns the download of the whole game as fast as possible on or off
    /// (turbo): batches of [`BUDGET_CEILING`] bytes one after the other, with
    /// no wait for idle periods and no regard for data saver or slow link
    /// hints, the player having asked for it.
    pub fn set_turbo(&self, enabled: bool) {
        self.shared.turbo.set(enabled);
        if enabled && !self.shared.stopped.get() {
            Saturator::wait(&self.shared, 0);
        }
    }

    /// Ends the saturation; a batch under way finishes and is stored.
    pub fn stop(&self) {
        self.shared.stopped.set(true);
        self.shared.cancel_wait();
        self.shared.callback.borrow_mut().take();
    }
}

impl Drop for ArchiveSaturator {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `navigator.connection`'s `saveData` and `effectiveType`.
fn connection_of(window: &web_sys::Window) -> (bool, Option<String>) {
    let navigator = window.navigator();
    let Some(connection) = Reflect::get(&navigator, &"connection".into())
        .ok()
        .filter(|connection| connection.is_object())
    else {
        return (false, None);
    };
    let save_data = Reflect::get(&connection, &"saveData".into())
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let effective_type = Reflect::get(&connection, &"effectiveType".into())
        .ok()
        .and_then(|value| value.as_string());
    (save_data, effective_type)
}

impl Saturator {
    /// An idle period: decides what to do with it and waits for the next.
    /// `deadline` is the browser's `IdleDeadline`; there is none when the
    /// browser lacks `requestIdleCallback` (a timer then stands in for it).
    fn run(this: &Rc<Self>, deadline: &JsValue) {
        this.idle.borrow_mut().take();
        this.timer.set(None);
        if this.stopped.get() {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        let has_idle_callback = method(&window, "requestIdleCallback").is_some();
        let turbo = this.turbo.get();
        let pipelined = this.pipelined.replace(false);
        if deadline.is_undefined() && has_idle_callback && !turbo && !pipelined {
            // A timer's call: the idle period is still to be waited for.
            Self::wait(this, 0);
            return;
        }
        let time_remaining = method(deadline, "timeRemaining")
            .and_then(|f| f.call0(deadline).ok())
            .and_then(|ms| ms.as_f64())
            // Without a deadline a short slice of a frame is assumed free.
            .unwrap_or(IDLE_MIN_MS * 2.0);
        let did_timeout = Reflect::get(deadline, &"didTimeout".into())
            .ok()
            .and_then(|timed_out| timed_out.as_bool())
            .unwrap_or(false);
        let starved = is_starved(js_sys::Date::now(), this.last_batch_time.get());
        let time_remaining = idle_for_step(time_remaining, did_timeout, starved, turbo);
        let online = window.navigator().on_line();
        let connection_ok = if turbo {
            online
        } else {
            let (save_data, effective_type) = connection_of(&window);
            connection_allows_saturation(online, save_data, effective_type.as_deref())
        };
        let vfs = &this.source.vfs;
        let busy = this.in_flight.get() || this.source.urgent.count() > 0;
        let step = saturator_step(
            vfs.cached_count(),
            this.source.index.total_count(),
            connection_ok,
            this.in_flight.get(),
            this.source.urgent.count(),
            time_remaining,
        );
        let wait = match step {
            SaturatorStep::Done => {
                this.state.set(StreamState::Complete);
                log::debug!("the archive is stored: the game needs no network");
                return;
            }
            SaturatorStep::Pause => {
                this.state.set(StreamState::Paused);
                PAUSED_RECHECK_MS
            }
            // Waiting on a fetch: look again when it may be over. Too short
            // a period: the next one.
            SaturatorStep::Yield if busy => BUSY_RECHECK_MS,
            SaturatorStep::Yield => 0,
            SaturatorStep::Fetch => {
                let budget = if turbo {
                    ByteBudget::turbo()
                } else {
                    this.budget.get()
                };
                let batch = vfs.claim_missing_within(
                    &this.source.index,
                    this.order.iter().map(String::as_str),
                    budget.bytes(),
                );
                if batch.is_empty() {
                    // What is left is claimed already: failed files waiting
                    // for their retry, or given up on.
                    this.state.set(StreamState::Stalled);
                    PAUSED_RECHECK_MS
                } else {
                    this.state.set(StreamState::Downloading);
                    Self::fetch_batch(this, batch);
                    BUSY_RECHECK_MS
                }
            }
        };
        Self::wait(this, wait);
    }

    /// Fetches `batch`, already claimed, and looks at the schedule again as
    /// soon as it is stored.
    fn fetch_batch(this: &Rc<Self>, batch: Vec<String>) {
        this.in_flight.set(true);
        let this = this.clone();
        spawn_local(async move {
            let source = &this.source;
            let started = js_sys::Date::now();
            let outcomes = fetch_entries(
                &source.remote,
                &source.index,
                &source.vfs,
                &batch,
                FetchPriority::Low,
            )
            .await;
            // A failure is as good as a slow batch: the budget must not grow
            // on a link that answers fast with errors.
            let elapsed = if outcomes.iter().any(|(_, outcome)| outcome.is_err()) {
                f64::INFINITY
            } else {
                js_sys::Date::now() - started
            };
            this.budget.set(this.budget.get().after_batch(elapsed));
            source.settle(outcomes);
            this.in_flight.set(false);
            this.last_batch_time.set(js_sys::Date::now());
            if !this.stopped.get() {
                let urgent = source.urgent.count();
                // The player's own fetches get the network; else the next
                // batch follows at once, in no idle period.
                this.pipelined.set(urgent == 0);
                Self::wait(&this, continuation_delay_ms(urgent, this.turbo.get()));
            }
        });
    }

    /// Looks at the schedule again after `delay_ms` (`0`: in the next idle
    /// period), in place of any look already waited for.
    fn wait(this: &Rc<Self>, delay_ms: i32) {
        this.cancel_wait();
        let callback = this.callback.borrow();
        let (Some(callback), Some(window)) = (callback.as_ref(), web_sys::window()) else {
            return;
        };
        let function = callback.as_ref().unchecked_ref::<js_sys::Function>();
        let turbo = this.turbo.get();
        if delay_ms > 0 || turbo || method(&window, "requestIdleCallback").is_none() {
            let delay = if delay_ms > 0 || turbo { delay_ms } else { 250 };
            if let Ok(handle) =
                window.set_timeout_with_callback_and_timeout_and_arguments_0(function, delay)
            {
                this.timer.set(Some(handle));
            }
            return;
        }
        let options = js_sys::Object::new();
        let _ = Reflect::set(&options, &"timeout".into(), &IDLE_TIMEOUT_MS.into());
        if let Some(request) = method(&window, "requestIdleCallback")
            && let Ok(handle) = request.call2(&window, function, &options)
        {
            *this.idle.borrow_mut() = Some(handle);
        }
    }

    fn cancel_wait(&self) {
        let Some(window) = web_sys::window() else {
            return;
        };
        if let Some(handle) = self.timer.take() {
            window.clear_timeout_with_handle(handle);
        }
        let idle = self.idle.borrow_mut().take();
        if let Some(handle) = idle
            && let Some(cancel) = method(&window, "cancelIdleCallback")
        {
            let _ = cancel.call1(&window, &handle);
        }
    }
}

/// The `localStorage` key of the size of the archive at `url`.
pub fn size_key(url: &str) -> String {
    format!("{CACHE_PREFIX}size:{url}")
}

/// The size a page stored for an archive: a positive whole number of bytes.
pub fn parse_stored_size(stored: &str) -> Option<u64> {
    stored.trim().parse::<u64>().ok().filter(|&size| size > 0)
}

fn local_storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// Remembers that the archive at `url` is `size` bytes long, so that a visit
/// without the network can open the cache of that size
/// ([`stored_archive_size`]). A store that fails (a private window) is of no
/// interest.
pub fn store_archive_size(url: &str, size: u64) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(&size_key(url), &size.to_string());
    }
}

/// The size [`store_archive_size`] stored for the archive at `url`, if a
/// visit did.
pub fn stored_archive_size(url: &str) -> Option<u64> {
    let stored = local_storage()?.get_item(&size_key(url)).ok().flatten()?;
    parse_stored_size(&stored)
}

/// `size` as the number of bytes of an archive.
///
/// # Errors
///
/// `size` is not a positive whole number a JavaScript number holds exactly.
pub fn archive_size(size: f64) -> Result<u64, String> {
    const MAX_EXACT: f64 = 9_007_199_254_740_992.0;
    if (1.0..=MAX_EXACT).contains(&size) && size.fract() == 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        return Ok(size as u64);
    }
    Err(format!("{size} is not the size of an archive in bytes"))
}

mod loose;
pub use loose::fetch_loose_entry;

#[cfg(test)]
mod tests;
