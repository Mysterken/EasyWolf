//! The picture records and the common-database type records of the stream, with the
//! color word conversions.

use super::*;
use crate::picture_effect::{AutoPatternState, ShiftState};

impl CdbType {
    /// The type as the database parser decodes it, its strings read in
    /// `encoding`.
    pub fn decode(&self, encoding: WolfEncoding) -> DbTypeDat {
        DbTypeDat {
            name_source: self.unknown1,
            fields_size: u32::try_from(self.index_infos.len()).unwrap_or(u32::MAX),
            index_infos: self.index_infos.clone(),
            rows: self
                .rows
                .iter()
                .map(|row| DbRawDataRow {
                    int_values: row.ints.clone(),
                    string_values: row
                        .strings
                        .iter()
                        .map(|s| WolfString::decode(&s.0, encoding))
                        .collect(),
                })
                .collect(),
        }
    }
}

/// The word of `raw_effects_50`. Game.exe fills it with the
/// 0-based bytecode command line of the event that showed the picture, the
/// last word of its debug caller tuple (map, map event, common event, line); the draw order ignores it, which
/// sorts by `(z_order, id)` only.
///
/// The engine does not record the caller, so it keeps the picture's rank
/// among the pictures shown here, which is all a load needs to restore the
/// relative order the pictures were shown in.
pub(super) const SHOW_ORDER_WORD: usize = 17;

/// The first word of the automatic pattern switch in `raw_effects_50`.
const AUTO_PATTERN_WORD: usize = 9;
/// The words of the automatic pattern switch: first, last, countdown, interval, mode, current.
const AUTO_PATTERN_WORDS: usize = 6;
/// Where those words start in the `0x7D` record after the text: words 9 to 14 of its last
/// 24, which begin at byte 179.
const V200_AUTO_PATTERN_AT: usize = 215;

/// The bytes of a picture's run in every v3 build: six words (…), then 18 (…).
const EFFECTS_240_LEN: usize = 4 * 24;

impl Picture {
    /// Whether the screen mask clips the picture: the word, the first of its run.
    /// The `0x7D` record keeps none.
    #[must_use]
    pub fn mask_flag(&self) -> bool {
        self.raw_52c_548
            .bytes
            .first_chunk::<4>()
            .is_some_and(|word| *word != [0; 4])
    }

    /// Writes [`Self::mask_flag`], where the record has the word.
    pub fn set_mask_flag(&mut self, on: bool) {
        if let Some(word) = self.raw_52c_548.bytes.first_chunk_mut::<4>() {
            *word = i32::from(on).to_le_bytes();
        }
    }

    /// Whether the record is of an erased picture (the second byte of
    /// [`Self::raw_310_311_300`]): a slot kept only for its delayed commands.
    pub fn is_erased(&self) -> bool {
        self.raw_310_311_300.bytes.get(1).copied().unwrap_or(0) != 0
    }

    /// Whether the picture has begun erasing (in `0x7D`,
    /// the first byte of [`Self::raw_310_311_300`]).
    pub fn is_erasing(&self) -> bool {
        self.raw_310_311_300.bytes.first().copied().unwrap_or(0) != 0
    }

    /// Clears an erasing or erased record's flag bytes, so that it holds a shown picture.
    pub(crate) fn clear_erased(&mut self) {
        if (self.is_erased() || self.is_erasing())
            && let Some(flags) = self.raw_310_311_300.bytes.first_chunk_mut::<2>()
        {
            *flags = [0, 0];
        }
    }

    /// The anchor code (in the `0x7D` layout): the `i16`
    /// at bytes `2..4` of [`Self::raw_310_311_300`]; `0` if the run is short.
    pub fn anchor_code(&self) -> i16 {
        match self.raw_310_311_300.bytes.get(2..4) {
            Some(&[lo, hi]) => i16::from_le_bytes([lo, hi]),
            _ => 0,
        }
    }

    /// Sets the anchor code, leaving the other bytes of the run as stored.
    pub fn set_anchor_code(&mut self, code: i16) {
        if let Some(slot) = self.raw_310_311_300.bytes.get_mut(2..4) {
            slot.copy_from_slice(&code.to_le_bytes());
        }
    }

