#!/usr/bin/env python3
"""Machine-wide lock and free-RAM guard for heavy jobs on a native Windows desktop.

`tools/cargo-slot.sh` serialises cargo jobs with flock(1), which Git for Windows lacks. This helper
does the same job with a Windows byte-range lock on a file under %LOCALAPPDATA%, and adds a check
that enough RAM is free before the job starts. The kernel drops the lock when the holder exits, even
after a crash or kill, so a dead holder never blocks anyone; the sidecar `.info` file then only
names a process that is gone.

    python3 tools/machine_lock.py run [--name cargo] [--min-free-gib 3] -- COMMAND [ARGS...]
    python3 tools/machine_lock.py status [--name cargo]

Python launchers use the context manager:

    from machine_lock import machine_lock
    with machine_lock("game", "golden_capture"):
        ...  # one Game.exe at a time

Locks are named. `cargo` serialises builds and tests; `game` serialises every run of a game
executable. Both have the same machinery.

Environment:
    EASYWOLF_MACHINE_LOCK=0|1   0 turns the helper off; 1 turns it on outside Windows (tests).
                                The default is on for Windows only, so Linux, macOS and CI never wait.
    EASYWOLF_LOCK_DIR           directory of the lock files (default %LOCALAPPDATA%\\EasyWolf\\locks).
    EASYWOLF_MIN_FREE_GIB       free RAM needed to start (default 3; 0 turns the check off).
    EASYWOLF_RAM_WAIT_S         seconds to wait for the RAM before refusing (default 600).
    EASYWOLF_LOCK_WAIT_S        seconds to wait for the lock before giving up (default: forever).
"""

from __future__ import annotations

import argparse
import contextlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path
from typing import Iterator, Optional

DEFAULT_MIN_FREE_GIB = 3.0
DEFAULT_RAM_WAIT_S = 600.0
POLL_S = 2.0
EXIT_REFUSED = 75  # EX_TEMPFAIL: the machine was too busy, try again later
HELD_ENV = "EASYWOLF_MACHINE_LOCK_HELD"  # comma-separated names held by an ancestor process


def enabled() -> bool:
    forced = os.environ.get("EASYWOLF_MACHINE_LOCK")
    if forced is not None:
        return forced not in ("", "0")
    return sys.platform == "win32"


def lock_dir() -> Path:
    override = os.environ.get("EASYWOLF_LOCK_DIR")
    if override:
        return Path(override)
    base = os.environ.get("LOCALAPPDATA") or str(Path.home() / ".local" / "state")
    return Path(base) / "EasyWolf" / "locks"


def _lock_byte(handle) -> bool:
    """Try to take the exclusive lock on byte 0 of the open file; False when someone holds it."""
    handle.seek(0)
    if sys.platform == "win32":
        import msvcrt

        try:
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            return False
        return True
    import fcntl

    try:
        fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return False
    return True


def _unlock_byte(handle) -> None:
    handle.seek(0)
    if sys.platform == "win32":
        import msvcrt

        with contextlib.suppress(OSError):
            msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
    else:
        import fcntl

        with contextlib.suppress(OSError):
            fcntl.flock(handle.fileno(), fcntl.LOCK_UN)


def pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    if sys.platform == "win32":
        import ctypes

        process_query_limited = 0x1000
        still_active = 259
        kernel32 = ctypes.windll.kernel32
        kernel32.OpenProcess.restype = ctypes.c_void_p
        handle = kernel32.OpenProcess(process_query_limited, 0, pid)
        if not handle:
            return False
        try:
            code = ctypes.c_ulong()
            if not kernel32.GetExitCodeProcess(ctypes.c_void_p(handle), ctypes.byref(code)):
                return False
            return code.value == still_active
        finally:
            kernel32.CloseHandle(ctypes.c_void_p(handle))
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def free_ram_gib() -> Optional[float]:
    """Available physical memory in GiB, or None when it cannot be read."""
    if sys.platform == "win32":
        import ctypes

        class MemoryStatus(ctypes.Structure):
            _fields_ = [
                ("dwLength", ctypes.c_ulong),
                ("dwMemoryLoad", ctypes.c_ulong),
                ("ullTotalPhys", ctypes.c_ulonglong),
                ("ullAvailPhys", ctypes.c_ulonglong),
                ("ullTotalPageFile", ctypes.c_ulonglong),
                ("ullAvailPageFile", ctypes.c_ulonglong),
                ("ullTotalVirtual", ctypes.c_ulonglong),
                ("ullAvailVirtual", ctypes.c_ulonglong),
                ("sullAvailExtendedVirtual", ctypes.c_ulonglong),
            ]

        status = MemoryStatus()
        status.dwLength = ctypes.sizeof(MemoryStatus)
        if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
            return None
        return status.ullAvailPhys / 2**30
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemAvailable:"):
                return int(line.split()[1]) / 2**20
    except (OSError, ValueError):
        pass
    return None


def _float_env(name: str, default: float) -> float:
    raw = os.environ.get(name)
    if raw is None or raw.strip() == "":
        return default
    try:
        return float(raw)
    except ValueError:
        print(f"machine_lock: ignoring {name}={raw!r} (not a number)", file=sys.stderr)
        return default


