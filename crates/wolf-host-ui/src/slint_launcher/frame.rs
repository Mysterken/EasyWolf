//! The launcher's frame: resize, animation and notices, pointer dispatch, scrolling and
//! the render, with the spot lookup the pointer uses.

use super::*;
use crate::slint_ui::{SheetControl, SheetKeys};
use std::sync::atomic::{AtomicU64, Ordering};

/// A number no other drawing of any launcher has had.
pub(super) fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A pixel of the launcher's frame as `0x00RRGGBB`.
fn opaque(pixel: PremultipliedRgbaColor) -> u32 {
    u32::from(pixel.red) << 16 | u32::from(pixel.green) << 8 | u32::from(pixel.blue)
}

impl SlintLauncher {
    /// Sets the size of the window the launcher is drawn for, in pixels. A size it already has is
    /// left alone; a new one draws the launcher again in full.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == self.size && !self.buffer.is_empty() {
            return;
        }
        self.size = (width, height);
        let count = (width as usize).saturating_mul(height as usize);
        self.buffer.clear();
        self.buffer.resize(count, PremultipliedRgbaColor::default());
        let scale = self
            .pixel_scale
            .unwrap_or_else(|| scale_for(width, height, self.ui_scale));
        self.scale = scale;
        self.ui.global::<Env>().set_px_scale(scale);
        // The scale first: the size is turned into logical pixels with the scale the window has.
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window.set_size(PhysicalSize::new(width, height));
        self.rebuild_texts();
        // The component is shown once it has a size.
        let _ = self.ui.show();
        self.fresh = true;
        self.generation = next_generation();
    }

    /// The window size the launcher was last given.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Lays the launcher out for a desktop with a mouse: cards of a steady size with as many
    /// columns as fit, what is under the pointer lit, and `search_key` as the key of the search.
    pub fn set_desktop(&mut self, search_key: &str) {
        self.desktop = true;
        self.ui.global::<Env>().set_desktop(true);
        self.ui.set_search_key(SharedString::from(search_key));
        self.fresh = true;
    }

    /// Draws at `scale` physical pixels per logical one (the desktop's own scale of the
    /// window), whatever the window's size.
    pub fn set_pixel_scale(&mut self, scale: f32) {
        if self.pixel_scale != Some(scale) {
            self.pixel_scale = Some(scale);
            // The next frame lays everything out again.
            self.buffer.clear();
        }
    }

    /// A press and release of the right button at window pixel `(x, y)`.
    pub fn dispatch_secondary(&mut self, x: f32, y: f32) {
        update_timers_and_animations();
        let position = LogicalPosition::new(x / self.scale, y / self.scale);
        let button = PointerEventButton::Right;
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.window
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        self.window
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        self.apply_search();
    }

    /// Lets Slint's animations and timers (a long press, a flick) catch up with the clock.
    /// Natively the clock is the wall clock and `step` is not needed; on wasm, which has none, it
    /// moves the clock by `step`.
    pub fn advance(&mut self, step: Duration) {
        slint_platform::advance_clock(step);
        update_timers_and_animations();
        if self.glide.tick() {
            self.ui
                .global::<crate::slint_ui::Motion>()
                .set_enabled(true);
        }
        self.expire_notice(slint_platform::now());
    }

    /// Takes a notice away once its time is up at `now` (an error is never taken away).
    pub(super) fn expire_notice(&mut self, now: Duration) {
        if self
            .notice_expires_at
            .is_some_and(|deadline| now >= deadline)
        {
            self.notice_expires_at = None;
            if self.message_is_notice {
                self.set_message(None, true);
                self.fresh = true;
            }
        }
    }

    /// When the notice shown goes away, on the clock [`Self::expire_notice`] reads.
    #[cfg(test)]
    pub(super) fn notice_deadline(&self) -> Option<Duration> {
        self.notice_expires_at
    }

    /// Whether something on the launcher is still moving (a flick, a bar), so the host should
    /// draw again and [`Self::advance`] even without input.
    pub fn is_animating(&self) -> bool {
        self.window.has_active_animations()
            || self.glide.is_armed()
            || self.notice_expires_at.is_some()
            || self.is_importing()
    }

    /// Hands a pointer at window pixel `(x, y)` to the launcher. A press, a move and a release
    /// are what a tap, a long press and a flick are made of.
    pub fn dispatch_pointer(&mut self, x: f32, y: f32, phase: PointerPhase) {
        // Slint stamps an event with the time it last sampled: sample it now, so the moves of a
        // drag do not all carry one instant (a velocity over no time).
        update_timers_and_animations();
        let position = LogicalPosition::new(x / self.scale, y / self.scale);
        let button = PointerEventButton::Left;
        let event = match phase {
            PointerPhase::Press => {
                // A finger or a mouse takes the keys' place off the line.
                self.leave_update();
                self.window
                    .dispatch_event(WindowEvent::PointerMoved { position });
                WindowEvent::PointerPressed { position, button }
            }
            PointerPhase::Move => WindowEvent::PointerMoved { position },
            PointerPhase::Release => WindowEvent::PointerReleased { position, button },
            PointerPhase::Cancel => WindowEvent::PointerExited,
        };
        self.window.dispatch_event(event);
        self.apply_search();
    }

    /// A turn of the mouse wheel or a trackpad scroll over window pixel `(x, y)`, by `delta_x` and
    /// `delta_y` pixels (a turn away from the player is positive): the list under it scrolls.
    /// False when there is nothing to take it.
    pub fn scroll(&mut self, x: i32, y: i32, delta_x: f32, delta_y: f32) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        update_timers_and_animations();
        // Pixel coordinates are far below what an `f32` holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let position = LogicalPosition::new(x as f32 / self.scale, y as f32 / self.scale);
        // Slint scrolls what is under the pointer: it must know where that is.
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: delta_x / self.scale,
            delta_y: delta_y / self.scale,
        });
        // A long turn lands on tiles that were not built: once more, so that the one now under
        // the resting pointer lights up.
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        true
    }

    /// Draws what changed since the last draw into the launcher's own buffer and returns whether
    /// anything was drawn.
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        if crate::slint_platform::follow_language(&self.ui.global::<wolf_ui::Tr<'_>>()) {
            self.rebuild_texts();
            self.fresh = true;
        }
        self.apply_search();
        let stride = self.size.0 as usize;
        let buffer = &mut self.buffer;
        let drew = self.window.draw_if_needed(|renderer| {
            renderer.render(buffer, stride);
        });
        self.fresh |= drew;
        if drew {
            self.generation = next_generation();
            self.glide.drawn();
        }
        drew
    }

    /// A number for the picture [`Self::frame_bytes`] gives: it changes only when that picture
    /// is drawn again, so a front end that holds a copy of it knows the copy is still good.
    pub fn frame_generation(&self) -> u64 {
        self.generation
    }

    /// Whether the last frame has not been taken since it was drawn.
    pub fn has_fresh_frame(&self) -> bool {
        self.fresh
    }

    /// Draws the launcher if anything changed and writes the frame to `output`, row-major,
    /// `0x00RRGGBB` per pixel, `width * height` of them (the launcher is opaque). Returns whether
    /// anything was drawn anew; the frame in `output` is complete either way.
    pub fn render(&mut self, output: &mut [u32], width: u32, height: u32) -> bool {
        self.resize(width, height);
        let drew = self.refresh();
        self.fresh = false;
        for (target, pixel) in output.iter_mut().zip(&self.buffer) {
            *target = opaque(*pixel);
        }
        drew
    }

    /// [`Self::render`] without a second frame's worth of pixels: the launcher's own buffer
    /// as it is, row-major, `width * height` pixels of red, green, blue and alpha bytes (the
    /// launcher is opaque), for a front end that uploads it to a texture.
    pub fn frame_bytes(&mut self, width: u32, height: u32) -> &[u8] {
        self.resize(width, height);
        self.refresh();
        self.fresh = false;
        bytemuck::cast_slice(&self.buffer)
    }
}

