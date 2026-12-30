//! Texture loading: hero, follower, event and picture sheets, inline images and the texture budget.

use super::*;

impl EngineHost {
    /// Draws the player with the party leader's sprite (command 270) when
    /// events change it. The hero is party slot 0 in Game.exe, so a leader
    /// taken away (removed, erased, a saved empty slot loaded) leaves the
    /// hero without a graphic until the next one is set; a leader
    /// the party never changed keeps the starting graphic.
    pub(super) fn load_leader_sprite(&mut self) {
        let leader = self.events.world.party.leader();
        if leader == self.leader_sprite {
            if self.leader_waiting {
                self.load_leader_sheet();
            }
            return;
        }
        self.leader_sprite = leader.to_owned();
        self.leader_layout = SheetLayout::from_path(&self.leader_sprite);
        self.leader_waiting = false;
        if self.leader_sprite.is_empty() {
            self.player_texture = None;
            return;
        }
        self.load_leader_sheet();
    }

    /// Loads the leader's sheet. One in the game's archive that is not
    /// fetched yet is asked for again next frame instead of reported
    /// missing.
    pub(super) fn load_leader_sheet(&mut self) {
        let Some(files) = self.files.clone() else {
            self.leader_waiting = false;
            return;
        };
        let leader = self.leader_sprite.clone();
        match load_picture_texture(&*files, &leader) {
            Some(texture) => {
                self.player_texture = Some(texture);
                self.leader_waiting = false;
            }
            None if files.is_pending(&data_path(&leader)) => self.leader_waiting = true,
            None => {
                self.leader_waiting = false;
                self.record_fault(
                    FaultCategory::MissingSprite,
                    format!("leader sprite {leader:?} not found"),
                );
            }
        }
    }

    /// Loads the sheet of each party follower (slots 1..=5 of command 270)
    /// whose sprite changed, or is still downloading; an empty slot has none.
    pub(super) fn load_follower_sprites(&mut self) {
        for slot in 0..FOLLOWER_COUNT {
            // Route command 44 on a follower writes the party slot, so the
            // party is the single source, as for the leader.
            let sprite = self.events.world.party.sprite(slot + 1);
            if sprite == self.follower_sprites[slot] {
                if self.follower_waiting[slot] {
                    self.load_follower_sheet(slot);
                }
                continue;
            }
            self.follower_sprites[slot] = sprite.to_owned();
            self.follower_layouts[slot] = SheetLayout::from_path(sprite);
            self.follower_textures[slot] = None;
            self.follower_waiting[slot] = false;
            if self.follower_sprites[slot].is_empty() {
                continue;
            }
            self.load_follower_sheet(slot);
        }
    }

    /// Loads the sheet of follower `slot`, as [`Self::load_leader_sheet`]
    /// does the leader's.
    pub(super) fn load_follower_sheet(&mut self, slot: usize) {
        let Some(files) = self.files.clone() else {
            self.follower_waiting[slot] = false;
            return;
        };
        let sprite = self.follower_sprites[slot].clone();
        match load_picture_texture(&*files, &sprite) {
            Some(texture) => {
                self.follower_textures[slot] = Some(texture);
                self.follower_waiting[slot] = false;
            }
            None if files.is_pending(&data_path(&sprite)) => self.follower_waiting[slot] = true,
            None => {
                self.follower_waiting[slot] = false;
                self.record_fault(
                    FaultCategory::MissingSprite,
                    format!("follower sprite {sprite:?} not found"),
                );
            }
        }
    }

    /// Notes which character sheets of the map's events are in the game's
    /// archive and not fetched yet ([`Self::load_event_sheets`] loads them
    /// when they arrive).
    pub(super) fn watch_event_sheets(&mut self) {
        self.waiting_sheets.clear();
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut seen = HashSet::new();
        self.waiting_sheets = self
            .map
            .events
            .iter()
            .flat_map(|event| &event.pages)
            .filter(|page| page.graphic_tile_id < 0)
            .map(|page| page.graphic_name.as_str())
            .filter(|name| !name.is_empty() && seen.insert(*name))
            .filter(|name| !self.event_textures.contains_key(*name))
            .filter(|name| {
                event_sheet_paths(name)
                    .iter()
                    .any(|path| files.is_pending(path))
            })
            .map(str::to_owned)
            .collect();
    }

