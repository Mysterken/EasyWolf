# Troubleshooting: Archive & Package Mounting

Diagnose and resolve file mounting errors, missing assets, and `.wolf` package issues.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#game-exe-or-data--folder-not-found">Game.exe or Data/ Folder Not Found</a></li>
    <li><a href="#custom-passphrased-or-pro-protected-packages">Custom-Passphrased or Pro-Protected Packages</a></li>
    <li><a href="#case-sensitivity-issues-on-linux">Case-Sensitivity Issues on Linux</a></li>
    <li><a href="#corrupt-or-truncated-save-files">Corrupt or Truncated Save Files</a></li>
  </ul>
</details>

## Game.exe or Data/ Folder Not Found

### Symptoms
The engine starts with an error: `Error: Unable to locate game root or Game.dat`.

### Cause
The provided path does not contain a standard WOLF RPG Editor root structure.

### Solution
Ensure the target directory contains either:
- `Data/` containing `BasicData/Game.dat`
- Or `Data.wolf` (the packaged game container)
- If running from a `.zip` file, ensure the files are not nested inside an extra top-level folder.

## Custom-Passphrased or Pro-Protected Packages

### Symptoms
The engine refuses to start with a Pro-protection message, or prompts for a game passphrase.

### Cause
- **WOLF RPG Editor Pro protection:** EasyWolf intentionally refuses Pro-protected games and `.wolfx` files.
- **Creator-set passphrase:** A standard package built with a custom creator passphrase requires that passphrase to run.

### Solution
If the game's creator supplied a passphrase, pass it via CLI or environment variable (it stays strictly in memory on your device):
```bash
# Pass creator-provided passphrase as hex flag
wolf-desktop --game-passphrase 0x1234ABCD path/to/game

# Or via environment variable
export EASYWOLF_GAME_PASSPHRASE=0x1234ABCD
wolf-desktop path/to/game
```

---

## Case-Sensitivity Issues on Linux

### Symptoms
The game runs on Windows, but fails on Linux or Web with missing texture or sound errors (`Data/Picture/Hero.png: No such file or directory`).

### Cause
Windows NTFS is case-insensitive, but Linux filesystems (ext4) and web servers are strictly case-sensitive. The game script requested `Picture/hero.png` while the file on disk was named `Picture/Hero.PNG`.

### Solution
EasyWolf's VFS includes an **automatic case-insensitive fallback cache**. On Linux, Android, and Web:
- If an exact path lookup fails, the engine queries its internal lowercase directory index to locate the matching file regardless of case.
- If assets are inside loose folders and the case-cache misses, re-pack the game into a `.zip` archive using `tools/zip_game.py`, which normalizes paths into standard casing:
  ```bash
  python3 tools/zip_game.py path/to/game_folder game.zip
  ```

---

## Corrupt or Truncated Save Files

### Symptoms
Loading a save slot fails with `Premature EOF` or crashes back to the title screen.

### Cause
The game process was abruptly terminated (e.g., power loss, system crash, forced kill) while serializing a `.sav` file.

### Solution
1. **Atomic File Safety:**
   EasyWolf writes saves to temporary staging files (`.sav.tmp`) and renames them atomically only after full serialization and flush. An incomplete write never overwrites your existing save file.
2. **Automated Rollback Protection (`SaveStore`):**
   EasyWolf maintains automated `.bak` backups inside the `Save/` directory. If a `.sav` file fails verification:
   - Check for `Save/Save01.sav.bak` and rename it back to `Save01.sav`.
   - On Android and Desktop, the launcher tracks save states using integrity markers (`easywolf-saves.txt`), enabling one-click undo from the in-game save manager.
