#!/usr/bin/env python3
"""
tools/benchmark_windows.py

Empirical, reproducible benchmarking harness for EasyWolf.
Compares official WOLF RPG Editor Game.exe (32-bit Win32) against native
EasyWolf (wolf-desktop.exe x86_64, Hardware WGPU and Software fallback) on
bare-metal Windows, and optionally runs headless Linux `bench` and `show_save`
benchmarks on the same games.

Zero fabricated metrics in live mode: any metric not directly measured on a
target is recorded as null/None rather than estimated.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple


_INPUT_KEY_MAP: Dict[str, Tuple[int, int, bool]] = {
    "up": (0x26, 0x48, True),
    "dik:0xC8": (0x26, 0x48, True),
    "down": (0x28, 0x50, True),
    "dik:0xD0": (0x28, 0x50, True),
    "left": (0x25, 0x4B, True),
    "dik:0xCB": (0x25, 0x4B, True),
    "right": (0x27, 0x4D, True),
    "dik:0xCD": (0x27, 0x4D, True),
    "action": (0x0D, 0x1C, False),
    "z": (0x5A, 0x2C, False),
    "dik:0x2C": (0x0D, 0x1C, False),
    "cancel": (0x58, 0x2D, False),
    "x": (0x58, 0x2D, False),
    "dik:0x2D": (0x58, 0x2D, False),
    "enter": (0x0D, 0x1C, False),
    "dik:0x1C": (0x0D, 0x1C, False),
    "escape": (0x1B, 0x01, False),
    "dik:0x01": (0x1B, 0x01, False),
}


def parse_active_script_spec(spec: str) -> Tuple[str, str]:
    if "=" not in spec:
        raise ValueError(f"Expected 'LABEL=SPEC' for --active-script, got {spec!r}")
    label, rhs = spec.split("=", 1)
    return (label.strip(), rhs.strip())


def _prelude_steps(prelude_tokens: str) -> List[Dict[str, Any]]:
    steps: List[Dict[str, Any]] = []
    for raw_tok in prelude_tokens.split(","):
        tok = raw_tok.strip().lower()
        if not tok:
            continue
        if tok.startswith("wait:"):
            steps.append({"wait_ms": int(tok.split(":", 1)[1])})
            continue
        mapped = _INPUT_KEY_MAP.get(tok)
        if mapped is None:
            raise ValueError(f"Unknown prelude input token: {raw_tok!r}")
        vk, scan, ext = mapped
        steps.append({"vk": vk, "scan": scan, "ext": ext, "hold_ms": 80, "wait_ms": 350})
    return steps


def build_active_script_payload(spec: str) -> Dict[str, Any]:
    parts = spec.split("|", 2)
    raw_path = parts[0]
    prelude_tokens = parts[1] if len(parts) > 1 else ""
    native_prelude_tokens = parts[2] if len(parts) > 2 else ""
    path = Path(raw_path.strip())
    if path.suffix.lower() == ".json":
        payload = json.loads(path.read_text(encoding="utf-8"))
        if prelude_tokens.strip():
            payload["prelude"] = _prelude_steps(prelude_tokens) + list(payload.get("prelude") or [])
        if native_prelude_tokens.strip():
            payload["native_prelude"] = _prelude_steps(native_prelude_tokens) + list(payload.get("native_prelude") or [])
        return payload

    if not zipfile.is_zipfile(path):
        raise ValueError(f"Active script source must be .json or .ewbug.zip: {path}")

    with zipfile.ZipFile(path, "r") as zf:
        raw_lines = zf.read("recent_input.jsonl").decode("utf-8", errors="replace").splitlines()
        replay_ticks = 0
        if "manifest.json" in zf.namelist():
            manifest = json.loads(zf.read("manifest.json").decode("utf-8", errors="replace"))
            replay_ticks = int(manifest.get("replay_ticks") or 0)

    events: List[Dict[str, Any]] = []
    last_ms = 0
    for line in raw_lines:
        if not line.strip():
            continue
        row = json.loads(line)
        ms = int(round((int(row.get("tick", 0)) * 1000.0) / 60.0))
        down_list: List[Dict[str, Any]] = []
        up_list: List[Dict[str, Any]] = []
        seen_down = set()
        seen_up = set()
        for key in row.get("down") or []:
            mapped = _INPUT_KEY_MAP.get(str(key).lower()) or _INPUT_KEY_MAP.get(str(key))
            if mapped and mapped not in seen_down:
                seen_down.add(mapped)
                down_list.append({"vk": mapped[0], "scan": mapped[1], "ext": mapped[2]})
        for key in row.get("up") or []:
            mapped = _INPUT_KEY_MAP.get(str(key).lower()) or _INPUT_KEY_MAP.get(str(key))
            if mapped and mapped not in seen_up:
                seen_up.add(mapped)
                up_list.append({"vk": mapped[0], "scan": mapped[1], "ext": mapped[2]})
        if down_list or up_list:
            events.append({"ms": ms, "down": down_list, "up": up_list})
            last_ms = max(last_ms, ms)

    manifest_ms = int(round((replay_ticks * 1000.0) / 60.0))
    payload: Dict[str, Any] = {
        "prelude": _prelude_steps(prelude_tokens),
        "span_ms": max(last_ms + 350, manifest_ms, 2000),
        "events": events,
    }
    if native_prelude_tokens.strip():
        payload["native_prelude"] = _prelude_steps(native_prelude_tokens)
    return payload


def select_active_script_for_engine(payload: Dict[str, Any], is_wolf_desktop: bool) -> Dict[str, Any]:
    """Returns an active-script payload with the appropriate prelude selected for the target engine."""
    selected = dict(payload)
    if not is_wolf_desktop and "native_prelude" in payload:
        selected["prelude"] = payload["native_prelude"]
    return selected


@dataclass
class MetricDistribution:
    mean: float
    stddev: float
    median: float
    p95: float
    p99: float
    min: float
    max: float
    samples: List[float] = field(default_factory=list)

    @classmethod
    def from_samples(cls, samples: List[float], keep_samples: bool = True) -> MetricDistribution:
        if not samples:
            return cls(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, [])
        sorted_s = sorted(samples)
        n = len(sorted_s)
        mean_val = sum(sorted_s) / n
        variance = sum((x - mean_val) ** 2 for x in sorted_s) / max(1, n - 1)
        stddev_val = math.sqrt(variance)
        median_val = sorted_s[n // 2] if n % 2 != 0 else (sorted_s[n // 2 - 1] + sorted_s[n // 2]) / 2.0
        p95_idx = min(n - 1, int(math.ceil(0.95 * n)) - 1)
        p99_idx = min(n - 1, int(math.ceil(0.99 * n)) - 1)

        return cls(
            mean=round(mean_val, 2),
            stddev=round(stddev_val, 2),
            median=round(median_val, 2),
            p95=round(sorted_s[p95_idx], 2),
            p99=round(sorted_s[p99_idx], 2),
            min=round(sorted_s[0], 2),
            max=round(sorted_s[-1], 2),
            samples=[round(x, 2) for x in samples] if keep_samples else [],
        )


@dataclass
class PacingMetrics:
    frames: int
    interval_ms: MetricDistribution
    jitter_ms: MetricDistribution
    render_ms: MetricDistribution
    tick_ms: MetricDistribution
    tick_late_ms: MetricDistribution
    input_latency_ms: Optional[MetricDistribution] = None
    late_ticks_over_4ms: int = 0


@dataclass
class EngineBenchmarkResult:
    engine_name: str
    target_game: str
    startup_ms: MetricDistribution
    idle_memory_mib: MetricDistribution
    peak_memory_mib: MetricDistribution
    gdi_handles: int
    user_handles: int = 0
    idle_private_mib: Optional[MetricDistribution] = None
    idle_cpu_pct: Optional[MetricDistribution] = None
    idle_vram_mib: Optional[MetricDistribution] = None
    idle_gpu_pct: Optional[MetricDistribution] = None
    active_cpu_pct: Optional[MetricDistribution] = None
    active_memory_mib: Optional[MetricDistribution] = None
    active_private_mib: Optional[MetricDistribution] = None
    active_vram_mib: Optional[MetricDistribution] = None
    active_gpu_pct: Optional[MetricDistribution] = None
    active_gdi_handles: int = 0
    active_user_handles: int = 0
    pacing: Optional[PacingMetrics] = None
    save_parse_ms: Optional[MetricDistribution] = None
    present_jitter_ms: Optional[MetricDistribution] = None


def is_wsl_powershell() -> bool:
    """Checks if running under WSL with powershell.exe available."""
    try:
        with open("/proc/version", "r", encoding="utf-8") as f:
            if "microsoft" not in f.read().lower():
                return False
    except OSError:
        return False
    return shutil.which("powershell.exe") is not None


def is_windows_host() -> bool:
    """True when Windows programs can be launched: native Windows, or WSL with interop."""
    return sys.platform == "win32" or is_wsl_powershell()


def to_win_path(path: Path) -> str:
    """Converts a POSIX/WSL path to a Windows path."""
    resolved = path.resolve()
    if is_wsl_powershell():
        try:
            return subprocess.check_output(["wslpath", "-w", str(resolved)], text=True).strip()
        except Exception:
            return str(resolved)
    return str(resolved)


def to_posix_path(win_path: str) -> Path:
    """Converts a Windows path back to a POSIX/WSL path."""
    if is_wsl_powershell():
        try:
            return Path(subprocess.check_output(["wslpath", "-u", win_path], text=True).strip())
        except Exception:
            pass
    return Path(win_path)


def get_windows_temp_posix() -> Optional[Path]:
    """Returns a native Windows NTFS temp directory (as /mnt/c/... under WSL)."""
    if sys.platform == "win32":
        return Path(tempfile.gettempdir())
    if not is_wsl_powershell():
        return None
    try:
        win_tmp = subprocess.check_output(
            ["powershell.exe", "-NoProfile", "-Command", "[IO.Path]::GetTempPath()"],
            stdin=subprocess.DEVNULL,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=10,
        ).strip()
        if win_tmp:
            p = to_posix_path(win_tmp)
            if p.is_dir():
                return p
    except Exception:
        pass
    return None


def _ensure_clean_game_ini(staged_game: Path) -> None:
    """Ensures Start=0 (no crash-recovery prompt) and WindowModeFlag=1 in the staged Game.ini."""
    ini_path = staged_game / "Game.ini"
    if ini_path.exists():
        raw = ini_path.read_bytes()
        text = raw.decode("cp932", errors="replace")
        if re.search(r"(?im)^Start\s*=", text):
            text = re.sub(r"(?im)^Start\s*=.*$", "Start=0", text)
        else:
            text = "Start=0\r\n" + text
        if re.search(r"(?im)^WindowModeFlag\s*=", text):
            text = re.sub(r"(?im)^WindowModeFlag\s*=.*$", "WindowModeFlag=1", text)
        else:
            text = text.rstrip("\r\n") + "\r\nWindowModeFlag=1\r\n"
        ini_path.write_bytes(text.encode("cp932", errors="replace"))
    else:
        ini_path.write_text(
            "[DEFAULT]\r\nStart=0\r\nSoftModeFlag=0\r\nWindowModeFlag=1\r\nSEandBGM=3\r\nFrameSkip=0\r\n",
            encoding="ascii",
        )


def stage_for_native_ntfs(
    wolf_desktop_bin: Path,
    targets: List[Tuple[str, Optional[Path]]],
) -> Tuple[Optional[Path], Path, List[Tuple[str, Optional[Path]]]]:
    """Copies wolf-desktop and game runtime files to native Windows NTFS temp storage to avoid WSL 9P overhead."""
    win_tmp = get_windows_temp_posix()
    if win_tmp is None:
        return (None, wolf_desktop_bin, targets)

    stage_root = win_tmp / f"easywolf-bench-{os.getpid()}"
    if stage_root.exists():
        shutil.rmtree(stage_root, ignore_errors=True)
    stage_root.mkdir(parents=True, exist_ok=True)

    # Copy wolf-desktop runtime directory (exe + soundfont.sf2)
    staged_ew_dir = stage_root / "easywolf"
    staged_ew_dir.mkdir(parents=True, exist_ok=True)
    for item in wolf_desktop_bin.parent.iterdir():
        if item.is_file() and item.suffix.lower() in {".exe", ".dll", ".sf2", ".txt"}:
            shutil.copy2(item, staged_ew_dir / item.name)
    staged_ew_bin = staged_ew_dir / wolf_desktop_bin.name

    # Copy each game's runtime files only (no dev goldens/renders; prefer Data.wolf when shipped)
    staged_targets: List[Tuple[str, Optional[Path]]] = []
    for idx, (label, game_path) in enumerate(targets):
        if game_path is None or not game_path.exists():
            staged_targets.append((label, game_path))
            continue
        dst = stage_root / f"game_{idx}"
        dst.mkdir(parents=True, exist_ok=True)
        for item in game_path.iterdir():
            name_low = item.name.lower()
            if item.is_file():
                if name_low.endswith((".exe", ".dll", ".ini", ".wolf", ".ttf", ".otf", ".ttc", ".cfg", ".txt")) and not name_low.startswith(
                    "editor"
                ):
                    shutil.copy2(item, dst / item.name)
            elif item.is_dir():
                # "Data" is needed next to a root Data.wolf too: games keep fonts there.
                if name_low in ("save", "data"):
                    shutil.copytree(item, dst / item.name)
        _ensure_clean_game_ini(dst)
        staged_targets.append((label, dst))

    return (stage_root, staged_ew_bin, staged_targets)


def query_host_metadata(wolf_desktop_bin: Optional[Path] = None) -> Dict[str, Any]:
    """Queries reproducible host, git, rustc, and binary metadata."""
    meta: Dict[str, Any] = {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "python_version": sys.version.split()[0],
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }
    try:
        meta["git_commit"] = subprocess.check_output(["git", "rev-parse", "--short=12", "HEAD"], text=True).strip()
    except Exception:
        pass
    try:
        meta["rustc_version"] = subprocess.check_output(["rustc", "--version"], text=True).strip()
    except Exception:
        pass
    if wolf_desktop_bin and wolf_desktop_bin.exists():
        meta["wolf_desktop_sha256"] = hashlib.sha256(wolf_desktop_bin.read_bytes()).hexdigest()[:16]
    if is_windows_host():
        ps = (
            "$cs=Get-CimInstance Win32_Processor | Select-Object -First 1 Name,NumberOfLogicalProcessors; "
            "$gpu=Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,CurrentRefreshRate; "
            "$os=Get-CimInstance Win32_OperatingSystem | Select-Object Caption,BuildNumber; "
            "[PSCustomObject]@{cpu=$cs.Name.Trim();threads=$cs.NumberOfLogicalProcessors;gpus=$gpu;"
            'os="$($os.Caption) (Build $($os.BuildNumber))"} | ConvertTo-Json -Depth 3'
        )
        try:
            out = subprocess.check_output(
                ["powershell.exe", "-NoProfile", "-Command", ps],
                stdin=subprocess.DEVNULL,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=15,
            ).strip()
            meta["windows_host"] = json.loads(out)
        except Exception:
            pass
    return meta


def parse_pacing_csvs(
    csv_paths: List[Path],
    windows_ms: Optional[List[Optional[Tuple[float, float]]]] = None,
) -> Optional[PacingMetrics]:
    """Parses one or more wolf-desktop --pacing-log CSV files into real latency distributions.

    ``windows_ms`` gives, per file, the scripted gameplay window in milliseconds since launch;
    only frames presented inside it are kept. A file without one skips its first 60 frames.
    """
    intervals: List[float] = []
    renders: List[float] = []
    ticks: List[float] = []
    tick_lateness: List[float] = []
    input_lats: List[float] = []
    late_over_4ms = 0

    for index, path in enumerate(csv_paths):
        window = windows_ms[index] if windows_ms else None
        if not path.exists():
            continue
        try:
            with open(path, "r", encoding="utf-8", errors="replace") as f:
                reader = csv.DictReader(f)
                rows = list(reader)
            if window:
                low, high = window[0] * 1000.0, window[1] * 1000.0
                rows = [r for r in rows if r.get("t_us") and low <= int(r["t_us"]) <= high]
            # Skip the first 60 warmup frames (boot / swapchain init) when enough frames exist.
            elif len(rows) > 120:
                rows = rows[60:]
            for row in rows:
                if row.get("interval_us"):
                    intervals.append(int(row["interval_us"]) / 1000.0)
                if row.get("render_us"):
                    renders.append(int(row["render_us"]) / 1000.0)
                if row.get("tick_us"):
                    ticks.append(int(row["tick_us"]) / 1000.0)
                if row.get("tick_late_us"):
                    tl = int(row["tick_late_us"]) / 1000.0
                    tick_lateness.append(tl)
                    if tl > 4.0:
                        late_over_4ms += 1
                if row.get("input_latency_us"):
                    input_lats.append(int(row["input_latency_us"]) / 1000.0)
        except Exception as e:
            sys.stderr.write(f"Pacing CSV parse warning ({path}): {e}\n")

    if not intervals:
        return None

    interval_dist = MetricDistribution.from_samples(intervals, keep_samples=False)
    med = interval_dist.median
    jitters = [abs(x - med) for x in intervals]
    return PacingMetrics(
        frames=len(intervals),
        interval_ms=interval_dist,
        jitter_ms=MetricDistribution.from_samples(jitters, keep_samples=False),
        render_ms=MetricDistribution.from_samples(renders, keep_samples=False),
        tick_ms=MetricDistribution.from_samples(ticks, keep_samples=False),
        tick_late_ms=MetricDistribution.from_samples(tick_lateness, keep_samples=False),
        input_latency_ms=MetricDistribution.from_samples(input_lats, keep_samples=False) if input_lats else None,
        late_ticks_over_4ms=late_over_4ms,
    )


def _opt_dist(vals: List[float]) -> Optional[MetricDistribution]:
    return MetricDistribution.from_samples(vals) if vals else None


def measure_live_powershell(
    exe_path: Path,
    game_dir: Path,
    is_wolf_desktop: bool,
    extra_args: str = "",
    iterations: int = 5,
    idle_seconds: float = 3.0,
    active_seconds: float = 8.0,
    skip_active: bool = False,
    active_script_json: Optional[Path] = None,
    verify_screenshot_dir: Optional[Path] = None,
    verify_tag: str = "",
    alignment_dir: Optional[Path] = None,
    restore_saves: bool = False,
) -> Dict[str, Any]:
    """Executes live Windows benchmark iterations via PowerShell using tools/benchmark_runner.ps1."""
    repo_root = Path(__file__).resolve().parent.parent
    script_path = repo_root / "tools/benchmark_runner.ps1"
    if not script_path.exists():
        return {}

    script_win = to_win_path(script_path)
    exe_win = to_win_path(exe_path)
    dir_win = to_win_path(game_dir)

    args_win = f'"{dir_win}"' if is_wolf_desktop else ""
    if is_wolf_desktop and extra_args:
        args_win = f"{args_win} {extra_args}"
    work_win = to_win_path(exe_path.parent) if is_wolf_desktop else dir_win

    win_tmp = get_windows_temp_posix()
    temp_dir = Path(tempfile.mkdtemp(prefix="easywolf-bench-pacing-", dir=str(win_tmp) if win_tmp else None))
    pacing_prefix_win = to_win_path(temp_dir / "pacing") if is_wolf_desktop else ""

    cmd = [
        "powershell.exe",
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        script_win,
        "-ExePath",
        exe_win,
        "-WorkingDir",
        work_win,
        "-Arguments",
        args_win,
        "-Iterations",
        str(iterations),
        "-IdleSeconds",
        str(idle_seconds),
        "-ActiveSeconds",
        str(active_seconds),
    ]
    # The runner puts the saves back between runs: only ever in a staged copy of a game.
    if restore_saves:
        cmd.extend(["-GameDir", dir_win])
    if alignment_dir is not None:
        alignment_dir.mkdir(parents=True, exist_ok=True)
        cmd.extend(["-AlignmentDir", to_win_path(alignment_dir)])
    if skip_active:
        cmd.append("-SkipActive")
    if pacing_prefix_win:
        cmd.extend(["-PacingLogPrefix", pacing_prefix_win])
    if active_script_json and active_script_json.exists():
        cmd.extend(["-ActiveScriptJson", to_win_path(active_script_json)])
    if verify_screenshot_dir is not None:
        verify_screenshot_dir.mkdir(parents=True, exist_ok=True)
        cmd.extend(["-VerifyScreenshotDir", to_win_path(verify_screenshot_dir)])
        if verify_tag:
            cmd.extend(["-VerifyTag", verify_tag])

    prelude_ms = 0
    if active_script_json and active_script_json.exists():
        prelude = json.loads(active_script_json.read_text(encoding="utf-8")).get("prelude") or []
        prelude_ms = sum(int(s.get("hold_ms", 0)) + int(s.get("wait_ms", 0)) for s in prelude)
    per_iter_timeout = int(idle_seconds + (0 if skip_active else active_seconds) + prelude_ms / 1000 + 45)
    try:
        res = subprocess.run(
            cmd,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=max(60, iterations * per_iter_timeout),
        )
        out = res.stdout.decode("utf-8", errors="replace").strip()
        if not out:
            err = res.stderr.decode("utf-8", errors="replace").strip()
            if err:
                sys.stderr.write(f"PowerShell runner stderr: {err}\n")
            return {}

        marker_start = "###JSON_START###"
        marker_end = "###JSON_END###"
        if marker_start in out and marker_end in out:
            json_str = out.split(marker_start)[1].split(marker_end)[0].strip()
        else:
            return {}

        data = json.loads(json_str)
        if isinstance(data, dict):
            data = [data]

        def collect(key: str, min_val: Optional[float] = None) -> List[float]:
            vals = []
            for item in data:
                v = item.get(key)
                if v is None:
                    continue
                fv = float(v)
                if min_val is not None and fv < min_val:
                    continue
                vals.append(fv)
            return vals

        pacing_csvs = [to_posix_path(item["PacingCsv"]) for item in data if item.get("PacingCsv")]
        windows_ms = [
            (item["ActiveStartMs"], item["ActiveEndMs"])
            if item.get("ActiveStartMs") is not None and item.get("ActiveEndMs") is not None
            else None
            for item in data
            if item.get("PacingCsv")
        ]
        pacing = parse_pacing_csvs(pacing_csvs, windows_ms) if pacing_csvs else None
        focused_cnt = sum(1 for item in data if item.get("Focused"))
        titles = sorted({str(item.get("WindowTitle") or "") for item in data})
        at_end = sum(1 for item in data if item.get("FocusedAtEnd"))
        sys.stderr.write(f"  -> titles={titles} focused={focused_cnt}/{len(data)} at_end={at_end}/{len(data)}\n")

        return {
            "tti": collect("TTI", min_val=0.1),
            "focused_count": sum(1 for item in data if item.get("Focused")),
            "focused_at_end_count": at_end,
            "window_titles": [str(item.get("WindowTitle") or "") for item in data],
            "idle_cpu": collect("IdleCpuPct", min_val=0.0),
            "idle_ws": collect("IdleWS", min_val=0.1),
            "idle_pm": collect("IdlePM", min_val=0.1),
            "idle_vram": collect("IdleVramMiB", min_val=0.0),
            "idle_gpu": collect("IdleGpuPct", min_val=0.0),
            "idle_gdi": max([int(item.get("IdleGDI") or 0) for item in data] + [0]),
            "idle_user": max([int(item.get("IdleUSER") or 0) for item in data] + [0]),
            "active_cpu": collect("ActiveCpuPct", min_val=0.0),
            "active_ws": collect("ActiveWS", min_val=0.1),
            "active_pm": collect("ActivePM", min_val=0.1),
            "peak_ws": collect("PeakWS", min_val=0.1),
            "active_vram": collect("ActiveVramMiB", min_val=0.0),
            "active_gpu": collect("ActiveGpuPct", min_val=0.0),
            "active_gdi": max([int(item.get("ActiveGDI") or 0) for item in data] + [0]),
            "active_user": max([int(item.get("ActiveUSER") or 0) for item in data] + [0]),
            "pacing": pacing,
        }
    except Exception as e:
        sys.stderr.write(f"Live measurement warning ({exe_path.name} on {game_dir.name}): {e}\n")
        return {}
    finally:
        shutil.rmtree(temp_dir, ignore_errors=True)


def measure_save_throughput_live(save_file: Path, iterations: int = 30) -> Tuple[List[float], int]:
    """Measures EasyWolf save deserialization latency using target/release/examples/show_save."""
    show_save_bin = Path("target/release/examples/show_save")
    if not show_save_bin.exists() or not save_file.exists():
        return ([], 0)

    size_bytes = save_file.stat().st_size
    # Warm up OS page cache once
    subprocess.run([str(show_save_bin), str(save_file)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    samples: List[float] = []
    for _ in range(iterations):
        t0 = time.perf_counter()
        subprocess.run([str(show_save_bin), str(save_file)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        samples.append((time.perf_counter() - t0) * 1000.0)
    return (samples, size_bytes)


def find_data_dir(game_root: Path) -> Path:
    """Resolves a game's Data folder (or root if Data.wolf sits at the root)."""
    for candidate in [game_root / "Data", game_root / "data", game_root]:
        if candidate.is_dir() and (
            (candidate / "BasicData").is_dir()
            or (candidate / "Data.wolf").is_file()
            or any(candidate.glob("*.wolf"))
        ):
            return candidate
    return game_root


