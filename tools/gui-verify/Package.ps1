[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [string]$Version = '1.1.0-beta',
    [string]$OutRoot,
    # Emit the all-in-one bundle (application + models in one archive).  The
    # default emits an application archive plus a separate models pack, so a
    # 1.3 GB model payload is not re-shipped with every binary change.
    [switch]$WithModels,
    # Package source tree.  Defaults to the staging tree; a caller that must not
    # disturb a live staging index can point this at a snapshot holding the same
    # layout (runtime/, models/, binaries) with fresh build outputs.
    [string]$Source,
    # Legacy switch from the first beta packaging: emit only the application
    # archive.  That is the default now, so this switch changes nothing; it is
    # accepted so older scripts keep working.
    [switch]$WithoutModels,
    # Runs the archive guards against synthetic zips and exits.  This is the
    # regression check for the 1.9 GB archive: it proves both the layout and
    # the size guard actually fire.
    [switch]$SelfCheck
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($WithModels -and $WithoutModels) {
    throw '-WithModels and -WithoutModels are mutually exclusive'
}

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
if (-not $OutRoot) {
    $OutRoot = Join-Path $tmpRoot 'artifacts'
}
$OutRoot = [System.IO.Path]::GetFullPath($OutRoot)
if (-not $OutRoot.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar,
        [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "package output escaped _tmp: $OutRoot"
}

$source = if ($Source) {
    [System.IO.Path]::GetFullPath($Source)
} else {
    [System.IO.Path]::GetFullPath(
        (Join-Path $tmpRoot ("staging\OmniRepere\" + $Configuration)))
}
if (-not $source.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar,
        [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "package source escaped _tmp: $source"
}
if (-not (Test-Path -LiteralPath $source -PathType Container)) {
    throw "staging tree missing: $source (run tools/gui-verify/Build-Staging.ps1 first)"
}
foreach ($name in @('OmniRepere.exe', 'personal-searchd.exe', 'personal-indexd.exe',
        'personal-queryd.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $name) -PathType Leaf)) {
        throw "staged binary missing: $name (run tools/gui-verify/Build-Staging.ps1 first)"
    }
}
$modelsSource = Join-Path $source 'models'
if (-not (Test-Path -LiteralPath $modelsSource)) {
    throw "staging tree has no models/: $modelsSource"
}

# `data/` is the user's index and is created on first launch.  `staging.env`
# pins absolute _tmp paths, so a packaged install must rely on the defaults:
# GUI endpoint \\.\pipe\personal-searchd.sock, daemon + config beside the exe.
#
# `manifest.json` is the staging build manifest (absolute _tmp paths and the
# commit that produced the tree); `OmniRepereNoHeap.*` are hard-link aliases
# the staging launcher uses to exercise the no-heap path.  Neither is payload:
# shipping them puts a stale build record and a duplicate GUI executable in
# the release, and the stale record makes support diagnostics lie about which
# commit the user is running.
$skipNames = @('data', 'staging.env', 'staging-env.ps1', 'manifest.json',
    'OmniRepereNoHeap.exe', 'OmniRepereNoHeap.pri')
$skipPatterns = @('*.pdb', '*.ilk', '*.exp', '*.lib', '*.log', '*.dmp')

# Size ceilings for the application archive.  The application tree is a fixed
# set of binaries plus runtime DLLs; the beta measured 261.9 MB extracted and
# 98.7 MB compressed.  A blown copy (for example walking a junction into the
# 1.3 GB model store) lands far above these numbers, so the ceilings catch it
# before anyone downloads the result.  Generous headroom keeps normal binary
# growth from tripping them.
$MaxApplicationTreeMb = 700
$MaxApplicationZipMb = 300

# Copies a staged tree, materialising junctions so a shipped tree owns real
# directories.  Never walks a junction without first resolving its target: a
# staged tree links models/ and runtime/ to the shared _tmp stores.
function Copy-Tree {
    param(
        [Parameter(Mandatory)][string]$From,
        [Parameter(Mandatory)][string]$To,
        [string[]]$Skip = @(),
        [string[]]$Patterns = @()
    )
    New-Item -ItemType Directory -Path $To -Force | Out-Null
    foreach ($entry in Get-ChildItem -LiteralPath $From -Force) {
        if ($Skip -contains $entry.Name) {
            continue
        }
        if (-not $entry.PSIsContainer) {
            $skipped = $false
            foreach ($pattern in $Patterns) {
                if ($entry.Name -like $pattern) {
                    $skipped = $true
                    break
                }
            }
            if ($skipped) {
                continue
            }
            Copy-Item -LiteralPath $entry.FullName -Destination (Join-Path $To $entry.Name) -Force
            continue
        }
        if ($entry.LinkType) {
            $target = [string]($entry.Target | Select-Object -First 1)
            if (-not $target) {
                throw "junction without a target: $($entry.FullName)"
            }
            Copy-Tree -From $target -To (Join-Path $To $entry.Name) -Skip $Skip -Patterns $Patterns
        }
        else {
            Copy-Tree -From $entry.FullName -To (Join-Path $To $entry.Name) -Skip $Skip -Patterns $Patterns
        }
    }
}

function Add-ReleaseDocs {
    param([Parameter(Mandatory)][string]$AppDir)
    foreach ($doc in @('README.md', 'LICENSE', 'THIRD_PARTY.md', 'MODEL_BOM.json', 'CHANGELOG.md')) {
        $docPath = Join-Path $repo $doc
        if (-not (Test-Path -LiteralPath $docPath -PathType Leaf)) {
            throw "release document missing: $docPath"
        }
        Copy-Item -LiteralPath $docPath -Destination (Join-Path $AppDir $doc) -Force
    }
}

function Add-Config {
    param([Parameter(Mandatory)][string]$AppDir)
    $config = @"
# OmniRepere $Version configuration generated by tools/gui-verify/Package.ps1.
#
# Relative paths resolve against the directory holding OmniRepere.exe: the
# supervisor pins its working directory to the install, so data/, models/ and
# runtime/ stay together when the folder moves.
[ipc]
# Keep the platform default name.  A packaged install has no staging.env,
# so the GUI falls back to \\.\pipe\personal-searchd.sock; the daemon must
# listen on exactly that pipe, and indexd_endpoint_for derives the
# historical personal-indexd ingest pipe from it.
endpoint_name = "personal-searchd.sock"

[data]
data_dir = "data"

[index]
# VLM caption (l2) stays off by default: it is the heavy generative lane and a
# fresh install must not spend CPU on background captions before the user asks.
# CLIP image vectors (l2_clip) are on: they are what make "find the dog in my
# photos" work at all, and they are a bounded per-image encode, not a generative
# job.  Both remain user-switchable in Settings > Advanced analysis.
l2 = false
l2_clip = true
video_frames = true
video_asr_seconds = 600
concepts = true
watch = "journal"
poll_interval_secs = 300

[search]
vector_min_similarity = 0.60
clip_min_similarity = 0.3
"@
    [System.IO.File]::WriteAllText(
        (Join-Path $AppDir 'config.toml'),
        $config,
        [System.Text.UTF8Encoding]::new($false))
}

function New-Manifest {
    param(
        [Parameter(Mandatory)][string]$RootDir,
        [Parameter(Mandatory)][string]$ManifestPath,
        [Parameter(Mandatory)][string]$Variant
    )
    $files = Get-ChildItem -LiteralPath $RootDir -Recurse -File -Force | Sort-Object FullName
    $totalBytes = ($files | Measure-Object -Sum Length).Sum
    if ($null -eq $totalBytes) {
        $totalBytes = 0
    }
    $entries = foreach ($file in $files) {
        [ordered]@{
            name = $file.FullName.Substring($RootDir.Length + 1).Replace('\', '/')
            bytes = $file.Length
            sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    $manifest = [ordered]@{
        version = $Version
        variant = $Variant
        configuration = $Configuration
        generated_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        source_staging = $source
        total_files = $files.Count
        total_bytes = $totalBytes
        files = $entries
    }
    [System.IO.File]::WriteAllText(
        $ManifestPath,
        ($manifest | ConvertTo-Json -Depth 4),
        [System.Text.UTF8Encoding]::new($false))
}

function New-Zip {
    param(
        [Parameter(Mandatory)][string]$Source,
        [Parameter(Mandatory)][string]$ZipPath,
        # True when the archive must expose $Source's contents at its root
        # instead of nesting them under $Source's directory name.
        [bool]$ContentsAtRoot = $false
    )
    if (Test-Path -LiteralPath $ZipPath) {
        [System.IO.File]::Delete([System.IO.Path]::GetFullPath($ZipPath))
    }
    if ($ContentsAtRoot) {
        Compress-Archive -Path (Join-Path $Source '*') -DestinationPath $ZipPath -CompressionLevel Optimal
    }
    else {
        Compress-Archive -LiteralPath $Source -DestinationPath $ZipPath -CompressionLevel Optimal
    }
}

# Refuses to emit an archive whose layout contradicts its variant.  An
# accidental `-LiteralPath` over a staging tree (or a future edit that drops a
# skip entry) would otherwise ship the user's index or a duplicate 1.3 GB
# model store inside the application zip, which nobody notices until download.
function Assert-ZipLayout {
    param(
        [Parameter(Mandatory)][string]$ZipPath,
        [Parameter(Mandatory)][string]$Variant
    )
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        # Compress-Archive on Windows writes backslash separators.  Normalising
        # here is what makes the checks below actually fire: without it every
        # pattern misses and the guard silently accepts a wrong payload.
        $names = @($zip.Entries | ForEach-Object { $_.FullName.Replace('\', '/') })
    }
    finally {
        $zip.Dispose()
    }
    $hasModels = @($names | Where-Object { $_ -match '(^|/)models/' }).Count -gt 0
    $hasData = @($names | Where-Object { $_ -match '(^|/)data/' }).Count -gt 0
    if ($hasData) {
        throw "archive must never carry a user index (data/): $ZipPath"
    }
    switch ($Variant) {
        'application' {
            if ($hasModels) {
                throw "application archive must not carry models/: $ZipPath"
            }
        }
        'models' {
            if (-not $hasModels) {
                throw "models archive must expose models/ at its root: $ZipPath"
            }
        }
        'full' {
            if (-not $hasModels) {
                throw "full archive must carry models/: $ZipPath"
            }
        }
        default {
            throw "unknown archive variant: $Variant"
        }
    }
    if ($Variant -eq 'models') {
        # Only the pack's own readme may sit next to models/.  Any other
        # root-level file (MODEL_BOM.json, README.md, ...) also exists in the
        # application archive and would collide on extract.
        $extraDocs = @($names | Where-Object {
            $_ -notmatch '/' -and $_ -ne 'MODELS-README.txt'
        })
        if ($extraDocs.Count -gt 0) {
            throw "models archive repeats release documents ($($extraDocs -join ', ')): $ZipPath"
        }
    }
}

# Refuses to emit an application archive past a fixed size ceiling.  Layout
# checks already reject a stray models/ or data/ entry, but only a size bound
# catches a payload that grew without adding an unexpected top-level folder
# (duplicated runtime trees, stray crash dumps, a copy that followed a link
# into a shared cache).  Models and full bundles are exempt: their payload is
# legitimately large and covered by MODEL_BOM.json.
function Assert-ZipSize {
    param(
        [Parameter(Mandatory)][string]$ZipPath,
        [Parameter(Mandatory)][string]$Variant,
        [double]$MaxTreeMb = $MaxApplicationTreeMb,
        [double]$MaxZipMb = $MaxApplicationZipMb
    )
    if ($Variant -ne 'application') {
        return
    }
    $zipBytes = (Get-Item -LiteralPath $ZipPath).Length
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        $treeBytes = 0L
        foreach ($entry in $zip.Entries) {
            $treeBytes += $entry.Length
        }
    }
    finally {
        $zip.Dispose()
    }
    $treeMb = [math]::Round($treeBytes / 1MB, 2)
    $zipMb = [math]::Round($zipBytes / 1MB, 2)
    if ($treeBytes -gt $MaxTreeMb * 1MB) {
        throw "application archive unpacks to $treeMb MB, above the ${MaxTreeMb} MB ceiling: $ZipPath"
    }
    if ($zipBytes -gt $MaxZipMb * 1MB) {
        throw "application archive is $zipMb MB, above the ${MaxZipMb} MB ceiling: $ZipPath"
    }
    Write-Host "application archive: $zipMb MB compressed, $treeMb MB unpacked"
}

function Reset-PackageDir {
    param([Parameter(Mandatory)][string]$Path)
    if (Test-Path -LiteralPath $Path) {
        # Junction-aware cleanup: a staged payload must never be walked through
        # a junction into the shared _tmp stores.
        $resolved = [System.IO.Path]::GetFullPath($Path)
        if (-not $resolved.StartsWith($OutRoot + [System.IO.Path]::DirectorySeparatorChar,
                [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "refusing to clean outside the package root: $resolved"
        }
        [System.IO.Directory]::Delete($resolved, $true)
    }
    New-Item -ItemType Directory -Path $Path -Force | Out-Null
}

# Builds the application directory tree and returns the app dir.
function New-ApplicationTree {
    param(
        [Parameter(Mandatory)][string]$PackageRoot,
        [Parameter(Mandatory)][bool]$IncludeModels
    )
    $appDir = Join-Path $PackageRoot 'OmniRepere'
    Reset-PackageDir -Path $PackageRoot
    $appSkip = $skipNames
    if (-not $IncludeModels) {
        $appSkip = $skipNames + 'models'
    }
    Copy-Tree -From $source -To $appDir -Skip $appSkip -Patterns $skipPatterns
    if (Test-Path -LiteralPath (Join-Path $appDir 'data')) {
        throw "package must not carry an index: $((Join-Path $appDir 'data'))"
    }
    $requiredNames = if ($IncludeModels) { @('models', 'runtime', 'OmniRepere.exe') } else { @('runtime', 'OmniRepere.exe') }
    foreach ($required in $requiredNames) {
        if (-not (Test-Path -LiteralPath (Join-Path $appDir $required))) {
            throw "package is missing $required"
        }
    }
    Add-Config -AppDir $appDir
    Add-ReleaseDocs -AppDir $appDir
    if (-not $IncludeModels) {
        $note = @"
OmniRepere $Version (application only)

This archive intentionally omits models/.  Lightweight index and search work
without it; heavy analysis lanes stay unavailable until the companion pack
OmniRepere-$Version-models-win64.zip is extracted into the folder holding
OmniRepere.exe so that OmniRepere\models\ exists.  MODEL_BOM.json lists the
exact model files and their hashes.
"@
        [System.IO.File]::WriteAllText(
            (Join-Path $appDir 'MODELS-NOT-INCLUDED.txt'),
            $note,
            [System.Text.UTF8Encoding]::new($false))
    }
    return $appDir
}

# Builds a standalone models pack whose zip root holds `models/`, so extracting
# it next to OmniRepere.exe yields the layout the supervisor expects.
function New-ModelsTree {
    param([Parameter(Mandatory)][string]$PackageRoot)
    Reset-PackageDir -Path $PackageRoot
    # Three things in the shared staging store are not retail payload:
    # bge-small-zh-v1.5 is the retired ADR-MODEL-006 text embedder kept only
    # for rollback (the shipped embedder is multilingual-e5-small at
    # models/onnx_model_quantized.onnx); dolphin/test_wavs and ppocr/sample1.jpg
    # are integration/bench fixtures.  None is a catalog entry, so model
    # readiness never probes them and the product never opens them.  Shipping
    # them pads the pack and invites confusion about which model is live.
    $modelsSkip = @('bge-small-zh-v1.5', 'test_wavs', 'sample1.jpg')
    Copy-Tree -From $modelsSource -To (Join-Path $PackageRoot 'models') -Skip $modelsSkip -Patterns $skipPatterns
    # llama.cpp ships with the application archive under runtime/llama.  A
    # staging tree may also carry a full upstream release under models/vlm/bin
    # from earlier bench work: that is ~60 MB of CLI tools (llama-bench,
    # llama-cli, llama-quantize, ...) plus a second copy of every runtime DLL.
    # Shipping it would make the model pack a binary payload too, so drop it.
    # ps-engine already probes models/vlm, then models/vlm/bin, then
    # <exe_dir>/runtime/llama, so the bundled copy remains reachable.
    $vlmBin = Join-Path $PackageRoot 'models\vlm\bin'
    if (Test-Path -LiteralPath $vlmBin) {
        Remove-Item -LiteralPath $vlmBin -Recurse -Force
    }
    # MODEL_BOM.json ships once, in the application archive.  Repeating it
    # here makes `extract models pack into the install dir` fail on an
    # already-existing MODEL_BOM.json, which is exactly what a green-install
    # upgrade does.
    $bom = Join-Path $repo 'MODEL_BOM.json'
    if (-not (Test-Path -LiteralPath $bom -PathType Leaf)) {
        throw "release document missing: $bom"
    }
    $note = @"
OmniRepere $Version model pack

Extract this archive into the folder that holds OmniRepere.exe so the tree
becomes OmniRepere\models\... .  The supervisor resolves models/ relative to
its own executable, so no configuration change is needed.

The application archive (OmniRepere-$Version-win64.zip) is fully usable
without this pack: lightweight index and search keep working, and heavy
analysis lanes report a missing-model error until models/ is present.

Model licenses and hashes: MODEL_BOM.json in the application archive.
This pack is weights only.  The llama.cpp runtime that hosts the VLM lives in
the application archive under runtime/llama, so there is exactly one copy of
llama-server on disk.

This pack deliberately does not repeat release documents, so it can be
extracted over an existing install without overwriting them.
"@
    [System.IO.File]::WriteAllText(
        (Join-Path $PackageRoot 'MODELS-README.txt'),
        $note,
        [System.Text.UTF8Encoding]::new($false))
    return $PackageRoot
}

# Creates a zip from "name::content" pairs without shelling out, so the guard
# test can control entry separators exactly.
function New-CheckZip {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][object[]]$Entries
    )
    if (Test-Path -LiteralPath $Path) {
        [System.IO.File]::Delete([System.IO.Path]::GetFullPath($Path))
    }
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::Open(
        $Path, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($pair in $Entries) {
            $parts = $pair.Split('::')
            $entry = $archive.CreateEntry($parts[0])
            $writer = [System.IO.StreamWriter]::new($entry.Open())
            try {
                $writer.Write($parts[1])
            }
            finally {
                $writer.Dispose()
            }
        }
    }
    finally {
        $archive.Dispose()
    }
}

function Expect-GuardThrow {
    param(
        [Parameter(Mandatory)][scriptblock]$Action,
        [Parameter(Mandatory)][string]$Because
    )
    try {
        & $Action
    }
    catch {
        Write-Host "selftest ok: $Because"
        return
    }
    throw "selftest failed: guard accepted a payload it must reject ($Because)"
}

# Exercises the guards with synthetic archives.  Entry names carry both
# separators on purpose: Compress-Archive writes backslashes on Windows, and a
# guard that only understands forward slashes is vacuous.
function Assert-PackageSelfCheck {
    $dir = Join-Path $tmpRoot 'package-selftest'
    if (Test-Path -LiteralPath $dir) {
        [System.IO.Directory]::Delete($dir, $true)
    }
    New-Item -ItemType Directory -Path $dir -Force | Out-Null

    $app = Join-Path $dir 'app-good.zip'
    New-CheckZip -Path $app -Entries @(
        'OmniRepere/OmniRepere.exe::x',
        'OmniRepere/runtime/onnxruntime.dll::x')
    Assert-ZipLayout -ZipPath $app -Variant 'application'
    Assert-ZipSize -ZipPath $app -Variant 'application'
    Write-Host 'selftest ok: application archive without models/ is accepted'

    $appModels = Join-Path $dir 'app-with-models.zip'
    New-CheckZip -Path $appModels -Entries @(
        'OmniRepere/OmniRepere.exe::x',
        'OmniRepere\models\clip\text_tower.onnx::x')
    Expect-GuardThrow -Because 'application archive carrying models/' -Action {
        Assert-ZipLayout -ZipPath $appModels -Variant 'application'
    }

    $appData = Join-Path $dir 'app-with-data.zip'
    New-CheckZip -Path $appData -Entries @(
        'OmniRepere/OmniRepere.exe::x',
        'OmniRepere\data\index.db::x')
    Expect-GuardThrow -Because 'archive carrying a user index under data/' -Action {
        Assert-ZipLayout -ZipPath $appData -Variant 'application'
    }

    $models = Join-Path $dir 'models-good.zip'
    New-CheckZip -Path $models -Entries @(
        'models\clip\text_tower.onnx::x',
        'MODELS-README.txt::x')
    Assert-ZipLayout -ZipPath $models -Variant 'models'
    Write-Host 'selftest ok: models pack exposing models/ at its root is accepted'

    $modelsDupDoc = Join-Path $dir 'models-with-bom.zip'
    New-CheckZip -Path $modelsDupDoc -Entries @(
        'models\clip\text_tower.onnx::x',
        'MODEL_BOM.json::x')
    Expect-GuardThrow -Because 'models pack repeating MODEL_BOM.json' -Action {
        Assert-ZipLayout -ZipPath $modelsDupDoc -Variant 'models'
    }

    $modelsFlat = Join-Path $dir 'models-flat.zip'
    New-CheckZip -Path $modelsFlat -Entries @('clip\text_tower.onnx::x')
    Expect-GuardThrow -Because 'models pack without a models/ root' -Action {
        Assert-ZipLayout -ZipPath $modelsFlat -Variant 'models'
    }

    Expect-GuardThrow -Because 'application archive above the size ceiling' -Action {
        Assert-ZipSize -ZipPath $app -Variant 'application' -MaxTreeMb 0.0001 -MaxZipMb 0.0001
    }

    [System.IO.Directory]::Delete($dir, $true)
    Write-Host 'package selftest: 7 checks passed'
}

if ($SelfCheck) {
    Assert-PackageSelfCheck
    exit 0
}

$results = @()

function Emit-PackageResult {
    param(
        [Parameter(Mandatory)][string]$Variant,
        [Parameter(Mandatory)][string]$PackageName,
        [Parameter(Mandatory)][string]$RootDir,
        [Parameter(Mandatory)][string]$RepoRootDir,
        [bool]$ContentsAtRoot = $false
    )
    $zipPath = Join-Path $OutRoot ($PackageName + '-win64.zip')
    $manifestPath = Join-Path $OutRoot ($PackageName + '-manifest.json')
    New-Manifest -RootDir $RepoRootDir -ManifestPath $manifestPath -Variant $Variant
    New-Zip -Source $RootDir -ZipPath $zipPath -ContentsAtRoot $ContentsAtRoot
    Assert-ZipLayout -ZipPath $zipPath -Variant $Variant
    Assert-ZipSize -ZipPath $zipPath -Variant $Variant
    $zip = Get-Item -LiteralPath $zipPath
    $zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $files = Get-ChildItem -LiteralPath $RepoRootDir -Recurse -File -Force
    $bytes = ($files | Measure-Object -Sum Length).Sum
    if ($null -eq $bytes) {
        $bytes = 0
    }
    $script:results += [ordered]@{
        variant = $Variant
        package = $PackageName
        root_dir = $RootDir
        zip = $zipPath
        zip_bytes = $zip.Length
        zip_mb = [math]::Round($zip.Length / 1MB, 2)
        zip_sha256 = $zipHash
        files = $files.Count
        bytes = $bytes
        manifest = $manifestPath
    }
}

if ($WithModels) {
    $packageName = "OmniRepere-$Version-full"
    $packageRoot = Join-Path $OutRoot $packageName
    $appDir = New-ApplicationTree -PackageRoot $packageRoot -IncludeModels $true
    Emit-PackageResult -Variant 'full' -PackageName $packageName -RootDir $appDir -RepoRootDir $appDir
}
else {
    $appName = "OmniRepere-$Version"
    $appRoot = Join-Path $OutRoot $appName
    $appDir = New-ApplicationTree -PackageRoot $appRoot -IncludeModels $false
    Emit-PackageResult -Variant 'application' -PackageName $appName -RootDir $appDir -RepoRootDir $appDir

    if (-not $WithoutModels) {
        $modelsName = "OmniRepere-$Version-models"
        $modelsRoot = Join-Path $OutRoot $modelsName
        $modelsDir = New-ModelsTree -PackageRoot $modelsRoot
        Emit-PackageResult -Variant 'models' -PackageName $modelsName -RootDir $modelsDir -RepoRootDir $modelsDir -ContentsAtRoot $true
        # The pack duplicates the shared model store on disk.  Once the archive
        # and manifest exist the unpacked copy is disposable, so a repeat
        # packaging run does not accumulate another 1.3 GB under _tmp.
        [System.IO.Directory]::Delete($modelsDir, $true)
        $results[-1]['root_dir_removed'] = $true
    }
}

$results | ConvertTo-Json -Depth 4
