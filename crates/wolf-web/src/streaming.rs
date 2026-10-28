// crates/wolf-web/src/streaming.rs
//! A game streamed from a remote ZIP archive with HTTP range requests: the
//! archive's central directory is read from its tail ([`fetch_archive_index`]),
//! and the entries a game needs are fetched, one range each, and unpacked
//! into a [`StreamingVfs`] ([`hydrate_tier1_boot`]).

use js_sys::{Array, Promise, Reflect, Uint8Array};
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::{JsCast, JsValue};

use wasm_bindgen_futures::{JsFuture, future_to_promise, spawn_local};
use web_sys::{Headers, Request, RequestInit, Response};
use wolf_core::{SceneDependencies, extract_scene_dependencies};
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
    Fetch { start: u64, end: u64, count: u16 },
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

/// The index of the ZIP archive at `url`, which is `total_archive_size` bytes
/// long: one range request for its last 64 KiB, and a second when the central
/// directory is longer than that.
///
/// # Errors
///
/// A request fails, or the bytes are not a ZIP archive.
pub async fn fetch_archive_index(
    url: &str,
    total_archive_size: u64,
) -> Result<StreamingIndex, JsValue> {
    let (start, end) = tail_range(total_archive_size)
        .ok_or_else(|| JsValue::from_str("the ZIP archive is empty"))?;
    let tail = fetch_range(url, start, end).await?;
    let (entries, directory_start) =
        match plan_directory(&tail, total_archive_size).map_err(|e| js_error(&e))? {
            DirectoryPlan::Listed(entries, directory_start) => (entries, directory_start),
            DirectoryPlan::Fetch { start, end, count } => {
                let directory = fetch_range(url, start, end).await?;
                let entries = parse_zip_directory(&directory, count).map_err(|e| js_error(&e))?;
                (entries, start)
            }
        };
    Ok(StreamingIndex::new(entries, total_archive_size).with_directory_start(directory_start))
}

/// Fetches `ranges` in parallel at `priority`: each result is its bytes, or
/// why it failed (one failure does not stop the others).
async fn fetch_ranges(
    url: &str,
    ranges: &[(u64, u64)],
    priority: FetchPriority,
) -> Vec<Result<Vec<u8>, JsValue>> {
    let fetches = Array::new();
    for &(start, end) in ranges {
        let url = url.to_owned();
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
    settled
        .iter()
        .map(|outcome| {
            let outcome = Array::from(&outcome);
            if outcome.length() == 1 {
                Ok(Uint8Array::new(&outcome.get(0)).to_vec())
            } else {
                Err(outcome.get(0))
            }
        })
        .collect()
}

/// Fetches the entries at `paths` in parallel at `priority`, unpacks them and
/// stores them in `vfs`. An entry whose bytes the range cut short (a local
/// header with a long extra field) is fetched again whole
/// ([`StreamingIndex::full_range_for`]). Each path ends stored, or failed
/// with a claim on it given up ([`StreamingVfs::release`]). A path the
/// archive lacks fails.
async fn fetch_entries(
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    paths: &[String],
    priority: FetchPriority,
) -> Vec<(String, Result<(), JsValue>)> {
    let ranges: Vec<(u64, u64)> = paths
        .iter()
        .map(|path| index.range_for(path).unwrap_or((0, 0)))
        .collect();
    let fetched = fetch_ranges(url, &ranges, priority).await;
    let mut outcomes = Vec::with_capacity(paths.len());
    for (path, fetched) in paths.iter().zip(fetched) {
        let outcome = store_entry(url, index, vfs, path, fetched, priority).await;
        if outcome.is_err() {
            vfs.release(path);
        }
        outcomes.push((path.clone(), outcome));
    }
    outcomes
}

/// Unpacks `fetched`, the range of the entry at `path`, into `vfs`.
async fn store_entry(
    url: &str,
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
            slice = fetch_range_with_priority(url, start, end, priority).await?;
            read_zip_entry_slice(&slice, entry).map_err(|e| js_error(&e))?
        }
    };
    vfs.insert(path, bytes);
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
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    paths: &[String],
) -> Result<usize, JsValue> {
    let wanted = vfs.missing_from(paths.iter().map(String::as_str));
    let outcomes = fetch_entries(url, index, vfs, &wanted, FetchPriority::Auto).await;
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
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
) -> Result<usize, JsValue> {
    let mut stored = hydrate(url, index, vfs, &tier1_core_paths(index)).await?;
    if let Some(map) = start_map_path(vfs, index) {
        stored += hydrate(url, index, vfs, &[map]).await?;
    }
    stored += hydrate(url, index, vfs, &boot_visual_paths(vfs, index)).await?;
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
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    map_id: u32,
) -> Result<(), JsValue> {
    let missing = |what: &str| JsValue::from_str(&format!("map {map_id}: {what}"));
    let path = target_map_path(vfs, index, map_id).ok_or_else(|| missing("not in the archive"))?;
    hydrate(url, index, vfs, std::slice::from_ref(&path)).await?;
    let map = vfs
        .read(&path)
        .and_then(|bytes| WolfMap::from_bytes(&bytes).ok())
        .ok_or_else(|| missing("does not parse"))?;
    hydrate(
        url,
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
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    deps: &SceneDependencies,
) -> usize {
    let mut stored = fetch_in_background(url, index, vfs, prefetch_queue(index, vfs, deps)).await;
    let adjacent = adjacent_map_dependencies(index, vfs, deps);
    stored += fetch_in_background(url, index, vfs, prefetch_queue(index, vfs, &adjacent)).await;
    stored
}

async fn fetch_in_background(
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    queue: Vec<String>,
) -> usize {
    let outcomes = fetch_entries(url, index, vfs, &queue, FetchPriority::Low).await;
    let mut stored = 0;
    for (path, outcome) in outcomes {
        match outcome {
            Ok(()) => stored += 1,
            Err(error) => crate::audio::warn(&format!("prefetch of {path} failed: {error:?}")),
        }
    }
    stored
}

/// How the fetch of a held transfer's map is going.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransferFetch {
    #[default]
    Fetching,
    Ready,
    Failed,
}

