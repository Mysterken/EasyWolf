//! Rendering and presentation: the scene, windows, panorama, fog and the extended frame.

use super::*;
use wolf_render::Rect;

use crate::fonts::assign_default_ui_font;
#[cfg(feature = "gpu")]
use wolf_render::choice_cursor_box;

/// Rows of `SysDataBase` type 12 that Game.exe draws a keyboard input with: the text, the input
/// method's composition background, and the underline and cursor.
const KEY_INPUT_TEXT_ROW: i32 = 10;
const KEY_INPUT_IME_ROW: usize = 11;
const KEY_INPUT_UNDERLINE_ROW: i32 = 12;

impl EngineHost {
    /// Hands the layout the system variables it reads as it breaks lines:
    /// 158 "Line Spacing". (159 "Choice Separation" is read where the
    /// choice window is placed.)
    /// The window title the game has set through system string 60, the template filled in;
    /// `None` while it is empty, when the window keeps the game's own title.
    pub fn title_bar(&self) -> Option<String> {
        let template = self
            .events
            .world
            .variables
            .system_string(SYSTEM_STRING_TITLE_BAR);
        (!template.is_empty()).then(|| {
            title_bar(
                template,
                &self.start.title_main,
                &self.start.title_plus,
                false,
            )
        })
    }

    pub(super) fn sync_text_variables(&mut self) {
        let spacing = self.system_var(SYSTEM_LINE_SPACING);
        let letters = self.system_var(SYSTEM_LETTER_SPACING);
        let mut fonts = self.fonts.borrow_mut();
        fonts.set_message_spacing(spacing);
        fonts.set_default_letter_spacing(letters);
    }

    /// Starts the text at system variable 8, the base font size the game may
    /// have changed, rather than at `Game.dat`'s: the pictures draw their
    /// text with it as the windows do.
    pub(super) fn sync_base_font_size(&self) {
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        self.fonts.borrow_mut().set_base_size(base_size);
    }

    pub(super) fn system_var(&self, n: u32) -> i32 {
        self.events.world.variables.system_var(n)
    }

    /// How the choice window is drawn this frame.
    pub(super) fn choice_look(&self) -> ChoiceLook {
        let frames = self.window_skin.cursor_frames;
        let blend = self.system_var(SYSTEM_CURSOR_BLEND);
        ChoiceLook {
            cursor: CursorLook {
                opacity: self.cursor_pulse.opacity(),
                frame: self.cursor_pulse.frame(frames),
                additive: blend != 0,
            },
            opacity: self.choice_fade.opacity(),
            cursor_shown: self.choice_fade.cursor_shown(),
        }
    }

    /// Where the choice window goes and how far apart its rows are: system
    /// variables 3, 4, 26, 27 and 159.
    pub(super) fn choice_placement(&self) -> ChoicePlacement {
        // Below version 2.30 the window has no margins: it is sized from the
        // tile size instead.
        let legacy = self.legacy_choice_window;
        ChoicePlacement {
            x: self.system_var(SYSTEM_CHOICE_WINDOW_X),
            y: self.system_var(SYSTEM_CHOICE_WINDOW_Y),
            center: self.choice_center,
            margin: (
                self.system_var(SYSTEM_CHOICE_MARGIN_X),
                self.system_var(SYSTEM_CHOICE_MARGIN_Y),
            ),
            separation: self.system_var(SYSTEM_CHOICE_SEPARATION),
            legacy_tile: legacy.then(|| self.system_var(SYSTEM_TILE_SIZE)),
        }
    }

    /// How many times larger than the logical screen the windows are laid
    /// out and drawn: retro text is laid out on the logical frame, the rest
    /// at the enlargement.
    pub(super) fn window_scale(&self) -> u32 {
        if self.ui_scale > 1 && self.fonts.borrow().font_mode() == FontMode::Retro {
            1
        } else {
            self.ui_scale
        }
    }

    /// The message window's box on the logical screen, `(left, top, width,
    /// height)`; `None` without a message.
    pub fn message_window_box(&self) -> Option<(i32, i32, i32, i32)> {
        let message = self.events.shown_message()?;
        let scale = self.window_scale();
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        let mut fonts = self.fonts.borrow_mut();
        fonts.set_base_size(base_size);
        let style = WindowStyle {
            skin: &self.window_skin,
            images: &self.inline_images,
            fonts: &fonts,
            scale,
        };
        let screen = (
            self.framebuffer.width.saturating_mul(scale),
            self.framebuffer.height.saturating_mul(scale),
        );
        let (left, top, width, height) =
            message_window_rect(screen, &message.lines, self.message_origin(), style)?;
        let scale = i32::try_from(scale.max(1)).unwrap_or(1);
        let size = |pixels: u32| i32::try_from(pixels).unwrap_or(i32::MAX) / scale;
        Some((left / scale, top / scale, size(width), size(height)))
    }

    /// The open choice window's rows as the mouse hits them, laid out as
    /// [`Self::render_windows`] draws them; `None` without a prompt.
    pub(super) fn choice_hit_layout(&self) -> Option<ChoiceHitLayout> {
        let prompt = self.events.shown_choices()?;
        let scale = self.window_scale();
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        let mut fonts = self.fonts.borrow_mut();
        fonts.set_base_size(base_size);
        let screen = (
            self.framebuffer.width.saturating_mul(scale),
            self.framebuffer.height.saturating_mul(scale),
        );
        let style = WindowStyle {
            skin: &self.window_skin,
            images: &self.inline_images,
            fonts: &fonts,
            scale,
        };
        let widths = choice_image_widths(&prompt.images, style);
        ChoiceLayout::scaled_with_images(
            &fonts,
            screen,
            &prompt.options,
            (&widths, &prompt.styles),
            prompt.cursor,
            self.choice_placement().scaled(scale),
            scale,
        )
        .map(|layout| layout.hit_layout(scale))
    }

    /// Where the message text starts: system variables 1 and 2.
    pub(super) fn message_origin(&self) -> MessageOrigin {
        MessageOrigin {
            x: self.system_var(SYSTEM_MESSAGE_WINDOW_X),
            y: self.system_var(SYSTEM_MESSAGE_WINDOW_Y),
        }
    }

    /// The continue icon drawn this frame: system variables 2, 5 and 6.
    pub(super) fn continue_look(&self) -> ContinueLook {
        ContinueLook {
            placement: ContinueIconPlacement {
                window_y: self.system_var(SYSTEM_MESSAGE_WINDOW_Y),
                x: self.system_var(SYSTEM_CONTINUE_ICON_X),
                y: self.system_var(SYSTEM_CONTINUE_ICON_Y),
            },
            frame: self.continue_icon.frame(self.window_skin.pause_frames),
        }
    }

    /// Switches to map `map_id`'s panorama and writes its number into system
    /// variable 66 ([`SYSTEM_PANORAMA_NUMBER`]); a map that keeps the
    /// current panorama leaves both.
    pub(super) fn change_panorama(&mut self, map_id: u32) {
        let Some(pick) = map_panorama_pick(&self.events.world.databases, map_id) else {
            return;
        };
        self.set_panorama_number(pick.number);
        self.apply_panorama(Some(pick.spec));
    }

