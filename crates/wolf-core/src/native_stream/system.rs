//! The system and variable blocks: the system words and strings, the BGM / BGS state,
//! the v2.00 music record, and their read and write.

use super::*;

/// One run of the system block, in stream order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemPart {
    /// A run not decoded further.
    Raw(Raw),
    /// The play time in whole seconds (system variable 29).
    PlayTime(i32),
    /// The play counter, 60 to the second.
    PlayFrames(i32),
    /// The music playing, `u16` length.
    Bgm(RawText),
}

/// How the getter reads a system variable out of the system block.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SystemField {
    /// A `u8` read as a signed byte (`movsx`).
    I8,
    /// A `u16` read as a signed word (`movsx`).
    I16,
    /// A little-endian `i32`.
    I32,
}

impl SystemField {
    /// The value at `at` of `bytes`, sign-extended; `None` when the run is too short.
    fn read(self, bytes: &[u8], at: usize) -> Option<i32> {
        let rest = bytes.get(at..)?;
        Some(match self {
            Self::I8 => i32::from(i8::from_le_bytes(*rest.first_chunk()?)),
            Self::I16 => i32::from(i16::from_le_bytes(*rest.first_chunk()?)),
            Self::I32 => i32::from_le_bytes(*rest.first_chunk()?),
        })
    }

    /// Writes `value` at `at` of `bytes` as the getter reads it back (a narrow field keeps the
    /// low bits, as Game.exe's setter does); false when the run is too short.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "the narrow fields truncate as Game.exe's setter does"
    )]
    pub(crate) fn write(self, bytes: &mut [u8], at: usize, value: i32) -> bool {
        let (width, le): (usize, [u8; 4]) = match self {
            Self::I8 => (1, i32::from(value as i8).to_le_bytes()),
            Self::I16 => (2, i32::from(value as i16).to_le_bytes()),
            Self::I32 => (4, value.to_le_bytes()),
        };
        match (bytes.get_mut(at..at.saturating_add(width)), le.get(..width)) {
            (Some(slot), Some(value)) if slot.len() == value.len() => {
                slot.copy_from_slice(value);
                true
            }
            _ => false,
        }
    }
}

/// Writes the system variables of `variables` the run `name` holds into `bytes`, each from the
/// value in `held` (a variable the engine never held stays as the run has it). Variable 37 is
/// not in this table: its run is patched on its own.
pub(crate) fn write_system_fields(
    name: &str,
    bytes: &mut [u8],
    held: &crate::var_table::VarTable<i32>,
) {
    for &(n, run, at, field) in &SYSTEM_FIELDS {
        if run == name
            && let Some(&value) = held.get(&n)
        {
            field.write(bytes, at, value);
        }
    }
}

/// The system variables the system block holds: the variable, the run and
/// the offset in it, and the width. The cases of the getter's switch table
/// give the object offset, the run of §D the place in the stream.
/// Variable 12 is a global, 13 is computed, and the rest are
/// not in the stream.
pub(super) const SYSTEM_FIELDS: [(u32, &str, usize, SystemField); 23] = [
    (0, WINDOW_WORDS_RUN, 8, SystemField::I32),
    (1, WINDOW_WORDS_RUN, 12, SystemField::I32),
    (2, WINDOW_WORDS_RUN, 16, SystemField::I32),
    (3, WINDOW_WORDS_RUN, 20, SystemField::I32),
    (4, WINDOW_WORDS_RUN, 24, SystemField::I32),
    (5, MESSAGE_WORDS_RUN, 11, SystemField::I16),
    (6, MESSAGE_WORDS_RUN, 13, SystemField::I16),
    (7, WINDOW_WORDS_RUN, 40, SystemField::I32),
    (8, FONT_WORDS_RUN, 0, SystemField::I32),
    (9, MESSAGE_WORDS_RUN, 19, SystemField::I32),
    (10, MESSAGE_WORDS_RUN, 27, SystemField::I32),
    (11, MESSAGE_WORDS_RUN, 23, SystemField::I32),
    (14, MESSAGE_WORDS_RUN, 31, SystemField::I8),
    (15, MESSAGE_WORDS_RUN, 3, SystemField::I32),
    (16, MESSAGE_WORDS_RUN, 7, SystemField::I32),
    (17, WINDOW_WORDS_RUN, 28, SystemField::I32),
    (18, WINDOW_WORDS_RUN, 32, SystemField::I32),
    (19, WINDOW_WORDS_RUN, 36, SystemField::I32),
    (SYSTEM_HERO_SHADOW, MESSAGE_WORDS_RUN, 1, SystemField::I16),
    (SYSTEM_FOLLOWER_SPACING, "+0x978", 0, SystemField::I16),
    (100, MASTER_VOLUMES_RUN, 0, SystemField::I32),
    (101, MASTER_VOLUMES_RUN, 4, SystemField::I32),
    (102, MASTER_VOLUMES_RUN, 8, SystemField::I32),
];

