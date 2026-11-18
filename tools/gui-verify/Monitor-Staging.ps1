[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [string]$StagingRoot,
    [string]$OutDir,
    [string]$Label = 'staging',
    [int]$DurationSeconds = 300,
    [ValidateRange(2, 120)][int]$IntervalSeconds = 10,
    [int]$Samples = 0,
    [int]$IndexEvery = 3,
    [int]$ModelsEvery = 6,
    [int]$SystemCpuEvery = 3,
    [switch]$StopWhenDone,
    [switch]$FullLogScan,
    [switch]$IncludeRotatedLogs,
    [switch]$CopyLogTails
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if (-not $StagingRoot) {
    $StagingRoot = Join-Path $repo ("_tmp\staging\OmniRepere\" + $Configuration)
}
$StagingRoot = [System.IO.Path]::GetFullPath($StagingRoot)
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
if (-not $StagingRoot.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging root escaped _tmp: $StagingRoot"
}
$ps = Join-Path $StagingRoot 'ps.exe'
$config = Join-Path $StagingRoot 'config.toml'
$logDir = Join-Path $StagingRoot 'data\logs'
if (-not (Test-Path $ps)) { throw "ps.exe not found in staging root: $ps" }

if (-not $OutDir) {
    $stamp = (Get-Date).ToString('yyyyMMdd-HHmmss')
    $OutDir = Join-Path $repo ("_tmp\staging-logs\" + $Label + "-" + $stamp)
}
$OutDir = [System.IO.Path]::GetFullPath($OutDir)
if (-not $OutDir.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "output dir escaped _tmp: $OutDir"
}
New-Item -ItemType Directory -Force $OutDir | Out-Null

$monitorCsv = Join-Path $OutDir 'monitor.csv'
$indexCsv = Join-Path $OutDir 'index-status.csv'
$modelsCsv = Join-Path $OutDir 'models.csv'
$errorsCsv = Join-Path $OutDir 'errors.csv'
$restartCsv = Join-Path $OutDir 'restarts.csv'
$cpuCsv = Join-Path $OutDir 'system-cpu.csv'
$stateFile = Join-Path $OutDir 'log-offsets.json'
$manifestFile = Join-Path $OutDir 'session-manifest.json'
$summaryFile = Join-Path $OutDir 'summary.json'

[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8

function Write-CsvHeader([string]$path, [string]$header) {
    if (-not (Test-Path $path)) { $header | Set-Content $path -Encoding utf8 }
}

Write-CsvHeader $monitorCsv 'timestamp,process,pid,working_set_mb,private_mb,cpu_seconds,read_bytes,write_bytes,handles,threads,available_phys_mb,available_pagefile_mb'
Write-CsvHeader $indexCsv 'timestamp,object_docs,content_docs,pending,heavy,heavy_in_flight,heavy_done,parse_failures,census_settled,paused,extract_errors_session'
Write-CsvHeader $modelsCsv 'timestamp,ready,lanes'
Write-CsvHeader $errorsCsv 'timestamp,log,level,target,count,in_window_count,message'
Write-CsvHeader $restartCsv 'timestamp,process,pid,start_time'
Write-CsvHeader $cpuCsv 'sample,timestamp,load_percent'

function Get-StagingProcesses {
    $escaped = [regex]::Escape($StagingRoot)
    Get-CimInstance Win32_Process |
        Where-Object {
            $_.Name -in @('OmniRepere.exe', 'personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'llama-server.exe') -and
            (($_.ExecutablePath -and ($_.ExecutablePath.Equals($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase) -or
                $_.ExecutablePath.StartsWith($StagingRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase))) -or
             ($_.CommandLine -and $_.CommandLine -match $escaped))
        }
}

function Invoke-PsCli {
    param([string[]]$Arguments, [int]$TimeoutSeconds = 20)
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $ps
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.Arguments = '"' + $config.Replace('"', '\"') + '"'
    foreach ($arg in $Arguments) { $startInfo.Arguments += ' "' + $arg.Replace('"', '\"') + '"' }
    $proc = [System.Diagnostics.Process]::Start($startInfo)
    try {
        if (-not $proc.WaitForExit($TimeoutSeconds * 1000)) {
            try { $proc.Kill() } catch { }
            return @()
        }
        $stdout = $proc.StandardOutput.ReadToEnd()
        $null = $proc.StandardError.ReadToEnd()
        if ([string]::IsNullOrWhiteSpace($stdout)) { return @() }
        return @($stdout -split "`r?`n" | Where-Object { $_ -ne '' })
    } finally {
        $proc.Dispose()
    }
}

function Get-IndexStatus {
    try {
        $out = @(Invoke-PsCli @('index-status'))
        if ($out.Count -eq 0) { return $null }
        $fields = @{}
        foreach ($line in $out) {
            if ($line -match '^#\d+') { continue }
            foreach ($m in [regex]::Matches($line, '([a-z_]+)=(\S+)')) { $fields[$m.Groups[1].Value] = $m.Groups[2].Value }
        }
        if (-not $fields.ContainsKey('object_docs')) { return $null }
        $fields['root_lines'] = @($out | Where-Object { $_ -match '^#\d+' })
        return $fields
    } catch { return $null }
}

function Get-StatusInt {
    param($Fields, [string]$Name)
    if ($null -eq $Fields -or -not $Fields.ContainsKey($Name)) { return [int64]0 }
    $parsed = [int64]0
    if ([int64]::TryParse([string]$Fields[$Name], [ref]$parsed)) { return $parsed }
    return [int64]0
}

function Get-Models {
    try {
        $out = @(Invoke-PsCli @('models'))
        if (-not $out) { return $null }
        return @{ ready = ($out | Select-Object -First 1).Trim(); lanes = (($out | Select-Object -Skip 1 | ForEach-Object { $_.Trim() }) -join ' | ') }
    } catch { return $null }
}

$recordPattern = [regex]'^(?<ts>\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)\s+(?<level>TRACE|DEBUG|INFO|WARN|ERROR)\s+(?<target>[^\s:]+):\s?(?<msg>.*)$'
$logNames = @('daemon.log', 'indexd.log', 'queryd.log')
if ($IncludeRotatedLogs) { $logNames += 'indexd.log.1' }

$offsets = @{}
if (-not $FullLogScan -and (Test-Path $stateFile)) {
    try {
        $parsed = Get-Content $stateFile -Raw | ConvertFrom-Json
        foreach ($property in $parsed.PSObject.Properties) { $offsets[$property.Name] = $property.Value }
    } catch { $offsets = @{} }
}
if ($offsets.Count -eq 0) {
    foreach ($log in $logNames) {
        $path = Join-Path $logDir $log
        if (-not (Test-Path $path)) { continue }
        $len = (Get-Item $path).Length
        $offsets[$log] = if ($FullLogScan) { 0 } else { [math]::Max(0, $len - 262144) }
    }
}

$startedAt = Get-Date
$startedAtUtc = $startedAt.ToUniversalTime()
$manifest = [ordered]@{
    label = $Label
    staging_root = $StagingRoot
    out_dir = $OutDir
    started_at = $startedAt.ToString('o')
    commit = ((git -C $repo rev-parse HEAD 2>$null) | Select-Object -First 1)
    interval_seconds = $IntervalSeconds
    duration_seconds = $DurationSeconds
    samples_requested = $Samples
    stop_when_done = [bool]$StopWhenDone
    log_start_offsets = $offsets
    index_start = Get-IndexStatus
    models_start = Get-Models
    finished_at = $null
    samples_taken = 0
    index_end = $null
    models_end = $null
}
$manifest | ConvertTo-Json -Depth 8 | Set-Content $manifestFile -Encoding utf8

$seen = @{}
$iteration = 0
$idleStreak = 0
$deadline = $startedAt.AddSeconds($DurationSeconds)
$peakWs = @{}
$peakPriv = @{}
$errorCounts = @{}
$errorInWindowCounts = @{}
$restartCount = 0

while ($true) {
    $iteration++
    $now = (Get-Date).ToString('o')
    $procs = @(Get-StagingProcesses)

    $availPhys = 0.0
    $availPage = 0.0
    try {
        $mem = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop
        $availPhys = [math]::Round($mem.FreePhysicalMemory / 1KB, 2)
        $availPage = [math]::Round($mem.FreeVirtualMemory / 1KB, 2)
    } catch { }

    $monitorRows = [System.Collections.Generic.List[string]]::new()
    foreach ($p in $procs) {
        $procName = [System.IO.Path]::GetFileNameWithoutExtension($p.Name)
        try {
            $proc = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
            if ($null -eq $proc) { continue }
            $ws = [math]::Round($proc.WorkingSet64 / 1MB, 2)
            $priv = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
            if (-not $peakWs.ContainsKey($procName) -or $ws -gt $peakWs[$procName]) { $peakWs[$procName] = $ws }
            if (-not $peakPriv.ContainsKey($procName) -or $priv -gt $peakPriv[$procName]) { $peakPriv[$procName] = $priv }
            $started = $proc.StartTime.ToString('o')
            $key = "$procName|$($proc.Id)|$started"
            if (-not $seen.ContainsKey($procName) -or $seen[$procName] -ne $key) {
                $seen[$procName] = $key
                if ($iteration -gt 1) { $restartCount++ }
                "$now,$procName,$($proc.Id),$started" | Add-Content $restartCsv -Encoding utf8
            }
            $monitorRows.Add("$now,$procName,$($proc.Id),$ws,$priv,$($proc.CPU),$($p.ReadTransferCount),$($p.WriteTransferCount),$($proc.HandleCount),$($proc.Threads.Count),$availPhys,$availPage")
        } catch {
            # A process that exits between CIM enumeration and property access
            # must not abort the whole monitoring session.
            continue
        }
    }
    if ($monitorRows.Count -gt 0) { $monitorRows | Add-Content $monitorCsv -Encoding utf8 }

    if (($iteration % $SystemCpuEvery) -eq 0) {
        try {
            $cpu = (Get-CimInstance Win32_Processor -ErrorAction Stop | Measure-Object -Property LoadPercentage -Average).Average
            "$iteration,$now,$([math]::Round($cpu, 2))" | Add-Content $cpuCsv -Encoding utf8
        } catch { }
    }

    if ($iteration -eq 1 -or ($iteration % $IndexEvery) -eq 0) {
        $status = Get-IndexStatus
        if ($null -ne $status) {
            "$now,$($status['object_docs']),$($status['content_docs']),$($status['pending']),$($status['heavy']),$($status['heavy_in_flight']),$($status['heavy_done']),$($status['parse_failures']),$($status['census_settled']),$($status['paused']),$($status['extract_errors_session'])" |
                Add-Content $indexCsv -Encoding utf8
            $pending = Get-StatusInt $status 'pending'
            $heavy = Get-StatusInt $status 'heavy'
            $inflight = Get-StatusInt $status 'heavy_in_flight'
            if ($pending -eq 0 -and $heavy -eq 0 -and $inflight -eq 0 -and $status['census_settled'] -eq 'true' -and $status['paused'] -eq 'false') {
                $idleStreak++
            } else {
                $idleStreak = 0
            }
        }
    }

    if ($iteration -eq 1 -or ($iteration % $ModelsEvery) -eq 0) {
        $models = Get-Models
        if ($null -ne $models) {
            $lanesField = '"' + $models.lanes.Replace('"', '""') + '"'
            "$now,$($models.ready),$lanesField" | Add-Content $modelsCsv -Encoding utf8
        }
    }

    $agg = @{}
    foreach ($log in $logNames) {
        $path = Join-Path $logDir $log
        if (-not (Test-Path $path)) { continue }
        $len = (Get-Item $path).Length
        $off = if ($offsets.ContainsKey($log)) { [int64]$offsets[$log] } else { 0 }
        if ($len -lt $off) { $off = 0 }
        if ($len -le $off) { continue }
        # Bound per-iteration log I/O. A burst between samples can write far
        # more than one iteration should read; keep the newest 8 MiB and let
        # the dropped prefix be reported once instead of silently ignored.
        $maxChunk = 8 * 1024 * 1024
        if (($len - $off) -gt $maxChunk) {
            $off = $len - $maxChunk
            "$now,$log,WARN,monitor,1,1,log chunk capped at 8 MiB; older bytes not aggregated" |
                Add-Content $errorsCsv -Encoding utf8
        }
        $stream = [System.IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
        try {
            $stream.Seek($off, 'Begin') | Out-Null
            $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8)
            $chunk = $reader.ReadToEnd()
        } finally { $stream.Dispose() }
        foreach ($line in ($chunk -split "`n")) {
            $m = $recordPattern.Match($line.TrimEnd("`r"))
            if (-not $m.Success) { continue }
            $level = $m.Groups['level'].Value
            if ($level -ne 'WARN' -and $level -ne 'ERROR') { continue }
            $target = $m.Groups['target'].Value
            $ts = $m.Groups['ts'].Value
            $msg = ($m.Groups['msg'].Value -replace '\s+', ' ').Trim()
            if ($msg.Length -gt 160) { $msg = $msg.Substring(0, 160) }
            $msg = ($msg -replace '"', "'") -replace ',', ';'
            # Unparseable timestamps stay in-window so a malformed record is still surfaced.
            $inWindow = $true
            $tsParsed = [datetimeoffset]::MinValue
            if ([datetimeoffset]::TryParse($ts, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::AssumeUniversal, [ref]$tsParsed)) {
                $inWindow = $tsParsed.UtcDateTime -ge $startedAtUtc
            }
            $key = "$log|$level|$target|$msg"
            if ($agg.ContainsKey($key)) {
                $agg[$key].count++
                if ($inWindow) { $agg[$key].inWindow++ }
            } else {
                $agg[$key] = [pscustomobject]@{ log = $log; level = $level; target = $target; msg = $msg; count = 1; inWindow = $(if ($inWindow) { 1 } else { 0 }) }
            }
        }
        $offsets[$log] = $len
    }
    if ($agg.Count -gt 0) {
        $errorRows = [System.Collections.Generic.List[string]]::new()
        $items = @($agg.Values) | Sort-Object -Property log, level, target, msg
        $emitted = 0
        foreach ($item in $items) {
            if ($emitted -ge 200) {
                $errorRows.Add("$now,*,WARN,aggregation-truncated,others,0,remaining unique keys suppressed")
                break
            }
            $bucket = "$($item.log) $($item.level) $($item.target)"
            if (-not $errorCounts.ContainsKey($bucket)) { $errorCounts[$bucket] = 0 }
            $errorCounts[$bucket] += $item.count
            if (-not $errorInWindowCounts.ContainsKey($bucket)) { $errorInWindowCounts[$bucket] = 0 }
            $errorInWindowCounts[$bucket] += $item.inWindow
            $errorRows.Add("$now,$($item.log),$($item.level),$($item.target),$($item.count),$($item.inWindow),$($item.msg)")
            $emitted++
        }
        $errorRows | Add-Content $errorsCsv -Encoding utf8
    }
    $offsets | ConvertTo-Json | Set-Content -Path $stateFile -Encoding utf8

    $manifest.samples_taken = $iteration
    if ($StopWhenDone -and $idleStreak -ge 3) { break }
    if ($Samples -gt 0 -and $iteration -ge $Samples) { break }
    if ((Get-Date) -ge $deadline) { break }
    Start-Sleep -Seconds $IntervalSeconds
}

$manifest.finished_at = (Get-Date).ToString('o')
$manifest.index_end = Get-IndexStatus
$manifest.models_end = Get-Models
$manifest | ConvertTo-Json -Depth 8 | Set-Content $manifestFile -Encoding utf8

if ($CopyLogTails) {
    $tailDir = Join-Path $OutDir 'daemon-logs'
    New-Item -ItemType Directory -Force $tailDir | Out-Null
    foreach ($log in @('daemon.log', 'indexd.log', 'queryd.log')) {
        $path = Join-Path $logDir $log
        if (-not (Test-Path $path)) { continue }
        $stream = [System.IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
        try {
            $take = [math]::Min(1048576, $stream.Length)
            $stream.Seek($stream.Length - $take, 'Begin') | Out-Null
            $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8)
            $reader.ReadToEnd() | Set-Content (Join-Path $tailDir ($log + '.tail.txt')) -Encoding utf8
        } finally { $stream.Dispose() }
    }
}

$summary = [ordered]@{
    out_dir = $OutDir
    samples = $iteration
    duration_seconds = [math]::Round(((Get-Date) - $startedAt).TotalSeconds, 1)
    peak_working_set_mb = $peakWs
    peak_private_mb = $peakPriv
    restarts = $restartCount
    warn_error_records = $errorCounts
    warn_error_records_in_window = $errorInWindowCounts
    index_end = $manifest.index_end
    models_end = $manifest.models_end
}
$summary | ConvertTo-Json -Depth 8 | Set-Content $summaryFile -Encoding utf8
$summary | Format-List

