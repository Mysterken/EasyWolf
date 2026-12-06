//! The pixels command 122's `<<GET_IMAGE_ARGB_X=` reads, with the images it
//! decoded last kept, since games ask the same large image every frame.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use wolf_core::{ImagePixel, StringHost};
use wolf_render::Texture;

/// The most images kept decoded.
const MAX_IMAGES: usize = 32;
/// The most bytes of pixels kept decoded; the image used last stays however
/// large it is.
const MAX_BYTES: usize = 128 * 1024 * 1024;

/// The decoded images, the one used last first.
#[derive(Default)]
pub(crate) struct PixelCache(RefCell<VecDeque<(String, Rc<Texture>)>>);

impl PixelCache {
    /// The pixel at `(x, y)` of the image at `path` in `folder`, under `Data/`
    /// first; `None` when there is no such file or it does not decode.
    pub(crate) fn pixel(
        &self,
        folder: &dyn StringHost,
        path: &str,
        x: i32,
        y: i32,
    ) -> Option<ImagePixel> {
        let image = self.image(folder, path)?;
        let inside = u32::try_from(x)
            .ok()
            .zip(u32::try_from(y).ok())
            .filter(|&(x, y)| x < image.width && y < image.height);
        Some(match inside {
            Some((x, y)) => {
                let color = image.get_pixel(x, y);
                ImagePixel::Color([color.r, color.g, color.b, color.a])
            }
            None => ImagePixel::OutOfBounds {
                width: image.width,
                height: image.height,
            },
        })
    }

    /// Drops the image at `path`, whose file was written.
    pub(crate) fn forget(&self, path: &str) {
        let written = key(path);
        let written = written.strip_prefix("data/").unwrap_or(&written);
        self.0
            .borrow_mut()
            .retain(|(kept, _)| kept.strip_prefix("data/").unwrap_or(kept) != written);
    }

    fn image(&self, folder: &dyn StringHost, path: &str) -> Option<Rc<Texture>> {
        let key = key(path);
        let mut kept = self.0.borrow_mut();
        let found = kept.iter().position(|(name, _)| *name == key);
        if let Some(entry) = found.and_then(|at| kept.remove(at)) {
            let image = Rc::clone(&entry.1);
            kept.push_front(entry);
            return Some(image);
        }
        let bytes = folder
            .read_file(&format!("Data/{path}"))
            .or_else(|| folder.read_file(path))?;
        let image = Rc::new(
            Texture::from_image_bytes(&bytes)
                .map_err(|err| log::warn!("Failed to decode {path}: {err}"))
                .ok()?,
        );
        kept.push_front((key, Rc::clone(&image)));
        let mut total = 0_usize;
        let fitting = kept
            .iter()
            .take(MAX_IMAGES)
            .take_while(|(_, image)| {
                total = total.saturating_add(size_of_val(image.pixels.as_slice()));
                total <= MAX_BYTES
            })
            .count();
        kept.truncate(fitting.max(1));
        Some(image)
    }
}

/// `path` as the cache names it: game folders ignore case and take either separator.
fn key(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A folder holding `Data/Picture/body.png`, counting its reads.
    #[derive(Default)]
    struct OneImage {
        png: Vec<u8>,
        reads: Cell<usize>,
    }

    impl StringHost for OneImage {
        fn read_file(&self, path: &str) -> Option<Vec<u8>> {
            self.reads.set(self.reads.get() + 1);
            (path == "Data/Picture/body.png").then(|| self.png.clone())
        }
    }

    fn folder() -> OneImage {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_fn(6, 4, |x, y| {
            image::Rgba([
                u8::try_from(x).unwrap(),
                u8::try_from(y).unwrap(),
                200,
                u8::try_from(x * 40).unwrap(),
            ])
        })
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
        OneImage {
            png: png.into_inner(),
            ..OneImage::default()
        }
    }

    #[test]
    fn reads_straight_rgba_and_decodes_once() {
        let (cache, folder) = (PixelCache::default(), folder());
        let at = |x, y| cache.pixel(&folder, "Picture/body.png", x, y);
        assert_eq!(at(5, 3), Some(ImagePixel::Color([5, 3, 200, 200])));
        assert_eq!(at(0, 2), Some(ImagePixel::Color([0, 2, 200, 0])));
        let outside = Some(ImagePixel::OutOfBounds {
            width: 6,
            height: 4,
        });
        for (x, y) in [(-1, 0), (0, -1), (6, 0), (0, 4)] {
            assert_eq!(at(x, y), outside, "({x}, {y})");
        }
        assert_eq!(folder.reads.get(), 1);
    }

    #[test]
    fn a_written_file_is_read_again() {
        let (cache, folder) = (PixelCache::default(), folder());
        cache.pixel(&folder, "Picture/body.png", 0, 0);
        cache.forget("Data\\Picture\\Body.png");
        cache.pixel(&folder, "Picture/body.png", 0, 0);
        assert_eq!(folder.reads.get(), 2);
    }

    #[test]
    fn a_missing_or_broken_file_has_no_pixels() {
        let cache = PixelCache::default();
        let broken = OneImage {
            png: b"not an image".to_vec(),
            ..OneImage::default()
        };
        assert_eq!(cache.pixel(&broken, "Picture/body.png", 0, 0), None);
        assert_eq!(cache.pixel(&folder(), "Picture/none.png", 0, 0), None);
    }
}