    /// Whether the picture is drawn in map coordinates ("link to scroll"): the first byte of
    /// [`Self::raw_2fe_2ff`] (in the `0x7D` layout). `false` if the run is
    /// short.
    pub fn link_to_scroll(&self) -> bool {
        self.raw_2fe_2ff.bytes.first().copied().unwrap_or(0) != 0
    }

    /// Sets [`Self::link_to_scroll`], leaving the second byte of the run as stored. A run
    /// shorter than two bytes is first padded with zeros.
    pub fn set_link_to_scroll(&mut self, linked: bool) {
        let bytes = &mut self.raw_2fe_2ff.bytes;
        if bytes.len() < 2 {
            bytes.resize(2, 0);
        }
        if let Some(flag) = bytes.first_mut() {
            *flag = u8::from(linked);
        }
    }

    /// A picture of the `0x7D` layout: what is decoded of it, and the rest of
    /// the record as it was stored.
    pub(super) fn v200(
        id: i32,
        raw_310_311_300: Raw,
        [is_text, is_window]: [u8; 2],
        text: RawText,
        raw_7d_rest: Raw,
    ) -> Self {
        let none = |name| Raw {
            name,
            bytes: Vec::new(),
            text: false,
        };
        let word = |at: usize| {
            raw_7d_rest
                .bytes
                .get(at..at.saturating_add(4))
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map_or(0, i32::from_le_bytes)
        };
        let (x, y) = (word(0), word(4));
        let (zoom_w, zoom_h) = (word(36), word(40));
        let mut corners = [0; 16];
        for (i, corner) in corners.iter_mut().take(8).enumerate() {
            *corner = word(V200_CORNERS_AT.saturating_add(i.saturating_mul(4)));
        }
        let (head, tail) = corners.split_at_mut(8);
        tail.copy_from_slice(head);
        let raw_2fe_2ff = Raw {
            name: "+0x2fe +0x2ff",
            bytes: raw_7d_rest
                .bytes
                .get(V200_FLAGS_AT..V200_FLAGS_AT.saturating_add(2))
                .map(<[u8]>::to_vec)
                .unwrap_or_default(),
            text: false,
        };
        let transform = raw_7d_rest
            .bytes
            .get(V200_FLAGS_AT.saturating_add(2))
            .copied()
            .unwrap_or(0);
        Self {
            id,
            raw_310_311_300,
            is_text,
            is_window,
            text,
            position: [x, y, x, y],
            window_size: (word(8), word(12)),
            pattern: word(16),
            opacity: word(20),
            opacity_start: word(20),
            word_1f8: word(24),
            frames_remaining: word(28),
            duration: word(32),
            zoom: [zoom_w, zoom_h, zoom_w, zoom_h],
            angle: word(44),
            angle_start: word(44),
            raw_240_effects: none("+0x240 … +0x254, colors, command 290 state"),
            raw_2fe_2ff,
            transform,
            corners,
            raw_effects_50: none("+0x3f8 … +0x4d4 effect and shape words"),
            raw_4e0: none("+0x4e0 vector of vectors"),
            raw_52c_548: none("+0x52c +0x530 +0x538 +0x53c +0x540 +0x544 +0x548"),
            z_order: 0,
            raw_564: none("+0x564"),
            raw_flag_37c: none("trailing flag +0x37c …"),
            raw_7d_rest,
        }
    }

    /// The word, which this engine stores as the rank the picture
    /// was shown at among the pictures of the save (0 for the first shown);
    /// Game.exe's own value is a caller line number, debug metadata only (see
    /// `SHOW_ORDER_WORD`). `None` when the effect run is short.
    pub fn show_order(&self) -> Option<i32> {
        let at = SHOW_ORDER_WORD * 4;
        let word = self.raw_effects_50.bytes.get(at..at + 4)?;
        Some(i32::from_le_bytes(word.try_into().ok()?))
    }

    /// Sets [`Self::show_order`]; nothing changes when the effect run is
    /// short.
    pub fn set_show_order(&mut self, order: i32) {
        let at = SHOW_ORDER_WORD * 4;
        if let Some(word) = self.raw_effects_50.bytes.get_mut(at..at + 4) {
            word.copy_from_slice(&order.to_le_bytes());
        }
    }