/// The music of a `0x7D` system record: the `u16`-length text and the volume and
/// pitch the writer puts after it. Owner saves of the v2.0 game hold
/// `BGM/[HMIX]….ogg` with 50 and 100, and an empty text with 100 and 80 once the music stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct V200Music {
    /// Where the text's length word starts in the record.
    pub(super) at: usize,
    pub(super) text: RawText,
    /// Where the three words start (right after the text).
    pub(super) words_at: usize,
    pub(super) volume: i32,
    pub(super) pitch: i32,
}

impl V200Music {
    pub(super) fn find(record: &[u8]) -> Option<Self> {
        Self::find_slot(record, 0)
    }

    /// The background sound of a `0x7D` record: the second `u16`-length text with its three
    /// words, right after the music's.
    pub(super) fn find_bgs(record: &[u8]) -> Option<Self> {
        Self::find_slot(record, 1)
    }

    /// Slot `slot` of the two (text, three words) pairs that start at the music's text.
    pub(super) fn find_slot(record: &[u8], slot: usize) -> Option<Self> {
        let mut reader = StateReader::new(record, StateLayout::Version200);
        let (rest, _) = reader.v200_system_scan().ok()?;
        let mut at = record.len().checked_sub(rest)?;
        for _ in 0..slot {
            let len = usize::from(u16::from_le_bytes(*record.get(at..)?.first_chunk()?));
            // The text's length word, the text, then the three words.
            at = at.checked_add(2)?.checked_add(len)?.checked_add(12)?;
        }
        let len = usize::from(u16::from_le_bytes(*record.get(at..)?.first_chunk()?));
        let text_at = at.checked_add(2)?;
        let words_at = text_at.checked_add(len)?;
        let (words, _) = record.get(words_at..)?.as_chunks::<4>();
        let [volume, pitch, ..] = words else {
            return None;
        };
        Some(Self {
            at,
            text: RawText(record.get(text_at..words_at)?.to_vec()),
            words_at,
            volume: i32::from_le_bytes(*volume),
            pitch: i32::from_le_bytes(*pitch),
        })
    }

