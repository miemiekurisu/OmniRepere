[CmdletBinding()]
param(
    [string[]]$Roots = @(),
    [string]$StagingRoot,
    [string]$OutDir,
    [string]$Tag = 'stress',
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [int]$SampleMs = 1000,
    [int]$StatusEveryMs = 2000,
    [int]$QueryEveryMs = 4000,
    [string[]]$QueryTerms = @('img', 'dsc', 'photo', 'paranormal'),
    [int]$TopK = 20,
    [int]$LoadRounds = 2,
    [int]$BaselineRounds = 5,
    [int]$IdleBaselineSeconds = 15,
    [int]$TimeoutMinutes = 180,
    [int]$SettlePolls = 5,
    [int]$PidRefreshSeconds = 15,
    [int]$CheckpointEveryMs = 30000,
    [int]$MaxLoadP95Ms = 0,
    [double]$MaxDegradationRatio = 0,
    [switch]$SkipBaseline,
    [switch]$NoRootsAdd,
    [switch]$SelfTest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The staged CLI emits UTF-8.  Inheriting a GBK console would corrupt Chinese
# scan roots and the reconcile glyph, which would silently break both root
# preservation and completion detection.
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch { }
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)

if ($SampleMs -lt 100 -or $SampleMs -gt 60000) { throw "SampleMs out of range 100..60000: $SampleMs" }
if ($StatusEveryMs -lt 500 -or $StatusEveryMs -gt 600000) { throw "StatusEveryMs out of range 500..600000: $StatusEveryMs" }
if ($QueryEveryMs -lt 1000 -or $QueryEveryMs -gt 3600000) { throw "QueryEveryMs out of range 1000..3600000: $QueryEveryMs" }
if ($TopK -lt 1 -or $TopK -gt 1000) { throw "TopK out of range 1..1000: $TopK" }
if ($LoadRounds -lt 1 -or $LoadRounds -gt 10000) { throw "LoadRounds out of range 1..10000: $LoadRounds" }
if ($BaselineRounds -lt 1 -or $BaselineRounds -gt 10000) { throw "BaselineRounds out of range 1..10000: $BaselineRounds" }
if ($IdleBaselineSeconds -lt 0 -or $IdleBaselineSeconds -gt 3600) { throw "IdleBaselineSeconds out of range 0..3600: $IdleBaselineSeconds" }
if ($TimeoutMinutes -lt 1 -or $TimeoutMinutes -gt 10080) { throw "TimeoutMinutes out of range 1..10080: $TimeoutMinutes" }
if ($SettlePolls -lt 1 -or $SettlePolls -gt 600) { throw "SettlePolls out of range 1..600: $SettlePolls" }
if ($PidRefreshSeconds -lt 1 -or $PidRefreshSeconds -gt 600) { throw "PidRefreshSeconds out of range 1..600: $PidRefreshSeconds" }
if ($CheckpointEveryMs -lt 1000 -or $CheckpointEveryMs -gt 3600000) { throw "CheckpointEveryMs out of range 1000..3600000: $CheckpointEveryMs" }
if ($MaxLoadP95Ms -lt 0 -or $MaxLoadP95Ms -gt 3600000) { throw "MaxLoadP95Ms out of range 0..3600000: $MaxLoadP95Ms" }
if ($MaxDegradationRatio -lt 0 -or $MaxDegradationRatio -gt 1000) { throw "MaxDegradationRatio out of range 0..1000: $MaxDegradationRatio" }
if ($QueryTerms.Count -eq 0) { throw "QueryTerms must contain at least one term" }
foreach ($term in $QueryTerms) {
    if ([string]::IsNullOrWhiteSpace($term)) { throw "QueryTerms contains an empty term" }
    if ($term.Length -gt 512) { throw "QueryTerms term too long: $term" }
}

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
if (-not $StagingRoot) {
    $StagingRoot = Join-Path $repo ("_tmp\staging\OmniRepere\" + $Configuration)
}
$StagingRoot = [System.IO.Path]::GetFullPath($StagingRoot)
if (-not $StagingRoot.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging root escaped _tmp: $StagingRoot"
}

$config = Join-Path $StagingRoot 'config.toml'
$ps = Join-Path $StagingRoot 'ps.exe'
foreach ($path in @($config, $ps)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "staging payload incomplete: $path (run tools\gui-verify\Stage.ps1)"
    }
}

