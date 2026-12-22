# Save State Format (Save*.sav)

Field-level specification for WOLF RPG Editor native save state files (`Save*.sav`).

## Container Architecture & Crate Boundaries

In EasyWolf, save state deserialization is cleanly decoupled into two architectural tiers:

```mermaid
flowchart TD
    subgraph ContainerTier ["1. Save Container Tier (wolf-parsers)"]
        S[".sav File on Disk"] --> H["20-Byte Header (NATIVE_HEADER_LEN = 20)"]
        H --> C{"Generation Flag<br/>(header[6])"}
        C -->|0x00: v2.x| V2["MSVCRT LCG (3-Pass Stream)<br/>Strides 1, 2, 5 · Seeds header[0, 3, 9]"]
        C -->|0x55: v3.x| V3["Block Swap (20B spans, mode 0x03 only)<br/>+ MT19937 XOR Mask<br/>+ LZ4 Decompress (modes 0x02, 0x03)"]
        V2 --> CHK2{"Checksum Modulo 256<br/>sum(payload) == header[2]"}
        V3 --> CHK3{"16-Bit Modulo Checksum<br/>Mode 0..2 Salt == header[4, 7]"}
    end
    subgraph StateTier ["2. State Stream Serialization Tier (wolf-core)"]
        CHK2 -->|Plaintext Stream| HDR["Save Header Record (0x19 Delimiter)"]
        CHK3 -->|Plaintext Stream| HDR
        HDR --> NS["NativeStream Parser (Lossless Tree)"]
        SD["SaveData Runtime Object (VM State Machine)"]
        NS --> SD
    end
```

1. **Container Layer (`crates/wolf-parsers/src/save_cipher.rs`):** Strips the 20-byte header envelope, verifies checksums, unwinds MSVCRT LCG / MT19937 masks, and decompresses LZ4 blocks to payload bytes via `NativeSaveCipher`.
2. **State Serialization Stream (`crates/wolf-core/src/native_stream/` and `crates/wolf-core/src/save/`):** Decodes the payload into the lossless `NativeStream` tree and projects it into the engine's `SaveData`.

## Native Container Header & Stream Encoding

Every native `.sav` file begins with a **20-byte container header** (`NATIVE_HEADER_LEN = 20`):

| Offset | Field Name | Data Type | Generation Semantics |
| :--- | :--- | :--- | :--- |
| `0x00` | `seed_0` | `u8` | Primary PRNG seed byte (v2.x Key 0 / v3.x Key 0). |
| `0x01` | `seed_1_v3` | `u8` | Secondary seed byte for MT19937 keystream in v3.x (`keys[1]`). |
| `0x02` | `checksum_v2` | `u8` | **Mode `0`:** Plaintext payload byte sum modulo 256. (Unread in modes `1`–`3`). |
| `0x03` | `seed_1_v2` | `u8` | **Mode `0`:** Secondary seed byte for the second LCG pass (`keys[1]`). **Modes `1`–`3`:** Byte sum of the unmasked data from `0x14` on. |
| `0x04` | `chk_hi_v3` | `u8` | **v3.x:** High byte of 16-bit big-endian payload checksum (`header[4] << 8 \| header[7]`). |
| `0x05` | `seed_2_v3` | `u8` | Tertiary seed byte for MT19937 keystream in v3.x (`keys[2]`). |
| `0x06` | `flag` | `u8` | Format generation: `0x55` indicates a v3.x container; `0x00` indicates v2.x. |
| `0x07` | `chk_lo_v3` | `u8` | **v3.x:** Low byte of 16-bit big-endian payload checksum. |
| `0x08` | `mode` | `u8` | Container mode, set by the build: `0x00` three-pass (v2.x, and v3.05–v3.303 with flag `0x55`); `0x01` (v3.311) masked but **not compressed**; `0x02` (v3.331–v3.396) LZ4 without the block swap; `0x03` (v3.5 and later) LZ4 with it. |
| `0x09` | `seed_2_v2` / `salt` | `u8` | **v2.x:** Third LCG pass seed byte (`keys[2]`). **v3.x:** Checksum Salt (`salt: u8`). |
| `0x0B` | `swap_1` | `u8` | **v3.x:** First permutation swap absolute file offset: `(header[11] % 30) + 20`. |
| `0x0E` | `swap_2` | `u8` | **v3.x:** Second permutation swap absolute file offset: `(header[14] % 40) + 80`. |
| `0x0A, 0x0C..0x0D, 0x0F..0x13` | `padding` | `[u8; 8]` | Unused noise bytes written by `Game.exe`. |

