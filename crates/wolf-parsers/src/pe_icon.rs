//! The icon embedded in a Windows executable's PE resources (`RT_GROUP_ICON` +
//! `RT_ICON`), read without running or loading the executable.

use std::io::{Read, Seek, SeekFrom};

/// `RT_ICON` and `RT_GROUP_ICON` resource type ids.
const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
/// Set in a resource directory entry's offset when it points at a subdirectory.
const SUBDIRECTORY: u32 = 0x8000_0000;
/// An `.ico` stream with one image: the 6-byte header and one 16-byte entry.
const ICO_HEADER_LEN: usize = 22;
/// The start of a file that holds the headers of any image a linker writes.
const HEAD_LEN: u64 = 4096;
/// The longest resource section read on its own; a longer one is read with the whole file.
const MAX_SECTION_LEN: u32 = 64 << 20;

/// `base + delta`, `None` when the offset does not fit a `usize`.
fn plus(base: usize, delta: usize) -> Option<usize> {
    base.checked_add(delta)
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// What the headers of a PE image say of where its resources are.
struct Headers {
    /// `(virtual_address, extent, pointer_to_raw_data, size_of_raw_data)` per section.
    sections: Vec<(u32, u32, u32, u32)>,
    /// The address of the resource directory root.
    resources: u32,
}

impl Headers {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let pe = usize::try_from(u32_at(bytes, 0x3c)?).ok()?;
        if bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let coff = plus(pe, 4)?;
        let section_count = usize::from(u16_at(bytes, plus(coff, 2)?)?);
        let optional_size = usize::from(u16_at(bytes, plus(coff, 16)?)?);
        let optional = plus(coff, 20)?;
        let directories = match u16_at(bytes, optional)? {
            0x10b => 96,
            0x20b => 112,
            _ => return None,
        };
        // Data directory 2 is the resource table.
        let table = plus(plus(optional, directories)?, 16)?;
        let (rva, size) = (u32_at(bytes, table)?, u32_at(bytes, plus(table, 4)?)?);
        if rva == 0 || size == 0 {
            return None;
        }
        let first_section = plus(optional, optional_size)?;
        let sections = (0..section_count)
            .map(|index| {
                let at = plus(first_section, index.checked_mul(40)?)?;
                let virtual_size = u32_at(bytes, plus(at, 8)?)?;
                let raw_size = u32_at(bytes, plus(at, 16)?)?;
                Some((
                    u32_at(bytes, plus(at, 12)?)?,
                    virtual_size.max(raw_size),
                    u32_at(bytes, plus(at, 20)?)?,
                    raw_size,
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            sections,
            resources: rva,
        })
    }

    /// The section that holds the address `rva`, and where in it that address is.
    fn section_of(&self, rva: u32) -> Option<((u32, u32, u32, u32), u32)> {
        self.sections.iter().find_map(|&section| {
            let delta = rva.checked_sub(section.0)?;
            (delta < section.1).then_some((section, delta))
        })
    }
}

/// The resource section of a PE image: maps RVAs to offsets in `bytes`.
pub(crate) struct Resources<'a> {
    bytes: &'a [u8],
    /// Where in the file `bytes` begins.
    base: u32,
    headers: Headers,
    /// Offset of the resource directory root.
    root: usize,
}

impl<'a> Resources<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        Self::within(Headers::parse(bytes)?, bytes, 0)
    }

    /// The resources `headers` place, `bytes` being the file from the offset `base` on.
    fn within(headers: Headers, bytes: &'a [u8], base: u32) -> Option<Self> {
        let mut resources = Self {
            bytes,
            base,
            headers,
            root: 0,
        };
        resources.root = resources.file_offset(resources.headers.resources)?;
        Some(resources)
    }

    fn file_offset(&self, rva: u32) -> Option<usize> {
        let (section, delta) = self.headers.section_of(rva)?;
        usize::try_from(section.2.checked_add(delta)?.checked_sub(self.base)?).ok()
    }

    /// The directory at `offset` (from the root) entry for `id`, or the first
    /// entry when `id` is `None`: its target, still tagged as a subdirectory
    /// or a data entry.
    fn entry(&self, offset: u32, id: Option<u32>) -> Option<u32> {
        let at = self.root.checked_add(usize::try_from(offset).ok()?)?;
        let named = usize::from(u16_at(self.bytes, plus(at, 12)?)?);
        let ids = usize::from(u16_at(self.bytes, plus(at, 14)?)?);
        for index in 0..named.checked_add(ids)? {
            let entry = plus(plus(at, 16)?, index.checked_mul(8)?)?;
            let (name, target) = (
                u32_at(self.bytes, entry)?,
                u32_at(self.bytes, plus(entry, 4)?)?,
            );
            if id.is_none_or(|id| id == name) {
                return Some(target);
            }
        }
        None
    }

    /// The payload of resource `kind`/`id`/first language; the first name
    /// when `id` is `None`.
    pub(crate) fn payload(&self, kind: u32, id: Option<u32>) -> Option<&'a [u8]> {
        let names = self.entry(0, Some(kind))?;
        let languages = self.entry(names.checked_sub(SUBDIRECTORY)?, id)?;
        let data = self.entry(languages.checked_sub(SUBDIRECTORY)?, None)?;
        if data & SUBDIRECTORY != 0 {
            return None;
        }
        let at = self.root.checked_add(usize::try_from(data).ok()?)?;
        let offset = self.file_offset(u32_at(self.bytes, at)?)?;
        let len = usize::try_from(u32_at(self.bytes, plus(at, 4)?)?).ok()?;
        self.bytes.get(offset..offset.checked_add(len)?)
    }
}