impl SlintLauncher {
    /// The window pixel at the middle of `which`.
    // lint-complexity: allow(reason = "flat table: one arm per launcher spot")
    pub fn spot(&self, which: LauncherSpot) -> (i32, i32) {
        let ui = &self.ui;
        if let Some(control) = sheet_control(which) {
            return self.scaled(self.sheet_spot(control));
        }
        let spot: Spot = match which {
            LauncherSpot::Settings => ui.get_settings_spot(),
            LauncherSpot::Add => ui.get_add_spot(),
            LauncherSpot::EmptyAdd => ui.get_empty_add_spot(),
            LauncherSpot::LayoutToggle => ui.get_layout_spot(),
            LauncherSpot::SearchToggle => ui.get_search_toggle_spot(),
            LauncherSpot::Options => ui.get_options_spot(),
            LauncherSpot::Search => ui.get_search_spot(),
            LauncherSpot::Sort => ui.get_sort_spot(),
            LauncherSpot::AllChip => ui.get_all_chip_spot(),
            LauncherSpot::FavoritesChip => ui.get_favorites_chip_spot(),
            LauncherSpot::TitleField => ui.get_title_field_spot(),
            LauncherSpot::VersionField => ui.get_version_field_spot(),
            LauncherSpot::ChangeIcon => ui.get_change_icon_spot(),
            LauncherSpot::ResetIcon => ui.get_reset_icon_spot(),
            LauncherSpot::ExportTitle => ui.get_export_title_spot(),
            LauncherSpot::ExportOut => ui.get_export_out_spot(),
            LauncherSpot::ExportKey => ui.get_export_key_spot(),
            LauncherSpot::ExportWindows => ui.get_export_windows_spot(),
            LauncherSpot::ExportLinux => ui.get_export_linux_spot(),
            LauncherSpot::ExportMacos => ui.get_export_macos_spot(),
            LauncherSpot::ExportAndroid => ui.get_export_android_spot(),
            LauncherSpot::ExportWeb => ui.get_export_web_spot(),
            LauncherSpot::ExportRun => ui.get_export_run_spot(),
            LauncherSpot::ExportCancel => ui.get_export_cancel_spot(),
            LauncherSpot::ExportFolder => ui.get_export_folder_spot(),
            LauncherSpot::ExportProfile => ui.get_export_profile_spot(),
            LauncherSpot::ExportSaveProfile => ui.get_export_save_profile_spot(),
            LauncherSpot::DropPlay => ui.get_drop_play_spot(),
            LauncherSpot::DropPackage => ui.get_drop_package_spot(),
            LauncherSpot::SaveDetails => ui.get_save_details_spot(),
            LauncherSpot::CancelDetails => ui.get_cancel_details_spot(),
            LauncherSpot::Card(at) => ui.invoke_card_spot(index(at)),
            LauncherSpot::CardMenu(at) => ui.invoke_menu_spot(index(at)),
            LauncherSpot::AddFolder => ui.get_add_folder_spot(),
            LauncherSpot::AddFile => ui.get_add_file_spot(),
            LauncherSpot::ConfirmRemove => ui.get_confirm_remove_spot(),
            LauncherSpot::CancelRemove => ui.get_cancel_remove_spot(),
            LauncherSpot::CancelImport => ui.get_cancel_import_spot(),
            LauncherSpot::ImportFolder => ui.get_import_folder_spot(),
            LauncherSpot::ImportFile => ui.get_import_file_spot(),
            LauncherSpot::ReplaceSaves => ui.get_replace_saves_spot(),
            LauncherSpot::KeepSaves => ui.get_keep_saves_spot(),
            LauncherSpot::KeepArchive => ui.get_keep_archive_spot(),
            LauncherSpot::DeleteArchive => ui.get_delete_archive_spot(),
            LauncherSpot::AllowShared => ui.get_allow_shared_spot(),
            LauncherSpot::SkipShared => ui.get_skip_shared_spot(),
            LauncherSpot::AddPatchFolder => ui.get_add_patch_folder_spot(),
            LauncherSpot::AddPatchFile => ui.get_add_patch_file_spot(),
            LauncherSpot::ConfirmRemovePatch => ui.get_confirm_remove_patch_spot(),
            LauncherSpot::Option(at) => ui.invoke_option_spot(index(at)),
            LauncherSpot::Message => ui.get_message_spot(),
            LauncherSpot::UpdateView => ui.get_update_view_spot(),
            LauncherSpot::UpdateDismiss => ui.get_update_dismiss_spot(),
            LauncherSpot::MenuPlay => ui.get_menu_play_spot(),
            LauncherSpot::MenuFavorite => ui.get_menu_favorite_spot(),
            LauncherSpot::MenuEdit => ui.get_menu_edit_spot(),
            LauncherSpot::MenuSettings => ui.get_menu_settings_spot(),
            LauncherSpot::MenuExport => ui.get_menu_export_spot(),
            LauncherSpot::MenuRemove => ui.get_menu_remove_spot(),
            LauncherSpot::MenuGameFolder => ui.get_menu_game_folder_spot(),
            LauncherSpot::MenuSavesFolder => ui.get_menu_saves_folder_spot(),
            LauncherSpot::MenuSavesManager => ui.get_menu_saves_manager_spot(),
            LauncherSpot::MenuPatchManager => ui.get_menu_patch_manager_spot(),
            LauncherSpot::SectionAll => ui.get_section_all_spot(),
            LauncherSpot::SectionRecent => ui.get_section_recent_spot(),
            LauncherSpot::SectionFavorites => ui.get_section_favorites_spot(),
            LauncherSpot::SelectionPlay => ui.get_selection_play_spot(),
            LauncherSpot::SizeStart => ui.get_size_start_spot(),
            LauncherSpot::SizeEnd => ui.get_size_end_spot(),
            _ => unreachable!("a sheet's spot is answered above"),
        };
        self.scaled(spot)
    }

