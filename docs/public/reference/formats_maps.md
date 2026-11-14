# Map Format (Map*.mps)

Field-level specification for WOLF RPG Editor tilemaps, layer grids, and event scripts (`Map*.mps`).

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#interactive-map-inspector--2d-radar">Interactive Map Inspector & 2D Radar</a></li>
    <li><a href="#map-architecture--lifecycle-overview">Map Architecture & Lifecycle Overview</a></li>
    <li><a href="#map-header-and-dimensions">Map Header and Dimensions</a></li>
    <li><a href="#layer-tile-matrices">Layer Tile Matrices</a></li>
    <li><a href="#event-structures-and-pages">Event Structures and Pages</a></li>
    <li><a href="#event-command-bytecode">Event Command Bytecode</a></li>
  </ul>
</details>

## Interactive Map Inspector & 2D Radar

<div class="wolf-widget" id="map-parser-widget">
  <div style="font-weight: 700; font-size: 13.5px; margin-bottom: 8px;">🗺️ Interactive Map (.mps) Inspector & 2D Radar</div>
  <p style="font-size: 12.5px; color: var(--fg); opacity: 0.85; margin: 0 0 10px 0;">Drop any WOLF RPG Editor map file (<code>Map*.mps</code>) or click the sample button to inspect header framing, layer dimensions, tile grids, and event placements:</p>
  
  <div class="save-drop-zone" data-role="map-drop-zone">
    <div style="font-size: 24px; margin-bottom: 6px;">🗺️</div>
    <div style="font-weight: 600; font-size: 13px;">Drag & Drop Map*.mps here (or click to browse)</div>
    <div style="font-size: 11px; opacity: 0.6; margin-top: 4px;">Supports WOLF v2.0x, v2.2x, and v3.x UTF-8 maps</div>
    <input type="file" accept=".mps" style="display: none;" data-role="map-file-input">
  </div>
  
  <div style="display: flex; gap: 8px; justify-content: flex-end; margin-bottom: 12px;">
    <button class="hud-btn" data-role="load-sample-map">Load Sample Map (SampleMapA · 40×30 Tiles)</button>
  </div>

  <div data-role="map-results" style="display: none;">
    <div class="hud-grid-2col">
      <div class="hud-card">
        <div class="hud-card-title"><span>Map Header & Dimensions</span></div>
        <div class="hud-metric-row"><span>Map Name:</span><span class="hud-val-info" data-role="map-name">-</span></div>
        <div class="hud-metric-row"><span>Format Signature:</span><span class="hud-val-highlight" data-role="map-sig">-</span></div>
        <div class="hud-metric-row"><span>Encoding & Compression:</span><span data-role="map-enc">-</span></div>
        <div class="hud-metric-row"><span>Dimensions:</span><span class="hud-val-highlight" data-role="map-dims">-</span></div>
        <div class="hud-metric-row"><span>Tileset ID:</span><span data-role="map-tileset">-</span></div>
        <div class="hud-metric-row"><span>Total Tile Count:</span><span data-role="map-tile-count">-</span></div>
        <div class="hud-metric-row"><span>Map Events:</span><span class="hud-val-info" data-role="map-events">-</span></div>
      </div>
      <div class="hud-card" style="display: flex; flex-direction: column; align-items: center; justify-content: center;">
        <div class="hud-card-title" style="width: 100%;"><span>2D Tilemap Radar & Event Locator</span></div>
        <canvas data-role="map-canvas" width="280" height="185" style="background: #080d16; border: 1px solid #1e293b; border-radius: 4px; max-width: 100%; cursor: crosshair;"></canvas>
        <div style="font-size: 11px; color: #94a3b8; margin-top: 8px; display: flex; gap: 14px;">
          <span><span style="color:#38bdf8;">■</span> Tile Grid</span>
          <span><span style="color:#ef4444;">●</span> Events</span>
          <span><span style="color:#10b981;">▲</span> Spawn</span>
        </div>
        <div data-role="map-hover-info" style="margin-top: 6px; font-size: 11.5px; color: #38bdf8; min-height: 18px; font-family: monospace; text-align: center;">Hover over an event dot on the radar</div>
      </div>
    </div>
  </div>
</div>

---

## Map Architecture & Lifecycle Overview

WOLF RPG map files encode both physical 2D spatial layouts (3 to $N$ tile layers) and reactive virtual machine event scripts. The file structure transitions across three main zones:

