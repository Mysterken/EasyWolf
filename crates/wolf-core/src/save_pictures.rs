//! The pictures kept beside a save whose own layout cannot hold them.
//!
//! The `0x7D`-family layout (the v2.x builds) holds a picture's record undecoded after its text,
//! so the native writer cannot put the engine's pictures in it, and the engine's own snapshot has
//! no pictures either. A load replaces every picture with the save's, so such a save brought the
//! game back with none: a stage's black cover picture was gone after a game over's Retry or a
//! Continue, and what hid behind it showed. The engine therefore writes the pictures to a file next
//! to the save (`<save>.pictures`), tied to the save's bytes by a fingerprint so that a save
//! another program rewrote does not take them.
//!
//! A text picture is kept as its WOLF markup ([`crate::text_codes::ExpandedText::to_wolf_markup`]),
//! as the native writer keeps it: its icons, colors and layout codes load back with it.

use crate::picture::{
    Anchor, BlendMode, PictureLook, PictureSource, PictureTraits, RestoredPicture,
};
use crate::text_codes::expand;

const MAGIC: &[u8; 8] = b"EWPIC\0\x01\0";
const KIND_FILE: u8 = 0;
const KIND_TEXT: u8 = 1;
const KIND_WINDOW: u8 = 2;
const ANCHORS: [Anchor; 7] = [
    Anchor::TopLeft,
    Anchor::Center,
    Anchor::BottomLeft,
    Anchor::TopRight,
    Anchor::BottomRight,
    Anchor::TopCenter,
    Anchor::BottomCenter,
];
const BLENDS: [BlendMode; 4] = [
    BlendMode::Normal,
    BlendMode::Add,
    BlendMode::Subtract,
    BlendMode::Multiply,
];

/// The file the pictures of `save` are kept in.
pub(crate) fn file_of(save: &str) -> String {
    format!("{save}.pictures")
}

/// FNV-1a over `bytes`: what ties the pictures to the save they were written with.
fn fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

struct Writer(Vec<u8>);

impl Writer {
    fn i32(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }
    fn text(&mut self, text: &str) {
        self.u32(u32::try_from(text.len()).unwrap_or(u32::MAX));
        self.0.extend_from_slice(text.as_bytes());
    }
}

/// `pictures`, to be read back with [`decode`] against the same `save` bytes.
pub(crate) fn encode(pictures: &[RestoredPicture], save: &[u8]) -> Vec<u8> {
    let mut w = Writer(MAGIC.to_vec());
    w.0.extend_from_slice(&fingerprint(save).to_le_bytes());
    w.u32(u32::try_from(pictures.len()).unwrap_or(u32::MAX));
    for picture in pictures {
        w.i32(picture.id);
        match &picture.source {
            PictureSource::File(file) => {
                w.u8(KIND_FILE);
                w.text(file);
            }
            PictureSource::Text(shown) => {
                w.u8(KIND_TEXT);
                w.text(&shown.to_wolf_markup());
            }
            PictureSource::Window {
                file,
                width,
                height,
            } => {
                w.u8(KIND_WINDOW);
                w.text(file);
                w.i32(*width);
                w.i32(*height);
            }
        }
        w.i32(picture.pattern);
        let look = &picture.look;
        for value in [
            look.x,
            look.y,
            look.opacity,
            look.zoom_width,
            look.zoom_height,
            look.angle,
        ] {
            w.i32(value);
        }
        look.color.iter().for_each(|&channel| w.i32(channel));
        match look.free_transform {
            Some(corners) => {
                w.u8(1);
                for (x, y) in corners {
                    w.i32(x);
                    w.i32(y);
                }
            }
            None => w.u8(0),
        }
        w.i32(picture.z_order);
        w.i32(picture.show_order);
        let traits = &picture.traits;
        w.u8(index_of(&ANCHORS, traits.anchor));
        w.u8(index_of(&BLENDS, traits.blend));
        w.u32(traits.divisions.0);
        w.u32(traits.divisions.1);
        w.u8(u8::from(traits.link_to_scroll));
    }
    w.0
}

fn index_of<T: PartialEq + Copy>(all: &[T], value: T) -> u8 {
    all.iter()
        .position(|&candidate| candidate == value)
        .and_then(|index| u8::try_from(index).ok())
        .unwrap_or(0)
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }
    fn text(&mut self) -> Option<String> {
        let length = usize::try_from(self.u32()?).ok()?;
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }
}

