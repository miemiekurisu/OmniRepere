[CmdletBinding()]
param(
    [string[]]$Roots = @(
        'E:\Pictures',
        'Z:\Library\电影3\Paranormal Activity (2007)',
        'Y:\data1\complete\music'
    ),
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [string]$StagingRoot,
    [switch]$NoGui,
    [switch]$SkipRoots,
    [switch]$ForceStop,
    [switch]$StopOnly,
    [int]$PingTimeoutSeconds = 180,
    [switch]$IndexTiming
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

$config = Join-Path $StagingRoot 'config.toml'
$ps = Join-Path $StagingRoot 'ps.exe'
$gui = Join-Path $StagingRoot 'OmniRepere.exe'
$daemon = Join-Path $StagingRoot 'personal-searchd.exe'

function Get-StagingProcesses {
    $root = [regex]::Escape($StagingRoot)
    Get-CimInstance Win32_Process |
        Where-Object {
            $_.Name -in @('personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'OmniRepere.exe', 'llama-server.exe') -and
            (($_.ExecutablePath -and ($_.ExecutablePath.Equals($StagingRoot, [System.StringComparison]::OrdinalIgnoreCase) -or $_.ExecutablePath.StartsWith($StagingRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase))) -or
             ($_.CommandLine -and $_.CommandLine -match $root))
        }
}

function Stop-StagingProcesses {
    # Stop parents first so the supervisor cannot relaunch a backend while we
    # are still tearing the process tree down, then stop remaining children.
    $order = @('OmniRepere.exe', 'personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'llama-server.exe')
    $deadline = (Get-Date).AddSeconds(15)
    do {
        $live = @(Get-StagingProcesses)
        if ($live.Count -eq 0) { return }
        foreach ($name in $order) {
            $live | Where-Object { $_.Name -eq $name } |
                ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $deadline)
    $left = @(Get-StagingProcesses)
    if ($left.Count -gt 0) {
        $pids = ($left | ForEach-Object { "$($_.Name):$($_.ProcessId)" }) -join ', '
        throw "staging processes survived forced stop: $pids"
    }
}

$existing = @(Get-StagingProcesses)
if ($StopOnly) {
    if ($existing.Count -eq 0) {
        [ordered]@{ staging_root = $StagingRoot; stopped = $true; running = @() } | ConvertTo-Json -Depth 4
        return
    }
    Stop-StagingProcesses
    [ordered]@{ staging_root = $StagingRoot; stopped = $true; running = @(Get-StagingProcesses) } | ConvertTo-Json -Depth 4
    return
}

foreach ($path in @($config, $ps, $gui, $daemon)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "staging payload incomplete: $path (run Stage.ps1)"
    }
}

. (Join-Path $StagingRoot 'staging-env.ps1')

# Opt-in ingest probe (crates/ps-engine/src/index_timing.rs): every lane span emits one
# INFO line with its microsecond duration.  Deliberately off by default - one line per
# lane per object is cheap over hundreds of files and ruinous over a million (AGENTS.md
# hot-path rule), so a performance run has to ask for it.
if ($IndexTiming) {
    $env:PS_INDEX_TIMING = '1'
}

# A cold start pings before the daemon has had a chance to create its pipe, and ps.exe writes that
# failure to stderr.  Under $ErrorActionPreference = 'Stop' the first stderr line is a terminating
# NativeCommandError, so the retry loop never ran a second time and Run-Staging.ps1 could never
# start a stack that was not already up.  Every CLI call therefore goes through one helper that
# treats a non-zero exit as data, not as an exception.
function Invoke-StagingCli {
    param([string[]]$CliArgs)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $text = (& $script:ps $script:config @CliArgs 2>&1 | Out-String)
        [pscustomobject]@{ Exit = $LASTEXITCODE; Text = $text }
    }
    finally {
        $ErrorActionPreference = $previous
    }
}

if ($existing.Count -gt 0) {
    if (-not $ForceStop) {
        $pids = ($existing | ForEach-Object { "$($_.Name):$($_.ProcessId)" }) -join ', '
        throw "staging processes already running ($pids); rerun with -ForceStop or -StopOnly"
    }
    Stop-StagingProcesses
}

$startedAt = Get-Date
if ($NoGui) {
    Start-Process -FilePath $daemon -ArgumentList $config -WorkingDirectory $StagingRoot | Out-Null
}
else {
    # The GUI is intentionally launched without any backend: App.cpp must
    # discover personal-searchd.exe beside itself and start it.
    Start-Process -FilePath $gui -WorkingDirectory $StagingRoot | Out-Null
}

$pingDeadline = $startedAt.AddSeconds($PingTimeoutSeconds)
$pong = $null
while ((Get-Date) -lt $pingDeadline) {
    $ping = Invoke-StagingCli @('ping')
    if ($ping.Exit -eq 0) { $pong = $ping.Text; break }
    Start-Sleep -Milliseconds 250
}
if (-not $ping -or $ping.Exit -ne 0) {
    throw "staging backend did not answer within $PingTimeoutSeconds s: $(if ($ping) { $ping.Text } else { 'no attempt' })"
}
$pingMs = [int]((Get-Date) - $startedAt).TotalMilliseconds

$added = @()
if (-not $SkipRoots) {
    $listed = (Invoke-StagingCli @('roots', 'list')).Text
    foreach ($root in $Roots) {
        if (-not (Test-Path -LiteralPath $root -PathType Container)) {
            Write-Warning "root unavailable, skipped: $root"
            continue
        }
        $normalized = [System.IO.Path]::GetFullPath($root)
        if ($listed.IndexOf($normalized, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
            continue
        }
        $attempt = Invoke-StagingCli @('roots', 'add', $normalized)
        if ($attempt.Exit -ne 0) { throw "roots add failed: $root :: $($attempt.Text.Trim())" }
        $added += $normalized
    }
}

[ordered]@{
    staging_root = $StagingRoot
    configuration = $Configuration
    endpoint = $env:PS_GUI_ENDPOINT
    ping_ms = $pingMs
    pong = ($pong | Out-String).Trim()
    roots_added = $added
    roots = (Invoke-StagingCli @('roots', 'list')).Text.Trim()
    index = (Invoke-StagingCli @('index-status')).Text.Trim()
    models = (Invoke-StagingCli @('models')).Text.Trim()
    index_timing = [bool]$IndexTiming
} | ConvertTo-Json -Depth 4
