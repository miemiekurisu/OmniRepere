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
    [string]$ModelsSource,
    # Forwarded to Stage.ps1: keep the models/ and runtime/ directories already
    # inside the staged tree and refresh only the payload.  Rebuilding a UAT
    # tree must not delete or re-link weights the user downloaded in place.
    [switch]$PreserveStagedAssets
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

# llama.cpp travels inside the application package: catalog.rs marks the artifact
# BUNDLED, so the model panel deliberately offers no download for it and the
# engine resolves it from <exe_dir>/runtime/llama.  Without this assembly step a
# brand-new install that downloads every artifact the UI offers still cannot open
# the VLM lane, and the diagnostic used to blame the weights.
$llamaDir = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp\runtime\llama'))
if (-not $llamaDir.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "llama.cpp runtime escaped _tmp: $llamaDir"
}
$llamaRequired = @(
    'llama-server.exe', 'llama-server-impl.dll', 'llama.dll', 'llama-common.dll',
    'mtmd.dll', 'ggml.dll', 'ggml-base.dll', 'ggml-rpc.dll', 'libomp.dll',
    'LICENSE-LLVM-OpenMP'
)
function Get-MissingLlamaFile([string]$Dir) {
    if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { return @($llamaRequired) }
    @($llamaRequired | Where-Object { -not (Test-Path -LiteralPath (Join-Path $Dir $_) -PathType Leaf) })
}
$missing = @(Get-MissingLlamaFile $llamaDir)
if ($missing.Count -gt 0) {
    # The runtime is a build input we already keep in the working cache; seed it
    # from there instead of asking the user to place files by hand.
    $llamaSeed = @((Join-Path $repo '_tmp\models\vlm\bin'), (Join-Path $repo '_tmp\models-fresh\vlm\bin')) |
        Where-Object { Test-Path -LiteralPath (Join-Path $_ 'llama-server.exe') -PathType Leaf } |
        Select-Object -First 1
    if ($llamaSeed) {
        New-Item -ItemType Directory -Path $llamaDir -Force | Out-Null
        # Every ggml-cpu dispatch build travels with ggml.dll: which one loads is
        # chosen at runtime from the host instruction set, so a subset breaks
        # older CPUs.
        foreach ($cpu in @(Get-ChildItem -LiteralPath $llamaSeed -File -Filter 'ggml-cpu-*.dll')) {
            Copy-Item -LiteralPath $cpu.FullName -Destination $llamaDir -Force
        }
        foreach ($name in $llamaRequired) {
            $from = Join-Path $llamaSeed $name
            if (Test-Path -LiteralPath $from -PathType Leaf) {
                Copy-Item -LiteralPath $from -Destination $llamaDir -Force
            }
        }
        Write-Host "[staging] seeded llama.cpp runtime from $llamaSeed"
    }
}
New-Item -ItemType Directory -Path $llamaDir -Force | Out-Null
# The MIT notice is authored in-repo, so the shipped package carries it even when
# the binaries were seeded from a cache that never had a notice file.
Copy-Item -LiteralPath (Join-Path $repo 'third_party\llama.cpp\LICENSE') -Destination (Join-Path $llamaDir 'LICENSE-llama.cpp') -Force
$missing = @(Get-MissingLlamaFile $llamaDir)
if ($missing.Count -gt 0) {
    throw ('llama.cpp runtime incomplete under ' + $llamaDir + ': missing ' + ($missing -join ', ') +
        '. Extract the official Windows llama.cpp build (server + ggml + libomp) into _tmp\models\vlm\bin and re-run.')
}
if (@(Get-ChildItem -LiteralPath $llamaDir -File -Filter 'ggml-cpu-*.dll').Count -eq 0) {
    throw "llama.cpp runtime incomplete: no ggml-cpu-*.dll dispatch build under $llamaDir"
}
Write-Host "[staging] llama.cpp runtime ready under $llamaDir"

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

