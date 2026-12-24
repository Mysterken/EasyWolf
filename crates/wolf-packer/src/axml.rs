//! Android binary XML (`RES_XML_TYPE`, `0x0003`): a parser, a serialiser and the patches the
//! packer makes to `AndroidManifest.xml` without `aapt` or a rebuilt `resources.arsc`.
//!
//! The document is read into a model (string pool, resource map, node stream) and written back
//! with every chunk size, offset and alignment recomputed. String indices never move, so the
//! resource references in the rest of the APK stay valid; new strings are appended to the pool.

use crate::error::{PackError, Reader, Result, align_up, to_u32};

const WHAT: &str = "binary XML";
const RES_XML_TYPE: u16 = 0x0003;
const RES_STRING_POOL_TYPE: u16 = 0x0001;
const RES_XML_RESOURCE_MAP_TYPE: u16 = 0x0180;
const RES_XML_START_NAMESPACE: u16 = 0x0100;
const RES_XML_END_NAMESPACE: u16 = 0x0101;
const RES_XML_START_ELEMENT: u16 = 0x0102;
const RES_XML_END_ELEMENT: u16 = 0x0103;
const UTF8_FLAG: u32 = 1 << 8;
const NODE_HEADER_LEN: usize = 16;
const ATTRIBUTE_LEN: usize = 20;
const NONE: u32 = 0xffff_ffff;
const ATTRIBUTE_LEN_U16: u16 = 20;
const NODE_HEADER_LEN_U16: u16 = 16;

/// A parsed string pool: encoding, strings and the raw style table.
struct Pool {
    utf8: bool,
    strings: Vec<String>,
    style_offsets: Vec<u32>,
    style_data: Vec<u8>,
}

/// `Res_value` data types used by the patches.
pub const TYPE_REFERENCE: u8 = 0x01;
/// A string (the index is `data`, and the attribute's raw value too).
pub const TYPE_STRING: u8 = 0x03;
/// A decimal integer.
pub const TYPE_INT_DEC: u8 = 0x10;

/// The Android resource namespace.
pub const ANDROID_NS: &str = "http://schemas.android.com/apk/res/android";
/// `android:screenOrientation="sensorLandscape"`.
pub const SENSOR_LANDSCAPE: u32 = 6;
/// The storage permission a standalone game does not ask for.
pub const MANAGE_EXTERNAL_STORAGE: &str = "android.permission.MANAGE_EXTERNAL_STORAGE";
/// The network permission a game that never goes online can do without.
pub const INTERNET: &str = "android.permission.INTERNET";
/// The haptics permission a game with no vibration can do without.
pub const VIBRATE: &str = "android.permission.VIBRATE";
/// `android:versionCode` and its resource id (`R.attr.versionCode`).
const VERSION_CODE: (&str, u32) = ("versionCode", 0x0101_021b);
/// `android:versionName` and its resource id (`R.attr.versionName`).
const VERSION_NAME: (&str, u32) = ("versionName", 0x0101_021c);

/// One attribute of an element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// String index of the namespace URI, or `None`.
    pub namespace: Option<u32>,
    /// String index of the attribute name.
    pub name: u32,
    /// String index of the raw text value, or `None`.
    pub raw: Option<u32>,
    /// `Res_value` data type.
    pub data_type: u8,
    /// `Res_value` data.
    pub data: u32,
}

/// One chunk of the node stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    /// `xmlns:prefix="uri"` opens.
    StartNamespace {
        line: u32,
        comment: u32,
        prefix: u32,
        uri: u32,
    },
    /// The namespace closes.
    EndNamespace {
        line: u32,
        comment: u32,
        prefix: u32,
        uri: u32,
    },
    /// An element opens.
    StartElement {
        /// Source line (`0` when stripped).
        line: u32,
        /// Comment string index or `0xffffffff`.
        comment: u32,
        /// Namespace URI string index.
        namespace: Option<u32>,
        /// Element name string index.
        name: u32,
        /// Attributes, in the stored order.
        attributes: Vec<Attribute>,
        /// 1-based position of the `id` attribute, `0` for none.
        id_index: u16,
        /// 1-based position of the `class` attribute, `0` for none.
        class_index: u16,
        /// 1-based position of the `style` attribute, `0` for none.
        style_index: u16,
    },
    /// An element closes.
    EndElement {
        line: u32,
        comment: u32,
        namespace: Option<u32>,
        name: u32,
    },
    /// A chunk kept byte for byte (CDATA, unknown types).
    Raw(Vec<u8>),
}

/// A parsed binary XML document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Axml {
    utf8: bool,
    strings: Vec<String>,
    style_offsets: Vec<u32>,
    style_data: Vec<u8>,
    resource_map: Option<Vec<u32>>,
    nodes: Vec<Node>,
}

/// The value of an attribute, as [`Axml::elements`] reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// A string (raw text, or a `TYPE_STRING` value).
    Str(String),
    /// An integer or boolean (`data`).
    Int(u32),
    /// A resource reference (`@0x7f...`).
    Reference(u32),
    /// Any other typed value.
    Other(u8, u32),
}

/// An element with its attributes resolved to names, for inspection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    /// Element name.
    pub name: String,
    /// Nesting depth (the root is 0).
    pub depth: usize,
    /// `(name, value)` of every attribute; the name has no namespace prefix.
    pub attributes: Vec<(String, Value)>,
}

fn read_string_utf8(reader: &Reader<'_>, at: usize) -> Result<(String, usize)> {
    let mut pos = at;
    let next_len = |pos: &mut usize| -> Result<usize> {
        let first = usize::from(reader.u8(*pos)?);
        *pos += 1;
        if first & 0x80 == 0 {
            return Ok(first);
        }
        let second = usize::from(reader.u8(*pos)?);
        *pos += 1;
        Ok(((first & 0x7f) << 8) | second)
    };
    let _chars = next_len(&mut pos)?;
    let bytes = next_len(&mut pos)?;
    let raw = reader.bytes(pos, bytes)?;
    Ok((String::from_utf8_lossy(raw).into_owned(), pos + bytes))
}