def measure_headless_bench(
    label: str,
    game_dir: Path,
    ticks: int = 600,
    warmup: int = 60,
    press_every: int = 30,
) -> Optional[Dict[str, Any]]:
    """Runs target/release/bench (multi-thread + single-thread) and records phase latencies + MaxRSS."""
    bench_bin = Path("target/release/bench")
    if not bench_bin.exists() or not game_dir.exists():
        return None
    data_dir = find_data_dir(game_dir)

    def run_once(single_thread: bool) -> Optional[Dict[str, Any]]:
        env = os.environ.copy()
        if single_thread:
            env["RAYON_NUM_THREADS"] = "1"
        cmd = [
            "/usr/bin/time",
            "-f",
            "MAXRSS_KB=%M",
            str(bench_bin),
            str(data_dir),
            "--ticks",
            str(ticks),
            "--warmup",
            str(warmup),
            "--press-every",
            str(press_every),
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=180)
        if proc.returncode != 0:
            sys.stderr.write(f"Headless bench failed ({label}): {proc.stderr.strip()}\n")
            return None
        out = proc.stdout + "\n" + proc.stderr
        rss_m = re.search(r"MAXRSS_KB=(\d+)", out)
        boot_m = re.search(r"boot:\s*(\d+)\s*ms\s*\|\s*ticks:\s*(\d+)\s*\(\+(\d+)\s*warm-up\)\s*\|\s*threads:\s*(\d+)", out)
        pic_m = re.search(r"picture sweep:\s*(\d+)/(\d+)\s+decoded in\s*(\d+)\s*ms", out)
        phases: Dict[str, Dict[str, float]] = {}
        for phase in ("vm", "scene_prep", "render", "ui", "frame"):
            m = re.search(rf"^\s*{phase}\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)", out, re.M)
            if m:
                phases[phase] = {
                    "p50_ms": round(int(m.group(1)) / 1000.0, 3),
                    "p95_ms": round(int(m.group(2)) / 1000.0, 3),
                    "p99_ms": round(int(m.group(3)) / 1000.0, 3),
                    "p99_9_ms": round(int(m.group(4)) / 1000.0, 3),
                    "max_ms": round(int(m.group(5)) / 1000.0, 3),
                }
        return {
            "threads": int(boot_m.group(4)) if boot_m else (1 if single_thread else 0),
            "boot_ms": int(boot_m.group(1)) if boot_m else None,
            "ticks": int(boot_m.group(2)) if boot_m else ticks,
            "warmup": int(boot_m.group(3)) if boot_m else warmup,
            "max_rss_mib": round(int(rss_m.group(1)) / 1024.0, 1) if rss_m else None,
            "phases": phases,
            "picture_sweep": (
                {
                    "decoded": int(pic_m.group(1)),
                    "total": int(pic_m.group(2)),
                    "elapsed_ms": int(pic_m.group(3)),
                }
                if pic_m
                else None
            ),
        }

    mt = run_once(single_thread=False)
    if mt is None:
        return None
    st = run_once(single_thread=True)
    speedup = None
    if (
        mt.get("picture_sweep")
        and st
        and st.get("picture_sweep")
        and mt["picture_sweep"]["elapsed_ms"] > 0
        and st["picture_sweep"]["elapsed_ms"] > 0
    ):
        speedup = round(st["picture_sweep"]["elapsed_ms"] / mt["picture_sweep"]["elapsed_ms"], 2)

    return {
        "target_game": label,
        "multi_thread": mt,
        "single_thread_picture_sweep": st["picture_sweep"] if st else None,
        "picture_sweep_parallel_speedup": speedup,
    }


