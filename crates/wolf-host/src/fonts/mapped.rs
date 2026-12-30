//! System fonts mapped into memory instead of read: a CJK collection is some 30 MiB, of which a
//! game or a title draws a small part.

use std::path::Path;
use std::sync::Arc;

use wolf_render::FontData;

/// The partitions Android mounts read-only: a font there cannot change under a mapping.
const UNCHANGING_ROOTS: [&str; 4] = ["/system", "/system_ext", "/product", "/vendor"];

/// Whether the file at `path` cannot change while the process runs: a system font of Android.
/// Elsewhere a font may be replaced or truncated in place, and is read.
pub(super) fn is_unchanging(path: &Path) -> bool {
    cfg!(target_os = "android") && on_read_only_partition(path)
}

fn on_read_only_partition(path: &Path) -> bool {
    UNCHANGING_ROOTS.iter().any(|root| path.starts_with(root))
}

/// The bytes of the file at `path`, mapped read-only; `None` when it cannot be mapped. Only for
/// a file that [`is_unchanging`] or one of a system font folder (see `japanese`).
#[allow(unsafe_code)]
pub(super) fn map(path: &Path) -> Option<FontData> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: the callers map only system fonts. Android mounts its partitions read-only,
    // Windows refuses to truncate or overwrite a mapped file, and the package managers of Linux
    // and macOS replace a font by renaming a new file over it, which leaves the mapped one.
    let mapping = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(FontData::mapped(Arc::new(mapping)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_read_only_partition_is_mapped() {
        assert!(on_read_only_partition(Path::new(
            "/system/fonts/NotoSansCJK-Regular.ttc"
        )));
        assert!(on_read_only_partition(Path::new("/product/fonts/a.ttf")));
        assert!(!on_read_only_partition(Path::new("/data/fonts/a.ttf")));
        assert!(!on_read_only_partition(Path::new(
            "/sdcard/system/fonts/a.ttf"
        )));
        assert!(!on_read_only_partition(Path::new("/systemx/a.ttf")));
    }

    #[test]
    fn a_mapped_file_gives_its_bytes_and_holds_none_on_the_heap() {
        let dir = std::env::temp_dir().join(format!("ew-mapped-font-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("face.ttf");
        let bytes = wolf_render::test_font::synthetic_font("Mapped");
        std::fs::write(&path, &bytes).unwrap();
        let data = map(&path).unwrap();
        assert_eq!(*data, *bytes);
        let mapped = wolf_render::FontFace::from_data(data, 0).unwrap();
        let read = wolf_render::FontFace::from_vec(bytes.clone(), 0).unwrap();
        assert_eq!(mapped.held_bytes() + bytes.len(), read.held_bytes());
        drop(mapped);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
