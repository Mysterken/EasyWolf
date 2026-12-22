//! The variable record of a native save: its layout, and reading and patching the
//! numbers and strings in place.

use super::*;

/// Where Record 3, the variable store, starts in [`NativeSave::state`] in
/// `System.sav` (offset 4110 of the payload less its 16-byte header record);
/// other saves are searched for it.
pub(super) const VARIABLE_RECORD_OFFSET: usize = 4094;

/// The bytes before the variable store's first sub-block: the random generator's
/// state, which Game.exe writes on a save and puts back on a load (§6.1).
pub(super) const RANDOM_STATE_LEN: usize = 4;

/// Number variable `2_000_000 + n` lives in bank `n / BANK_SIZE`, at index
/// `n % BANK_SIZE`: the stride of Game.exe's variable ids, and so the most
/// numbers a bank can address.
pub(super) const BANK_SIZE: u32 = 100_000;

/// Ids below `3_000_000` address banks: a v2 store writes ten, a v3 one up to
/// a hundred.
pub(super) const BANK_COUNT: u32 = 100;

/// The bank count of a v2 store; a v3 one writes [`BANK_COUNT`].
pub(super) const V2_BANK_COUNT: u32 = 10;

/// Upper bounds on Sub-block 1's counts when searching for a store's start
/// Maps holding self variables, events per map, and self variables
/// per event. No WOLF game comes near them.
pub(super) const MAX_HEAD_MAPS: u32 = 2_000;

pub(super) const MAX_HEAD_EVENTS: u32 = 10_000;

pub(super) const MAX_HEAD_SELF_VARIABLES: usize = 100;

/// The fewest common events a scanned store holds: a game has dozens (the v2
/// game 91, the Sample Game 225, the UTF-8 3.x game 520), while one accidental match
/// inside event bytecode held a single one.
pub(super) const MIN_STORE_COMMONS: usize = 2;

/// The longest string Game.exe's variable store holds, terminator included.
pub(super) const MAX_STRING_BYTES: usize = 32_001;

/// The variable store's blocks, located in [`NativeSave::state`] (§6).
pub(super) struct VariableLayout {
    /// Per bank: the offset of its first number and how many it holds.
    pub(super) banks: Vec<(usize, usize)>,
    /// Per global string: the offset of its length and its byte length.
    pub(super) strings: Vec<(usize, usize)>,
    pub(super) commons: CommonSelves,
    /// The self variables of the events of every map the table holds.
    pub(super) map_selves: HashMap<(u32, u32), [i32; SELF_VARIABLE_COUNT]>,
}

impl VariableLayout {
    /// Whether the store holds banks and common events, as a store written
    /// by Game.exe does; a run of zero bytes also reads as an empty one.
    pub(super) fn is_populated(&self) -> bool {
        !self.banks.is_empty() && self.commons.iter().count() >= MIN_STORE_COMMONS
    }

    /// Whether each of the first [`V2_BANK_COUNT`] banks holds at least one
    /// number: no store seen (the Sample Game's, the v2 game's, the torture
    /// sweeps') has an empty one among its first ten, while bytes of the
    /// records before the store that read as one do.
    pub(super) fn fixed_banks_hold_numbers(&self) -> bool {
        self.banks
            .iter()
            .take(to_usize(V2_BANK_COUNT))
            .all(|&(_, len)| len > 0)
    }
}