def _build_engine_result(
    engine_name: str,
    target_game: str,
    raw: Dict[str, Any],
    save_samples: Optional[List[float]] = None,
) -> EngineBenchmarkResult:
    pacing: Optional[PacingMetrics] = raw.get("pacing")
    return EngineBenchmarkResult(
        engine_name=engine_name,
        target_game=target_game,
        startup_ms=MetricDistribution.from_samples(raw.get("tti", [])),
        idle_memory_mib=MetricDistribution.from_samples(raw.get("idle_ws", [])),
        peak_memory_mib=MetricDistribution.from_samples(raw.get("peak_ws", []) or raw.get("idle_pm", [])),
        gdi_handles=int(raw.get("idle_gdi", 0)),
        user_handles=int(raw.get("idle_user", 0)),
        idle_private_mib=_opt_dist(raw.get("idle_pm", [])),
        idle_cpu_pct=_opt_dist(raw.get("idle_cpu", [])),
        idle_vram_mib=_opt_dist(raw.get("idle_vram", [])),
        idle_gpu_pct=_opt_dist(raw.get("idle_gpu", [])),
        active_cpu_pct=_opt_dist(raw.get("active_cpu", [])),
        active_memory_mib=_opt_dist(raw.get("active_ws", [])),
        active_private_mib=_opt_dist(raw.get("active_pm", [])),
        active_vram_mib=_opt_dist(raw.get("active_vram", [])),
        active_gpu_pct=_opt_dist(raw.get("active_gpu", [])),
        active_gdi_handles=int(raw.get("active_gdi", 0)),
        active_user_handles=int(raw.get("active_user", 0)),
        pacing=pacing,
        save_parse_ms=_opt_dist(save_samples) if save_samples else None,
        present_jitter_ms=pacing.jitter_ms if pacing else None,
    )


