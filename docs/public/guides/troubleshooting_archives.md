# Troubleshooting: Archive & Package Mounting

Diagnose and resolve game root errors, passphrased or Pro-protected packages, Linux case-sensitivity mismatches, and truncated saves.

<div class="trouble-entry">

## Game.exe or Data/ Folder Not Found

**Symptoms:** The engine starts with an error: `Could not find game data. Please ensure 'Data' folder or 'Data.wolf' is located in the same directory as Game.exe.`

**Cause:** The provided path does not contain a standard WOLF RPG Editor root structure.

**Fix:** Ensure the target directory contains either:
- `Data/` containing `BasicData/Game.dat`
- Or `Data.wolf` (the packaged game container)
- If running from a `.zip` file, ensure the files are not nested inside an extra top-level folder.

</div>

<div class="trouble-entry">

## Custom-Passphrased or Pro-Protected Packages

**Symptoms:** The engine refuses to start with a Pro-protection message, or prompts for a game passphrase.

**Cause:**
- **WOLF RPG Editor Pro protection:** EasyWolf intentionally refuses Pro-protected games. A Pro-protected header, or any `.wolfx` file other than a wrapped font, halts playback immediately. The one exception is a keyless wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`): EasyWolf decodes it strictly in RAM for rendering typography (with fallback if invalid or disabled) and never writes it to disk, so a game whose only `.wolfx` files are fonts still plays.
- **Creator-set passphrase:** A standard package built with a custom creator passphrase requires that passphrase to run.
- **Opted-out game:** A game whose developer asked not to be played with EasyWolf stops with `The developer of this game has asked that it not be played with EasyWolf.` The built-in list matches by SHA-256 hash only.

**Fix:** If the game's creator supplied a passphrase, pass it via CLI or environment variable (it stays strictly in memory on your device):
```bash
# Pass creator-provided passphrase as hex flag
wolf-desktop --game-passphrase 0x1234ABCD path/to/game

# Or via environment variable
export EASYWOLF_GAME_PASSPHRASE=0x1234ABCD
wolf-desktop path/to/game
```

For a package with a custom framing profile, you can add an optional local `keys.toml` alongside the passphrase. It only adds to EasyWolf's built-in parameters (see [Optional Local keys.toml](packaging_assets.md#2-optional-local-keystoml-additive-extension)):
```bash
wolf-desktop --keys-file path/to/keys.toml path/to/game
# or
export EASYWOLF_KEYS_FILE=path/to/keys.toml
```
On Android place `keys.toml` beside `game-passphrase.txt`; in the browser, drop it on the drop zone or paste and import it in the "Archive keys (optional)" panel.

</div>

<div class="trouble-entry">

## Case-Sensitivity Issues on Linux

**Symptoms:** The game runs on Windows, but fails on Linux or Web with missing texture or sound errors (`Data/Picture/Hero.png: No such file or directory`).

**Cause:** Windows NTFS is case-insensitive, but Linux filesystems (ext4) and web servers are strictly case-sensitive. The game script requested `Picture/hero.png` while the file on disk was named `Picture/Hero.PNG`.

**Fix:** EasyWolf's VFS includes an **automatic case-insensitive fallback cache**. On Linux, Android, and Web:
- If an exact path lookup fails, the engine queries its internal lowercase directory index to locate the matching file regardless of case.
- If a file is still reported missing, compare the name in the message with the files in the game folder; the file may really be absent.

</div>

<div class="trouble-entry">

## Corrupt or Truncated Save Files

**Symptoms:** Loading a save slot fails or returns to the title screen.

**Cause:** The save file may be incomplete, for example after a power loss or a forced close while the game was saving.

**Fix:** Restore an earlier copy. EasyWolf keeps some for you on computers and on Android (not in the web player): open the game's sheet, select the save under **Saves** and press **Restore** on one of its **Earlier copies**. You can also keep copies of your own:

- Copy the game's `Save/` folder somewhere safe now and then.
- On Android, the **Saves** tab of a game's sheet can **Export** the saves as a backup and **Import** them again. **Undo last import** brings back the saves from before your last import.

</div>