/// What a runner does about the transfer its host is holding.
#[derive(Debug)]
pub enum GuardAction {
    Idle,
    /// Fetch `map_id` and report in `status`.
    Fetch {
        map_id: u32,
        status: Rc<Cell<TransferFetch>>,
    },
    /// The map is here: let the host carry the transfer out.
    Resume,
    /// The fetch failed: let the host drop the transfer.
    GiveUp,
}

/// Follows the transfer a host holds for a map still downloading: one fetch
/// per held transfer, then its resumption.
#[derive(Debug, Default)]
pub struct TransferGuard {
    map_id: Option<u32>,
    status: Rc<Cell<TransferFetch>>,
}

impl TransferGuard {
    /// The next step, for `pending` the map the host waits for (if any).
    pub fn next(&mut self, pending: Option<u32>) -> GuardAction {
        let Some(map_id) = pending else {
            self.map_id = None;
            return GuardAction::Idle;
        };
        if self.map_id != Some(map_id) {
            self.map_id = Some(map_id);
            self.status = Rc::default();
            return GuardAction::Fetch {
                map_id,
                status: self.status.clone(),
            };
        }
        match self.status.get() {
            TransferFetch::Fetching => GuardAction::Idle,
            TransferFetch::Ready => GuardAction::Resume,
            TransferFetch::Failed => GuardAction::GiveUp,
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

/// A game streamed from `url`, shared by the page's runner and its
/// background fetches.
#[derive(Debug, Clone)]
pub struct StreamingSource {
    pub url: String,
    pub index: Rc<StreamingIndex>,
    pub vfs: Rc<StreamingVfs>,
}

impl StreamingSource {
    /// Starts fetching what `deps` refers to without waiting for it
    /// ([`prefetch_scene_dependencies`]).
    pub fn prefetch(&self, deps: SceneDependencies) {
        let source = self.clone();
        spawn_local(async move {
            let stored =
                prefetch_scene_dependencies(&source.url, &source.index, &source.vfs, &deps).await;
            log::debug!("prefetched {stored} files");
        });
    }
}

impl StreamingSource {
    /// Starts fetching, without waiting, the files the engine asked for that
    /// were not here ([`demanded_queue`]): what the scan of a scene did not
    /// foresee. Call once a frame. A file that fails is reported and stays
    /// claimed: the engine asks for it every frame, and would fetch it every
    /// frame.
    pub fn fetch_demanded(&self) {
        let queue = demanded_queue(&self.vfs);
        if queue.is_empty() {
            return;
        }
        let source = self.clone();
        spawn_local(async move {
            let outcomes = fetch_entries(
                &source.url,
                &source.index,
                &source.vfs,
                &queue,
                FetchPriority::Auto,
            )
            .await;
            for (path, outcome) in outcomes {
                if let Err(error) = outcome {
                    crate::audio::warn(&format!("{path} could not be fetched: {error:?}"));
                    source.vfs.claim_missing([path.as_str()]);
                }
            }
        });
    }
}

impl StreamingSource {
    /// Fetches map `map_id` and its images without waiting for them
    /// ([`hydrate_transfer_target`]); `status` tells how it went.
    pub fn hydrate_transfer(&self, map_id: u32, status: Rc<Cell<TransferFetch>>) {
        let source = self.clone();
        spawn_local(async move {
            let fetched =
                hydrate_transfer_target(&source.url, &source.index, &source.vfs, map_id).await;
            if let Err(error) = &fetched {
                crate::audio::warn(&format!("map {map_id} could not be fetched: {error:?}"));
            }
            status.set(if fetched.is_ok() {
                TransferFetch::Ready
            } else {
                TransferFetch::Failed
            });
        });
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::sideload::read_zip_directory;
    use wolf_host::sideload::test_support::zip;

    fn many_entries(count: usize) -> Vec<u8> {
        let names: Vec<String> = (0..count)
            .map(|n| format!("Data/CharaChip/a-rather-long-character-sheet-name-{n:05}.png"))
            .collect();
        let entries: Vec<(&[u8], &[u8], bool)> = names
            .iter()
            .map(|name| (name.as_bytes(), b"x".as_slice(), false))
            .collect();
        zip(&entries)
    }

    #[test]
    fn the_tail_is_the_last_64_kib() {
        assert_eq!(tail_range(1_000_000), Some((934_464, 999_999)));
        assert_eq!(tail_range(100), Some((0, 99)));
        assert_eq!(tail_range(0), None);
        assert_eq!(range_header(10, 20), "bytes=10-20");
    }

    #[test]
    fn a_small_archive_lists_from_its_tail_alone() {
        let bytes = many_entries(3);
        let total = bytes.len() as u64;
        let (start, _) = tail_range(total).unwrap();
        let plan = plan_directory(&bytes[usize::try_from(start).unwrap()..], total).unwrap();
        assert_eq!(
            plan,
            DirectoryPlan::Listed(
                read_zip_directory(&bytes).unwrap(),
                wolf_host::sideload::locate_zip_directory(&bytes)
                    .unwrap()
                    .offset
            )
        );
    }

    #[test]
    fn a_directory_longer_than_the_tail_is_fetched_whole() {
        let bytes = many_entries(2000);
        let total = bytes.len() as u64;
        let (start, _) = tail_range(total).unwrap();
        let plan = plan_directory(&bytes[usize::try_from(start).unwrap()..], total).unwrap();
        let DirectoryPlan::Fetch { start, end, count } = plan else {
            panic!("the directory fits in the tail: {plan:?}");
        };
        assert_eq!(count, 2000);
        let directory = &bytes[usize::try_from(start).unwrap()..=usize::try_from(end).unwrap()];
        assert_eq!(
            wolf_host::sideload::parse_zip_directory(directory, count).unwrap(),
            read_zip_directory(&bytes).unwrap()
        );
    }

    #[test]
    fn a_tail_without_an_end_record_is_refused() {
        assert!(plan_directory(&[0; 100], 100).is_err());
    }

    #[test]
    fn tier_one_is_the_core_data_files_the_archive_has() {
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"g", true),
            (b"Data/BasicData/SysDataBase.project", b"p", true),
            (b"Data/BasicData/SysDataBase.dat", b"s", true),
            (b"Data/BasicData/CommonEvent.dat", b"c", true),
            (b"Data/BasicData/TileSetData.dat", b"t", true),
            (b"Data/BasicData/DataBase.project", b"dp", true),
            (b"Data/BasicData/DataBase.dat", b"d", true),
            (b"Data/BasicData/CDataBase.project", b"cp", true),
            (b"Data/BasicData/CDataBase.dat", b"cd", true),
            (b"Data/BasicData/MapTree.dat", b"t", true),
            (b"Data/MapData/Town.mps", b"m", true),
            (b"Data/CharaChip/hero.png", b"h", true),
        ]);
        let index = StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64);
        assert_eq!(
            tier1_core_paths(&index),
            [
                "BasicData/Game.dat",
                "BasicData/SysDataBase.project",
                "BasicData/SysDataBase.dat",
                "BasicData/DataBase.project",
                "BasicData/DataBase.dat",
                "BasicData/CDataBase.project",
                "BasicData/CDataBase.dat",
                "BasicData/TileSetData.dat",
                "BasicData/CommonEvent.dat",
            ]
        );
    }