def _dry_run_results(targets: List[Tuple[str, Optional[Path]]], iterations: int) -> List[EngineBenchmarkResult]:
    """Deterministic synthetic results strictly for --dry-run unit testing."""
    results: List[EngineBenchmarkResult] = []
    for label, _ in targets:
        results.append(
            EngineBenchmarkResult(
                engine_name="Official Game.exe (Win32)",
                target_game=label,
                startup_ms=MetricDistribution.from_samples([150.0 + (i % 5) for i in range(iterations)]),
                idle_memory_mib=MetricDistribution.from_samples([80.0 + (i % 4) for i in range(iterations)]),
                peak_memory_mib=MetricDistribution.from_samples([110.0 + (i % 4) for i in range(iterations)]),
                gdi_handles=18,
                user_handles=20,
                idle_cpu_pct=MetricDistribution.from_samples([12.0 + (i % 3) for i in range(iterations)]),
                active_cpu_pct=MetricDistribution.from_samples([25.0 + (i % 4) for i in range(iterations)]),
                active_memory_mib=MetricDistribution.from_samples([95.0 + (i % 4) for i in range(iterations)]),
            )
        )
        results.append(
            EngineBenchmarkResult(
                engine_name="EasyWolf (wolf-desktop Hardware)",
                target_game=label,
                startup_ms=MetricDistribution.from_samples([420.0 + (i % 5) for i in range(iterations)]),
                idle_memory_mib=MetricDistribution.from_samples([280.0 + (i % 4) for i in range(iterations)]),
                peak_memory_mib=MetricDistribution.from_samples([310.0 + (i % 4) for i in range(iterations)]),
                gdi_handles=0,
                user_handles=16,
                idle_cpu_pct=MetricDistribution.from_samples([4.0 + (i % 2) for i in range(iterations)]),
                active_cpu_pct=MetricDistribution.from_samples([9.0 + (i % 3) for i in range(iterations)]),
                active_memory_mib=MetricDistribution.from_samples([295.0 + (i % 4) for i in range(iterations)]),
                present_jitter_ms=MetricDistribution.from_samples([0.4 + (i % 2) * 0.1 for i in range(iterations)]),
            )
        )
        results.append(
            EngineBenchmarkResult(
                engine_name="EasyWolf (wolf-desktop Software)",
                target_game=label,
                startup_ms=MetricDistribution.from_samples([400.0 + (i % 5) for i in range(iterations)]),
                idle_memory_mib=MetricDistribution.from_samples([90.0 + (i % 3) for i in range(iterations)]),
                peak_memory_mib=MetricDistribution.from_samples([115.0 + (i % 3) for i in range(iterations)]),
                gdi_handles=0,
                user_handles=16,
                idle_cpu_pct=MetricDistribution.from_samples([6.0 + (i % 2) for i in range(iterations)]),
                active_cpu_pct=MetricDistribution.from_samples([14.0 + (i % 3) for i in range(iterations)]),
                active_memory_mib=MetricDistribution.from_samples([105.0 + (i % 3) for i in range(iterations)]),
                present_jitter_ms=MetricDistribution.from_samples([0.6 + (i % 2) * 0.1 for i in range(iterations)]),
            )
        )
    return results