fn read_string_utf16(reader: &Reader<'_>, at: usize) -> Result<(String, usize)> {
    let mut pos = at;
    let first = usize::from(reader.u16(pos)?);
    pos += 2;
    let len = if first & 0x8000 == 0 {
        first
    } else {
        let second = usize::from(reader.u16(pos)?);
        pos += 2;
        ((first & 0x7fff) << 16) | second
    };
    let raw = reader.bytes(
        pos,
        len.checked_mul(2)
            .ok_or_else(|| PackError::malformed(WHAT, "string length"))?,
    )?;
    let units: Vec<u16> = (0..raw.len() / 2)
        .map(|index| u16::from_le_bytes([raw[2 * index], raw[2 * index + 1]]))
        .collect();
    Ok((String::from_utf16_lossy(&units), pos + len * 2))
}

fn write_len8(out: &mut Vec<u8>, len: usize) -> Result<()> {
    if len > 0x7fff {
        return Err(PackError::Unsupported(
            "string longer than 32767 in a binary XML pool".into(),
        ));
    }
    if len > 0x7f {
        out.push(0x80 | u8::try_from(len >> 8).unwrap_or(0));
    }
    out.push(u8::try_from(len & 0xff).unwrap_or(0));
    Ok(())
}

fn encode_string(text: &str, utf8: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    if utf8 {
        write_len8(&mut out, text.encode_utf16().count())?;
        write_len8(&mut out, text.len())?;
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    } else {
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.len() > 0x7fff {
            out.extend_from_slice(
                &(0x8000 | u16::try_from(units.len() >> 16).unwrap_or(0)).to_le_bytes(),
            );
            out.extend_from_slice(
                &u16::try_from(units.len() & 0xffff)
                    .unwrap_or(0)
                    .to_le_bytes(),
            );
        } else {
            out.extend_from_slice(&u16::try_from(units.len()).unwrap_or(0).to_le_bytes());
        }
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    Ok(out)
}

fn optional(index: u32) -> Option<u32> {
    (index != NONE).then_some(index)
}

fn raw_index(index: Option<u32>) -> u32 {
    index.unwrap_or(NONE)
}

impl Axml {
    /// Parses a compiled `AndroidManifest.xml` (or any binary XML resource).
    ///
    /// # Errors
    /// [`PackError::Malformed`] for a truncated or inconsistent document.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let reader = Reader::new(bytes, WHAT);
        if reader.u16(0)? != RES_XML_TYPE {
            return Err(PackError::malformed(WHAT, "not a binary XML document"));
        }
        let header = usize::from(reader.u16(2)?);
        let total = reader.usize32(4)?.min(bytes.len());
        let mut at = header;
        let mut pool = None;
        let mut resource_map = None;
        let mut nodes = Vec::new();
        while at < total {
            let kind = reader.u16(at)?;
            let size = reader.usize32(at + 4)?;
            if size < 8 || at + size > total {
                return Err(PackError::malformed(
                    WHAT,
                    format!("chunk {kind:#x} at {at} has a bad size"),
                ));
            }
            let chunk = reader.bytes(at, size)?;
            let inner = Reader::new(chunk, WHAT);
            match kind {
                RES_STRING_POOL_TYPE if pool.is_none() => pool = Some(Self::parse_pool(&inner)?),
                RES_XML_RESOURCE_MAP_TYPE => {
                    let ids = (size - usize::from(inner.u16(2)?)) / 4;
                    let start = usize::from(inner.u16(2)?);
                    resource_map = Some(
                        (0..ids)
                            .map(|index| inner.u32(start + index * 4))
                            .collect::<Result<Vec<_>>>()?,
                    );
                }
                RES_XML_START_NAMESPACE | RES_XML_END_NAMESPACE => {
                    let (line, comment) = (inner.u32(8)?, inner.u32(12)?);
                    let (prefix, uri) = (inner.u32(16)?, inner.u32(20)?);
                    nodes.push(if kind == RES_XML_START_NAMESPACE {
                        Node::StartNamespace {
                            line,
                            comment,
                            prefix,
                            uri,
                        }
                    } else {
                        Node::EndNamespace {
                            line,
                            comment,
                            prefix,
                            uri,
                        }
                    });
                }
                RES_XML_START_ELEMENT => nodes.push(Self::parse_start(&inner)?),
                RES_XML_END_ELEMENT => nodes.push(Node::EndElement {
                    line: inner.u32(8)?,
                    comment: inner.u32(12)?,
                    namespace: optional(inner.u32(16)?),
                    name: inner.u32(20)?,
                }),
                _ => nodes.push(Node::Raw(chunk.to_vec())),
            }
            at += size;
        }
        let Pool {
            utf8,
            strings,
            style_offsets,
            style_data,
        } = pool.ok_or_else(|| PackError::malformed(WHAT, "no string pool"))?;
        Ok(Self {
            utf8,
            strings,
            style_offsets,
            style_data,
            resource_map,
            nodes,
        })
    }

    fn parse_pool(chunk: &Reader<'_>) -> Result<Pool> {
        let header = usize::from(chunk.u16(2)?);
        let count = chunk.usize32(8)?;
        let style_count = chunk.usize32(12)?;
        let flags = chunk.u32(16)?;
        let strings_start = chunk.usize32(20)?;
        let styles_start = chunk.usize32(24)?;
        let utf8 = flags & UTF8_FLAG != 0;
        if count > 1 << 20 || style_count > 1 << 20 {
            return Err(PackError::malformed(WHAT, "implausible string count"));
        }
        let mut strings = Vec::with_capacity(count);
        for index in 0..count {
            let offset = chunk.usize32(header + index * 4)?;
            let at = strings_start + offset;
            strings.push(
                if utf8 {
                    read_string_utf8(chunk, at)?
                } else {
                    read_string_utf16(chunk, at)?
                }
                .0,
            );
        }
        let style_offsets = (0..style_count)
            .map(|index| chunk.u32(header + (count + index) * 4))
            .collect::<Result<Vec<_>>>()?;
        let style_data = if style_count > 0 && styles_start != 0 {
            chunk
                .bytes(styles_start, chunk.bytes.len().saturating_sub(styles_start))?
                .to_vec()
        } else {
            Vec::new()
        };
        Ok(Pool {
            utf8,
            strings,
            style_offsets,
            style_data,
        })
    }

    fn parse_start(chunk: &Reader<'_>) -> Result<Node> {
        let base = NODE_HEADER_LEN;
        let attribute_start = usize::from(chunk.u16(base + 8)?);
        let attribute_size = usize::from(chunk.u16(base + 10)?);
        let count = usize::from(chunk.u16(base + 12)?);
        if attribute_size != ATTRIBUTE_LEN {
            return Err(PackError::Unsupported(format!(
                "attribute record of {attribute_size} bytes"
            )));
        }
        let mut attributes = Vec::with_capacity(count);
        for index in 0..count {
            let at = base + attribute_start + index * ATTRIBUTE_LEN;
            attributes.push(Attribute {
                namespace: optional(chunk.u32(at)?),
                name: chunk.u32(at + 4)?,
                raw: optional(chunk.u32(at + 8)?),
                data_type: chunk.u8(at + 15)?,
                data: chunk.u32(at + 16)?,
            });
        }
        Ok(Node::StartElement {
            line: chunk.u32(8)?,
            comment: chunk.u32(12)?,
            namespace: optional(chunk.u32(base)?),
            name: chunk.u32(base + 4)?,
            attributes,
            id_index: chunk.u16(base + 14)?,
            class_index: chunk.u16(base + 16)?,
            style_index: chunk.u16(base + 18)?,
        })
    }

    /// The string pool.
    #[must_use]
    pub fn strings(&self) -> &[String] {
        &self.strings
    }

    /// The index of `text` in the pool, appending it when it is not there.
    ///
    /// # Errors
    /// [`PackError::Unsupported`] when the pool would pass 2^32 strings.
    pub fn intern(&mut self, text: &str) -> Result<u32> {
        if let Some(at) = self.strings.iter().position(|existing| existing == text) {
            return to_u32(at, "string pool");
        }
        self.strings.push(text.to_string());
        to_u32(self.strings.len() - 1, "string pool")
    }

    fn string(&self, index: u32) -> &str {
        self.strings.get(index as usize).map_or("", String::as_str)
    }

    fn attribute_value(&self, attribute: &Attribute) -> Value {
        match attribute.data_type {
            TYPE_STRING => Value::Str(
                self.string(attribute.raw.unwrap_or(attribute.data))
                    .to_string(),
            ),
            TYPE_REFERENCE => Value::Reference(attribute.data),
            _ if attribute.raw.is_some() && attribute.data_type == 0 => {
                Value::Str(self.string(attribute.raw.unwrap_or(0)).to_string())
            }
            TYPE_INT_DEC | 0x11 | 0x12 => Value::Int(attribute.data),
            other => Value::Other(other, attribute.data),
        }
    }

    /// Every element with resolved attribute names and values, in document order.
    #[must_use]
    pub fn elements(&self) -> Vec<Element> {
        let mut depth = 0usize;
        let mut out = Vec::new();
        for node in &self.nodes {
            match node {
                Node::StartElement {
                    name, attributes, ..
                } => {
                    out.push(Element {
                        name: self.string(*name).to_string(),
                        depth,
                        attributes: attributes
                            .iter()
                            .map(|a| (self.string(a.name).to_string(), self.attribute_value(a)))
                            .collect(),
                    });
                    depth += 1;
                }
                Node::EndElement { .. } => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        out
    }

    fn pool_bytes(&self) -> Result<Vec<u8>> {
        let count = self.strings.len();
        let style_count = self.style_offsets.len();
        let mut data = Vec::new();
        let mut offsets = Vec::with_capacity(count);
        for text in &self.strings {
            offsets.push(to_u32(data.len(), "string pool")?);
            data.extend_from_slice(&encode_string(text, self.utf8)?);
        }
        data.resize(align_up(data.len(), 4), 0);
        let header = 28usize;
        let strings_start = header + 4 * (count + style_count);
        let styles_start = if style_count > 0 {
            strings_start + data.len()
        } else {
            0
        };
        let size = strings_start + data.len() + self.style_data.len();
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&RES_STRING_POOL_TYPE.to_le_bytes());
        out.extend_from_slice(&28u16.to_le_bytes());
        out.extend_from_slice(&to_u32(size, "string pool")?.to_le_bytes());
        out.extend_from_slice(&to_u32(count, "string pool")?.to_le_bytes());
        out.extend_from_slice(&to_u32(style_count, "string pool")?.to_le_bytes());
        out.extend_from_slice(&(if self.utf8 { UTF8_FLAG } else { 0 }).to_le_bytes());
        out.extend_from_slice(&to_u32(strings_start, "string pool")?.to_le_bytes());
        out.extend_from_slice(&to_u32(styles_start, "string pool")?.to_le_bytes());
        for offset in offsets.iter().chain(&self.style_offsets) {
            out.extend_from_slice(&offset.to_le_bytes());
        }
        out.extend_from_slice(&data);
        out.extend_from_slice(&self.style_data);
        Ok(out)
    }

    /// Serialises the document with every size and offset recomputed.
    ///
    /// # Errors
    /// [`PackError::Unsupported`] for a string or document that does not fit the format's fields.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut body = self.pool_bytes()?;
        if let Some(map) = &self.resource_map {
            body.extend_from_slice(&RES_XML_RESOURCE_MAP_TYPE.to_le_bytes());
            body.extend_from_slice(&8u16.to_le_bytes());
            body.extend_from_slice(&to_u32(8 + 4 * map.len(), "resource map")?.to_le_bytes());
            for id in map {
                body.extend_from_slice(&id.to_le_bytes());
            }
        }
        for node in &self.nodes {
            match node {
                Node::StartNamespace {
                    line,
                    comment,
                    prefix,
                    uri,
                }
                | Node::EndNamespace {
                    line,
                    comment,
                    prefix,
                    uri,
                } => {
                    let kind = if matches!(node, Node::StartNamespace { .. }) {
                        RES_XML_START_NAMESPACE
                    } else {
                        RES_XML_END_NAMESPACE
                    };
                    push_node_header(&mut body, kind, 24, *line, *comment);
                    body.extend_from_slice(&prefix.to_le_bytes());
                    body.extend_from_slice(&uri.to_le_bytes());
                }
                Node::StartElement {
                    line,
                    comment,
                    namespace,
                    name,
                    attributes,
                    id_index,
                    class_index,
                    style_index,
                } => {
                    let size = NODE_HEADER_LEN + 20 + ATTRIBUTE_LEN * attributes.len();
                    push_node_header(
                        &mut body,
                        RES_XML_START_ELEMENT,
                        to_u32(size, "element")?,
                        *line,
                        *comment,
                    );
                    body.extend_from_slice(&raw_index(*namespace).to_le_bytes());
                    body.extend_from_slice(&name.to_le_bytes());
                    body.extend_from_slice(&20u16.to_le_bytes());
                    body.extend_from_slice(&ATTRIBUTE_LEN_U16.to_le_bytes());
                    let count = u16::try_from(attributes.len()).map_err(|_| {
                        PackError::Unsupported("element with more than 65535 attributes".into())
                    })?;
                    body.extend_from_slice(&count.to_le_bytes());
                    for index in [id_index, class_index, style_index] {
                        body.extend_from_slice(&index.to_le_bytes());
                    }
                    for attribute in attributes {
                        body.extend_from_slice(&raw_index(attribute.namespace).to_le_bytes());
                        body.extend_from_slice(&attribute.name.to_le_bytes());
                        body.extend_from_slice(&raw_index(attribute.raw).to_le_bytes());
                        body.extend_from_slice(&8u16.to_le_bytes());
                        body.push(0);
                        body.push(attribute.data_type);
                        body.extend_from_slice(&attribute.data.to_le_bytes());
                    }
                }
                Node::EndElement {
                    line,
                    comment,
                    namespace,
                    name,
                } => {
                    push_node_header(&mut body, RES_XML_END_ELEMENT, 24, *line, *comment);
                    body.extend_from_slice(&raw_index(*namespace).to_le_bytes());
                    body.extend_from_slice(&name.to_le_bytes());
                }
                Node::Raw(chunk) => body.extend_from_slice(chunk),
            }
        }
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&RES_XML_TYPE.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&to_u32(8 + body.len(), "document")?.to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }
}