    /// Writes `number` into system variable 66 as the panorama applied, so
    /// [`Self::update_panorama`] does not apply it again.
    fn set_panorama_number(&mut self, number: i32) {
        self.events
            .world
            .variables
            .system
            .insert(SYSTEM_PANORAMA_NUMBER, number);
        self.panorama_number = number;
    }

    /// Shows the panorama system variable 66 names when a script changed it
    /// since the last one applied (`121 [9000066, -1]` clears it).
    pub(super) fn update_panorama(&mut self) {
        let number = self.system_var(SYSTEM_PANORAMA_NUMBER);
        if number == self.panorama_number {
            return;
        }
        self.panorama_number = number;
        self.apply_panorama_number(number);
    }

    /// The panorama a loaded game's system variable 66 holds: `number` is
    /// written back over what the loaded map's transfer wrote, and shown.
    pub(super) fn restore_panorama(&mut self, number: i32) {
        self.set_panorama_number(number);
        self.apply_panorama_number(number);
    }

    /// Shows panorama `number`: a list row (a row the list does not have
    /// clears it), or none for -1 and any other negative number. -2 (keep)
    /// and -3 (the map's own file, which only the map's settings name) leave
    /// the panorama shown.
    fn apply_panorama_number(&mut self, number: i32) {
        match number {
            PANORAMA_KEEP | PANORAMA_FROM_FILENAME => {}
            number => {
                let spec = panorama_by_number(&self.events.world.databases, number);
                self.apply_panorama(Some(spec));
            }
        }
    }

    /// Applies what [`map_panorama`] read: `Some(None)` clears the
    /// panorama, `None` keeps the current one, and a panorama other than
    /// the current one is loaded and restarts its scroll.
    pub(super) fn apply_panorama(&mut self, change: Option<Option<MapPanoramaSpec>>) {
        let Some(change) = change else {
            return;
        };
        let Some(spec) = change else {
            self.panorama_spec = None;
            self.panorama_texture = None;
            return;
        };
        if self.panorama_spec.as_ref() == Some(&spec) {
            return;
        }
        let texture = self
            .files
            .as_deref()
            .and_then(|files| load_picture_texture(files, &spec.file));
        if texture.is_none() && self.files.is_some() {
            self.record_fault(
                FaultCategory::MissingImage,
                format!("panorama {:?} not found", spec.file),
            );
        }
        self.panorama_texture = texture;
        self.panorama_accum = (0.0, 0.0);
        self.panorama_spec = Some(spec);
    }

    /// Loads the fog variable 61 names when it changed, then scrolls it a
    /// tick.
    pub(super) fn update_fog(&mut self) {
        let world = &mut self.events.world;
        if let Some(load) = self.fog.sync(&mut world.variables, &world.databases) {
            self.load_fog(load);
        }
        // The camera's pixels; the fog's camera term is in 1/8 pixel.
        let camera = self.camera.rounded_origin();
        self.fog.step(&self.events.world.variables, camera);
    }

    /// Loads the image the fog layer asked for. A missing image, a row the
    /// list does not have and an empty image are reported once, and the fog
    /// is not drawn. An image smaller than the screen is tiled.
    pub(super) fn load_fog(&mut self, load: FogLoad) {
        self.fog_texture = None;
        let file = match load {
            FogLoad::Clear => return,
            FogLoad::RowMissing(number) => {
                self.record_fault(
                    FaultCategory::MissingImage,
                    format!("changed to fog image {number}, but picture cannot be found!"),
                );
                return;
            }
            FogLoad::Image(file) => file,
        };
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let Some(texture) = load_picture_texture(files, &file) else {
            self.record_fault(
                FaultCategory::MissingImage,
                format!("fog {file:?} not found"),
            );
            return;
        };
        let screen = (self.framebuffer.width, self.framebuffer.height);
        if self
            .fog
            .image_ready((texture.width, texture.height), screen)
            .is_err()
        {
            self.record_fault(
                FaultCategory::MissingImage,
                format!("fog {file:?} has no pixels"),
            );
            return;
        }
        self.fog_texture = Some(texture);
    }

    /// How the fog is blended: variable 64's mode and the alpha variable
    /// 65 gives.
    pub(super) fn fog_blend(&self) -> (FogBlend, u8) {
        (
            FogBlend::from_variable(self.system_var(SYSTEM_FOG_BLEND)),
            fog_alpha(self.system_var(SYSTEM_FOG_OPACITY), FOG_SCREEN_DARKENING),
        )
    }

    /// Loads the fonts the game names: the game's own, then the host's
    /// (see [`crate::fonts`]).
    pub(super) fn assign_fonts(&mut self) {
        assign_fonts_on_demand(
            &mut self.fonts.borrow_mut(),
            &self.font_names,
            &self.game_fonts,
            self.system_fonts,
            &self.events.compat,
        );
        let [.., ui] = &self.font_overrides;
        if !ui.is_empty() {
            assign_default_ui_font(
                &mut self.fonts.borrow_mut(),
                ui,
                &self.game_fonts,
                self.system_fonts,
                &self.events.compat,
            );
        }
    }