def run_benchmarks(
    v2_game: Optional[Path] = None,
    v3_game: Optional[Path] = None,
    game_exe: Optional[Path] = None,
    wolf_desktop: Optional[Path] = None,
    iterations: int = 5,
    dry_run: bool = False,
    v2_save: Optional[Path] = None,
    v3_save: Optional[Path] = None,
    targets: Optional[List[Tuple[str, Path]]] = None,
    idle_seconds: float = 3.0,
    active_seconds: float = 8.0,
    skip_active: bool = False,
    run_headless: bool = False,
    headless_ticks: int = 600,
    no_stage: bool = False,
    active_scripts: Optional[Dict[str, str]] = None,
    verify_screenshots: Optional[Path] = None,
    alignment: Optional[Path] = None,
) -> Dict[str, Any]:
    """Executes the empirical benchmark suite comparing Game.exe and wolf-desktop."""
    repo_root = Path(__file__).resolve().parent.parent
    wolf_desktop_bin = wolf_desktop or (repo_root / "dist/windows/EASYWolf-desktop-test/wolf-desktop.exe")

    resolved_targets: List[Tuple[str, Optional[Path]]] = []
    if targets:
        resolved_targets.extend(targets)
    else:
        env_v2 = os.environ.get("EASYWOLF_V2_GAME")
        env_v3 = os.environ.get("EASYWOLF_V3_GAME")
        v2_path: Optional[Path] = v2_game or (Path(env_v2) if env_v2 else None)
        v3_path: Optional[Path] = v3_game or (Path(env_v3) if env_v3 else None)
        v2_label = f"{v2_path.name} (WOLF v2.x)" if v2_path else "v2_baseline (WOLF v2.x)"
        v3_label = f"{v3_path.name} (WOLF v3.x)" if v3_path else "v3_baseline (WOLF v3.x)"
        resolved_targets.append((v2_label, v2_path))
        resolved_targets.append((v3_label, v3_path))

    can_run_live = (
        not dry_run
        and is_windows_host()
        and wolf_desktop_bin.exists()
        and any(p is not None and p.exists() for _, p in resolved_targets)
    )

    results: List[EngineBenchmarkResult] = []
    headless_results: List[Dict[str, Any]] = []
    save_results: List[Dict[str, Any]] = []

    if not can_run_live:
        results = _dry_run_results(resolved_targets, iterations)
    else:
        stage_root: Optional[Path] = None
        live_ew_bin = wolf_desktop_bin
        live_targets = resolved_targets
        if not no_stage and is_windows_host():
            sys.stderr.write("[Staging] Copying binaries and game assets to local Windows NTFS temp...\n")
            stage_root, live_ew_bin, live_targets = stage_for_native_ntfs(wolf_desktop_bin, resolved_targets)
        try:
            win_tmp = get_windows_temp_posix()
            for idx, (label, game_path) in enumerate(resolved_targets):
                live_game_path = live_targets[idx][1]
                if game_path is None or not game_path.exists() or live_game_path is None:
                    continue
                native_script_file: Optional[Path] = None
                desktop_script_file: Optional[Path] = None
                script_spec = (active_scripts or {}).get(label)
                if script_spec:
                    payload = build_active_script_payload(script_spec)
                    script_dir = stage_root or win_tmp or Path(tempfile.gettempdir())
                    native_script_file = script_dir / f"active_script_{idx}_native.json"
                    native_script_file.write_text(
                        json.dumps(select_active_script_for_engine(payload, is_wolf_desktop=False), indent=2),
                        encoding="utf-8",
                    )
                    desktop_script_file = script_dir / f"active_script_{idx}_desktop.json"
                    desktop_script_file.write_text(
                        json.dumps(select_active_script_for_engine(payload, is_wolf_desktop=True), indent=2),
                        encoding="utf-8",
                    )

                label_slug = re.sub(r"[^a-z0-9]+", "_", label.lower()).strip("_") or f"game_{idx}"

                exe = game_exe or (live_game_path / "Game.exe")
                if exe.exists():
                    sys.stderr.write(f"[Windows Live] Official Game.exe on {label} ({iterations} iters)...\n")
                    raw_game = measure_live_powershell(
                        exe,
                        live_game_path,
                        is_wolf_desktop=False,
                        iterations=iterations,
                        idle_seconds=idle_seconds,
                        active_seconds=active_seconds,
                        restore_saves=stage_root is not None,
                        skip_active=skip_active,
                        active_script_json=native_script_file,
                        verify_screenshot_dir=verify_screenshots,
                        verify_tag=f"{label_slug}__game",
                        alignment_dir=alignment / f"{label_slug}__game" if alignment else None,
                    )
                    results.append(_build_engine_result("Official Game.exe (Win32)", label, raw_game))

                sys.stderr.write(f"[Windows Live] EasyWolf Hardware on {label} ({iterations} iters)...\n")
                raw_hw = measure_live_powershell(
                    live_ew_bin,
                    live_game_path,
                    is_wolf_desktop=True,
                    iterations=iterations,
                    idle_seconds=idle_seconds,
                    active_seconds=active_seconds,
                    restore_saves=stage_root is not None,
                    skip_active=skip_active,
                    active_script_json=desktop_script_file,
                    verify_screenshot_dir=verify_screenshots,
                    verify_tag=f"{label_slug}__hw",
                    alignment_dir=alignment / f"{label_slug}__hw" if alignment else None,
                )

                sys.stderr.write(f"[Windows Live] EasyWolf Software on {label} ({iterations} iters)...\n")
                raw_sw = measure_live_powershell(
                    live_ew_bin,
                    live_game_path,
                    is_wolf_desktop=True,
                    extra_args="--renderer software",
                    iterations=iterations,
                    idle_seconds=idle_seconds,
                    active_seconds=active_seconds,
                    restore_saves=stage_root is not None,
                    skip_active=skip_active,
                    active_script_json=desktop_script_file,
                    verify_screenshot_dir=verify_screenshots,
                    verify_tag=f"{label_slug}__sw",
                    alignment_dir=alignment / f"{label_slug}__sw" if alignment else None,
                )

                # Real EasyWolf save parse measurement if a SaveData*.sav exists
                save_candidate: Optional[Path] = None
                if idx == 0 and v2_save:
                    save_candidate = v2_save
                elif idx == 1 and v3_save:
                    save_candidate = v3_save
                else:
                    save_candidates = sorted(
                        (
                            p
                            for p in (game_path / "Save").glob("SaveData[0-9][0-9].sav")
                            if p.name != "SaveData99.sav"
                        ),
                        key=lambda p: p.stat().st_mtime,
                        reverse=True,
                    )
                    if save_candidates:
                        save_candidate = save_candidates[0]

                save_samples: List[float] = []
                if save_candidate and save_candidate.exists():
                    save_samples, save_bytes = measure_save_throughput_live(save_candidate, iterations=30)
                    if save_samples:
                        save_results.append(
                            {
                                "target_game": label,
                                "save_file": save_candidate.name,
                                "size_bytes": save_bytes,
                                "iterations": len(save_samples),
                                "parse_ms": asdict(MetricDistribution.from_samples(save_samples)),
                            }
                        )

                results.append(_build_engine_result("EasyWolf (wolf-desktop Hardware)", label, raw_hw, save_samples))
                results.append(_build_engine_result("EasyWolf (wolf-desktop Software)", label, raw_sw, save_samples))

                if run_headless:
                    sys.stderr.write(f"[Headless Bench] {label} ({headless_ticks} ticks)...\n")
                    hb = measure_headless_bench(label, game_path, ticks=headless_ticks)
                    if hb:
                        headless_results.append(hb)
        finally:
            if stage_root and stage_root.exists():
                shutil.rmtree(stage_root, ignore_errors=True)

    meta = query_host_metadata(wolf_desktop_bin if can_run_live else None)
    meta.update(
        {
            "iterations": iterations,
            "idle_seconds": idle_seconds,
            "active_seconds": 0.0 if skip_active else active_seconds,
            "dry_run": not can_run_live,
        }
    )

    return {
        "metadata": meta,
        "benchmarks": [asdict(r) for r in results],
        "headless": headless_results,
        "saves": save_results,
    }


