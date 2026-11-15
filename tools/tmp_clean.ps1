# tmp_clean.ps1 - _tmp hygiene guard (regenerable-artifact policy)
#
# Why: a disk-full incident (D: 0 free, target/debug 49GB) blocked dev for a
# session. This script keeps <repo>/_tmp within the "everything regenerateable"
# contract: deleting all of _tmp must never break build or tests.
#
# Usage:
#   pwsh tools/tmp_clean.ps1                 # report only (sizes + cleanable list)
#   pwsh tools/tmp_clean.ps1 -Apply          # delete the full cleanable set (cold rebuild later)
#   pwsh tools/tmp_clean.ps1 -PruneBuild     # delete ONLY cargo incremental caches
#                                            # (keeps deps/*.rlib -> next build is warm, no cold rebuild)
#   pwsh tools/tmp_clean.ps1 -SystemTemp     # report + clean the user %TEMP% junk (3rd-party build residue)
#
# Free-space guard: warns below LOW_FREE_GB on the repo drive. Cache/venv
# artifacts are safe to delete while the daemon is NOT holding models open
# in _tmp/smoke (smoke/ is always kept).

[CmdletBinding()]
param(
    [switch]$Apply,
    [switch]$PruneBuild,
    [switch]$SystemTemp
)

$repo = Split-Path -Parent $PSScriptRoot
$tmp = Join-Path $repo '_tmp'
$LOW_FREE_GB = 20.0

function Get-DirSizeMB([string]$path) {
    if (-not (Test-Path $path)) { return 0 }
    [math]::Round(((Get-ChildItem $path -Recurse -File -ErrorAction SilentlyContinue |
        Measure-Object -Property Length -Sum).Sum) / 1MB, 1)
}

# ---- PruneBuild: incremental caches only (fast, keeps rlibs warm) ----
if ($PruneBuild) {
    $before = (Get-PSDrive (Get-Item $repo).PSDrive.Name).Free
    $freed = 0.0
    foreach ($profile in @('debug', 'test', 'release')) {
        $inc = Join-Path $tmp ("target/$profile/incremental" -replace '/', '\')
        if (Test-Path $inc) {
            $sz = (Get-ChildItem $inc -Recurse -File -ErrorAction SilentlyContinue |
                Measure-Object -Property Length -Sum).Sum
            Remove-Item -Recurse -Force $inc -ErrorAction SilentlyContinue
            $freed += $sz
        }
    }
    $after = (Get-PSDrive (Get-Item $repo).PSDrive.Name).Free
    "PruneBuild freed: $([math]::Round($freed/1GB,2))GB (deps kept, next build stays warm)"
    "Drive free: $([math]::Round($after/1GB,1))GB"
    exit 0
}

# ---- SystemTemp: 3rd-party residue in the user temp dir ----
# C/C++ build scripts (cmake/onnxruntime/opencv), cargo-install staging and
# app updaters dump into %TEMP% and never clean up. Safe to delete (files in
# use are skipped); run from a normal shell, no admin needed.
$tempPatterns = @('cargo-install*', 'DingTalkUpdate_*', 'opencode*', '0ksfsyyz*', 'cg-up-*', 'vscode-stable-*')
if ($SystemTemp) {
    $tempRoot = [System.IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') + '\'
    $before = (Get-PSDrive C).Free
    $freed = 0.0
    $removed = 0
    foreach ($pat in $tempPatterns) {
        foreach ($item in Get-ChildItem -LiteralPath $tempRoot -Force -Filter $pat -ErrorAction SilentlyContinue) {
            $full = [System.IO.Path]::GetFullPath($item.FullName)
            if (-not $full.StartsWith($tempRoot, [System.StringComparison]::OrdinalIgnoreCase)) { continue }
            $sz = (Get-ChildItem $full -Recurse -File -ErrorAction SilentlyContinue |
                Measure-Object -Property Length -Sum).Sum
            Remove-Item -LiteralPath $full -Recurse -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path -LiteralPath $full)) { $removed++; $freed += $sz }
        }
    }
    $after = (Get-PSDrive C).Free
    "SystemTemp removed=$removed accounted=$([math]::Round($freed/1GB,2))GB freed=$([math]::Round(($after-$before)/1GB,2))GB"
    "C: free $([math]::Round($after/1GB,1))GB"
    exit 0
}

# ---- default / -Apply: repo _tmp clean ----
$cleanable = @(
    '_tmp/downloads/emb-b',          # embeddings bakeoff artifacts (ADR-MODEL-005)
    '_tmp/downloads/vlm-openvino',   # bakeoff losers (final = vlm-lamacpp)
    '_tmp/downloads/vlm-ortgenai',   # bakeoff losers (final = vlm-lamacpp)
    '_tmp/vengenai',                 # probe/bakeoff python venvs (rebuildable)
    '_tmp/tests',                    # old test run dirs (generator rewrites)
    '_tmp/target',                   # cargo build output (target-dir in .cargo/config.toml)
    '_tmp/debug',                    # debug builds / scratch binaries
    '_tmp/bench',                    # benchmark intermediates
    '_tmp/dolphin-test',             # ASR experiments
    '_tmp/probe'                     # live probe outputs
)

# Subdirs that must survive -Apply (live UAT + validated model artifacts)
$Keep = $Apply ? @('_tmp/smoke', '_tmp/audit', '_tmp/e2e',
             '_tmp/scripts', '_tmp/bench-results', '_tmp/demo-corpus',
             '_tmp/downloads/vlm-lamacpp', '_tmp/downloads/sherpa-onnx-bin',
             '_tmp/downloads/ppocrv4', '_tmp/downloads/det-bench',
             '_tmp/downloads/bge-small-zh-v1.5', '_tmp/downloads/silero-vad',
             '_tmp/downloads/dolphin-sherpa')
          : @()

$report = foreach ($c in $cleanable) {
    $p = Join-Path $repo ($c -replace '/', '\')
    $sz = Get-DirSizeMB $p
    [PSCustomObject]@{ Path = $c; MB = $sz; Cleanable = ($sz -gt 0) }
}
$report | Sort-Object MB -Descending | Format-Table -AutoSize

$totalMB = [math]::Round(((Get-ChildItem $tmp -Recurse -File -ErrorAction SilentlyContinue |
    Measure-Object -Property Length -Sum).Sum) / 1MB, 0)
"_tmp total: ${totalMB}MB"

$drive = (Get-Item $repo).PSDrive.Name
$freeGB = [math]::Round((Get-PSDrive $drive).Free / 1GB, 1)
"Drive ${drive}: free ${freeGB}GB"
if ($freeGB -lt $LOW_FREE_GB) {
    Write-Warning "Free space below ${LOW_FREE_GB}GB - run with -Apply; cargo output lives in _tmp/target now and is part of the cleanable set"
}

if ($Apply) {
    foreach ($c in $cleanable) {
        $p = Join-Path $repo ($c -replace '/', '\')
        if (Test-Path $p) {
            Remove-Item -Recurse -Force $p -ErrorAction SilentlyContinue
            "deleted $c"
        }
    }
    $after = [math]::Round(((Get-ChildItem $tmp -Recurse -File -ErrorAction SilentlyContinue |
        Measure-Object -Property Length -Sum).Sum) / 1MB, 0)
    "_tmp after: ${after}MB"
    $freeGB2 = [math]::Round((Get-PSDrive $drive).Free / 1GB, 1)
    "Drive ${drive}: free ${freeGB2}GB"
}