impl NativeSave {
    /// The variables Record 3 holds (§6): the global numbers (bank `b`,
    /// index `i` is `V[100_000 * b + i]`), the global strings, and the common
    /// events' self variables (`C[0..5]` numbers, `C[5..10]` strings), and
    /// the self variables of the events of other maps: the table at the head
    /// of the store has one entry per map id, one record per event id, and a
    /// record is the values of that event's self variables 0, 1, 2, .... The map the save
    /// was made on keeps its own in its character records, not here.
    pub fn parse_variables(&self) -> Result<(VariableStore, CommonSelves), SaveError> {
        let layout = self.variable_layout()?;
        let mut variables = VariableStore::new();
        variables
            .self_vars
            .extend(layout.map_selves.iter().map(|(&key, &vars)| (key, vars)));
        for (b, &(start, len)) in (0u32..).zip(&layout.banks) {
            // `walk_variables` keeps every bank within `BANK_SIZE`.
            for i in 0..u32::try_from(len).unwrap_or(BANK_SIZE) {
                if let Some(number) = global_number(b, i)
                    && let Some(value) =
                        word_offset(start, to_usize(i)).and_then(|at| self.int_at(at))
                {
                    variables.globals.insert(number, value);
                }
            }
        }
        for (s, &(at, len)) in (0u32..).zip(&layout.strings) {
            variables
                .strings
                .insert(s, self.string_at(at.saturating_add(4), len));
        }
        // The message and choice window variables live in the state stream's
        // system block, not in the variable record. A build whose stream is
        // not decoded keeps the variable record only.
        if let Ok(stream) = self.native_stream() {
            variables.system.extend(stream.system.system_variables());
            variables.sync_hero_shadow_from_system();
        }
        Ok((variables, layout.commons.clone()))
    }

    /// Number variable `var` (`V[n]`, raw `2000000 + n`) or CDB cell
    /// (`1100000000 + type * 1000000 + row * 100 + field`), if the save holds
    /// it, the play time (system variable 29, in seconds), or a system variable
    /// the state stream's system block holds (the window, key repeat and fog
    /// variables). User and system database cells and the other system
    /// variables are not saved.
    pub fn get_int(&self, var: i32) -> Option<i32> {
        match VarRef::decode(var) {
            VarRef::Cdb(cell) => return self.memo_tail().ok()?.cdb_int(cell),
            VarRef::System(SYSTEM_PLAY_TIME) => {
                return *self.memo.play_seconds.get_or_init(|| {
                    self.native_state()
                        .ok()?
                        .play_seconds
                        .map(|seconds| seconds.max(0))
                });
            }
            VarRef::System(n) => {
                return self
                    .native_stream()
                    .ok()?
                    .system
                    .system_variables()
                    .into_iter()
                    .find_map(|(k, value)| (k == n).then_some(value));
            }
            _ => {}
        }
        let at = self.int_offset(var)?;
        self.int_at(at)
    }

    /// String variable `var` (`S[n]`, raw `3000000 + n`) or CDB string cell,
    /// if the save holds it.
    pub fn get_string(&self, var: i32) -> Option<String> {
        let n = match VarRef::decode(var) {
            VarRef::String(n) => n,
            VarRef::Cdb(cell) => return self.memo_tail().ok()?.cdb_string(cell),
            _ => return None,
        };
        let layout = self.variable_layout().ok()?;
        let &(at, len) = layout.strings.get(to_usize(n))?;
        Some(self.string_at(at.saturating_add(4), len))
    }

    /// Overwrites the four bytes of number variable `var`, a CDB number cell, or the system variable the state stream's
    /// system block holds (`S[n]` of the audio, window and key repeat words and the like); false, changing
    /// nothing, when the save does not hold it.
    pub fn set_int(&mut self, var: i32, value: i32) -> bool {
        match VarRef::decode(var) {
            VarRef::System(n) => return self.set_system_int(n, value),
            VarRef::Cdb(cell) => {
                return self.set_cdb_cell(cell, |index, row| match index {
                    DbValueIndex::Int(slot) => row.ints.get_mut(slot).map(|held| *held = value),
                    _ => None,
                });
            }
            _ => {}
        }
        let Some(at) = self.int_offset(var) else {
            return false;
        };
        self.memo = ReadMemo::default();
        let Some(slot) = self
            .state
            .get_mut(at..)
            .and_then(<[u8]>::first_chunk_mut::<4>)
        else {
            return false;
        };
        *slot = value.to_le_bytes();
        true
    }

    /// Writes system variable `n` into the state stream's system block and puts the stream
    /// back; false, changing nothing, when the block does not hold `n`.
    pub(super) fn set_system_int(&mut self, n: u32, value: i32) -> bool {
        let Ok(mut stream) = self.native_stream() else {
            return false;
        };
        if !stream.system.set_system_variable(n, value) {
            return false;
        }
        self.memo = ReadMemo::default();
        self.state = stream.write();
        true
    }