fn push_node_header(out: &mut Vec<u8>, kind: u16, size: u32, line: u32, comment: u32) {
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&NODE_HEADER_LEN_U16.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&line.to_le_bytes());
    out.extend_from_slice(&comment.to_le_bytes());
}

/// What [`patch_manifest`] changes.
#[derive(Clone, Debug)]
pub struct ManifestPatch<'a> {
    /// The new `package`, `com.easywolf.game.<slug>_<hash6>`.
    pub package: &'a str,
    /// The label of the application and its activities (the game's title).
    pub label: &'a str,
    /// The `screenOrientation` value to set on activities (`6`, sensorLandscape), if any.
    pub orientation: Option<u32>,
    /// Permissions whose `<uses-permission>` elements are removed.
    pub remove_permissions: &'a [&'a str],
    /// `android:versionName` of `<manifest>`, set (or added) when given.
    pub version_name: Option<&'a str>,
    /// `android:versionCode` of `<manifest>`, set (or added) when given.
    pub version_code: Option<u32>,
}

impl<'a> ManifestPatch<'a> {
    /// The patch of a standalone game: new package and label, landscape sensor orientation, and
    /// no `MANAGE_EXTERNAL_STORAGE`.
    #[must_use]
    pub fn standalone(package: &'a str, label: &'a str) -> Self {
        Self {
            package,
            label,
            orientation: Some(SENSOR_LANDSCAPE),
            remove_permissions: &[MANAGE_EXTERNAL_STORAGE],
            version_name: None,
            version_code: None,
        }
    }
}