/// The first icon of a PE image, as a standalone single-image `.ico` stream.
/// `None` when `bytes` is not a PE image or has no readable icon resource.
pub fn extract_pe_icon(bytes: &[u8]) -> Option<Vec<u8>> {
    icon_of(&Resources::parse(bytes)?)
}

/// [`extract_pe_icon`] of the executable `file` holds, reading its headers and its resource
/// section and nothing else, which is a small part of a game's executable. A file laid out
/// in another way is read whole.
pub fn extract_pe_icon_from(file: &mut (impl Read + Seek)) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    file.by_ref().take(HEAD_LEN).read_to_end(&mut head).ok()?;
    if !head.starts_with(b"MZ") {
        return None;
    }
    if let Some(icon) = icon_of_section(&head, file) {
        return Some(icon);
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    extract_pe_icon(&bytes)
}

/// The icon read from the resource section alone, the headers being in `head`.
fn icon_of_section(head: &[u8], file: &mut (impl Read + Seek)) -> Option<Vec<u8>> {
    let headers = Headers::parse(head)?;
    let ((_, _, raw, len), _) = headers.section_of(headers.resources)?;
    if len > MAX_SECTION_LEN {
        return None;
    }
    file.seek(SeekFrom::Start(u64::from(raw))).ok()?;
    let mut section = Vec::new();
    file.by_ref()
        .take(u64::from(len))
        .read_to_end(&mut section)
        .ok()?;
    icon_of(&Resources::within(headers, &section, raw)?)
}

