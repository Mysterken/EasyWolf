//! The window icon: an `icon.png` / `icon.ico` / `Game.ico` beside the game,
//! or the icon embedded in `Game.exe`'s PE resources (`RT_GROUP_ICON` +
//! `RT_ICON`), read without running or loading the executable.

use std::path::Path;

/// `RT_ICON` and `RT_GROUP_ICON` resource type ids.
const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
/// Set in a resource directory entry's offset when it points at a subdirectory.
const SUBDIRECTORY: u32 = 0x8000_0000;
/// An `.ico` stream with one image: the 6-byte header and one 16-byte entry.
const ICO_HEADER_LEN: u32 = 22;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The resource section of a PE image: maps RVAs to file offsets.
struct Resources<'a> {
    bytes: &'a [u8],
    /// `(virtual_address, extent, pointer_to_raw_data)` per section.
    sections: Vec<(u32, u32, u32)>,
    /// File offset of the resource directory root.
    root: usize,
}

impl<'a> Resources<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let pe = usize::try_from(u32_at(bytes, 0x3c)?).ok()?;
        if bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let coff = pe + 4;
        let section_count = usize::from(u16_at(bytes, coff + 2)?);
        let optional_size = usize::from(u16_at(bytes, coff + 16)?);
        let optional = coff + 20;
        let directories = match u16_at(bytes, optional)? {
            0x10b => 96,
            0x20b => 112,
            _ => return None,
        };
        // Data directory 2 is the resource table.
        let table = optional + directories + 2 * 8;
        let (rva, size) = (u32_at(bytes, table)?, u32_at(bytes, table + 4)?);
        if rva == 0 || size == 0 {
            return None;
        }
        let first_section = optional.checked_add(optional_size)?;
        let sections = (0..section_count)
            .map(|index| {
                let at = first_section + index * 40;
                let virtual_size = u32_at(bytes, at + 8)?;
                let raw_size = u32_at(bytes, at + 16)?;
                Some((
                    u32_at(bytes, at + 12)?,
                    virtual_size.max(raw_size),
                    u32_at(bytes, at + 20)?,
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut resources = Self {
            bytes,
            sections,
            root: 0,
        };
        resources.root = resources.file_offset(rva)?;
        Some(resources)
    }

    fn file_offset(&self, rva: u32) -> Option<usize> {
        let &(virtual_address, _, raw) = self.sections.iter().find(|&&(va, extent, _)| {
            rva >= va && u64::from(rva) < u64::from(va) + u64::from(extent)
        })?;
        usize::try_from(raw.checked_add(rva - virtual_address)?).ok()
    }

    /// The directory at `offset` (from the root) entry for `id`, or the first
    /// entry when `id` is `None`: its target, still tagged as a subdirectory
    /// or a data entry.
    fn entry(&self, offset: u32, id: Option<u32>) -> Option<u32> {
        let at = self.root.checked_add(usize::try_from(offset).ok()?)?;
        let named = usize::from(u16_at(self.bytes, at + 12)?);
        let ids = usize::from(u16_at(self.bytes, at + 14)?);
        for index in 0..named + ids {
            let entry = at + 16 + index * 8;
            let (name, target) = (u32_at(self.bytes, entry)?, u32_at(self.bytes, entry + 4)?);
            if id.is_none_or(|id| id == name) {
                return Some(target);
            }
        }
        None
    }

    /// The payload of resource `kind`/`id`/first language; the first name
    /// when `id` is `None`.
    fn payload(&self, kind: u32, id: Option<u32>) -> Option<&'a [u8]> {
        let names = self.entry(0, Some(kind))?;
        let languages = self.entry(names.checked_sub(SUBDIRECTORY)?, id)?;
        let data = self.entry(languages.checked_sub(SUBDIRECTORY)?, None)?;
        if data & SUBDIRECTORY != 0 {
            return None;
        }
        let at = self.root.checked_add(usize::try_from(data).ok()?)?;
        let offset = self.file_offset(u32_at(self.bytes, at)?)?;
        let len = usize::try_from(u32_at(self.bytes, at + 4)?).ok()?;
        self.bytes.get(offset..offset.checked_add(len)?)
    }
}

/// The first icon of a PE image, as a standalone single-image `.ico` stream.
/// `None` when `bytes` is not a PE image or has no readable icon resource.
pub fn extract_pe_icon(bytes: &[u8]) -> Option<Vec<u8>> {
    let resources = Resources::parse(bytes)?;
    // GRPICONDIR (6 bytes) then the first GRPICONDIRENTRY (14 bytes).
    let group = resources.payload(RT_GROUP_ICON, None)?;
    if u16_at(group, 4)? == 0 {
        return None;
    }
    let (width, height) = (*group.get(6)?, *group.get(7)?);
    let planes = u16_at(group, 10)?;
    let bit_count = u16_at(group, 12)?;
    let icon_id = u32::from(u16_at(group, 18)?);
    let icon = resources.payload(RT_ICON, Some(icon_id))?;

    let mut ico = Vec::with_capacity(icon.len() + ICO_HEADER_LEN as usize);
    for word in [0u16, 1, 1] {
        ico.extend_from_slice(&word.to_le_bytes());
    }
    ico.extend_from_slice(&[width, height, 0, 0]);
    ico.extend_from_slice(&planes.to_le_bytes());
    ico.extend_from_slice(&bit_count.to_le_bytes());
    ico.extend_from_slice(&u32::try_from(icon.len()).ok()?.to_le_bytes());
    ico.extend_from_slice(&ICO_HEADER_LEN.to_le_bytes());
    ico.extend_from_slice(icon);
    Some(ico)
}

/// A winit icon from an encoded image (PNG or ICO).
fn icon_from_bytes(bytes: &[u8]) -> Option<winit::window::Icon> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    winit::window::Icon::from_rgba(image.into_raw(), width, height).ok()
}

