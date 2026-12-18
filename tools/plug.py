#!/usr/bin/env python3
# Swaps a local plugin into every build of this checkout (`just plug`, `just unplug`,
# `just plugged`).
#
# The player front ends ask the crate `crates/wolf-plugin` for their container readers. A
# plugin is a crate of the same package name in `plugins/<name>/` (git-ignored). Plugging writes
# a managed block into the git-ignored `.cargo/config.toml`:
#
#   # >>> plugin <name>
#   # Managed by `just plug`; remove with `just unplug`.
#   [patch."<the stub's source URL>"]
#   wolf-plugin = { path = "plugins/<name>" }
#   # <<< plugin
#
# Cargo then builds the plugin wherever the stub was used: desktop, web and Android builds alike.
# The rest of the file is kept byte for byte. The URL is the absolute path of this checkout, as
# Cargo reports it, so a moved checkout leaves the block stale (`just plugged` says so, and
# `just plug` rewrites it). Cargo.lock gains the plugin's dependencies while plugged, so plug
# marks it skip-worktree in git and unplug clears that. The pre-commit hook refuses plug leftovers
# while a block is present.
# See docs/public/guides/contrib_plugins.md.
#
#   python3 tools/plug.py plug [NAME]    plug plugins/NAME (the only folder there by default)
#   python3 tools/plug.py unplug         remove the block
#   python3 tools/plug.py status         plugged, stale or not plugged
import argparse
import json
import os
import pathlib
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
START = "# >>> plugin "
END = "# <<< plugin"
PACKAGE = "wolf-plugin"
STUB = pathlib.Path("crates") / "wolf-plugin"


class PlugError(Exception):
    """A plug request that cannot be carried out; the message says why."""


def config_path(root):
    return pathlib.Path(root) / ".cargo" / "config.toml"


def shared_cargo_folder(root):
    """The folder `.cargo` really is when it lies outside the checkout at `root` (a link to
    another checkout's, as a worktree set-up may make it), else None."""
    folder = pathlib.Path(root) / ".cargo"
    if not folder.exists():
        return None
    real = folder.resolve()
    return None if real.is_relative_to(pathlib.Path(root).resolve()) else real


def refuse_shared(root):
    real = shared_cargo_folder(root)
    if real:
        raise PlugError(
            f".cargo is shared with {real} (a link): a plug there would reach every checkout "
            "that shares it. Give this checkout its own: "
            f"rm .cargo && mkdir .cargo && cp {real}/config.toml .cargo/"
        )


def checkouts_sharing(root):
    """The other worktrees of this repository whose `.cargo` is a link to this checkout's: a
    plug block here would reach their builds, where `plugins/<name>` does not exist, and Cargo
    would refuse every command there."""
    listed = subprocess.run(
        ["git", "-C", str(root), "worktree", "list", "--porcelain"], capture_output=True, text=True
    )
    if listed.returncode != 0:
        return []
    mine = os.path.realpath(pathlib.Path(root) / ".cargo")
    here = os.path.realpath(root)
    sharing = []
    for line in listed.stdout.splitlines():
        if not line.startswith("worktree "):
            continue
        other = pathlib.Path(line.removeprefix("worktree "))
        if os.path.realpath(other) == here:
            continue
        folder = other / ".cargo"
        if folder.is_symlink() and os.path.realpath(folder) == mine:
            sharing.append(str(other))
    return sharing


def refuse_shared_by_others(root):
    sharing = checkouts_sharing(root)
    if sharing:
        raise PlugError(
            "these worktrees read this checkout's .cargo through a link, so a plug here would "
            "break their builds (they have no plugins/ folder): " + ", ".join(sharing)
            + ". Give each its own .cargo (rm .cargo && mkdir .cargo && cp <this>/.cargo/config.toml"
            " .cargo/), or plug in a worktree that has its own."
        )


def split_block(text):
    """`text` without the managed block, and the block's (name, url), or None."""
    lines = text.splitlines(keepends=True)
    for first, line in enumerate(lines):
        if not line.startswith(START):
            continue
        for last in range(first + 1, len(lines)):
            if lines[last].rstrip("\r\n") == END:
                block = lines[first : last + 1]
                name = line[len(START) :].rstrip("\r\n")
                url = None
                for entry in block:
                    if entry.startswith('[patch."'):
                        url = entry[len('[patch."') :].rstrip("\r\n").removesuffix('"]')
                return "".join(lines[:first] + lines[last + 1 :]), (name, url)
        raise PlugError(f"{START.strip()} without {END} in .cargo/config.toml: fix it by hand")
    return text, None


def render_block(name, url):
    return (
        f"{START}{name}\n"
        "# Managed by `just plug`; remove with `just unplug`.\n"
        f'[patch."{url}"]\n'
        f'{PACKAGE} = {{ path = "plugins/{name}" }}\n'
        f"{END}\n"
    )


def read_config(root):
    path = config_path(root)
    # Bytes, not text mode: a config keeps the line endings it has (text mode would turn every
    # `\n` into `\r\n` on Windows and unplugging would not give the file back as it was).
    return path.read_bytes().decode() if path.exists() else ""


def write_config(root, text):
    path = config_path(root)
    if text:
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(text.encode())
    elif path.exists():
        path.unlink()


def url_of_package_id(package_id):
    """The source URL of a path package from its Cargo package id
    (`path+file:///…/crates/wolf-plugin#wolf-plugin@0.1.0`)."""
    return package_id.removeprefix("path+").split("#", 1)[0]