    /// Makes the host's installed fonts available to the game: slots whose
    /// family the game folder does not hold are looked up among them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_system_fonts(&mut self) {
        self.system_fonts = Some(FontLibrary::system_ref);
        self.assign_fonts();
    }

    /// Adds font files found outside the `Data` folder (the game folder's
    /// own) to the game's fonts and loads the families the game names from
    /// them.
    pub fn add_game_fonts(&mut self, fonts: impl IntoIterator<Item = Vec<u8>>) {
        for bytes in fonts {
            self.game_fonts.add_font_data(bytes);
        }
        self.assign_fonts();
    }

    /// Loads the TrueType or OpenType font in `bytes` into font `slot`
    /// (`0..=3`: the primary font and the sub-fonts `\font[1..=3]`),
    /// replacing what the lookup of the game's families put there, or going
    /// beneath a stand-in for Segoe UI. One that does not parse is warned of.
    pub fn set_font(&mut self, slot: usize, bytes: &[u8]) {
        let loaded = self.fonts.borrow_mut().load_given_font(slot, bytes);
        if let Err(error) = loaded {
            (self.warn)(&format!("font slot {slot} not loaded: {error}"));
        }
    }

    /// The font family `Game.dat` names for `slot` (`0..=3`); empty when it
    /// names none.
    pub fn font_name(&self, slot: usize) -> &str {
        self.font_names.get(slot).map_or("", String::as_str)
    }

    /// The face the primary font gets at `lf_weight` (GDI's `lfWeight`, system
    /// variable 125 times 100; the engine loads it at
    /// `DEFAULT_UI_FONT_WEIGHT`), from the game's fonts and then the host's.
    pub fn primary_face_at(&self, lf_weight: u16) -> Option<FontFace> {
        primary_face(
            self.font_name(0),
            &self.game_fonts,
            self.system_fonts.map(|host| host()),
            fontdb::Weight(lf_weight),
            &self.events.compat,
        )
    }

    /// Draws the windows at [`HIGH_RES_UI_SCALE`] times the scene's size
    /// when the game is no larger than 320 x 240: `Game.exe` blits the
    /// 320 x 240 scene 2x to its 640 x 480 back buffer and
    /// draws the message and choice windows and their text there, at the
    /// window's resolution, so 16-pixel text stays 16 pixels
    /// instead of becoming 32 blocky ones. Larger games keep one scale.
    pub fn use_high_res_ui(&mut self) {
        self.set_ui_scale(native_text_scale(
            self.framebuffer.width,
            self.framebuffer.height,
        ));
    }

    /// Draws the windows `scale` times larger than the scene (at least 1);
    /// [`Self::presentation`] is the frame to show.
    pub(crate) fn set_ui_scale(&mut self, scale: u32) {
        let scale = scale.max(1);
        if scale != self.ui_scale {
            // The frame shown is another one, rendered or not.
            self.frame_generation = self.frame_generation.wrapping_add(1);
        }
        self.ui_scale = scale;
    }

    /// Turns "Extend Map" on for a screen of shape `aspect` (width over height), or off with `None`.
    /// While on, a screen wider or taller than the game's draws more of the map around the game's
    /// frame: see [`Self::shown_frame`].
    pub fn set_extend_aspect(&mut self, aspect: Option<f32>) {
        let aspect = aspect.filter(|aspect| aspect.is_finite() && *aspect > 0.0);
        let changed = aspect != self.extend_aspect;
        if changed {
            self.frame_generation = self.frame_generation.wrapping_add(1);
        }
        self.extend_aspect = aspect;
        if self.extend_aspect.is_none() {
            self.extended_scene = None;
        }
        if changed {
            // The camera is clamped to the view the screen shows: follow the hero again.
            self.update_camera();
        }
    }

    /// The frame to show on a screen of the shape given to [`Self::set_extend_aspect`]: the map
    /// scene as far as that shape reaches, and the game's own frame ([`Self::presentation`]:
    /// pictures, windows, the transition) in the middle of it, so nothing but the map grows. `None`
    /// when "Extend Map" is off, the screen has the game's shape, or the frame has no map scene to
    /// extend (a frozen screen, a transition's first run, a zoomed map, which stays inside the
    /// game's frame).
    #[cfg(test)]
    pub(crate) fn extended_frame(&mut self) -> Option<&FrameBuffer> {
        self.extended_scene.as_ref()?;
        self.composite_extended_output();
        if self.ui_scale > 1 {
            Some(&self.extended_output)
        } else {
            self.extended_scene.as_ref()
        }
    }

    /// Enlarges [`Self::extended_scene`] by the UI scale into [`Self::extended_output`] and puts
    /// the game's own frame ([`Self::presentation`]) in its middle; at the scale 1 the scene is
    /// the output, and only the middle is written. [`Self::render`] does this
    /// whenever the scene is extended.
    pub(super) fn composite_extended_output(&mut self) {
        let factor = self.ui_scale.max(1);
        if factor == 1 {
            // The scene is already at the output's size and holds the margins: the game's frame
            // goes into its middle, and the scene is what is shown.
            if let Some(scene) = self.extended_scene.as_mut() {
                let left = scene.width.saturating_sub(self.framebuffer.width) / 2;
                let top = scene.height.saturating_sub(self.framebuffer.height) / 2;
                scene.copy_from(
                    &self.framebuffer,
                    i32::try_from(left).unwrap_or(i32::MAX),
                    i32::try_from(top).unwrap_or(i32::MAX),
                );
            }
            return;
        }
        // The game's frame in the scene's own pixels: it is drawn over the middle of the output,
        // so only the margins around it are enlarged from the scene.
        let (inner_w, inner_h) = {
            let shown = self.presentation();
            (shown.width / factor, shown.height / factor)
        };
        let Some(scene) = self.extended_scene.as_ref() else {
            return;
        };
        scene.upscale_margins_into(factor, (inner_w, inner_h), &mut self.extended_output);
        // The margin is a whole number of scene pixels ([`Camera2D::extended_size`] extends by an
        // even number), so the game's frame meets the enlarged margins exactly.
        let left = scene.width.saturating_sub(inner_w) / 2 * factor;
        let top = scene.height.saturating_sub(inner_h) / 2 * factor;
        let (left, top) = (
            i32::try_from(left).unwrap_or(i32::MAX),
            i32::try_from(top).unwrap_or(i32::MAX),
        );
        // `shown` borrows `self`; the copy needs the output apart from it.
        let mut output = std::mem::replace(&mut self.extended_output, FrameBuffer::new(0, 0));
        output.copy_from(self.presentation(), left, top);
        self.extended_output = output;
    }

    /// The frame to present: the extended frame when "Extend Map" has one ([`Self::render`]
    /// composes it), else [`Self::presentation`].
    pub fn shown_frame(&self) -> &FrameBuffer {
        match self.extended_scene.as_ref() {
            Some(_) if self.ui_scale > 1 => &self.extended_output,
            Some(scene) => scene,
            None => self.presentation(),
        }
    }

    /// The game's screen in its own pixels: what the pointer's positions and the game's mouse
    /// variables are in.
    pub fn resolution(&self) -> (u32, u32) {
        (self.framebuffer.width, self.framebuffer.height)
    }

    /// The size, in the game's pixels, of the scene [`Self::shown_frame`] shows: the extended
    /// scene's when "Extend Map" has one, else [`Self::resolution`]. The game's screen is in the
    /// middle of it ([`ViewRect::map_extended`](crate::ViewRect::map_extended)).
    pub fn scene_size(&self) -> (u32, u32) {
        self.extended_scene
            .as_ref()
            .map_or_else(|| self.resolution(), |scene| (scene.width, scene.height))
    }

    /// The frame to show: the scene with the windows drawn at their
    /// resolution ([`Self::framebuffer`] itself at scale 1).
    pub fn presentation(&self) -> &FrameBuffer {
        if self.ui_scale > 1 {
            &self.presentation
        } else {
            &self.framebuffer
        }
    }

    /// Composites the current state into [`EngineHost::framebuffer`]: the
    /// map's events as shown by their active page, and the player, which is
    /// drawn over events on its own row, shaken (commands 280 and 290),
    /// zoomed and toned; then the
    /// pictures, in ascending ID; then the screen flash (command 151 bit
    /// 24); then the message and choice windows, if any, on
    /// [`Self::presentation`], and the pictures from 100,000; last, the
    /// frozen frame of a running transition, over all of it.
    pub fn render(&mut self) {
        self.render_frame_at(1.0, Duration::ZERO, None);
    }

    /// [`Self::render`] for a display that draws between two ticks. `alpha` is how far the frame
    /// is from the tick before the last one (0.0) to the last one (1.0): with
    /// [`Self::frame_interpolation`] on, the camera, the characters, the panorama, the fog and
    /// the moving pictures are drawn that far along, and a jump (a transfer, a teleport) is
    /// drawn at once. `render_dt`, the time since the previous frame, moves
    /// [`Self::camera_smoothing`] on. `output_size` is the size in display pixels the frame is
    /// shown at (`output_size`): with [`Self::subpixel_scrolling`] on, a GPU renderer
    /// draws a scene frame at that size.
    ///
    /// Only what is drawn changes, never the game's state.
    pub fn render_frame_at(
        &mut self,
        alpha: f32,
        render_dt: Duration,
        output_size: Option<(u32, u32)>,
    ) {
        let watch = Stopwatch::start();
        self.prepare_presentation(alpha, render_dt, output_size);
        self.sync_screen_mask();
        self.sync_video_textures_for_cpu();
        self.filtered_pictures
            .prepare(&self.events.world.pictures, &self.picture_textures);
        self.phase_work.scene_prep_us = 0;
        self.phase_work.ui_us = 0;
        if !self.render_on_gpu() {
            self.render_cpu_frame();
        }
        self.finish_presentation();
        self.publish_phases(watch.elapsed_us());
    }

    /// The frame of [`Self::render`].
    pub(super) fn render_frame(&mut self) {
        self.sync_text_variables();
        if self.boot_veil {
            // A load on the first tick restores a scene the player never saw, and the game
            // goes on to its title: the screen stays blank while the fade runs, with neither
            // the restored pictures nor the map behind them. The picture `Game.dat` names for the
            // start, when there is one, fills it.
            self.framebuffer.clear(self.clear_color);
            if let Some(picture) = &self.boot_loading_texture {
                let screen = (
                    i32::try_from(self.framebuffer.width).unwrap_or(i32::MAX),
                    i32::try_from(self.framebuffer.height).unwrap_or(i32::MAX),
                );
                let whole = Rect::new(0, 0, picture.width, picture.height);
                picture.blit_rect_stretched(
                    &mut self.framebuffer,
                    (0, 0, screen.0, screen.1),
                    whole,
                    u8::MAX,
                );
            }
            self.upscale_scene();
            self.extended_scene = None;
            self.frame_generation = self.frame_generation.wrapping_add(1);
            return;
        }
        if self.render_scene() {
            let windows = Stopwatch::start();
            self.render_windows();
            self.phase_work.ui_us = windows.elapsed_us().unwrap_or(0);
            self.render_late_pictures();
            // Every picture of the frame is drawn: the text pictures it did not draw are let go.
            self.text_cache.get_mut().end_frame();
            // Game.exe blends the frozen screen over the whole frame, windows and the pictures
            // from 100,000 included (its draw comes after the scene's, whose tail
            // draws them): a load at boot fades the saved scene in from black instead of
            // showing its interface at full strength for the first frame.
            self.draw_transition();
            if self.extended_scene.is_some() {
                self.composite_extended_output();
            }
        } else {
            // A frozen screen or a transition's first run has no map to extend.
            self.extended_scene = None;
        }
        self.frame_generation = self.frame_generation.wrapping_add(1);
    }

    /// Which frame [`Self::render`] last produced, counting up from a number that is this host's
    /// own and not another's: a front end
    /// that uploaded the frame of this generation (at the size it still has) shows the same pixels
    /// again without uploading them again. Changes too when the frame shown changes without a
    /// render (the UI scale, "Extend Map", the scene renderer attached or detached). A CPU frame
    /// advances it at every render (but see [`Self::set_repeated_frames_detected`]); a GPU frame
    /// only when the renderer drew one, so it stays while the scene stands still.
    pub fn frame_generation(&self) -> u64 {
        self.frame_generation
    }

    /// Brings the rasterized screen mask up to date with the mask's writes (command 290 target
    /// 3), loading the images they read; dropped while the mask is inactive.
    pub(super) fn sync_screen_mask(&mut self) {
        let mask = &self.events.world.mask;
        if !mask.active {
            self.screen_mask = None;
            return;
        }
        let size = self.resolution();
        if self
            .screen_mask
            .as_ref()
            .is_some_and(|(ops, at, _)| *ops == mask.ops && *at == size)
        {
            return;
        }
        let ops = mask.ops.clone();
        self.load_mask_textures(&ops);
        let textures = &self.mask_textures;
        let image = |file: &str| textures.get(file).and_then(Option::as_ref);
        let rasterized = ScreenMask::rasterize(size, &ops, &image);
        // An image still downloading: rasterized again next frame (no write is empty).
        let settled = ops.iter().all(|op| match op {
            MaskOp::Write { file, .. } => textures.contains_key(file),
            _ => true,
        });
        let key = if settled { ops } else { Vec::new() };
        self.screen_mask = Some((key, size, rasterized));
    }

    /// Loads the images of the mask writes `ops` not loaded yet.
    fn load_mask_textures(&mut self, ops: &[MaskOp]) {
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut wanted = HashSet::new();
        let requests: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                MaskOp::Write { file, .. } => Some(file.as_str()),
                _ => None,
            })
            .filter(|file| !self.mask_textures.contains_key(*file) && wanted.insert(*file))
            .map(|file| (file.to_owned(), vec![data_path(file)]))
            .collect();
        let mut missing = Vec::new();
        for (file, texture) in load_textures(files, requests) {
            if texture.is_none() {
                if files.is_pending(&data_path(&file)) {
                    // Still downloading: asked for again next frame.
                    continue;
                }
                missing.push(file.clone());
            }
            self.mask_textures.insert(file, texture);
        }
        for file in missing {
            self.record_fault(
                FaultCategory::MissingPicture,
                format!("mask image {file:?} not found"),
            );
        }
    }

    /// The screen mask the pictures are clipped by: `None` while it is inactive.
    pub(super) fn picture_mask(&self) -> Option<&ScreenMask> {
        cached_mask(&self.screen_mask, self.events.world.mask.active)
    }

    /// The screen mask the map scene is clipped by, under a map zoom as without one: the
    /// zoomed map is drawn straight into the frame, and the mask stays at its screen place.
    pub(super) fn scene_mask(&self) -> Option<SceneMask<'_>> {
        self.picture_mask().map(|mask| SceneMask {
            mask,
            map: self.events.world.mask.map_mask,
        })
    }

    /// The pictures drawn after the windows ([`PictureSlot::AfterWindows`]).
    pub(super) fn render_late_pictures(&mut self) {
        // Both orders draw them, after the windows: the loading screen and
        // the battle scenes of the Basic System are pictures from 100,000.
        self.sync_base_font_size();
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let scale = self.ui_scale;
        let scroll = self.view_camera().rounded_origin();
        let shown = if scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        };
        PictureLayer {
            fonts: &fonts,
            pictures: self.motion.pictures(&self.events.world.pictures),
            textures: &self.picture_textures,
            images: &self.inline_images,
            scroll,
            origin: (0, 0),
            scale,
            order: self.picture_order,
            bilinear: self.picture_bilinear,
            bilinear_cache: Some(&self.bilinear_cache),
            filtered: Some(&self.filtered_pictures),
            text_cache: Some(&self.text_cache),
            mask: cached_mask(&self.screen_mask, self.events.world.mask.active),
            attached: Some(&self.attached_pictures),
            pattern_last_cell: self.events.compat.picture_pattern_last_cell,
            picture_box: self.events.compat.picture_box,
            pma_textures: self.events.compat.pma_picture_textures,
            centre_sampling: self.events.compat.nearest_pixel_centre,
        }
        .draw(shown, PictureSlot::AfterWindows);
    }

    /// Enlarges the scene into [`Self::presentation`] when the windows are
    /// drawn larger than it: what is drawn from here on, the
    /// pictures included, is at presentation resolution.
    pub(super) fn upscale_scene(&mut self) {
        if self.ui_scale > 1 {
            self.framebuffer
                .upscale_into(self.ui_scale, &mut self.presentation);
        }
    }

    /// The scene without the windows, on the frame shown. `false` when
    /// nothing is to be drawn over it: a frozen screen, or a transition's
    /// first run.
    pub(super) fn render_scene(&mut self) -> bool {
        if self.render_held_frame() {
            return false;
        }
        let (shaken, extended_camera) = self.draw_world();
        self.draw_scene_overlays(&shaken, extended_camera.as_ref());
        self.draw_screen_pictures();
        true
    }

    /// Shows what stands in for the scene, `true` when it does: a frozen screen is not drawn (the
    /// frame kept shows), and command 130 mode 2's first run shows nothing but the transition, over
    /// the cleared screen (the engine's clear color; provisional, not confirmed in Game.exe).
    fn render_held_frame(&mut self) -> bool {
        if self.events.world.screen_transition.frozen
            && let Some(frozen) = &self.frozen_frame
        {
            if self.ui_scale > 1 {
                self.presentation.clone_from(frozen);
            } else {
                self.framebuffer.clone_from(frozen);
            }
            return true;
        }
        if self.events.world.screen_transition.hides_scene() {
            self.framebuffer.clear(self.clear_color);
            self.upscale_scene();
            self.draw_transition();
            return true;
        }
        false
    }

    /// Draws the map, its characters and the pictures inside the scene, toned, into the game's
    /// frame (or the wide scene of "Extend Map"). Returns the shaken camera and the wide one.
    fn draw_world(&mut self) -> (Camera2D, Option<Camera2D>) {
        let prep = Stopwatch::start();
        let (shaken, extended_camera) = self.scene_cameras();
        self.place_presented_attached_pictures(&shaken);
        self.set_font_variables();
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        // Moved out while the scene borrows `self`, and back once it is drawn.
        let mut framebuffer = std::mem::take(&mut self.framebuffer);
        let mut extended = self.extended_scene.take();
        // Last frame's list, emptied, for its allocation.
        let mut entities = recycle(std::mem::take(&mut self.entity_scratch));
        let mut owners = std::mem::take(&mut self.owner_scratch);
        // Not borrowed from `self`'s font cell for longer than the drawing.
        self.sync_base_font_size();
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        self.collect_presented_entities(&mut entities, &mut owners);
        let scene = self.world_scene(&entities);
        let inside = self.picture_layer(&fonts, 1);
        let zoom = &self.events.world.map_zoom;
        let map_zoom_bilinear = self.system_var(SYSTEM_MAP_ZOOM_SMOOTH) == 1;
        let prep_us = prep.elapsed_us().unwrap_or(0);
        draw_scene_frame(
            (&mut framebuffer, &mut extended),
            &scene,
            inside,
            &SceneFrame {
                shaken: &shaken,
                wide: extended_camera.as_ref(),
                nominal,
                clear_color: self.clear_color,
                tone: SceneTone::new(
                    self.events.world.screen_tone.offsets(),
                    self.events.compat.negative_picture_screen_tone,
                ),
                order: self.picture_order,
                zoom: (zoom.center(), zoom.percent()),
                // The map zoom filter is system variable 122 (0 nearest, 1 bilinear);
                // `settings_bytes[18]` is for pictures only.
                bilinear: map_zoom_bilinear,
            },
        );
        drop(fonts);
        let entities = recycle(entities);
        owners.clear();
        self.owner_scratch = owners;
        self.framebuffer = framebuffer;
        self.extended_scene = extended;
        self.entity_scratch = entities;
        self.phase_work.scene_prep_us = self.phase_work.scene_prep_us.saturating_add(prep_us);
        (shaken, extended_camera)
    }

    /// The map scene with `entities` ([`Self::collect_world_entities`]): the tile map, the
    /// panorama and the fog as they are now.
    pub(super) fn world_scene<'a>(&'a self, entities: &'a [RenderEntity<'a>]) -> Scene<'a> {
        let (fog_blend, fog_alpha_value) = self.fog_blend();
        Scene {
            tilemap: TileMapView {
                map: &self.map,
                tileset: &self.tileset,
                texture: &self.base_texture,
                autotile_textures: &self.autotile_textures,
                autotile_frame: self.autotile_frame,
                tile_size: self.tile_size,
                // A looping map shows the other side's tiles past its edge.
                map_loop: self.events.map_loop,
            },
            entities,
            panorama: self
                .panorama_texture
                .as_ref()
                .zip(self.panorama_spec.as_ref())
                .map(|(texture, spec)| Panorama {
                    texture,
                    accum: self.view_panorama_accum(),
                    scroll_flag: spec.scroll_flag,
                }),
            mask: self.scene_mask(),
            fog: self
                .fog_texture
                .as_ref()
                .filter(|_| self.fog.is_drawn())
                .map(|texture| Fog {
                    texture,
                    origin: (0, 0),
                    shift: self.view_fog_shift(),
                    blend: fog_blend,
                    alpha: fog_alpha_value,
                }),
            character_pictures: None,
        }
    }

    /// The pictures as drawn on a surface `scale` times the game's frame, with the frame at its
    /// top-left: the layer every draw of the frame's pictures goes through.
    pub(super) fn picture_layer<'a>(
        &'a self,
        fonts: &'a FontEngine,
        scale: u32,
    ) -> PictureLayer<'a> {
        PictureLayer {
            fonts,
            pictures: self.motion.pictures(&self.events.world.pictures),
            textures: &self.picture_textures,
            images: &self.inline_images,
            scroll: self.picture_scroll(),
            origin: (0, 0),
            scale,
            order: self.picture_order,
            bilinear: self.picture_bilinear,
            bilinear_cache: Some(&self.bilinear_cache),
            filtered: Some(&self.filtered_pictures),
            text_cache: Some(&self.text_cache),
            mask: cached_mask(&self.screen_mask, self.events.world.mask.active),
            attached: Some(&self.attached_pictures),
            pattern_last_cell: self.events.compat.picture_pattern_last_cell,
            picture_box: self.events.compat.picture_box,
            pma_textures: self.events.compat.pma_picture_textures,
            centre_sampling: self.events.compat.nearest_pixel_centre,
        }
    }

    /// The cameras the scene is drawn with: the camera moved by the screen shake (which moves
    /// the map and its characters), and the wide camera of "Extend Map" around it (none while
    /// the map is zoomed).
    pub(super) fn scene_cameras(&self) -> (Camera2D, Option<Camera2D>) {
        let zoom = &self.events.world.map_zoom;
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        let shaken = self
            .view_camera()
            .shifted(self.events.world.screen_shake.offset(tile_size));
        let extended = extended_view(
            self.extend_aspect.filter(|_| zoom.is_neutral()),
            nominal,
            &shaken,
        );
        (shaken, extended)
    }

    /// The map scroll the pictures linked to it follow: the camera, in whole pixels.
    fn picture_scroll(&self) -> (i32, i32) {
        self.view_camera().rounded_origin()
    }

    /// The text shadow and the font thickness the fonts read from their system variables.
    pub(super) fn set_font_variables(&self) {
        self.fonts
            .borrow_mut()
            .set_shadow_variable(self.system_var(SYSTEM_TEXT_SHADOW));
        self.fonts
            .borrow_mut()
            .set_thickness_variable(self.system_var(SYSTEM_FONT_THICKNESS));
    }

    /// Over the drawn scene: the tap's pulse (over the map, under the pictures and windows),
    /// the developer overlays, then the game's frame cut from the wide scene.
    fn draw_scene_overlays(&mut self, shaken: &Camera2D, wide: Option<&Camera2D>) {
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        if let Some(ring) = &self.tap_ring {
            let zoom = &self.events.world.map_zoom;
            let zoom = (zoom.center(), zoom.percent());
            match (self.extended_scene.as_mut(), wide) {
                (Some(frame), Some(camera)) => ring.draw(frame, camera, zoom),
                _ => ring.draw(&mut self.framebuffer, shaken, zoom),
            }
        }
        if self.show_collision || self.show_event_ids {
            match (self.extended_scene.take(), wide) {
                (Some(mut frame), Some(camera)) => {
                    self.draw_debug_overlays(&mut frame, camera);
                    self.extended_scene = Some(frame);
                }
                _ => {
                    let mut frame =
                        std::mem::replace(&mut self.framebuffer, FrameBuffer::new(0, 0));
                    self.draw_debug_overlays(&mut frame, shaken);
                    self.framebuffer = frame;
                }
            }
        }
        if let (Some(wide), Some(frame)) = (wide, self.extended_scene.as_ref()) {
            // The game's frame is the middle of the wide scene, which is all of it drawn.
            let (left, top) = extended_inset(wide, nominal);
            self.framebuffer.copy_region_from(
                frame,
                u32::try_from(left).unwrap_or(0),
                u32::try_from(top).unwrap_or(0),
            );
        }
    }

    /// The screen-space pictures (from ID 0) and the flash, on the frame shown. Game.exe draws
    /// the pictures on its presentation surface: their text is rasterized at its size there.
    fn draw_screen_pictures(&mut self) {
        // Not `upscale_scene`: the layer borrows the pictures.
        if self.ui_scale > 1 {
            self.framebuffer
                .upscale_into(self.ui_scale, &mut self.presentation);
        }
        self.sync_base_font_size();
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let scroll = self.picture_scroll();
        let scale = self.ui_scale;
        let layer = PictureLayer {
            fonts: &fonts,
            pictures: self.motion.pictures(&self.events.world.pictures),
            textures: &self.picture_textures,
            images: &self.inline_images,
            scroll,
            origin: (0, 0),
            scale,
            order: self.picture_order,
            bilinear: self.picture_bilinear,
            bilinear_cache: Some(&self.bilinear_cache),
            filtered: Some(&self.filtered_pictures),
            text_cache: Some(&self.text_cache),
            mask: cached_mask(&self.screen_mask, self.events.world.mask.active),
            attached: Some(&self.attached_pictures),
            pattern_last_cell: self.events.compat.picture_pattern_last_cell,
            picture_box: self.events.compat.picture_box,
            pma_textures: self.events.compat.pma_picture_textures,
            centre_sampling: self.events.compat.nearest_pixel_centre,
        };
        let shown = if scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        };
        layer.draw(shown, PictureSlot::AfterScene);
        if let Some((color, alpha)) = self.events.world.screen_tone.flash_overlay() {
            apply_screen_flash(shown, color, alpha);
        }
    }

    /// The developer overlays over a scene drawn with `camera` into `frame`: the tiles the hero
    /// cannot stand on tinted ("Show Collision": off the map, blocked by the tileset or held by
    /// a solid event) and each map event's ID at its tile ("Show Event IDs").
    pub(super) fn draw_debug_overlays(&self, frame: &mut FrameBuffer, camera: &Camera2D) {
        let tile = self.tile_size.max(1);
        let tile_px = i32::try_from(tile).unwrap_or(i32::MAX);
        let at = |tx: i32, ty: i32| {
            camera.world_to_screen(
                tx.saturating_mul(tile_px) as f32,
                ty.saturating_mul(tile_px) as f32,
            )
        };
        if self.show_collision {
            let world = MapCollision::new(&self.map, &self.tileset);
            let solid: HashSet<(i32, i32)> = self
                .events
                .solid_event_tiles(&self.map.events)
                .into_iter()
                .collect();
            let (left, top) = camera.rounded_origin();
            let (width, height) = (
                i32::try_from(frame.width).unwrap_or(i32::MAX),
                i32::try_from(frame.height).unwrap_or(i32::MAX),
            );
            let columns = left.div_euclid(tile_px)..=left.saturating_add(width).div_euclid(tile_px);
            let rows = top.div_euclid(tile_px)..=top.saturating_add(height).div_euclid(tile_px);
            let cells = rows.flat_map(|ty| columns.clone().map(move |tx| (tx, ty)));
            for (tx, ty) in cells {
                let blocked =
                    !world.on_map(tx, ty) || !world.can_land(tx, ty) || solid.contains(&(tx, ty));
                if blocked {
                    let (x, y) = at(tx, ty);
                    debug_overlay::tint_tile(
                        frame,
                        x,
                        y,
                        tile,
                        debug_overlay::BLOCKED_FILL,
                        debug_overlay::BLOCKED_BORDER,
                    );
                }
            }
        }
        if self.show_event_ids {
            for (index, event) in self.map.events.iter().enumerate() {
                let (tx, ty) = self.events.event_position(index, event);
                let (x, y) = at(tx, ty);
                debug_overlay::label(
                    frame,
                    &format!("#{}", event.id),
                    x,
                    y,
                    debug_overlay::LABEL_TEXT,
                    debug_overlay::LABEL_PILL,
                );
            }
        }
    }

    /// The frame the windows are drawn on: the presentation when it is enlarged, else the
    /// game's frame.
    fn shown_frame_mut(&mut self) -> &mut FrameBuffer {
        if self.ui_scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        }
    }

    /// The open text input box: its entry, its place (system variables of the keyboard
    /// input's position) and its colors from the window skin.
    fn key_input_view(&self) -> Option<(&TextEntry, (i32, i32), EntryColors)> {
        let entry = self.text_entry.as_ref()?;
        let skin = &self.window_skin;
        let colors = EntryColors {
            text: skin.text_color(KEY_INPUT_TEXT_ROW),
            ime_bg: skin.text_colors.get(KEY_INPUT_IME_ROW).copied(),
            underline: skin.text_color(KEY_INPUT_UNDERLINE_ROW),
            // The cursor takes the text color.
            cursor: skin.text_color(KEY_INPUT_TEXT_ROW),
        };
        let at = (
            self.system_var(SYSTEM_KEYBOARD_INPUT_X),
            self.system_var(SYSTEM_KEYBOARD_INPUT_Y),
        );
        Some((entry, at, colors))
    }

    /// How the windows are drawn: how many times what is drawn is enlarged onto the frame
    /// shown, and the scale it is drawn at. Retro text is drawn small and enlarged.
    pub(super) fn window_scaling(&self) -> (u32, u32) {
        let retro = self.ui_scale > 1 && self.fonts.borrow().font_mode() == FontMode::Retro;
        if retro {
            (self.ui_scale, 1)
        } else {
            (1, self.ui_scale)
        }
    }

    /// Where [`Self::draw_windows_on`] puts the choice cursor of a `shown`-sized frame, on the
    /// surface it draws on (before any retro enlargement): its box's top-left and size.
    #[cfg(feature = "gpu")]
    pub(super) fn choice_cursor_place(
        &self,
        shown: (u32, u32),
    ) -> Option<((i32, i32), (u32, u32))> {
        let prompt = self.events.shown_choices()?;
        let (enlargement, scale) = self.window_scaling();
        let surface = (shown.0 / enlargement.max(1), shown.1 / enlargement.max(1));
        let placement = self.choice_placement().scaled(scale);
        let fonts = self.fonts.borrow();
        let style = WindowStyle {
            skin: &self.window_skin,
            images: &self.inline_images,
            fonts: &fonts,
            scale,
        };
        choice_cursor_box(
            surface,
            (&prompt.options, &prompt.images, &prompt.styles),
            prompt.cursor,
            placement,
            style,
        )
    }

    /// The message and choice windows and the input box, over the frame
    /// shown.
    pub(super) fn render_windows(&mut self) {
        let target = std::mem::take(self.shown_frame_mut());
        let target = self.draw_windows_on(target, WindowsPass::All);
        *self.shown_frame_mut() = target;
    }

    /// Draws the message and choice windows and the input box over `target`, a frame of the
    /// size shown, as `pass` says, and returns it.
    pub(super) fn draw_windows_on(
        &mut self,
        mut target: FrameBuffer,
        pass: WindowsPass,
    ) -> FrameBuffer {
        // Retro text (`Game.dat` font mode 2) is laid out and drawn at the
        // logical size and the frame is enlarged afterwards: the
        // windows are drawn on the logical frame and only what they change
        // is enlarged into the presentation.
        let (enlargement, scale) = self.window_scaling();
        let retro = enlargement > 1;
        // The logical frame and its copy are last frame's, for their allocations.
        let (mut logical, mut before) = std::mem::take(&mut self.retro_frames);
        let presentation = retro.then(|| {
            target.downscale_nearest_into(enlargement, &mut logical);
            std::mem::replace(&mut target, std::mem::take(&mut logical))
        });
        let drawn_over = retro.then(|| {
            before.clone_from(&target);
            before
        });
        let kept_glyphs = std::mem::take(&mut self.deferred_glyphs);
        // Not borrowed from `self`, which the window looks need.
        let font_engine = Rc::clone(&self.fonts);
        // The windows start their text at system variable 8, not at
        // `Game.dat`'s base font size.
        let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
        font_engine.borrow_mut().set_base_size(base_size);
        let fonts = font_engine.borrow();
        let look = self.choice_look();
        let placement = self.choice_placement().scaled(scale);
        let mut continue_look = self.continue_look();
        continue_look.placement = continue_look.placement.scaled(scale);
        let message = self.events.shown_message();
        let choices = self.events.shown_choices();
        let style = WindowStyle {
            skin: &self.window_skin,
            images: &self.inline_images,
            fonts: &fonts,
            scale,
        };
        let key_input = self.key_input_view();
        let others = matches!(pass, WindowsPass::All | WindowsPass::BelowCursor);
        let draw = |target: &mut FrameBuffer| {
            if let Some((entry, at, colors)) = key_input.as_ref().filter(|_| others) {
                let composition = entry.composition();
                render_key_input_at(
                    target,
                    &fonts,
                    *at,
                    entry.text(),
                    entry.cursor(),
                    Preedit {
                        text: &composition.text,
                        selected: composition.selected,
                    },
                    // DxLib's caret does not blink unless the game asks it to.
                    true,
                    *colors,
                    scale,
                );
            }
            if let Some(message) = message.filter(|_| others) {
                // The continue icon shows while the message is alone: from a `\!` or from when all is
                // shown, until it closes; without Text_Pause
                // the engine's triangle blinks instead.
                let blink = self.window_skin.pause.is_some()
                    || (self.tick_count / TICKS_PER_INDICATOR_BLINK).is_multiple_of(2);
                let waiting = (blink && choices.is_none() && message.shows_continue_icon())
                    .then_some(continue_look);
                render_message(
                    target,
                    &message.lines,
                    (Some(message.reveal()), self.message_origin()),
                    waiting,
                    style,
                );
            }
            if let Some(prompt) = choices {
                render_choices_part(
                    target,
                    prompt.drawn(),
                    prompt.cursor,
                    placement,
                    style,
                    (look, pass.choice_part(retro)),
                );
            }
        };
        let glyphs = if retro {
            fonts.defer_glyphs_into(kept_glyphs, || draw(&mut target))
        } else {
            draw(&mut target);
            kept_glyphs
        };
        let mut kept = (logical, FrameBuffer::default());
        if let (Some(mut presentation), Some(before)) = (presentation, drawn_over) {
            presentation.enlarge_changes(&before, &target, enlargement);
            fonts.draw_enlarged(&mut presentation, &glyphs, enlargement);
            kept = (std::mem::replace(&mut target, presentation), before);
        }
        drop(fonts);
        self.retro_frames = kept;
        self.deferred_glyphs = glyphs;
        target
    }
}

