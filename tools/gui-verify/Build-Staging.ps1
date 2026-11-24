[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [ValidateRange(1, 8)][int]$Jobs = 4,
    [switch]$Rebuild,
    [switch]$SkipGui,
    [switch]$SkipRust,
    [switch]$Offline,
    # Forwarded to Stage.ps1: L2/VLM captions and L2-CLIP image vectors are
    # opt-in, and Stage.ps1 regenerates config.toml on every run, so without an
    # explicit switch a staging build silently turns advanced analysis off.
    # Forwarded to Stage.ps1; see Stage.ps1 for the watch-mode semantics.
    [ValidateSet('auto', 'poll', 'slow', 'journal')][string]$Watch = 'journal',
    [switch]$AdvancedAnalysis,
    # Forwarded to Stage.ps1: copy models/runtime into the staged tree so the
    # result is a movable green-install layout instead of a junction farm.
    [switch]$SelfContained,
    # Forwarded to Stage.ps1: stage against an alternative model store, e.g. an
    # empty one, to reproduce a brand-new install for first-run testing.
    [string]$ModelsSource
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
$release = $Configuration -eq 'Release'
$cargoProfile = if ($release) { 'release' } else { 'debug' }
$targetDir = [System.IO.Path]::GetFullPath((Join-Path $repo ("_tmp\target\" + $cargoProfile)))
$staging = [System.IO.Path]::GetFullPath((Join-Path $repo ("_tmp\staging\OmniRepere\" + $Configuration)))
$sherpaDir = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp\runtime\sherpa'))

if (-not $staging.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging output escaped _tmp: $staging"
}
if (-not $sherpaDir.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "sherpa runtime escaped _tmp: $sherpaDir"
}

# A stub ps-asr build reports ASR as uncompiled even when every model file is
# present.  The staging pipeline therefore refuses to build without the real
# runtime; the env var is also what ps-asr/build.rs gates on.
$sherpaNames = @('sherpa-onnx-c-api.dll', 'sherpa-onnx-c-api.dylib', 'libsherpa-onnx-c-api.so')
$sherpaLib = $sherpaNames | ForEach-Object { Join-Path $sherpaDir $_ } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
if (-not $sherpaLib) {
    throw "sherpa runtime missing under $sherpaDir (need one of: $($sherpaNames -join ', '))"
}
if (-not (Test-Path -LiteralPath (Join-Path $sherpaDir 'onnxruntime.dll') -PathType Leaf) -and
    -not (Test-Path -LiteralPath (Join-Path $sherpaDir 'libonnxruntime.so') -PathType Leaf)) {
    throw "onnxruntime runtime missing under $sherpaDir"
}

$started = Get-Date
$env:SHERPA_ONNX_DLL_DIR = $sherpaDir

if (-not $SkipRust) {
    Write-Host "[staging] cargo build $cargoProfile (SHERPA_ONNX_DLL_DIR=$sherpaDir)"
    $cargoArgs = @('build', '-p', 'ps-daemon', '-p', 'ps-queryd', '-p', 'ps-indexd', '-p', 'ps-cli')
    if ($release) { $cargoArgs += '--release' }
    if ($Offline) { $cargoArgs += '--offline' }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
}

if (-not $SkipGui) {
    $buildArgs = @('-NoProfile', '-File', (Join-Path $PSScriptRoot 'Build.ps1'),
        '-Configuration', $Configuration, '-Jobs', $Jobs)
    if ($Rebuild) { $buildArgs += '-Rebuild' }
    if ($Offline) { $buildArgs += '-Offline' }
    Write-Host '[staging] building native GUI'
    & pwsh @buildArgs
    if ($LASTEXITCODE -ne 0) { throw "GUI build failed ($LASTEXITCODE)" }
}

Write-Host '[staging] assembling staging tree'
$stageArgs = @('-NoProfile', '-File', (Join-Path $PSScriptRoot 'Stage.ps1'), '-Configuration', $Configuration)
if ($AdvancedAnalysis) { $stageArgs += '-AdvancedAnalysis' }
if ($SelfContained) { $stageArgs += '-SelfContained' }
if ($ModelsSource) { $stageArgs += @('-ModelsSource', $ModelsSource) }
$stageArgs += @('-Watch', $Watch)
& pwsh @stageArgs
if ($LASTEXITCODE -ne 0) { throw "Stage.ps1 failed ($LASTEXITCODE)" }

$rustExes = @('personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'ps.exe')
$guiSource = Join-Path $repo ("_tmp\build\gui\current\" + $Configuration + '\bin\OmniRepere.exe')

function Get-Sha256([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($stream)).Replace('-', '')
    }
    finally {
        $stream.Dispose()
    }
}

$problems = New-Object 'System.Collections.Generic.List[string]'
$artifacts = New-Object 'System.Collections.Generic.List[object]'

$pairs = @(@{ name = 'OmniRepere.exe'; source = $guiSource }) +
    ($rustExes | ForEach-Object { @{ name = $_; source = (Join-Path $targetDir $_) } })
foreach ($pair in $pairs) {
    $staged = Join-Path $staging $pair.name
    if (-not (Test-Path -LiteralPath $staged -PathType Leaf)) {
        $problems.Add("missing staged binary: $($pair.name)")
        continue
    }
    if (-not (Test-Path -LiteralPath $pair.source -PathType Leaf)) {
        $problems.Add("missing build output: $($pair.source)")
        continue
    }
    $stagedHash = Get-Sha256 $staged
    $sourceHash = Get-Sha256 $pair.source
    if ($stagedHash -ne $sourceHash) {
        $problems.Add("staged binary does not match fresh build output: $($pair.name)")
    }
    # Stage.ps1 copies with metadata preserved, so a staged copy must carry the
    # same timestamp as the fresh build output.  Comparing against script start
    # would falsely flag a GUI built minutes earlier and reused unchanged.
    $stagedTime = (Get-Item -LiteralPath $staged).LastWriteTimeUtc
    $sourceTime = (Get-Item -LiteralPath $pair.source).LastWriteTimeUtc
    if ([math]::Abs(($stagedTime - $sourceTime).TotalSeconds) -gt 2) {
        $problems.Add("staged binary timestamp differs from build output: $($pair.name)")
    }
    $artifacts.Add([ordered]@{
        name = $pair.name
        bytes = (Get-Item -LiteralPath $staged).Length
        sha256 = $stagedHash
        source = $pair.source
    })
}

$debris = Get-ChildItem -LiteralPath $staging -Recurse -File -Force |
    Where-Object { $_.Extension -in @('.pdb', '.ilk', '.exp', '.lib') }
if ($debris) {
    $problems.Add("build debris inside staging: $((@($debris | ForEach-Object Name)) -join ', ')")
}

$manifestPath = Join-Path $staging 'manifest.json'
if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    $problems.Add('manifest.json missing from staging')
}

$envPath = Join-Path $staging 'staging.env'
if (-not (Test-Path -LiteralPath $envPath -PathType Leaf)) {
    $problems.Add('staging.env missing from staging')
}

if ($problems.Count -gt 0) {
    $problems | ForEach-Object { Write-Host "[staging] FAIL $_" }
    throw "staging verification failed ($($problems.Count) problem(s))"
}

$summary = [ordered]@{
    configuration = $Configuration
    staging_root = $staging
    started_at = $started.ToUniversalTime().ToString('o')
    finished_at = (Get-Date).ToUniversalTime().ToString('o')
    sherpa_dir = $sherpaDir
    sherpa_compiled_gate = $env:SHERPA_ONNX_DLL_DIR
    advanced_analysis = [bool]$AdvancedAnalysis
    commit = (& git -C $repo rev-parse HEAD)
    dirty = ((& git -C $repo status --porcelain | Measure-Object).Count -gt 0)
    artifacts = $artifacts
    debris = @()
}
$manifestOut = Join-Path $repo ("_tmp\build\staging-manifest-" + $Configuration.ToLowerInvariant() + '.json')
$summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $manifestOut -Encoding utf8
$summary | ConvertTo-Json -Depth 6
Write-Host "[staging] OK manifest=$manifestOut"
