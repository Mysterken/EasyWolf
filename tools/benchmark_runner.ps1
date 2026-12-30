# Bare-metal Windows process benchmark runner for EasyWolf and Game.exe
# Measures cold startup (TTI), idle window metrics, and optional scripted active
# gameplay metrics (CPU%, Working Set, Private Commit, Peak Working Set, GDI/USER
# handles, and Windows PDH GPU utilization / dedicated VRAM).
param(
    [Parameter(Mandatory = $true)][string]$ExePath,
    [Parameter(Mandatory = $true)][string]$WorkingDir,
    [string]$Arguments = "",
    [int]$Iterations = 3,
    [double]$SettleSeconds = 2.5,
    [double]$IdleSeconds = 3.0,
    [double]$ActiveSeconds = 8.0,
    [switch]$SkipActive,
    [string]$PacingLogPrefix = "",
    [string]$ActiveScriptJson = "",
    [string]$VerifyScreenshotDir = "",
    [string]$VerifyTag = "",
    [string]$GameDir = "",
    [string]$AlignmentDir = "",
    [int]$AlignmentIntervalMs = 500
)

$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Text;
using System.Runtime.InteropServices;

public static class WinBenchApi {
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [DllImport("user32.dll", SetLastError = true)] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);

    public delegate bool EnumProc(IntPtr h, IntPtr l);

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public static IntPtr FindVisibleWindow(uint pid) {
        IntPtr best = IntPtr.Zero;
        int bestArea = -1;
        EnumWindows((h, l) => {
            uint p;
            GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) {
                RECT r;
                if (GetWindowRect(h, out r)) {
                    int w = r.Right - r.Left;
                    int ht = r.Bottom - r.Top;
                    int area = w * ht;
                    if (w >= 160 && ht >= 120 && area > bestArea) {
                        bestArea = area;
                        best = h;
                    }
                }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }

    public static string GetTitle(IntPtr hWnd) {
        if (hWnd == IntPtr.Zero) return "";
        var sb = new StringBuilder(256);
        GetWindowText(hWnd, sb, 256);
        return sb.ToString();
    }

    public static bool FocusWindow(IntPtr hWnd) {
        if (hWnd == IntPtr.Zero) return false;
        IntPtr fg = GetForegroundWindow();
        if (fg == hWnd) return true;
        uint curThread = GetCurrentThreadId();
        uint fgPid;
        uint fgThread = fg != IntPtr.Zero ? GetWindowThreadProcessId(fg, out fgPid) : 0;
        uint targetPid;
        uint targetThread = GetWindowThreadProcessId(hWnd, out targetPid);
        bool attachedFg = false;
        bool attachedTarget = false;
        try {
            if (fgThread != 0 && fgThread != curThread) {
                attachedFg = AttachThreadInput(curThread, fgThread, true);
            }
            if (targetThread != 0 && targetThread != curThread) {
                attachedTarget = AttachThreadInput(curThread, targetThread, true);
            }
            ShowWindow(hWnd, 9); // SW_RESTORE
            BringWindowToTop(hWnd);
            SetForegroundWindow(hWnd);
            if (GetForegroundWindow() != hWnd) {
                // Unlock foreground lock with a harmless Alt tap
                SendKey(0x12, 0x38, false, false);
                SendKey(0x12, 0x38, true, false);
                BringWindowToTop(hWnd);
                SetForegroundWindow(hWnd);
            }
        } finally {
            if (attachedTarget) AttachThreadInput(curThread, targetThread, false);
            if (attachedFg) AttachThreadInput(curThread, fgThread, false);
        }
        return GetForegroundWindow() == hWnd;
    }

    public const uint INPUT_KEYBOARD = 1;
    public const uint KEYEVENTF_EXTENDEDKEY = 0x0001;
    public const uint KEYEVENTF_KEYUP = 0x0002;

    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT {
        public uint type;
        public INPUTUNION u;
    }

    [StructLayout(LayoutKind.Explicit)]
    public struct INPUTUNION {
        [FieldOffset(0)] public MOUSEINPUT mi;
        [FieldOffset(0)] public KEYBDINPUT ki;
        [FieldOffset(0)] public HARDWAREINPUT hi;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT {
        public int dx;
        public int dy;
        public uint mouseData;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT {
        public ushort wVk;
        public ushort wScan;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct HARDWAREINPUT {
        public uint uMsg;
        public ushort wParamL;
        public ushort wParamH;
    }

    public static void SendKey(ushort vk, ushort scanCode, bool keyUp, bool extended) {
        INPUT[] inputs = new INPUT[1];
        inputs[0].type = INPUT_KEYBOARD;
        inputs[0].u.ki.wVk = vk;
        inputs[0].u.ki.wScan = scanCode;
        uint flags = 0;
        if (extended) flags |= KEYEVENTF_EXTENDEDKEY;
        if (keyUp) flags |= KEYEVENTF_KEYUP;
        inputs[0].u.ki.dwFlags = flags;
        SendInput(1, inputs, Marshal.SizeOf(typeof(INPUT)));
    }
}
"@

# Window rectangles and screen pictures must be in the same units on a scaled display.
[WinBenchApi]::SetProcessDPIAware() | Out-Null

function Get-ProcessGpuSample {
    param([int]$ProcessId)
    $vramMiB = $null
    $gpuPct = $null
    $paths = @(
        "\GPU Process Memory(pid_${ProcessId}_*)\Dedicated Usage",
        "\GPU Engine(pid_${ProcessId}_*)\Utilization Percentage"
    )
    try {
        $samples = (Get-Counter -Counter $paths -ErrorAction SilentlyContinue).CounterSamples
        if ($samples) {
            $memSamples = $samples | Where-Object { $_.Path -like "*\dedicated usage" }
            if ($memSamples) {
                $sumBytes = ($memSamples | Measure-Object -Property CookedValue -Sum).Sum
                $vramMiB = [math]::Round($sumBytes / 1MB, 2)
            }
            $engSamples = $samples | Where-Object { $_.Path -like "*\utilization percentage" }
            if ($engSamples) {
                $maxPct = ($engSamples | Measure-Object -Property CookedValue -Maximum).Maximum
                $gpuPct = [math]::Round($maxPct, 2)
            }
        }
    } catch { }
    return @{ VramMiB = $vramMiB; GpuPct = $gpuPct }
}

. (Join-Path $PSScriptRoot "paced_sampler.ps1")

function Send-KeyPulse {
    param([uint16]$Vk, [uint16]$Scan, [int]$HoldMs = 80, [bool]$Extended = $false)
    [WinBenchApi]::SendKey($Vk, $Scan, $false, $Extended)
    Start-Sleep -Milliseconds $HoldMs
    [WinBenchApi]::SendKey($Vk, $Scan, $true, $Extended)
}

function Save-WindowScreenshot {
    param([IntPtr]$Hwnd, [string]$OutPath)
    if ($Hwnd -eq [IntPtr]::Zero -or $OutPath -eq "") { return }
    $rect = New-Object WinBenchApi+RECT
    if (-not [WinBenchApi]::GetWindowRect($Hwnd, [ref]$rect)) { return }
    $w = [math]::Max(1, $rect.Right - $rect.Left)
    $h = [math]::Max(1, $rect.Bottom - $rect.Top)
    $bmp = New-Object System.Drawing.Bitmap($w, $h)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    # What is on screen, not PrintWindow: that call crops windows drawn through GDI.
    try {
        $g.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bmp.Size)
    } finally {
        $g.Dispose()
    }
    $dir = Split-Path -Parent $OutPath
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

# Virtual-key + hardware scan code pairs:
# Enter=(0x0D,0x1C), Z=(0x5A,0x2C), X=(0x58,0x2D),
# Up=(0x26,0x48), Left=(0x25,0x4B), Right=(0x27,0x4D), Down=(0x28,0x50)
$results = @()

# Every run starts from the same save files: a game may rewrite them while it plays.
$saveDir = ""
$savePristine = ""
if ($GameDir -ne "" -and (Test-Path (Join-Path $GameDir "Save"))) {
    $saveDir = Join-Path $GameDir "Save"
    $savePristine = Join-Path ([System.IO.Path]::GetTempPath()) "easywolf-bench-save-$PID"
    Copy-Item -Recurse -Force $saveDir $savePristine
}

for ($i = 0; $i -lt $Iterations; $i++) {
    # Reset WOLF RPG crash-sentinel (Start=1 -> Start=0) before each Game.exe iteration
    $gameIni = Join-Path $WorkingDir "Game.ini"
    if ($PacingLogPrefix -eq "" -and (Test-Path $gameIni)) {
        $iniBytes = [System.IO.File]::ReadAllBytes($gameIni)
        $enc = [System.Text.Encoding]::GetEncoding(932)
        $iniText = $enc.GetString($iniBytes) -replace "(?im)^Start\s*=.*$", "Start=0"
        [System.IO.File]::WriteAllBytes($gameIni, $enc.GetBytes($iniText))
    }
    if ($savePristine -ne "") {
        Remove-Item -Recurse -Force $saveDir
        Copy-Item -Recurse -Force $savePristine $saveDir
    }
    $iterArgs = $Arguments
    $pacingPath = $null
    if ($PacingLogPrefix -ne "") {
        $pacingPath = "${PacingLogPrefix}_iter${i}.csv"
        if (Test-Path $pacingPath) { Remove-Item -Force $pacingPath }
        $summaryPath = "${pacingPath}.summary.txt"
        if (Test-Path $summaryPath) { Remove-Item -Force $summaryPath }
        if ($iterArgs -ne "") {
            $iterArgs = "$iterArgs --pacing-log `"$pacingPath`""
        } else {
            $iterArgs = "--pacing-log `"$pacingPath`""
        }
    }

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $pinfo = New-Object System.Diagnostics.ProcessStartInfo
    $pinfo.FileName = $ExePath
    $pinfo.WorkingDirectory = $WorkingDir
    $pinfo.Arguments = $iterArgs
    $pinfo.UseShellExecute = $false
    $proc = [System.Diagnostics.Process]::Start($pinfo)

    $tti = -1.0
    $hwnd = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt 15000) {
        if ($proc.HasExited) { break }
        $hwnd = [WinBenchApi]::FindVisibleWindow([uint32]$proc.Id)
        if ($hwnd -ne [IntPtr]::Zero) {
            $tti = $sw.Elapsed.TotalMilliseconds
            break
        }
        Start-Sleep -Milliseconds 10
    }

    # Phase 0: Settle after first visible game window (wait past Game.exe loading spinner if shown)
    Start-Sleep -Milliseconds ([int]($SettleSeconds * 1000))
    $extraWait = 0
    while (-not $proc.HasExited -and $extraWait -lt 6000) {
        $hwnd2 = [WinBenchApi]::FindVisibleWindow([uint32]$proc.Id)
        if ($hwnd2 -ne [IntPtr]::Zero) { $hwnd = $hwnd2 }
        $curTitle = [WinBenchApi]::GetTitle($hwnd)
        if ($curTitle -notmatch "Starting up|initializing|起動中") { break }
        Start-Sleep -Milliseconds 250
        $extraWait += 250
    }
    $winTitle = [WinBenchApi]::GetTitle($hwnd)
    # Every engine draws at the same place, wholly on screen (same size, same z-order).
    if ($hwnd -ne [IntPtr]::Zero) {
        [WinBenchApi]::SetWindowPos($hwnd, [IntPtr]::Zero, 100, 100, 0, 0, 0x0001 -bor 0x0004 -bor 0x0010) | Out-Null
    }

    $idleCpuPct = $null
    $idleWs = $null
    $idlePm = $null
    $idleGdi = 0
    $idleUser = 0
    $idleVram = $null
    $idleGpuPct = $null

    $activeCpuPct = $null
    $activeWs = $null
    $activePm = $null
    $peakWs = $null
    $activeGdi = 0
    $activeUser = 0
    $activeVram = $null
    $activeGpuPct = $null
    $focused = $false
    $focusedAtEnd = $false
    $activeStartMs = $null
    $activeEndMs = $null

    if (-not $proc.HasExited) {
        # Phase 1: Idle title-screen window
        $proc.Refresh()
        $cpu0 = $proc.TotalProcessorTime.TotalMilliseconds
        $t0 = [System.Diagnostics.Stopwatch]::StartNew()
        Start-Sleep -Milliseconds ([int]($IdleSeconds * 1000))
        $t0.Stop()
        if (-not $proc.HasExited) {
            $proc.Refresh()
            $cpu1 = $proc.TotalProcessorTime.TotalMilliseconds
            $wallMs = [math]::Max(1.0, $t0.Elapsed.TotalMilliseconds)
            $idleCpuPct = [math]::Round((($cpu1 - $cpu0) / $wallMs) * 100.0, 2)
            $idleWs = [math]::Round($proc.WorkingSet64 / 1MB, 2)
            $idlePm = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
            $peakWs = [math]::Round($proc.PeakWorkingSet64 / 1MB, 2)
            $idleGdi = [int][WinBenchApi]::GetGuiResources($proc.Handle, 0)
            $idleUser = [int][WinBenchApi]::GetGuiResources($proc.Handle, 1)
            $idleGpu = Get-ProcessGpuSample -ProcessId $proc.Id
            $idleVram = $idleGpu.VramMiB
            $idleGpuPct = $idleGpu.GpuPct
        }

        # Phase 2: Active scripted gameplay window
        if (-not $SkipActive -and -not $proc.HasExited -and $ActiveSeconds -gt 0) {
            if ($hwnd -eq [IntPtr]::Zero) {
                $hwnd = [WinBenchApi]::FindVisibleWindow([uint32]$proc.Id)
            }
            if ($hwnd -ne [IntPtr]::Zero) {
                $focused = [WinBenchApi]::FocusWindow($hwnd)
                Start-Sleep -Milliseconds 150
            }

            $activeScript = $null
            if ($ActiveScriptJson -ne "" -and (Test-Path $ActiveScriptJson)) {
                $activeScript = Get-Content $ActiveScriptJson -Raw | ConvertFrom-Json
                if ($activeScript.prelude) {
                    foreach ($pStep in $activeScript.prelude) {
                        if ($proc.HasExited) { break }
                        if ($hwnd -ne [IntPtr]::Zero) {
                            [WinBenchApi]::FocusWindow($hwnd) | Out-Null
                        }
                        if ($pStep.vk) {
                            $hold = if ($pStep.hold_ms) { [int]$pStep.hold_ms } else { 80 }
                            $ext = [bool]$pStep.ext
                            Send-KeyPulse -Vk ([uint16]$pStep.vk) -Scan ([uint16]$pStep.scan) -HoldMs $hold -Extended $ext
                        }
                        $wait = if ($null -ne $pStep.wait_ms) { [int]$pStep.wait_ms } else { 350 }
                        if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
                    }
                }
            }

            $proc.Refresh()
            $acpu0 = $proc.TotalProcessorTime.TotalMilliseconds
            $activeStartMs = [math]::Round($sw.Elapsed.TotalMilliseconds, 0)
            # Graphics card use and video memory, once a second through the whole script. The
            # counters take about a second to read, so they are read beside the input replay.
            $gpuSampler = Start-PacedSampler -Read ${function:Get-ProcessGpuSample} -ReadArgs @($proc.Id) -IntervalMs 1000
            $at0 = [System.Diagnostics.Stopwatch]::StartNew()
            $activeDeadlineMs = [int]($ActiveSeconds * 1000)

            $wsSamples = @()

            if ($activeScript -and $activeScript.events -and $activeScript.events.Count -gt 0) {
                $evList = @($activeScript.events)
                $spanMs = if ($activeScript.span_ms -and [int]$activeScript.span_ms -gt 0) { [int]$activeScript.span_ms } else { 5000 }
                $heldKeys = @{}
                $cycle = 0
                $evIdx = 0
                $lastSampleMs = 0
                $nextShotMs = 0
                while ($at0.ElapsedMilliseconds -lt $activeDeadlineMs -and -not $proc.HasExited) {
                    $ev = $evList[$evIdx]
                    $targetMs = ($cycle * $spanMs) + [int]$ev.ms
                    if ($at0.ElapsedMilliseconds -ge $targetMs) {
                        foreach ($k in $ev.down) {
                            [WinBenchApi]::SendKey([uint16]$k.vk, [uint16]$k.scan, $false, [bool]$k.ext)
                            $heldKeys["$($k.vk):$($k.scan):$([bool]$k.ext)"] = $k
                        }
                        foreach ($k in $ev.up) {
                            [WinBenchApi]::SendKey([uint16]$k.vk, [uint16]$k.scan, $true, [bool]$k.ext)
                            $heldKeys.Remove("$($k.vk):$($k.scan):$([bool]$k.ext)")
                        }
                        $evIdx++
                        if ($evIdx -ge $evList.Count) {
                            foreach ($hk in @($heldKeys.Values)) {
                                [WinBenchApi]::SendKey([uint16]$hk.vk, [uint16]$hk.scan, $true, [bool]$hk.ext)
                            }
                            $heldKeys.Clear()
                            $evIdx = 0
                            $cycle++
                        }
                    } else {
                        Start-Sleep -Milliseconds 10
                    }
                    if ($AlignmentDir -ne "" -and $at0.ElapsedMilliseconds -ge $nextShotMs) {
                        Save-WindowScreenshot -Hwnd $hwnd -OutPath (Join-Path $AlignmentDir ("run{0}_t{1:D6}.png" -f $i, $nextShotMs))
                        $nextShotMs += $AlignmentIntervalMs
                    }
                    if (($at0.ElapsedMilliseconds - $lastSampleMs) -ge 250 -and -not $proc.HasExited) {
                        $proc.Refresh()
                        $wsSamples += ($proc.WorkingSet64 / 1MB)
                        $lastSampleMs = $at0.ElapsedMilliseconds
                    }
                }
                foreach ($hk in @($heldKeys.Values)) {
                    [WinBenchApi]::SendKey([uint16]$hk.vk, [uint16]$hk.scan, $true, [bool]$hk.ext)
                }
            } else {
                # Scripted real gameplay inputs:
                # 1) Enter/Z pulses to start New Game and advance opening text
                # 2) Directional walks (Right, Down, Left, Up) + Z interact
                # 3) Menu open/close (X) + cursor move + confirm
                $step = 0
                while ($at0.ElapsedMilliseconds -lt $activeDeadlineMs -and -not $proc.HasExited) {
                    switch ($step % 12) {
                        0 { Send-KeyPulse -Vk 0x0D -Scan 0x1C -HoldMs 80 }                    # Enter
                        1 { Send-KeyPulse -Vk 0x5A -Scan 0x2C -HoldMs 80 }                    # Z
                        2 { Send-KeyPulse -Vk 0x5A -Scan 0x2C -HoldMs 80 }                    # Z
                        3 { Send-KeyPulse -Vk 0x27 -Scan 0x4D -HoldMs 450 -Extended $true }   # Right
                        4 { Send-KeyPulse -Vk 0x28 -Scan 0x50 -HoldMs 450 -Extended $true }   # Down
                        5 { Send-KeyPulse -Vk 0x5A -Scan 0x2C -HoldMs 80 }                    # Z
                        6 { Send-KeyPulse -Vk 0x25 -Scan 0x4B -HoldMs 450 -Extended $true }   # Left
                        7 { Send-KeyPulse -Vk 0x26 -Scan 0x48 -HoldMs 450 -Extended $true }   # Up
                        8 { Send-KeyPulse -Vk 0x58 -Scan 0x2D -HoldMs 80 }                    # X
                        9 { Send-KeyPulse -Vk 0x28 -Scan 0x50 -HoldMs 120 -Extended $true }   # Down
                        10 { Send-KeyPulse -Vk 0x58 -Scan 0x2D -HoldMs 80 }                   # X
                        11 { Send-KeyPulse -Vk 0x5A -Scan 0x2C -HoldMs 80 }                   # Z
                    }
                    Start-Sleep -Milliseconds 120
                    if (-not $proc.HasExited) {
                        $proc.Refresh()
                        $wsSamples += ($proc.WorkingSet64 / 1MB)
                    }
                    $step++
                }
            }

            $at0.Stop()
            $activeEndMs = [math]::Round($sw.Elapsed.TotalMilliseconds, 0)
            $acpu1 = 0
            if (-not $proc.HasExited) {
                $proc.Refresh()
                $acpu1 = $proc.TotalProcessorTime.TotalMilliseconds
            }
            $gpuReadings = Stop-PacedSampler $gpuSampler
            if (-not $proc.HasExited) {
                $proc.Refresh()
                $awallMs = [math]::Max(1.0, $at0.Elapsed.TotalMilliseconds)
                $activeCpuPct = [math]::Round((($acpu1 - $acpu0) / $awallMs) * 100.0, 2)
                if ($wsSamples.Count -gt 0) {
                    $activeWs = [math]::Round(($wsSamples | Measure-Object -Average).Average, 2)
                } else {
                    $activeWs = [math]::Round($proc.WorkingSet64 / 1MB, 2)
                }
                $activePm = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
                $peakWs = [math]::Round($proc.PeakWorkingSet64 / 1MB, 2)
                $activeGdi = [int][WinBenchApi]::GetGuiResources($proc.Handle, 0)
                $activeUser = [int][WinBenchApi]::GetGuiResources($proc.Handle, 1)
                $vramSamples = @($gpuReadings | ForEach-Object { $_.VramMiB } | Where-Object { $null -ne $_ })
                $gpuSamples = @($gpuReadings | ForEach-Object { $_.GpuPct } | Where-Object { $null -ne $_ })
                if ($vramSamples.Count -gt 0) {
                    $activeVram = [math]::Round(($vramSamples | Measure-Object -Maximum).Maximum, 2)
                }
                if ($gpuSamples.Count -gt 0) {
                    $activeGpuPct = [math]::Round(($gpuSamples | Measure-Object -Average).Average, 2)
                }
            }
        }

        # The window picture comes after every sample, so it costs nothing that is measured.
        if (-not $proc.HasExited -and $hwnd -ne [IntPtr]::Zero) {
            $focusedAtEnd = [WinBenchApi]::GetForegroundWindow() -eq $hwnd
            if ($VerifyScreenshotDir -ne "") {
                $tag = if ($VerifyTag -ne "") { $VerifyTag } else { "bench" }
                Save-WindowScreenshot -Hwnd $hwnd -OutPath (Join-Path $VerifyScreenshotDir "${tag}_run${i}_end.png")
            }
        }

        # Graceful close first so wolf-desktop flushes its --pacing-log CSV & summary
        if (-not $proc.HasExited) {
            $null = $proc.CloseMainWindow()
            $exited = $proc.WaitForExit(2500)
            if (-not $exited -and -not $proc.HasExited) {
                Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
                $null = $proc.WaitForExit(1500)
            }
        }
    }

    $results += [PSCustomObject]@{
        TTI = [math]::Round($tti, 1)
        WindowTitle = $winTitle
        Focused = $focused
        FocusedAtEnd = $focusedAtEnd
        IdleCpuPct = $idleCpuPct
        IdleWS = $idleWs
        IdlePM = $idlePm
        IdleGDI = $idleGdi
        IdleUSER = $idleUser
        IdleVramMiB = $idleVram
        IdleGpuPct = $idleGpuPct
        ActiveCpuPct = $activeCpuPct
        ActiveWS = $activeWs
        ActivePM = $activePm
        PeakWS = $peakWs
        ActiveGDI = $activeGdi
        ActiveUSER = $activeUser
        ActiveVramMiB = $activeVram
        ActiveGpuPct = $activeGpuPct
        PacingCsv = $pacingPath
        ActiveStartMs = $activeStartMs
        ActiveEndMs = $activeEndMs
    }
    Start-Sleep -Milliseconds 400
}

if ($savePristine -ne "") { Remove-Item -Recurse -Force $savePristine }
Write-Output "###JSON_START###"
$results | ConvertTo-Json -Depth 4
Write-Output "###JSON_END###"