    /// Changes the row of CDB cell `cell` with `write`, which gets the slot the cell's field
    /// has, and puts the stream back; false, changing nothing, when the save does not hold the
    /// cell or `write` answers `None`.
    fn set_cdb_cell(
        &mut self,
        cell: DbRef,
        write: impl FnOnce(DbValueIndex, &mut CdbRow) -> Option<()>,
    ) -> bool {
        let Ok(mut stream) = self.native_stream() else {
            return false;
        };
        let written = stream
            .cdb
            .get_mut(to_usize(cell.type_index))
            .and_then(|ty| {
                let info = *ty.index_infos.get(to_usize(cell.field_index))?;
                let row = ty.rows.get_mut(to_usize(cell.data_index))?;
                write(DbValueIndex::from_index_info(info), row)
            });
        if written.is_none() {
            return false;
        }
        self.memo = ReadMemo::default();
        self.state = stream.write();
        true
    }

    /// Replaces string variable or CDB string cell `var`; false, changing nothing, when the
    /// save does not hold it or `value` is not a string of the save's encoding of at most
    /// 32000 bytes. The records are not length-framed (§5.2), so a string of
    /// another length moves the records after it.
    pub fn set_string(&mut self, var: i32, value: &str) -> bool {
        let n = match VarRef::decode(var) {
            VarRef::String(n) => n,
            VarRef::Cdb(cell) => return self.set_cdb_string(cell, value),
            _ => return false,
        };
        let Ok(layout) = self.variable_layout() else {
            return false;
        };
        let Some(&(at, len)) = layout.strings.get(to_usize(n)) else {
            return false;
        };
        let Some(RawText(bytes)) = self.stored_text(value) else {
            return false;
        };
        let Ok(byte_len) = u32::try_from(bytes.len()) else {
            return false;
        };
        // The old record: its length word and its `len` bytes.
        let Some(end) = at
            .checked_add(4)
            .and_then(|text_at| text_at.checked_add(len))
            .filter(|&end| end <= self.state.len())
        else {
            return false;
        };
        let mut record = byte_len.to_le_bytes().to_vec();
        record.extend_from_slice(&bytes);
        self.state.splice(at..end, record);
        self.memo = ReadMemo::default();
        true
    }

    fn set_cdb_string(&mut self, cell: DbRef, value: &str) -> bool {
        let Some(text) = self.stored_text(value) else {
            return false;
        };
        self.set_cdb_cell(cell, |index, row| match index {
            DbValueIndex::String(slot) => row.strings.get_mut(slot).map(|held| *held = text),
            _ => None,
        })
    }

    /// `value` as the save stores it; `None` when it is not a string of the save's encoding of
    /// at most 32000 bytes.
    fn stored_text(&self, value: &str) -> Option<RawText> {
        let text = RawText::from_text(value, self.encoding);
        let bytes = text.0.strip_suffix(&[0])?;
        (self.decode_text(bytes) == value && bytes.len() < MAX_STRING_BYTES).then_some(text)
    }

    /// The offset in [`Self::state`] of the number variable `var`.
    pub(super) fn int_offset(&self, var: i32) -> Option<usize> {
        let VarRef::Normal(n) = VarRef::decode(var) else {
            return None;
        };
        let layout = self.variable_layout().ok()?;
        let &(start, len) = layout.banks.get(to_usize(n / BANK_SIZE))?;
        let i = to_usize(n % BANK_SIZE);
        if i >= len {
            return None;
        }
        word_offset(start, i)
    }

    pub(super) fn int_at(&self, at: usize) -> Option<i32> {
        Some(i32::from_le_bytes(*self.state.get(at..)?.first_chunk()?))
    }

    /// The string of `len` bytes at `at`, up to its terminator.
    pub(super) fn string_at(&self, at: usize, len: usize) -> String {
        let bytes = at
            .checked_add(len)
            .and_then(|end| self.state.get(at..end))
            .unwrap_or_default();
        self.decode_text(bytes.split(|&b| b == 0).next().unwrap_or_default())
    }

    /// `bytes` (without a terminator) as text in the save's encoding.
    pub(super) fn decode_text(&self, bytes: &[u8]) -> String {
        decode_text(bytes, self.encoding)
    }

    /// The random generator's state the save holds; `None` when the variable store
    /// cannot be located.
    pub(super) fn random_state(&self) -> Option<u32> {
        let at = self.variable_record().ok()?.checked_sub(RANDOM_STATE_LEN)?;
        self.int_at(at).map(i32::cast_unsigned)
    }

