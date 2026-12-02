//! Windows PE resources without `llvm-rc`: reads the icon of a `Game.exe` and writes an icon
//! into the runtime executable (`RT_ICON` + `RT_GROUP_ICON`), for PE32 and PE32+ images. An
//! optional `RT_RCDATA` payload (the embedded `easywolf.toml`) goes in beside the icon, and
//! [`read_rcdata`] reads it back.
//!
//! The resource tree is read into a flat list, the icon types are replaced and the tree is
//! rebuilt, so other resources of the template (the application manifest, version info) are
//! kept. The result goes into the `.rsrc` section: resized in place when it is the last section,
//! overwritten in place when the new tree fits the old section, appended as a new `.rsrc`
//! section otherwise (the old one is renamed `.oldrsrc`).

use crate::error::{PackError, Reader, Result, align_up, to_u16, to_u32};
use crate::icon::{IcoEntry, build_ico, parse_ico};

const WHAT: &str = "PE image";
/// `RT_ICON` and `RT_GROUP_ICON` resource type ids.
pub const RT_ICON: u32 = 3;
/// See [`RT_ICON`].
pub const RT_GROUP_ICON: u32 = 14;
/// The `RT_RCDATA` resource type id: application-defined raw data.
pub const RT_RCDATA: u32 = 10;
/// The resource id of the embedded manifest (`easywolf.toml`) in the `RT_RCDATA` type.
pub const RCDATA_MANIFEST_ID: u16 = 1;
const LANG_EN_US: u32 = 0x0409;
const SUBDIRECTORY: u32 = 0x8000_0000;
const SECTION_HEADER_LEN: usize = 40;
/// `IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ`.
const RSRC_CHARACTERISTICS: u32 = 0x4000_0040;
const DIR_RESOURCE: usize = 2;
const DIR_SECURITY: usize = 4;
const MAX_RESOURCES: usize = 200_000;

#[derive(Clone, Debug)]
struct Section {
    header_at: usize,
    virtual_size: u32,
    virtual_address: u32,
    raw_size: u32,
    raw_pointer: u32,
}

impl Section {
    fn extent(&self) -> u32 {
        self.virtual_size.max(self.raw_size)
    }
}

/// The parts of a PE image the resource code needs.
#[derive(Debug)]
struct PeImage<'a> {
    bytes: &'a [u8],
    coff: usize,
    optional: usize,
    directories: usize,
    directory_count: usize,
    declared_directories: usize,
    sections: Vec<Section>,
    section_table_end: usize,
    section_alignment: u32,
    file_alignment: u32,
    size_of_headers: u32,
}

impl<'a> PeImage<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        let reader = Reader::new(bytes, WHAT);
        if bytes.get(..2) != Some(b"MZ") {
            return Err(PackError::malformed(WHAT, "no MZ header"));
        }
        let pe = reader.usize32(0x3c)?;
        if reader.bytes(pe, 4)? != b"PE\0\0" {
            return Err(PackError::malformed(WHAT, "no PE signature"));
        }
        let coff = pe + 4;
        let section_count = usize::from(reader.u16(coff + 2)?);
        let optional_size = usize::from(reader.u16(coff + 16)?);
        let optional = coff + 20;
        let (directories, count_at) = match reader.u16(optional)? {
            0x10b => (optional + 96, optional + 92),
            0x20b => (optional + 112, optional + 108),
            other => {
                return Err(PackError::malformed(
                    WHAT,
                    format!("unknown optional header magic {other:#x}"),
                ));
            }
        };
        // Readable directories: those the optional header has room for. Some tool-made images
        // declare fewer (even none); `declared_directories` is what a loader would honour.
        let declared_directories = reader.usize32(count_at)?.min(16);
        let directory_count = ((optional + optional_size).saturating_sub(directories) / 8).min(16);
        let section_alignment = reader.u32(optional + 32)?;
        let file_alignment = reader.u32(optional + 36)?;
        if section_count > 96 {
            return Err(PackError::malformed(WHAT, "implausible section count"));
        }
        let first = optional + optional_size;
        let mut sections = Vec::with_capacity(section_count);
        for index in 0..section_count {
            let at = first + index * SECTION_HEADER_LEN;
            sections.push(Section {
                header_at: at,
                virtual_size: reader.u32(at + 8)?,
                virtual_address: reader.u32(at + 12)?,
                raw_size: reader.u32(at + 16)?,
                raw_pointer: reader.u32(at + 20)?,
            });
        }
        Ok(Self {
            bytes,
            coff,
            optional,
            directories,
            directory_count,
            declared_directories,
            sections,
            section_table_end: first + section_count * SECTION_HEADER_LEN,
            section_alignment,
            file_alignment,
            size_of_headers: reader.u32(optional + 60)?,
        })
    }

    fn reader(&self) -> Reader<'a> {
        Reader::new(self.bytes, WHAT)
    }

    /// `(rva, size)` of data directory `index`; zero when the image has fewer directories.
    fn directory(&self, index: usize) -> Result<(u32, u32)> {
        if index >= self.directory_count {
            return Ok((0, 0));
        }
        let at = self.directories + index * 8;
        Ok((self.reader().u32(at)?, self.reader().u32(at + 4)?))
    }

    fn file_offset(&self, rva: u32) -> Option<usize> {
        self.sections.iter().find_map(|section| {
            let delta = rva.checked_sub(section.virtual_address)?;
            (delta < section.extent())
                .then(|| usize::try_from(section.raw_pointer.checked_add(delta)?).ok())?
        })
    }

    /// The section that holds the resource directory.
    fn resource_section(&self) -> Result<Option<usize>> {
        let (rva, size) = self.directory(DIR_RESOURCE)?;
        if rva == 0 || size == 0 {
            return Ok(None);
        }
        Ok(self.sections.iter().position(|section| {
            rva >= section.virtual_address && rva - section.virtual_address < section.extent()
        }))
    }

    /// Every resource of the image, flat. Empty for an image with none.
    fn resources(&self) -> Result<Vec<Resource>> {
        let (rva, size) = self.directory(DIR_RESOURCE)?;
        if rva == 0 || size == 0 {
            return Ok(Vec::new());
        }
        let root = self.file_offset(rva).ok_or_else(|| {
            PackError::malformed(WHAT, "resource directory is outside every section")
        })?;
        let walker = Walker { image: self, root };
        let mut out = Vec::new();
        for (ty, ty_target) in walker.entries(0)? {
            for (name, name_target) in walker.subdirectory(ty_target)? {
                walker.push_languages((&ty, &name), name_target, &mut out)?;
            }
        }
        Ok(out)
    }
}