```mermaid
flowchart TD
    H["25-Byte Fixed Header<br/>b'WOLFM\0'"] --> E{"Compression Flag<br/>version >= 0x65?"}
    E -->|Yes| LZ["LZ4 Compressed Block<br/>(dec_size, enc_size)"]
    E -->|No| RAW["Uncompressed Payload<br/>(Direct Stream)"]
    LZ --> D["Map Dimensions & Name<br/>(tileset_id, w, h, event_count)"]
    RAW --> D
    D --> T["Tile Matrix (3+ Layers)<br/>(Column-Major on disk)"]
    T --> EV["Event Record Array<br/>(0x6F Magic 12345 ... 0x70)"]
    EV --> F["Footer Byte<br/>0x66 (MAP_FOOTER_BYTE)"]
```

## Map Header and Dimensions

Every `.mps` map file begins with an uncompressed **25-byte fixed header**:

| Field Offset | Field Name | Data Type | Framing Description |
| :--- | :--- | :--- | :--- |
| `0x00..0x0A` | `prefix` | `[u8; 10]` | Null byte prefix (`[0x00; 10]`). |
| `0x0A..0x10` | `magic` | `[u8; 6]` | Magic string signature: `b"WOLFM\0"`. |
| `0x10..0x14` | `mode` | `u32` (LE) | Character encoding mode: `0x55` for UTF-8 (v3+ maps), `0x00` for Shift-JIS. |
| `0x14..0x18` | `version` | `u32` (LE) | Map format version. Versions `>= 0x65` store their payload in an LZ4 envelope. |
| `0x18..0x19` | `marker` | `u8` | Header marker byte (`0x00`). |

### Payload Compression Envelope

Depending on the header version byte:
- **Classic Uncompressed (< `0x65`):** The map payload stream follows immediately after byte 25.
- **LZ4 Compressed Envelope (`>= 0x65`):** Followed by two little-endian 32-bit integers:
  1. `dec_size` (`u32`): Uncompressed payload size in bytes.
  2. `enc_size` (`u32`): Compressed LZ4 block size.
  An LZ4 compressed block of `enc_size` bytes follows, expanding to `dec_size` bytes.

> [!NOTE]
> The decompressed payload stream always concludes with a mandatory **`0x66` footer byte** (`MAP_FOOTER_BYTE`).

---

## Layer Tile Matrices

Inside the decompressed payload, following the map name ([`WolfString`]), `tileset_id` (`u32`), dimensions (`width: u32`, `height: u32`), and `event_count` (`u32`), the layer tile matrices are serialized:

| Feature | Specification Details |
| :--- | :--- |
| **Layer Count** | **Version 0x67+:** Encodes an unknown `u32` followed by explicit `layer_count: u32`. Earlier versions default to **3 layers** (Bottom, Middle, Top). |
| **Column-Major Storage** | Raw tile IDs on disk are stored layer-by-layer in **column-major order** ($X$ outer, $Y$ inner). The engine parser transposes this into row-major indexing: `index(layer, x, y) = (layer * height + y) * width + x`. |
| **Empty Tile Sentinel** | In modern UTF-8 maps, if the tile grid stream begins with `-1` (`0xFFFFFFFF`), the embedded tile grid is empty and tile data is referenced from external project assets. |

---

## Event Structures and Pages

Following the tile data is the map event table (`event_count` sequential records):

### Event Record Framing

Every event record is bounded by explicit start and end sentinels:

| Offset / Field | Type | Sentinel Description |
| :--- | :--- | :--- |
| `header_byte` | `u8` | **`0x6F`** (`MAP_EVENT_HEADER_BYTE`): First byte of the event record. |
| `magic` | `u32` (LE) | **`12345`** (`MAP_EVENT_MAGIC`): Event magic identifier. |
| `id` | `u32` (LE) | Map-unique event ID (`0, 1, 2, ...`). |
| `name` | [`WolfString`] | Event identifier name string. |
| `x`, `y` | `(i32, i32)` | Map tile coordinates (0-indexed). |
| `page_count` | `u32` (LE) | Number of event pages defined on this event (typically 1–10). |
| `prefix` | `u32` (LE) | **`0`** (`MAP_EVENT_PAGES_PREFIX`): Pages prefix sentinel. |
| `pages` | `[Page; count]` | Array of `page_count` event page definitions. |
| `footer_byte` | `u8` | **`0x70`** (`MAP_EVENT_FOOTER_BYTE`): Final byte closing the event record. |