<div class="save-inspector-container" id="save-parser-widget">
  <div style="font-weight: 700; font-size: 13.5px; margin-bottom: 8px;">Interactive Save File Inspector &amp; Header Parser</div>
  <p style="font-size: 12.5px; color: #94a3b8; margin-top: 0;">Inspect any WOLF RPG Editor save file (<code>Save*.sav</code>) or test the parser with pre-loaded sample save data. The parser inspects the 20-byte native envelope, verifies checksums, detects the engine generation, and unpacks game state metadata:</p>
  
  <div class="save-drop-zone" data-role="save-drop-zone">
    <div style="font-size: 13px; font-weight: 600; color: #e2e8f0; margin-bottom: 6px;">Drag &amp; Drop a Save File (.sav) here, or browse</div>
    <input type="file" accept=".sav" data-role="save-file-input" style="display: none;" id="save-file-picker" />
    <div style="display: flex; justify-content: center; gap: 10px; margin-top: 8px;">
      <label for="save-file-picker" class="hud-btn" style="cursor: pointer; padding: 6px 14px; font-size: 12px;">Browse File...</label>
      <button class="hud-btn" data-role="load-sample-save" style="padding: 6px 14px; font-size: 12px; background: rgba(56, 189, 248, 0.15); border-color: #38bdf8; color: #38bdf8;">Load Sample Save</button>
    </div>
  </div>

  <div data-role="save-results" style="display: none;"></div>
</div>

### Encodings by Generation

- **WOLF v2.x Containers:** The payload behind the 20-byte header is masked by **three keystream passes** using the MSVCRT LCG generator (`state = state * 214013 + 2531011`):
  - Pass 1: Stride 1 (every byte), seeded by `header[0]`.
  - Pass 2: Stride 2 (every 2nd byte), seeded by `header[3]`.
  - Pass 3: Stride 5 (every 5th byte), seeded by `header[9]`.
  - Keystream Byte Extraction: `((rand() & 0x000F_F000) >> 12) as u8`.
  - Integrity: `payload.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == header[2]`.

- **WOLF v3.x Containers:**
  - **Decode Order:**
    1. **Block Span Swap** (mode `0x03` only)**:** Swaps two 20-byte blocks (`V3_SWAP_LEN = 20`) at file offsets `first = (header[11] % 30) + 20` and `second = (header[14] % 40) + 80`.
    2. **XOR Keystream Mask:** Body bytes from file offset 20 onwards are XORed with a 128-byte table: `byte ^= table[file_offset % 128]`.
       - Seed derivation: `seed = (header[0] << 16) | (header[1] << 8) | header[5]`.
       - 32-bit XorShift scrambling: `seed = seed ^ (seed << 13); seed = seed ^ (seed >> 17); seed = seed ^ (seed << 5);`.
       - Table generation: 128 iterations of `(mt.next_u32() & 0xFF) as u8` using `MT19937(seed)`.
    3. **Payload Header** (modes `0x02`, `0x03`; in mode `0x01` the unmasked bytes are the payload itself, uncompressed)**:** Two little-endian `u32` integers: `decompressed_len` and `compressed_len`. (Expansion guarded against `decompressed_len > compressed_len * 255`).
    4. **Decompression** (modes `0x02`, `0x03`)**:** LZ4 block decompression.
    5. **16-bit Checksum Verification:** Computed over uncompressed payload using `salt = header[9]`:
       - Payload XOR-sum: `si = payload.iter().fold(0u16, |acc, &b| acc ^ u16::from(b))`.
       - Mode 0 (`salt % 3 == 0`): `7u16.wrapping_mul(salt ^ si).wrapping_add(0x11)`.
       - Mode 1 (`salt % 3 == 1`): `(((salt >> 4) | (salt << 4)) ^ si ^ 0x55).wrapping_add(salt)` (16-bit nibble rotate).
       - Mode 2 (`salt % 3 == 2`): `((!salt ^ si).wrapping_add(0x33).wrapping_mul(3)) ^ salt`.
       - Verification: Stored `(header[4] << 8) | header[7] == checksum`.