struct Walker<'a, 'b> {
    image: &'b PeImage<'a>,
    root: usize,
}

impl Walker<'_, '_> {
    fn key(&self, word: u32) -> Result<Key> {
        let reader = self.image.reader();
        if word & SUBDIRECTORY == 0 {
            return Ok(Key::Id(word));
        }
        let at = self.root + (word & !SUBDIRECTORY) as usize;
        let len = usize::from(reader.u16(at)?);
        let raw = reader.bytes(at + 2, len * 2)?;
        Ok(Key::Name(
            (0..raw.len() / 2)
                .map(|index| u16::from_le_bytes([raw[2 * index], raw[2 * index + 1]]))
                .collect(),
        ))
    }

    /// The `(key, target)` entries of the directory at `offset` from the root.
    fn entries(&self, offset: u32) -> Result<Vec<(Key, u32)>> {
        let reader = self.image.reader();
        let at = self.root + offset as usize;
        let count = usize::from(reader.u16(at + 12)?) + usize::from(reader.u16(at + 14)?);
        let mut out = Vec::with_capacity(count);
        for index in 0..count {
            let entry = at + 16 + index * 8;
            out.push((self.key(reader.u32(entry)?)?, reader.u32(entry + 4)?));
        }
        Ok(out)
    }

    fn subdirectory(&self, target: u32) -> Result<Vec<(Key, u32)>> {
        if target & SUBDIRECTORY == 0 {
            return Err(PackError::Unsupported(
                "resource tree shallower than three levels".into(),
            ));
        }
        self.entries(target & !SUBDIRECTORY)
    }

    /// Pushes onto `out` the resources of every language under the name directory `target` of
    /// the type and name `(ty, name)`: a third level of directories is refused, and so is a tree
    /// of more than [`MAX_RESOURCES`] resources.
    fn push_languages(
        &self,
        (ty, name): (&Key, &Key),
        target: u32,
        out: &mut Vec<Resource>,
    ) -> Result<()> {
        for (lang, lang_target) in self.subdirectory(target)? {
            if lang_target & SUBDIRECTORY != 0 {
                return Err(PackError::Unsupported(
                    "resource tree deeper than three levels".into(),
                ));
            }
            out.push(self.leaf(ty.clone(), name.clone(), lang, lang_target)?);
            if out.len() > MAX_RESOURCES {
                return Err(PackError::malformed(WHAT, "too many resources"));
            }
        }
        Ok(())
    }

    fn leaf(&self, ty: Key, name: Key, lang: Key, target: u32) -> Result<Resource> {
        let reader = self.image.reader();
        let at = self.root + target as usize;
        let rva = reader.u32(at)?;
        let size = reader.usize32(at + 4)?;
        let code_page = reader.u32(at + 8)?;
        let offset = self
            .image
            .file_offset(rva)
            .ok_or_else(|| PackError::malformed(WHAT, "resource data is outside every section"))?;
        Ok(Resource {
            ty,
            name,
            lang,
            code_page,
            data: reader.bytes(offset, size)?.to_vec(),
        })
    }
}

/// A resource id or name. Names order before ids, as in a resource directory.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Name(Vec<u16>),
    Id(u32),
}

#[derive(Clone, Debug)]
struct Resource {
    ty: Key,
    name: Key,
    lang: Key,
    code_page: u32,
    data: Vec<u8>,
}