if (-not $OutDir) {
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
    $OutDir = Join-Path $repo ("_tmp\bench-results\" + $Tag + "-$stamp")
}
$OutDir = [System.IO.Path]::GetFullPath($OutDir)
if (-not $OutDir.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "output dir escaped _tmp: $OutDir"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$script:ps = $ps
$script:config = $config
$script:stagingRoot = $StagingRoot
$script:cliExit = 0

# A staged CLI failure writes to stderr and exits non-zero.  With
# ErrorActionPreference=Stop PowerShell promotes that stderr line into a
# terminating NativeCommandError, which would abort every failure-tolerant
# probe below.  Run the CLI under a tolerant preference and publish the exit
# code through $script:cliExit instead.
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

function ConvertTo-Double {
    param([string]$Text)
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    $value = 0.0
    if ([double]::TryParse($Text, [System.Globalization.NumberStyles]::Float,
            [System.Globalization.CultureInfo]::InvariantCulture, [ref]$value)) {
        return $value
    }
    return $null
}

function Get-Field {
    param([string]$Text, [string]$Name)
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    $match = [regex]::Match($Text, [regex]::Escape($Name) + '=(-?[0-9]+(?:\.[0-9]+)?)')
    if (-not $match.Success) { return $null }
    return (ConvertTo-Double $match.Groups[1].Value)
}

function Get-IntField {
    param([string]$Text, [string]$Name)
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    $match = [regex]::Match($Text, [regex]::Escape($Name) + '=([0-9]+)')
    if (-not $match.Success) { return $null }
    return [int64]$match.Groups[1].Value
}

function ConvertFrom-Benchmark {
    param([string]$Text)
    return [pscustomobject]@{
        p50  = Get-Field $Text 'p50_ms'
        p95  = Get-Field $Text 'p95_ms'
        p99  = Get-Field $Text 'p99_ms'
        hits = Get-IntField $Text 'last_hits'
    }
}

function ConvertFrom-IndexStatus {
    param([string]$Text)
    $roots = New-Object 'System.Collections.Generic.List[object]'
    $completeRoots = 0
    $rootCount = 0
    $sawReconcile = $false
    if (-not [string]::IsNullOrWhiteSpace($Text)) {
        foreach ($line in ($Text -split "`r?`n")) {
            $match = [regex]::Match($line, '^#(-?[0-9]+)\s+\S*(yes|no)\s+\S+\s+files=([0-9]+)\s+expected=([0-9]+)\s+skipped=([0-9]+)\s+denied=([0-9]+).*offline=(yes|no)\s+path=(.+)$')
            if (-not $match.Success) { continue }
            $rootCount++
            $reconciling = $match.Groups[2].Value -eq 'yes'
            if ($reconciling) { $sawReconcile = $true }
            $files = [int64]$match.Groups[3].Value
            $expected = [int64]$match.Groups[4].Value
            $skipped = [int64]$match.Groups[5].Value
            $denied = [int64]$match.Groups[6].Value
            $offline = $match.Groups[7].Value -eq 'yes'
            $path = $match.Groups[8].Value
            $done = (-not $reconciling) -and (-not $offline) -and
                (($expected -eq 0) -or (($files + $skipped) -ge $expected))
            if ($done) { $completeRoots++ }
            $roots.Add([pscustomobject]@{
                id        = [int64]$match.Groups[1].Value
                files     = $files
                expected  = $expected
                skipped   = $skipped
                denied    = $denied
                offline   = $offline
                reconciling = $reconciling
                done      = $done
                path      = $path
            })
        }
    }
    $pending = Get-IntField $Text 'pending'
    $heavy = Get-IntField $Text 'heavy'
    $objectDocs = Get-IntField $Text 'object_docs'
    $contentDocs = Get-IntField $Text 'content_docs'
    $expectedTotal = Get-IntField $Text 'expected_total'
    $skippedTotal = Get-IntField $Text 'skipped_total'
    $indexed = 0L
    foreach ($root in $roots) { $indexed += $root.files }
    $complete = ($null -ne $pending -and $pending -eq 0) -and
        ($null -ne $heavy -and $heavy -eq 0) -and
        ($rootCount -gt 0) -and ($completeRoots -eq $rootCount)
    return [pscustomobject]@{
        pending       = $pending
        heavy         = $heavy
        objectDocs    = $objectDocs
        contentDocs   = $contentDocs
        expectedTotal = $expectedTotal
        skippedTotal  = $skippedTotal
        roots         = $roots
        indexed       = $indexed
        rootCount     = $rootCount
        completeRoots = $completeRoots
        sawReconcile  = $sawReconcile
        complete      = $complete
        raw           = $Text
    }
}

function Get-Percentile {
    param([object[]]$Values, [double]$P)
    if ($null -eq $Values -or $Values.Count -eq 0) { return $null }
    if ($P -lt 0 -or $P -gt 100) { throw "percentile out of range: $P" }
    $sorted = @($Values | ForEach-Object { [double]$_ } | Sort-Object)
    if ($sorted.Count -eq 1) { return $sorted[0] }
    $rank = ($P / 100.0) * ($sorted.Count - 1)
    $lo = [int][math]::Floor($rank)
    $hi = [int][math]::Ceiling($rank)
    if ($lo -eq $hi) { return $sorted[$lo] }
    $frac = $rank - $lo
    return $sorted[$lo] + ($sorted[$hi] - $sorted[$lo]) * $frac
}

function Get-Maximum {
    param([object[]]$Values)
    if ($null -eq $Values -or $Values.Count -eq 0) { return $null }
    $max = [double]::NegativeInfinity
    foreach ($value in $Values) {
        $d = [double]$value
        if ($d -gt $max) { $max = $d }
    }
    return $max
}

function Get-Average {
    param([object[]]$Values)
    if ($null -eq $Values -or $Values.Count -eq 0) { return $null }
    $sum = 0.0
    foreach ($value in $Values) { $sum += [double]$value }
    return $sum / $Values.Count
}
$script:attrIds = New-Object 'System.Collections.Generic.HashSet[int]'
$script:llamaIds = New-Object 'System.Collections.Generic.HashSet[int]'

# Core planes are identified by executable path.  llama-server is a grandchild
# of personal-searchd and lives under a shared model junction, so it is
# attributed through the parent chain first and by a staging path in its
# command line as the fallback.
function Refresh-AttributedPids {
    $all = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue)
    if ($all.Count -eq 0) {
        # A transient CIM failure enumerates nothing.  Blanking the attribution
        # set would report zero CPU and then charge the whole missed lifetime as
        # one delta on recovery, manufacturing a bogus multi-core peak.
        return $false
    }
    $ids = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($proc in $all) {
        if ($proc.Name -in @('personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'OmniRepere.exe') -and
            $proc.ExecutablePath -and
            $proc.ExecutablePath.StartsWith($script:stagingRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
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
            $proc.CommandLine.IndexOf($script:stagingRoot, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
            $null = $ids.Add([int]$proc.ProcessId)
        }
    }
    $llama = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($proc in $all) {
        if ($proc.Name -eq 'llama-server.exe' -and $ids.Contains([int]$proc.ProcessId)) {
            $null = $llama.Add([int]$proc.ProcessId)
        }
    }
    $script:attrIds = $ids
    $script:llamaIds = $llama
    return $true
}

# Cheap per-sample probe: Get-Process only, no CIM enumeration.  CIM costs
# 1-2 s even for a small process table and would distort a 1 s sampling grid.
function Get-ProcessSample {
    $map = @{}
    foreach ($procId in @($script:attrIds)) {
        $proc = Get-Process -Id $procId -ErrorAction SilentlyContinue
        if ($null -eq $proc) { continue }
        $map[$procId] = [pscustomobject]@{
            cpu     = $proc.TotalProcessorTime.TotalSeconds
            ws      = [int64]$proc.WorkingSet64
            private = [int64]$proc.PrivateMemorySize64
            llama   = $script:llamaIds.Contains($procId)
        }
    }
    return $map
}

# CIM probe: cumulative transfer counters.  Called on the slow refresh cadence.
function Get-IoSnapshot {
    $all = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue)
    if ($all.Count -eq 0) { return $null }
    $map = @{}
    foreach ($proc in $all) {
        $procId = [int]$proc.ProcessId
        if (-not $script:attrIds.Contains($procId)) { continue }
        # PageFaultCount is not exposed by every Win32_Process CIM provider, so
        # treat it as optional instead of failing the whole run on a missing
        # property.  Missing counts simply contribute zero.
        $faults = 0L
        if ($null -ne $proc.PSObject.Properties['PageFaultCount']) {
            $faults = [int64]$proc.PageFaultCount
        }
        $map[$procId] = [pscustomobject]@{
            read   = [int64]$proc.ReadTransferCount
            write  = [int64]$proc.WriteTransferCount
            faults = $faults
            llama  = $script:llamaIds.Contains($procId)
        }
    }
    return $map
}

# Per-PID deltas only.  Summing cumulative counters over a changing process set
# misattributes a rebuilt llama-server: the fresh PID restarts at zero and the
# naive sum would clamp or spike.
function Add-SampleDelta {
    param(
        [hashtable]$Previous,
        [hashtable]$Current,
        [double]$WallSeconds,
        [string]$Phase
    )
    $coreCpu = 0.0
    $llamaCpu = 0.0
    $wsCore = 0L
    $wsLlama = 0L
    $privCore = 0L
    $privLlama = 0L
    foreach ($procId in @($Current.Keys)) {
        $entry = $Current[$procId]
        if ($entry.llama) {
            $wsLlama += $entry.ws
            $privLlama += $entry.private
        }
        else {
            $wsCore += $entry.ws
            $privCore += $entry.private
        }
        if ($null -eq $Previous -or -not $Previous.ContainsKey($procId)) { continue }
        $delta = $entry.cpu - $Previous[$procId].cpu
        if ($delta -le 0) { continue }
        if ($entry.llama) { $llamaCpu += $delta } else { $coreCpu += $delta }
    }
    $cores = 0.0
    if ($WallSeconds -gt 0) { $cores = ($coreCpu + $llamaCpu) / $WallSeconds }
    return [pscustomobject]@{
        phase         = $Phase
        coreCpuSeconds = $coreCpu
        llamaCpuSeconds = $llamaCpu
        cpuSeconds    = $coreCpu + $llamaCpu
        cpuCores      = $cores
        coreCpuCores  = if ($WallSeconds -gt 0) { $coreCpu / $WallSeconds } else { 0.0 }
        llamaCpuCores = if ($WallSeconds -gt 0) { $llamaCpu / $WallSeconds } else { 0.0 }
        wsCoreBytes   = $wsCore
        wsLlamaBytes  = $wsLlama
        wsTotalBytes  = $wsCore + $wsLlama
        privateBytes  = $privCore + $privLlama
        privateCoreBytes = $privCore
        privateLlamaBytes = $privLlama
    }
}

function Add-IoDelta {
    param([hashtable]$Previous, [hashtable]$Current)
    $readCore = 0L
    $readLlama = 0L
    $writeCore = 0L
    $writeLlama = 0L
    $faultCore = 0L
    $faultLlama = 0L
    if ($null -eq $Previous -or $null -eq $Current) {
        return [pscustomobject]@{
            readBytes = 0L; writeBytes = 0L; faults = 0L
            readCore = 0L; readLlama = 0L; writeCore = 0L; writeLlama = 0L
            faultCore = 0L; faultLlama = 0L
        }
    }
    foreach ($procId in @($Current.Keys)) {
        if (-not $Previous.ContainsKey($procId)) { continue }
        $prev = $Previous[$procId]
        $cur = $Current[$procId]
        $dr = $cur.read - $prev.read
        $dw = $cur.write - $prev.write
        $df = $cur.faults - $prev.faults
        if ($dr -lt 0) { $dr = 0 }
        if ($dw -lt 0) { $dw = 0 }
        if ($df -lt 0) { $df = 0 }
        if ($cur.llama) {
            $readLlama += $dr; $writeLlama += $dw; $faultLlama += $df
        }
        else {
            $readCore += $dr; $writeCore += $dw; $faultCore += $df
        }
    }
    return [pscustomobject]@{
        readBytes  = $readCore + $readLlama
        writeBytes = $writeCore + $writeLlama
        faults     = $faultCore + $faultLlama
        readCore   = $readCore
        readLlama  = $readLlama
        writeCore  = $writeCore
        writeLlama = $writeLlama
        faultCore  = $faultCore
        faultLlama = $faultLlama
    }
}

function Invoke-Query {
    param([string]$Term, [int]$Rounds, [string]$Phase)
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    $text = Invoke-PsCli @('benchmark', $Term, '--rounds', [string]$Rounds, '--warmup', '0', '--top-k', [string]$TopK)
    $watch.Stop()
    $parsed = ConvertFrom-Benchmark $text
    return [pscustomobject]@{
        phase  = $Phase
        term   = $Term
        exit   = $script:cliExit
        wallMs = [math]::Round($watch.Elapsed.TotalMilliseconds, 3)
        p50    = $parsed.p50
        p95    = $parsed.p95
        p99    = $parsed.p99
        hits   = $parsed.hits
        raw    = $text.Trim()
    }
}

function Get-QuerySummary {
    param([object[]]$Runs, [string]$Label)
    if ($null -eq $Runs -or $Runs.Count -eq 0) {
        return [pscustomobject]@{
            label = $Label; count = 0; p50_ms = $null; p95_ms = $null; p99_ms = $null
            p95_max_ms = $null; p99_max_ms = $null; failures = 0; terms = @()
        }
    }
    $p50 = New-Object 'System.Collections.Generic.List[double]'
    $p95 = New-Object 'System.Collections.Generic.List[double]'
    $p99 = New-Object 'System.Collections.Generic.List[double]'
    $failures = 0
    foreach ($run in $Runs) {
        if ($run.exit -ne 0 -or $null -eq $run.p95) { $failures++; continue }
        $p50.Add([double]$run.p50)
        $p95.Add([double]$run.p95)
        $p99.Add([double]$run.p99)
    }
    $okCount = $p95.Count
    return [pscustomobject]@{
        label      = $Label
        count      = $okCount
        p50_ms     = Get-Percentile $p50.ToArray() 50
        p95_ms     = Get-Percentile $p95.ToArray() 50
        p99_ms     = Get-Percentile $p99.ToArray() 50
        p95_max_ms = if ($okCount -gt 0) { Get-Maximum $p95.ToArray() } else { $null }
        p99_max_ms = if ($okCount -gt 0) { Get-Maximum $p99.ToArray() } else { $null }
        failures   = $failures
        terms      = @($Runs | ForEach-Object { $_.term } | Select-Object -Unique)
    }
}
# Idle-window sampler: attribution is refreshed once up front, then only the
# cheap Get-Process probe runs.  IO counters are CIM-only and therefore polled
# on the slow cadence, so a 1 s grid stays honest.
function Measure-IdleWindow {
    param([int]$Seconds, [string]$Label)
    if ($Seconds -lt 1) {
        return [pscustomobject]@{
            label = $Label; seconds = 0; cpuSeconds = 0.0; cpuCoresAvg = 0.0; cpuCoresMax = 0.0
            wsAvgBytes = 0L; wsMaxBytes = 0L; privateAvgBytes = 0L; privateMaxBytes = 0L
            readBytes = 0L; writeBytes = 0L
        }
    }
    $null = Refresh-AttributedPids
    $previousCpu = Get-ProcessSample
    $previousIo = Get-IoSnapshot
    $tickWatch = [System.Diagnostics.Stopwatch]::StartNew()
    $windowWatch = [System.Diagnostics.Stopwatch]::StartNew()
    $ioWatch = [System.Diagnostics.Stopwatch]::StartNew()
    $cores = New-Object 'System.Collections.Generic.List[double]'
    $ws = New-Object 'System.Collections.Generic.List[double]'
    $private = New-Object 'System.Collections.Generic.List[double]'
    $cpuSeconds = 0.0
    $readBytes = 0L
    $writeBytes = 0L
    while ($windowWatch.Elapsed.TotalSeconds -lt $Seconds) {
        Start-Sleep -Milliseconds $SampleMs
        $wallSeconds = $tickWatch.Elapsed.TotalSeconds
        $tickWatch.Restart()
        $currentCpu = Get-ProcessSample
        $delta = Add-SampleDelta -Previous $previousCpu -Current $currentCpu -WallSeconds $wallSeconds -Phase $Label
        $previousCpu = $currentCpu
        $cpuSeconds += $delta.cpuSeconds
        $cores.Add($delta.cpuCores)
        $ws.Add([double]$delta.wsTotalBytes)
        $private.Add([double]$delta.privateBytes)
        if ($ioWatch.Elapsed.TotalSeconds -ge $PidRefreshSeconds) {
            $ioWatch.Restart()
            $currentIo = Get-IoSnapshot
            if ($null -ne $currentIo) {
                $io = Add-IoDelta $previousIo $currentIo
                $readBytes += $io.readBytes
                $writeBytes += $io.writeBytes
                $previousIo = $currentIo
            }
        }
    }
    $cpuAvg = if ($cores.Count -gt 0) { Get-Average $cores.ToArray() } else { 0.0 }
    $cpuMax = if ($cores.Count -gt 0) { Get-Maximum $cores.ToArray() } else { 0.0 }
    $wsAvg = if ($ws.Count -gt 0) { Get-Average $ws.ToArray() } else { 0.0 }
    $wsMax = if ($ws.Count -gt 0) { Get-Maximum $ws.ToArray() } else { 0.0 }
    $privAvg = if ($private.Count -gt 0) { Get-Average $private.ToArray() } else { 0.0 }
    $privMax = if ($private.Count -gt 0) { Get-Maximum $private.ToArray() } else { 0.0 }
    return [pscustomobject]@{
        label             = $Label
        seconds           = $Seconds
        cpuSeconds        = [math]::Round($cpuSeconds, 3)
        cpuCoresAvg       = [math]::Round([double]$cpuAvg, 3)
        cpuCoresMax       = [math]::Round([double]$cpuMax, 3)
        wsAvgBytes        = [int64]$wsAvg
        wsMaxBytes        = [int64]$wsMax
        privateAvgBytes   = [int64]$privAvg
        privateMaxBytes   = [int64]$privMax
        readBytes         = $readBytes
        writeBytes        = $writeBytes
    }
}
if ($SelfTest) {
    $selfDir = Join-Path $repo '_tmp\bench-results\stress-selftest'
    New-Item -ItemType Directory -Force -Path $selfDir | Out-Null
    $failures = New-Object 'System.Collections.Generic.List[string]'
    $lines = New-Object 'System.Collections.Generic.List[string]'

    $sampleStatus = (@(
        'index paused=false object_docs=719 content_docs=4006 pending=0 heavy=0',
        'generations object=1424 content=1390',
        'scan expected_total=725 skipped_total=8 (roots may nest)',
        '#1 ↻no 🤖up files=687 expected=695 skipped=8 denied=0 hashes=0c/0r offline=no path=E:\Pictures',
        '#2 ↻no 🤖up files=5 expected=5 skipped=0 denied=0 hashes=0c/0r offline=no path=Z:\Library\电影3\Paranormal Activity (2007)',
        '#3 ↻yes 🤖up files=10 expected=100 skipped=0 denied=0 hashes=0c/0r offline=no path=E:\New'
    )) -join "`n"
    $parsed = ConvertFrom-IndexStatus $sampleStatus
    $bench = ConvertFrom-Benchmark 'benchmark query="img" n=3 p50_ms=15.391 p95_ms=483.420 p99_ms=483.420 generation=1424 last_hits=20'
    $checks = [ordered]@{
        'index-status pending=0'                 = ($parsed.pending -eq 0)
        'index-status heavy=0'                   = ($parsed.heavy -eq 0)
        'index-status three roots'               = ($parsed.rootCount -eq 3)
        'index-status two roots settled'         = ($parsed.completeRoots -eq 2)
        'index-status not complete while reconciling' = ($parsed.complete -eq $false)
        'index-status indexed sum 702'           = ($parsed.indexed -eq 702)
        'index-status reconcile flag seen'       = ($parsed.sawReconcile -eq $true)
        'empty status not complete'              = ((ConvertFrom-IndexStatus '').complete -eq $false)
        'benchmark p95 parsed'                   = ($bench.p95 -eq 483.42)
        'benchmark hits parsed'                  = ($bench.hits -eq 20)
        'percentile 50 of 1..10 is 5.5'          = ((Get-Percentile @(1, 2, 3, 4, 5, 6, 7, 8, 9, 10) 50) -eq 5.5)
        'percentile single value'                = ((Get-Percentile @(7.5) 95) -eq 7.5)
        'missing double field is null'           = ($null -eq (Get-Field 'benchmark query="x"' 'p95_ms'))
        'missing int field is null'              = ($null -eq (Get-IntField 'benchmark query="x"' 'last_hits'))
        'percentile of empty set is null'        = ($null -eq (Get-Percentile @() 50))
    }
    $failed = 0
    foreach ($key in $checks.Keys) {
        if ($checks[$key]) {
            $lines.Add(('PASS {0}' -f $key))
        }
        else {
            $lines.Add(('FAIL {0}' -f $key))
            $failures.Add($key)
            $failed++
        }
    }

    $null = Refresh-AttributedPids
    $attributed = $script:attrIds.Count
    $lines.Add(('INFO attributed staging processes: {0}' -f $attributed))

    $pingText = Invoke-PsCli @('ping')
    $pingOk = $script:cliExit -eq 0
    $lines.Add(('{0} backend ping: {1}' -f ($(if ($pingOk) { 'PASS' } else { 'WARN' })), $pingText.Trim()))
    if ($pingOk) {
        $probe = Invoke-Query -Term $QueryTerms[0] -Rounds 1 -Phase 'selftest'
        $lines.Add(('INFO selftest query term="{0}" p95={1} exit={2}' -f $probe.term, $probe.p95, $probe.exit))
        if ($probe.exit -ne 0) { $failures.Add('selftest query failed'); $failed++ }
    }

    $text = ($lines -join "`n") + "`n`nfailed=$failed`n"
    [System.IO.File]::WriteAllText((Join-Path $selfDir 'selftest.txt'), $text, [System.Text.UTF8Encoding]::new($false))
    Write-Output $text.TrimEnd()
    if ($failed -gt 0) { exit 1 }
    exit 0
}
if ($Roots.Count -eq 0 -and -not $NoRootsAdd) {
    throw "no -Roots given. Pass the directories under test, or use -NoRootsAdd to measure an already-indexing instance."
}
if (-not $NoRootsAdd) {
    foreach ($root in $Roots) {
        if (-not (Test-Path -LiteralPath $root -PathType Container)) {
            throw "root does not exist or is not a directory: $root"
        }
    }
}

$pingText = Invoke-PsCli @('ping')
if ($script:cliExit -ne 0) { throw "staging backend is not reachable ($ps): $pingText" }
$modelsText = Invoke-PsCli @('models')
$modelsReady = 'unknown'
if ($modelsText -match 'models ready ([0-9]+/[0-9]+)') { $modelsReady = $Matches[1] }
$rootsBeforeText = Invoke-PsCli @('roots', 'list')
$preStatusText = Invoke-PsCli @('index-status')
$preStatus = ConvertFrom-IndexStatus $preStatusText
$indexedBefore = $preStatus.indexed
$objectDocsBefore = $preStatus.objectDocs
$contentDocsBefore = $preStatus.contentDocs

$startedAt = (Get-Date).ToUniversalTime()

# Baseline must run while the instance is idle, i.e. before new roots are
# registered.  Measuring "baseline" during a scan would label load as baseline
# and make every degradation ratio meaningless.
$baselineIdle = $null
$baselineRuns = New-Object 'System.Collections.Generic.List[object]'
if (-not $SkipBaseline) {
    $baselineIdle = Measure-IdleWindow -Seconds $IdleBaselineSeconds -Label 'idle-baseline'
    foreach ($term in $QueryTerms) {
        $baselineRuns.Add((Invoke-Query -Term $term -Rounds $BaselineRounds -Phase 'baseline'))
    }
}

$registeredRoots = New-Object 'System.Collections.Generic.List[string]'
$alreadyIndexedRoots = New-Object 'System.Collections.Generic.List[string]'
if (-not $NoRootsAdd) {
    $existingPaths = New-Object 'System.Collections.Generic.List[string]'
    foreach ($line in ($rootsBeforeText -split "`r?`n")) {
        $pathMatch = [regex]::Match($line, 'path=(.*)$')
        if ($pathMatch.Success) { $existingPaths.Add($pathMatch.Groups[1].Value.TrimEnd('\')) }
    }
    foreach ($root in $Roots) {
        $full = [System.IO.Path]::GetFullPath($root).TrimEnd('\')
        $known = $false
        foreach ($existing in $existingPaths) {
            if ($existing -eq $full) { $known = $true; break }
        }
        if ($known) {
            $alreadyIndexedRoots.Add($full)
        }
        else {
            $addText = Invoke-PsCli @('roots', 'add', $full)
            if ($script:cliExit -ne 0) {
                throw ("roots add failed for {0} (exit {1}): {2}" -f $full, $script:cliExit, $addText.Trim())
            }
            $registeredRoots.Add($full)
        }
    }
}

$samples = New-Object 'System.Collections.Generic.List[object]'
$statusLog = New-Object 'System.Collections.Generic.List[string]'
$queryLog = New-Object 'System.Collections.Generic.List[object]'
$events = New-Object 'System.Collections.Generic.List[string]'

$null = Refresh-AttributedPids
$previousCpu = Get-ProcessSample
$previousIo = Get-IoSnapshot
$tickWatch = [System.Diagnostics.Stopwatch]::StartNew()
$runWatch = [System.Diagnostics.Stopwatch]::StartNew()

$lastStatusMs = -1000000.0
$lastQueryMs = -1000000.0
$lastIoMs = -1000000.0
$cumCpuSeconds = 0.0
$cumReadBytes = 0L
$cumWriteBytes = 0L
$cumFaults = 0L
$peakWs = 0L
$peakWsCore = 0L
$peakWsLlama = 0L
$peakPrivate = 0L
$peakCores = 0.0
$peakCoreCores = 0.0
$peakLlamaCores = 0.0
$completeStreak = 0
$latestStatus = $null
$timedOut = $false
$completedAtMs = $null
$queryIndex = 0
# A fresh root reports expected=0 for a moment before its census lands.  Treat
# a settled root as "complete" only after reconciliation was actually observed
# once, otherwise an empty pre-census snapshot would end the run immediately.
$sawReconcile = $NoRootsAdd

# A multi-hour run must survive a terminal or host crash.  The whole run used to
# be buffered in memory and written only after the loop, so a single abort lost
# every sample.  Append new rows to the same files the final export overwrites.
$sampleColumns = @(
    't_ms', 'cpu_cores', 'core_cpu_cores', 'llama_cpu_cores', 'ws_bytes', 'ws_core_bytes',
    'ws_llama_bytes', 'private_bytes', 'cum_cpu_seconds', 'cum_read_bytes', 'cum_write_bytes',
    'pending', 'heavy', 'indexed_files', 'complete_roots', 'root_count'
)
$queryColumns = @('phase', 'term', 'exit', 'wallMs', 'p50', 'p95', 'p99', 'hits')
$ckptSamplesWritten = 0
$ckptStatusWritten = 0
$ckptQueriesWritten = 0
$ckptLastMs = 0.0
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

function Write-Checkpoint {
    param([double]$NowMs)
    if ($samples.Count -gt $ckptSamplesWritten) {
        $slice = @()
        for ($i = $ckptSamplesWritten; $i -lt $samples.Count; $i++) { $slice += $samples[$i] }
        $rows = @($slice | Select-Object -Property $sampleColumns | ConvertTo-Csv -NoTypeInformation)
        if ($ckptSamplesWritten -gt 0 -and $rows.Count -gt 0) {
            $rows = @($rows | Select-Object -Skip 1)
        }
        $csvText = ($rows -join "`r`n")
        if ($csvText.Length -gt 0) {
            [System.IO.File]::AppendAllText((Join-Path $OutDir 'samples.csv'), ($csvText + "`r`n"), $utf8NoBom)
        }
        $ckptSamplesWritten = $samples.Count
    }
    if ($statusLog.Count -gt $ckptStatusWritten) {
        $lines = @()
        for ($i = $ckptStatusWritten; $i -lt $statusLog.Count; $i++) { $lines += $statusLog[$i] }
        [System.IO.File]::AppendAllText((Join-Path $OutDir 'status.log'), (($lines -join "`n") + "`n"), $utf8NoBom)
        $ckptStatusWritten = $statusLog.Count
    }
    if ($queryLog.Count -gt $ckptQueriesWritten) {
        $rows = @()
        for ($i = $ckptQueriesWritten; $i -lt $queryLog.Count; $i++) { $rows += $queryLog[$i] }
        $csv = @($rows | Select-Object -Property $queryColumns | ConvertTo-Csv -NoTypeInformation)
        if ($ckptQueriesWritten -gt 0 -and $csv.Count -gt 0) {
            $csv = @($csv | Select-Object -Skip 1)
        }
        $csvText = ($csv -join "`r`n")
        if ($csvText.Length -gt 0) {
            [System.IO.File]::AppendAllText((Join-Path $OutDir 'queries.csv'), ($csvText + "`r`n"), $utf8NoBom)
        }
        $ckptQueriesWritten = $queryLog.Count
    }
    [System.IO.File]::AppendAllText((Join-Path $OutDir 'events.txt'), (("t={0}ms checkpoint samples={1} queries={2}" -f [int]$NowMs, $ckptSamplesWritten, $ckptQueriesWritten) + "`n"), $utf8NoBom)
}

$events.Add(('started {0} models={1} indexed_before={2}' -f $startedAt.ToString('o'), $modelsReady, $indexedBefore))
foreach ($root in $registeredRoots) { $events.Add(('roots add {0}' -f $root)) }
foreach ($root in $alreadyIndexedRoots) { $events.Add(('root already registered {0}' -f $root)) }

while ($true) {
    if ($runWatch.Elapsed.TotalMinutes -ge $TimeoutMinutes) {
        $timedOut = $true
        $events.Add(('timeout after {0} min' -f $TimeoutMinutes))
        break
    }
    Start-Sleep -Milliseconds $SampleMs
    $nowMs = $runWatch.Elapsed.TotalMilliseconds
    $wallSeconds = $tickWatch.Elapsed.TotalSeconds
    $tickWatch.Restart()

    if (($nowMs - $lastIoMs) -ge ($PidRefreshSeconds * 1000)) {
        $lastIoMs = $nowMs
        $null = Refresh-AttributedPids
        $currentIo = Get-IoSnapshot
        if ($null -ne $currentIo) {
            $io = Add-IoDelta $previousIo $currentIo
            $cumReadBytes += $io.readBytes
            $cumWriteBytes += $io.writeBytes
            $cumFaults += $io.faults
            $previousIo = $currentIo
        }
    }

    $currentCpu = Get-ProcessSample
    $delta = Add-SampleDelta -Previous $previousCpu -Current $currentCpu -WallSeconds $wallSeconds -Phase 'index'
    $previousCpu = $currentCpu
    $cumCpuSeconds += $delta.cpuSeconds
    if ($delta.wsTotalBytes -gt $peakWs) { $peakWs = $delta.wsTotalBytes }
    if ($delta.wsCoreBytes -gt $peakWsCore) { $peakWsCore = $delta.wsCoreBytes }
    if ($delta.wsLlamaBytes -gt $peakWsLlama) { $peakWsLlama = $delta.wsLlamaBytes }
    if ($delta.privateBytes -gt $peakPrivate) { $peakPrivate = $delta.privateBytes }
    if ($delta.cpuCores -gt $peakCores) { $peakCores = $delta.cpuCores }
    if ($delta.coreCpuCores -gt $peakCoreCores) { $peakCoreCores = $delta.coreCpuCores }
    if ($delta.llamaCpuCores -gt $peakLlamaCores) { $peakLlamaCores = $delta.llamaCpuCores }

    if (($nowMs - $lastStatusMs) -ge $StatusEveryMs) {
        $lastStatusMs = $nowMs
        $statusText = Invoke-PsCli @('index-status')
        $latestStatus = ConvertFrom-IndexStatus $statusText
        $statusLog.Add(('t={0}ms {1}' -f [int]$nowMs, ($statusText.Trim() -replace "`r?`n", ' | ')))
        if ($latestStatus.sawReconcile) { $sawReconcile = $true }
        if ($latestStatus.complete -and $sawReconcile -and $nowMs -gt 3000.0) {
            $completeStreak++
        }
        else {
            $completeStreak = 0
        }
    }

    if (($nowMs - $lastQueryMs) -ge $QueryEveryMs) {
        $lastQueryMs = $nowMs
        $term = $QueryTerms[$queryIndex % $QueryTerms.Count]
        $queryIndex++
        $queryLog.Add((Invoke-Query -Term $term -Rounds $LoadRounds -Phase 'load'))
    }

    $samples.Add([pscustomobject]@{
        t_ms            = [int]$nowMs
        cpu_cores       = [math]::Round($delta.cpuCores, 3)
        core_cpu_cores  = [math]::Round($delta.coreCpuCores, 3)
        llama_cpu_cores = [math]::Round($delta.llamaCpuCores, 3)
        ws_bytes        = $delta.wsTotalBytes
        ws_core_bytes   = $delta.wsCoreBytes
        ws_llama_bytes  = $delta.wsLlamaBytes
        private_bytes   = $delta.privateBytes
        cum_cpu_seconds = [math]::Round($cumCpuSeconds, 3)
        cum_read_bytes  = $cumReadBytes
        cum_write_bytes = $cumWriteBytes
        pending         = if ($null -ne $latestStatus) { $latestStatus.pending } else { $null }
        heavy           = if ($null -ne $latestStatus) { $latestStatus.heavy } else { $null }
        indexed_files   = if ($null -ne $latestStatus) { $latestStatus.indexed } else { $null }
        complete_roots  = if ($null -ne $latestStatus) { $latestStatus.completeRoots } else { $null }
        root_count      = if ($null -ne $latestStatus) { $latestStatus.rootCount } else { $null }
    })

    if (($nowMs - $ckptLastMs) -ge $CheckpointEveryMs) {
        $ckptLastMs = $nowMs
        try { Write-Checkpoint -NowMs $nowMs } catch { $events.Add(('checkpoint failed: {0}' -f $_.Exception.Message)) }
    }

    if ($completeStreak -ge $SettlePolls) {
        $completedAtMs = $nowMs
        break
    }
}

$runWallSeconds = $runWatch.Elapsed.TotalSeconds
$runWatch.Stop()
if ($null -ne $completedAtMs) {
    $indexWallSeconds = $completedAtMs / 1000.0
}
else {
    $indexWallSeconds = $runWallSeconds
}
$events.Add(('loop ended: completed={0} timed_out={1} wall={2}s' -f ($null -ne $completedAtMs), $timedOut, [math]::Round($runWallSeconds, 1)))
$finalStatusText = ''
for ($attempt = 1; $attempt -le 4; $attempt++) {
    $finalStatusText = Invoke-PsCli @('index-status')
    if (-not [string]::IsNullOrWhiteSpace($finalStatusText)) { break }
    Start-Sleep -Milliseconds 700
}
$finalStatus = ConvertFrom-IndexStatus $finalStatusText
$rootsAfterText = Invoke-PsCli @('roots', 'list')

# Post-load probes: same instance, same terms, no index work.  This separates
# "slow because the machine is saturated" from "slow because the index grew".
$postRuns = New-Object 'System.Collections.Generic.List[object]'
foreach ($term in $QueryTerms) {
    $postRuns.Add((Invoke-Query -Term $term -Rounds $BaselineRounds -Phase 'post'))
}
$postIdle = $null
if ($IdleBaselineSeconds -ge 1) {
    $postIdle = Measure-IdleWindow -Seconds $IdleBaselineSeconds -Label 'idle-post'
}

$filesIndexed = $finalStatus.indexed - $indexedBefore
if ($filesIndexed -lt 0) { $filesIndexed = 0L }
$filesPerSecond = if ($indexWallSeconds -gt 0) { [math]::Round([double]$filesIndexed / $indexWallSeconds, 2) } else { 0.0 }
$objectDocsDelta = $null
if ($null -ne $finalStatus.objectDocs -and $null -ne $objectDocsBefore) {
    $objectDocsDelta = $finalStatus.objectDocs - $objectDocsBefore
}
$contentDocsDelta = $null
if ($null -ne $finalStatus.contentDocs -and $null -ne $contentDocsBefore) {
    $contentDocsDelta = $finalStatus.contentDocs - $contentDocsBefore
}

$baselineSummary = Get-QuerySummary $baselineRuns.ToArray() 'baseline'
$loadSummary = Get-QuerySummary $queryLog.ToArray() 'load'
$postSummary = Get-QuerySummary $postRuns.ToArray() 'post'

$degradation = $null
if ($null -ne $baselineSummary.p95_max_ms -and $baselineSummary.p95_max_ms -gt 0 -and $null -ne $loadSummary.p95_max_ms) {
    $degradation = [math]::Round($loadSummary.p95_max_ms / $baselineSummary.p95_max_ms, 3)
}
$recovery = $null
if ($null -ne $baselineSummary.p95_max_ms -and $baselineSummary.p95_max_ms -gt 0 -and $null -ne $postSummary.p95_max_ms) {
    $recovery = [math]::Round($postSummary.p95_max_ms / $baselineSummary.p95_max_ms, 3)
}

$thresholdFailures = New-Object 'System.Collections.Generic.List[string]'
if ($MaxLoadP95Ms -gt 0 -and $null -ne $loadSummary.p95_max_ms -and $loadSummary.p95_max_ms -gt $MaxLoadP95Ms) {
    $thresholdFailures.Add(('负载 p95 {0} ms 超过阈值 {1} ms' -f $loadSummary.p95_max_ms, $MaxLoadP95Ms))
}
if ($MaxDegradationRatio -gt 0 -and $null -ne $degradation -and $degradation -gt $MaxDegradationRatio) {
    $thresholdFailures.Add(('负载 p95 退化 {0}x 超过阈值 {1}x' -f $degradation, $MaxDegradationRatio))
}
if ($timedOut) { $thresholdFailures.Add(('索引在 {0} 分钟内未收敛' -f $TimeoutMinutes)) }
if ($loadSummary.failures -gt 0) { $thresholdFailures.Add(('{0} 次负载查询失败' -f $loadSummary.failures)) }
$verdict = if ($thresholdFailures.Count -eq 0) { 'PASS' } else { 'FAIL' }

$summary = [ordered]@{
    generated_at       = (Get-Date).ToUniversalTime().ToString('o')
    tag                = $Tag
    staging_root       = $StagingRoot
    models_ready       = $modelsReady
    roots_requested    = @($Roots)
    roots_registered   = $registeredRoots.ToArray()
    roots_already      = $alreadyIndexedRoots.ToArray()
    verdict            = $verdict
    threshold_failures = $thresholdFailures.ToArray()
    index = [ordered]@{
        wall_seconds         = [math]::Round($indexWallSeconds, 2)
        completed            = ($null -ne $completedAtMs)
        timed_out            = $timedOut
        files_indexed        = $filesIndexed
        files_per_second     = $filesPerSecond
        object_docs_delta    = $objectDocsDelta
        content_docs_delta   = $contentDocsDelta
        cpu_core_seconds     = [math]::Round($cumCpuSeconds, 3)
        cpu_cores_peak       = [math]::Round($peakCores, 3)
        core_cpu_cores_peak  = [math]::Round($peakCoreCores, 3)
        llama_cpu_cores_peak = [math]::Round($peakLlamaCores, 3)
        rss_bytes_peak       = $peakWs
        core_rss_bytes_peak  = $peakWsCore
        llama_rss_bytes_peak = $peakWsLlama
        private_bytes_peak   = $peakPrivate
        io_read_bytes        = $cumReadBytes
        io_write_bytes       = $cumWriteBytes
        page_faults          = $cumFaults
        pending_final        = $finalStatus.pending
        heavy_final          = $finalStatus.heavy
    }
    queries = [ordered]@{
        baseline          = $baselineSummary
        load              = $loadSummary
        post              = $postSummary
        degradation_ratio = $degradation
        recovery_ratio    = $recovery
    }
    resources = [ordered]@{
        idle_baseline = $baselineIdle
        idle_post     = $postIdle
    }
    roots = @($finalStatus.roots | ForEach-Object {
        [ordered]@{
            path = $_.path; files = $_.files; expected = $_.expected
            skipped = $_.skipped; denied = $_.denied; done = $_.done
        }
    })
    events = $events.ToArray()
}

$summaryJson = $summary | ConvertTo-Json -Depth 10
[System.IO.File]::WriteAllText((Join-Path $OutDir 'summary.json'), $summaryJson, [System.Text.UTF8Encoding]::new($false))
if ($samples.Count -gt 0) {
    $samples | Export-Csv -LiteralPath (Join-Path $OutDir 'samples.csv') -NoTypeInformation -Encoding utf8
}
$allQueries = New-Object 'System.Collections.Generic.List[object]'
foreach ($run in $baselineRuns) { $allQueries.Add($run) }
foreach ($run in $queryLog) { $allQueries.Add($run) }
foreach ($run in $postRuns) { $allQueries.Add($run) }
if ($allQueries.Count -gt 0) {
    $allQueries | Select-Object phase, term, exit, wallMs, p50, p95, p99, hits |
        Export-Csv -LiteralPath (Join-Path $OutDir 'queries.csv') -NoTypeInformation -Encoding utf8
}
[System.IO.File]::WriteAllText((Join-Path $OutDir 'status.log'), ($statusLog -join "`n"), [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'events.txt'), ($events -join "`n"), [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'roots-before.txt'), $rootsBeforeText, [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'roots-after.txt'), $rootsAfterText, [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'index-status-final.txt'), $finalStatusText, [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'models.txt'), $modelsText, [System.Text.UTF8Encoding]::new($false))

function Format-Megabytes { param([object]$Bytes) if ($null -eq $Bytes) { return 'n/a' } return ('{0:N1} MB' -f ([double]$Bytes / 1MB)) }
function Format-Milliseconds { param([object]$Value) if ($null -eq $Value) { return 'n/a' } return ('{0:N1} ms' -f [double]$Value) }

$report = New-Object 'System.Collections.Generic.List[string]'
$report.Add('# 大批量目录索引压力测试报告')
$report.Add('')
$report.Add(('- 生成时间: {0}' -f $summary.generated_at))
$report.Add(('- staging: `{0}`' -f $StagingRoot))
$report.Add(('- 模型就绪: {0}' -f $modelsReady))
$report.Add(('- 结论: **{0}**' -f $verdict))
$report.Add('')
$report.Add('## 索引')
$report.Add('')
$report.Add('| 指标 | 值 |')
$report.Add('| --- | --- |')
$report.Add(('| 索引墙钟 | {0:N1} s |' -f $indexWallSeconds))
$report.Add(('| 已完成收敛 | {0} |' -f ($null -ne $completedAtMs)))
$report.Add(('| 新增文件 | {0} |' -f $filesIndexed))
$report.Add(('| 吞吐 | {0:N1} files/s |' -f $filesPerSecond))
$report.Add(('| Object 增量 | {0} |' -f $(if ($null -eq $objectDocsDelta) { 'n/a' } else { $objectDocsDelta })))
$report.Add(('| Content 增量 | {0} |' -f $(if ($null -eq $contentDocsDelta) { 'n/a' } else { $contentDocsDelta })))
$report.Add(('| 累计 CPU | {0:N1} core-seconds |' -f $cumCpuSeconds))
$report.Add(('| CPU 峰值 | {0:N2} cores (core {1:N2} / llama {2:N2}) |' -f $peakCores, $peakCoreCores, $peakLlamaCores))
$report.Add(('| RSS 峰值 | {0} (core {1} / llama {2}) |' -f (Format-Megabytes $peakWs), (Format-Megabytes $peakWsCore), (Format-Megabytes $peakWsLlama)))
$report.Add(('| Private 峰值 | {0} |' -f (Format-Megabytes $peakPrivate)))
$report.Add(('| 读写字节 | read {0} / write {1} |' -f (Format-Megabytes $cumReadBytes), (Format-Megabytes $cumWriteBytes)))
$report.Add(('| 页错误 | {0} |' -f $cumFaults))
$report.Add(('| 末态 pending/heavy | {0} / {1} |' -f $finalStatus.pending, $finalStatus.heavy))
$report.Add('')
$report.Add('## 查询延迟')
$report.Add('')
$report.Add('| 阶段 | 样本 | p50 | p95 | p99 | p95 最差 |')
$report.Add('| --- | --- | --- | --- | --- | --- |')
foreach ($pair in @(@('baseline', $baselineSummary), @('load', $loadSummary), @('post', $postSummary))) {
    $report.Add(('| {0} | {1} | {2} | {3} | {4} | {5} |' -f $pair[0], $pair[1].count,
        (Format-Milliseconds $pair[1].p50_ms), (Format-Milliseconds $pair[1].p95_ms),
        (Format-Milliseconds $pair[1].p99_ms), (Format-Milliseconds $pair[1].p95_max_ms)))
}
$report.Add('')
$report.Add(('- 负载/基线 p95 退化: {0}' -f $(if ($null -eq $degradation) { 'n/a' } else { '{0}x' -f $degradation })))
$report.Add(('- 收敛后/基线 p95 恢复: {0}' -f $(if ($null -eq $recovery) { 'n/a' } else { '{0}x' -f $recovery })))
$report.Add(('- 查询词: {0}' -f ($QueryTerms -join ', ')))
$report.Add(('')
)
$report.Add('## 空闲资源')
$report.Add('')
$report.Add('| 阶段 | CPU 均值 | CPU 峰值 | RSS 均值 | Private 均值 |')
$report.Add('| --- | --- | --- | --- | --- |')
foreach ($idle in @($baselineIdle, $postIdle)) {
    if ($null -eq $idle) { continue }
    $report.Add(('| {0} | {1:N2} cores | {2:N2} cores | {3} | {4} |' -f $idle.label, $idle.cpuCoresAvg,
        $idle.cpuCoresMax, (Format-Megabytes $idle.wsAvgBytes), (Format-Megabytes $idle.privateAvgBytes)))
}
$report.Add('')
$report.Add('## 目录明细')
$report.Add('')
$report.Add('| 路径 | files | expected | skipped | done |')
$report.Add('| --- | --- | --- | --- | --- |')
foreach ($root in $finalStatus.roots) {
    $report.Add(('| {0} | {1} | {2} | {3} | {4} |' -f $root.path, $root.files, $root.expected, $root.skipped, $root.done))
}
if ($thresholdFailures.Count -gt 0) {
    $report.Add('')
    $report.Add('## 阈值失败')
    $report.Add('')
    foreach ($failure in $thresholdFailures) { $report.Add(('- {0}' -f $failure)) }
}
$report.Add('')
$report.Add('原始产物: `samples.csv`、`queries.csv`、`status.log`、`summary.json`、`events.txt`。')
[System.IO.File]::WriteAllText((Join-Path $OutDir 'report.md'), ($report -join "`n"), [System.Text.UTF8Encoding]::new($false))

Write-Output ('verdict=' + $verdict)
Write-Output ('out=' + $OutDir)
Write-Output ('index wall={0:N1}s files={1} fps={2:N1} cpu_seconds={3:N1} peak_cpu={4:N2} peak_rss={5}' -f $indexWallSeconds, $filesIndexed, $filesPerSecond, $cumCpuSeconds, $peakCores, (Format-Megabytes $peakWs))
Write-Output ('query p95 baseline={0} load={1} post={2} degradation={3}' -f (Format-Milliseconds $baselineSummary.p95_max_ms), (Format-Milliseconds $loadSummary.p95_max_ms), (Format-Milliseconds $postSummary.p95_max_ms), $degradation)
foreach ($failure in $thresholdFailures) { Write-Output ('FAIL ' + $failure) }

if ($thresholdFailures.Count -gt 0) { exit 2 }
exit 0