def stub_source_url(root):
    """The source URL Cargo gives the stub `crates/wolf-plugin` of the checkout at `root`.

    Read from the stub's own manifest (it is outside the workspace, so its own root) without its
    dependencies: Cargo then fetches nothing, writes no lock and ignores any plug block, so the
    config is never touched and a fresh machine answers offline."""
    manifest = pathlib.Path(root) / STUB / "Cargo.toml"
    found = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--offline", "--no-deps",
         "--manifest-path", str(manifest)],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if found.returncode != 0:
        raise PlugError(f"cargo metadata failed:\n{found.stderr.strip()}")
    for package in json.loads(found.stdout)["packages"]:
        if package["name"] == PACKAGE and pathlib.Path(package["manifest_path"]).resolve() == manifest.resolve():
            return url_of_package_id(package["id"])
    raise PlugError(f"no {STUB} package in this checkout")


def git(root, *args):
    return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True)


def lock_is_tracked(root):
    return git(root, "ls-files", "--error-unmatch", "Cargo.lock").returncode == 0


def hide_lock(root):
    """Plugged, Cargo adds the plugin's dependencies to Cargo.lock; git is told to leave the
    file alone (skip-worktree) so it never shows as modified or lands in a `commit -a`."""
    if lock_is_tracked(root):
        git(root, "update-index", "--skip-worktree", "Cargo.lock")


def show_lock(root):
    """Undoes `hide_lock`. A hint when the lock still differs from the committed one."""
    if not lock_is_tracked(root):
        return ""
    git(root, "update-index", "--no-skip-worktree", "Cargo.lock")
    if git(root, "diff", "--quiet", "--", "Cargo.lock").returncode != 0:
        return " (Cargo.lock still holds the plugin's dependencies: git checkout Cargo.lock)"
    return ""


def plugin_folders(root):
    folder = pathlib.Path(root) / "plugins"
    if not folder.is_dir():
        return []
    return sorted(
        entry.name for entry in folder.iterdir() if entry.is_dir() and not entry.name.startswith(".")
    )


def check_plugin(root, name):
    manifest = pathlib.Path(root) / "plugins" / name / "Cargo.toml"
    if not manifest.is_file():
        raise PlugError(f"no plugin at plugins/{name}/ (Cargo.toml missing)")
    try:
        package = tomllib.loads(manifest.read_text()).get("package", {}).get("name")
    except tomllib.TOMLDecodeError as error:
        raise PlugError(f"plugins/{name}/Cargo.toml does not parse: {error}") from None
    if package != PACKAGE:
        raise PlugError(
            f'plugins/{name} is the package "{package}"; a plugin must be named "{PACKAGE}"'
        )


def choose(root, name, plugged):
    if name:
        return name
    if plugged:
        return plugged
    folders = plugin_folders(root)
    if len(folders) == 1:
        return folders[0]
    if not folders:
        raise PlugError("plugins/ holds no plugin: put one in plugins/<name>/ first")
    raise PlugError(f"plugins/ holds several plugins ({', '.join(folders)}): name one")


def plug(root, name, url=None):
    """Plugs plugins/`name` (by default the plugged one, else the only folder there)."""
    refuse_shared(root)
    refuse_shared_by_others(root)
    without, block = split_block(read_config(root))
    name = choose(root, name, block[0] if block else None)
    check_plugin(root, name)
    url = url or stub_source_url(root)
    if without and not without.endswith("\n"):
        without += "\n"
    write_config(root, without + render_block(name, url))
    hide_lock(root)
    return f"plugged: {name}"


def unplug(root):
    refuse_shared(root)
    without, block = split_block(read_config(root))
    if not block:
        return "not plugged"
    write_config(root, without)
    return f"unplugged: {block[0]}{show_lock(root)}"


def status(root, url=None):
    real = shared_cargo_folder(root)
    if real:
        return f"not plugged: .cargo is shared with {real} (just plug says how to unshare it)"
    _, block = split_block(read_config(root))
    if not block:
        folders = plugin_folders(root)
        held = f" (plugins/ holds: {', '.join(folders)})" if folders else ""
        return f"not plugged{held}"
    name, plugged_url = block
    sharing = checkouts_sharing(root)
    if sharing:
        return f"plugged: {name}, but it breaks the builds of {', '.join(sharing)} (run just unplug)"
    present = (pathlib.Path(root) / "plugins" / name / "Cargo.toml").is_file()
    if present and plugged_url == (url or stub_source_url(root)):
        return f"plugged: {name}"
    return f"stale: {name} (run just plug)"


def ensure_hooks(root):
    """Turns on the checkout's git hooks (`.githooks`) when no hooks path is set, so the commit
    guard runs. A message when it changed something, else None."""
    def git(*args):
        return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True)

    if git("rev-parse", "--git-dir").returncode != 0:
        return None
    if git("config", "--get", "core.hooksPath").stdout.strip():
        return None
    git("config", "core.hooksPath", ".githooks")
    return "git hooks: turned on (.githooks)"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["plug", "unplug", "status"])
    parser.add_argument("name", nargs="?", help="the folder in plugins/ (plug only)")
    parser.add_argument("--root", type=pathlib.Path, default=ROOT, help="the checkout")
    args = parser.parse_args(argv)
    try:
        if args.action == "plug":
            print(plug(args.root, args.name))
            note = ensure_hooks(args.root)
            if note:
                print(note)
        elif args.action == "unplug":
            print(unplug(args.root))
        else:
            print(status(args.root))
    except PlugError as error:
        print(f"just plug: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
