# Legal notes

EasyWolf is a game **player**. It plays games made with WOLF RPG Editor on
Windows, macOS, Linux, Android and in the browser, so that a game you own can
be played on a device the original player does not run on.

## What EasyWolf is

- An independent, clean-room implementation of the player that comes with the
  editor, written for interoperability, portability and preservation.
- A player for your own, lawfully obtained copy of a game. It ships **no game
  data, artwork, audio or game programs**, and its tests use synthetic files
  only.
- Not affiliated with, endorsed by or sponsored by SmokingWOLF / SilverSecond.
  *WOLF RPG Editor* is their software and trademark.

## What EasyWolf does with a game's files

- **It reads games packaged by the editor** (folders, ZIP files and the
  editor's `.wolf` archives) and plays them, the way the original player does.
- **Everything is read in memory.** What the player reads out of a game package
  lives in memory while the game runs. The player never writes it to disk, to
  the browser's storage or to a cache, and it saves only the game's own save
  files.
- **There is no extraction.** EasyWolf has no tool, command, option or
  programming interface that lists a game's contents and writes them out. It
  reads a file when the running game asks for that file. A test in the
  repository fails if such a tool or command-line option is ever added.
- **It ships no keys that belong to a game's creator.** The only built-in
  settings are those of the editor's own defaults. A game whose creator chose
  a key for its archives plays only when you give that key
  (`--game-passphrase <hex>` or `EASYWOLF_GAME_PASSPHRASE` on the desktop, a passphrase file on
  Android, a prompt in the browser). The key stays on your device.

## What EasyWolf does not play

- **Games that use the editor's Pro protection.** EasyWolf recognises them and
  stops with the message *"This game uses WOLF RPG Editor Pro protection, which
  EasyWolf does not support."* It does not read protected data, and it will not
  gain that ability. A game from the Pro editor that was exported *without*
  the protection plays normally; only its individually protected `.wolfx`
  files are skipped.
- **Games whose developer asked that it not be played with EasyWolf** (see
  below).

## For rights holders

If you are the developer of a game, or hold rights in one, and you do not want
it played with EasyWolf, write to **mysterken.dev@gmail.com** with the game's
title as it appears on its title screen. The game is then refused by name in
the next release, with the message *"The developer of this
game has asked that it not be played with EasyWolf."*

Other requests are read and answered by the maintainer.

## Third-party material

- **microGM**, the SoundFont that plays the MIDI music of games that bring none (the web
  client and the Android app carry it), is by Bruno Lopez and is licensed under the WTFPL 2.0.
  Its attribution is in `crates/wolf-web/assets/README.md`.

## Licence

EasyWolf is distributed under the MIT licence and the Apache licence 2.0, at
your choice. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