    fn index_of_files(paths: &[&str]) -> StreamingIndex {
        let mut names = vec!["Data/BasicData/Game.dat".to_owned()];
        names.extend(paths.iter().map(|path| format!("Data/{path}")));
        let entries: Vec<(&[u8], &[u8], bool)> = names
            .iter()
            .map(|name| (name.as_bytes(), b"x".as_slice(), false))
            .collect();
        let bytes = zip(&entries);
        StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64)
    }

    fn deps_of(maps: &[u32], sheets: &[&str]) -> SceneDependencies {
        SceneDependencies {
            transfer_map_ids: maps.to_vec(),
            character_sheets: sheets.iter().map(|&sheet| sheet.to_owned()).collect(),
            ..SceneDependencies::default()
        }
    }

    #[test]
    fn the_prefetch_queue_is_what_the_scene_needs_and_is_not_here_yet() {
        let index = index_of_files(&[
            "MapData/SampleMapB.mps",
            "CharaChip/Hero.png",
            "CharaChip/Cat.png",
        ]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        vfs.insert("CharaChip/Hero.png", vec![1]);
        let deps = deps_of(
            &[2],
            &["CharaChip/Hero.png", "CharaChip/Cat.png", "Gone.png"],
        );
        assert_eq!(
            prefetch_queue(&index, &vfs, &deps),
            ["MapData/SampleMapB.mps", "CharaChip/Cat.png"]
        );
        // The queue is claimed: a transfer right after asks for nothing new.
        assert_eq!(prefetch_queue(&index, &vfs, &deps), Vec::<String>::new());
        // A fetch that failed can be asked for again.
        vfs.release("CharaChip/Cat.png");
        assert_eq!(prefetch_queue(&index, &vfs, &deps), ["CharaChip/Cat.png"]);
    }

    #[test]
    fn a_map_that_is_not_fetched_or_does_not_parse_adds_nothing() {
        let index = index_of_files(&["MapData/SampleMapB.mps", "CharaChip/Cat.png"]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        let deps = deps_of(&[2], &[]);
        assert_eq!(
            adjacent_map_dependencies(&index, &vfs, &deps),
            SceneDependencies::default()
        );
        vfs.insert("MapData/SampleMapB.mps", b"not a map".to_vec());
        assert_eq!(
            adjacent_map_dependencies(&index, &vfs, &deps),
            SceneDependencies::default()
        );
    }

    #[test]
    fn a_fetched_neighbour_brings_its_own_files_but_not_its_neighbours() {
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/Data/MapData/SampleMapB.mps");
        let Ok(bytes) = std::fs::read(&sample) else {
            eprintln!("skipped: {} not found", sample.display());
            return;
        };
        let index = index_of_files(&["MapData/SampleMapB.mps"]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        vfs.insert("MapData/SampleMapB.mps", bytes);
        let adjacent = adjacent_map_dependencies(&index, &vfs, &deps_of(&[2], &[]));
        assert!(!adjacent.character_sheets.is_empty(), "{adjacent:?}");
        assert!(adjacent.transfer_map_ids.is_empty(), "{adjacent:?}");
    }

    #[test]
    fn a_scene_is_prefetched_when_its_map_is_entered() {
        let mut trigger = PrefetchTrigger::default();
        assert!(trigger.entered(0), "the map the game boots on");
        assert!(!trigger.entered(0), "later frames on it");
        assert!(trigger.entered(3), "a transfer");
        assert!(trigger.entered(0), "and back");
        assert!(!trigger.entered(0));
    }

    #[test]
    fn an_archive_size_from_the_page_is_a_whole_number_of_bytes() {
        assert_eq!(archive_size(1_234_567.0).unwrap(), 1_234_567);
        for bad in [0.0, -5.0, 1.5, f64::NAN, f64::INFINITY, 1e300] {
            assert!(archive_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_waiting_transfer_is_fetched_once_then_resumed() {
        let mut guard = TransferGuard::default();
        assert!(matches!(guard.next(None), GuardAction::Idle));
        let GuardAction::Fetch { map_id, status } = guard.next(Some(7)) else {
            panic!("a new pending transfer starts a fetch");
        };
        assert_eq!(map_id, 7);
        // The fetch is under way: nothing to do, and no second fetch.
        assert!(matches!(guard.next(Some(7)), GuardAction::Idle));
        status.set(TransferFetch::Ready);
        assert!(matches!(guard.next(Some(7)), GuardAction::Resume));
        // The host took it: the guard is ready for the next transfer.
        assert!(matches!(guard.next(None), GuardAction::Idle));
        assert!(matches!(guard.next(Some(7)), GuardAction::Fetch { .. }));
    }

    #[test]
    fn a_failed_fetch_gives_the_transfer_up_and_a_new_target_starts_over() {
        let mut guard = TransferGuard::default();
        let GuardAction::Fetch { status, .. } = guard.next(Some(3)) else {
            panic!("fetch");
        };
        status.set(TransferFetch::Failed);
        assert!(matches!(guard.next(Some(3)), GuardAction::GiveUp));
        // Another map while the first is still pending fetches that one.
        let GuardAction::Fetch { map_id, .. } = guard.next(Some(5)) else {
            panic!("fetch the new target");
        };
        assert_eq!(map_id, 5);
    }

    #[test]
    fn tier_one_skips_core_files_an_archive_lacks() {
        let bytes = zip(&[
            (b"Data/BasicData/Game.dat", b"g", true),
            (b"Data/MapData/Town.mps", b"m", true),
        ]);
        let index = StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64);
        assert_eq!(tier1_core_paths(&index), ["BasicData/Game.dat"]);
    }

    #[test]
    fn what_the_engine_asked_for_is_fetched_once() {
        let index = index_of_files(&["CharaChip/Late.png", "BGM/Late.mid"]);
        let vfs = StreamingVfs::new(Some(index));
        assert_eq!(vfs.read("CharaChip/Late.png"), None);
        assert_eq!(vfs.read("BGM/Late.mid"), None);
        assert_eq!(vfs.read("BGM/Absent.mid"), None);
        let mut queue = demanded_queue(&vfs);
        queue.sort();
        assert_eq!(queue, ["BGM/Late.mid", "CharaChip/Late.png"]);
        // The engine asks again every frame while the files download.
        assert_eq!(vfs.read("CharaChip/Late.png"), None);
        assert_eq!(demanded_queue(&vfs), Vec::<String>::new());
        // A fetch that failed and gave its claim up is tried again.
        vfs.release("CharaChip/Late.png");
        assert_eq!(vfs.read("CharaChip/Late.png"), None);
        assert_eq!(demanded_queue(&vfs), ["CharaChip/Late.png"]);
    }

    #[test]
    fn a_file_fetched_meanwhile_is_not_fetched_again() {
        let index = index_of_files(&["CharaChip/Late.png"]);
        let vfs = StreamingVfs::new(Some(index));
        assert_eq!(vfs.read("CharaChip/Late.png"), None);
        vfs.insert("CharaChip/Late.png", b"png".to_vec());
        assert_eq!(demanded_queue(&vfs), Vec::<String>::new());
    }

    #[test]
    fn looking_ahead_does_not_ask_for_the_next_maps() {
        let index = index_of_files(&["MapData/Map002.mps"]);
        let vfs = StreamingVfs::new(Some(index.clone()));
        let _ = adjacent_map_dependencies(&index, &vfs, &deps_of(&[2], &[]));
        let _ = prefetch_queue(&index, &vfs, &deps_of(&[2], &["CharaChip/Late.png"]));
        assert_eq!(vfs.take_demanded(), Vec::<String>::new());
    }
}