### Event Page Layout

Each event page defines conditions, graphics, autonomous movement, and script instructions:

| Component | Offset / Fields | Description & Encoding |
| :--- | :--- | :--- |
| **Header** | `0x79` | `PAGE_HEADER_BYTE` sentinel opening the page. |
| **Graphic** | `tile_id: i32`<br>`sheet: WolfString`<br>`dir, frame, alpha, blend: u8` | Tile ID or sprite sheet path (`CharaChip/Hero.png`). Facing direction uses numpad notation (`2` down, `4` left, `6` right, `8` up). Blending: `0` normal, `1` add, `2` multiply. |
| **Trigger** | `trigger_type: u8` | `0` Action Button (NPCs), `1` Auto-Start, `2` Parallel Process, `3` Player Touch, `4` Event Touch. |
| **Conditions** | `ops: [u8; 4]`<br>`vars: [i32; 4]`<br>`vals: [i32; 4]` | 4 start condition checks. Low nibble active (`0x21` on, `0x20` off). High nibble: `0` (>=), `1` (<=), `2` (==), `3` (>), `4` (<), `5` (!=). |
| **Movement** | `speed, freq: u8`<br>`move_type: u8`<br>`route: MovementRoute` | Autonomous movement routine: `0` Still, `1` Custom Route, `2` Random Wander, `3` Follow Hero. |
| **Bytecode** | `command_count: u32`<br>`commands: [Command]` | Sequential event command instructions executed by the WOLF VM. |
| **Footer** | `0x7A` | `PAGE_FOOTER_BYTE` sentinel closing the page. |

---

## Event Command Bytecode

Individual commands within an event page are serialized as variable-length instruction nodes:

<div class="wolf-widget" id="bytecode-decompiler">
  <div style="font-weight: 700; font-size: 13.5px; margin-bottom: 8px;">🧩 Interactive Map Event Bytecode Decompiler</div>
  <div class="wolf-widget-controls">
    <label>
      Select Event Opcode:
      <select data-role="op-select">
        <option value="101">Opcode 101: Show Message (Dialog Box)</option>
        <option value="111">Opcode 111: Change Variable (V[0] += 105)</option>
        <option value="121">Opcode 121: Set Switch (S[1] = ON)</option>
        <option value="150">Opcode 150: Picture Display (Show Sprite)</option>
        <option value="210">Opcode 210: Move Route (Autonomous Route)</option>
      </select>
    </label>
  </div>
  <div class="hud-card" style="margin-top: 10px;">
    <div class="hud-card-title"><span data-role="op-name">Show Message (Opcode 101)</span></div>
    <div class="hud-metric-row"><span>Argument Layout:</span><span class="hud-val-info" data-role="op-params">[param_count: 2, string_count: 1]</span></div>
    <div class="hud-metric-row"><span>Binary Stream Hex:</span><span style="font-size:11px; font-family: monospace;" data-role="op-raw">65 00 00 00 02 00 00 00 01 00 00 00 ...</span></div>
    <div class="hud-metric-row"><span>Decompiled AST:</span><span class="hud-val-highlight" data-role="op-decompiled">wolf::message("Greetings, traveler! Welcome to town.");</span></div>
    <div class="hud-metric-row"><span>Parsing Rules:</span><span data-role="op-notes">Line breaks encoded via standard newlines.</span></div>
  </div>
</div>

| Instruction Field | Type | Binary Serialization Rule |
| :--- | :--- | :--- |
| `1. param_count` | `u8` | Total number of 32-bit integer arguments + 1. If `param_count == 0`, the line is empty. |
| `2. cid` | `u32` (LE) | 32-bit integer opcode command identifier (e.g. `101`, `111`, `150`). |
| `3. args` | `[i32; param_count - 1]` | Slice of 32-bit signed integer operands. |
| `4. branch_depth` | `u8` | Block indentation depth governing conditional branches and loops. |
| `5. string_count` | `u8` | Count of trailing length-prefixed strings. |
| `6. string_args` | `[WolfString; string_count]` | Array of length-prefixed string arguments. |
| `7. route_flag` | `u8` | `0` for none, `1` if followed by an embedded `MovementRoute` structure. |
| `8. extra_metadata` | `[u8; extra_len]` | Editor v0x67+ command metadata (`extra_len: u8` followed by payload bytes). |

[`WolfString`]: formats_overview.md#binary-format-architecture
