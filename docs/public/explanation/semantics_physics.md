# Tile Movement & Collision Physics

Detailed mechanics of grid-aligned movement, half-tile stepping, passability flags, diagonal wall sliding, and actor collision.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#tile-grid-and-movement-cadence">Tile Grid and Movement Cadence</a></li>
    <li><a href="#half-tile-walking-mechanics">Half-Tile Walking Mechanics</a></li>
    <li><a href="#diagonal-wall-sliding--vertical-first-priority">Diagonal Wall Sliding (Vertical-First Priority)</a></li>
    <li><a href="#chained-step-cancellation">Chained-Step Cancellation</a></li>
    <li><a href="#collision-matrix-and-layer-passability">Collision Matrix and Layer Passability</a></li>
    <li><a href="#actor-hitboxes-and-touch-triggers">Actor Hitboxes and Touch Triggers</a></li>
  </ul>
</details>

## Tile Grid and Movement Cadence

- **Standard Grid:** Map tiles are 16x16 pixels (`DEFAULT_TILE_SIZE = 16`).
- **Walking Cadence:** Standard walking at speed 3 takes 8 simulation ticks per full tile step (`DEFAULT_WALK_TICKS = 8`), which equates to **4 ticks per half-step**. At 60 Hz, this yields a velocity of 7.5 tiles per second.
- **Speed Table:** In the absence of a custom speed table in `Game.dat`, advance rates per tick are defined in quarter-pixels (`DEFAULT_SPEED_TABLE = [1, 2, 4, 8, 16, 32, 64]`):
  - Speed 0 ("Slowest"): $0.25\text{ px/tick}$ (64 ticks/tile).
  - Speed 3 ("Standard"): $2.0\text{ px/tick}$ (8 ticks/tile).
  - Speed 6 ("Fastest"): $16.0\text{ px/tick}$ (1 tick/tile).

## Half-Tile Walking Mechanics

WOLF RPG Editor titles support configurable step granularity:
- In default whole-tile mode (`step_units: None`), a full step traverses 2 coordinate units (16 pixels) over 8 simulation ticks. Input is step-locked until the step completes.
- In half-tile mode (`step_units: Some(1)`), characters execute atomic 1-unit (8-pixel) steps over 4 simulation ticks. Direction changes register between half-steps, allowing responsive turning without snapping or clipping into adjacent geometry.

## Diagonal Wall Sliding (Vertical-First Priority)

When an actor attempts diagonal movement into a blocked tile or solid event hitbox, `Game.exe` and EasyWolf do not halt movement completely:

```mermaid
flowchart TD
    Diag["Diagonal Input Step (e.g. Up-Left)"] --> TestDiag{"Is Diagonal Tile Open?<br/>(Direct & Both Detours)"}
    TestDiag -- "Yes" --> MoveDiag["Execute Diagonal Step<br/>Advance along Diagonal Axis"]
    TestDiag -- "No (Blocked)" --> TestVert{"Is Vertical Direction Open?<br/>(Vertical-First Priority)"}
    TestVert -- "Yes" --> SlideVert["Slide Vertically (Up)<br/>Retain Diagonal Facing Angle"]
    TestVert -- "No" --> TestHoriz{"Is Horizontal Direction Open?<br/>(Horizontal Fallback)"}
    TestHoriz -- "Yes" --> SlideHoriz["Slide Horizontally (Left)<br/>Retain Diagonal Facing Angle"]
    TestHoriz -- "No" --> TurnInPlace["Blocked on Both Axes<br/>Turn in Place Facing Diagonal"]
```

1. **Diagonal Test:** The engine first tests whether the diagonal destination tile is passable (both L-shaped cardinal detours must be open).
2. **Vertical Decomposition:** If the diagonal is blocked, the engine decomposes the movement vector and attempts a **vertical slide first** along the open vertical axis.
3. **Horizontal Fallback:** If the vertical path is also blocked, the engine attempts the horizontal cardinal step.
4. **Facing Resolution:** With 8-direction character sheets (`Game.dat` settings byte 1 = `8`), the actor retains their diagonal facing direction while sliding; with 4-direction sheets, diagonal steps resolve to a cardinal facing (`horizontal` if currently facing `horizontal.opposite()`, else `vertical`).
5. **Diagonal Bump Reporting:** When sliding along an open wall axis, `Player::walk` reports the blocked diagonal target in `bumped`, triggering any Player Touch events positioned on the blocked obstacle even as the actor slides.

**Which NPC steps slide:** with the eight-direction movement setting (`Game.dat` settings byte 2 = `8`), a map event also slides on a step toward the hero (the "toward the hero" page move type and route command 17) and on the auto-approach route commands. These steps take the vertical axis first unless the last step was vertical, then the horizontal axis, then the vertical one. Unlike item 4 above, an NPC slide turns the character to the axis it takes, unless its direction is fixed. A map event does **not** slide on an explicit diagonal route command (`4..=7`): a blocked step leaves it in place. The hero slides on those commands too.