    /// Loads the character sheets the events draw that are not loaded yet:
    /// those [`Self::watch_event_sheets`] found waiting that have arrived,
    /// and any a page or route command 44 (an event's or the hero's
    /// `sprite`) names that the map's load did not cover. A sheet the
    /// archive does not have is reported once and kept in
    /// [`Self::missing_sprites`]; the renderer skips a character whose sheet
    /// is not loaded.
    pub(super) fn load_event_sheets(&mut self) {
        let Some(files) = self.files.as_deref() else {
            self.waiting_sheets.clear();
            return;
        };
        let mut wanted = std::mem::take(&mut self.waiting_sheets);
        let pages = self
            .map
            .events
            .iter()
            .flat_map(|event| &event.pages)
            .filter(|page| page.graphic_tile_id < 0)
            .map(|page| page.graphic_name.as_str());
        let actors = self
            .events
            .actors
            .iter()
            .filter_map(|actor| actor.sprite.as_deref());
        // The extra sheets load like any character sheet.
        let overlays = self.overlay_sheet_names();
        for name in pages
            .chain(actors)
            .chain(self.events.hero.sprite.as_deref())
            .chain(overlays)
        {
            if !name.is_empty()
                && !self.event_textures.contains_key(name)
                && !self.missing_sprites.contains(name)
                && !wanted.iter().any(|waiting| waiting == name)
            {
                wanted.push(name.to_owned());
            }
        }
        let mut missing = Vec::new();
        // Several sheets new at once are decoded together.
        let requests = wanted
            .into_iter()
            .map(|name| {
                let paths = event_sheet_paths(&name);
                (name, paths)
            })
            .collect();
        for (name, texture) in load_textures_ahead(files, requests, self.warm_files.as_deref()) {
            if let Some(texture) = texture {
                self.event_textures.insert(name, texture);
            } else if event_sheet_paths(&name)
                .iter()
                .any(|path| files.is_pending(path))
            {
                // Asked for again next frame.
                self.waiting_sheets.push(name);
            } else {
                log::warn!("Missing or unresolvable character sprite: {name:?}");
                missing.push(name);
            }
        }
        for name in missing {
            self.record_fault(
                FaultCategory::MissingSprite,
                format!("character sprite {name:?} not found"),
            );
            self.missing_sprites.insert(name);
        }
    }

    /// The extra sheets (command 290 type 51) the hero, the followers and the events wear.
    pub(super) fn overlay_sheet_names(&self) -> impl Iterator<Item = &str> {
        self.events
            .actors
            .iter()
            .chain((0..FOLLOWER_COUNT).filter_map(|slot| self.events.follower_actor(slot)))
            .chain(std::iter::once(&self.events.hero))
            .flat_map(|actor| actor.overlay_layers().values())
            .map(String::as_str)
    }

    /// The files of the pictures in the scene now, whose images the frame needs.
    pub(super) fn shown_picture_files(&self) -> HashSet<String> {
        self.events
            .world
            .pictures
            .iter()
            .filter(|(_, picture)| is_picture_active_and_visible(picture))
            .filter_map(|(_, picture)| drawn_by_file(picture).map(str::to_owned))
            .collect()
    }