def _fmt_dist(dist: Optional[Dict[str, Any]], unit: str) -> str:
    if not dist or not dist.get("samples"):
        return "—"
    return f"{dist['mean']:.1f} &plusmn; {dist['stddev']:.1f} {unit}"


def format_markdown(bench_data: Dict[str, Any]) -> str:
    """Formats verified benchmark results into GitHub Flavored Markdown tables."""
    lines: List[str] = []
    lines.append("# Empirical Benchmark Summary Report")
    lines.append("")
    meta = bench_data.get("metadata", {})
    lines.append(f"- **Host Platform:** {meta.get('platform')}")
    if meta.get("git_commit"):
        lines.append(f"- **Commit:** `{meta['git_commit']}`")
    if meta.get("rustc_version"):
        lines.append(f"- **Compiler:** `{meta['rustc_version']}`")
    lines.append(
        f"- **Sample Size:** {meta.get('iterations')} iterations "
        f"(idle {meta.get('idle_seconds', 0)} s, active {meta.get('active_seconds', 0)} s; Mean &plusmn; &sigma;)"
    )
    lines.append(
        f"- **Execution Mode:** {'Dry Run / Synthetic Model' if meta.get('dry_run') else 'Bare-Metal Windows Live Execution'}"
    )
    lines.append("")
    lines.append("| Baseline Target | Performance Metric | Official `Game.exe` (Win32) | EasyWolf (Hardware) | EasyWolf (Software) |")
    lines.append("| :--- | :--- | :--- | :--- | :--- |")

    by_game: Dict[str, Dict[str, Any]] = {}
    for b in bench_data.get("benchmarks", []):
        by_game.setdefault(b["target_game"], {})[b["engine_name"]] = b

    for game, engines in by_game.items():
        g_exe = engines.get("Official Game.exe (Win32)")
        e_hw = engines.get("EasyWolf (wolf-desktop Hardware)")
        e_sw = engines.get("EasyWolf (wolf-desktop Software)")
        if not e_hw:
            continue

        def row(metric: str, g_val: str, hw_val: str, sw_val: str) -> None:
            lines.append(f"| **{game}** | **{metric}** | {g_val} | {hw_val} | {sw_val} |")

        row(
            "Cold Startup (TTI)",
            _fmt_dist(g_exe.get("startup_ms") if g_exe else None, "ms"),
            _fmt_dist(e_hw.get("startup_ms"), "ms"),
            _fmt_dist(e_sw.get("startup_ms") if e_sw else None, "ms"),
        )
        row(
            "Idle CPU (1 core = 100%)",
            _fmt_dist(g_exe.get("idle_cpu_pct") if g_exe else None, "%"),
            _fmt_dist(e_hw.get("idle_cpu_pct"), "%"),
            _fmt_dist(e_sw.get("idle_cpu_pct") if e_sw else None, "%"),
        )
        row(
            "Active Gameplay CPU",
            _fmt_dist(g_exe.get("active_cpu_pct") if g_exe else None, "%"),
            _fmt_dist(e_hw.get("active_cpu_pct"), "%"),
            _fmt_dist(e_sw.get("active_cpu_pct") if e_sw else None, "%"),
        )
        row(
            "Idle Working Set (RAM)",
            _fmt_dist(g_exe.get("idle_memory_mib") if g_exe else None, "MiB"),
            _fmt_dist(e_hw.get("idle_memory_mib"), "MiB"),
            _fmt_dist(e_sw.get("idle_memory_mib") if e_sw else None, "MiB"),
        )
        row(
            "Active Working Set (RAM)",
            _fmt_dist(g_exe.get("active_memory_mib") if g_exe else None, "MiB"),
            _fmt_dist(e_hw.get("active_memory_mib"), "MiB"),
            _fmt_dist(e_sw.get("active_memory_mib") if e_sw else None, "MiB"),
        )
        row(
            "Peak Working Set (RAM)",
            _fmt_dist(g_exe.get("peak_memory_mib") if g_exe else None, "MiB"),
            _fmt_dist(e_hw.get("peak_memory_mib"), "MiB"),
            _fmt_dist(e_sw.get("peak_memory_mib") if e_sw else None, "MiB"),
        )
        row(
            "Active VRAM (Dedicated)",
            _fmt_dist(g_exe.get("active_vram_mib") if g_exe else None, "MiB"),
            _fmt_dist(e_hw.get("active_vram_mib"), "MiB"),
            _fmt_dist(e_sw.get("active_vram_mib") if e_sw else None, "MiB"),
        )
        row(
            "GDI / USER Handles",
            f"{g_exe['gdi_handles']} GDI / {g_exe.get('user_handles', 0)} USER" if g_exe else "—",
            f"{e_hw['gdi_handles']} GDI / {e_hw.get('user_handles', 0)} USER",
            f"{e_sw['gdi_handles']} GDI / {e_sw.get('user_handles', 0)} USER" if e_sw else "—",
        )
        if e_hw.get("pacing"):
            hw_p = e_hw["pacing"]
            sw_p = e_sw.get("pacing") if e_sw else None
            row(
                "Present Jitter P99",
                "— *(not instrumented)*",
                f"{hw_p['jitter_ms']['p99']:.2f} ms",
                f"{sw_p['jitter_ms']['p99']:.2f} ms" if sw_p else "—",
            )
            if hw_p.get("input_latency_ms"):
                row(
                    "Input-to-Present P50 / P99",
                    "— *(not instrumented)*",
                    f"{hw_p['input_latency_ms']['median']:.2f} / {hw_p['input_latency_ms']['p99']:.2f} ms",
                    (
                        f"{sw_p['input_latency_ms']['median']:.2f} / {sw_p['input_latency_ms']['p99']:.2f} ms"
                        if sw_p and sw_p.get("input_latency_ms")
                        else "—"
                    ),
                )

    return "\n".join(lines)