    /// The offset of the variable store's first sub-block, after the generator's state
    /// (§6.1), found on first use.
    pub(super) fn variable_record(&self) -> Result<usize, SaveError> {
        *self
            .variable_offset
            .get_or_init(|| self.locate_variable_record())
    }

    /// Finds the variable store's first sub-block in [`Self::state`].
    /// `System.sav` (Record 1 holds map -1) has it at a fixed offset, else it
    /// is searched for like any other save's. A
    /// gameplay save of a decoded layout has it right after the system block
    /// and the generator's state, where the state stream's walk arrives. Any other
    /// save, whose Records 1 and 2 vary in length, is searched for the first
    /// offset where a whole store reads. A store cut short is
    /// [`SaveError::Truncated`].
    pub(super) fn locate_variable_record(&self) -> Result<usize, SaveError> {
        let populated = |start: &usize| {
            self.walk_variables(*start)
                .is_some_and(|layout| layout.is_populated())
        };
        if self.int_at(0) == Some(-1) {
            let fixed = VARIABLE_RECORD_OFFSET + RANDOM_STATE_LEN;
            if populated(&fixed) {
                return Ok(fixed);
            }
            // Another layout (v3 has the store at 4111): search for it.
        }
        if let Some(framed) = self.framed_variable_record() {
            return Ok(framed);
        }
        let mut heads = (0..self.state.len()).filter(|&start| self.has_variable_head(start));
        let first_head = heads.next();
        // Records 1 and 2 hold runs of counts that read as a store too (an
        // empty bank among its ten), so a store whose ten banks all hold a
        // number is taken over an earlier one that does not; with none, the
        // first that reads is kept.
        let mut first_populated = None;
        for start in first_head.into_iter().chain(heads) {
            let Some(layout) = self
                .walk_variables(start)
                .filter(VariableLayout::is_populated)
            else {
                continue;
            };
            if layout.fixed_banks_hold_numbers() {
                return Ok(start);
            }
            first_populated.get_or_insert(start);
        }
        first_populated.ok_or(if first_head.is_some() {
            SaveError::Truncated
        } else {
            SaveError::NoVariableRecord
        })
    }

    /// Where the state stream's walk puts the variable store's first
    /// sub-block (the system block, then the generator state of §6.1),
    /// if the layout is decoded, the walk reaches it, a store reads there and the walk
    /// goes on through the store and the party (the hero, then the followers in
    /// order). A walk that went astray in a layout the build does not quite follow
    /// can land on a run of zero bytes, which reads as an empty store: that is no
    /// frame, and [`Self::locate_variable_record`] searches instead (a `0x91` save,
    /// whose map record differs, was read as holding no variables).
    pub(super) fn framed_variable_record(&self) -> Option<usize> {
        let (_, mut reader) = self.state_reader().ok()?;
        let remaining = reader.remaining_at_variable_block().ok()?;
        let start = self
            .state
            .len()
            .checked_sub(remaining)?
            .checked_add(RANDOM_STATE_LEN)?;
        self.walk_variables(start)?;
        let (_, mut whole) = self.state_reader().ok()?;
        whole.head().ok().map(|_| start)
    }

    /// Whether Sub-block 1 reads from `start` and Sub-block 2 opens with
    /// [`V2_BANK_COUNT`] or [`BANK_COUNT`] banks, the first of at most [`BANK_SIZE`] numbers:
    /// where a store may start, cut short or not.
    pub(super) fn has_variable_head(&self, start: usize) -> bool {
        let mut input = Reader(self.state.get(start..).unwrap_or_default());
        let head = (|| {
            Self::walk_map_selves(&mut input, |_, _, _| ())?;
            matches!(input.u32()?, V2_BANK_COUNT | BANK_COUNT).then_some(())?;
            (input.u32()? <= BANK_SIZE).then_some(())
        })();
        head.is_some()
    }

    /// The variable store's blocks, walked once per save (and again after a write).
    pub(super) fn variable_layout(&self) -> Result<&VariableLayout, SaveError> {
        self.memo
            .layout
            .get_or_init(|| {
                let start = self.variable_record()?;
                self.walk_variables(start).ok_or(SaveError::Truncated)
            })
            .as_ref()
            .map_err(|&error| error)
    }

