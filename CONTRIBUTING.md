# Contributing to EASYWolf

Thank you for helping. EASYWolf is a player for games made with WOLF RPG
Editor, and a few rules keep it that way.

## What we do not accept

These are refused in issues and pull requests alike, whatever the reason:

- **Tools that write out a game's contents.** No command, example, option,
  script or public function that lists a game package and saves what is in it.
  Reading a file by its path while the game runs is how the player works.
- **Support for the editor's Pro protection.** No reading of protected data, no
  work towards it, no discussion of how that protection works.
- **Keys that belong to one game or one creator.** Not in code, tests, issues
  or commit messages. A player supplies a key for their own game at run time.
- **Game data.** No game files, artwork, audio, saves or screenshots of games
  in the repository. Tests use synthetic files built by the test itself, or
  skip when a local game is absent.
- **Wording that describes the player as something else.** Say "plays",
  "reads games packaged by the editor".

## What helps

- Reports of games that do not play, with the game's name and version, what
  you did, and what you expected.
- Fixes and tests for the player's behaviour, matching the original player.
- Support for new platforms, kept out of the platform-neutral crates
  (`wolf-parsers`, `wolf-core`).
- Extra container formats, added through `ContainerProvider` and
  `ContainerRegistry` in `wolf-host`. The project does not host or accept
  providers for protected data.

## Working on the code

```sh
just check      # formatting, strict clippy, unit and tool tests, wasm build
```

Everything must pass with no warnings before a pull request is opened.
Commits follow Conventional Commits (`feat(host): …`). Describe what changed
and why in the body.

## Reporting a problem with a game

Use the issue templates. Never attach game files; name the game and its
version instead.
