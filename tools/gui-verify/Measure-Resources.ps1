[CmdletBinding()]
param(
    [string]$StagingRoot,
    [string]$OutDir,
    [string]$Label = 'idle',
    [int]$DurationSeconds = 120,
    [int]$SampleMs = 1000,
    [int]$RefreshPidsSeconds = 30,
    [switch]$StopWhenDone
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch { }

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if (-not $StagingRoot) {
    $StagingRoot = Join-Path $repo '_tmp\staging\OmniRepere\Release'
}
$StagingRoot = [System.IO.Path]::GetFullPath($StagingRoot)
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
if (-not $StagingRoot.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging root escaped _tmp: $StagingRoot"
}
if (-not $OutDir) {
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
    $OutDir = Join-Path $repo ("_tmp\bench-results\resource-$Label-$stamp")
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$config = Join-Path $StagingRoot 'config.toml'
$ps = Join-Path $StagingRoot 'ps.exe'
if (-not (Test-Path -LiteralPath $ps)) { throw "staged CLI missing: $ps" }
if (-not (Test-Path -LiteralPath $config)) { throw "staged config missing: $config" }
. (Join-Path $StagingRoot 'staging-env.ps1')

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class PsMemProbe {
    [StructLayout(LayoutKind.Sequential)]
    public struct MEMORYSTATUSEX {
        public uint dwLength;
        public uint dwMemoryLoad;
        public ulong ullTotalPhys;
        public ulong ullAvailPhys;
        public ulong ullTotalPageFile;
        public ulong ullAvailPageFile;
        public ulong ullTotalVirtual;
        public ulong ullAvailVirtual;
        public ulong ullAvailExtendedVirtual;
    }
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GlobalMemoryStatusEx(ref MEMORYSTATUSEX lpBuffer);
    public static ulong[] Snapshot() {
        MEMORYSTATUSEX status = new MEMORYSTATUSEX();
        status.dwLength = (uint)Marshal.SizeOf(typeof(MEMORYSTATUSEX));
        if (!GlobalMemoryStatusEx(ref status)) { return new ulong[] {0,0,0,0}; }
        return new ulong[] { status.ullTotalPhys, status.ullAvailPhys, status.ullTotalPageFile, status.ullAvailPageFile };
    }
}
"@

function Invoke-Cli([string[]]$arguments) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $text = (& $ps $config @arguments 2>&1 | Out-String)
        return [pscustomobject]@{ exit = $LASTEXITCODE; text = $text.Trim() }
    }
    finally { $ErrorActionPreference = $previous }
}

function Get-AttributedProcessIds {
    $all = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue)
    $ids = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($proc in $all) {
        if ($proc.Name -in @('personal-searchd.exe','personal-indexd.exe','personal-queryd.exe','OmniRepere.exe') -and
            $proc.ExecutablePath -and
            $proc.ExecutablePath.StartsWith($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
            $null = $ids.Add([int]$proc.ProcessId)
        }
    }
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($proc in $all) {
            if ($proc.Name -eq 'llama-server.exe' -and $ids.Contains([int]$proc.ParentProcessId) -and
                $ids.Add([int]$proc.ProcessId)) { $changed = $true }
        }
    }
    foreach ($proc in $all) {
        if ($proc.Name -eq 'llama-server.exe' -and $proc.CommandLine -and
            $proc.CommandLine.IndexOf($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
            $null = $ids.Add([int]$proc.ProcessId)
        }
    }
    return $ids
}

function Get-FastSample([System.Collections.Generic.HashSet[int]]$ids) {
    # PowerShell 7's System.Diagnostics.Process object does not expose
    # ReadTransferCount/WriteTransferCount.  Those cumulative counters live on
    # Win32_Process, so query all attributed PIDs in one CIM call per sample.
    $ioByPid = @{}
    if ($ids.Count -gt 0) {
        $filter = ($ids | ForEach-Object { "ProcessId=$_" }) -join ' OR '
        foreach ($cim in (Get-CimInstance Win32_Process -Filter $filter -ErrorAction SilentlyContinue)) {
            $ioByPid[[int]$cim.ProcessId] = $cim
        }
    }
    $rows = @()
    foreach ($pidValue in $ids) {
        $proc = Get-Process -Id $pidValue -ErrorAction SilentlyContinue
        if ($null -eq $proc) { continue }
        $cim = $ioByPid[$pidValue]
        $readBytes = if ($null -ne $cim -and $null -ne $cim.ReadTransferCount) { [int64]$cim.ReadTransferCount } else { [int64]0 }
        $writeBytes = if ($null -ne $cim -and $null -ne $cim.WriteTransferCount) { [int64]$cim.WriteTransferCount } else { [int64]0 }
        $rows += [pscustomobject]@{
            ProcessName = $proc.ProcessName
            Pid = $proc.Id
            WorkingSetBytes = [int64]$proc.WorkingSet64
            PeakWorkingSetBytes = [int64]$proc.PeakWorkingSet64
            PrivateCommitBytes = [int64]$proc.PrivateMemorySize64
            PagedMemoryBytes = [int64]$proc.PagedMemorySize64
            CpuSeconds = [double]$proc.TotalProcessorTime.TotalSeconds
            ReadBytes = $readBytes
            WriteBytes = $writeBytes
            Handles = [int]$proc.HandleCount
            Threads = [int]$proc.Threads.Count
        }
    }
    return $rows
}

