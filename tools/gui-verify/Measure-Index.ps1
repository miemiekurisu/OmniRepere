[CmdletBinding()]
param(
    [string[]]$Roots = @(
        'E:\Pictures',
        'Z:\Library\电影3\Paranormal Activity (2007)',
        'Y:\data1\complete\music'
    ),
    [string]$StagingRoot,
    [string]$OutDir,
    [int]$SampleMs = 500,
    [int]$StatusEverySamples = 4,
    [int]$TimeoutMinutes = 120,
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [switch]$ResetData,
    [switch]$ReuseRunning,
    [switch]$UseGui,
    [switch]$IndexTiming
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The staged CLI emits UTF-8. Pin the console decoder: inheriting a GBK
# console corrupts Chinese scan roots and the reconcile glyph, which would
# silently break both root preservation and completion detection.
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch { }
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if (-not $StagingRoot) {
    $StagingRoot = Join-Path $repo ("_tmp\staging\OmniRepere\" + $Configuration)
}
$StagingRoot = [System.IO.Path]::GetFullPath($StagingRoot)
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
if (-not $StagingRoot.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging root escaped _tmp: $StagingRoot"
}
$config = Join-Path $StagingRoot 'config.toml'
$ps = Join-Path $StagingRoot 'ps.exe'
$gui = Join-Path $StagingRoot 'OmniRepere.exe'
$daemon = Join-Path $StagingRoot 'personal-searchd.exe'
foreach ($path in @($config, $ps, $gui, $daemon)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "staging payload incomplete: $path (run Stage.ps1)"
    }
}
. (Join-Path $StagingRoot 'staging-env.ps1')

# The data root is part of the staged contract.  Stage.ps1 writes a portable
# relative `data` path so a copied staging tree keeps its own index; resolve it
# against the staging root (not the caller's working directory) before any
# ResetData operation.
$configText = [System.IO.File]::ReadAllText($config)
$dataDirMatch = [regex]::Match($configText, '(?m)^\s*data_dir\s*=\s*"([^"]+)"\s*$')
if (-not $dataDirMatch.Success) {
    throw "config.toml has no [data].data_dir string: $config"
}
$rawDataDir = $dataDirMatch.Groups[1].Value
$dataDir = if ([System.IO.Path]::IsPathRooted($rawDataDir)) {
    [System.IO.Path]::GetFullPath($rawDataDir)
}
else {
    [System.IO.Path]::GetFullPath((Join-Path $StagingRoot $rawDataDir))
}
if (-not $dataDir.StartsWith((Join-Path $repo '_tmp\staging') + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging data dir escaped _tmp/staging: $dataDir"
}

if (-not $OutDir) {
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
    $OutDir = Join-Path $repo "_tmp\bench-results\index-$stamp"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Get-StagingProcesses {
    $root = [regex]::Escape($StagingRoot)
    Get-CimInstance Win32_Process |
        Where-Object {
            $_.Name -in @('personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'OmniRepere.exe') -and
            (($_.ExecutablePath -and $_.ExecutablePath.StartsWith($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase)) -or
             ($_.CommandLine -and $_.CommandLine -match $root))
        }
}

function Stop-StagingProcesses {
    foreach ($name in @('OmniRepere.exe', 'personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'llama-server.exe')) {
        Get-CimInstance Win32_Process |
            Where-Object {
                $_.Name -eq $name -and
                (($_.ExecutablePath -and $_.ExecutablePath.StartsWith($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase)) -or
                 ($_.CommandLine -and $_.CommandLine -match [regex]::Escape($StagingRoot)))
            } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    }
    Start-Sleep -Milliseconds 700
}
# A staged CLI failure writes to stderr and exits non-zero.  With
# ErrorActionPreference Stop PowerShell promotes that stderr line into a
# terminating NativeCommandError, which aborts every failure-tolerant retry
# loop below: on a cold start the very first ping legitimately fails because
# the daemon is still booting.  Run the CLI under a tolerant preference and
# publish the exit code through $script:cliExit instead.
$script:cliExit = 0
function Invoke-PsCli {
    param(
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [switch]$ThrowOnFailure,
        [string]$FailureLabel
    )
    $priorPreference = $ErrorActionPreference
    $hadNative = Test-Path -LiteralPath 'variable:\PSNativeCommandUseErrorActionPreference'
    $priorNative = $null
    if ($hadNative) { $priorNative = Get-Variable -Name PSNativeCommandUseErrorActionPreference -ValueOnly }
    try {
        $ErrorActionPreference = 'Continue'
        Set-Variable -Name PSNativeCommandUseErrorActionPreference -Value $false -Scope Global -ErrorAction SilentlyContinue
        $captured = & $script:ps $script:config @Arguments 2>&1 | ForEach-Object { [string]$_ }
        $script:cliExit = $LASTEXITCODE
        if ($ThrowOnFailure -and $script:cliExit -ne 0) {
            throw ("{0} failed (exit {1}): {2}" -f $FailureLabel, $script:cliExit, (($captured | Out-String).Trim()))
        }
        return ($captured | Out-String)
    }
    finally {
        $ErrorActionPreference = $priorPreference
        if ($hadNative) {
            Set-Variable -Name PSNativeCommandUseErrorActionPreference -Value $priorNative -Scope Global -ErrorAction SilentlyContinue
        }
    }
}

$preservedRoots = @()
$rootsBeforeReset = ''
if ($ResetData) {
    # Capture the registry before the data directory is deleted.  ResetData
    # removes the SQLite registry along with the index, so losing this list
    # would silently change the E2E corpus on the next run.
    # A clean shell may have no daemon at all.  Start one just long enough to
    # read the persisted registry, then stop it together with the reset below.
    $capturePong = Invoke-PsCli @('ping')
    if ($script:cliExit -ne 0) {
        Start-Process -FilePath $daemon -ArgumentList @($config) -WorkingDirectory $StagingRoot -WindowStyle Hidden | Out-Null
        $captureDeadline = (Get-Date).AddSeconds(180)
        while ((Get-Date) -lt $captureDeadline) {
            $capturePong = Invoke-PsCli @('ping')
            if ($script:cliExit -eq 0) { break }
            Start-Sleep -Milliseconds 250
        }
        if ($script:cliExit -ne 0) {
            throw "staging backend did not answer while preserving roots: $capturePong"
        }
    }
    $rootsBeforeReset = Invoke-PsCli @('roots', 'list')
    if ($script:cliExit -ne 0) {
        throw "roots list failed before reset: $rootsBeforeReset"
    }
    foreach ($line in ($rootsBeforeReset -split "`r?`n")) {
        if ($line -match '^#(-?\d+) enabled=(yes|no) path=(.*) label=(.*)$') {
            $preservedRoots += [pscustomobject]@{
                id = [int64]$Matches[1]
                enabled = ($Matches[2] -eq 'yes')
                path = $Matches[3]
                label = $Matches[4]
            }
        }
    }
    if ($preservedRoots.Count -eq 0) {
        $preResetStatus = Invoke-PsCli @('index-status')
        $docMatch = [regex]::Match($preResetStatus, 'object_docs=(\d+)')
        if ($docMatch.Success -and [int64]$docMatch.Groups[1].Value -gt 0) {
            throw "refusing to reset: root registry is empty but the index holds $($docMatch.Groups[1].Value) object docs (wrong daemon or corrupt registry)"
        }
        Write-Warning "root registry is empty before reset; -Roots defaults will be registered"
    }
    [System.IO.File]::WriteAllText((Join-Path $OutDir 'roots-before-reset.txt'),
        $rootsBeforeReset, [System.Text.UTF8Encoding]::new($false))
}

if (-not $ReuseRunning) {
    Stop-StagingProcesses
    if ($ResetData) {
        if (Test-Path -LiteralPath $dataDir) {
            Get-ChildItem -LiteralPath $dataDir -Force | Remove-Item -Recurse -Force
        }
        else {
            New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
        }
    }
}

$startWall = Get-Date
if (-not $ReuseRunning) {
    if ($IndexTiming) {
        $env:PS_INDEX_TIMING = '1'
    }
    else {
        Remove-Item Env:\PS_INDEX_TIMING -ErrorAction SilentlyContinue
    }
    # Measure the product planes directly unless -UseGui was asked for: starting
    # the GUI would create a real window and can steal focus from the operator.
    # Both paths use the same staging environment and the same supervisor tree.
    $launchExe = if ($UseGui) { $gui } else { $daemon }
    $launchArguments = if ($UseGui) { @() } else { @($config) }
    Start-Process -FilePath $launchExe -ArgumentList $launchArguments -WorkingDirectory $StagingRoot -WindowStyle Hidden | Out-Null
}
$pingDeadline = $startWall.AddSeconds(180)
$pong = $null
while ((Get-Date) -lt $pingDeadline) {
    $pong = Invoke-PsCli @('ping')
    if ($script:cliExit -eq 0) { break }
    Start-Sleep -Milliseconds 250
}
if ($script:cliExit -ne 0) { throw "staging backend did not answer: $pong" }
$pingMs = [int]((Get-Date) - $startWall).TotalMilliseconds
$modelsBefore = Invoke-PsCli @('models')

# Lane gate: a stale engine-state value can silently suppress the expensive
# analysis lanes even when the caller exported PS_L2=1.  Fail loudly before
# the scan instead of producing a misleading E2E baseline.
$lanesText = Invoke-PsCli @('lanes')
[System.IO.File]::WriteAllText((Join-Path $OutDir 'lanes-at-start.txt'), $lanesText, [System.Text.UTF8Encoding]::new($false))
if ($env:PS_L2 -eq '1' -and $lanesText -notmatch 'l2=on') {
    throw "lane gate failed: PS_L2=1 but backend reports: $lanesText"
}
if ($env:PS_L2_CLIP -eq '1' -and $lanesText -notmatch 'clip=on') {
    throw "lane gate failed: PS_L2_CLIP=1 but backend reports: $lanesText"
}

if ($ResetData -and $preservedRoots.Count -gt 0) {
    foreach ($root in $preservedRoots) {
        if (-not (Test-Path -LiteralPath $root.path -PathType Container)) {
            Write-Warning "preserved root unavailable after reset: $($root.path)"
            continue
        }
        Invoke-PsCli @('roots', 'add', $root.path, $root.label) | Out-Null
    }
    $afterReset = Invoke-PsCli @('roots', 'list')
    foreach ($root in $preservedRoots | Where-Object { -not $_.enabled }) {
        foreach ($line in ($afterReset -split "`r?`n")) {
            if ($line -match "^#(-?\d+) enabled=yes path=$([regex]::Escape($root.path)) label=") {
                $disableId = $Matches[1]
                Invoke-PsCli @('roots', 'set', $disableId, 'false') | Out-Null
                break
            }
        }
    }
}

$listed = Invoke-PsCli @('roots', 'list')
$rootsAdded = @()
foreach ($root in $Roots) {
    if (-not (Test-Path -LiteralPath $root -PathType Container)) {
        Write-Warning "root unavailable, skipped: $root"
        continue
    }
    $normalized = [System.IO.Path]::GetFullPath($root)
    if ($listed.IndexOf($normalized, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { continue }
    Invoke-PsCli @('roots', 'add', $normalized) | Out-Null
    if ($script:cliExit -ne 0) { throw "roots add failed: $root" }
    $rootsAdded += $normalized
}
$indexStart = Get-Date

$seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
$scanCap = 200000
foreach ($root in $Roots) {
    if (-not (Test-Path -LiteralPath $root -PathType Container)) { continue }
    foreach ($file in Get-ChildItem -LiteralPath $root -File -Recurse -Force -ErrorAction SilentlyContinue) {
        if ($seen.Count -ge $scanCap) { break }
        $null = $seen.Add($file.FullName)
    }
    if ($seen.Count -ge $scanCap) { break }
}
$dedupFiles = $seen.Count

$samples = New-Object 'System.Collections.Generic.List[object]'
$statusLog = New-Object 'System.Collections.Generic.List[string]'
$rootCompletedAt = [ordered]@{}
$rootSeen = [ordered]@{}
$deadline = $indexStart.AddMinutes($TimeoutMinutes)
$sampleIndex = 0
$completed = $false
$lastStatus = ''
$lastExpected = 0
$lastIndexed = 0
$lastSkipped = 0
$lastPending = 0
$lastHeavy = 0
$completeRoots = 0
$rootCount = 0
$runError = $null
# Per-PID CPU bookkeeping.  Summing TotalProcessorTime over a changing process
# set produced a bogus spike whenever llama-server was unloaded and reloaded:
# the fresh PID reports a small value, then the sum jumps by the whole
# pre-attribution burst inside one 500 ms window, and the derived rate claims
# ~10 cores from a 4-thread server.  Rates therefore come from per-PID deltas.
# A PID seen for the first time contributes zero to the rate and its already
# consumed CPU is folded once into the accumulator, so run totals survive a
# restart instead of double counting or resetting.
$script:procCpuPrev = @{}
$script:procLastSeen = @{}
$script:coreCpuAcc = 0.0
$script:llamaCpuAcc = 0.0
$script:prevCpuMs = $null
$finalStatus = ''
$modelsAfter = ''
$doctor = ''
$rootsFinal = ''
$finalRootsOk = $false
$extraPids = New-Object 'System.Collections.Generic.HashSet[int]'
$script:llamaPids = New-Object 'System.Collections.Generic.HashSet[int]'

function Refresh-AttributedPids {
    # Core planes are identified by executable path.  llama-server is a
    # grandchild of personal-searchd and its own path lives under the shared
    # _tmp/models junction, so it is attributed by parent chain first and by
    # a staging path in its command line as the fallback.
    $all = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue)
    if ($all.Count -eq 0) {
        # A transient CIM failure enumerates nothing.  Blanking the attribution
        # set would report zero CPU for every plane on the next sample and then
        # charge the whole missed lifetime as a single delta when it recovered,
        # which is exactly how the old 10.9-core llama peak was manufactured.
        # Keep the previous set; the next refresh repairs it.
        return @()
    }
    $ids = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($proc in $all) {
        if ($proc.Name -in @('personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'OmniRepere.exe') -and
            $proc.ExecutablePath -and
            $proc.ExecutablePath.StartsWith($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
            $null = $ids.Add([int]$proc.ProcessId)
        }
    }
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($proc in $all) {
            if ($proc.Name -eq 'llama-server.exe' -and
                $ids.Contains([int]$proc.ParentProcessId) -and
                $ids.Add([int]$proc.ProcessId)) {
                $changed = $true
            }
        }
    }
    foreach ($proc in $all) {
        if ($proc.Name -eq 'llama-server.exe' -and $proc.CommandLine -and
            $proc.CommandLine.IndexOf($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
            $null = $ids.Add([int]$proc.ProcessId)
        }
    }
    # Remember which attributed ids are llama-server so the sampling loop can
    # detect spawn/exit transitions with one cheap Get-Process call instead of
    # a 1-2 s CIM enumeration every sample.
    $llama = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($proc in $all) {
        if ($proc.Name -eq 'llama-server.exe' -and $ids.Contains([int]$proc.ProcessId)) {
            $null = $llama.Add([int]$proc.ProcessId)
        }
    }
    $script:llamaPids = $llama
    $script:extraPids = $ids
    return $all
}

# A closing probe issued the instant a run ends can race a busy daemon and come
# back empty, which the summary then reports as "roots not registered". Retry a
# bounded number of times, and only for the closing snapshots -- the sampler
# must never pay the delay.
function Invoke-PsProbe {
    param(
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [int]$Attempts = 4,
        [int]$DelayMs = 750
    )
    $last = ''
    for ($attempt = 1; $attempt -le $Attempts; $attempt++) {
        $last = Invoke-PsCli $Arguments
        if (-not [string]::IsNullOrWhiteSpace($last)) { return $last }
        if ($attempt -lt $Attempts) { Start-Sleep -Milliseconds $DelayMs }
    }
    return $last
}
function Update-StatusMetrics {
    param([string]$Text, [int]$ElapsedMs)
    $script:lastStatus = $Text
    if ($Text -match 'pending=(\d+) heavy=(\d+)') {
        $script:lastPending = [int]$Matches[1]
        $script:lastHeavy = [int]$Matches[2]
    }
    if ($Text -match 'expected_total=(\d+) skipped_total=(\d+)') {
        $script:lastExpected = [int]$Matches[1]
        $script:lastSkipped = [int]$Matches[2]
    }
    $script:lastIndexed = 0
    $script:completeRoots = 0
    $script:rootCount = 0
    foreach ($line in ($Text -split "`r?`n")) {
        if ($line -match '^#(-?\d+)\s+\S*(yes|no)\s+\S+\s+files=(\d+) expected=(\d+) skipped=(\d+)') {
            $script:rootCount++
            $settledState = $Matches[2]
            $files = [int]$Matches[3]
            $expected = [int]$Matches[4]
            $skipped = [int]$Matches[5]
            $script:lastIndexed += $files
            $rootPath = if ($line -match 'path=(.*)$') { $Matches[1] } else { "root-$script:rootCount" }
            $settled = $settledState -eq 'no' -and $line -match 'offline=no'
            # expected=0 is a legitimate empty root, not "still walking": the
            # census is complete when reconcile is off and the root is online.
            $done = $settled -and (($expected -eq 0) -or (($files + $skipped) -ge $expected))
            $script:rootSeen[$rootPath] = [pscustomobject]@{
                files = $files
                expected = $expected
                skipped = $skipped
                done = $done
            }
            if ($done) {
                $script:completeRoots++
                if (-not $rootCompletedAt.Contains($rootPath)) {
                    $rootCompletedAt[$rootPath] = $ElapsedMs
                }
            }
        }
    }
    $script:completed = ($script:lastPending -eq 0 -and $script:lastHeavy -eq 0 -and
        $script:rootCount -gt 0 -and $script:completeRoots -eq $script:rootCount)
}

function Write-RunSnapshot {
    param([bool]$Final)
    if ($samples.Count -eq 0) { return }
    $samples | Export-Csv -LiteralPath (Join-Path $OutDir 'samples.csv') -NoTypeInformation -Encoding utf8
    [System.IO.File]::WriteAllText((Join-Path $OutDir 'status.log'), ($statusLog -join "`n"),
        [System.Text.UTF8Encoding]::new($false))
    if ($Final) {
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'index-status-final.txt'), $finalStatus,
            [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'models-before.txt'), $modelsBefore,
            [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'models-after.txt'), $modelsAfter,
            [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'doctor.txt'), $doctor,
            [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'roots-final.txt'), $rootsFinal,
            [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'roots-before-reset.txt'), $rootsBeforeReset,
            [System.Text.UTF8Encoding]::new($false))
    }
    $first = $samples[0]
    $last = $samples[$samples.Count - 1]
    $rssPeak = 0L
    $coreRssPeak = 0L
    $llamaRssPeak = 0L
    $coreCpuPeak = 0.0
    $llamaCpuPeak = 0.0
    $totalCpuPeak = 0.0
    for ($i = 0; $i -lt $samples.Count; ++$i) {
        $row = $samples[$i]
        if ([int64]$row.rss_bytes -gt $rssPeak) { $rssPeak = [int64]$row.rss_bytes }
        if ([int64]$row.core_rss_bytes -gt $coreRssPeak) { $coreRssPeak = [int64]$row.core_rss_bytes }
        if ([int64]$row.llama_rss_bytes -gt $llamaRssPeak) { $llamaRssPeak = [int64]$row.llama_rss_bytes }
        # Peaks come from the sampler's per-PID rates.  Re-deriving them from
        # differences of the process-summed counter reintroduces the reload
        # spike that the per-PID accumulator exists to remove.
        if ([double]$row.core_cores -gt $coreCpuPeak) { $coreCpuPeak = [double]$row.core_cores }
        if ([double]$row.llama_cores -gt $llamaCpuPeak) { $llamaCpuPeak = [double]$row.llama_cores }
        if ([double]$row.cores -gt $totalCpuPeak) { $totalCpuPeak = [double]$row.cores }
    }
    $llamaEpisodes = 0
    $prevLlamaCount = 0
    foreach ($row in $samples) {
        if ([int]$row.llama_proc_count -gt 0 -and $prevLlamaCount -eq 0) { $llamaEpisodes++ }
        $prevLlamaCount = [int]$row.llama_proc_count
    }
    $registered = 0
    if ($rootsFinal -match 'roots n=(\d+)') { $registered = [int]$Matches[1] }
    $durationMsNow = if ($Final) { [int]((Get-Date) - $indexStart).TotalMilliseconds } else { [int]$last.elapsed_ms }
    # The accumulator starts at zero and folds in the CPU of any process first
    # seen after it has already done work, so the last value is the whole run.
    $cpuSeconds = [double]$last.cpu_seconds
    $summary = [ordered]@{
        staging_root = $StagingRoot
        configuration = $Configuration
        data_dir = $dataDir
        output_dir = $OutDir
        started_at = $startWall.ToUniversalTime().ToString('o')
        ping_ms = $pingMs
        index_timing = [bool]$IndexTiming
        index_started_at = $indexStart.ToUniversalTime().ToString('o')
        duration_ms = $durationMsNow
        running = (-not $Final)
        completed = ($Final -and $completed)
        timed_out = ($Final -and -not $completed)
        run_error = $runError
        roots_added = $rootsAdded
        preserved_roots = @($preservedRoots | ForEach-Object { $_.path })
        root_count = $rootCount
        complete_roots = $completeRoots
        root_completed_ms = $rootCompletedAt
        root_status = $rootSeen
        dedup_file_count = $dedupFiles
        files_per_second = if ($durationMsNow -gt 0) { [math]::Round($dedupFiles * 1000.0 / $durationMsNow, 2) } else { 0 }
        expected_total_raw = $lastExpected
        indexed_total_raw = $lastIndexed
        skipped_total_raw = $lastSkipped
        pending = $lastPending
        heavy = $lastHeavy
        cpu_seconds = [math]::Round($cpuSeconds, 3)
        cpu_cores_avg = if ($durationMsNow -gt 0) { [math]::Round($cpuSeconds * 1000.0 / $durationMsNow, 3) } else { 0 }
        cpu_cores_peak = [math]::Round($totalCpuPeak, 3)
        core_cpu_cores_peak = [math]::Round($coreCpuPeak, 3)
        llama_cpu_cores_peak = [math]::Round($llamaCpuPeak, 3)
        llama_episodes = $llamaEpisodes
        rss_bytes_last = [int64]$last.rss_bytes
        rss_bytes_peak = $rssPeak
        core_rss_bytes_peak = $coreRssPeak
        llama_rss_bytes_peak = $llamaRssPeak
        io_read_bytes_delta = if ($null -ne $last.io_read_bytes -and $null -ne $first.io_read_bytes) {
            [int64]$last.io_read_bytes - [int64]$first.io_read_bytes } else { 0 }
        io_write_bytes_delta = if ($null -ne $last.io_write_bytes -and $null -ne $first.io_write_bytes) {
            [int64]$last.io_write_bytes - [int64]$first.io_write_bytes } else { 0 }
        llama_io_read_bytes_delta = if ($null -ne $last.llama_io_read_bytes -and $null -ne $first.llama_io_read_bytes) {
            [int64]$last.llama_io_read_bytes - [int64]$first.llama_io_read_bytes } else { 0 }
        llama_io_write_bytes_delta = if ($null -ne $last.llama_io_write_bytes -and $null -ne $first.llama_io_write_bytes) {
            [int64]$last.llama_io_write_bytes - [int64]$first.llama_io_write_bytes } else { 0 }
        registered_roots = $registered
        final_roots_ok = ($Final -and $finalRootsOk)
        pong = ($pong | Out-String).Trim()
    }
    [System.IO.File]::WriteAllText((Join-Path $OutDir 'summary.json'),
        ($summary | ConvertTo-Json -Depth 8), [System.Text.UTF8Encoding]::new($false))
    $script:lastSummary = $summary
}

try {
    while ((Get-Date) -lt $deadline) {
        $elapsedMs = [int]((Get-Date) - $indexStart).TotalMilliseconds
        $doSnapshot = $false
        # A llama-server lifetime can begin and end between two attribution
        # refreshes.  Those samples lost the CPU between last-seen and exit and
        # manufactured attribution gaps (176 in the 05:47 run).  Compare the
        # cheap live PID set and refresh CIM on any transition, so a new spawn
        # is attributed inside one 500 ms sample.
        $llamaSeenNow = @(Get-Process -Name 'llama-server' -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.Id })
        $llamaChanged = $llamaSeenNow.Count -ne $script:llamaPids.Count
        if (-not $llamaChanged) {
            foreach ($liveLlamaId in $llamaSeenNow) {
                if (-not $script:llamaPids.Contains($liveLlamaId)) { $llamaChanged = $true; break }
            }
        }
        if (($sampleIndex % $StatusEverySamples -eq 0) -or $llamaChanged) {
            $allCim = Refresh-AttributedPids
            $cimById = @{}
            foreach ($row in $allCim) { $cimById[[int]$row.ProcessId] = $row }
        }
        # Only staging processes count: an unrelated development daemon would
        # otherwise be charged to this run and make the numbers unreproducible.
        $coreProcs = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
            $_.ProcessName -in @('personal-searchd', 'personal-indexd', 'personal-queryd', 'OmniRepere') -and
            $_.Path -and $_.Path.StartsWith($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase)
        })
        $llamaProcs = @()
        foreach ($pidValue in @($extraPids)) {
            $proc = Get-Process -Id $pidValue -ErrorAction SilentlyContinue
            if ($proc -and $proc.ProcessName -eq 'llama-server') { $llamaProcs += $proc }
        }
        # Timestamp the CPU snapshot only after the (potentially slow) CIM
        # refresh.  Taking elapsed time at the top of the loop while reading
        # TotalProcessorTime after a 1-2 s CIM query made a 2 s CPU delta look
        # like it happened inside 0.5 s, which manufactured multi-core peaks
        # far above the llama-server thread cap.
        $cpuReadMs = [int]((Get-Date) - $indexStart).TotalMilliseconds
        $dt = if ($null -ne $script:prevCpuMs) { ($cpuReadMs - $script:prevCpuMs) / 1000.0 } else { 0.0 }
        $coreRss = 0L
        $llamaRss = 0L
        $rawCoreCpu = 0.0
        $rawLlamaCpu = 0.0
        $coreCores = 0.0
        $llamaCores = 0.0
        $livePids = New-Object 'System.Collections.Generic.HashSet[int]'
        foreach ($proc in $coreProcs) {
            $now = $proc.TotalProcessorTime.TotalSeconds
            $procId = [int]$proc.Id
            $coreRss += $proc.WorkingSet64
            $rawCoreCpu += $now
            $null = $livePids.Add($procId)
            if ($script:procCpuPrev.ContainsKey($procId)) {
                $delta = $now - [double]$script:procCpuPrev[$procId]
                if ($delta -lt 0) { $delta = 0.0 }
                $script:coreCpuAcc += $delta
                if ($dt -gt 0) { $coreCores += $delta / $dt }
            } else {
                $script:coreCpuAcc += $now
            }
            $script:procCpuPrev[$procId] = $now
        }
        foreach ($proc in $llamaProcs) {
            $now = $proc.TotalProcessorTime.TotalSeconds
            $procId = [int]$proc.Id
            $llamaRss += $proc.WorkingSet64
            $rawLlamaCpu += $now
            $null = $livePids.Add($procId)
            if ($script:procCpuPrev.ContainsKey($procId)) {
                $delta = $now - [double]$script:procCpuPrev[$procId]
                if ($delta -lt 0) { $delta = 0.0 }
                $script:llamaCpuAcc += $delta
                if ($dt -gt 0) { $llamaCores += $delta / $dt }
            } else {
                $script:llamaCpuAcc += $now
            }
            $script:procCpuPrev[$procId] = $now
        }
        foreach ($liveId in $livePids) { $script:procLastSeen[$liveId] = $cpuReadMs }
        foreach ($staleId in @($script:procCpuPrev.Keys)) {
            if (-not $livePids.Contains([int]$staleId)) {
                # A PID that briefly drops out of the attribution set must not
                # be forgotten: treating it as new on reappearance would fold
                # its whole lifetime into the accumulator a second time.  Only
                # a long, unambiguous absence is pruned.
                $missingSince = [int]$script:procLastSeen[$staleId]
                if ($cpuReadMs - $missingSince -gt 120000) {
                    $null = $script:procCpuPrev.Remove([int]$staleId)
                    $null = $script:procLastSeen.Remove($staleId)
                }
            }
        }
        $script:prevCpuMs = $cpuReadMs
        $coreCpu = $script:coreCpuAcc
        $llamaCpu = $script:llamaCpuAcc
        $ioRead = $null
        $ioWrite = $null
        $llamaIoRead = $null
        $llamaIoWrite = $null
        if ($sampleIndex % $StatusEverySamples -eq 0) {
            $coreRows = @(foreach ($proc in $coreProcs) {
                if ($cimById.ContainsKey([int]$proc.Id)) { $cimById[[int]$proc.Id] }
            })
            if ($coreRows.Count -gt 0) {
                $ioRead = ($coreRows | Measure-Object -Property ReadTransferCount -Sum).Sum
                $ioWrite = ($coreRows | Measure-Object -Property WriteTransferCount -Sum).Sum
            }
            $llamaRows = @(foreach ($proc in $llamaProcs) {
                if ($cimById.ContainsKey([int]$proc.Id)) { $cimById[[int]$proc.Id] }
            })
            if ($llamaRows.Count -gt 0) {
                $llamaIoRead = ($llamaRows | Measure-Object -Property ReadTransferCount -Sum).Sum
                $llamaIoWrite = ($llamaRows | Measure-Object -Property WriteTransferCount -Sum).Sum
            }
            $status = Invoke-PsCli @('index-status')
            $statusLog.Add("=== elapsed_ms=$elapsedMs ===`n$status")
            Update-StatusMetrics -Text $status -ElapsedMs $elapsedMs
            $doSnapshot = $true
        }
        $samples.Add([pscustomobject]@{
            elapsed_ms = $elapsedMs
            cpu_read_ms = $cpuReadMs
            core_cpu_seconds = [math]::Round($coreCpu, 3)
            core_rss_bytes = $coreRss
            llama_cpu_seconds = [math]::Round($llamaCpu, 3)
            llama_rss_bytes = $llamaRss
            cpu_seconds = [math]::Round($coreCpu + $llamaCpu, 3)
            rss_bytes = $coreRss + $llamaRss
            core_cores = [math]::Round($coreCores, 3)
            llama_cores = [math]::Round($llamaCores, 3)
            cores = [math]::Round($coreCores + $llamaCores, 3)
            llama_proc_count = $llamaProcs.Count
            llama_cpu_seconds_raw = [math]::Round($rawLlamaCpu, 3)
            io_read_bytes = $ioRead
            io_write_bytes = $ioWrite
            llama_io_read_bytes = $llamaIoRead
            llama_io_write_bytes = $llamaIoWrite
            pending = $lastPending
            heavy = $lastHeavy
            expected_total = $lastExpected
            indexed_total = $lastIndexed
            skipped_total = $lastSkipped
            complete_roots = $completeRoots
            root_count = $rootCount
        })
        $sampleIndex++
        if ($doSnapshot) { Write-RunSnapshot -Final $false }
        if ($completed) { break }
        Start-Sleep -Milliseconds $SampleMs
    }
}
catch {
    $runError = $_.Exception.Message
    $completed = $false
}
finally {
    $endWall = Get-Date
    $durationMs = [int]($endWall - $indexStart).TotalMilliseconds
    $finalStatus = Invoke-PsProbe @('index-status')
    if (-not $finalStatus) { $finalStatus = $lastStatus }
    Update-StatusMetrics -Text $finalStatus -ElapsedMs $durationMs
    $modelsAfter = Invoke-PsProbe @('models')
    $doctor = Invoke-PsProbe @('doctor')
    $rootsFinal = Invoke-PsProbe @('roots', 'list')
    $finalRootsOk = $true
    foreach ($root in $Roots) {
        if (-not (Test-Path -LiteralPath $root -PathType Container)) { continue }
        $normalized = [System.IO.Path]::GetFullPath($root)
        if ($rootsFinal.IndexOf($normalized, [System.StringComparison]::OrdinalIgnoreCase) -lt 0) {
            $finalRootsOk = $false
        }
    }
    Write-RunSnapshot -Final $true
}

$lastSummary | ConvertTo-Json -Depth 8