# A build-script env is not a build result.  SHERPA_ONNX_DLL_DIR above only makes
# *this* cargo invocation compile the real FFI; artifacts a previous invocation
# left in the profile dir are silently reused when nothing about their own inputs
# changed, and Stage.ps1 assembles whatever is there.  The result shipped as a
# "release" build whose ps_asr::SHERPA_RUNTIME_COMPILED is false: the model panel
# then offers every ASR artifact for download while speech can never start.
# Observed 2026-11-25 -- queryd answered the model panel with the stub message
# even though this script had exported the env, because the staged queryd.exe
# predated the export.  Cargo records the exact cfg each build-script run emitted,
# and the newest record for a profile is the one its current artifacts came from.
$asrRecordDir = Join-Path $targetDir 'build'
$asrRecords = @(Get-ChildItem -LiteralPath $asrRecordDir -Directory -Filter 'ps-asr-*' -ErrorAction SilentlyContinue |
    ForEach-Object { Join-Path $_.FullName 'output' } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Sort-Object { (Get-Item -LiteralPath $_).LastWriteTimeUtc } -Descending)
if ($asrRecords.Count -eq 0) {
    throw "no ps-asr build-script record under $asrRecordDir; cannot prove the staged binaries carry the sherpa runtime"
}
if (-not (Select-String -LiteralPath $asrRecords[0] -Pattern 'cargo:rustc-cfg=with_sherpa' -Quiet)) {
    throw ("ps-asr was last compiled without SHERPA_ONNX_DLL_DIR, so the staged binaries would be the ASR stub " +
        "(record: $($asrRecords[0])). Rebuild the Rust crates with the env this script exports.")
}
Write-Host "[staging] ps-asr compiled with the sherpa runtime ($($asrRecords[0]))"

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
if ($PreserveStagedAssets) { $stageArgs += '-PreserveStagedAssets' }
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

# SettingsWindow.cpp owns a hand-written, name-based Connect specialization.
# When a new XAML control or Click handler is added to the resource but not to
# that table, the page still renders while the FFmpeg card's controls stay
# unbound; the linker then drops the unreachable handlers and a hash check still
# passes because the staged copy matches the broken build output.  Check the
# source table first, then assert one literal that only those handlers introduce.
$settingsSource = Join-Path $repo 'apps/ps-gui-native/SettingsWindow.cpp'
$settingsControls = @(
    'OnboardingCard', 'OnboardingAddFolderButton',
    'OnboardingLaterButton', 'OnboardingDismissButton',
    'MediaToolsDot', 'MediaToolsStatusText',
    'MediaToolsDownloadButton', 'MediaToolsOpenFolderButton',
    'MediaToolsRecheckButton'
)
foreach ($controlName in $settingsControls) {
    $connectorPattern = 'name == L"' + $controlName + '"'
    if (-not (Select-String -LiteralPath $settingsSource -Pattern $connectorPattern -SimpleMatch -Quiet)) {
        $problems.Add("SettingsWindow::Connect is missing $controlName")
    }
}

function Test-Utf16Literal([string]$Path, [string]$Literal) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $needle = [Text.Encoding]::Unicode.GetBytes($Literal)
    if ($needle.Length -eq 0 -or $bytes.Length -lt $needle.Length) { return $false }
    $limit = $bytes.Length - $needle.Length
    for ($i = 0; $i -le $limit; $i++) {
        if ($bytes[$i] -ne $needle[0]) { continue }
        $matched = $true
        for ($j = 1; $j -lt $needle.Length; $j++) {
            if ($bytes[$i + $j] -ne $needle[$j]) { $matched = $false; break }
        }
        if ($matched) { return $true }
    }
    return $false
}

if (-not (Test-Utf16Literal $guiSource '正在重新检测 FFmpeg/FFprobe')) {
    $problems.Add('GUI binary is missing the media-tool handlers; check SettingsWindow::Connect and rebuild the GUI')
}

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
    llama_runtime_dir = $llamaDir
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