    /// The bytes of [`Self::auto_pattern`]: from `raw_effects_50[36]`, or from
    /// `raw_7d_rest[215]` in the `0x7D` layout (which keeps no `raw_effects_50`).
    fn auto_pattern_words(&self) -> Option<&[u8]> {
        let (run, at) = if self.raw_effects_50.bytes.is_empty() {
            (&self.raw_7d_rest, V200_AUTO_PATTERN_AT)
        } else {
            (&self.raw_effects_50, AUTO_PATTERN_WORD * 4)
        };
        run.bytes.get(at..at.saturating_add(AUTO_PATTERN_WORDS * 4))
    }

    /// Mutable [`Self::auto_pattern_words`].
    fn auto_pattern_words_mut(&mut self) -> Option<&mut [u8]> {
        let (run, at) = if self.raw_effects_50.bytes.is_empty() {
            (&mut self.raw_7d_rest, V200_AUTO_PATTERN_AT)
        } else {
            (&mut self.raw_effects_50, AUTO_PATTERN_WORD * 4)
        };
        run.bytes
            .get_mut(at..at.saturating_add(AUTO_PATTERN_WORDS * 4))
    }

    /// The automatic pattern switch the picture carries: six words (first, last, countdown,
    /// interval, mode, current) of the effect run, or of the run after the text in the `0x7D`
    /// layout. `None` when its interval is not above 0 (no switch, or a one-shot that
    /// finished) or when the run is short.
    #[must_use]
    pub fn auto_pattern(&self) -> Option<AutoPatternState> {
        let bytes = self.auto_pattern_words()?;
        let mut words = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| i32::from_le_bytes(*word));
        let state = AutoPatternState {
            first: words.next()?,
            last: words.next()?,
            countdown: words.next()?,
            interval: words.next()?,
            mode: words.next()?,
            current: words.next()?,
        };
        (state.interval > 0).then_some(state)
    }

    /// Sets [`Self::auto_pattern`]. `None` clears its six words, except in the `0x7D` layout,
    /// where only the interval is zeroed: an idle record there holds `-1` in the mode and
    /// current words, which stay. Nothing changes when the run that holds them is short.
    pub fn set_auto_pattern(&mut self, state: Option<AutoPatternState>) {
        let v200 = self.raw_effects_50.bytes.is_empty();
        let Some(bytes) = self.auto_pattern_words_mut() else {
            return;
        };
        let slots = bytes.as_chunks_mut::<4>().0;
        match state {
            Some(state) => {
                let words = [
                    state.first,
                    state.last,
                    state.countdown,
                    state.interval,
                    state.mode,
                    state.current,
                ];
                for (slot, word) in slots.iter_mut().zip(words) {
                    *slot = word.to_le_bytes();
                }
            }
            None if v200 => {
                if let Some(interval) = slots.get_mut(3) {
                    *interval = [0; 4];
                }
            }
            None => slots.fill([0; 4]),
        }
    }

    /// The "Shift" offset: six words `[x to, y to, x from, y from, remaining, duration]`,
    /// `raw_240_effects[40..64]`, or `raw_7d_rest[88..112]` in the `0x7D` layout. An absent or
    /// short run reads as no shift.
    #[must_use]
    pub fn shift(&self) -> ShiftState {
        let (run, at) = if self.raw_240_effects.bytes.is_empty() {
            (&self.raw_7d_rest, V200_SHIFT_AT)
        } else {
            (&self.raw_240_effects, SHIFT_AT)
        };
        let Some(bytes) = run.bytes.get(at..at.saturating_add(SHIFT_BYTES)) else {
            return ShiftState::default();
        };
        let mut words = [0; SHIFT_BYTES / 4];
        for (word, stored) in words.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *word = i32::from_le_bytes(*stored);
        }
        let [x_to, y_to, x_from, y_from, remaining, duration] = words;
        ShiftState {
            x_from,
            x_to,
            y_from,
            y_to,
            remaining: u32::try_from(remaining).unwrap_or(0),
            duration: u32::try_from(duration).unwrap_or(0),
        }
    }

    /// Sets [`Self::shift`]; nothing changes when the run is short.
    pub fn set_shift(&mut self, state: ShiftState) {
        let (run, at) = if self.raw_240_effects.bytes.is_empty() {
            (&mut self.raw_7d_rest, V200_SHIFT_AT)
        } else {
            (&mut self.raw_240_effects, SHIFT_AT)
        };
        let Some(bytes) = run.bytes.get_mut(at..at.saturating_add(SHIFT_BYTES)) else {
            return;
        };
        let words = [
            state.x_to,
            state.y_to,
            state.x_from,
            state.y_from,
            i32::try_from(state.remaining).unwrap_or(i32::MAX),
            i32::try_from(state.duration).unwrap_or(i32::MAX),
        ];
        for (slot, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *slot = word.to_le_bytes();
        }
    }

    /// The six color words `[r, g, b]` start then target: `raw_240_effects[0..24]`, or
    /// `raw_7d_rest[48..72]` in the `0x7D` layout (which keeps no `raw_240_effects`).
    pub(super) fn color_words(&self) -> Option<&[u8]> {
        if self.raw_240_effects.bytes.is_empty() {
            self.raw_7d_rest
                .bytes
                .get(V200_COLOR_AT..V200_COLOR_AT.saturating_add(COLOR_BYTES))
        } else {
            self.raw_240_effects.bytes.get(..COLOR_BYTES)
        }
    }

    /// Mutable [`Self::color_words`].
    pub(super) fn color_words_mut(&mut self) -> Option<&mut [u8]> {
        if self.raw_240_effects.bytes.is_empty() {
            self.raw_7d_rest
                .bytes
                .get_mut(V200_COLOR_AT..V200_COLOR_AT.saturating_add(COLOR_BYTES))
        } else {
            self.raw_240_effects.bytes.get_mut(..COLOR_BYTES)
        }
    }

    /// The picture's tint as Red, Green and Blue percentages (`0..=200`, untinted is 100),
    /// read from the target half of the stored color pair: `trunc(stored / 2.55 + 0.5 + 100)`.
    /// An absent or short run reads as untinted.
    pub fn rgb_color(&self) -> [i32; 3] {
        let mut color = [UNTINTED_PERCENT; 3];
        if let Some(words) = self.color_words() {
            let (chunks, _) = words.as_chunks::<4>();
            for (percent, word) in color.iter_mut().zip(chunks.iter().skip(3)) {
                *percent = stored_to_percent(i32::from_le_bytes(*word));
            }
        }
        color
    }

    /// Sets [`Self::rgb_color`]: both the start and the target half of the stored pair are
    /// written, as an idle picture holds them. Nothing changes when the run is absent. A
    /// stored word that already stands for its channel's percent stays: several words share
    /// one percent (`25` and `26` both read as 110), and Game.exe's may not be the one
    /// the writer picks for it.
    pub fn set_rgb_color(&mut self, color: [i32; 3]) {
        if let Some(words) = self.color_words_mut() {
            let (chunks, _) = words.as_chunks_mut::<4>();
            for (slot, percent) in chunks.iter_mut().zip(color.into_iter().cycle()) {
                if stored_to_percent(i32::from_le_bytes(*slot)) != percent {
                    slot.copy_from_slice(&percent_to_stored(percent).to_le_bytes());
                }
            }
        }
    }

    /// The `0x7D` record's bytes after the text: the stored run with the decoded fields
    /// written over it, the rest as it was stored.
    pub(super) fn v200_rest(&self) -> Raw {
        let mut rest = self.raw_7d_rest.clone();
        let mut put = |at: usize, value: i32| {
            if let Some(slot) = rest.bytes.get_mut(at..at.saturating_add(4)) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
        };
        put(0, self.position[0]);
        put(4, self.position[1]);
        put(8, self.window_size.0);
        put(12, self.window_size.1);
        put(16, self.pattern);
        put(20, self.opacity);
        put(24, self.word_1f8);
        put(28, self.frames_remaining);
        put(32, self.duration);
        put(36, self.zoom[0]);
        put(40, self.zoom[1]);
        put(44, self.angle);
        for (i, &corner) in self.corners.iter().take(8).enumerate() {
            put(V200_CORNERS_AT.saturating_add(i.saturating_mul(4)), corner);
        }
        if let Some(slot) = rest
            .bytes
            .get_mut(V200_FLAGS_AT..V200_FLAGS_AT.saturating_add(2))
            && self.raw_2fe_2ff.bytes.len() == 2
        {
            slot.copy_from_slice(&self.raw_2fe_2ff.bytes);
        }
        if let Some(slot) = rest.bytes.get_mut(V200_FLAGS_AT.saturating_add(2)) {
            *slot = self.transform;
        }
        rest
    }

    /// The picture as the stream stores it in `layout`, written by the build of the layout's own
    /// version magic ([`StateLayout::version_magic`]).
    pub fn record(&self, layout: StateLayout) -> Vec<u8> {
        let mut w = StreamWriter::new(false).with_gates(Gates {
            layout,
            magic: layout.version_magic(),
        });
        self.write(&mut w, layout);
        w.out
    }

    /// The picture a stream record of `layout` holds; the record must be
    /// the whole of `bytes`.
    pub fn from_record(bytes: &[u8], layout: StateLayout) -> Result<Self, StateError> {
        let mut reader = StateReader::new(bytes, layout);
        let picture = reader.picture()?;
        if reader.rest.is_empty() {
            Ok(picture)
        } else {
            Err(StateError::Malformed)
        }
    }

    pub(super) fn write(&self, w: &mut StreamWriter, layout: StateLayout) {
        w.i32(self.id);
        w.raw(&self.raw_310_311_300);
        w.u8(self.is_text);
        w.u8(self.is_window);
        if layout == StateLayout::Version200 {
            w.text16(&self.text);
            w.raw(&self.v200_rest());
            return;
        }
        let long_text = w
            .gates
            .map_or(layout == StateLayout::Version300, Gates::long_picture_text);
        if long_text {
            w.text32(&self.text);
        } else {
            w.text16(&self.text);
        }
        let place = w.holds(Gates::picture_start_place);
        let look = w.holds(Gates::picture_start_look);
        let (position, position_start) = self.position.split_at(2);
        w.words(position);
        if place {
            w.words(position_start);
        }
        w.i32(self.window_size.0);
        w.i32(self.window_size.1);
        w.i32(self.pattern);
        w.i32(self.opacity);
        if look {
            w.i32(self.opacity_start);
        }
        w.i32(self.word_1f8);
        w.i32(self.frames_remaining);
        w.i32(self.duration);
        let (zoom, zoom_start) = self.zoom.split_at(2);
        w.words(zoom);
        if look {
            w.words(zoom_start);
        }
        w.i32(self.angle);
        if look {
            w.i32(self.angle_start);
        }
        w.raw_len(&self.raw_240_effects, |_| EFFECTS_240_LEN);
        w.raw(&self.raw_2fe_2ff);
        w.u8(self.transform);
        let (corners, corners_start) = self.corners.split_at(8);
        w.words(corners);
        if place {
            w.words(corners_start);
        }
        w.raw(&self.raw_effects_50);
        w.raw(&self.raw_4e0);
        w.raw(&self.raw_52c_548);
        if w.holds(Gates::z_order) {
            w.i32(self.z_order);
        }
        w.raw_len(&self.raw_564, Gates::raw_564_len);
        w.flag_run(&self.raw_flag_37c, Gates::flag_37c);
    }
}

