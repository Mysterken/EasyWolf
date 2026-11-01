// crates/wolf-host/src/engine/mem_report.rs
//! [`EngineHost::memory_report`]: the bytes the host keeps, by owner (feature `mem-stats`).

use super::EngineHost;
use crate::mem_stats::{MemReport, texture_bytes};

impl EngineHost {
    /// What this host holds in memory, row by row.
    ///
    /// Rows that the types can size are exact (pixel buffers by capacity); the parsed fonts, the
    /// databases and the map are not introspectable and show up in the `mem_report` example as
    /// allocator deltas instead.
    pub fn memory_report(&self) -> MemReport {
        let mut report = MemReport::default();
        if let Some(files) = &self.files {
            report.add("files/held", 1, files.held_bytes());
        }

        report.add_texture("tex/tileset-base", Some(&self.base_texture));
        report.add_textures("tex/autotiles", self.autotile_textures.iter().flatten());
        report.add_texture("tex/hero", self.player_texture.as_ref());
        report.add_textures("tex/followers", self.follower_textures.iter().flatten());
        report.add_textures("tex/event-sheets", self.event_textures.values());
        report.add_textures("tex/shadows", self.shadow_textures.iter().flatten());
        report.add_texture("tex/panorama", self.panorama_texture.as_ref());
        report.add_texture("tex/fog", self.fog_texture.as_ref());
        report.add_textures("tex/pictures", self.picture_textures.values());
        report.add_textures(
            "tex/transition-rules",
            self.transition_images.values().flatten(),
        );
        report.add_textures("tex/inline-images", self.inline_images.values());
        report.add_textures(
            "tex/window-skin",
            [
                &self.window_skin.window,
                &self.window_skin.cursor,
                &self.window_skin.pause,
            ]
            .into_iter()
            .flatten(),
        );

        report.add_frame("frame/framebuffer", &self.framebuffer);
        report.add_frame("frame/presentation", &self.presentation);
        if let Some(frozen) = &self.frozen_frame {
            report.add_frame("frame/frozen", frozen);
        }

        let fonts = self.fonts.borrow().memory();
        report.add("font/glyph-cache", fonts.glyphs, fonts.glyph_bytes);
        report.add(
            "font/strike-glyph-cache",
            fonts.strike_glyphs,
            fonts.strike_glyph_bytes,
        );
        report.add("font/strike-tables", fonts.fonts, fonts.strike_table_bytes);
        report.add("font/face-files", fonts.fonts, fonts.face_bytes);
        report.notes.push(format!(
            "font faces built {} times in {:.1} ms, the longest {:.1} ms",
            fonts.face_builds,
            fonts.face_build_total.as_secs_f64() * 1000.0,
            fonts.face_build_worst.as_secs_f64() * 1000.0
        ));
        report
    }

    /// The pixel bytes of the textures in the caches a budget would bound (pictures, inline
    /// images, event sheets), for tests.
    pub fn cached_texture_bytes(&self) -> usize {
        self.picture_textures
            .values()
            .chain(self.event_textures.values())
            .chain(self.inline_images.values())
            .map(texture_bytes)
            .sum()
    }
}
