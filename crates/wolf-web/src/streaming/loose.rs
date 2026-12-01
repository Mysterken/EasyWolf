// crates/wolf-web/src/streaming/loose.rs
//! The entries of a streamed archive that lie outside its index (the root's `easywolf.toml`),
//! fetched one at a time.

use wasm_bindgen_futures::spawn_local;
use wolf_host::sideload::{ZipEntry, read_zip_entry_slice};

use super::{Remote, fetch_range, is_whole};

/// The content of `entry`, an entry of the archive that may lie outside the `Data` folder (so
/// outside the index): from the cache under `key` when an earlier visit stored it, else fetched
/// with one range request (a second, wider one when its local header's extra field is long) and
/// stored. `None` when it cannot be had; the game then starts without it.
pub async fn fetch_loose_entry(remote: &Remote, entry: &ZipEntry, key: &str) -> Option<Vec<u8>> {
    if let Some(cache) = &remote.cache
        && let Some(bytes) = cache.get(key).await
        && is_whole(entry, &bytes)
    {
        return Some(bytes);
    }
    let name_len = u64::try_from(entry.name.len()).unwrap_or(u64::MAX);
    let mut bytes = None;
    for slack in [RANGE_SLACK, LONG_EXTRA_SLACK] {
        let end = entry
            .offset()
            .saturating_add(LOCAL_HEADER_LEN + slack)
            .saturating_add(name_len)
            .saturating_add(entry.compressed_size());
        let slice = fetch_range(&remote.url, entry.offset(), end).await.ok()?;
        if let Ok(read) = read_zip_entry_slice(&slice, entry) {
            bytes = Some(read);
            break;
        }
    }
    let bytes = bytes?;
    if let Some(cache) = remote.cache.clone() {
        let (key, stored) = (key.to_owned(), bytes.clone());
        spawn_local(async move { cache.put(&key, &stored).await });
    }
    Some(bytes)
}

/// The fixed part of a ZIP local header.
const LOCAL_HEADER_LEN: u64 = 30;
/// What a range reaches past an entry's data, for a local header whose extra field is short.
const RANGE_SLACK: u64 = 256;
/// The same for the longest extra field a local header may have.
const LONG_EXTRA_SLACK: u64 = 0xFFFF + 256;