$startModels = Invoke-Cli @('models')
$startStatus = Invoke-Cli @('index-status')
$startPing = Invoke-Cli @('ping')
$runStart = Get-Date
$ids = Get-AttributedProcessIds
$lastRefresh = Get-Date
$samples = New-Object 'System.Collections.Generic.List[object]'
$csvPath = Join-Path $OutDir 'samples.csv'
$csvWriter = [System.IO.StreamWriter]::new($csvPath, $false, [System.Text.UTF8Encoding]::new($false))
$csvWriter.AutoFlush = $true
$csvWriter.WriteLine('elapsed_ms,sampled_at,process,pid,working_set_bytes,peak_working_set_bytes,private_commit_bytes,paged_memory_bytes,cpu_seconds,read_bytes,write_bytes,handles,threads,system_avail_phys_bytes,system_avail_pagefile_bytes')
$invariant = [System.Globalization.CultureInfo]::InvariantCulture
$lastLiveWrite = 0
$watch = [System.Diagnostics.Stopwatch]::StartNew()
$nextSample = 0
while ($watch.Elapsed.TotalSeconds -lt $DurationSeconds) {
    if (($watch.Elapsed.TotalMilliseconds -ge $nextSample)) {
        $now = Get-Date
        if (($now - $lastRefresh).TotalSeconds -ge $RefreshPidsSeconds -or $ids.Count -eq 0) {
            $ids = Get-AttributedProcessIds
            $lastRefresh = $now
        }
        $mem = [PsMemProbe]::Snapshot()
        $elapsed = [int64]$watch.ElapsedMilliseconds
        foreach ($row in Get-FastSample $ids) {
            $samples.Add([pscustomobject]@{
                elapsed_ms = $elapsed
                sampled_at = $now.ToUniversalTime().ToString('o')
                process = $row.ProcessName
                pid = $row.Pid
                working_set_bytes = $row.WorkingSetBytes
                peak_working_set_bytes = $row.PeakWorkingSetBytes
                private_commit_bytes = $row.PrivateCommitBytes
                paged_memory_bytes = $row.PagedMemoryBytes
                cpu_seconds = $row.CpuSeconds
                read_bytes = $row.ReadBytes
                write_bytes = $row.WriteBytes
                handles = $row.Handles
                threads = $row.Threads
                system_avail_phys_bytes = [int64]$mem[1]
                system_avail_pagefile_bytes = [int64]$mem[3]
            })
            $csvWriter.WriteLine([string]::Format($invariant,
                '{0},{1},{2},{3},{4},{5},{6},{7},{8},{9},{10},{11},{12},{13},{14}',
                $elapsed, $now.ToUniversalTime().ToString('o'), $row.ProcessName, $row.Pid,
                $row.WorkingSetBytes, $row.PeakWorkingSetBytes, $row.PrivateCommitBytes,
                $row.PagedMemoryBytes, ([double]$row.CpuSeconds).ToString('R', $invariant), $row.ReadBytes,
                $row.WriteBytes, $row.Handles, $row.Threads, $mem[1], $mem[3]))
        }
        if (($elapsed - $lastLiveWrite) -ge 60000) {
            $lastLiveWrite = $elapsed
            $latestTick = ($samples | Measure-Object elapsed_ms -Maximum).Maximum
            $latest = @($samples | Where-Object { $_.elapsed_ms -eq $latestTick })
            $live = [ordered]@{
                updated_at = $now.ToUniversalTime().ToString('o')
                elapsed_ms = $elapsed
                samples = $samples.Count
                working_set_sum_bytes = [int64](($latest | Measure-Object working_set_bytes -Sum).Sum)
                private_commit_sum_bytes = [int64](($latest | Measure-Object private_commit_bytes -Sum).Sum)
                system_avail_phys_bytes = [int64]$mem[1]
                processes = @($latest | ForEach-Object {
                    [ordered]@{ process = $_.process; pid = $_.pid; working_set_bytes = $_.working_set_bytes; private_commit_bytes = $_.private_commit_bytes; cpu_seconds = $_.cpu_seconds; threads = $_.threads; handles = $_.handles }
                })
            }
            [System.IO.File]::WriteAllText((Join-Path $OutDir 'summary-live.json'), ($live | ConvertTo-Json -Depth 5), [System.Text.UTF8Encoding]::new($false))
        }
        $nextSample += $SampleMs
    }
    Start-Sleep -Milliseconds 50
}
$runEnd = Get-Date
$endModels = Invoke-Cli @('models')
$endStatus = Invoke-Cli @('index-status')

