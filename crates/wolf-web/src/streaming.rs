// crates/wolf-web/src/streaming.rs
//! A game streamed from a remote ZIP archive with HTTP range requests: the
//! archive's central directory is read from its tail ([`fetch_archive_index`]),
//! and the entries a game needs are fetched, one range each, and unpacked
//! into a [`StreamingVfs`] ([`hydrate_tier1_boot`]).

use js_sys::{Array, Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, future_to_promise};
use web_sys::{Headers, Request, RequestInit, Response};
use wolf_host::sideload::{
    SideloadError, ZipEntry, locate_zip_directory, parse_zip_directory, read_zip_entry_slice,
};
use wolf_host::streaming::{StreamingIndex, StreamingVfs, start_map_path};

/// How much of the archive's end is fetched first: the end record, and the
/// central directory when it is short enough.
pub const TAIL_LEN: u64 = 65_536;

/// The files the game cannot start without, in the order they are fetched.
/// An archive may lack some (`System.dat` and the second spelling of the
/// system database are for other builds of the editor).
const TIER1_CORE: [&str; 8] = [
    "BasicData/Game.dat",
    "BasicData/System.dat",
    "BasicData/SysDataBase.project",
    "BasicData/SysDataBase.dat",
    "BasicData/SysDatabase.project",
    "BasicData/SysDatabase.dat",
    "BasicData/TileSetData.dat",
    "BasicData/CommonEvent.dat",
];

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
    /// The directory was in the tail.
    Listed(Vec<ZipEntry>),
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
        return parse_zip_directory(directory, location.count).map(DirectoryPlan::Listed);
    }
    Ok(DirectoryPlan::Fetch {
        start: location.offset,
        end: directory_end.saturating_sub(1),
        count: location.count,
    })
}

/// The files of the first tier that `index` holds, as paths of the `Data`
/// folder.
pub fn tier1_core_paths(index: &StreamingIndex) -> Vec<String> {
    TIER1_CORE
        .iter()
        .filter(|path| index.get(path).is_some())
        .map(|&path| path.to_owned())
        .collect()
}

fn js_error(error: &SideloadError) -> JsValue {
    JsValue::from_str(&error.to_string())
}

/// Bytes `start` to `end` (both included; a server clamps `end` to the end
/// of the file) of the file at `url`.
///
/// # Errors
///
/// The request fails, or the server answers with anything but `206 Partial
/// Content` (a server that ignores `Range` would send the whole archive).
pub async fn fetch_range(url: &str, start: u64, end: u64) -> Result<Vec<u8>, JsValue> {
    let headers = Headers::new()?;
    headers.set("Range", &range_header(start, end))?;
    let init = RequestInit::new();
    init.set_headers(&headers);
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
    let entries = match plan_directory(&tail, total_archive_size).map_err(|e| js_error(&e))? {
        DirectoryPlan::Listed(entries) => entries,
        DirectoryPlan::Fetch { start, end, count } => {
            let directory = fetch_range(url, start, end).await?;
            parse_zip_directory(&directory, count).map_err(|e| js_error(&e))?
        }
    };
    Ok(StreamingIndex::new(entries, total_archive_size))
}

/// Fetches the entries at `paths` in parallel, unpacks them and stores them
/// in `vfs`. Paths the archive lacks, and those already fetched, are skipped.
/// Returns how many were stored.
///
/// # Errors
///
/// A request fails or an entry does not unpack; entries fetched before are
/// kept.
pub async fn hydrate(
    url: &str,
    index: &StreamingIndex,
    vfs: &StreamingVfs,
    paths: &[String],
) -> Result<usize, JsValue> {
    let wanted = vfs.missing_from(paths.iter().map(String::as_str));
    let fetches = Array::new();
    let mut fetched: Vec<(String, ZipEntry)> = Vec::new();
    for path in wanted {
        let (Some(entry), Some((start, end))) = (index.get(&path), index.range_for(&path)) else {
            continue;
        };
        let url = url.to_owned();
        fetches.push(&future_to_promise(async move {
            let bytes = fetch_range(&url, start, end).await?;
            Ok(Uint8Array::from(bytes.as_slice()).into())
        }));
        fetched.push((path, entry.clone()));
    }
    let slices = JsFuture::from(Promise::all(&fetches)).await?;
    for (slice, (path, entry)) in Array::from(&slices).iter().zip(&fetched) {
        let slice = Uint8Array::new(&slice).to_vec();
        let bytes = read_zip_entry_slice(&slice, entry).map_err(|e| js_error(&e))?;
        vfs.insert(path, bytes);
    }
    Ok(fetched.len())
}

/// Fetches what the game needs to reach its title screen: the core `.dat`
/// files ([`tier1_core_paths`]), then the map a new game starts on, which the
/// system database names. Returns how many files were stored.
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
    Ok(stored)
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
            DirectoryPlan::Listed(read_zip_directory(&bytes).unwrap())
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
            (b"Data/BasicData/DataBase.dat", b"d", true),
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
                "BasicData/TileSetData.dat",
                "BasicData/CommonEvent.dat",
            ]
        );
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
}