    /// [`Self::native_tail`], decoded once per save: reading the changeable database
    /// cell by cell would otherwise decode the whole stream for each cell.
    pub(super) fn memo_tail(&self) -> Result<&NativeTail, StateError> {
        self.memo
            .tail
            .get_or_init(|| self.native_tail())
            .as_ref()
            .map_err(|&error| error)
    }

    /// Walks the five sub-blocks of §6 from `start`.
    pub(super) fn walk_variables(&self, start: usize) -> Option<VariableLayout> {
        let mut input = Reader(self.state.get(start..)?);
        // `input` is what is left of the state, so this is where it starts.
        let offset = |input: &Reader| self.state.len().saturating_sub(input.0.len());
        // 1: map event self variables, by map id and event id.
        let mut map_selves = HashMap::new();
        Self::walk_map_selves(&mut input, |map, event, values| {
            let mut selves = [0; SELF_VARIABLE_COUNT];
            for (slot, &value) in selves.iter_mut().zip(values) {
                *slot = value;
            }
            map_selves.insert((map, event), selves);
        })?;
        // 2: global numbers, by bank; no more banks than ids address, none
        // longer than its id stride.
        let bank_count = input.u32()?;
        if bank_count > BANK_COUNT {
            return None;
        }
        let mut banks = Vec::new();
        for _ in 0..bank_count {
            let len = input.u32()?;
            if len > BANK_SIZE {
                return None;
            }
            let len = usize::try_from(len).ok()?;
            let at = offset(&input);
            input.take(len.checked_mul(4)?)?;
            banks.push((at, len));
        }
        // 3: global strings.
        let mut strings = Vec::new();
        for _ in 0..input.u32()? {
            let at = offset(&input);
            let len = usize::try_from(input.u32()?).ok()?;
            input.take(len)?;
            strings.push((at, len));
        }
        // 4: common event self numbers, 5: their strings.
        let mut commons = CommonSelves::default();
        for id in 0..input.u32()? {
            let cself = commons.get_mut(id);
            for slot in 0..usize::from(input.u8()?) {
                cself.set_int(slot, input.i32()?);
            }
        }
        for id in 0..input.u32()? {
            let cself = commons.get_mut(id);
            for slot in 0..usize::from(input.u8()?) {
                let len = usize::try_from(input.u32()?).ok()?;
                let bytes = input.take(len)?;
                let text = bytes.split(|&b| b == 0).next().unwrap_or_default();
                cself.set_string(
                    COMMON_SELF_STRINGS.start.saturating_add(slot),
                    &self.decode_text(text),
                );
            }
        }
        Some(VariableLayout {
            banks,
            strings,
            commons,
            map_selves,
        })
    }

    /// Walks Sub-block 1, the self variables of map events: `u32` maps,
    /// each `u32` events, each `u8` count and that many `i32`. `keep` gets
    /// the map id (the index of the entry), the event id (the index of the
    /// record) and the values of every event that holds any. The counts are
    /// held to what a game can have, so a walk that did not start at a
    /// store ends at once ([`MAX_HEAD_MAPS`], [`MAX_HEAD_EVENTS`],
    /// [`MAX_HEAD_SELF_VARIABLES`]).
    pub(super) fn walk_map_selves(
        input: &mut Reader<'_>,
        mut keep: impl FnMut(u32, u32, &[i32]),
    ) -> Option<()> {
        let map_count = input.u32()?;
        if map_count > MAX_HEAD_MAPS {
            return None;
        }
        for map in 0..map_count {
            let event_count = input.u32()?;
            if event_count > MAX_HEAD_EVENTS {
                return None;
            }
            for event in 0..event_count {
                let count = usize::from(input.u8()?);
                if count > MAX_HEAD_SELF_VARIABLES {
                    return None;
                }
                let mut values = [0; MAX_HEAD_SELF_VARIABLES];
                let held = values.get_mut(..count)?;
                for value in held.iter_mut() {
                    *value = input.i32()?;
                }
                if count > 0 {
                    keep(map, event, held);
                }
            }
        }
        Some(())
    }
}
