# Local Container Plugins (`just plug`)

The player front ends (`wolf-desktop`, `wolf-web`, `wolf-android`) do not build their container readers themselves. Each one asks the small crate `crates/wolf-plugin` for them, through `wolf_plugin::container_registry()`. As shipped, that crate returns the built-in readers of `wolf-host` (`ContainerRegistry::builtin()`). The boundary lint (`python3 tools/lint_boundaries.py`, rule `frontend-registry`) refuses a front end that builds a registry of its own, so no player is left out of a plugged build.

A **local plugin** replaces that crate in every build of one checkout. It's for a fork or a downstream build that adds its own container providers or key resolvers ([Container Extension Points](../explanation/internals_host.md)) without editing a tracked file. Desktop, web and Android builds all pick it up, because the swap happens in Cargo, not in any front end. The project itself ships no plugin and accepts none.

## What a plugin is

A plugin is a Cargo package in the git-ignored folder `plugins/<name>/` that:

- is named `wolf-plugin` (package) / `wolf_plugin` (library), version `0.1.x`;
- offers `pub fn container_registry() -> wolf_host::ContainerRegistry`;
- declares an empty `[workspace]` table, so Cargo does not pull it into this checkout's workspace;
- depends on the checkout's own crates by relative path (`wolf-host = { path = "../../crates/wolf-host" }`), so a single copy of each is built.

`plugins/<name>` may be a folder or a symbolic link to one kept elsewhere.

## Plug, check, unplug

```bash
just plug [NAME]   # every build of this checkout uses plugins/NAME
just plugged       # plugged: NAME | stale: NAME (run just plug) | not plugged
just unplug        # back to the built-in readers
```

- `just plug` with no name picks the plugin already plugged, else the only folder in `plugins/`. It refuses a folder whose package is not `wolf-plugin`.
- Plugging writes a block between `# >>> plugin NAME` and `# <<< plugin` into the git-ignored `.cargo/config.toml`. It creates the file when missing and leaves the rest of it byte for byte. The block is a Cargo `[patch]` keyed by the absolute path of `crates/wolf-plugin`.
- **`Cargo.lock`.** Plugged, Cargo adds the plugin's dependencies to it. `just plug` marks the file `skip-worktree` in git, so it never shows as modified or lands in a `git commit -a`; `just unplug` clears the mark and, if the file still differs, says to run `git checkout Cargo.lock`. Staging it by hand is still refused by the commit guard.
- **Moved the checkout?** The block still names the old path, so Cargo ignores it ("patch was not used") and builds the built-in readers. `just plugged` reports `stale`; run `just plug` again.
- A plain `cargo` command in the checkout honours the block too, since Cargo reads `.cargo/config.toml` itself.
- **A plug is per checkout.** A worktree set-up may link each worktree's `.cargo` to the main checkout's. A block in a shared folder would reach every checkout reading it, and in those without `plugins/NAME` Cargo refuses every command. So:
  - in a worktree whose `.cargo` is a link, `just plug` and `just unplug` refuse and `just plugged` reports it;
  - in a checkout whose `.cargo` other worktrees link to (`git worktree list`), `just plug` refuses and names them, and `just plugged` warns if a block is already there.

  Give the worktree its own `.cargo` first: `rm .cargo && mkdir .cargo && cp <shared>/config.toml .cargo/`.

## The commit guard

While a block is present, the pre-commit hook (`.githooks/pre-commit`) refuses a commit that:

- stages `Cargo.lock` (plugged, it lists the plugin's dependencies), `.cargo/` or `plugins/`, or
- adds a line or a file whose path contains the plugged folder's name (`-` and `_` treated alike, any case).

The commit-msg hook (`.githooks/commit-msg`) also refuses a message naming it.

Run `just unplug`, `git checkout Cargo.lock` if it still differs, commit, then `just plug` again. `just plug` turns the project hooks on (`core.hooksPath = .githooks`) when no hooks path is set, so the guard runs. A machine with its own hooks path should chain to `.githooks/pre-commit`.

## What the players do with it

Every check that recognises a game by its file names asks the plugged readers which names are game archives: opening a folder on desktop, the library scan, adding a game to the library (Android, desktop), a dropped ZIP or folder (web, desktop, Android). A `Data.<ext>` or `BasicData.<ext>` archive the plugin reads therefore names a game, and the name-only refusal of renamed archives leaves it alone; if the plugin then cannot read it, the player refuses it from its content as before.

## Continuous integration

CI never has a `plugins/` folder or a plug block, so it builds and tests the stub. Run the test gates unplugged too: some tests check what the built-in readers refuse, and a plugin that reads more makes them fail.
