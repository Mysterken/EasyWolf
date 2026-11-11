# tools/benchmark_runner.ps1
# Bare-metal Windows process benchmark runner for EASYWolf and Game.exe
param(
    [Parameter(Mandatory = $true)][string]$ExePath,
    [Parameter(Mandatory = $true)][string]$WorkingDir,
    [string]$Arguments = "",
    [int]$Iterations = 3
)

$ErrorActionPreference = "Stop"

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class WinApi {
    [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    public static bool HasVisibleWindow(uint pid) {
        bool found = false;
        EnumWindows((h, l) => {
            uint p;
            GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) { found = true; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
"@

$results = @()

for ($i = 0; $i -lt $Iterations; $i++) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $pinfo = New-Object System.Diagnostics.ProcessStartInfo
    $pinfo.FileName = $ExePath
    $pinfo.WorkingDirectory = $WorkingDir
    $pinfo.Arguments = $Arguments
    $pinfo.UseShellExecute = $false
    $proc = [System.Diagnostics.Process]::Start($pinfo)
    $tti = -1.0
    while ($sw.ElapsedMilliseconds -lt 6000) {
        if ([WinApi]::HasVisibleWindow($proc.Id)) {
            $tti = $sw.Elapsed.TotalMilliseconds
            break
        }
        Start-Sleep -Milliseconds 10
    }
    # Wait for process to settle and initialize resources
    Start-Sleep -Milliseconds 1500
    $proc.Refresh()
    $gdi = [WinApi]::GetGuiResources($proc.Handle, 0)
    $user = [WinApi]::GetGuiResources($proc.Handle, 1)
    $ws = [math]::Round($proc.WorkingSet64 / 1MB, 2)
    $pm = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
    Stop-Process -Id $proc.Id -Force
    $null = $proc.WaitForExit(1000)
    $results += [PSCustomObject]@{
        TTI = [math]::Round($tti, 1)
        GDI = $gdi
        USER = $user
        WS = $ws
        PM = $pm
    }
    Start-Sleep -Milliseconds 300
}

Write-Output "###JSON_START###"
$results | ConvertTo-Json
Write-Output "###JSON_END###"