/// In each directory, in order: `icon.png`, `icon.ico` / `Game.ico`, then the
/// icon inside `Game.exe`. The first that decodes wins.
fn icon_in_dirs<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> Option<winit::window::Icon> {
    dirs.into_iter().find_map(|dir| {
        let read = |name: &str| std::fs::read(dir.join(name)).ok();
        read("icon.png")
            .or_else(|| read("Data/icon.png"))
            .and_then(|bytes| icon_from_bytes(&bytes))
            .or_else(|| {
                ["icon.ico", "Game.ico"]
                    .into_iter()
                    .find_map(|name| icon_from_bytes(&read(name)?))
            })
            .or_else(|| icon_from_bytes(&extract_pe_icon(&read("Game.exe")?)?))
    })
}

/// The window icon for the game in `data_dir`, searching `data_dir`, its
/// parent and the current directory. `None` when nothing decodes.
pub fn discover_window_icon(data_dir: Option<&Path>) -> Option<winit::window::Icon> {
    let current = std::env::current_dir().ok();
    let dirs = [
        data_dir,
        data_dir.and_then(Path::parent),
        current.as_deref(),
    ];
    icon_in_dirs(dirs.into_iter().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal PE32 image: one `.rsrc` section holding a group icon
    /// (`RT_GROUP_ICON` 100 → icon id 7) and that `RT_ICON`.
    #[allow(clippy::cast_possible_truncation)]
    fn synthetic_pe(icon: &[u8], width: u8, height: u8) -> Vec<u8> {
        const RSRC_RVA: u32 = 0x2000;
        const RSRC_RAW: u32 = 0x400;
        let mut rsrc = Vec::new();
        let dir = |rsrc: &mut Vec<u8>, entries: &[(u32, u32)]| {
            rsrc.extend_from_slice(&[0; 12]);
            rsrc.extend_from_slice(&0u16.to_le_bytes());
            rsrc.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            for (id, target) in entries {
                rsrc.extend_from_slice(&id.to_le_bytes());
                rsrc.extend_from_slice(&target.to_le_bytes());
            }
        };
        const SUB: u32 = 0x8000_0000;
        // Layout: root @0 (2 entries), then per type a name dir and a lang dir,
        // then data entries, then the payloads.
        dir(&mut rsrc, &[(3, SUB | 0x20), (14, SUB | 0x50)]); // 0x00..0x20
        dir(&mut rsrc, &[(7, SUB | 0x38)]); // RT_ICON names @0x20
        dir(&mut rsrc, &[(0x409, 0x80)]); // icon 7 languages @0x38
        dir(&mut rsrc, &[(100, SUB | 0x68)]); // RT_GROUP_ICON names @0x50
        dir(&mut rsrc, &[(0x411, 0x90)]); // group 100 languages @0x68
        assert_eq!(rsrc.len(), 0x80);
        let group_at = 0xa0u32;
        let icon_at = group_at + 6 + 14;
        let mut group = Vec::new();
        group.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        group.extend_from_slice(&[width, height, 0, 0]);
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&32u16.to_le_bytes());
        group.extend_from_slice(&(icon.len() as u32).to_le_bytes());
        group.extend_from_slice(&7u16.to_le_bytes());
        for (at, len) in [(icon_at, icon.len()), (group_at, group.len())] {
            rsrc.extend_from_slice(&(RSRC_RVA + at).to_le_bytes());
            rsrc.extend_from_slice(&(len as u32).to_le_bytes());
            rsrc.extend_from_slice(&[0; 8]);
        }
        rsrc.resize(group_at as usize, 0);
        rsrc.extend_from_slice(&group);
        rsrc.extend_from_slice(icon);

        let mut pe = vec![0u8; 0x40];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x40;
        pe.extend_from_slice(b"PE\0\0");
        let mut coff = [0u8; 20];
        coff[2..4].copy_from_slice(&1u16.to_le_bytes());
        coff[16..18].copy_from_slice(&224u16.to_le_bytes());
        pe.extend_from_slice(&coff);
        let mut opt = [0u8; 224];
        opt[..2].copy_from_slice(&0x10bu16.to_le_bytes());
        opt[96 + 16..96 + 20].copy_from_slice(&RSRC_RVA.to_le_bytes());
        opt[96 + 20..96 + 24].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        pe.extend_from_slice(&opt);
        let mut section = [0u8; 40];
        section[..5].copy_from_slice(b".rsrc");
        section[8..12].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        section[12..16].copy_from_slice(&RSRC_RVA.to_le_bytes());
        section[16..20].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        section[20..24].copy_from_slice(&RSRC_RAW.to_le_bytes());
        pe.extend_from_slice(&section);
        pe.resize(RSRC_RAW as usize, 0);
        pe.extend_from_slice(&rsrc);
        pe
    }

    fn png_1x1() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn extracts_icon_from_synthetic_pe() {
        let payload = [1u8, 2, 3, 4, 5];
        let ico = extract_pe_icon(&synthetic_pe(&payload, 32, 32)).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
        assert_eq!(&ico[6..8], &[32, 32]);
        assert_eq!(&ico[8..10], &[0, 0]);
        assert_eq!(u16::from_le_bytes([ico[10], ico[11]]), 1);
        assert_eq!(u16::from_le_bytes([ico[12], ico[13]]), 32);
        assert_eq!(u32::from_le_bytes(ico[14..18].try_into().unwrap()), 5);
        assert_eq!(u32::from_le_bytes(ico[18..22].try_into().unwrap()), 22);
        assert_eq!(&ico[22..], &payload);
    }

    #[test]
    fn non_pe_and_corrupt_buffers_give_none() {
        assert_eq!(extract_pe_icon(&[]), None);
        assert_eq!(extract_pe_icon(b"MZ"), None);
        assert_eq!(extract_pe_icon(&[0xff; 4096]), None);
        let pe = synthetic_pe(&[1, 2, 3], 16, 16);
        // Every truncation must be rejected or handled without panicking.
        for len in 0..pe.len() {
            let _ = extract_pe_icon(&pe[..len]);
        }
        assert_eq!(extract_pe_icon(&pe[..pe.len() - 1]), None);
    }

    #[test]
    fn real_game_exe_icon_decodes_to_32x32_rgba() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Game.exe");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let ico = extract_pe_icon(&bytes).expect("Game.exe has an icon");
        let rgba = image::load_from_memory(&ico).unwrap().to_rgba8();
        assert_eq!(rgba.dimensions(), (32, 32));
        assert_eq!(rgba.into_raw().len(), 32 * 32 * 4);
    }

    #[test]
    fn png_bytes_make_a_winit_icon() {
        assert!(icon_from_bytes(&png_1x1()).is_some());
        assert!(icon_from_bytes(b"not an image").is_none());
    }

    #[test]
    fn discovery_prefers_png_over_exe_and_skips_empty_dirs() {
        let root = std::env::temp_dir().join(format!("wolf-icon-{}", std::process::id()));
        let game = root.join("Game");
        std::fs::create_dir_all(game.join("Data")).unwrap();
        assert!(icon_in_dirs([game.as_path()]).is_none());
        std::fs::write(game.join("Game.exe"), b"MZ junk").unwrap();
        assert!(icon_in_dirs([game.as_path()]).is_none());
        std::fs::write(game.join("icon.png"), png_1x1()).unwrap();
        assert!(icon_in_dirs([game.join("Data").as_path(), game.as_path()]).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