fn put_u16(out: &mut [u8], at: usize, value: u16) {
    out[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn directory_len(entries: usize) -> usize {
    16 + 8 * entries
}

/// Writes the directory at `at` listing `entries` (sorted: names first). Names go to `strings`,
/// which will start at `strings_start` of the section.
fn write_directory(
    out: &mut [u8],
    strings: &mut Vec<u8>,
    strings_start: usize,
    at: usize,
    entries: &[(&Key, u32)],
) -> Result<()> {
    let named = entries
        .iter()
        .filter(|(key, _)| matches!(key, Key::Name(_)))
        .count();
    put_u16(out, at + 12, to_u16(named, "named resources")?);
    put_u16(out, at + 14, to_u16(entries.len() - named, "resource ids")?);
    for (index, (key, target)) in entries.iter().enumerate() {
        let word = match key {
            Key::Id(id) if id & SUBDIRECTORY == 0 => *id,
            Key::Id(id) => {
                return Err(PackError::malformed(
                    WHAT,
                    format!("resource id {id:#x} is too large"),
                ));
            }
            Key::Name(units) => {
                let offset = to_u32(strings_start + strings.len(), "resource names")?;
                strings.extend_from_slice(&to_u16(units.len(), "resource name")?.to_le_bytes());
                for unit in units {
                    strings.extend_from_slice(&unit.to_le_bytes());
                }
                SUBDIRECTORY | offset
            }
        };
        put_u32(out, at + 16 + index * 8, word);
        put_u32(out, at + 16 + index * 8 + 4, *target);
    }
    Ok(())
}

/// Serialises `resources` as a `.rsrc` section that will sit at `rva`.
fn build_tree(resources: &[Resource], rva: u32) -> Result<Vec<u8>> {
    let mut sorted: Vec<&Resource> = resources.iter().collect();
    sorted.sort_by(|a, b| (&a.ty, &a.name, &a.lang).cmp(&(&b.ty, &b.name, &b.lang)));

    // Types -> names -> languages, the last as indices into `sorted`.
    type Names<'r> = Vec<(&'r Key, Vec<usize>)>;
    let mut types: Vec<(&Key, Names<'_>)> = Vec::new();
    for (index, resource) in sorted.iter().enumerate() {
        if types.last().is_none_or(|(ty, _)| **ty != resource.ty) {
            types.push((&resource.ty, Vec::new()));
        }
        if let Some((_, names)) = types.last_mut() {
            if names.last().is_none_or(|(name, _)| **name != resource.name) {
                names.push((&resource.name, Vec::new()));
            }
            if let Some((_, langs)) = names.last_mut() {
                langs.push(index);
            }
        }
    }

    // Layout: root, type directories, name directories, data entries, name strings, payloads.
    let mut cursor = directory_len(types.len());
    let mut type_dirs = Vec::with_capacity(types.len());
    for (_, names) in &types {
        type_dirs.push(cursor);
        cursor += directory_len(names.len());
    }
    let mut name_dirs: Vec<Vec<usize>> = Vec::with_capacity(types.len());
    for (_, names) in &types {
        let mut dirs = Vec::with_capacity(names.len());
        for (_, langs) in names {
            dirs.push(cursor);
            cursor += directory_len(langs.len());
        }
        name_dirs.push(dirs);
    }
    let data_entries = cursor;
    let strings_start = cursor + 16 * sorted.len();
    let mut out = vec![0u8; strings_start];
    let mut strings = Vec::new();

    let root: Vec<(&Key, u32)> = types
        .iter()
        .zip(&type_dirs)
        .map(|((key, _), at)| Ok((*key, SUBDIRECTORY | to_u32(*at, "resource tree")?)))
        .collect::<Result<_>>()?;
    write_directory(&mut out, &mut strings, strings_start, 0, &root)?;
    for (t, (_, names)) in types.iter().enumerate() {
        let entries: Vec<(&Key, u32)> = names
            .iter()
            .zip(&name_dirs[t])
            .map(|((key, _), at)| Ok((*key, SUBDIRECTORY | to_u32(*at, "resource tree")?)))
            .collect::<Result<_>>()?;
        write_directory(
            &mut out,
            &mut strings,
            strings_start,
            type_dirs[t],
            &entries,
        )?;
        for (n, (_, langs)) in names.iter().enumerate() {
            let entries: Vec<(&Key, u32)> = langs
                .iter()
                .map(|&index| {
                    Ok((
                        &sorted[index].lang,
                        to_u32(data_entries + 16 * index, "resource tree")?,
                    ))
                })
                .collect::<Result<_>>()?;
            write_directory(
                &mut out,
                &mut strings,
                strings_start,
                name_dirs[t][n],
                &entries,
            )?;
        }
    }

    out.extend_from_slice(&strings);
    out.resize(align_up(out.len(), 4), 0);
    for (index, resource) in sorted.iter().enumerate() {
        let at = out.len();
        out.extend_from_slice(&resource.data);
        out.resize(align_up(out.len(), 4), 0);
        let entry = data_entries + 16 * index;
        put_u32(
            &mut out,
            entry,
            to_u32(at, "resource data")?
                .checked_add(rva)
                .ok_or_else(|| {
                    PackError::Unsupported("resource section address overflow".into())
                })?,
        );
        put_u32(
            &mut out,
            entry + 4,
            to_u32(resource.data.len(), "resource data")?,
        );
        put_u32(&mut out, entry + 8, resource.code_page);
    }
    Ok(out)
}

/// The `RT_ICON` resources and the `RT_GROUP_ICON` resource that make `entries` an icon.
fn icon_resources(entries: &[IcoEntry]) -> Result<Vec<Resource>> {
    let mut group = vec![0, 0, 1, 0];
    group.extend_from_slice(&to_u16(entries.len(), "icon images")?.to_le_bytes());
    let mut out = Vec::with_capacity(entries.len() + 1);
    for (index, entry) in entries.iter().enumerate() {
        let id = to_u16(index + 1, "icon images")?;
        group.extend_from_slice(&[entry.width, entry.height, entry.colors, 0]);
        group.extend_from_slice(&entry.planes.max(1).to_le_bytes());
        group.extend_from_slice(
            &if entry.bit_count == 0 {
                32
            } else {
                entry.bit_count
            }
            .to_le_bytes(),
        );
        group.extend_from_slice(&to_u32(entry.data.len(), "icon image")?.to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
        out.push(Resource {
            ty: Key::Id(RT_ICON),
            name: Key::Id(u32::from(id)),
            lang: Key::Id(LANG_EN_US),
            code_page: 0,
            data: entry.data.clone(),
        });
    }
    out.push(Resource {
        ty: Key::Id(RT_GROUP_ICON),
        name: Key::Id(1),
        lang: Key::Id(LANG_EN_US),
        code_page: 0,
        data: group,
    });
    Ok(out)
}

/// The images of the first icon group (`RT_GROUP_ICON`) of a PE image, all sizes. `None` when
/// the image has no icon group or none of its images is present.
///
/// # Errors
/// [`PackError::Malformed`] / [`PackError::Unsupported`] for a PE image that cannot be walked.
pub fn extract_icon_entries(pe: &[u8]) -> Result<Option<Vec<IcoEntry>>> {
    let image = PeImage::parse(pe)?;
    let resources = image.resources()?;
    let mut groups: Vec<&Resource> = resources
        .iter()
        .filter(|r| r.ty == Key::Id(RT_GROUP_ICON))
        .collect();
    groups.sort_by(|a, b| (&a.name, &a.lang).cmp(&(&b.name, &b.lang)));
    let Some(group) = groups.first() else {
        return Ok(None);
    };
    let reader = Reader::new(&group.data, "icon group resource");
    let count = usize::from(reader.u16(4)?);
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 6 + index * 14;
        let id = u32::from(reader.u16(at + 12)?);
        let Some(icon) = resources
            .iter()
            .find(|r| r.ty == Key::Id(RT_ICON) && r.name == Key::Id(id))
        else {
            continue;
        };
        entries.push(IcoEntry {
            width: reader.u8(at)?,
            height: reader.u8(at + 1)?,
            colors: reader.u8(at + 2)?,
            planes: reader.u16(at + 4)?,
            bit_count: reader.u16(at + 6)?,
            data: icon.data.clone(),
        });
    }
    Ok((!entries.is_empty()).then_some(entries))
}

/// The first icon group of a PE image as an `.ico` file holding every size, `None` without one.
///
/// # Errors
/// As [`extract_icon_entries`].
pub fn extract_ico(pe: &[u8]) -> Result<Option<Vec<u8>>> {
    extract_icon_entries(pe)?
        .map(|entries| build_ico(&entries))
        .transpose()
}

/// The PE checksum of `bytes`, the 4 bytes of the checksum field at `field` left out.
fn pe_checksum(bytes: &[u8], field: usize) -> u32 {
    let mut sum: u32 = 0;
    for (index, pair) in bytes.chunks(2).enumerate() {
        let at = index * 2;
        if at == field || at == field + 2 {
            continue;
        }
        let word = u32::from(pair[0]) | pair.get(1).map_or(0, |high| u32::from(*high) << 8);
        sum += word;
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum = (sum & 0xffff) + (sum >> 16);
    sum.wrapping_add(u32::try_from(bytes.len()).unwrap_or(u32::MAX))
}

/// The first resource of type `RT_RCDATA` and id `id` of a PE image (any language), `None` when
/// the image has none, has no resources, or cannot be walked. Reads PE32 and PE32+ images.
#[must_use]
pub fn read_rcdata(pe_bytes: &[u8], id: u16) -> Option<Vec<u8>> {
    let image = PeImage::parse(pe_bytes).ok()?;
    let mut found: Vec<Resource> = image
        .resources()
        .ok()?
        .into_iter()
        .filter(|r| r.ty == Key::Id(RT_RCDATA) && r.name == Key::Id(u32::from(id)))
        .collect();
    found.sort_by(|a, b| a.lang.cmp(&b.lang));
    found.into_iter().next().map(|r| r.data)
}

/// Returns `pe` with `ico` as its icon (`RT_ICON` ids `1..=N` and `RT_GROUP_ICON` id `1`, language
/// `0x0409`). Other resources of the image are kept; an existing icon is replaced.
///
/// # Errors
/// [`PackError::Malformed`] for a PE image that cannot be read, [`PackError::Unsupported`] when
/// the section table has no room for a new section, and [`PackError::Image`] for an empty icon.
pub fn inject_icon(pe: &[u8], ico: &[u8]) -> Result<Vec<u8>> {
    inject_resources(pe, ico, None)
}

/// [`inject_icon`], and `rcdata` as the `RT_RCDATA` resource [`RCDATA_MANIFEST_ID`] (language
/// `0x0409`) when it is `Some`. An earlier resource of that type and id is replaced either way, so
/// that a run without a payload never leaves a stale one in the image.
///
/// # Errors
/// As [`inject_icon`].
pub fn inject_resources(pe: &[u8], ico: &[u8], rcdata: Option<&[u8]>) -> Result<Vec<u8>> {
    let entries = parse_ico(ico)?;
    if entries.is_empty() {
        return Err(PackError::Image("the icon file holds no image".into()));
    }
    let image = PeImage::parse(pe)?;
    if image.declared_directories <= DIR_RESOURCE {
        return Err(PackError::Unsupported(
            "PE image without a resource data directory".into(),
        ));
    }
    if image.section_alignment == 0 || image.file_alignment == 0 {
        return Err(PackError::malformed(WHAT, "zero section or file alignment"));
    }
    let mut resources = image.resources()?;
    resources.retain(|r| {
        r.ty != Key::Id(RT_ICON)
            && r.ty != Key::Id(RT_GROUP_ICON)
            && !(r.ty == Key::Id(RT_RCDATA) && r.name == Key::Id(u32::from(RCDATA_MANIFEST_ID)))
    });
    resources.extend(icon_resources(&entries)?);
    if let Some(payload) = rcdata {
        resources.push(Resource {
            ty: Key::Id(RT_RCDATA),
            name: Key::Id(u32::from(RCDATA_MANIFEST_ID)),
            lang: Key::Id(LANG_EN_US),
            code_page: 0,
            data: payload.to_vec(),
        });
    }
    let length = build_tree(&resources, 0)?.len();

    let content_end = image
        .sections
        .iter()
        .filter(|s| s.raw_size != 0)
        .map(|s| s.raw_pointer as usize + s.raw_size as usize)
        .max()
        .unwrap_or(image.size_of_headers as usize)
        .min(pe.len());
    // An attribute certificate would be invalid after the change: it and what follows go.
    let (certificate, _) = image.directory(DIR_SECURITY)?;
    let tail_end = match certificate as usize {
        0 => pe.len(),
        at if at < content_end => {
            return Err(PackError::Unsupported(
                "certificate inside the sections".into(),
            ));
        }
        at => at.min(pe.len()),
    };
    let tail = pe
        .get(content_end..tail_end.max(content_end))
        .unwrap_or_default();

    let plan = RsrcPlan {
        pe,
        image: &image,
        resources: &resources,
        content_end,
        tail_end,
        tail,
    };
    let existing = image.resource_section()?;
    let last_by_address = image
        .sections
        .iter()
        .enumerate()
        .max_by_key(|(_, s)| s.virtual_address)
        .map(|(i, _)| i);
    let last_in_file = image
        .sections
        .iter()
        .enumerate()
        .max_by_key(|(_, s)| s.raw_pointer)
        .map(|(i, _)| i);
    let rewritten = match existing {
        Some(index) if Some(index) == last_by_address && Some(index) == last_in_file => {
            plan.resize_last(index)?
        }
        Some(index)
            if length <= image.sections[index].raw_size as usize
                && length
                    <= align_up(
                        image.sections[index].virtual_size as usize,
                        plan.section_alignment(),
                    ) =>
        {
            plan.rewrite_in_place(index)?
        }
        _ => plan.append_section(existing)?,
    };
    finish_headers(&image, rewritten)
}

/// What [`inject_icon`] rewrites: the image, its resources, where the content ends, where
/// the tail (what follows the sections, a certificate left out) ends, and the tail.
struct RsrcPlan<'a> {
    pe: &'a [u8],
    image: &'a PeImage<'a>,
    resources: &'a [Resource],
    content_end: usize,
    tail_end: usize,
    tail: &'a [u8],
}

/// The image with its new resource tree, before the headers are patched.
struct Rewritten {
    out: Vec<u8>,
    rsrc_rva: u32,
    rsrc_len: usize,
    /// The new `SizeOfImage`, 0 to keep it.
    virtual_end: usize,
    headers: SectionPatch,
}

/// How the section table changes.
enum SectionPatch {
    /// The resource section at header offset `at` takes new sizes.
    Resize {
        at: usize,
        virtual_size: u32,
        raw_size: u32,
    },
    /// A new section header goes after the last one; the old resource section, if any, is
    /// renamed `.oldrsrc`.
    Append {
        header: [u8; SECTION_HEADER_LEN],
        rename_old: Option<usize>,
        appended_raw: usize,
    },
}

impl RsrcPlan<'_> {
    fn section_alignment(&self) -> usize {
        self.image.section_alignment as usize
    }

    fn file_alignment(&self) -> usize {
        self.image.file_alignment as usize
    }

    /// The resource section ends the image: it is resized.
    fn resize_last(&self, index: usize) -> Result<Rewritten> {
        let section = &self.image.sections[index];
        let data = build_tree(self.resources, section.virtual_address)?;
        let raw_size = align_up(data.len(), self.file_alignment());
        let start = section.raw_pointer as usize;
        if start > self.content_end {
            return Err(PackError::malformed(
                WHAT,
                "resource section starts after the file's content",
            ));
        }
        let mut out = self.pe[..start].to_vec();
        out.extend_from_slice(&data);
        out.resize(start + raw_size, 0);
        out.extend_from_slice(self.tail);
        let rsrc_rva = section.virtual_address;
        Ok(Rewritten {
            out,
            rsrc_rva,
            rsrc_len: data.len(),
            virtual_end: align_up(rsrc_rva as usize + data.len(), self.section_alignment()),
            headers: SectionPatch::Resize {
                at: section.header_at,
                virtual_size: to_u32(data.len(), "resources")?,
                raw_size: to_u32(raw_size, "resources")?,
            },
        })
    }

    /// The new tree fits where the old one was.
    fn rewrite_in_place(&self, index: usize) -> Result<Rewritten> {
        let section = &self.image.sections[index];
        let data = build_tree(self.resources, section.virtual_address)?;
        let start = section.raw_pointer as usize;
        let end = start + section.raw_size as usize;
        if end > self.pe.len() {
            return Err(PackError::malformed(
                WHAT,
                "resource section runs past the file",
            ));
        }
        let mut out = self.pe.to_vec();
        out[start..end].fill(0);
        out[start..start + data.len()].copy_from_slice(&data);
        out.truncate(self.tail_end.max(self.content_end));
        Ok(Rewritten {
            out,
            rsrc_rva: section.virtual_address,
            rsrc_len: data.len(),
            virtual_end: 0,
            headers: SectionPatch::Resize {
                at: section.header_at,
                virtual_size: to_u32(data.len(), "resources")?,
                raw_size: section.raw_size,
            },
        })
    }

    /// A new section after the last one; `existing` is the old resource section.
    fn append_section(&self, existing: Option<usize>) -> Result<Rewritten> {
        let image = self.image;
        let first_raw = image
            .sections
            .iter()
            .filter(|s| s.raw_size != 0)
            .map(|s| s.raw_pointer)
            .min()
            .unwrap_or(image.size_of_headers);
        let room = image.size_of_headers.min(first_raw) as usize;
        if image.section_table_end + SECTION_HEADER_LEN > room {
            return Err(PackError::Unsupported(
                "no room for a new section header: the PE header padding is exhausted".into(),
            ));
        }
        let new_rva = align_up(
            image
                .sections
                .iter()
                .map(|s| s.virtual_address as usize + s.extent() as usize)
                .max()
                .unwrap_or(image.size_of_headers as usize),
            self.section_alignment(),
        );
        let new_rva32 = to_u32(new_rva, "image")?;
        let data = build_tree(self.resources, new_rva32)?;
        let raw_size = align_up(data.len(), self.file_alignment());
        let raw_pointer = align_up(self.content_end, self.file_alignment());
        let mut out = self.pe[..self.content_end].to_vec();
        out.resize(raw_pointer, 0);
        out.extend_from_slice(&data);
        out.resize(raw_pointer + raw_size, 0);
        out.extend_from_slice(self.tail);
        let mut header = [0u8; SECTION_HEADER_LEN];
        header[..5].copy_from_slice(b".rsrc");
        header[8..12].copy_from_slice(&to_u32(data.len(), "resources")?.to_le_bytes());
        header[12..16].copy_from_slice(&new_rva32.to_le_bytes());
        header[16..20].copy_from_slice(&to_u32(raw_size, "resources")?.to_le_bytes());
        header[20..24].copy_from_slice(&to_u32(raw_pointer, "resources")?.to_le_bytes());
        header[36..40].copy_from_slice(&RSRC_CHARACTERISTICS.to_le_bytes());
        Ok(Rewritten {
            out,
            rsrc_rva: new_rva32,
            rsrc_len: data.len(),
            virtual_end: align_up(new_rva + data.len(), self.section_alignment()),
            headers: SectionPatch::Append {
                header,
                rename_old: existing,
                appended_raw: raw_size,
            },
        })
    }
}

/// Patches the headers of the rewritten image: the section table, `SizeOfImage`, the
/// resource directory, the certificate directory (cleared) and the checksum (when set).
fn finish_headers(image: &PeImage<'_>, rewritten: Rewritten) -> Result<Vec<u8>> {
    let Rewritten {
        mut out,
        rsrc_rva,
        rsrc_len,
        virtual_end,
        headers,
    } = rewritten;
    match headers {
        SectionPatch::Append {
            header,
            rename_old,
            appended_raw,
        } => {
            let at = image.section_table_end;
            out[at..at + SECTION_HEADER_LEN].copy_from_slice(&header);
            let count = u16::try_from(image.sections.len() + 1)
                .map_err(|_| PackError::Unsupported("too many sections".into()))?;
            put_u16(&mut out, image.coff + 2, count);
            if let Some(old) = rename_old {
                let at = image.sections[old].header_at;
                out[at..at + 8].copy_from_slice(b".oldrsrc");
            }
            // SizeOfInitializedData grows by the new section.
            let at = image.optional + 8;
            let grown = image
                .reader()
                .u32(at)?
                .saturating_add(to_u32(appended_raw, "resources")?);
            put_u32(&mut out, at, grown);
        }
        SectionPatch::Resize {
            at,
            virtual_size,
            raw_size,
        } => {
            put_u32(&mut out, at + 8, virtual_size);
            put_u32(&mut out, at + 16, raw_size);
        }
    }
    if virtual_end != 0 {
        put_u32(&mut out, image.optional + 56, to_u32(virtual_end, "image")?);
    }
    let directory = image.directories + DIR_RESOURCE * 8;
    put_u32(&mut out, directory, rsrc_rva);
    put_u32(&mut out, directory + 4, to_u32(rsrc_len, "resources")?);
    if image.directory_count > DIR_SECURITY {
        let at = image.directories + DIR_SECURITY * 8;
        out[at..at + 8].fill(0);
    }
    let checksum_at = image.optional + 64;
    if image.reader().u32(checksum_at)? != 0 {
        put_u32(&mut out, checksum_at, 0);
        let sum = pe_checksum(&out, checksum_at);
        put_u32(&mut out, checksum_at, sum);
    }
    Ok(out)
}

/// A tiny PE image without resources, for the tests of the modules above this one.
#[cfg(test)]
pub(crate) fn minimal_pe(plus: bool) -> Vec<u8> {
    tests::make_pe(plus, vec![(".text", tests::Body::Raw(vec![0x90; 600]))], 0)
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)] // the synthetic images are tiny
mod tests {
    use super::*;
    use crate::icon::{encode_png, generic_icon};