fn icon_of(resources: &Resources<'_>) -> Option<Vec<u8>> {
    // GRPICONDIR (6 bytes) then the first GRPICONDIRENTRY (14 bytes).
    let group = resources.payload(RT_GROUP_ICON, None)?;
    if u16_at(group, 4)? == 0 {
        return None;
    }
    let planes = u16_at(group, 10)?;
    let icon_id = u32::from(u16_at(group, 18)?);
    let icon = resources.payload(RT_ICON, Some(icon_id))?;
    // Some executables' directory describes another picture than the one it names: the picture's
    // own header is what counts, as it does to Windows.
    let (width, height, bit_count) = match bitmap_shape(icon) {
        Some(shape) => shape,
        None => (*group.get(6)?, *group.get(7)?, u16_at(group, 12)?),
    };

    let mut ico = Vec::with_capacity(icon.len().saturating_add(ICO_HEADER_LEN));
    for word in [0u16, 1, 1] {
        ico.extend_from_slice(&word.to_le_bytes());
    }
    ico.extend_from_slice(&[width, height, 0, 0]);
    ico.extend_from_slice(&planes.to_le_bytes());
    ico.extend_from_slice(&bit_count.to_le_bytes());
    ico.extend_from_slice(&u32::try_from(icon.len()).ok()?.to_le_bytes());
    ico.extend_from_slice(&u32::try_from(ICO_HEADER_LEN).ok()?.to_le_bytes());
    ico.extend_from_slice(icon);
    Some(ico)
}

/// The width, height and bits of the bitmap an icon image is, as its own header says; `None`
/// for one that is not a bitmap. An icon's bitmap is twice as high as the picture, for the mask.
fn bitmap_shape(icon: &[u8]) -> Option<(u8, u8, u16)> {
    if u32_at(icon, 0)? != BITMAP_HEADER_LEN {
        return None;
    }
    // 256 is written as 0.
    let side = |pixels: u32| (1..=256).contains(&pixels).then(|| pixels.to_le_bytes()[0]);
    let (width, height) = (u32_at(icon, 4)?, u32_at(icon, 8)? / 2);
    Some((side(width)?, side(height)?, u16_at(icon, 14)?))
}

/// The length of the header of the bitmaps icons are made of (`BITMAPINFOHEADER`).
const BITMAP_HEADER_LEN: u32 = 40;

/// Builds PE images for the tests here and the front ends'.
#[cfg(any(test, feature = "test-support"))]
pub mod fixture {
    /// A minimal PE32 image: one `.rsrc` section holding a group icon
    /// (`RT_GROUP_ICON` 100 → icon id 7) and that `RT_ICON`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn synthetic_pe(icon: &[u8], width: u8, height: u8) -> Vec<u8> {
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
}

#[cfg(test)]
mod tests {
    use super::fixture::synthetic_pe;
    use super::*;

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

    /// Some executables describe in their icon directory another picture than the one they hold;
    /// the `.ico` made of it must describe the one it holds, or no reader takes it.
    #[test]
    fn the_header_of_the_icon_describes_the_picture_it_holds() {
        let mut bmp = vec![0u8; 64];
        bmp[0] = 40;
        bmp[4] = 24;
        bmp[8] = 48;
        bmp[14] = 8;
        let ico = extract_pe_icon(&synthetic_pe(&bmp, 32, 32)).unwrap();
        assert_eq!(&ico[6..8], &[24, 24]);
        assert_eq!(&ico[12..14], &[8, 0]);
    }

    /// Counts the bytes read through it.
    struct Counted<'a>(std::io::Cursor<&'a [u8]>, usize);

    impl Read for Counted<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            let read = self.0.read(into)?;
            self.1 += read;
            Ok(read)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }

    #[test]
    fn a_large_executable_is_read_only_where_its_icon_is() {
        let mut pe = synthetic_pe(&[9, 8, 7], 32, 32);
        let whole = extract_pe_icon(&pe);
        pe.resize(8 << 20, 0);
        let mut file = Counted(std::io::Cursor::new(&pe), 0);
        assert_eq!(extract_pe_icon_from(&mut file), whole);
        assert!(file.1 < 64 << 10, "read {} bytes", file.1);
    }

    #[test]
    fn a_file_reads_as_its_bytes_do() {
        let pe = synthetic_pe(&[1, 2, 3], 16, 16);
        for len in 0..=pe.len() {
            let mut file = std::io::Cursor::new(&pe[..len]);
            assert_eq!(extract_pe_icon_from(&mut file), extract_pe_icon(&pe[..len]));
        }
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
}