## Decoded Payload Header & Version Magics

The decoded payload stream begins with the **Save Header Record** (`SaveHeaderRecord`):

| Field Offset | Field Name | Data Type | Framing & Description |
| :--- | :--- | :--- | :--- |
| `+0x00` | `delimiter` | `u8` | Fixed opening sentinel byte: **`0x19`** (`RECORD_DELIMITER`). |
| `+0x01` | `title_len` | `u16` (LE) | Byte length of the serialized save title string. |
| `+0x03` | `title_raw` | `[u8; title_len]` | Null-terminated title string (Shift-JIS or UTF-8). |
| `after title` | `version` | `u16` (LE) | 16-bit engine generation magic number. |

### Version Magic Matrix

The 16-bit version integer governs the internal record layout (`StateLayout`) of the remaining state stream:

| Version magic | Editor builds that write it | State layout (`StateLayout`) |
| :--- | :--- | :--- |
| `0x7B`, `0x7D`, `0x7F`, `0x80` | v2.00 to v2.24z | `Version200` |
| `0x8A`, `0x8B`, `0x8C`, `0x8F`, `0x90`, `0x91`, `0x92`, `0x99` | v3.05 to v3.599 | `Version224`, without the fields later builds added (left out by the magic) |
| `0x9B` | v3.623 to v3.634 | `Version300Utf8` |
| `0x9C`, `0x9E` | v3.651 to v3.707 | `Version224` |
| `0x9F`, `0xA0` | v3.714 to v3.736 | `Version300`; picture text is stored with 32-bit lengths from `0xA0` |

Within `Version200`, the system record has one of three lengths. A `0x7F` (v2.20) save ends it with one more `i32` than a `0x7D` one: 5 in a game whose screen is narrower than 640 pixels and 10 otherwise when the engine starts it, and the value the save already holds when the engine rewrites it. A `0x80` save ends it with eight more bytes. The engine also reads `0x7F` and `0x80` saves without the extra bytes, as earlier engine builds wrote them.

The builds were seen in the editor releases and games whose executables were read; a release between two of them is taken to write the lower one's magic. The layout names are historic and do not name a version. The text encoding is the game's own (Shift-JIS or UTF-8).

### Which version magic a save gets

In v3 the magic is a constant of the executable, which `Game.dat` does not tell. The engine therefore reads the file version in the version resource of the game's `Game.exe`, else `GamePro.exe` (names in any case). The file is only read, never run. A save the engine writes takes, in this order:

1. the magic of that executable version;
2. else, when the version is unknown, the magic of the save being rewritten, if its layout is decoded;
3. else the magic deduced from the length of the settings block of `Game.dat`.

v2 games are not affected: their magic follows `Game.dat`. The record is still kept for the v2.02a and v2.10 executables (file version `1.0`), whose system variables read differently (`pre_v220_system_variables` in [Version compatibility](../guides/contrib_versions.md)).

A copy or a package of a game does not carry the game's executable, so the version travels as a one-line text file, `easywolf-exe-version.txt` (for example `3.346`), in the `Data` folder, or beside the `.wolf` archives of a game with no `Data` folder. Importing a game writes it, the desktop, Android and web packagers add it, and a ZIP file or dropped folder serves it from memory. A record that is there already is kept, and it wins over any executable beside it: the `Game.exe` of a packaged desktop release is the engine's own. A web game streamed from a URL gets the version only from a record in its ZIP, not from a `Game.exe` there.

### Save names and the changeable database

Save files are read and written ignoring the case of their ASCII letters, as on the Windows disk the games were written for: an event that asks for `save/system.sav` gets `Save/System.sav`, and writing to it keeps that spelling.

A save records each changeable database type with the fields `CDataBase.dat` gives it. A type that `CDataBase.project` declares with more fields than that is restored all the same, provided the extra fields hold no value. A save whose database does not fit is logged, and the engine keeps its own values.

## State Stream Record Structure

In the decoded payload (`NativeStream`), game state is serialized across eight sequential functional sections:

<div class="wolf-widget" id="save-stream-inspector">
  <div style="font-weight: 700; font-size: 13.5px; margin-bottom: 8px;">Interactive Save State Stream Explorer</div>
  <div class="widget-submodes">
    <button class="widget-submode-btn active" data-sec="header">0x19 Header</button>
    <button class="widget-submode-btn" data-sec="map">Map Record</button>
    <button class="widget-submode-btn" data-sec="system">System Block</button>
    <button class="widget-submode-btn" data-sec="vars">Variable Block</button>
    <button class="widget-submode-btn" data-sec="party">Hero / Party</button>
    <button class="widget-submode-btn" data-sec="pics">Pictures (1..9999)</button>
    <button class="widget-submode-btn" data-sec="masks">Screen Masks</button>
    <button class="widget-submode-btn" data-sec="cdb">Changeable DB</button>
  </div>
  <div class="hud-card" style="margin-top: 10px;">
    <div class="hud-card-title"><span data-role="save-sec-title">Header Record (0x19)</span></div>
    <div style="font-size: 12.5px; line-height: 1.6; color: #e2e8f0;" data-role="save-sec-desc">
      Opens the save stream. Contains save title length, title string (UTF-8 or Shift-JIS), and version magic number (0x7B..0xA0).
    </div>
  </div>
</div>

### Sequential Stream Sections

| Section | Identifier | Primary Contents & Framing |
| :--- | :--- | :--- |
| **§A** | **Header Maps** *(v3 only)* | Two keyed maps of vector tables (`by_key` keyed by `u32`, `by_name` keyed by string). Empty in v2. |
| **§B** | **Map Record** | **Active Scene State:** Current Map ID (`i32`), camera viewport scroll `(qx, qy)` in quarter pixels, map dimensions `(w, h, layers)`, tile grid words (or `-1` reload sentinel), tileset chip filename, autotile chips (15 in v2, 31 in v3), tag passability table, and active map event instances. |
| **§C** | **System Block** | **Timing & Audio State:** Cumulative play time in whole seconds (SysVar 29), 60 FPS sub-second frame counter, message window coordinates, font size, key repeat, fog settings (SysVars 61..65 in v2), active BGM filename, volume, pitch, and pan. |
| **§D** | **Variable Block** | **Global State & Self Variables:** Random generator state (restored on load), Sub-block 1 (inactive map event self-variables), Sub-block 2 (global integer banks: 10 banks of 100k ints in v2; up to 100 in v3), Sub-block 3 (global strings `S[0..]`), Sub-block 4 (common event self-integers `CSelf[0..4]`), Sub-block 5 (common event self-strings `CSelf[5..9]`), and keyed table `(i32, u8)` (v3 only). |
| **§E** | **Hero & Party** | **Party Manifest:** Protagonist character record (`ID -2`), followed by follower count and sequential follower character records (`IDs -3, -4, ...`). Preserves half-tile coordinates, facing direction (numpad `1..9`), sprite sheet graphic path, move route queues, opacity, and interpreter state. |
| **§F** | **Picture Stack** | **Picture Layers (1..9999):** Picture count (`i16`), followed by picture records: picture ID, text/window flags, asset path or text, target/start X/Y coordinates `[i32; 4]`, window size, pattern index, opacity, zoom `[i32; 4]`, rotation angle `[i32; 2]`, Command 290 color blend words, free transform matrix (`corners: [i32; 16]`), and 50 effect words. The start halves come with the later builds: magic `0x9A` adds the start position and the start corners, `0x9B` the start opacity, zoom and angle; a save of an older build keeps only the targets, and a load takes each start from its target. |
| **§G** | **Screen-Mask History** *(magic `0x93` and later)* | The record list: a count (`i32`), then one record per command 290 mask write: image name and three words (left, top, `0` shows / `1` hides; a fill is `-9999, -1,` and the byte `0` or `0xFF`). Older saves go from the pictures to the tail marker. |
| **§H** | **Changeable DB (CDB)** | **Dynamic Game Database:** Tail marker byte `0x6F`, CDB type count (`u32`), sequential types matching `CDataBase.dat` layout (separator bytes `FE FF FF FF`, `index_infos`, rows), closing null byte `0x00`, and stream trailer byte `0x19`. |

### Pictures in a save

Every decoded layout, `Version200` (`0x7D`) included, holds the engine's pictures (including their composite blend mode, placement anchor and "link to scroll" flag, which keeps a picture drawn in map coordinates after a load) in its own state stream, so the native writer puts them there and a load restores them from it. Older builds of the engine kept the `0x7D` pictures in a `<save>.pictures` file next to the save, tied to the save's bytes by a fingerprint; a load still reads such a file when its fingerprint matches, but the engine no longer writes one.