    /// Loads the image of every shown picture not loaded yet, decoding new
    /// ones concurrently, then drops the pictures that are no longer shown
    /// when the cache is over its budget ([`Self::set_texture_budget`]).
    pub(super) fn load_picture_textures(&mut self) {
        self.capture_screenshot_pictures();
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let pictures = &self.events.world.pictures;
        self.picture_budget.touch_names(
            pictures
                .iter()
                .filter(|(_, p)| is_picture_active_and_visible(p))
                .filter_map(|(_, p)| drawn_by_file(p)),
        );
        // The steady state, every shown picture loaded or given up on and
        // nothing to drop: no table to build.
        let has_unloaded = pictures.iter().any(|(_, picture)| {
            is_picture_active_and_visible(picture)
                && drawn_by_file(picture).is_some_and(|file| {
                    !SCREENSHOT_PICTURES.contains(&file)
                        && !self.picture_textures.contains_key(file)
                        && !self.missing_pictures.contains(file)
                })
        });
        if !has_unloaded && self.picture_budget.fits(&self.picture_textures) {
            return;
        }
        let shown = self.shown_picture_files();
        let mut wanted = HashSet::new();
        // A movie is not an image: a transparent pixel stands in for it.
        for file in shown.iter().filter(|file| is_video_file(file)) {
            if !self.picture_textures.contains_key(file.as_str())
                && let Ok(blank) = Texture::from_rgba(1, 1, vec![Color::TRANSPARENT])
            {
                self.bilinear_cache.get_mut().invalidate(file);
                self.filtered_pictures.invalidate(file);
                self.picture_textures.insert(file.clone(), blank);
            }
        }
        // The divisions of the first picture that asks for each file: a `<CUT/..>` is cropped
        // per cell of them.
        let mut divisions = HashMap::new();
        let requests: Vec<_> = self
            .events
            .world
            .pictures
            .iter()
            .filter(|(_, picture)| is_picture_active_and_visible(picture))
            .filter_map(|(_, picture)| drawn_by_file(picture).map(|file| (file, picture.divisions)))
            .filter(|(file, _)| {
                !SCREENSHOT_PICTURES.contains(file)
                    && !self.picture_textures.contains_key(*file)
                    && !self.missing_pictures.contains(*file)
                    && wanted.insert(*file)
            })
            // A `<CUT/..>` or `<DIV/..>` tag is no part of the file name: the file after it is
            // read, and cropped below.
            .map(|(file, picture_divisions)| {
                divisions.insert(file.to_owned(), picture_divisions);
                (file.to_owned(), vec![data_path(ImageCrop::split(file).1)])
            })
            .collect();
        let mut missing = Vec::new();
        // A file new to the screen may have been decoded ahead (`prefetch_scene`).
        for (file, texture) in load_textures_ahead(files, requests, self.warm_files.as_deref()) {
            let (crop, path) = ImageCrop::split(&file);
            let cells = divisions.get(&file).copied().unwrap_or((1, 1));
            match texture.and_then(|texture| crop_texture_divided(texture, crop, cells)) {
                Some(texture) => {
                    self.bilinear_cache.get_mut().invalidate(&file);
                    self.filtered_pictures.invalidate(&file);
                    // Loaded from the file the picture metrics read: its size is the one they
                    // would find.
                    self.image_dimensions
                        .borrow_mut()
                        .insert(file.clone(), Some((texture.width, texture.height)));
                    self.picture_textures.insert(file, texture);
                }
                // One still downloading is asked for again next frame.
                None if files.is_pending(&data_path(path)) => {}
                None => missing.push(file),
            }
        }
        for file in missing {
            self.record_fault(
                FaultCategory::MissingPicture,
                format!("picture {file:?} not found"),
            );
            self.missing_pictures.insert(file);
        }
        self.picture_budget
            .enforce(&mut self.picture_textures, &shown);
        self.drop_stale_stretches();
    }

    /// Forgets the cached stretches and filtered images of the pictures the texture budget just
    /// dropped.
    fn drop_stale_stretches(&mut self) {
        let textures = &self.picture_textures;
        self.bilinear_cache
            .get_mut()
            .retain_files(|file| textures.contains_key(file));
        self.filtered_pictures
            .retain_files(|file| textures.contains_key(file));
    }

    /// Binds the framebuffer to the pictures that show a screenshot
    /// (`<SCREENSHOT>`, `<MAP_SCREENSHOT>`): the capture is taken when the
    /// picture first shows, and dropped once nothing shows it, so showing it
    /// again captures the screen as it is then. A Show over a picture already
    /// showing a screenshot captures it again too.
    pub(super) fn capture_screenshot_pictures(&mut self) {
        let shown = |host: &Self, name: &str| {
            host.events.world.pictures.iter().any(|(_, picture)| {
                is_picture_active_and_visible(picture) && drawn_by_file(picture) == Some(name)
            })
        };
        let requested = self.events.world.pictures.take_screenshot_requests();
        for name in SCREENSHOT_PICTURES {
            if !shown(self, name) {
                self.bilinear_cache.get_mut().invalidate(name);
                self.filtered_pictures.invalidate(name);
                self.picture_textures.remove(name);
            } else if !self.picture_textures.contains_key(name)
                || requested.iter().any(|r| r == name)
            {
                // The frame last drawn, read back when the GPU drew it.
                self.sync_cpu_frame();
                if let Ok(texture) = Texture::from_rgba(
                    self.framebuffer.width,
                    self.framebuffer.height,
                    self.framebuffer.pixels.clone(),
                ) {
                    self.bilinear_cache.get_mut().invalidate(name);
                    self.filtered_pictures.invalidate(name);
                    self.picture_textures.insert(name.to_owned(), texture);
                }
            }
        }
    }

    /// Sets how many bytes of decoded pictures the host keeps (`None`: all of
    /// them; the default is 512 MiB on a desktop and 128 MiB in a browser or on Android). Over the budget, the pictures shown least
    /// recently are dropped and decoded again from the game's files when shown again; a picture
    /// on screen is never dropped, so a scene needing more than the budget keeps what it shows.
    /// What is drawn does not depend on the budget.
    pub fn set_texture_budget(&mut self, bytes: Option<usize>) {
        self.picture_budget.set_limit(bytes);
        self.set_gpu_budget(bytes);
        if let Some(warm) = &self.warm_files {
            // Images decoded ahead stay a small part of the budget.
            warm.set_decoded_limit(bytes.map(|bytes| bytes / 4));
        }
    }