def parse_target_spec(spec: str) -> Tuple[str, Path]:
    if "=" not in spec:
        p = Path(spec)
        return (p.name, p)
    label, raw_path = spec.split("=", 1)
    return (label.strip(), Path(raw_path.strip()))


def parse_args(args: Optional[List[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Empirical Windows Benchmarking Harness for EasyWolf vs Game.exe")
    parser.add_argument(
        "--target",
        action="append",
        default=[],
        help="Named game target in the form 'Display Label=path/to/game' (repeatable)",
    )
    parser.add_argument("--v2-game", type=Path, default=None, help="Path to WOLF RPG v2.x game directory")
    parser.add_argument("--v3-game", type=Path, default=None, help="Path to WOLF RPG v3.x game directory")
    parser.add_argument("--v2-save", type=Path, default=None, help="Path to WOLF RPG v2.x save file")
    parser.add_argument("--v3-save", type=Path, default=None, help="Path to WOLF RPG v3.x save file")
    parser.add_argument("--game-exe", type=Path, default=None, help="Path to official Game.exe")
    parser.add_argument("--wolf-desktop", type=Path, default=None, help="Path to wolf-desktop.exe")
    parser.add_argument("--iterations", type=int, default=5, help="Number of benchmark iterations (default: 5)")
    parser.add_argument("--idle-seconds", type=float, default=3.0, help="Idle measurement window in seconds")
    parser.add_argument("--active-seconds", type=float, default=8.0, help="Active scripted gameplay window in seconds")
    parser.add_argument("--skip-active", action="store_true", help="Skip scripted active gameplay phase")
    parser.add_argument("--headless", action="store_true", help="Also run headless target/release/bench on each target")
    parser.add_argument("--headless-ticks", type=int, default=600, help="Ticks for headless bench (default: 600)")
    parser.add_argument("--no-stage", action="store_true", help="Do not stage files to native Windows NTFS temp")
    parser.add_argument(
        "--active-script",
        action="append",
        default=[],
        help="Optional per-target gameplay script 'Display Label=path.(json|ewbug.zip)[|prelude_tokens[|native_prelude_tokens]]' (repeatable)",
    )
    parser.add_argument(
        "--verify-screenshots",
        type=Path,
        default=None,
        help="Optional directory for one window picture per run and engine, taken after sampling has ended",
    )
    parser.add_argument(
        "--alignment",
        type=Path,
        default=None,
        help="Not a measurement: replay each script and save a window picture every 500 ms into this directory",
    )
    parser.add_argument("--output", type=Path, default=None, help="Path to save output JSON benchmark results")
    parser.add_argument("--format", choices=["json", "markdown"], default="markdown", help="Output display format")
    parser.add_argument("--dry-run", action="store_true", help="Execute synthetic / mock run without spawning processes")
    return parser.parse_args(args)


def main() -> None:
    args = parse_args()
    targets = [parse_target_spec(spec) for spec in args.target] if args.target else None
    active_scripts = dict(parse_active_script_spec(spec) for spec in args.active_script) if args.active_script else None
    data = run_benchmarks(
        v2_game=args.v2_game,
        v3_game=args.v3_game,
        game_exe=args.game_exe,
        wolf_desktop=args.wolf_desktop,
        iterations=args.iterations,
        dry_run=args.dry_run,
        v2_save=args.v2_save,
        v3_save=args.v3_save,
        targets=targets,
        idle_seconds=args.idle_seconds,
        active_seconds=args.active_seconds,
        skip_active=args.skip_active,
        run_headless=args.headless,
        headless_ticks=args.headless_ticks,
        no_stage=args.no_stage,
        active_scripts=active_scripts,
        verify_screenshots=args.verify_screenshots,
        alignment=args.alignment,
    )

    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with open(args.output, "w", encoding="utf-8") as f:
            json.dump(data, f, indent=2)
        sys.stderr.write(f"Benchmark results written to {args.output}\n")

    if args.format == "json":
        print(json.dumps(data, indent=2))
    else:
        print(format_markdown(data))


if __name__ == "__main__":
    main()