/// What a draw of the windows ([`EngineHost::draw_windows_on`]) draws: all of them, or the parts
/// the GPU frames draw apart around an additive choice cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(feature = "gpu"),
    expect(dead_code, reason = "only the GPU frames draw the windows apart")
)]
pub(super) enum WindowsPass {
    /// Every window, as the CPU frame draws them.
    All,
    /// What lies under the choice cursor: every other window, and the choice window.
    BelowCursor,
    /// The choices' text over the cursor, alone.
    AboveCursor,
}

impl WindowsPass {
    /// The part of the choice window this pass draws. Retro text is drawn after every window,
    /// so all of it lies over the cursor.
    fn choice_part(self, retro: bool) -> ChoicePart {
        match self {
            Self::All => ChoicePart::Whole,
            Self::BelowCursor => ChoicePart::BelowCursor {
                earlier_rows: !retro,
            },
            Self::AboveCursor => ChoicePart::AboveCursor {
                earlier_rows: retro,
            },
        }
    }
}

/// The camera of the map scene past the game's frame for [`EngineHost::shown_frame`]: `camera`
/// widened to a screen of shape `aspect` (width over height). `None` when "Extend Map" is off or
/// the map is zoomed (`aspect` is `None`), or the screen has the game's own shape.
pub(super) fn extended_view(
    aspect: Option<f32>,
    nominal: (u32, u32),
    camera: &Camera2D,
) -> Option<Camera2D> {
    aspect
        .map(|aspect| camera.with_aspect_extension(aspect, nominal.0, nominal.1))
        .filter(|extended| (extended.viewport_width, extended.viewport_height) != nominal)
}