    pub(super) enum Body {
        Raw(Vec<u8>),
        Rsrc(Vec<Resource>),
    }

    fn manifest() -> Resource {
        Resource {
            ty: Key::Id(24),
            name: Key::Id(1),
            lang: Key::Id(0),
            code_page: 0,
            data: b"<assembly/>".to_vec(),
        }
    }

    fn named_resource() -> Resource {
        Resource {
            ty: Key::Name("CUSTOM".encode_utf16().collect()),
            name: Key::Name("DATA".encode_utf16().collect()),
            lang: Key::Id(0x409),
            code_page: 1252,
            data: vec![7; 5],
        }
    }

    fn old_icon() -> Vec<Resource> {
        let old = IcoEntry {
            width: 16,
            height: 16,
            colors: 0,
            planes: 1,
            bit_count: 32,
            data: vec![0xaa; 100],
        };
        icon_resources(&[old]).unwrap()
    }

    /// A PE image with the given sections (`.text`-like raw data or a resource tree).
    pub(super) fn make_pe(plus: bool, sections: Vec<(&str, Body)>, checksum: u32) -> Vec<u8> {
        let (opt_len, dirs_at) = if plus {
            (240usize, 112usize)
        } else {
            (224, 96)
        };
        let mut pe = vec![0u8; 0x40];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x40;
        pe.extend_from_slice(b"PE\0\0");
        let mut coff = [0u8; 20];
        coff[2..4].copy_from_slice(&(sections.len() as u16).to_le_bytes());
        coff[16..18].copy_from_slice(&(opt_len as u16).to_le_bytes());
        pe.extend_from_slice(&coff);
        let optional_at = pe.len();
        pe.extend_from_slice(&vec![0u8; opt_len]);
        put_u16(&mut pe, optional_at, if plus { 0x20b } else { 0x10b });
        put_u32(&mut pe, optional_at + 32, 0x1000);
        put_u32(&mut pe, optional_at + 36, 0x200);
        put_u32(&mut pe, optional_at + 60, 0x200);
        put_u32(&mut pe, optional_at + 64, checksum);
        put_u32(&mut pe, optional_at + dirs_at - 4, 16);
        let table = pe.len();
        let mut raw_pointer = 0x200usize;
        let mut headers = Vec::new();
        let mut payloads = Vec::new();
        let mut image_end = 0x1000usize;
        for (index, (name, body)) in sections.iter().enumerate() {
            let va = 0x1000 * (index + 1);
            let data = match body {
                Body::Raw(data) => data.clone(),
                Body::Rsrc(resources) => {
                    put_u32(&mut pe, optional_at + dirs_at + 16, va as u32);
                    let tree = build_tree(resources, va as u32).unwrap();
                    put_u32(&mut pe, optional_at + dirs_at + 20, tree.len() as u32);
                    tree
                }
            };
            let raw_size = align_up(data.len(), 0x200);
            let mut header = [0u8; 40];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
            header[12..16].copy_from_slice(&(va as u32).to_le_bytes());
            header[16..20].copy_from_slice(&(raw_size as u32).to_le_bytes());
            header[20..24].copy_from_slice(&(raw_pointer as u32).to_le_bytes());
            header[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
            headers.extend_from_slice(&header);
            let mut padded = data;
            padded.resize(raw_size, 0);
            payloads.push(padded);
            raw_pointer += raw_size;
            image_end = va + 0x1000;
        }
        put_u32(&mut pe, optional_at + 56, image_end as u32);
        pe.resize(table, 0);
        pe.extend_from_slice(&headers);
        assert!(pe.len() <= 0x200, "test headers must fit");
        pe.resize(0x200, 0);
        for payload in payloads {
            pe.extend_from_slice(&payload);
        }
        pe
    }

    fn test_ico() -> (Vec<u8>, Vec<IcoEntry>) {
        let big = encode_png(&generic_icon(64)).unwrap();
        let small = encode_png(&generic_icon(32)).unwrap();
        let entries = vec![
            IcoEntry {
                width: 32,
                height: 32,
                colors: 0,
                planes: 1,
                bit_count: 32,
                data: small,
            },
            IcoEntry {
                width: 64,
                height: 64,
                colors: 0,
                planes: 1,
                bit_count: 32,
                data: big,
            },
        ];
        (build_ico(&entries).unwrap(), entries)
    }

    fn assert_valid_and_icon<'a>(pe: &'a [u8], expected: &[IcoEntry]) -> PeImage<'a> {
        let image = PeImage::parse(pe).unwrap();
        let (rva, size) = image.directory(DIR_RESOURCE).unwrap();
        let section = &image.sections[image.resource_section().unwrap().unwrap()];
        assert_eq!(rva, section.virtual_address);
        assert_eq!(size, section.virtual_size);
        assert_eq!(section.virtual_address % image.section_alignment, 0);
        assert_eq!(section.raw_pointer % image.file_alignment, 0);
        assert_eq!(section.raw_size % image.file_alignment, 0);
        assert!(section.raw_size >= section.virtual_size);
        assert!(section.raw_pointer as usize + section.raw_size as usize <= pe.len());
        let top = image
            .sections
            .iter()
            .map(|s| s.virtual_address + s.extent())
            .max()
            .unwrap();
        let size_of_image = image.reader().u32(image.optional + 56).unwrap();
        assert_eq!(size_of_image % image.section_alignment, 0);
        assert!(size_of_image >= top);
        assert_eq!(extract_icon_entries(pe).unwrap().unwrap(), expected);
        image
    }

    #[test]
    fn adds_a_rsrc_section_to_pe32_and_pe32_plus() {
        let (ico, entries) = test_ico();
        for plus in [false, true] {
            let pe = make_pe(plus, vec![(".text", Body::Raw(vec![0x90; 600]))], 0);
            assert_eq!(extract_ico(&pe).unwrap(), None);
            let out = inject_icon(&pe, &ico).unwrap();
            let image = assert_valid_and_icon(&out, &entries);
            assert_eq!(image.sections.len(), 2);
            assert_eq!(&out[image.sections[1].header_at..][..5], b".rsrc");
            let characteristics = image
                .reader()
                .u32(image.sections[1].header_at + 36)
                .unwrap();
            assert_eq!(characteristics, 0x4000_0040);
            assert_eq!(image.sections[1].virtual_address, 0x2000);
            // The extracted .ico file is the injected one.
            assert_eq!(extract_ico(&out).unwrap().unwrap(), ico);
            // The old content is untouched.
            assert_eq!(&out[0x200..0x200 + 600], &pe[0x200..0x200 + 600]);
        }
    }

    #[test]
    fn replaces_the_last_rsrc_section_and_keeps_other_resources() {
        let (ico, entries) = test_ico();
        for plus in [false, true] {
            let mut resources = old_icon();
            resources.push(manifest());
            resources.push(named_resource());
            let pe = make_pe(
                plus,
                vec![
                    (".text", Body::Raw(vec![0x90; 300])),
                    (".rsrc", Body::Rsrc(resources)),
                ],
                0,
            );
            let out = inject_icon(&pe, &ico).unwrap();
            let image = assert_valid_and_icon(&out, &entries);
            assert_eq!(image.sections.len(), 2, "replaced in place, no new section");
            let kept = image.resources().unwrap();
            assert!(
                kept.iter()
                    .any(|r| r.ty == Key::Id(24) && r.data == b"<assembly/>")
            );
            let named = kept.iter().find(|r| matches!(r.ty, Key::Name(_))).unwrap();
            assert_eq!((named.code_page, named.data.clone()), (1252, vec![7; 5]));
            assert_eq!(
                kept.iter()
                    .filter(|r| r.ty == Key::Id(RT_GROUP_ICON))
                    .count(),
                1
            );
            assert_eq!(kept.iter().filter(|r| r.ty == Key::Id(RT_ICON)).count(), 2);
            // Injecting again gives the same image.
            assert_eq!(inject_icon(&out, &ico).unwrap(), out);
        }
    }

    #[test]
    fn a_middle_rsrc_section_is_overwritten_when_it_fits_and_superseded_when_not() {
        let (ico, entries) = test_ico();
        // A roomy middle section: the new tree fits, nothing is appended.
        let mut roomy = old_icon();
        roomy.push(Resource {
            data: vec![1; 3000],
            ..manifest()
        });
        let pe = make_pe(
            false,
            vec![
                (".text", Body::Raw(vec![0x90; 100])),
                (".rsrc", Body::Rsrc(roomy)),
                (".reloc", Body::Raw(vec![5; 64])),
            ],
            0,
        );
        let tiny_ico = {
            let one = IcoEntry {
                width: 16,
                height: 16,
                colors: 0,
                planes: 1,
                bit_count: 32,
                data: vec![0x42; 40],
            };
            build_ico(&[one]).unwrap()
        };
        let out = inject_icon(&pe, &tiny_ico).unwrap();
        let image = PeImage::parse(&out).unwrap();
        assert_eq!(image.sections.len(), 3);
        assert_eq!(
            extract_icon_entries(&out).unwrap().unwrap()[0].data,
            vec![0x42; 40]
        );

        // A tight middle section: a new section is appended and the old one renamed.
        let pe = make_pe(
            true,
            vec![
                (".text", Body::Raw(vec![0x90; 100])),
                (".rsrc", Body::Rsrc(vec![manifest()])),
                (".reloc", Body::Raw(vec![5; 64])),
            ],
            0,
        );
        let out = inject_icon(&pe, &ico).unwrap();
        let image = assert_valid_and_icon(&out, &entries);
        assert_eq!(image.sections.len(), 4);
        assert_eq!(&out[image.sections[1].header_at..][..8], b".oldrsrc");
        assert_eq!(&out[image.sections[3].header_at..][..5], b".rsrc");
        assert_eq!(image.sections[3].virtual_address, 0x4000);
        assert!(
            image
                .resources()
                .unwrap()
                .iter()
                .any(|r| r.ty == Key::Id(24))
        );
        // The .reloc payload did not move.
        assert_eq!(&out[0x600..0x640], &[5; 64]);
    }

    #[test]
    fn the_checksum_is_recomputed_only_when_there_was_one() {
        let (ico, _) = test_ico();
        let plain = make_pe(false, vec![(".text", Body::Raw(vec![1; 50]))], 0);
        let out = inject_icon(&plain, &ico).unwrap();
        let at = PeImage::parse(&out).unwrap().optional + 64;
        assert_eq!(Reader::new(&out, WHAT).u32(at).unwrap(), 0);

        let summed = make_pe(false, vec![(".text", Body::Raw(vec![1; 50]))], 0x1234);
        let out = inject_icon(&summed, &ico).unwrap();
        let stored = Reader::new(&out, WHAT).u32(at).unwrap();
        assert_ne!(stored, 0x1234);
        assert_eq!(stored, pe_checksum(&out, at));
    }

    #[test]
    fn exhausted_header_padding_fails_cleanly() {
        let (ico, _) = test_ico();
        let sections: Vec<(&str, Body)> = [".a", ".b", ".c", ".d", ".e"]
            .iter()
            .map(|n| (*n, Body::Raw(vec![1; 10])))
            .collect();
        let pe = make_pe(false, sections, 0);
        let error = inject_icon(&pe, &ico).unwrap_err();
        assert!(matches!(error, PackError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("no room"));
    }

    #[test]
    fn certificates_are_dropped_and_overlays_kept() {
        let (ico, entries) = test_ico();
        let mut pe = make_pe(false, vec![(".text", Body::Raw(vec![1; 50]))], 0);
        let overlay_at = pe.len();
        pe.extend_from_slice(b"OVERLAY!");
        let cert_at = pe.len();
        pe.extend_from_slice(&[0xcc; 16]);
        let optional = PeImage::parse(&pe).unwrap().optional;
        put_u32(&mut pe, optional + 96 + DIR_SECURITY * 8, cert_at as u32);
        put_u32(&mut pe, optional + 96 + DIR_SECURITY * 8 + 4, 16);
        let out = inject_icon(&pe, &ico).unwrap();
        let image = assert_valid_and_icon(&out, &entries);
        assert_eq!(image.directory(DIR_SECURITY).unwrap(), (0, 0));
        assert!(out.ends_with(b"OVERLAY!"));
        assert!(!out.windows(16).any(|w| w == [0xcc; 16]));
        let _ = overlay_at;
    }

    #[test]
    fn the_icon_of_the_parser_crates_fixture_is_found() {
        let pe = wolf_parsers::pe_icon::fixture::synthetic_pe(&[1, 2, 3, 4, 5], 32, 32);
        let entries = extract_icon_entries(&pe).unwrap().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].data, [1, 2, 3, 4, 5]);
        assert_eq!(entries[0].size(), (32, 32));
    }

    #[test]
    fn broken_images_are_errors_never_panics() {
        let (ico, _) = test_ico();
        let pe = make_pe(
            false,
            vec![
                (".text", Body::Raw(vec![1; 50])),
                (".rsrc", Body::Rsrc(old_icon())),
            ],
            0,
        );
        assert!(inject_icon(b"", &ico).is_err());
        assert!(inject_icon(b"MZ", &ico).is_err());
        assert!(inject_icon(&[0xff; 4096], &ico).is_err());
        assert!(inject_icon(&pe, b"not an icon").is_err());
        for len in 0..pe.len() {
            let _ = extract_icon_entries(&pe[..len]);
            let _ = inject_icon(&pe[..len], &ico);
        }
    }

    #[test]
    fn rcdata_round_trips_beside_the_icon_on_pe32_and_pe32_plus() {
        let (ico, entries) = test_ico();
        let payload = b"preset = \"commercial\"\n".to_vec();
        for plus in [false, true] {
            // Appended as a new section, then resized in place when the image already has one.
            let bare = make_pe(plus, vec![(".text", Body::Raw(vec![0x90; 300]))], 0);
            assert_eq!(read_rcdata(&bare, RCDATA_MANIFEST_ID), None);
            let out = inject_resources(&bare, &ico, Some(&payload)).unwrap();
            assert_valid_and_icon(&out, &entries);
            assert_eq!(read_rcdata(&out, 1), Some(payload.clone()));
            assert_eq!(read_rcdata(&out, 2), None, "another id is another resource");
            assert_eq!(extract_ico(&out).unwrap().unwrap(), ico);

            let again = inject_resources(&out, &ico, Some(b"kiosk")).unwrap();
            assert_eq!(read_rcdata(&again, 1), Some(b"kiosk".to_vec()));
            assert_valid_and_icon(&again, &entries);

            // No payload: the icon is replaced and a stale manifest does not survive.
            let cleared = inject_resources(&again, &ico, None).unwrap();
            assert_eq!(read_rcdata(&cleared, 1), None);
            assert_eq!(extract_ico(&cleared).unwrap().unwrap(), ico);
        }
    }

    #[test]
    fn rcdata_is_stored_between_the_icons_and_the_group_in_ascending_id_order() {
        let (ico, _) = test_ico();
        let mut resources = old_icon();
        resources.push(manifest());
        let pe = make_pe(
            false,
            vec![
                (".text", Body::Raw(vec![0x90; 300])),
                (".rsrc", Body::Rsrc(resources)),
            ],
            0,
        );
        let out = inject_resources(&pe, &ico, Some(b"data")).unwrap();
        let image = PeImage::parse(&out).unwrap();
        let root = image
            .file_offset(image.directory(DIR_RESOURCE).unwrap().0)
            .unwrap();
        let reader = image.reader();
        let count = usize::from(reader.u16(root + 14).unwrap());
        let ids: Vec<u32> = (0..count)
            .map(|index| reader.u32(root + 16 + index * 8).unwrap())
            .collect();
        assert_eq!(ids, [RT_ICON, RT_RCDATA, RT_GROUP_ICON, 24]);
        assert_eq!(read_rcdata(&out, 1), Some(b"data".to_vec()));
    }

    #[test]
    fn rcdata_ignores_other_types_and_survives_garbage() {
        let mut other = manifest();
        other.ty = Key::Id(RT_RCDATA + 1);
        other.name = Key::Id(1);
        let pe = make_pe(
            true,
            vec![
                (".text", Body::Raw(vec![1; 50])),
                (".rsrc", Body::Rsrc(vec![other])),
            ],
            0,
        );
        assert_eq!(read_rcdata(&pe, 1), None);
        assert_eq!(read_rcdata(b"", 1), None);
        assert_eq!(read_rcdata(&[0xff; 4096], 1), None);
        for len in 0..pe.len() {
            let _ = read_rcdata(&pe[..len], 1);
        }
    }
}
