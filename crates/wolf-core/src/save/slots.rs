//! Writing and reading the save slots: the native bytes of a slot, the base it patches,
//! the fresh template and the read cache.

use super::*;

impl Saves {
    /// Writes `data` as the save of `slot` and `path`, with system
    /// variable 24 set to 1 as Game.exe's writer sets it; false for a negative slot or when the host cannot write.
    /// A Game.exe save when one can be written ([`Self::write_save`]).
    pub fn save(&self, slot: i32, path: &str, data: &SaveData) -> bool {
        self.write_save(slot, path, data) != SaveWrite::Failed
    }

    /// [`Self::save`], saying what was written. The state is written over a
    /// Game.exe save of the same build, map and map events: the one `data`
    /// was loaded from, else the newest of the save folder. Without one the
    /// snapshot is written.
    pub fn write_save(&self, slot: i32, path: &str, data: &SaveData) -> SaveWrite {
        self.write_save_reported(slot, path, data).0
    }

    /// [`Self::write_save`], with what the native writer lost or guessed
    /// (empty for a snapshot).
    pub fn write_save_reported(
        &self,
        slot: i32,
        path: &str,
        data: &SaveData,
    ) -> (SaveWrite, PatchReport) {
        let result = self.write_reported(slot, path, data);
        *self.last.borrow_mut() = Some(result.clone());
        result
    }

    /// What the last [`Self::write_save`] did, with what it lost or guessed.
    pub fn last_write(&self) -> Option<(SaveWrite, PatchReport)> {
        self.last.borrow().clone()
    }

    pub(super) fn write_reported(
        &self,
        slot: i32,
        path: &str,
        data: &SaveData,
    ) -> (SaveWrite, PatchReport) {
        let (Some(file), Some(files)) = (save_file_name(slot, path), self.files.as_ref()) else {
            return (SaveWrite::Failed, PatchReport::default());
        };
        let mut data = data.clone();
        data.variables.system.insert(SYSTEM_SAVE_READ_CHECK, 1);
        let (bytes, written, report, holds_pictures) = match self.native_bytes(path, &data) {
            Ok((bytes, report, holds_pictures)) => {
                let written = if report.rebuilt_map {
                    SaveWrite::NativeRebuilt
                } else {
                    SaveWrite::Native
                };
                (bytes, written, report, holds_pictures)
            }
            Err(skip) => (
                data.to_bytes(),
                SaveWrite::Snapshot(skip),
                PatchReport::default(),
                false,
            ),
        };
        if !files.write(&file, &bytes) {
            return (SaveWrite::Failed, report);
        }
        // A save that cannot hold the pictures gets them in a file of their own; a stale one
        // is told by its fingerprint.
        if !holds_pictures && let Some(pictures) = &data.pictures {
            files.write(
                &save_pictures::file_of(&file),
                &save_pictures::encode(pictures, &bytes),
            );
        }
        (written, report)
    }

    /// The Game.exe save holding `data`, written over a base.
    pub(super) fn native_bytes(
        &self,
        path: &str,
        data: &SaveData,
    ) -> Result<(Vec<u8>, PatchReport, bool), NativeSkip> {
        let magic = self.native_magic.ok_or(NativeSkip::UnknownBuild)?;
        if data.camera.is_none() {
            return Err(NativeSkip::NoGameState);
        }
        let patched = |base: &Rc<NativeSave>| {
            let mut stream = base.native_stream().map_err(|_| NativeSkip::NoBase)?;
            let report = stream
                .patch(data, self.encoding)
                .map_err(|refusal| match refusal {
                    PatchRefusal::Map { .. } => NativeSkip::Map,
                    PatchRefusal::EventIds => NativeSkip::Events,
                    PatchRefusal::TileSize => NativeSkip::TileSize,
                })?;
            Ok::<_, NativeSkip>((stream, report))
        };
        // A base of another build, or of a map the engine's state does not fit, is
        // not written over: the save is rebuilt from a fresh base.
        // When no fresh base can be built, the reason the original base was skipped stays.
        let rebuilt = |skip: NativeSkip| {
            let base = self.fresh_base(magic, data).map_err(|_| skip)?;
            let (stream, report) = patched(&base)?;
            Ok::<_, NativeSkip>((base, stream, report))
        };
        let (base, stream, report) = match self.base(path, magic, data) {
            Ok(base) => match patched(&base) {
                Ok((stream, report)) => (base, stream, report),
                Err(skip @ (NativeSkip::Map | NativeSkip::Events | NativeSkip::TileSize)) => {
                    rebuilt(skip)?
                }
                Err(skip) => return Err(skip),
            },
            Err(skip @ NativeSkip::Layout) => rebuilt(skip)?,
            Err(skip) => return Err(skip),
        };
        let keys = [self.random(), self.random(), self.random()];
        let container = match base.container {
            NativeContainer::V2 => NativeContainer::V2,
            NativeContainer::V3 { .. } => NativeContainer::V3 {
                salt: self.random(),
                byte11: self.random(),
                byte14: self.random(),
            },
        };
        let bytes = NativeSave::new(base.header.clone(), stream.write(), keys)
            .with_container(container)
            .to_bytes();
        // Every layout, the `0x7D` one included, holds the pictures in its stream.
        Ok((bytes, report, true))
    }