/// Where the game's frame starts in the extended scene `wide`: the extension is split evenly
/// between the two sides ([`Camera2D::extended_size`]).
pub(super) fn extended_inset(wide: &Camera2D, nominal: (u32, u32)) -> (i32, i32) {
    let half =
        |wide: u32, nominal: u32| i32::try_from(wide.saturating_sub(nominal) / 2).unwrap_or(0);
    (
        half(wide.viewport_width, nominal.0),
        half(wide.viewport_height, nominal.1),
    )
}

/// How the scene is drawn this frame: the shaken camera and the wide one of "Extend Map",
/// the game's frame size, the clear color, the screen tone, the picture order, the map zoom
/// and whether stretched pictures are filtered.
struct SceneFrame<'a> {
    shaken: &'a Camera2D,
    wide: Option<&'a Camera2D>,
    nominal: (u32, u32),
    clear_color: Color,
    tone: SceneTone,
    order: PictureOrder,
    zoom: ((i32, i32), i32),
    bilinear: bool,
}

/// Draws `scene` with the pictures inside it (`inside`) and tones it: the map takes the whole
/// tone, the pictures inside it [`SceneTone::pictures`]. With "Extend Map"
/// the wide scene is drawn once, pictures inside it included, and toned once; its middle is
/// the game's frame. Without it the frame itself is drawn.
fn draw_scene_frame(
    (framebuffer, extended): (&mut FrameBuffer, &mut Option<FrameBuffer>),
    scene: &Scene<'_>,
    inside: PictureLayer<'_>,
    frame: &SceneFrame<'_>,
) {
    if let Some(wide) = frame.wide {
        let inset = extended_inset(wide, frame.nominal);
        let inside = inside.with_origin(inset);
        draw_extended_scene(
            extended,
            wide,
            inset,
            frame.shaken,
            scene,
            frame.clear_color,
            &inside,
            frame.tone,
        );
        return;
    }
    *extended = None;
    // The pictures attached to the characters are drawn in the character pass with them.
    let scene = &Scene {
        character_pictures: Some(inside),
        ..*scene
    };
    let occupied = |slot: PictureSlot| inside.has_pictures(slot);
    let split = ToneSplit {
        tone: frame.tone,
        occupied: &occupied,
    };
    // The scene is toned as it is drawn; the screen-space pictures (from 0, drawn below) are not.
    if frame.order == PictureOrder::AfterScene {
        // Ver 2: the seven picture layers are drawn inside the scene,
        // at the scene's own resolution, and the zoom scales the map
        // around them.
        let mut pictures = |dest: &mut FrameBuffer, slot: PictureSlot| inside.draw(dest, slot);
        render_scene_stacked_toned(
            framebuffer,
            frame.shaken,
            scene,
            frame.clear_color,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom: Some(frame.zoom),
                bilinear_zoom: frame.bilinear,
            },
            &split,
        );
    } else {
        // The pictures inside the scene are drawn at the scene's own
        // resolution, which Game.exe's screen buffer is; the zoom
        // scales the map around them.
        let mut behind = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::BehindGround);
        let mut over = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::OverGround);
        render_scene_with_toned(
            framebuffer,
            frame.shaken,
            scene,
            frame.clear_color,
            &mut SceneInsets {
                behind_ground: &mut behind,
                over_ground: &mut over,
                zoom: Some(frame.zoom),
                bilinear_zoom: frame.bilinear,
            },
            &split,
        );
    }
}