/// What a patch did, so a caller can tell a manifest it did not understand from one it did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatchReport {
    /// The `package` the manifest had.
    pub old_package: String,
    /// Elements whose `android:label` was set.
    pub labels_set: usize,
    /// `<uses-permission>` elements removed.
    pub permissions_removed: usize,
    /// Activities whose `android:screenOrientation` was set.
    pub orientations_set: usize,
    /// Providers whose `android:authorities` was rewritten.
    pub authorities_rewritten: usize,
    /// Component names written out in full so they still resolve after the package change.
    pub names_qualified: usize,
    /// Whether `android:versionName` of `<manifest>` was set.
    pub version_name_set: bool,
    /// Whether `android:versionCode` of `<manifest>` was set.
    pub version_code_set: bool,
}

const COMPONENTS: [&str; 5] = ["application", "activity", "service", "receiver", "provider"];

/// Applies `patch` to the compiled manifest `bytes`.
///
/// # Errors
/// [`PackError::Malformed`] when `bytes` is not a manifest with a `<manifest package=...>`
/// root.
pub fn patch_manifest(bytes: &[u8], patch: &ManifestPatch<'_>) -> Result<(Vec<u8>, PatchReport)> {
    let mut doc = Axml::parse(bytes)?;
    let android = doc
        .strings
        .iter()
        .position(|s| s == ANDROID_NS)
        .and_then(|at| u32::try_from(at).ok());
    let package_string = doc.intern(patch.package)?;
    let label_string = doc.intern(patch.label)?;
    let mut report = PatchReport::default();
    let mut nodes = std::mem::take(&mut doc.nodes);

    // The old package first: relative component names depend on it.
    report.old_package = old_package(&doc, &nodes);
    if report.old_package.is_empty() {
        doc.nodes = nodes;
        return Err(PackError::malformed(
            WHAT,
            "no <manifest package=...> element",
        ));
    }
    let context = PatchContext {
        patch,
        android,
        package_string,
        label_string,
    };
    let mut kept = Vec::with_capacity(nodes.len());
    let mut skipping = 0usize;
    for mut node in nodes.drain(..) {
        if skipping > 0 {
            match node {
                Node::StartElement { .. } => skipping += 1,
                Node::EndElement { .. } => skipping -= 1,
                _ => {}
            }
            continue;
        }
        if let Node::StartElement {
            name,
            attributes,
            id_index,
            class_index,
            style_index,
            ..
        } = &mut node
        {
            let element = doc.string(*name).to_string();
            if removable_permission(&doc, &element, attributes, &context) {
                report.permissions_removed += 1;
                skipping = 1;
                continue;
            }
            for attribute in attributes.iter_mut() {
                patch_attribute(&mut doc, &element, attribute, &context, &mut report)?;
            }
            if element == "manifest" {
                let mut positions = [*id_index, *class_index, *style_index];
                patch_versions(&mut doc, attributes, &mut positions, &context, &mut report)?;
                [*id_index, *class_index, *style_index] = positions;
            }
        }
        kept.push(node);
    }
    doc.nodes = kept;
    Ok((doc.to_bytes()?, report))
}