/// The pictures `bytes` hold, if they were written with exactly the `save` bytes.
pub(crate) fn decode(bytes: &[u8], save: &[u8]) -> Option<Vec<RestoredPicture>> {
    let mut r = Reader(bytes);
    if r.take(MAGIC.len())? != MAGIC {
        return None;
    }
    if u64::from_le_bytes(r.take(8)?.try_into().ok()?) != fingerprint(save) {
        return None;
    }
    let count = r.u32()?;
    let mut pictures = Vec::new();
    for _ in 0..count {
        let id = r.i32()?;
        let source = match r.u8()? {
            KIND_FILE => PictureSource::File(r.text()?),
            KIND_TEXT => PictureSource::Text(expand(&r.text()?, |_, _| None)),
            KIND_WINDOW => PictureSource::Window {
                file: r.text()?,
                width: r.i32()?,
                height: r.i32()?,
            },
            _ => return None,
        };
        let pattern = r.i32()?;
        let mut look = PictureLook {
            x: r.i32()?,
            y: r.i32()?,
            opacity: r.i32()?,
            zoom_width: r.i32()?,
            zoom_height: r.i32()?,
            angle: r.i32()?,
            ..PictureLook::default()
        };
        look.color = [r.i32()?, r.i32()?, r.i32()?];
        if r.u8()? == 1 {
            let mut corners = [(0, 0); 4];
            for corner in &mut corners {
                *corner = (r.i32()?, r.i32()?);
            }
            look.free_transform = Some(corners);
        }
        let z_order = r.i32()?;
        let show_order = r.i32()?;
        let traits = PictureTraits {
            anchor: *ANCHORS.get(usize::from(r.u8()?))?,
            blend: *BLENDS.get(usize::from(r.u8()?))?,
            divisions: (r.u32()?, r.u32()?),
            link_to_scroll: r.u8()? == 1,
        };
        pictures.push(RestoredPicture {
            auto_pattern: None,
            shift: Default::default(),
            id,
            source,
            pattern,
            look,
            z_order,
            show_order,
            traits,
        });
    }
    Some(pictures)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn sample() -> Vec<RestoredPicture> {
        vec![
            RestoredPicture {
                auto_pattern: None,
                shift: Default::default(),
                id: 50_000,
                source: PictureSource::Window {
                    file: "<SQUARE>".to_owned(),
                    width: 400,
                    height: 250,
                },
                pattern: 0,
                look: PictureLook {
                    x: -10,
                    y: -10,
                    color: [0, 0, 0],
                    ..PictureLook::default()
                },
                z_order: 3,
                show_order: 0,
                traits: PictureTraits::default(),
            },
            RestoredPicture {
                auto_pattern: None,
                shift: Default::default(),
                id: -10,
                source: PictureSource::File("CharaChip/Mouse.png".to_owned()),
                pattern: 2,
                look: PictureLook {
                    free_transform: Some([(1, 2), (3, 4), (5, 6), (7, 8)]),
                    ..PictureLook::default()
                },
                z_order: 0,
                show_order: 1,
                traits: PictureTraits {
                    anchor: Anchor::Center,
                    blend: BlendMode::Add,
                    divisions: (3, 4),
                    link_to_scroll: true,
                },
            },
            RestoredPicture {
                auto_pattern: None,
                shift: Default::default(),
                id: 50_001,
                // Its codes come back with it: the size, the color, the icon, the alignment.
                source: PictureSource::Text(expand(
                    "<C>\\f[12]\\c[3]Stage\\i[7] 4\\\\x",
                    |_, _| None,
                )),
                pattern: 0,
                look: PictureLook::default(),
                z_order: 0,
                show_order: 2,
                traits: PictureTraits::default(),
            },
        ]
    }

    #[test]
    fn pictures_come_back_as_they_were_written() {
        let save = b"the save";
        let bytes = encode(&sample(), save);
        assert_eq!(decode(&bytes, save), Some(sample()));
    }

    #[test]
    fn a_rewritten_save_does_not_take_the_pictures() {
        let bytes = encode(&sample(), b"the save");
        assert_eq!(decode(&bytes, b"another save"), None);
    }

    #[test]
    fn damaged_bytes_give_none() {
        let save = b"the save";
        let bytes = encode(&sample(), save);
        for cut in [0, 7, 12, bytes.len() - 1] {
            assert_eq!(decode(&bytes[..cut], save), None, "cut at {cut}");
        }
        assert_eq!(decode(b"", save), None);
    }
}