$csvWriter.Flush()
$csvWriter.Dispose()
[System.IO.File]::WriteAllText((Join-Path $OutDir 'models-start.txt'), $startModels.text + "`n", [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'models-end.txt'), $endModels.text + "`n", [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'index-status-start.txt'), $startStatus.text + "`n", [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText((Join-Path $OutDir 'index-status-end.txt'), $endStatus.text + "`n", [System.Text.UTF8Encoding]::new($false))

$perProcess = [ordered]@{}
foreach ($group in ($samples | Group-Object process)) {
    $rows = @($group.Group | Sort-Object elapsed_ms)
    $last = $rows[-1]
    $first = $rows[0]
    $cpuDelta = [double]$last.cpu_seconds - [double]$first.cpu_seconds
    $wall = [math]::Max(0.001, (($runEnd - $runStart).TotalSeconds))
    $perProcess[$group.Name] = [ordered]@{
        samples = $rows.Count
        pid_last = [int]$last.pid
        working_set_last_bytes = [int64]$last.working_set_bytes
        working_set_peak_seen_bytes = [int64](($rows | Measure-Object working_set_bytes -Maximum).Maximum)
        private_commit_last_bytes = [int64]$last.private_commit_bytes
        private_commit_peak_seen_bytes = [int64](($rows | Measure-Object private_commit_bytes -Maximum).Maximum)
        cpu_seconds_delta = [math]::Round($cpuDelta, 3)
        cpu_cores_avg = [math]::Round($cpuDelta / $wall, 3)
        read_bytes_delta = [int64]$last.read_bytes - [int64]$first.read_bytes
        write_bytes_delta = [int64]$last.write_bytes - [int64]$first.write_bytes
        handles_last = [int]$last.handles
        threads_last = [int]$last.threads
    }
}
$aggregate = [ordered]@{
    samples = $samples.Count
    wall_seconds = [math]::Round(($runEnd - $runStart).TotalSeconds, 3)
    working_set_last_bytes = [int64](($samples | Where-Object { $_.elapsed_ms -eq ($samples | Measure-Object elapsed_ms -Maximum).Maximum } | Measure-Object working_set_bytes -Sum).Sum)
    working_set_peak_sum_bytes = [int64](($samples | Group-Object elapsed_ms | ForEach-Object { ($_.Group | Measure-Object working_set_bytes -Sum).Sum } | Measure-Object -Maximum).Maximum)
    private_commit_peak_sum_bytes = [int64](($samples | Group-Object elapsed_ms | ForEach-Object { ($_.Group | Measure-Object private_commit_bytes -Sum).Sum } | Measure-Object -Maximum).Maximum)
    cpu_seconds_delta_sum = [math]::Round((($samples | Group-Object process | ForEach-Object { $g=$_.Group|Sort-Object elapsed_ms; [double]$g[-1].cpu_seconds-[double]$g[0].cpu_seconds }) | Measure-Object -Sum).Sum, 3)
}
$system = [PsMemProbe]::Snapshot()
$summary = [ordered]@{
    schema = 'resource-probe-v1'
    label = $Label
    staging_root = $StagingRoot
    started_at = $runStart.ToUniversalTime().ToString('o')
    ended_at = $runEnd.ToUniversalTime().ToString('o')
    duration_seconds = [math]::Round(($runEnd - $runStart).TotalSeconds, 3)
    sample_ms = $SampleMs
    ping = $startPing.text
    models_start = $startModels.text
    models_end = $endModels.text
    index_status_start = $startStatus.text
    index_status_end = $endStatus.text
    system_total_phys_bytes = [int64]$system[0]
    system_avail_phys_bytes_end = [int64]$system[1]
    aggregate = $aggregate
    per_process = $perProcess
    note = 'working_set_bytes is resident RAM; private_commit_bytes is private commit, not resident RAM.'
}
[System.IO.File]::WriteAllText((Join-Path $OutDir 'summary.json'),
    ($summary | ConvertTo-Json -Depth 8), [System.Text.UTF8Encoding]::new($false))

if ($StopWhenDone) {
    foreach ($name in @('OmniRepere.exe','personal-searchd.exe','personal-indexd.exe','personal-queryd.exe','llama-server.exe')) {
        Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
            Where-Object {
                $_.Name -eq $name -and
                (($_.ExecutablePath -and $_.ExecutablePath.StartsWith($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase)) -or
                 ($_.CommandLine -and $_.CommandLine.IndexOf($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase) -ge 0))
            } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    }
}

$summary | ConvertTo-Json -Depth 6