    /// The budget of decoded pictures ([`Self::set_texture_budget`]).
    #[cfg(test)]
    pub(crate) fn texture_budget(&self) -> Option<usize> {
        self.picture_budget.limit()
    }

    /// How many decoded pictures were dropped to fit the budget so far.
    pub fn texture_evictions(&self) -> u64 {
        self.picture_budget.evictions()
    }

    /// Gives memory back when the operating system asks for it, whatever the texture budget.
    /// Pictures in the scene now are never dropped; the others are decoded again from the game's
    /// files when shown again, and the glyphs rasterised again when drawn, so what is drawn does
    /// not change.
    ///
    /// - [`MemoryPressureLevel::Moderate`] drops the pictures not shown for ten seconds (600
    ///   ticks).
    /// - [`MemoryPressureLevel::Critical`] and [`MemoryPressureLevel::Hidden`] drop every picture
    ///   off the scene, the glyph caches and the text pictures kept.
    ///
    /// Returns how many pictures it dropped.
    pub fn trim_memory(&mut self, level: MemoryPressureLevel) -> usize {
        let shown = self.shown_picture_files();
        let dropped = self
            .picture_budget
            .trim(&mut self.picture_textures, &shown, level);
        self.drop_stale_stretches();
        if let Some(warm) = &self.warm_files {
            warm.drop_decoded();
        }
        if level != MemoryPressureLevel::Moderate {
            self.bilinear_cache.get_mut().clear();
            self.filtered_pictures.clear();
        }
        if level != MemoryPressureLevel::Moderate {
            self.fonts.borrow().trim_glyph_caches();
            self.text_cache.get_mut().clear();
        }
        self.trim_gpu(level);
        dropped
    }

    /// Loads the icons and images of the message and the text pictures
    /// shown.
    pub(super) fn load_shown_images(&mut self) {
        let message = self.events.shown_message().map(|message| &message.lines);
        let pictures = || {
            self.events
                .world
                .pictures
                .iter()
                .filter_map(|(_, picture)| match &picture.source {
                    PictureSource::Text(text) => Some(text),
                    _ => None,
                })
        };
        let choice_images = || {
            self.events
                .shown_choices()
                .into_iter()
                .flat_map(|prompt| prompt.images.iter().flatten().map(|choice| &choice.image))
        };
        let all_images = || {
            message
                .into_iter()
                .chain(pictures())
                .flat_map(inline_images)
                .chain(choice_images())
        };
        // Everything loaded or given up on: nothing to collect.
        if all_images().all(|image| {
            self.inline_images.contains_key(image) || self.missing_images.contains(image)
        }) {
            return;
        }
        let images: Vec<InlineImage> = all_images().cloned().collect();
        self.load_inline_images(images);
    }

    /// Loads every icon and image of `text` not loaded or tried yet.
    pub fn load_images(&mut self, text: &ExpandedText) {
        let images: Vec<InlineImage> = inline_images(text).cloned().collect();
        self.load_inline_images(images);
    }

    pub(super) fn load_inline_images(&mut self, images: Vec<InlineImage>) {
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut missing = Vec::new();
        for image in images {
            if self.inline_images.contains_key(&image) || self.missing_images.contains(&image) {
                continue;
            }
            match load_inline_image(files, &image) {
                Some(texture) => {
                    self.inline_images.insert(image, texture);
                }
                None if files.is_pending(&data_path(&image.file())) => {}
                None => missing.push(image),
            }
        }
        for image in missing {
            let warning = match &image {
                InlineImage::Icon(id) => format!("icon {id} not found"),
                InlineImage::File(path) => format!("text image {path:?} not found"),
            };
            self.record_fault(FaultCategory::MissingImage, warning);
            self.missing_images.insert(image);
        }
    }

    /// The picture files that failed to load.
    pub fn missing_pictures(&self) -> &HashSet<String> {
        &self.missing_pictures
    }

    /// The character sheets that failed to load.
    pub fn missing_sprites(&self) -> &HashSet<String> {
        &self.missing_sprites
    }

    /// The icons and text images that failed to load.
    pub fn missing_images(&self) -> &HashSet<InlineImage> {
        &self.missing_images
    }
}

