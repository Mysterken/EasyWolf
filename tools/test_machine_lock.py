#!/usr/bin/env python3
"""Tests for tools/machine_lock.py. The helper is forced on so Linux CI runs them too."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))

import machine_lock as ml  # noqa: E402

HOLDER = """
import sys, time
sys.path.insert(0, {tools!r})
import machine_lock as ml
lock = ml.MachineLock("t", "holder-script")
lock.acquire()
print("held", flush=True)
time.sleep(60)
"""


class MachineLockTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        patcher = mock.patch.dict(
            os.environ,
            {"EASYWOLF_LOCK_DIR": self.tmp.name, "EASYWOLF_MACHINE_LOCK": "1", "EASYWOLF_MIN_FREE_GIB": "0"},
        )
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop(ml.HELD_ENV, None)
        os.environ.pop("EASYWOLF_LOCK_WAIT_S", None)

    def start_holder(self):
        proc = subprocess.Popen(
            [sys.executable, "-c", HOLDER.format(tools=str(TOOLS))],
            stdout=subprocess.PIPE,
            env=os.environ.copy(),
            text=True,
        )
        self.addCleanup(lambda: (proc.kill(), proc.wait(), proc.stdout.close()))
        self.assertEqual(proc.stdout.readline().strip(), "held")
        return proc

    def test_acquire_release_and_reacquire(self):
        lock = ml.MachineLock("t", "first")
        lock.acquire()
        info = ml.read_holder("t")
        self.assertEqual(info["pid"], os.getpid())
        self.assertEqual(info["label"], "first")
        lock.release()
        self.assertIsNone(ml.read_holder("t"))
        again = ml.MachineLock("t", wait_s=0)
        again.acquire()
        again.release()

    def test_contention_between_handles(self):
        first = ml.MachineLock("t")
        first.acquire()
        self.addCleanup(first.release)
        with self.assertRaises(ml.LockTimeout):
            ml.MachineLock("t", wait_s=0).acquire()
        other = ml.MachineLock("other", wait_s=0)
        other.acquire()
        other.release()

    def test_contention_with_another_process_and_stale_holder(self):
        proc = self.start_holder()
        self.assertTrue(ml.pid_alive(proc.pid))
        self.assertEqual(ml.read_holder("t")["pid"], proc.pid)
        with self.assertRaises(ml.LockTimeout) as ctx:
            ml.MachineLock("t", wait_s=0).acquire()
        self.assertIn(str(proc.pid), str(ctx.exception))
        # The holder dies without releasing: the kernel frees the lock, the stale info stays.
        proc.kill()
        proc.wait()
        self.assertFalse(ml.pid_alive(proc.pid))
        lock = ml.MachineLock("t", wait_s=5)
        lock.acquire()
        self.assertEqual(ml.read_holder("t")["pid"], os.getpid())
        lock.release()

    def test_waiting_message_names_holder(self):
        proc = self.start_holder()
        err = subprocess.run(
            [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--name", "t", "--", sys.executable, "-c", "pass"],
            env={**os.environ, "EASYWOLF_LOCK_WAIT_S": "1"},
            capture_output=True,
            text=True,
        )
        self.assertEqual(err.returncode, ml.EXIT_REFUSED)
        self.assertIn(f"pid {proc.pid}", err.stderr)
        self.assertIn("holder-script", err.stderr)
        self.assertIn("since", err.stderr)

    def test_context_manager_is_reentrant_for_children(self):
        with ml.machine_lock("t", "outer"):
            self.assertIn("t", os.environ[ml.HELD_ENV].split(","))
            with ml.machine_lock("t", "inner"):  # would deadlock if it tried to lock again
                pass
            child = subprocess.run(
                [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--name", "t", "--", sys.executable, "-c", "pass"],
                env={**os.environ, "EASYWOLF_LOCK_WAIT_S": "1"},
                capture_output=True,
                text=True,
            )
            self.assertEqual(child.returncode, 0, child.stderr)
        self.assertNotIn(ml.HELD_ENV, os.environ)

    def test_run_passes_exit_code_and_holds_lock(self):
        code = "import sys; sys.exit(7)"
        result = subprocess.run(
            [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--name", "t", "--", sys.executable, "-c", code],
            env=os.environ.copy(),
        )
        self.assertEqual(result.returncode, 7)
        again = ml.MachineLock("t", wait_s=0)  # released afterwards
        again.acquire()
        again.release()

    def test_disabled_is_a_no_op(self):
        os.environ["EASYWOLF_MACHINE_LOCK"] = "0"
        first = ml.MachineLock("t")
        first.acquire()
        self.addCleanup(first.release)
        with ml.machine_lock("t"):  # does not touch the lock
            pass
        self.assertFalse(ml.enabled())

    def test_default_follows_platform(self):
        os.environ.pop("EASYWOLF_MACHINE_LOCK")
        self.assertEqual(ml.enabled(), sys.platform == "win32")

    def test_ram_guard_refuses_after_wait(self):
        with mock.patch.object(ml, "free_ram_gib", return_value=1.0):
            with self.assertRaises(ml.RamTooLow):
                ml.wait_for_ram(3.0, 0.2)
            ml.wait_for_ram(0.5, 0.2)
            ml.wait_for_ram(0, 0)  # off

    def test_ram_guard_waits_until_enough(self):
        readings = iter([1.0, 1.0, 4.0])
        with mock.patch.object(ml, "free_ram_gib", side_effect=lambda: next(readings)):
            with mock.patch.object(ml.time, "sleep"):
                ml.wait_for_ram(3.0, 30)

    def test_ram_guard_uses_env_floor(self):
        os.environ["EASYWOLF_MIN_FREE_GIB"] = "8"
        os.environ["EASYWOLF_RAM_WAIT_S"] = "0"
        with mock.patch.object(ml, "free_ram_gib", return_value=2.0):
            with self.assertRaises(ml.RamTooLow):
                with ml.machine_lock("t"):
                    self.fail("must not start")
        again = ml.MachineLock("t", wait_s=0)  # the lock was released by the refusal
        again.acquire()
        again.release()

    def test_free_ram_is_plausible(self):
        free = ml.free_ram_gib()
        if free is not None:
            self.assertGreater(free, 0)
            self.assertLess(free, 4096)

FAKE_TOOL = """
import sys
sys.path.insert(0, {tools!r})
import machine_lock as ml
lock = ml.MachineLock("cargo", wait_s=0)
lock.acquire()  # fails while the launcher still holds the lock
lock.release()
print("ran", *sys.argv[1:])
"""


class CargoRunTest(unittest.TestCase):
    """A `cargo run` holds the lock while it compiles, not while the built binary runs."""

    setUp = MachineLockTest.setUp

    def assert_locked(self, locked):
        probe = ml.MachineLock("cargo", wait_s=0)
        if locked:
            with self.assertRaises(ml.LockTimeout):
                probe.acquire()
        else:
            probe.acquire()
            probe.release()

    def fake_build(self, seen):
        def build(command, cwd):
            seen.append(command)
            self.assert_locked(True)
            out = Path(self.tmp.name) / "target" / "debug"
            out.mkdir(parents=True, exist_ok=True)
            names = [command[i + 1] for i, part in enumerate(command) if part == "--bin"]
            for name in names:
                (out / name).write_text(name, encoding="utf-8")
            return {name: str(out / name) for name in names}

        return build

    def test_the_lock_is_held_to_build_and_free_to_run_a_private_copy(self):
        seen = []
        command = ["cargo", "run", "-q", "-p", "wolf-tools", "--bin", "tool", "--", "--bin", "x"]
        with mock.patch.object(ml, "_cargo_build", self.fake_build(seen)):
            with ml.prepared(command) as argv:
                self.assert_locked(False)
                built = Path(self.tmp.name) / "target" / "debug" / "tool"
                copy = Path(argv[0])
                self.assertNotEqual(copy, built)
                built.write_text("rebuilt", encoding="utf-8")  # a later build leaves the running one alone
                self.assertEqual(copy.read_text(encoding="utf-8"), "tool")
                self.assertEqual(argv[1:], ["--bin", "x"])
        self.assertEqual(seen, [["cargo", "build", "-q", "-p", "wolf-tools", "--bin", "tool"]])
        self.assertFalse(copy.exists())

    def test_the_ram_check_also_runs_before_the_binary_without_the_lock(self):
        states = []

        def ram(min_gib, wait_s):
            states.append(ml.read_holder("cargo") is not None)

        with mock.patch.object(ml, "_cargo_build", self.fake_build([])), mock.patch.object(ml, "wait_for_ram", ram):
            with ml.prepared(["cargo", "run", "--bin", "tool"]):
                pass
        self.assertEqual(states, [True, False])

    def test_audit_corpus_gets_its_tools_built_and_beside_it(self):
        seen = []
        with mock.patch.object(ml, "_cargo_build", self.fake_build(seen)):
            with ml.prepared(["cargo", "run", "--profile", "audit", "--bin", "audit_corpus", "--", "--dir", "d"]) as argv:
                beside = {path.name for path in Path(argv[0]).parent.iterdir()}
                self.assertEqual(argv[1:], ["--dir", "d", "--no-build"])
        self.assertEqual(
            beside, {"audit_corpus", "audit_game_static", "sweep_maps", "explore_game", "check_saves"}
        )

    def test_what_stays_locked_for_the_whole_run(self):
        for command in (
            ["cargo", "run", "--release", "--bin", "bench", "--", "game"],
            ["cargo", "test", "--workspace"],
            ["cargo", "nextest", "run"],
            ["cargo", "run", "-p", "wolf-desktop"],  # which binary is not said
            ["python3", "tools/test_changed.py"],
        ):
            self.assertIsNone(ml.split_cargo_run(command), command)

    def test_disabled_leaves_the_command_alone(self):
        os.environ["EASYWOLF_MACHINE_LOCK"] = "0"
        command = ["cargo", "run", "--bin", "tool"]
        with ml.prepared(command) as argv:
            self.assertEqual(argv, command)

    def test_the_build_reports_the_executables(self):
        lines = [
            {"reason": "compiler-artifact", "target": {"name": "lib"}, "executable": None},
            {"reason": "compiler-artifact", "target": {"name": "tool"}, "executable": "t/debug/tool"},
            {"reason": "build-finished", "success": True},
        ]
        done = subprocess.CompletedProcess([], 0, "".join(json.dumps(line) + "\n" for line in lines))
        with mock.patch.object(ml.subprocess, "run", return_value=done) as run:
            self.assertEqual(ml._cargo_build(["cargo", "build"], None), {"tool": "t/debug/tool"})
        self.assertIn("--message-format=json-render-diagnostics", run.call_args.args[0])

    def test_run_command_builds_then_runs_without_the_lock(self):
        root = Path(self.tmp.name)
        script = root / "tool.py"
        script.write_text(FAKE_TOOL.format(tools=str(TOOLS)), encoding="utf-8")
        suffix = ".cmd" if sys.platform == "win32" else ""

        def launcher(path, target):
            if sys.platform == "win32":
                path.write_text(f'@"{sys.executable}" "{target}" %*\n', encoding="utf-8")
            else:
                path.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{target}" "$@"\n', encoding="utf-8")
                path.chmod(0o755)

        tool = root / f"tool{suffix}"
        launcher(tool, script)
        artifact = {"reason": "compiler-artifact", "target": {"name": "tool"}, "executable": str(tool)}
        fake = root / "fake_cargo.py"
        fake.write_text(f"print({json.dumps(json.dumps(artifact))})\n", encoding="utf-8")
        cargo = root / f"cargo{suffix}"
        launcher(cargo, fake)
        done = subprocess.run(
            [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--", str(cargo), "run", "--bin", "tool", "--", "a"],
            env={**os.environ, "EASYWOLF_LOCK_WAIT_S": "5"},
            capture_output=True,
            text=True,
        )
        self.assertEqual((done.returncode, done.stdout.split()), (0, ["ran", "a"]), done.stderr)


if __name__ == "__main__":
    unittest.main()