/// What [`patch_manifest`] writes, with the string indices of the new package and label and
/// the index of the Android namespace (when the pool holds it).
struct PatchContext<'p> {
    patch: &'p ManifestPatch<'p>,
    android: Option<u32>,
    package_string: u32,
    label_string: u32,
}

/// The `package` of the `<manifest>` element, empty when there is none.
fn old_package(doc: &Axml, nodes: &[Node]) -> String {
    for node in nodes {
        if let Node::StartElement {
            name, attributes, ..
        } = node
            && doc.string(*name) == "manifest"
        {
            return attributes
                .iter()
                .find(|a| a.namespace.is_none() && doc.string(a.name) == "package")
                .map(|attribute| {
                    doc.string(attribute.raw.unwrap_or(attribute.data))
                        .to_string()
                })
                .unwrap_or_default();
        }
    }
    String::new()
}

/// Whether `attribute` is `android:name` (in the Android namespace).
fn is_android(attribute: &Attribute, name: &str, doc: &Axml, android: Option<u32>) -> bool {
    doc.string(attribute.name) == name
        && match (attribute.namespace, android) {
            (Some(ns), Some(android)) => ns == android,
            (None, _) => false,
            (Some(ns), None) => doc.string(ns) == ANDROID_NS,
        }
}

/// Whether `element` is a `<uses-permission>` the patch removes.
fn removable_permission(
    doc: &Axml,
    element: &str,
    attributes: &[Attribute],
    context: &PatchContext<'_>,
) -> bool {
    matches!(element, "uses-permission" | "uses-permission-sdk-23")
        && attributes.iter().any(|a| {
            is_android(a, "name", doc, context.android)
                && context
                    .patch
                    .remove_permissions
                    .contains(&doc.string(a.raw.unwrap_or(a.data)))
        })
}

/// Patches one attribute of `element`: the package, the labels, the activity orientation,
/// the provider authorities, and the component names written out in full.
fn patch_attribute(
    doc: &mut Axml,
    element: &str,
    attribute: &mut Attribute,
    context: &PatchContext<'_>,
    report: &mut PatchReport,
) -> Result<()> {
    let android = context.android;
    let attribute_name = doc.string(attribute.name).to_string();
    if element == "manifest" && attribute.namespace.is_none() && attribute_name == "package" {
        *attribute = string_attribute(attribute, context.package_string);
    } else if matches!(element, "application" | "activity")
        && is_android(attribute, "label", doc, android)
    {
        *attribute = string_attribute(attribute, context.label_string);
        report.labels_set += 1;
    } else if element == "activity" && is_android(attribute, "screenOrientation", doc, android) {
        if let Some(orientation) = context.patch.orientation {
            attribute.raw = None;
            attribute.data_type = TYPE_INT_DEC;
            attribute.data = orientation;
            report.orientations_set += 1;
        }
    } else if element == "provider" && is_android(attribute, "authorities", doc, android) {
        let current = doc
            .string(attribute.raw.unwrap_or(attribute.data))
            .to_string();
        let rewritten = rewrite_authorities(&current, &report.old_package, context.patch.package);
        if rewritten != current {
            let index = doc.intern(&rewritten)?;
            *attribute = string_attribute(attribute, index);
            report.authorities_rewritten += 1;
        }
    } else if COMPONENTS.contains(&element)
        && is_android(attribute, "name", doc, android)
        && attribute.data_type == TYPE_STRING
    {
        let current = doc
            .string(attribute.raw.unwrap_or(attribute.data))
            .to_string();
        let full = qualify(&current, &report.old_package);
        if full != current {
            let index = doc.intern(&full)?;
            *attribute = string_attribute(attribute, index);
            report.names_qualified += 1;
        }
    }
    Ok(())
}

/// The value an attribute is set to.
#[derive(Clone, Copy)]
enum Typed {
    /// A decimal integer.
    Int(u32),
    /// A string, by its index in the pool.
    Str(u32),
}

/// Sets `android:versionName` / `android:versionCode` on the `<manifest>` attributes, as the
/// patch asks. `positions` are the 1-based `id`, `class` and `style` attribute positions of the
/// element, kept right when an attribute is inserted before them.
fn patch_versions(
    doc: &mut Axml,
    attributes: &mut Vec<Attribute>,
    positions: &mut [u16; 3],
    context: &PatchContext<'_>,
    report: &mut PatchReport,
) -> Result<()> {
    let Some(android) = context.android else {
        return Ok(());
    };
    if let Some(code) = context.patch.version_code {
        set_android_attribute(
            doc,
            attributes,
            positions,
            (android, VERSION_CODE),
            Typed::Int(code),
        )?;
        report.version_code_set = true;
    }
    if let Some(name) = context.patch.version_name {
        let index = doc.intern(name)?;
        set_android_attribute(
            doc,
            attributes,
            positions,
            (android, VERSION_NAME),
            Typed::Str(index),
        )?;
        report.version_name_set = true;
    }
    Ok(())
}

/// Sets the Android attribute `name` (with the resource id `id`) of an element's `attributes`,
/// adding it when the element has none. A new attribute goes where the attributes' resource ids
/// stay in ascending order, which is what a device's attribute lookup relies on.
fn set_android_attribute(
    doc: &mut Axml,
    attributes: &mut Vec<Attribute>,
    positions: &mut [u16; 3],
    (android, (name, id)): (u32, (&str, u32)),
    value: Typed,
) -> Result<()> {
    let (raw, data_type, data) = match value {
        Typed::Int(number) => (None, TYPE_INT_DEC, number),
        Typed::Str(index) => (Some(index), TYPE_STRING, index),
    };
    if let Some(existing) = attributes
        .iter_mut()
        .find(|attribute| is_android(attribute, name, doc, Some(android)))
    {
        existing.raw = raw;
        existing.data_type = data_type;
        existing.data = data;
        return Ok(());
    }
    let name_index = attribute_name_index(doc, name, id)?;
    let at = attributes
        .iter()
        .position(|attribute| resource_id(doc, attribute) > id)
        .unwrap_or(attributes.len());
    attributes.insert(
        at,
        Attribute {
            namespace: Some(android),
            name: name_index,
            raw,
            data_type,
            data,
        },
    );
    for position in positions.iter_mut() {
        if usize::from(*position) > at {
            *position += 1;
        }
    }
    Ok(())
}