    /// `spot`, from logical pixels to the window's.
    fn scaled(&self, spot: Spot) -> (i32, i32) {
        #[allow(clippy::cast_possible_truncation)]
        let at = |logical: f32| (logical * self.scale).round() as i32;
        (at(spot.x), at(spot.y))
    }

    /// Where the game sheet's `control` is: the control tells when it is asked. Outside the window
    /// for one that is not there.
    fn sheet_spot(&self, control: (SheetControl, i32)) -> Spot {
        let keys = self.ui.global::<SheetKeys<'_>>();
        keys.set_probe(SheetControl::None);
        slint::platform::update_timers_and_animations();
        keys.set_found(Spot {
            x: -100.0,
            y: -100.0,
        });
        keys.set_probe_at(control.1);
        keys.set_probe(control.0);
        slint::platform::update_timers_and_animations();
        keys.get_found()
    }

    /// The cards the search selects, as the places of their games.
    pub fn shown_games(&self) -> Vec<usize> {
        let games = self.ui.get_games();
        (0..slint::Model::row_count(&games))
            .filter_map(|row| slint::Model::row_data(&games, row))
            .filter_map(|item| place(item.id))
            .collect()
    }

    /// The scale factor the launcher is laid out at.
    pub fn scale(&self) -> f32 {
        self.scale
    }
}