impl CdbType {
    pub(super) fn write(&self, w: &mut StreamWriter) {
        w.bytes(&DATABASE_TYPE_SEPARATOR);
        w.u32(self.unknown1);
        w.count(self.index_infos.len());
        if let Some(unknown2) = &self.unknown2 {
            w.text32(unknown2);
        }
        for &info in &self.index_infos {
            w.u32(info);
        }
        w.count(self.rows.len());
        for row in &self.rows {
            w.words(&row.ints);
            for string in &row.strings {
                w.text32(string);
            }
        }
    }
}

/// Game.exe's factor from a channel percent step to the `-255..=255` stored scale.
pub(super) const COLOR_SCALE: f64 = 2.55;

/// A channel percent without tint.
pub(super) const UNTINTED_PERCENT: i32 = 100;

/// The six color words (start then target, `[r, g, b]` each) in bytes.
pub(super) const COLOR_BYTES: usize = 24;

/// Where the color words start in the `0x7D` record after the text.
pub(super) const V200_COLOR_AT: usize = 48;

/// The bytes of the six shift words, and where they start in `raw_240_effects` and in the
/// `0x7D` record after the text.
const SHIFT_BYTES: usize = 24;
const SHIFT_AT: usize = 40;
const V200_SHIFT_AT: usize = 88;