*(Verified in `Player::try_step` and unit tests in `wolf-core::player::tests`; route commands also apply avoidance heuristics)*.

## Chained-Step Cancellation

When a player holds a movement direction across multiple tiles, the engine chains subsequent steps to eliminate input latency. However, if directional input is released before an upcoming chained step begins (`is_unstarted_chained_step`):
- The pending step is canceled.
- The hero remains at rest on the arrived tile rather than overshooting into the next grid cell.
- Any following party members stay in their aligned trail positions.
- Followers trail the hero along its step history: each stands `max(1, SysVar[37] as i16)` steps behind the one ahead (default `2` steps at boot, regardless of whole-tile or half-tile movement).

## Collision Matrix and Layer Passability

Passability is evaluated by combining three sources:
1. **Tileset Passability Bitmasks:** Evaluated from top layer to bottom (`0..map.layer_count` in reverse order):
   - **Directional Blocks:** 4-bit mask (`ALL_BLOCKED = 0x0F`) for cardinal movement barriers.
   - **Star Overhead Tiles (`STAR_ABOVE = 0x10`):** Renders above characters; collision still checks the tile's own blocking flags unless `MATCH_LAYER_BELOW` is also set.
   - **Match Below (`MATCH_LAYER_BELOW = 0x200`):** Checks the tile's own blocking flags first, and if unblocked, delegates passability resolution to the underlying tile layer.
   - **Counter Flag (`COUNTER = 0x80`):** Marks low counter obstacles that allow Action Key event triggers to interact across them.
   - **Quarter-Tile Precision (`QUARTER_TILE = 0x20`):** Subdivides the tile into 8x8 sub-quadrant collision boundaries; each of the four low bits blocks one quarter. Half-tile movement tests the quarter under the character. Whole-tile movement (the one-tile step unit) reads the tile as a unit: with the attribute set, any blocked quarter closes the tile on all four edges, entering and leaving, and with no quarter blocked it is open.
2. **Terrain Tags:** Numeric bytes (`0..=255`) assigned per tile slot for game script queries (e.g. footstep sounds, damage zones, or encounter tables), separate from physical collision.
3. **Event Hitboxes:** Solid map events block player and NPC movement unless marked as `Through` (passable).

### Live Passability (Command 240)

The bitmasks above are the **live** flags of the map, which events can rewrite while it is shown. Like `Game.exe`, the engine keeps a second, unmodified **baseline** copy of the tileset's flags, taken whenever a map loads or command 241 (Change Tileset) installs a tileset.

- **Change (`ChangeTilePassability`, command 240):** `int_args[0]` names the tile slot (an editor chip number such as autotile `0..=7`, `-11..=-18` for autotiles 8..15, `-19..=-34` for autotiles 16..31 on 31-autotile tilesets, or base tile `n` as chip `n + 8`; a value from 1,000,000 up reads a variable holding the slot number) and `int_args[1]` becomes that slot's flags. The flags are read **raw**, never as a variable reference, so `16` (`0x10`) turns a blocked canopy into a passable `STAR_ABOVE` tile drawn above characters.
- **Reset:** `int_args[0] == -1,000,000` copies the baseline back over every slot. A map transfer or command 241 replaces both copies, so changes never outlive the tileset they were made on.
- **Timing:** The command is synchronous. Movement routes started by the commands that follow it in the same event, and the rest of the same tick, collide with the new flags at once; the host copies them into the tileset it draws with before the frame renders, so the `STAR_ABOVE` and `TRIANGLE_ABOVE` passes follow the change.

## Actor Hitboxes and Touch Triggers

- **Player Touch (`TRIGGER_PLAYER_TOUCH = 3`):** Triggers when the player arrives on an event tile (doors, floor traps), and when the player's movement bumps into a solid/non-floor event.
- **Event Touch (`TRIGGER_EVENT_TOUCH = 4`):** Triggers when an NPC moves into the hero, when the hero bumps into the event, and continuously every frame the hero rests within the event's contact area.
- **Action Button Facing (`TRIGGER_ACTION_KEY = 0`):** Checked in three priority stages: (1) events under the hero's feet, (2) the tile faced by the hero (extended by 2 units if `hero_full_hitbox` is active), and (3) events located across an intervening counter tile (`past_counter`).

---

## Next Steps & Related Documentation

- **Event Scheduling:** Learn how actor steps coordinate with interpreter execution in [Event Execution Model & Subroutines](semantics_events.md).
- **Map Formats:** Review tile layers, autotiles, and event page flags in [Map Format Specification](../reference/formats_maps.md).
- **Simulation Heart:** Inspect entity and physics updates in [wolf-core Architecture](internals_core.md).
- **Subsystem Map:** Return to the [Engine Execution Semantics](../engine_semantics.md) overview.
