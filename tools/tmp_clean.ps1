# tmp_clean.ps1 — _tmp hygiene guard (regenerable-artifact policy)
#
# Why: a disk-full incident (D: 0 free, target/debug 49GB) blocked dev for a
# session. This script keeps <repo>/_tmp within the "everything regenerateable"
# contract: deleting all of _tmp must never break build or tests.
#
# Usage:
#   pwsh tools/tmp_clean.ps1           # report only (sizes + cleanable list)
#   pwsh tools/tmp_clean.ps1 -Apply    # delete the cleanable set
#
# Free-space guard: warns below LOW_FREE_GB on the repo drive. Cache/venv
# artifacts are safe to delete while the daemon is NOT holding models open
# in _tmp/smoke (smoke/ is always kept).

[CmdletBinding()]
param(
    [switch]$Apply
)

$repo = Split-Path -Parent $PSScriptRoot
$tmp = Join-Path $repo '_tmp'
$LOW_FREE_GB = 20.0

function Get-DirSizeMB([string]$path) {
    if (-not (Test-Path $path)) { return 0 }
    [math]::Round(((Get-ChildItem $path -Recurse -File -ErrorAction SilentlyContinue |
        Measure-Object -Property Length -Sum).Sum) / 1MB, 1)
}

# Subdirs that are re-generatable at any time (re-download / re-run / re-test)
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
$Keep = $apply ? @('_tmp/smoke', '_tmp/audit', '_tmp/e2e',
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