/// Draws the map scene past the game's frame for [`EngineHost::shown_frame`] into `slot` with
/// the camera `wide` (`camera` widened), and tones it. The game's frame is the part of it that starts
/// at `inset`; the panorama and fog, which a frame anchors to its own corner, are moved so that
/// part shows what the game's own frame does.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_extended_scene(
    slot: &mut Option<FrameBuffer>,
    wide: &Camera2D,
    inset: (i32, i32),
    camera: &Camera2D,
    scene: &Scene<'_>,
    clear_color: Color,
    inside: &PictureLayer<'_>,
    tone: SceneTone,
) {
    let size = (wide.viewport_width, wide.viewport_height);
    let frame = slot.get_or_insert_with(|| FrameBuffer::new(0, 0));
    if (frame.width, frame.height) != size {
        *frame = FrameBuffer::new(size.0, size.1);
    }
    let scene = Scene {
        panorama: scene
            .panorama
            .map(|panorama| panorama.for_wider_view(camera, wide, inset)),
        mask: scene.mask,
        fog: scene.fog.map(|fog| fog.inset_by(inset)),
        // The character pass draws the attached pictures from the game's frame's corner.
        character_pictures: Some(*inside),
        ..*scene
    };
    let occupied = |slot: PictureSlot| inside.has_pictures(slot);
    let split = ToneSplit {
        tone,
        occupied: &occupied,
    };
    if inside.order == PictureOrder::AfterScene {
        let mut pictures = |dest: &mut FrameBuffer, slot: PictureSlot| inside.draw(dest, slot);
        render_scene_stacked_toned(
            frame,
            wide,
            &scene,
            clear_color,
            &mut PictureStack {
                pictures: &mut pictures,
                zoom: None,
                bilinear_zoom: false,
            },
            &split,
        );
    } else {
        let mut behind = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::BehindGround);
        let mut over = |dest: &mut FrameBuffer| inside.draw(dest, PictureSlot::OverGround);
        render_scene_with_toned(
            frame,
            wide,
            &scene,
            clear_color,
            &mut SceneInsets {
                behind_ground: &mut behind,
                over_ground: &mut over,
                zoom: None,
                bilinear_zoom: false,
            },
            &split,
        );
    }
}