    /// `record` with `file` in place of the text and `levels` (volume, pitch) over the first two
    /// of the three words after it, the third word and the rest as they were. `None` when the
    /// record does not hold the third word.
    pub(super) fn rewritten(
        &self,
        record: &[u8],
        file: &RawText,
        levels: Option<(i32, i32)>,
    ) -> Option<Vec<u8>> {
        let head = record.get(..self.at)?;
        // The third word and the rest of the record, after the volume and the pitch.
        let tail = record.get(self.words_at.checked_add(8)?..)?;
        if tail.len() < 4 {
            return None;
        }
        let (volume, pitch) = levels.unwrap_or((self.volume, self.pitch));
        let mut bytes = Vec::with_capacity(record.len().saturating_add(file.0.len()));
        bytes.extend_from_slice(head);
        bytes.extend_from_slice(
            &u16::try_from(file.0.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        bytes.extend_from_slice(file.0.get(..usize::from(u16::MAX)).unwrap_or(&file.0));
        bytes.extend_from_slice(&volume.to_le_bytes());
        bytes.extend_from_slice(&pitch.to_le_bytes());
        bytes.extend_from_slice(tail);
        Some(bytes)
    }
}

/// Where system variable 37 (an `i16`) sits in a `0x7D` system record, `None` when the
/// record does not walk.
pub(crate) fn v200_follower_spacing_at(record: &[u8]) -> Option<usize> {
    let mut reader = StateReader::new(record, StateLayout::Version200);
    let (_, rest) = reader.v200_system_scan().ok()?;
    record.len().checked_sub(rest)
}

/// Where the master volumes (system variables 100 to 102, the three `i32`)
/// start in a `0x7D` system record: the twelve bytes before the music's text. `None` when the
/// record does not walk.
pub(crate) fn v200_master_volumes_at(record: &[u8]) -> Option<usize> {
    let mut reader = StateReader::new(record, StateLayout::Version200);
    let (rest, _) = reader.v200_system_scan().ok()?;
    record.len().checked_sub(rest)?.checked_sub(
        V200_MASTER_VOLUME_VARIABLES
            .len()
            .checked_mul(std::mem::size_of::<i32>())?,
    )
}

/// Appends the system variables a `0x7D` record's run holds, in this order:
/// the fog (all five words or none), system variable 36 (the hero's shadow, an
/// `i16` at byte 131), system variable 37 (the `i16`), the key repeat's waits (variables 15 and 16), the window
/// positions, and the master volumes (variables 100 to 102).
fn v200_system_variables(bytes: &[u8], variables: &mut Vec<(u32, i32)>) {
    let push_words = |variables: &mut Vec<(u32, i32)>, ns: &[u32], words: &[[u8; 4]]| {
        for (&n, word) in ns.iter().zip(words) {
            variables.push((n, i32::from_le_bytes(*word)));
        }
    };
    if let Some(words) = word_run(bytes, V200_FOG_AT, V200_FOG_VARIABLES.len()) {
        push_words(variables, &V200_FOG_VARIABLES, words);
    }
    if let Some(word) = bytes
        .get(V200_HERO_SHADOW_AT..)
        .and_then(|b| b.first_chunk())
    {
        variables.push((SYSTEM_HERO_SHADOW, i32::from(i16::from_le_bytes(*word))));
    }
    if let Some(at) = v200_follower_spacing_at(bytes)
        && let Some(word) = bytes.get(at..).and_then(|b| b.first_chunk())
    {
        variables.push((
            SYSTEM_FOLLOWER_SPACING,
            i32::from(i16::from_le_bytes(*word)),
        ));
    }
    for (n, at) in [
        (SYSTEM_KEY_REPEAT_FIRST, V200_KEY_REPEAT_FIRST_AT),
        (SYSTEM_KEY_REPEAT_NEXT, V200_KEY_REPEAT_NEXT_AT),
    ] {
        if let Some(word) = bytes.get(at..).and_then(|b| b.first_chunk()) {
            variables.push((n, i32::from_le_bytes(*word)));
        }
    }
    for (n, at, field) in V200_MESSAGE_FIELDS {
        if let Some(value) = field.read(bytes, at) {
            variables.push((n, value));
        }
    }
    if let Some(words) = word_run(bytes, V200_WINDOW_AT, V200_WINDOW_VARIABLES.len()) {
        push_words(variables, &V200_WINDOW_VARIABLES, words);
    }
    if let Some(words) = v200_master_volumes_at(bytes)
        .and_then(|at| word_run(bytes, at, V200_MASTER_VOLUME_VARIABLES.len()))
    {
        push_words(variables, &V200_MASTER_VOLUME_VARIABLES, words);
    }
}

/// The `count` words that start at byte `at` of `bytes`, `None` unless all of them lie inside.
pub(crate) fn word_run(bytes: &[u8], at: usize, count: usize) -> Option<&[[u8; 4]]> {
    let end = count.checked_mul(4)?.checked_add(at)?;
    Some(bytes.get(at..end)?.as_chunks::<4>().0)
}

/// [`word_run`] to write through.
pub(crate) fn word_run_mut(bytes: &mut [u8], at: usize, count: usize) -> Option<&mut [[u8; 4]]> {
    let end = count.checked_mul(4)?.checked_add(at)?;
    Some(bytes.get_mut(at..end)?.as_chunks_mut::<4>().0)
}

/// A background sound playing on one channel, as the system block stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgsChannelState {
    /// The channel number.
    pub channel: i32,
    /// The sound file, in the stream's text encoding.
    pub file: RawText,
    /// The number kept for the channel in the first table (a list row, or the stream's -1 or
    /// -3 for none); -1 for a layout that has no such table.
    pub number: i32,
    /// Percent.
    pub volume: i32,
    /// Percent.
    pub pitch: i32,
    /// -255..=255.
    pub pan: i32,
    /// The record's last word, not decoded.
    pub extra: i32,
}

/// The (channel, number) pairs of [`BGS_NUMBERS_RUN`]; `None` when the run is cut short.
pub(super) fn read_bgs_numbers(bytes: &[u8]) -> Option<Vec<(i32, i32)>> {
    let count = usize::try_from(i32_at(bytes, 0)?).ok()?;
    (0..count)
        .map(|n| {
            let at = n.checked_mul(8)?.checked_add(4)?;
            Some((i32_at(bytes, at)?, i32_at(bytes, at.checked_add(4)?)?))
        })
        .collect()
}

/// The channels of [`BGS_SOUNDS_RUN`], their number left at -1; `None` when the run is cut short.
pub(super) fn read_bgs_sounds(bytes: &[u8]) -> Option<Vec<BgsChannelState>> {
    let count = usize::try_from(i32_at(bytes, 0)?).ok()?;
    let mut at = 4_usize;
    let mut channels = Vec::new();
    for _ in 0..count {
        let channel = i32_at(bytes, at)?;
        at = at.checked_add(4)?;
        let len = usize::from(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
        at = at.checked_add(2)?;
        let end = at.checked_add(len)?;
        let file = RawText(bytes.get(at..end)?.to_vec());
        at = end;
        let word = |n: usize| i32_at(bytes, at.checked_add(n.checked_mul(4)?)?);
        channels.push(BgsChannelState {
            channel,
            file,
            number: -1,
            volume: word(0)?,
            pitch: word(1)?,
            pan: word(2)?,
            extra: word(3)?,
        });
        at = at.checked_add(16)?;
    }
    Some(channels)
}

/// [`BGS_NUMBERS_RUN`] as a build before `0x93` writes it: channel 0's number alone, -1 when
/// the table holds none (what such a save holds with no sound playing).
fn write_one_bgs_number(w: &mut StreamWriter, raw: &Raw) {
    let number = read_bgs_numbers(&raw.bytes)
        .and_then(|pairs| pairs.into_iter().find(|&(channel, _)| channel == 0))
        .map_or(-1, |(_, number)| number);
    w.mark(raw.name, false, |w| w.i32(number));
}

/// [`BGS_SOUNDS_RUN`] as a build before `0x93` writes it: channel 0's name, volume, pitch
/// and last word, with no count and no key; an empty name and three zeros when the table holds
/// no channel 0 (what such a save holds with no sound playing).
fn write_one_bgs_sound(w: &mut StreamWriter, raw: &Raw) {
    let channel = read_bgs_sounds(&raw.bytes)
        .and_then(|channels| channels.into_iter().find(|channel| channel.channel == 0));
    let (file, words) = channel.map_or((RawText(vec![0]), [0; 3]), |channel| {
        (channel.file, [channel.volume, channel.pitch, channel.extra])
    });
    w.mark(raw.name, true, |w| {
        w.text16(&file);
        w.words(&words);
    });
}

/// [`BGS_NUMBERS_RUN`] for `channels`.
pub(super) fn write_bgs_numbers(channels: &[BgsChannelState]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(
        &i32::try_from(channels.len())
            .unwrap_or(i32::MAX)
            .to_le_bytes(),
    );
    for channel in channels {
        bytes.extend_from_slice(&channel.channel.to_le_bytes());
        bytes.extend_from_slice(&channel.number.to_le_bytes());
    }
    bytes
}

/// [`BGS_SOUNDS_RUN`] for `channels`.
pub(super) fn write_bgs_sounds(channels: &[BgsChannelState]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(
        &i32::try_from(channels.len())
            .unwrap_or(i32::MAX)
            .to_le_bytes(),
    );
    for channel in channels {
        bytes.extend_from_slice(&channel.channel.to_le_bytes());
        let file = channel
            .file
            .0
            .get(..usize::from(u16::MAX))
            .unwrap_or(&channel.file.0);
        bytes.extend_from_slice(&u16::try_from(file.len()).unwrap_or(u16::MAX).to_le_bytes());
        bytes.extend_from_slice(file);
        for word in [channel.volume, channel.pitch, channel.pan, channel.extra] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    bytes
}

impl SystemBlock {
    /// The play time in seconds (the `u32` in the `0x7D` record).
    pub fn play_seconds(&self) -> Option<i32> {
        self.parts.iter().find_map(|part| match part {
            SystemPart::PlayTime(seconds) => Some(*seconds),
            SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => {
                word_run(&raw.bytes, V200_PLAY_SECONDS_AT, 1)?
                    .first()
                    .copied()
                    .map(i32::from_le_bytes)
            }
            _ => None,
        })
    }

    /// The play counter.
    pub fn play_frames(&self) -> Option<i32> {
        self.parts.iter().find_map(|part| match part {
            SystemPart::PlayFrames(frames) => Some(*frames),
            _ => None,
        })
    }

    /// The system variables the block holds (the message window, the choice
    /// window, the key repeat and the like), as (variable, value) pairs in
    /// variable order. A variable whose run is missing or short is left out.
    pub fn system_variables(&self) -> Vec<(u32, i32)> {
        let run = |name: &str| {
            self.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if raw.name == name => Some(raw.bytes.as_slice()),
                _ => None,
            })
        };
        let mut variables: Vec<(u32, i32)> = SYSTEM_FIELDS
            .iter()
            .filter_map(|&(n, name, at, field)| {
                let bytes = run(name)?;
                Some((n, field.read(bytes, at)?))
            })
            .collect();
        if let Some(bytes) = run(V200_SYSTEM_RUN) {
            v200_system_variables(bytes, &mut variables);
        }
        variables
    }

    /// Writes system variable `n` where the block holds it (the table of
    /// [`Self::system_variables`], the play time, and the fog, window, key repeat, master volume,
    /// hero shadow and follower spacing words of a `0x7D` record); false, changing nothing, when the block does not hold
    /// it. A narrow field keeps the low bits of `value`, as Game.exe's setter does.
    pub fn set_system_variable(&mut self, n: u32, value: i32) -> bool {
        if n == SYSTEM_PLAY_TIME {
            return self.set_play_seconds(value);
        }
        let mut written = false;
        for part in &mut self.parts {
            let SystemPart::Raw(raw) = part else {
                continue;
            };
            if raw.name == V200_SYSTEM_RUN {
                written |= write_v200_system_variable(&mut raw.bytes, n, value);
            }
            for &(k, name, at, field) in &SYSTEM_FIELDS {
                if k == n && name == raw.name {
                    written |= field.write(&mut raw.bytes, at, value);
                }
            }
        }
        written
    }

    /// Writes the play time in seconds: its own part, or the `u32` at byte 2 of a `0x7D`
    /// record; false when the block holds neither.
    fn set_play_seconds(&mut self, value: i32) -> bool {
        for part in &mut self.parts {
            match part {
                SystemPart::PlayTime(seconds) => {
                    *seconds = value;
                    return true;
                }
                SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => {
                    if let Some([word]) = word_run_mut(&mut raw.bytes, V200_PLAY_SECONDS_AT, 1) {
                        *word = value.to_le_bytes();
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The music playing (in a `0x7D` record).
    pub fn bgm(&self) -> Option<RawText> {
        self.parts.iter().find_map(|part| match part {
            SystemPart::Bgm(bgm) => Some(bgm.clone()),
            SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => {
                V200Music::find(&raw.bytes).map(|music| music.text)
            }
            _ => None,
        })
    }

    /// The volume, pitch and pan of the music playing. A `0x7D`
    /// record holds the volume and the pitch and no pan.
    pub fn bgm_levels(&self) -> Option<BgmLevels> {
        if let Some(music) = self.parts.iter().find_map(|part| match part {
            SystemPart::Raw(raw) if raw.name == V200_SYSTEM_RUN => V200Music::find(&raw.bytes),
            _ => None,
        }) {
            return Some(BgmLevels {
                volume: music.volume,
                pitch: music.pitch,
                pan: 0,
            });
        }
        let raw = self.parts.iter().find_map(|part| match part {
            SystemPart::Raw(raw) if raw.name == BGM_LEVELS_RUN => Some(raw),
            _ => None,
        })?;
        let (words, _) = raw.bytes.as_chunks::<4>();
        let word = |n: usize| words.get(n).copied().map(i32::from_le_bytes);
        Some(BgmLevels {
            volume: word(0)?,
            pitch: word(1)?,
            pan: word(3)?,
        })
    }

    /// Writes the music of a `0x7D` record: `file` in place of its text, and `levels` (volume,
    /// pitch) over the first two of the three words after it. The third word and the rest of
    /// the record stay as they are. Does nothing for another layout or a record that does not
    /// walk.
    pub fn set_v200_music(&mut self, file: RawText, levels: Option<(i32, i32)>) {
        for part in &mut self.parts {
            if let SystemPart::Raw(raw) = part
                && raw.name == V200_SYSTEM_RUN
                && let Some(music) = V200Music::find(&raw.bytes)
                && let Some(bytes) = music.rewritten(&raw.bytes, &file, levels)
            {
                raw.bytes = bytes;
                return;
            }
        }
    }

    /// The background sounds playing, by channel. The layouts after `0x7D` hold two paired tables
    /// of the active channels (channel and number; then for each: channel, file, volume,
    /// pitch, pan and one more word); a `0x7D` record holds channel 0 only, as the second
    /// (text, three words) pair after the music, whose pan reads 0. A run that does not walk reads
    /// as no sound.
    pub fn bgs_channels(&self) -> Vec<BgsChannelState> {
        let run = |name: &str| {
            self.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if raw.name == name => Some(raw.bytes.as_slice()),
                _ => None,
            })
        };
        if let Some(record) = run(V200_SYSTEM_RUN) {
            return V200Music::find_bgs(record)
                .filter(|bgs| bgs.text.0.first().is_some_and(|&byte| byte != 0))
                .map(|bgs| BgsChannelState {
                    channel: 0,
                    file: bgs.text,
                    number: -1,
                    volume: bgs.volume,
                    pitch: bgs.pitch,
                    pan: 0,
                    extra: 0,
                })
                .into_iter()
                .collect();
        }
        let numbers = run(BGS_NUMBERS_RUN)
            .and_then(read_bgs_numbers)
            .unwrap_or_default();
        run(BGS_SOUNDS_RUN)
            .and_then(read_bgs_sounds)
            .unwrap_or_default()
            .into_iter()
            .map(|mut channel| {
                channel.number = numbers
                    .iter()
                    .find(|&&(key, _)| key == channel.channel)
                    .map_or(-1, |&(_, number)| number);
                channel
            })
            .collect()
    }

    /// Writes the background sounds playing: both tables of the layouts after `0x7D`, from
    /// `channels`, or channel 0 of a `0x7D` record (its levels stay as they were when it holds no
    /// sound, and its third word always does). Does nothing for a block that holds neither.
    pub fn set_bgs_channels(&mut self, channels: &[BgsChannelState]) {
        for part in &mut self.parts {
            let SystemPart::Raw(raw) = part else {
                continue;
            };
            match raw.name {
                V200_SYSTEM_RUN => set_v200_bgs(raw, channels),
                BGS_NUMBERS_RUN => raw.bytes = write_bgs_numbers(channels),
                BGS_SOUNDS_RUN => raw.bytes = write_bgs_sounds(channels),
                _ => {}
            }
        }
    }

    /// The runs of the block in stream order, for a report.
    pub fn pieces(&self) -> Vec<Piece> {
        pieces(|w| self.write(w))
    }

    pub(super) fn write(&self, w: &mut StreamWriter) {
        for part in &self.parts {
            match part {
                SystemPart::Raw(raw) => match raw.name {
                    STRING_SETS_RUN if !w.holds(Gates::string_sets) => {}
                    STRING_PAIRS_RUN | VECTOR_DA0_RUN if !w.holds(Gates::string_pairs) => {}
                    GLOBAL_984_RUN => w.raw_len(raw, Gates::global_984_len),
                    BGS_NUMBERS_RUN if !w.holds(Gates::counted_bgs) => write_one_bgs_number(w, raw),
                    BGS_SOUNDS_RUN if !w.holds(Gates::counted_bgs) => write_one_bgs_sound(w, raw),
                    BGM_LEVELS_RUN => w.raw_len(raw, Gates::bgm_levels_len),
                    C7C_RUN => w.raw_len(raw, Gates::c7c_len),
                    PERMISSION_TABLE_RUN => w.raw_len(raw, Gates::permission_table_len),
                    D8A_RUN => w.raw_len(raw, Gates::d8a_len),
                    _ => w.raw(raw),
                },
                SystemPart::PlayTime(seconds) => w.mark("+0x8d0", false, |w| w.i32(*seconds)),
                SystemPart::PlayFrames(frames) => w.mark("+0xa00", false, |w| w.i32(*frames)),
                SystemPart::Bgm(bgm) => w.mark("+0xa40", true, |w| w.text16(bgm)),
            }
        }
    }
}

impl VariableBlock {
    /// The store; the `0x7D` layout ends it with the common strings, where
    /// the later ones add the keyed table.
    pub(super) fn write(&self, w: &mut StreamWriter, layout: StateLayout) {
        w.i32(self.random_state);
        w.count(self.map_selves.len());
        for events in &self.map_selves {
            w.count(events.len());
            for values in events {
                w.u8(u8::try_from(values.len()).unwrap_or(u8::MAX));
                w.words(values);
            }
        }
        w.count(self.banks.len());
        for bank in &self.banks {
            w.vec32(bank);
        }
        w.count(self.strings.len());
        for string in &self.strings {
            w.text32(string);
        }
        w.count(self.common_ints.len());
        for values in &self.common_ints {
            w.u8(u8::try_from(values.len()).unwrap_or(u8::MAX));
            w.words(values);
        }
        w.count(self.common_strings.len());
        for strings in &self.common_strings {
            w.u8(u8::try_from(strings.len()).unwrap_or(u8::MAX));
            for string in strings {
                w.text32(string);
            }
        }
        // The `0x7D` store and the builds before `0x95` have no keyed table.
        if layout == StateLayout::Version200 || !w.holds(Gates::keyed) {
            return;
        }
        w.count(self.keyed.len());
        for &(key, value) in &self.keyed {
            w.i32(key);
            w.u8(value);
        }
    }
}

impl StateReader<'_> {
    /// The first background-sound table ([`BGS_NUMBERS_RUN`]), kept as the counted list the
    /// builds from `0x93` write: an earlier build's one word is channel 0's number.
    fn bgs_numbers(&mut self) -> Result<Raw, StateError> {
        if self.gates().counted_bgs() {
            return self.capture(BGS_NUMBERS_RUN, false, |r| r.skip_records(8));
        }
        let number = self.i32()?;
        Ok(Raw {
            name: BGS_NUMBERS_RUN,
            bytes: [1, 0, number]
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect(),
            text: false,
        })
    }

    /// The music's levels ([`BGM_LEVELS_RUN`]), kept as four words: an earlier build's three
    /// (before `0x93`) read with a pan of 0.
    fn bgm_levels(&mut self) -> Result<Raw, StateError> {
        let len = self.gates().bgm_levels_len();
        let mut raw = self.raw(BGM_LEVELS_RUN, len)?;
        raw.bytes.resize(4 * 4, 0);
        Ok(raw)
    }

    /// The second background-sound table ([`BGS_SOUNDS_RUN`]), kept as the counted list the
    /// builds from `0x93` write: an earlier build's one uncounted entry (a name and three words)
    /// is channel 0's, its words read as the volume, the pitch and the undecoded last word (as
    /// the `0x7D` record's third), with a pan of 0.
    fn bgs_sounds(&mut self) -> Result<Raw, StateError> {
        if self.gates().counted_bgs() {
            return self.capture(BGS_SOUNDS_RUN, true, |r| {
                for _ in 0..r.count()? {
                    r.skip(4)?;
                    r.skip_text16()?;
                    r.skip_words(4)?;
                }
                Ok(())
            });
        }
        let file = self.text16()?;
        let [volume, pitch, extra] = [self.i32()?, self.i32()?, self.i32()?];
        let channel = BgsChannelState {
            channel: 0,
            file,
            number: -1,
            volume,
            pitch,
            pan: 0,
            extra,
        };
        Ok(Raw {
            name: BGS_SOUNDS_RUN,
            bytes: write_bgs_sounds(&[channel]),
            text: true,
        })
    }
}

impl<'a> StateReader<'a> {
    /// The system block, run by run in the order of §D.
    pub(super) fn system_block(&mut self) -> Result<SystemBlock, StateError> {
        let mut parts = Vec::new();
        macro_rules! raw {
            ($name:expr, $n:expr) => {{
                let raw = self.raw($name, $n)?;
                parts.push(SystemPart::Raw(raw));
            }};
        }
        macro_rules! walk {
            ($name:expr, $text:expr, $walk:expr) => {{
                let raw = self.capture($name, $text, $walk)?;
                parts.push(SystemPart::Raw(raw));
            }};
        }
        raw!("+0x8cc +0x8cd", 1 + 1);
        parts.push(SystemPart::PlayTime(self.i32()?));
        raw!("+0x8d4 +0x8dc", 4 + 4);
        parts.push(SystemPart::Raw(self.bgs_numbers()?));
        raw!(WINDOW_WORDS_RUN, 4 * (2 + 9));
        raw!(
            "+0x914 +0x926 +0x928 +0x92a +0x930 +0x932",
            0x12 + 2 + 2 + 6 + 2 + 2
        );
        raw!(FONT_WORDS_RUN, 4 * 9);
        raw!(
            MESSAGE_WORDS_RUN,
            1 + 2 + 4 + 4 + 2 + 2 + 2 + 2 + 4 + 4 + 4 + 1
        );
        raw!("+0x998 … +0x9a8 +0x9ac", 4 * 5 + 1);
        walk!("+0x9b0 strings", true, |r| {
            for _ in 0..r.count()? {
                r.skip_text32()?;
            }
            Ok(())
        });
        walk!("+0x9c8 vector", false, Self::skip_vec32);
        raw!("+0x9d4 … +0x9fc", 4 * 11);
        raw!("+0x978", 2);
        walk!("+0xa04", true, Self::skip_text16);
        walk!("+0xa1c", true, Self::skip_text16);
        parts.push(SystemPart::PlayFrames(self.i32()?));
        raw!(MASTER_VOLUMES_RUN, 3 * 4);
        parts.push(SystemPart::Bgm(self.text16()?));
        parts.push(SystemPart::Raw(self.bgm_levels()?));
        parts.push(SystemPart::Raw(self.bgs_sounds()?));
        walk!("+0xa84", true, Self::skip_text16);
        walk!("+0xa9c", true, Self::skip_text16);
        raw!("+0xafc +0xafd", 2);
        walk!("+0xab4", true, Self::skip_text16);
        walk!("+0xae4", true, Self::skip_text16);
        walk!("+0xacc", true, Self::skip_text16);
        raw!("+0xb00 … +0xb10 +0xb44 … +0xb60", 4 * (5 + 8));
        raw!("+0xb64 +0xb65", 2);
        raw!(
            "+0xb80 +0xb88 +0xb8c +0xb90, 24 words +0xb94 …, +0xc24 +0xc28 +0xc2c +0xc78",
            4 * (4 + 2 * 12 + 4)
        );
        walk!("+0xc30", true, Self::skip_text32);
        walk!("+0xc48 strings", true, |r| {
            for _ in 0..r.count()? {
                r.skip_text32()?;
            }
            Ok(())
        });
        let gates = self.gates();
        raw!(C7C_RUN, gates.c7c_len());
        raw!(PERMISSION_TABLE_RUN, gates.permission_table_len());
        raw!(D8A_RUN, gates.d8a_len());
        self.system_block_end(&mut parts)?;
        Ok(SystemBlock { parts })
    }

    /// The runs that close the system block, which the builds before `0x99` write in part
    /// ([`Gates`]): the string sets, the string pairs, the words, (the
    /// `0xA0` layout) and the vector.
    fn system_block_end(&mut self, parts: &mut Vec<SystemPart>) -> Result<(), StateError> {
        let gates = self.gates();
        if gates.string_sets() {
            let raw = self.capture(STRING_SETS_RUN, true, Self::skip_string_sets)?;
            parts.push(SystemPart::Raw(raw));
        }
        if gates.string_pairs() {
            let raw = self.capture(STRING_PAIRS_RUN, true, Self::skip_string_pairs)?;
            parts.push(SystemPart::Raw(raw));
        }
        let global_984 = gates.global_984_len();
        if global_984 > 0 {
            parts.push(SystemPart::Raw(self.raw(GLOBAL_984_RUN, global_984)?));
        }
        if self.layout == StateLayout::Version300 {
            parts.push(SystemPart::Raw(self.raw("+0xdb0", 4)?));
        }
        if gates.string_pairs() {
            let raw = self.capture(VECTOR_DA0_RUN, false, Self::skip_vec32)?;
            parts.push(SystemPart::Raw(raw));
        }
        Ok(())
    }

    /// `i32 n` sets of `i32 m` strings (`i32` length each), passed over.
    fn skip_string_sets(&mut self) -> Result<(), StateError> {
        for _ in 0..self.count()? {
            for _ in 0..self.count()? {
                self.skip_text32()?;
            }
        }
        Ok(())
    }

    /// `i32 n` pairs of strings (`i32` length each), passed over.
    fn skip_string_pairs(&mut self) -> Result<(), StateError> {
        for _ in 0..self.count()? {
            self.skip_text32()?;
            self.skip_text32()?;
        }
        Ok(())
    }

    /// The variable block.
    pub(super) fn variable_block(&mut self) -> Result<VariableBlock, StateError> {
        let random_state = self.i32()?;
        let mut map_selves = Vec::new();
        for _ in 0..self.count()? {
            let mut events = Vec::new();
            for _ in 0..self.count()? {
                let n = usize::from(self.u8()?);
                events.push(self.words_vec(n)?);
            }
            map_selves.push(events);
        }
        let mut banks = Vec::new();
        for _ in 0..self.count()? {
            banks.push(self.vec32()?);
        }
        let mut strings = Vec::new();
        for _ in 0..self.count()? {
            strings.push(self.text32()?);
        }
        let mut common_ints = Vec::new();
        for _ in 0..self.count()? {
            let n = usize::from(self.u8()?);
            common_ints.push(self.words_vec(n)?);
        }
        let mut common_strings = Vec::new();
        for _ in 0..self.count()? {
            let mut group = Vec::new();
            for _ in 0..self.u8()? {
                group.push(self.text32()?);
            }
            common_strings.push(group);
        }
        // The `0x7D` store ends with the common strings, as do the stores of the builds before
        // `0x95`, which have no keyed table.
        if self.layout == StateLayout::Version200 || !self.gates().keyed() {
            return Ok(VariableBlock {
                random_state,
                map_selves,
                banks,
                strings,
                common_ints,
                common_strings,
                keyed: Vec::new(),
            });
        }
        let n = self.count()?;
        let bytes = self.take(n.checked_mul(5).ok_or(StateError::Truncated)?)?;
        let keyed = bytes
            .as_chunks::<5>()
            .0
            .iter()
            .map(|entry| {
                (
                    i32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]),
                    entry[4],
                )
            })
            .collect();
        Ok(VariableBlock {
            random_state,
            map_selves,
            banks,
            strings,
            common_ints,
            common_strings,
            keyed,
        })
    }
}

/// Writes system variable `n` into the bytes of a `0x7D` record where the record holds it
/// (the fog, window, key repeat and master volume words, or the 16-bit hero shadow and
/// follower spacing); false when it does not.
fn write_v200_system_variable(bytes: &mut [u8], n: u32, value: i32) -> bool {
    let at = V200_FOG_VARIABLES
        .iter()
        .position(|&k| k == n)
        .and_then(|i| V200_FOG_AT.checked_add(i.checked_mul(4)?))
        .or_else(|| {
            let i = V200_WINDOW_VARIABLES.iter().position(|&k| k == n)?;
            V200_WINDOW_AT.checked_add(i.checked_mul(4)?)
        })
        .or(match n {
            SYSTEM_KEY_REPEAT_FIRST => Some(V200_KEY_REPEAT_FIRST_AT),
            SYSTEM_KEY_REPEAT_NEXT => Some(V200_KEY_REPEAT_NEXT_AT),
            _ => None,
        })
        .or_else(|| {
            let i = V200_MASTER_VOLUME_VARIABLES.iter().position(|&k| k == n)?;
            v200_master_volumes_at(bytes)?.checked_add(i.checked_mul(4)?)
        });
    if let Some(at) = at {
        return SystemField::I32.write(bytes, at, value);
    }
    if let Some(&(_, at, field)) = V200_MESSAGE_FIELDS.iter().find(|&&(k, ..)| k == n) {
        return field.write(bytes, at, value);
    }
    if n == SYSTEM_HERO_SHADOW {
        return SystemField::I16.write(bytes, V200_HERO_SHADOW_AT, value);
    }
    if n == SYSTEM_FOLLOWER_SPACING
        && let Some(at) = v200_follower_spacing_at(bytes)
    {
        return SystemField::I16.write(bytes, at, value);
    }
    false
}

/// Channel 0 of `channels` into the BGS of a `0x7D` system run (its levels stay as they were when
/// it holds no sound); nothing when the run holds no BGS.
fn set_v200_bgs(raw: &mut Raw, channels: &[BgsChannelState]) {
    let channel = channels.iter().find(|c| c.channel == 0);
    let Some(bgs) = V200Music::find_bgs(&raw.bytes) else {
        return;
    };
    let file = channel.map_or_else(|| RawText(vec![0]), |c| c.file.clone());
    let levels = channel.map(|c| (c.volume, c.pitch));
    if let Some(bytes) = bgs.rewritten(&raw.bytes, &file, levels) {
        raw.bytes = bytes;
    }
}
