# Takes a reading at a fixed rate on a thread of its own, so that a slow read (a PDH counter takes
# about a second) never delays what the calling script is timing. Dot-source it, then:
#   $sampler = Start-PacedSampler -Read ${function:Get-Something} -ReadArgs @($id) -IntervalMs 1000
#   ... the timed work ...
#   $readings = Stop-PacedSampler $sampler
# A read that outlasts its slot skips the slots it covered. A read still under way at the stop is
# waited for and dropped: it reaches past the work.

function Start-PacedSampler {
    param([scriptblock]$Read, [object[]]$ReadArgs = @(), [int]$IntervalMs = 1000)
    $stop = New-Object System.Threading.ManualResetEventSlim($false)
    $readings = [System.Collections.ArrayList]::Synchronized((New-Object System.Collections.ArrayList))
    $worker = [powershell]::Create()
    [void]$worker.AddScript({
            param($ReadText, $ReadArgs, $IntervalMs, $Stop, $Readings)
            $read = [scriptblock]::Create($ReadText)
            $clock = [System.Diagnostics.Stopwatch]::StartNew()
            $slot = 0
            while (-not $Stop.IsSet) {
                $reading = & $read @ReadArgs
                if ($Stop.IsSet) { break }
                [void]$Readings.Add($reading)
                $slot = [math]::Max($slot + 1, [math]::Ceiling($clock.Elapsed.TotalMilliseconds / $IntervalMs))
                $wait = [int][math]::Max(0, $slot * $IntervalMs - $clock.Elapsed.TotalMilliseconds)
                if ($Stop.Wait($wait)) { break }
            }
        })
    foreach ($argument in @($Read.ToString(), $ReadArgs, $IntervalMs, $stop, $readings)) {
        [void]$worker.AddArgument($argument)
    }
    return @{ Stop = $stop; Readings = $readings; Worker = $worker; Running = $worker.BeginInvoke() }
}

function Stop-PacedSampler {
    param($Sampler)
    $Sampler.Stop.Set()
    $null = $Sampler.Worker.EndInvoke($Sampler.Running)
    $Sampler.Worker.Dispose()
    $Sampler.Stop.Dispose()
    return , @($Sampler.Readings.ToArray())
}