/// An empty list with `items`' allocation, for items of another lifetime: the list of the
/// characters drawn borrows the frame's textures, and is kept between frames emptied. (Collecting
/// an emptied vector's iterator into a vector of a type of the same size and alignment reuses its
/// allocation.)
/// The rasterized mask of [`EngineHost::sync_screen_mask`] while the mask is `active`.
fn cached_mask(
    cached: &Option<(Vec<MaskOp>, (u32, u32), ScreenMask)>,
    active: bool,
) -> Option<&ScreenMask> {
    cached.as_ref().filter(|_| active).map(|(_, _, mask)| mask)
}

pub(super) fn recycle<T, U>(mut items: Vec<T>) -> Vec<U> {
    items.clear();
    items.into_iter().filter_map(|_| None).collect()
}

/// The host without the `gpu` feature: every frame is drawn on the CPU.
#[cfg(not(feature = "gpu"))]
impl EngineHost {
    /// Always `false`: there is no GPU renderer to draw with.
    pub(super) fn render_on_gpu(&mut self) -> bool {
        false
    }

    /// Makes the CPU frame buffers hold the last frame when a GPU renderer drew it; without the
    /// `gpu` feature every frame is drawn there already.
    pub fn sync_cpu_frame(&mut self) {}

    /// Nothing to stage without a GPU renderer.
    pub(super) fn prewarm_gpu_sheets(&mut self) {}

    /// Nothing to give back without a GPU renderer.
    pub(super) fn trim_gpu(&mut self, _level: MemoryPressureLevel) {}

    /// Nothing to cap without a GPU renderer.
    pub(super) fn set_gpu_budget(&mut self, _bytes: Option<usize>) {}

    /// What the GPU drew last: `None`, there is no GPU renderer without the `gpu` feature.
    pub fn gpu_hud(&self) -> Option<wolf_render::gpu::GpuHud> {
        None
    }
}