/// The control of the game sheet `which` stands for, when it is one of the sheet's.
fn sheet_control(which: LauncherSpot) -> Option<(SheetControl, i32)> {
    use SheetControl as C;
    Some(match which {
        LauncherSpot::FavoriteRow => (C::Favorite, 0),
        LauncherSpot::HomeShortcutRow => (C::Home, 0),
        LauncherSpot::EditRow => (C::Edit, 0),
        LauncherSpot::PackageRow => (C::Package, 0),
        LauncherSpot::Play => (C::Play, 0),
        LauncherSpot::GameSettings => (C::Settings, 0),
        LauncherSpot::RemoveRow => (C::Remove, 0),
        LauncherSpot::ExportSaves => (C::ExportSaves, 0),
        LauncherSpot::ImportSaves => (C::ImportSaves, 0),
        LauncherSpot::UndoSaves => (C::UndoImport, 0),
        LauncherSpot::ConfirmRestoreCopy => (C::RestoreConfirm, 0),
        LauncherSpot::AddPatch => (C::AddPatch, 0),
        LauncherSpot::ResetPatches => (C::ResetPatches, 0),
        LauncherSpot::Close => (C::Close, 0),
        LauncherSpot::Extract => (C::Extract, 0),
        LauncherSpot::RestoreCopy(at) => (C::Restore, index(at)),
        LauncherSpot::SaveRow(at) => (C::Save, index(at)),
        LauncherSpot::PatchSwitch(at) => (C::PatchSwitch, index(at)),
        LauncherSpot::PatchMenu(at) => (C::PatchMenu, index(at)),
        LauncherSpot::MoveUp(at) => (C::MoveUp, index(at)),
        LauncherSpot::MoveDown(at) => (C::MoveDown, index(at)),
        LauncherSpot::RemovePatch(at) => (C::RemovePatch, index(at)),
        LauncherSpot::Tab(at) => (C::Tab, index(at)),
        _ => return None,
    })
}