/// The resource id the resource map gives the name of `attribute`, `0` for none.
fn resource_id(doc: &Axml, attribute: &Attribute) -> u32 {
    doc.resource_map
        .as_ref()
        .and_then(|map| map.get(attribute.name as usize))
        .copied()
        .unwrap_or(0)
}

/// The pool index of the attribute name `name`, which gets the resource id `id` in the resource
/// map (the map is padded with `0` up to it: a name at the end of the pool has no id yet).
///
/// # Errors
/// [`PackError::Unsupported`] when the map already gives that string another id.
fn attribute_name_index(doc: &mut Axml, name: &str, id: u32) -> Result<u32> {
    let index = doc.intern(name)?;
    let at = index as usize;
    let map = doc.resource_map.get_or_insert_with(Vec::new);
    if map.len() <= at {
        map.resize(at + 1, 0);
    }
    match map[at] {
        0 => map[at] = id,
        known if known == id => {}
        other => {
            return Err(PackError::Unsupported(format!(
                "attribute name {name} has the resource id {other:#x} in the manifest"
            )));
        }
    }
    Ok(index)
}

fn string_attribute(old: &Attribute, index: u32) -> Attribute {
    Attribute {
        namespace: old.namespace,
        name: old.name,
        raw: Some(index),
        data_type: TYPE_STRING,
        data: index,
    }
}

/// `name` as a full class name: `.Foo` and `Foo` are relative to `package`.
fn qualify(name: &str, package: &str) -> String {
    if name.starts_with('.') {
        format!("{package}{name}")
    } else if !name.contains('.') && !name.is_empty() {
        format!("{package}.{name}")
    } else {
        name.to_string()
    }
}