/// The percent `stored` stands for: `trunc(stored / 2.55 + 0.5 + 100)`.
pub(super) fn stored_to_percent(stored: i32) -> i32 {
    let percent = f64::from(stored) / COLOR_SCALE + 100.5;
    // `as` from a float truncates and saturates, which is the intent.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0, which is the `cvttsd2si` truncation"
    )]
    let truncated = percent.trunc() as i32;
    truncated
}

/// The stored word of an idle picture's `percent`: `round((percent - 100) × 2.55)`.
pub(super) fn percent_to_stored(percent: i32) -> i32 {
    let steps = f64::from(percent.saturating_sub(UNTINTED_PERCENT));
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0; the value is rounded already"
    )]
    let stored = (steps * COLOR_SCALE).round() as i32;
    stored
}

impl<'a> StateReader<'a> {
    /// A picture record, as each build writes it.
    pub(super) fn picture(&mut self) -> Result<Picture, StateError> {
        let id = self.i32()?;
        let raw_310_311_300 = self.raw("+0x310 +0x311 +0x300", 2 + 2)?;
        let is_text = self.u8()?;
        let is_window = self.u8()?;
        if self.layout == StateLayout::Version200 {
            let text = self.text16()?;
            let rest = self.raw(V200_PICTURE_RUN, V200_PICTURE_REST)?;
            return Ok(Picture::v200(
                id,
                raw_310_311_300,
                [is_text, is_window],
                text,
                rest,
            ));
        }
        let text = if self.gates().long_picture_text() {
            self.text32()?
        } else {
            self.text16()?
        };
        // A field a build does not keep yet reads as its target (`picture_start_place`,
        // `picture_start_look`).
        let gates = self.gates();
        let place = gates.picture_start_place();
        let look = gates.picture_start_look();
        let [x, y] = self.words()?;
        let [start_x, start_y] = if place { self.words()? } else { [x, y] };
        let [window_w, window_h, pattern, opacity] = self.words()?;
        let opacity_start = if look { self.i32()? } else { opacity };
        let [word_1f8, frames_remaining, duration] = self.words()?;
        let [zoom_w, zoom_h] = self.words()?;
        let [start_w, start_h] = if look {
            self.words()?
        } else {
            [zoom_w, zoom_h]
        };
        let angle = self.i32()?;
        let angle_start = if look { self.i32()? } else { angle };
        let raw_240_effects = self.raw(
            "+0x240 … +0x254, colors, command 290 state",
            EFFECTS_240_LEN,
        )?;
        let raw_2fe_2ff = self.raw("+0x2fe +0x2ff", 2)?;
        let transform = self.u8()?;
        let target: [i32; 8] = self.words()?;
        let start: [i32; 8] = if place { self.words()? } else { target };
        let mut corners = [0; 16];
        corners[..8].copy_from_slice(&target);
        corners[8..].copy_from_slice(&start);
        let position = [x, y, start_x, start_y];
        let zoom = [zoom_w, zoom_h, start_w, start_h];
        let raw_effects_50 = self.raw("+0x3f8 … +0x4d4 effect and shape words", 4 * 50)?;
        let raw_4e0 = self.capture("+0x4e0 vector of vectors", false, |r| {
            for _ in 0..r.count()? {
                r.skip_vec32()?;
            }
            Ok(())
        })?;
        let raw_52c_548 = self.raw("+0x52c +0x530 +0x538 +0x53c +0x540 +0x544 +0x548", 4 * 7)?;
        // A build before `0x8F` stores no z order; it is kept as 0.
        let z_order = if gates.z_order() { self.i32()? } else { 0 };
        let raw_564 = self.raw("+0x564", gates.raw_564_len())?;
        let raw_flag_37c = if gates.flag_37c() {
            self.capture("trailing flag +0x37c …", false, |r| {
                if r.u8()? != 0 {
                    r.skip_words(13)?;
                }
                Ok(())
            })?
        } else {
            self.raw("trailing flag +0x37c …", 0)?
        };
        Ok(Picture {
            id,
            raw_310_311_300,
            is_text,
            is_window,
            text,
            position,
            window_size: (window_w, window_h),
            pattern,
            opacity,
            opacity_start,
            word_1f8,
            frames_remaining,
            duration,
            zoom,
            angle,
            angle_start,
            raw_240_effects,
            raw_2fe_2ff,
            transform,
            corners,
            raw_effects_50,
            raw_4e0,
            raw_52c_548,
            z_order,
            raw_564,
            raw_flag_37c,
            raw_7d_rest: self.raw(V200_PICTURE_RUN, 0)?,
        })
    }