def read_holder(name: str) -> Optional[dict]:
    try:
        return json.loads((lock_dir() / f"{name}.info").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def describe_holder(info: Optional[dict]) -> str:
    if not info:
        return "an unknown holder"
    pid = int(info.get("pid", 0) or 0)
    since = time.strftime("%H:%M:%S", time.localtime(info.get("started", 0)))
    return f"pid {pid} ({info.get('label', '?')}) since {since}"


class LockTimeout(RuntimeError):
    pass


class RamTooLow(RuntimeError):
    pass


class MachineLock:
    """An exclusive named lock. Use as a context manager, or call acquire() and release()."""

    def __init__(self, name: str, label: str = "", *, wait_s: Optional[float] = None):
        self.name = name
        self.label = label or " ".join(sys.argv)[:160]
        self.wait_s = wait_s
        self._handle = None

    def acquire(self) -> None:
        directory = lock_dir()
        directory.mkdir(parents=True, exist_ok=True)
        path = directory / f"{self.name}.lock"
        handle = open(path, "a+b")
        start = time.monotonic()
        announced = False
        while not _lock_byte(handle):
            info = read_holder(self.name)
            if not announced:
                stale = info and not pid_alive(int(info.get("pid", 0) or 0))
                note = " (holder process is gone, retrying)" if stale else ""
                print(
                    f"machine_lock: waiting for '{self.name}' held by {describe_holder(info)}{note}",
                    file=sys.stderr,
                    flush=True,
                )
                announced = True
            if self.wait_s is not None and time.monotonic() - start >= self.wait_s:
                handle.close()
                raise LockTimeout(f"'{self.name}' still held by {describe_holder(read_holder(self.name))}")
            time.sleep(0.2 if self.wait_s is not None and self.wait_s < 5 else POLL_S)
        if announced:
            print(f"machine_lock: '{self.name}' free after {time.monotonic() - start:.0f}s", file=sys.stderr, flush=True)
        self._handle = handle
        info = {"pid": os.getpid(), "label": self.label, "started": time.time()}
        (directory / f"{self.name}.info").write_text(json.dumps(info), encoding="utf-8")

    def release(self) -> None:
        if self._handle is None:
            return
        with contextlib.suppress(OSError):
            (lock_dir() / f"{self.name}.info").unlink()
        _unlock_byte(self._handle)
        self._handle.close()
        self._handle = None

    def __enter__(self) -> "MachineLock":
        self.acquire()
        return self

    def __exit__(self, *exc) -> None:
        self.release()


def wait_for_ram(min_gib: float, wait_s: float) -> None:
    """Block until free RAM reaches min_gib; raise RamTooLow after wait_s. min_gib <= 0 skips it."""
    if min_gib <= 0:
        return
    start = time.monotonic()
    announced = False
    while True:
        free = free_ram_gib()
        if free is None or free >= min_gib:
            return
        if time.monotonic() - start >= wait_s:
            raise RamTooLow(f"only {free:.1f} GiB free, need {min_gib:.1f} GiB")
        if not announced:
            print(f"machine_lock: waiting for free RAM ({free:.1f} GiB free, need {min_gib:.1f} GiB)", file=sys.stderr, flush=True)
            announced = True
        time.sleep(min(POLL_S, max(wait_s / 10, 0.05)))


@contextlib.contextmanager
def machine_lock(name: str = "cargo", label: str = "", *, min_free_gib: Optional[float] = None) -> Iterator[None]:
    """Hold the named lock, after the RAM check, for the body. A no-op where the helper is off.

    A child of a process that already holds the name (see HELD_ENV) does not wait for itself.
    """
    if not enabled():
        yield
        return
    held = [part for part in os.environ.get(HELD_ENV, "").split(",") if part]
    if name in held:
        yield
        return
    wait_s = os.environ.get("EASYWOLF_LOCK_WAIT_S")
    lock = MachineLock(name, label, wait_s=float(wait_s) if wait_s else None)
    lock.acquire()
    previous = os.environ.get(HELD_ENV)
    os.environ[HELD_ENV] = ",".join(held + [name])
    try:
        floor = _float_env("EASYWOLF_MIN_FREE_GIB", DEFAULT_MIN_FREE_GIB) if min_free_gib is None else min_free_gib
        wait_for_ram(floor, _float_env("EASYWOLF_RAM_WAIT_S", DEFAULT_RAM_WAIT_S))
        yield
    finally:
        if previous is None:
            os.environ.pop(HELD_ENV, None)
        else:
            os.environ[HELD_ENV] = previous
        lock.release()


def _run(args: argparse.Namespace) -> int:
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        print("machine_lock: no command given", file=sys.stderr)
        return 2
    try:
        with machine_lock(args.name, " ".join(command)[:160], min_free_gib=args.min_free_gib):
            return subprocess.call(command)
    except (LockTimeout, RamTooLow) as err:
        print(f"machine_lock: refusing to start: {err}", file=sys.stderr)
        return EXIT_REFUSED
    except FileNotFoundError as err:
        print(f"machine_lock: {err}", file=sys.stderr)
        return 127


def _status(args: argparse.Namespace) -> int:
    free = free_ram_gib()
    print(f"free RAM: {free:.1f} GiB" if free is not None else "free RAM: unknown")
    info = read_holder(args.name)
    if not info:
        print(f"'{args.name}': free")
        return 0
    alive = pid_alive(int(info.get("pid", 0) or 0))
    probe = MachineLock(args.name, wait_s=0)
    try:
        probe.acquire()
    except LockTimeout:
        print(f"'{args.name}': held by {describe_holder(info)}")
        return 1
    probe.release()
    print(f"'{args.name}': free (stale info from pid {info.get('pid')}, alive={alive})")
    return 0


def main(argv: Optional[list] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="cmd", required=True)
    run = sub.add_parser("run", help="run a command while holding the lock")
    run.add_argument("--name", default="cargo")
    run.add_argument("--min-free-gib", type=float, default=None)
    run.add_argument("command", nargs=argparse.REMAINDER)
    run.set_defaults(func=_run)
    status = sub.add_parser("status", help="show the holder and the free RAM")
    status.add_argument("--name", default="cargo")
    status.set_defaults(func=_status)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
