//! The voice behind command 122's `<<MS_VOICE_PLAY`: the platform's
//! speech engine, installed with
//! [`EngineHost::set_speech_engine`](crate::EngineHost::set_speech_engine)
//! the way audio is installed with `set_audio`.
//!
//! The installed engine lives in the host, not in the game folder, so it
//! stays when the folder is replaced and speaks for a folder that is only
//! held in memory.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use wolf_core::{ImagePixel, SpeechRequest, StringHost};

use crate::image_pixels::PixelCache;

/// A platform's synthetic voice.
///
/// Game.exe has one voice at a time: [`Self::speak`] stops what is still
/// being spoken, then starts `request` without waiting for it to end. It is
/// called from the simulation loop, so it must not block on the speaking.
pub trait SpeechEngine: fmt::Debug {
    /// Starts speaking `request`. False when this platform cannot speak:
    /// the event's string variable then keeps its text.
    fn speak(&self, request: &SpeechRequest<'_>) -> bool;

    /// Stops what is being spoken.
    fn cancel(&self) {}
}

/// No voice: every request is refused. What a host starts with.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NullSpeech;

impl SpeechEngine for NullSpeech {
    fn speak(&self, _: &SpeechRequest<'_>) -> bool {
        false
    }
}

/// The host's installed engine, shared with the game folders it wraps.
#[derive(Debug, Clone)]
pub(crate) struct SpeechSlot(Rc<RefCell<Box<dyn SpeechEngine>>>);

impl Default for SpeechSlot {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(Box::new(NullSpeech))))
    }
}

impl SpeechSlot {
    /// Replaces the engine, silencing the one it replaces.
    pub(crate) fn install(&self, engine: Box<dyn SpeechEngine>) {
        self.0.replace(engine).cancel();
    }

    /// `folder`, speaking through this slot's engine. A request the engine
    /// refuses goes on to the folder, for a folder with a voice of its own
    /// (the browser's).
    pub(crate) fn voiced(&self, folder: Rc<dyn StringHost>) -> Rc<dyn StringHost> {
        Rc::new(VoicedFolder {
            folder,
            speech: self.clone(),
            pixels: PixelCache::default(),
        })
    }
}

struct VoicedFolder {
    folder: Rc<dyn StringHost>,
    speech: SpeechSlot,
    /// Decodes images for folders that do not read pixels themselves.
    pixels: PixelCache,
}

// Every method of the trait is forwarded: one left to its default would
// hide the folder's own.
impl StringHost for VoicedFolder {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.folder.read_file(path)
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        self.pixels.forget(path);
        self.folder.write_file(path, bytes)
    }

    fn image_pixel(&self, path: &str, x: i32, y: i32) -> Option<ImagePixel> {
        self.folder
            .image_pixel(path, x, y)
            .or_else(|| self.pixels.pixel(&*self.folder, path, x, y))
    }

    fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
        self.folder.list_folder(folder_path)
    }

    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.speech.0.borrow().speak(request) || self.folder.speak(request)
    }

    fn game_title(&self) -> Option<(String, String)> {
        self.folder.game_title()
    }

    fn sound_duration_ms(&self, path: &str) -> Option<u64> {
        self.folder.sound_duration_ms(path)
    }
}

#[cfg(test)]
mod tests;