    /// A type of the changeable database, in the layout of a `CDataBase.dat`
    /// type. Counts are bounded as the database parser bounds them.
    ///
    /// `is_last` says that no other type follows, which decides what the bytes
    /// after this one must be.
    pub(super) fn cdb_type(&mut self, is_last: bool) -> Result<CdbType, StateError> {
        if self.take(4)? != DATABASE_TYPE_SEPARATOR {
            return Err(StateError::Malformed);
        }
        let unknown1 = self.u32()?;
        let fields = self.count()?;
        if fields > MAX_FIELDS {
            return Err(StateError::Malformed);
        }
        let unknown2 = if unknown1 == DATABASE_STRING_INDICATOR {
            Some(self.text32()?)
        } else {
            None
        };
        let index_infos: Vec<u32> = self
            .words_vec(fields)?
            .into_iter()
            .map(i32::cast_unsigned)
            .collect();
        let row_count = self.count()?;
        if row_count > MAX_ROWS {
            return Err(StateError::Malformed);
        }
        let rows = self.cdb_rows_or_legacy(&index_infos, row_count, is_last)?;
        Ok(CdbType {
            unknown1,
            unknown2,
            index_infos,
            rows,
        })
    }

    /// The rows of a type. A save written by an earlier release of this engine
    /// also stores zero words for unassigned fields, so when the rows as laid
    /// out today do not end where the type must, that layout is tried too.
    fn cdb_rows_or_legacy(
        &mut self,
        index_infos: &[u32],
        row_count: usize,
        is_last: bool,
    ) -> Result<Vec<CdbRow>, StateError> {
        let start = self.rest;
        let (int_count, string_count) = row_value_counts(index_infos);
        let rows = self.cdb_rows(row_count, int_count, string_count);
        let legacy_ints: Vec<u32> = index_infos
            .iter()
            .copied()
            .filter(|&info| info < LEGACY_STRING_BASE)
            .collect();
        let legacy_strings: Vec<u32> = index_infos
            .iter()
            .copied()
            .filter(|&info| info >= LEGACY_STRING_BASE)
            .collect();
        let same_layout = legacy_ints.len() == int_count && legacy_strings.len() == string_count;
        if same_layout || (rows.is_ok() && self.at_cdb_type_end(is_last)) {
            return rows;
        }
        let canonical_rest = self.rest;
        self.rest = start;
        match self.cdb_rows(row_count, legacy_ints.len(), legacy_strings.len()) {
            Ok(mut legacy) if self.at_cdb_type_end(is_last) => {
                for row in &mut legacy {
                    keep_assigned(&mut row.ints, &legacy_ints, |slot| {
                        matches!(slot, DbValueIndex::Int(_))
                    });
                    keep_assigned(&mut row.strings, &legacy_strings, |slot| {
                        matches!(slot, DbValueIndex::String(_))
                    });
                }
                Ok(legacy)
            }
            _ => {
                self.rest = canonical_rest;
                rows
            }
        }
    }