    /// The Game.exe save to write over: the one the game was loaded from, else
    /// the newest of the save folder that reads; either way one of the game's
    /// build.
    ///
    /// With neither (a game saved for the first time), a running game of a
    /// decoded layout, one that gave its tiles and tileset, gets a fresh
    /// base ([`NativeSave::fresh_base`]); the first patch rebuilds its map.
    pub(super) fn base(
        &self,
        path: &str,
        magic: u16,
        data: &SaveData,
    ) -> Result<Rc<NativeSave>, NativeSkip> {
        let base = match &data.native_base.0 {
            Some(loaded) => Rc::clone(loaded),
            None => match self.newest_in_folder(path) {
                Some(newest) => newest,
                None => return self.fresh_base(magic, data),
            },
        };
        if base.header.version_magic != magic {
            return Err(NativeSkip::Layout);
        }
        Ok(base)
    }

    /// The base of a game with no save to write over. Without the map's
    /// tiles and tileset the rebuild has nothing to build from, so the save
    /// is the engine's snapshot.
    pub(super) fn fresh_base(
        &self,
        magic: u16,
        data: &SaveData,
    ) -> Result<Rc<NativeSave>, NativeSkip> {
        if data.tiles.is_none() || data.tileset.is_none() {
            return Err(NativeSkip::NoBase);
        }
        let layout = StateLayout::from_magic(magic).ok_or(NativeSkip::NoBase)?;
        let banks = data.bank_capacities.as_ref().map(|banks| banks.as_slice());
        // The header keeps the build's own magic (0x7B, 0x80, 0x9F ...), not
        // the one its layout is written under.
        NativeSave::fresh_base(layout, &self.title, self.encoding, banks)
            .map(|base| base.with_version_magic(magic))
            .map(Rc::new)
            .map_err(|_| NativeSkip::NoBase)
    }

    /// A save with the state of a game that has never been saved, in a
    /// container of fresh keys and entropy, for a build whose layout is
    /// decoded; `None` for any other build.
    pub(super) fn fresh_native(&self) -> Option<NativeSave> {
        let magic = self.native_magic?;
        let layout = StateLayout::from_magic(magic)?;
        let banks = self.bank_capacities.as_ref().map(|banks| banks.as_slice());
        let base = NativeSave::fresh_base(layout, &self.title, self.encoding, banks)
            .ok()?
            .with_version_magic(magic);
        let keys = [self.random(), self.random(), self.random()];
        let container = match base.container {
            NativeContainer::V2 => NativeContainer::V2,
            NativeContainer::V3 { .. } => NativeContainer::V3 {
                salt: self.random(),
                byte11: self.random(),
                byte14: self.random(),
            },
        };
        Some(
            NativeSave::new(base.header.clone(), base.state().to_vec(), keys)
                .with_container(container)
                .with_encoding(self.encoding),
        )
    }

    /// The newest `SaveDataNN.sav` of `path`'s folder that is a Game.exe
    /// save: the latest modification, the highest slot among equals.
    pub(super) fn newest_in_folder(&self, path: &str) -> Option<Rc<NativeSave>> {
        let files = self.files.as_ref()?;
        let (dir, stem) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
        let stem = stem.to_lowercase();
        let mut found: Vec<_> = files
            .list(dir)
            .into_iter()
            .filter_map(|info| {
                let name = info.name.rsplit(['/', '\\']).next()?.to_lowercase();
                let slot = name.strip_prefix(&stem)?.strip_suffix(".sav")?;
                let slot: u32 = slot.parse().ok().filter(|_| slot.len() >= 2)?;
                Some((info.modified, slot, info.name))
            })
            .collect();
        found.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
        found.into_iter().find_map(|(_, _, name)| {
            let save = NativeSave::parse(&files.read(&name)?).ok()?;
            Some(Rc::new(save.with_encoding(self.encoding)))
        })
    }

    /// A random byte for a container: the injected source's, else the next of
    /// a fixed sequence (any value reads back).
    pub(super) fn random(&self) -> u8 {
        if let Some(entropy) = &self.entropy {
            return entropy();
        }
        let n = self.drawn.get();
        self.drawn.set(n.wrapping_add(1));
        // SplitMix64 of the count.
        let mut z = n
            .wrapping_add(0x9E37_79B9_7F4A_7C15)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)).to_le_bytes()[0]
    }

    /// The save file of `slot` and `path` as a Game.exe save, decoded once while its bytes stay
    /// the same: the file is read every time (another program may have written it) but only
    /// decrypted and walked when it changed. `Err(())` when there is no such file;
    /// `Ok((bytes, None))` when it is not a Game.exe save.
    #[allow(clippy::type_complexity)]
    pub(super) fn read_native(
        &self,
        slot: i32,
        path: &str,
    ) -> Result<(Vec<u8>, Option<Rc<NativeSave>>), ()> {
        let file = save_file_name(slot, path).ok_or(())?;
        let bytes = self.files.as_ref().ok_or(())?.read(&file).ok_or(())?;
        let mut reads = self.reads.borrow_mut();
        if let Some(read) = reads.get(&file)
            && read.encoding == self.encoding
            && read.bytes == bytes
        {
            return Ok((bytes, read.save.clone()));
        }
        let save = self.native(&bytes).ok().map(Rc::new);
        if reads.len() >= READ_CACHE_FILES && !reads.contains_key(&file) {
            reads.clear();
        }
        reads.insert(
            file,
            ReadSave {
                bytes: bytes.clone(),
                encoding: self.encoding,
                save: save.clone(),
            },
        );
        Ok((bytes, save))
    }

    /// The bytes of the save file of `slot` and `path`.
    pub(super) fn read(&self, slot: i32, path: &str) -> Option<Vec<u8>> {
        self.files.as_ref()?.read(&save_file_name(slot, path)?)
    }
}
