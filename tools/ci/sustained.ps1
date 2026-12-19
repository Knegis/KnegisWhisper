# Windows synthetic workload. Keep test profiles, devices, clipboard, and
# evidence separate from every running instance of the desktop application.
[CmdletBinding()]
param(
    [ValidateRange(3601, 10800)][int]$Seconds = 7200,
    [switch]$Realtime,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'desktop-test-binary.ps1')
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
Push-Location -LiteralPath $root
try {
    $revision = git rev-parse HEAD
    if ($LASTEXITCODE) { throw 'Cannot identify the candidate revision.' }
    $dirty = [bool](git status --porcelain)
    $source = Get-DesktopTestBinary -Offline:$Offline
    $stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
    $dir = Join-Path $root "target\ci-evidence\sustained\$stamp"
    [void][System.IO.Directory]::CreateDirectory($dir)
    # Copy the exact binary so another local build cannot affect this run.
    $exe = Join-Path $dir 'workload.exe'
    Copy-Item -LiteralPath $source -Destination $exe
    $digest = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    if ((git rev-parse HEAD) -ne $revision -or (git status --porcelain)) { $dirty = $true }
    # This is a separate production WebSocket client run. A scripted
    # recording clock alone cannot prove transport rotation.
    $socketTest = 'openai_socket::tests::sustained_loopback_rotation'
    $socketArgs = @('test', '--quiet', '--profile', 'ci', '--color', 'never', '--locked',
        '-p', 'kw-meeting-core', '--lib')
    if ($Offline) { $socketArgs += '--offline' }
    $socketArgs += @($socketTest, '--', '--ignored', '--exact', '--nocapture')
    $socketResult = @(& cargo @socketArgs)
    $socketExit = $LASTEXITCODE
    $socketResult | Set-Content -LiteralPath (Join-Path $dir 'loopback.txt') -Encoding UTF8
    $socketMarker = @($socketResult | Where-Object { $_ -match 'KW_LOOPBACK ' })
    if ($socketExit -ne 0 -or $socketMarker.Count -ne 1 -or
        !($socketResult -match 'test result: ok\. 1 passed; 0 failed')) {
        throw 'Missing successful loopback transport rotation. Inspect loopback.txt.'
    }
    $rotation = ($socketMarker[0] -replace '^.*KW_LOOPBACK ', '') | ConvertFrom-Json
    if ($rotation.reconnects -ne 1 -or $rotation.gaps -ne 0 -or $rotation.seconds -ne 3900 -or
        $rotation.samples.Count -ne 2 -or $rotation.samples[0] -ne 93600000 -or $rotation.samples[1] -ne 93600000) {
        throw 'Unexpected loopback transport coverage.'
    }
    Write-Output ("Verified loopback WebSocket transfer: " + ($rotation | ConvertTo-Json -Compress))
    $info = [System.Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $exe
    $info.WorkingDirectory = Join-Path $root 'apps\desktop\src-tauri'
    $info.Arguments = 'meeting::runtime_harness::sustained::sustained_workflows --exact --ignored --nocapture --test-threads=1'
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.EnvironmentVariables['KW_SOAK_SECONDS'] = [string]$Seconds
    $info.EnvironmentVariables['KW_SOAK_REALTIME'] = [string][int]$Realtime.IsPresent
    $limit = 360 + $Seconds * [int]$Realtime.IsPresent
    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    Write-Output "Running $Seconds simulated seconds (wall pacing $Realtime) from $revision in target\ci-evidence\sustained\$stamp"
    $process = [System.Diagnostics.Process]::Start($info)
    $peaks = @{privateBytes = 0; workingSetBytes = 0; handles = 0; threads = 0}
    $events = [System.Collections.Generic.List[object]]::new()
    $lines = [System.Collections.Generic.List[string]]::new()
    $samples = 0
    try {
        $errors = $process.StandardError.ReadToEndAsync()
        $next = $process.StandardOutput.ReadLineAsync()
        while ($true) {
            if ($timer.Elapsed.TotalSeconds -gt $limit) {
                if (!$process.HasExited) { $process.Kill() }
                throw 'Workload timed out.'
            }
            $ready = $next.Wait(200)
            $process.Refresh()
            if (!$process.HasExited) {
                try {
                    $sample = [ordered]@{
                        privateBytes = $process.PrivateMemorySize64
                        workingSetBytes = $process.WorkingSet64
                        handles = $process.HandleCount
                        threads = $process.Threads.Count
                    }
                    $samples++
                    foreach ($key in @($peaks.Keys)) {
                        $peaks[$key] = [Math]::Max([long]$peaks[$key], [long]$sample[$key])
                    }
                } catch {
                    if (!$process.HasExited) { throw }
                }
            }
            if (!$ready) { continue }
            $line = $next.Result
            if ($null -eq $line) { break }
            $lines.Add($line)
            if ($line -match 'KW_PROFILE (\{.+\})') {
                $marker = $Matches[1] | ConvertFrom-Json
                $events.Add([ordered]@{
                    timeMs = $timer.ElapsedMilliseconds
                    counters = $sample
                    result = $marker
                })
                Write-Output "$($marker.phase) $($marker.elapsedSeconds) s, $($sample.privateBytes) bytes, $($sample.handles) handles, $($sample.threads) threads"
            }
            $next = $process.StandardOutput.ReadLineAsync()
        }
        if (!$process.WaitForExit(5000)) { throw 'Child process did not exit after closing stdout.' }
        $exit = $process.ExitCode
        if ($exit -ne 0 -or !($lines -match 'test result: ok\. 1 passed; 0 failed')) {
            throw "Workload failed (exit $exit). $($errors.Result)"
        }
    } finally {
        if (!$process.HasExited) { $process.Kill() }
        $process.Dispose()
    }
    $steady = @($events | Where-Object { $_.result.phase -eq 'recording' })
    $warm = @($events | Where-Object { $_.result.phase -eq 'warm' })
    $verified = @($events | Where-Object { $_.result.phase -eq 'verified' })
    $released = @($events | Where-Object { $_.result.phase -eq 'released' })
    if ($warm.Count -ne 1 -or $steady.Count -lt 12 -or $verified.Count -ne 1 -or $released.Count -ne 1 -or
        $verified[0].result.seconds -ne $Seconds -or
        $verified[0].result.queueGaps -ne 0 -or !$released[0].result.exitRecovery -or
        $verified[0].result.paceMs -ne (1000 * [int]$Realtime.IsPresent) -or
        ($Realtime -and $timer.Elapsed.TotalSeconds -lt $Seconds)) {
        throw 'Missing continuity, resource or recovery evidence.'
    }
    # Allow allocator warm-up and a small number of transient SQL workers.
    # These are generous leak guards, not release performance baselines.
    $guard = @{privateBytes = 32MB; handles = 32; threads = 8}
    $growth = @{}
    $failures = @()
    foreach ($key in $guard.Keys) {
        $growth[$key] = $steady[-1].counters[$key] - $steady[1].counters[$key]
        if ($growth[$key] -gt $guard[$key] -or
            ($released[0].counters[$key] - $warm[0].counters[$key]) -gt $guard[$key]) {
            $failures += $key
        }
    }
    $report = [ordered]@{
        runUtc = $stamp; revision = $revision; dirtyAtBuild = $dirty; sha256 = $digest
        os = [Environment]::OSVersion.VersionString; processor = $env:PROCESSOR_IDENTIFIER
        profile = 'ci'; synthetic = $true; wallPaced = $Realtime.IsPresent
        loopbackTransport = $rotation
        seconds = $Seconds; elapsedMs = $timer.ElapsedMilliseconds
        samples = $samples; samplePeaks = $peaks; steadyGrowth = $growth
        guard = $guard; violations = $failures; markers = $events
    }
    $report | ConvertTo-Json -Depth 7 | Set-Content -LiteralPath (Join-Path $dir 'result.json') -Encoding UTF8
    Write-Output ($report.samplePeaks | ConvertTo-Json -Compress)
    Write-Output ($verified[0].result | ConvertTo-Json -Compress)
    if ($failures.Count) { throw "Resource growth exceeded guard for $failures" }
} finally {
    Pop-Location
}