    fn cdb_rows(
        &mut self,
        row_count: usize,
        int_count: usize,
        string_count: usize,
    ) -> Result<Vec<CdbRow>, StateError> {
        let mut rows = Vec::new();
        for _ in 0..row_count {
            let ints = self.words_vec(int_count)?;
            let mut strings = Vec::new();
            for _ in 0..string_count {
                strings.push(self.text32()?);
            }
            rows.push(CdbRow { ints, strings });
        }
        Ok(rows)
    }

    /// Whether the unread bytes are what may follow a type: the next type's
    /// separator, or after the last one the closing zero and the trailer.
    fn at_cdb_type_end(&self, is_last: bool) -> bool {
        if is_last {
            matches!(self.rest, [] | [0] | [0, CONTAINER_TRAILER])
        } else {
            self.rest.starts_with(&DATABASE_TYPE_SEPARATOR)
        }
    }
}

/// The first info past the int fields as earlier releases counted them: they
/// stored an int for every lower info and a string for every other one.
const LEGACY_STRING_BASE: u32 = 2000;

/// Drops the values whose field, listed in `infos` in the same order, is not
/// one `assigned` accepts.
fn keep_assigned<T>(values: &mut Vec<T>, infos: &[u32], assigned: fn(DbValueIndex) -> bool) {
    let mut infos = infos.iter();
    values.retain(|_| {
        infos
            .next()
            .is_some_and(|&info| assigned(DbValueIndex::from_index_info(info)))
    });
}