fn rewrite_authorities(authorities: &str, old: &str, new: &str) -> String {
    authorities
        .split(';')
        .map(|authority| match authority.strip_prefix(old) {
            Some(rest) if rest.is_empty() || rest.starts_with('.') || rest.starts_with('/') => {
                format!("{new}{rest}")
            }
            _ => authority.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(test)]
pub(crate) mod fixture {
    use super::*;

    /// A manifest like the template's: UTF-8 pool, resource map, namespace, permissions, an
    /// application and a native activity with `@string/app_name` labels, fullSensor orientation
    /// and a provider.
    pub(crate) fn template_manifest(utf8: bool) -> Vec<u8> {
        let mut doc = Axml {
            utf8,
            strings: Vec::new(),
            style_offsets: Vec::new(),
            style_data: Vec::new(),
            // label, name, screenOrientation, authorities (resource ids of the android attributes).
            resource_map: Some(vec![0x0101_0001, 0x0101_0003, 0x0101_001e, 0x0101_0018]),
            nodes: Vec::new(),
        };
        let s = |doc: &mut Axml, text: &str| doc.intern(text).unwrap();
        for first in ["label", "name", "screenOrientation", "authorities"] {
            s(&mut doc, first);
        }
        let ns = s(&mut doc, ANDROID_NS);
        let prefix = s(&mut doc, "android");
        let (manifest, package_attr, application, activity, perm, provider) = (
            s(&mut doc, "manifest"),
            s(&mut doc, "package"),
            s(&mut doc, "application"),
            s(&mut doc, "activity"),
            s(&mut doc, "uses-permission"),
            s(&mut doc, "provider"),
        );
        let old_package = s(&mut doc, "rust.wolf_android");
        let native = s(&mut doc, "android.app.NativeActivity");
        let relative = s(&mut doc, ".Helper");
        let manage = s(&mut doc, MANAGE_EXTERNAL_STORAGE);
        let internet = s(&mut doc, "android.permission.INTERNET");
        let authority = s(&mut doc, "rust.wolf_android.fileprovider");
        let start = |name, attributes: Vec<Attribute>| Node::StartElement {
            line: 7,
            comment: NONE,
            namespace: None,
            name,
            attributes,
            id_index: 0,
            class_index: 0,
            style_index: 0,
        };
        let end = |name| Node::EndElement {
            line: 9,
            comment: NONE,
            namespace: None,
            name,
        };
        let android_attr = |name, raw: Option<u32>, data_type, data| Attribute {
            namespace: Some(ns),
            name,
            raw,
            data_type,
            data,
        };
        doc.nodes = vec![
            Node::StartNamespace {
                line: 2,
                comment: NONE,
                prefix,
                uri: ns,
            },
            start(
                manifest,
                vec![Attribute {
                    namespace: None,
                    name: package_attr,
                    raw: Some(old_package),
                    data_type: TYPE_STRING,
                    data: old_package,
                }],
            ),
            start(
                perm,
                vec![android_attr(1, Some(manage), TYPE_STRING, manage)],
            ),
            end(perm),
            start(
                perm,
                vec![android_attr(1, Some(internet), TYPE_STRING, internet)],
            ),
            end(perm),
            start(
                application,
                vec![
                    android_attr(0, None, TYPE_REFERENCE, 0x7f01_0000),
                    android_attr(1, Some(relative), TYPE_STRING, relative),
                ],
            ),
            start(
                activity,
                vec![
                    android_attr(0, None, TYPE_REFERENCE, 0x7f01_0000),
                    android_attr(1, Some(native), TYPE_STRING, native),
                    android_attr(2, None, TYPE_INT_DEC, 10),
                ],
            ),
            end(activity),
            start(
                provider,
                vec![android_attr(3, Some(authority), TYPE_STRING, authority)],
            ),
            end(provider),
            end(application),
            end(manifest),
            Node::EndNamespace {
                line: 20,
                comment: NONE,
                prefix,
                uri: ns,
            },
        ];
        doc.to_bytes().unwrap()
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)] // the synthetic documents are tiny
mod tests {
    use super::fixture::template_manifest;
    use super::*;

    fn find<'a>(elements: &'a [Element], name: &str) -> Vec<&'a Element> {
        elements.iter().filter(|e| e.name == name).collect()
    }

    fn attr<'a>(element: &'a Element, name: &str) -> Option<&'a Value> {
        element
            .attributes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }

    #[test]
    fn parse_and_serialise_round_trip_in_both_encodings() {
        for utf8 in [true, false] {
            let bytes = template_manifest(utf8);
            let doc = Axml::parse(&bytes).unwrap();
            assert_eq!(doc.to_bytes().unwrap(), bytes, "utf8={utf8}");
            assert_eq!(doc.utf8, utf8);
        }
    }

    #[test]
    fn a_hand_assembled_utf8_pool_is_read() {
        // File header, then a UTF-8 pool with "a" and "日本" and no nodes.
        let mut pool = Vec::new();
        pool.extend_from_slice(&[1, 1, b'a', 0]);
        pool.extend_from_slice(&[2, 6]);
        pool.extend_from_slice("日本".as_bytes());
        pool.push(0);
        pool.resize(16, 0);
        let strings_start = 28 + 8;
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&1u16.to_le_bytes());
        chunk.extend_from_slice(&28u16.to_le_bytes());
        chunk.extend_from_slice(&((strings_start + pool.len()) as u32).to_le_bytes());
        chunk.extend_from_slice(&2u32.to_le_bytes());
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk.extend_from_slice(&UTF8_FLAG.to_le_bytes());
        chunk.extend_from_slice(&(strings_start as u32).to_le_bytes());
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk.extend_from_slice(&4u32.to_le_bytes());
        chunk.extend_from_slice(&pool);
        let mut file = Vec::new();
        file.extend_from_slice(&3u16.to_le_bytes());
        file.extend_from_slice(&8u16.to_le_bytes());
        file.extend_from_slice(&((8 + chunk.len()) as u32).to_le_bytes());
        file.extend_from_slice(&chunk);
        let doc = Axml::parse(&file).unwrap();
        assert_eq!(doc.strings(), ["a", "日本"]);
    }

    #[test]
    fn the_standalone_patch_changes_exactly_what_the_spec_lists() {
        for utf8 in [true, false] {
            let bytes = template_manifest(utf8);
            let package = "com.easywolf.game.my_game_1a2b3c";
            let (patched, report) =
                patch_manifest(&bytes, &ManifestPatch::standalone(package, "森の小屋")).unwrap();
            assert_eq!(report.old_package, "rust.wolf_android");
            assert_eq!(report.permissions_removed, 1);
            assert_eq!(report.labels_set, 2);
            assert_eq!(report.orientations_set, 1);
            assert_eq!(report.authorities_rewritten, 1);
            assert_eq!(report.names_qualified, 1);

            // Chunk sizes are consistent: the file size field matches, and it parses again.
            assert_eq!(
                u32::from_le_bytes(patched[4..8].try_into().unwrap()) as usize,
                patched.len()
            );
            assert_eq!(patched.len() % 4, 0);
            let doc = Axml::parse(&patched).unwrap();
            assert_eq!(doc.to_bytes().unwrap(), patched);
            let elements = doc.elements();

            let manifest = find(&elements, "manifest")[0];
            assert_eq!(attr(manifest, "package"), Some(&Value::Str(package.into())));
            let permissions = find(&elements, "uses-permission");
            assert_eq!(permissions.len(), 1);
            assert_eq!(
                attr(permissions[0], "name"),
                Some(&Value::Str("android.permission.INTERNET".into()))
            );
            let application = find(&elements, "application")[0];
            assert_eq!(
                attr(application, "label"),
                Some(&Value::Str("森の小屋".into()))
            );
            assert_eq!(
                attr(application, "name"),
                Some(&Value::Str("rust.wolf_android.Helper".into()))
            );
            let activity = find(&elements, "activity")[0];
            assert_eq!(
                attr(activity, "label"),
                Some(&Value::Str("森の小屋".into()))
            );
            assert_eq!(attr(activity, "screenOrientation"), Some(&Value::Int(6)));
            assert_eq!(
                attr(activity, "name"),
                Some(&Value::Str("android.app.NativeActivity".into()))
            );
            let provider = find(&elements, "provider")[0];
            assert_eq!(
                attr(provider, "authorities"),
                Some(&Value::Str(format!("{package}.fileprovider")))
            );
            // The element tree is balanced and the resource map still has its four ids.
            let depth_zero = elements.iter().filter(|e| e.depth == 0).count();
            assert_eq!(depth_zero, 1);
            assert_eq!(doc.resource_map.as_ref().unwrap().len(), 4);
            // The first strings (attribute names) kept their indices.
            assert_eq!(
                &doc.strings()[..4],
                ["label", "name", "screenOrientation", "authorities"]
            );
        }
    }

    #[test]
    fn a_patch_without_a_manifest_root_is_refused() {
        let mut doc = Axml::parse(&template_manifest(true)).unwrap();
        doc.nodes.clear();
        let bytes = doc.to_bytes().unwrap();
        assert!(patch_manifest(&bytes, &ManifestPatch::standalone("a.b", "t")).is_err());
        assert!(Axml::parse(b"\x00\x01\x02").is_err());
        assert!(Axml::parse(&[]).is_err());
    }

    #[test]
    fn truncated_manifests_never_panic() {
        let bytes = template_manifest(true);
        for len in 0..bytes.len() {
            let _ = Axml::parse(&bytes[..len]);
        }
    }

    #[test]
    fn authorities_and_names_are_rewritten_with_care() {
        assert_eq!(
            rewrite_authorities("a.b.c;other", "a.b", "x.y"),
            "x.y.c;other"
        );
        assert_eq!(rewrite_authorities("a.bc", "a.b", "x.y"), "a.bc");
        assert_eq!(qualify(".Foo", "p.q"), "p.q.Foo");
        assert_eq!(qualify("Foo", "p.q"), "p.q.Foo");
        assert_eq!(qualify("a.b.Foo", "p.q"), "a.b.Foo");
    }

    /// The template's manifest with a `<uses-permission>` for `permission` after `<manifest>`.
    fn with_permission(bytes: &[u8], permission: &str) -> Vec<u8> {
        let mut doc = Axml::parse(bytes).unwrap();
        let android = doc.strings.iter().position(|s| s == ANDROID_NS).unwrap() as u32;
        let (element, value) = (
            doc.intern("uses-permission").unwrap(),
            doc.intern(permission).unwrap(),
        );
        let start = Node::StartElement {
            line: 3,
            comment: NONE,
            namespace: None,
            name: element,
            attributes: vec![Attribute {
                namespace: Some(android),
                name: 1,
                raw: Some(value),
                data_type: TYPE_STRING,
                data: value,
            }],
            id_index: 0,
            class_index: 0,
            style_index: 0,
        };
        let end = Node::EndElement {
            line: 3,
            comment: NONE,
            namespace: None,
            name: element,
        };
        let at = doc
            .nodes
            .iter()
            .position(|n| matches!(n, Node::StartElement { .. }))
            .unwrap()
            + 1;
        doc.nodes.splice(at..at, [start, end]);
        doc.to_bytes().unwrap()
    }

    fn permission_names(bytes: &[u8]) -> Vec<String> {
        let elements = Axml::parse(bytes).unwrap().elements();
        find(&elements, "uses-permission")
            .iter()
            .filter_map(|e| match attr(e, "name") {
                Some(Value::Str(name)) => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_version_attributes_are_added_in_resource_id_order_with_a_padded_map() {
        for utf8 in [true, false] {
            let bytes = template_manifest(utf8);
            let patch = ManifestPatch {
                version_name: Some("1.2.3 <beta>"),
                version_code: Some(77),
                ..ManifestPatch::standalone("a.b.c", "t")
            };
            let (patched, report) = patch_manifest(&bytes, &patch).unwrap();
            assert!(report.version_name_set && report.version_code_set);
            let doc = Axml::parse(&patched).unwrap();
            let elements = doc.elements();
            let manifest = find(&elements, "manifest")[0];
            assert_eq!(attr(manifest, "versionCode"), Some(&Value::Int(77)));
            assert_eq!(
                attr(manifest, "versionName"),
                Some(&Value::Str("1.2.3 <beta>".into()))
            );
            // `package` has no id, so it stays first; then code (0x...21b) before name (0x...21c).
            let names: Vec<&str> = manifest
                .attributes
                .iter()
                .map(|(n, _)| n.as_str())
                .collect();
            assert_eq!(names, ["package", "versionCode", "versionName"]);
            // The ids are in the resource map at the names' string indices.
            let map = doc.resource_map.as_ref().unwrap();
            for (name, id) in [VERSION_CODE, VERSION_NAME] {
                let at = doc.strings.iter().position(|s| s == name).unwrap();
                assert_eq!(map[at], id, "{name}");
            }
            // The earlier names keep their ids and the padding is empty.
            assert_eq!(
                map[..4],
                [0x0101_0001, 0x0101_0003, 0x0101_001e, 0x0101_0018]
            );
            assert!(map.iter().filter(|id| **id == 0).count() >= 1);
            assert_eq!(doc.to_bytes().unwrap(), patched);
        }
    }

    #[test]
    fn an_existing_version_is_overwritten_not_duplicated() {
        let bytes = template_manifest(true);
        let first = ManifestPatch {
            version_name: Some("1.0"),
            version_code: Some(1),
            ..ManifestPatch::standalone("a.b.c", "t")
        };
        let (once, _) = patch_manifest(&bytes, &first).unwrap();
        let second = ManifestPatch {
            version_name: Some("2.5.0"),
            version_code: Some(250),
            ..ManifestPatch::standalone("a.b.c", "t")
        };
        let (twice, report) = patch_manifest(&once, &second).unwrap();
        assert!(report.version_name_set && report.version_code_set);
        let elements = Axml::parse(&twice).unwrap().elements();
        let manifest = find(&elements, "manifest")[0];
        assert_eq!(manifest.attributes.len(), 3);
        assert_eq!(attr(manifest, "versionCode"), Some(&Value::Int(250)));
        assert_eq!(
            attr(manifest, "versionName"),
            Some(&Value::Str("2.5.0".into()))
        );
        // Only one is asked for: the other is left as it was.
        let only_code = ManifestPatch {
            version_code: Some(9),
            ..ManifestPatch::standalone("a.b.c", "t")
        };
        let (third, report) = patch_manifest(&twice, &only_code).unwrap();
        assert!(report.version_code_set && !report.version_name_set);
        let elements = Axml::parse(&third).unwrap().elements();
        let manifest = find(&elements, "manifest")[0];
        assert_eq!(attr(manifest, "versionCode"), Some(&Value::Int(9)));
        assert_eq!(
            attr(manifest, "versionName"),
            Some(&Value::Str("2.5.0".into()))
        );
        // Nothing asked for: no version attribute appears.
        let (plain, report) =
            patch_manifest(&bytes, &ManifestPatch::standalone("a.b", "t")).unwrap();
        assert!(!report.version_name_set && !report.version_code_set);
        let elements = Axml::parse(&plain).unwrap().elements();
        assert_eq!(find(&elements, "manifest")[0].attributes.len(), 1);
    }

    #[test]
    fn internet_and_vibrate_are_stripped_only_when_asked() {
        let base = with_permission(&template_manifest(true), VIBRATE);
        assert_eq!(
            permission_names(&base),
            [VIBRATE, MANAGE_EXTERNAL_STORAGE, INTERNET]
        );
        let run = |remove: &[&str]| {
            let patch = ManifestPatch {
                remove_permissions: remove,
                ..ManifestPatch::standalone("a.b", "t")
            };
            let (out, report) = patch_manifest(&base, &patch).unwrap();
            (permission_names(&out), report.permissions_removed)
        };
        assert_eq!(
            run(&[MANAGE_EXTERNAL_STORAGE]),
            (vec![VIBRATE.to_string(), INTERNET.to_string()], 1)
        );
        assert_eq!(
            run(&[MANAGE_EXTERNAL_STORAGE, INTERNET]),
            (vec![VIBRATE.to_string()], 2)
        );
        assert_eq!(
            run(&[MANAGE_EXTERNAL_STORAGE, VIBRATE]),
            (vec![INTERNET.to_string()], 2)
        );
        assert_eq!(
            run(&[MANAGE_EXTERNAL_STORAGE, INTERNET, VIBRATE]),
            (Vec::new(), 3)
        );
    }

    #[test]
    fn the_orientation_is_set_to_any_code() {
        for code in [6u32, 0, 1, 10, u32::MAX] {
            let patch = ManifestPatch {
                orientation: Some(code),
                ..ManifestPatch::standalone("a.b", "t")
            };
            let (out, report) = patch_manifest(&template_manifest(false), &patch).unwrap();
            assert_eq!(report.orientations_set, 1);
            let elements = Axml::parse(&out).unwrap().elements();
            assert_eq!(
                attr(find(&elements, "activity")[0], "screenOrientation"),
                Some(&Value::Int(code))
            );
        }
    }
}