### The screen mask in a save

A native save of magic `0x93` or later holds the screen mask (command 290, target 3) as the history of its writes, and every layout except `0x7D` flags each picture and character that the mask clips. A load replays the history and sets those flags; a save with no history clears any active mask. A native write lists the running mask in the same order: first a fill, then each image by its top-left corner, so a centered image is placed using its size (an image that cannot be loaded draws nothing and is omitted). No save stores the map's own mask flag (types 9 / 10), so a load keeps the running flag. EasyWolf's own snapshot format does not store a mask, and loading one keeps the running mask. These rules are verified against v3.691 save behavior.

### Background sounds in a save

A save holds the background sounds (BGS) playing when it was made, and a load stops every channel playing and starts those again, over the same 20-frame fade as the music; a save that holds none stops them. The `0x7D` record keeps channel 0 only (the second sound slot after the music: file, volume, pitch), the later layouts every active channel (the two paired channel tables of the system block: channel and number, then channel, file, volume, pitch, pan). A native write leaves both tables as they were while the sounds playing read the same as the ones stored. The engine's own snapshot holds them in a trailing section of its version 3 format; a snapshot with no sound is still written as version 2, and older snapshots load with none.

A map load follows the map's "BGS Number" setting: `-2` leaves the sounds playing, any other setting stops every channel but 0, and channel 0 then stops (`-1`) or plays the list row or file the map names (without restarting one already playing). A transfer within the map changes nothing.

### Creating a save from scratch

Command 222 on a save file that does not exist yet (typically a brand-new `Save/System.sav`) first saves the running game into it, as `Game.exe` does, then changes the one number, string or changeable database cell. That first save is written like any other (command 220): a native save of the build when the layout of the [version magic the save gets](#which-version-magic-a-save-gets) is decoded, else the engine's own snapshot, which `Game.exe` cannot read and which does not keep the changeable database. A variable the save does not hold yet is not an error: a global string beyond the table grows it, as a full save does up to the last string set. For any other build the engine writes its own snapshot, which `Game.exe` cannot read. A file that exists already and carries a magic above the one the game's executable writes, in the same layout, is rewritten under the executable's magic by command 222.

**The container follows the build.** A save the engine writes, whether new or over a loaded one, takes the container the build of its version magic reads. A loaded save keeps its mode when that build reads it, and otherwise (including a file an earlier engine version wrote in the wrong mode) gets the build's own:

| Version magic | Builds | Written as | A loaded save keeps |
|---|---|---|---|
| `0x7B`–`0x80` | v2.x | flag `0`, three-pass | its container |
| `0x8A`–`0x8F` | v3.05–v3.303 | flag `0x55`, mode `0` (three-pass) | mode `0` |
| `0x90` | v3.311, v3.331 | mode `1`, which both load | mode `1` or `2` |
| `0x91`, `0x92` | v3.346–v3.396 | mode `2` | mode `1` or `2` |
| `0x99`–`0xA0` | v3.5 and later | mode `3` | mode `1`, `2` or `3` |

Modes `1`-`3` also store, at header byte `0x03`, the byte sum of everything after the header before masking, which the v3.311 runtime validates in mode `1`. Containers of mode `0xFF` are not supported. Round-trip rewritten saves (resaved slots, hero movement, and command 222 updates to `System.sav`) have been tested for compatibility with v3.303, v3.311, v3.396, v3.599, v3.691, and v3.733 games (in the last two with active pictures and followers); other intermediate versions follow the same container table.

In mode `1` the body is the payload itself, uncompressed. A save made by v3.311 opens in the engine, and v3.311 loads the mode `1` saves the engine writes.

A picture is written back as the original stored it where the engine holds the same value: a picture at rest keeps the frame count it had (v3.202 stores 0 for a picture shown at once and -1 once a move has ended), and a tint word keeps its stored value when it stands for the engine's percent. A picture that was moving when the save was made is written at rest at its target. A picture's Shift offset is read from the record and written back, so a shifted picture loads where it was drawn, and a shift still under way goes on. The engine's `.pictures` file beside a save does not keep it. A record of an erased picture, which the original keeps while delayed commands wait on it, is not restored on load.