/// Sheets and pictures decoded several at a time, or ahead of their first use, are the ones a
/// decode of each file on its own gives.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod batched_assets {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use pretty_assertions::assert_eq;
    use wolf_core::picture::{PictureAction, PictureCommand};
    use wolf_parsers::WolfString;
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};

    use super::*;
    use crate::MemoryFiles;
    use crate::assets::{load_event_texture, load_picture_texture_divided};

    /// A PNG whose pixels depend on their place and on `seed`.
    fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
        let image = image::RgbaImage::from_fn(width, height, |x, y| {
            let low = |value: u32| value.to_le_bytes()[0];
            image::Rgba([low(x), low(y), seed, 255])
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn game_files() -> MemoryFiles {
        let mut files = MemoryFiles::new();
        for (path, seed) in [
            ("Picture/a.png", 1),
            ("Picture/b.png", 2),
            ("Picture/c.png", 3),
        ] {
            files.insert(path, png(40 + u32::from(seed), 24, seed));
        }
        for (path, seed) in [("CharaChip/one.png", 4), ("CharaChip/two.png", 5)] {
            files.insert(path, png(48, 64, seed));
        }
        files
    }

    const PICTURES: [&str; 4] = [
        "Picture/a.png",
        "<CUT/X2-20/Y1-9>Picture/b.png",
        "Picture/c.png",
        "Picture/missing.png",
    ];

    fn host_showing_pictures() -> EngineHost {
        let files = Arc::new(game_files());
        let mut host = EngineHost::new(AssetLoader::load_from(Some(files)));
        for (id, file) in (1..).zip(PICTURES) {
            host.events.world.pictures.apply(PictureCommand {
                ids: (id, id),
                delay: 0,
                action: PictureAction::Show {
                    source: PictureSource::File(file.to_owned()),
                    change: Default::default(),
                },
            });
        }
        host
    }

    /// Every picture of [`PICTURES`] loaded on its own.
    fn one_by_one() -> HashMap<String, Texture> {
        let files = game_files();
        PICTURES
            .into_iter()
            .filter_map(|file| {
                let texture = load_picture_texture_divided(&files, file, (1, 1))?;
                Some((file.to_owned(), texture))
            })
            .collect()
    }

    #[test]
    fn pictures_new_together_load_as_each_does_alone() {
        let mut host = host_showing_pictures();
        host.load_picture_textures();
        assert_eq!(host.picture_textures, one_by_one());
        assert_eq!(
            host.missing_pictures,
            HashSet::from(["Picture/missing.png".to_owned()])
        );
    }

    #[test]
    fn pictures_decoded_ahead_load_as_each_does_alone() {
        let mut host = host_showing_pictures();
        let warm = host.warm_files.clone().unwrap();
        warm.warm_with_images([], ["Picture/a.png", "Picture/b.png", "Picture/c.png"]);
        // Pixels and file bytes of the three.
        let files = game_files();
        let expected: usize = ["Picture/a.png", "Picture/b.png", "Picture/c.png"]
            .into_iter()
            .map(|path| {
                let bytes = files.read(path).unwrap();
                let (width, height) = Texture::image_dimensions(&bytes).unwrap();
                bytes.len() + (width * height * 4) as usize
            })
            .sum();
        let deadline = Instant::now() + Duration::from_secs(10);
        while warm.decoded_bytes() != expected {
            assert!(Instant::now() < deadline, "the pictures never were decoded");
            std::thread::sleep(Duration::from_millis(1));
        }
        host.load_picture_textures();
        assert_eq!(warm.decoded_bytes(), 0, "each was taken");
        assert_eq!(host.picture_textures, one_by_one());
    }

    #[test]
    fn event_sheets_new_together_load_as_each_does_alone() {
        let page = |name: &str| WolfEventPage {
            graphic_tile_id: -1,
            graphic_name: WolfString::new(name),
            direction: 2,
            frame: 1,
            opacity: 255,
            render_mode: 0,
            trigger_type: 0,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3; 3],
            move_type: 0,
            flags: 0,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        };
        let mut host = host_showing_pictures();
        let names = [
            "CharaChip/one.png",
            "CharaChip/two.png",
            "CharaChip/none.png",
        ];
        host.map.events = vec![WolfMapEvent {
            id: 1,
            name: WolfString::new("sheets"),
            x: 1,
            y: 1,
            pages: names.iter().map(|name| page(name)).collect(),
        }];
        host.load_event_sheets();

        let files = game_files();
        for name in names {
            assert_eq!(
                host.event_textures.get(name),
                load_event_texture(&files, name).as_ref(),
                "{name}"
            );
        }
        assert_eq!(
            host.missing_sprites,
            HashSet::from(["CharaChip/none.png".to_owned()])
        );
    }
}
