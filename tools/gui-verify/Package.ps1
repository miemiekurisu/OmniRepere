[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [string]$Version = '1.1.0-beta',
    [string]$OutRoot,
    # Ship the application tree without models/.  The default package carries
    # models/ so an offline install works out of the box; this switch exists
    # only to produce a small artifact for review/comparison.
    [switch]$WithoutModels
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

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

$source = [System.IO.Path]::GetFullPath(
    (Join-Path $tmpRoot ("staging\OmniRepere\" + $Configuration)))
if (-not (Test-Path -LiteralPath $source -PathType Container)) {
    throw "staging tree missing: $source (run tools/gui-verify/Build-Staging.ps1 first)"
}
foreach ($name in @('OmniRepere.exe', 'personal-searchd.exe', 'personal-indexd.exe',
        'personal-queryd.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $name) -PathType Leaf)) {
        throw "staged binary missing: $name (run tools/gui-verify/Build-Staging.ps1 first)"
    }
}

$variantSuffix = if ($WithoutModels) { '-nomodels' } else { '' }
$packageName = "OmniRepere-$Version$variantSuffix"
$packageRoot = Join-Path $OutRoot $packageName
$appDir = Join-Path $packageRoot 'OmniRepere'
$zipPath = Join-Path $OutRoot ($packageName + '-win64.zip')
$manifestPath = Join-Path $OutRoot ($packageName + '-manifest.json')

if (Test-Path -LiteralPath $packageRoot) {
    # Junction-aware cleanup: a staged payload must never be walked through a
    # junction into the shared _tmp stores.
    $resolved = [System.IO.Path]::GetFullPath($packageRoot)
    if (-not $resolved.StartsWith($OutRoot + [System.IO.Path]::DirectorySeparatorChar,
            [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "refusing to clean outside the package root: $resolved"
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
New-Item -ItemType Directory -Path $appDir -Force | Out-Null

# `data/` is the user's index and is created on first launch.  `staging.env`
# pins absolute _tmp paths, so a packaged install must rely on the defaults:
# GUI endpoint \\.\pipe\personal-searchd.sock, daemon + config beside the exe.
$skipNames = @('data', 'staging.env', 'staging-env.ps1')
$skipPatterns = @('*.pdb', '*.ilk', '*.exp', '*.lib', '*.log', '*.dmp')

foreach ($entry in Get-ChildItem -LiteralPath $source -Force) {
    if ($skipNames -contains $entry.Name) {
        continue
    }
    if ($WithoutModels -and $entry.PSIsContainer -and $entry.Name -eq 'models') {
        continue
    }
    $skipped = $false
    foreach ($pattern in $skipPatterns) {
        if (-not $entry.PSIsContainer -and $entry.Name -like $pattern) {
            $skipped = $true
            break
        }
    }
    if ($skipped) {
        continue
    }
    $destination = Join-Path $appDir $entry.Name
    if ($entry.PSIsContainer) {
        if ($entry.LinkType) {
            # A staged tree junctions models/runtime into the shared _tmp
            # stores; a shippable tree owns real directories.
            $target = [string]($entry.Target | Select-Object -First 1)
            if (-not $target) {
                throw "junction without a target: $($entry.FullName)"
            }
            New-Item -ItemType Directory -Path $destination -Force | Out-Null
            Copy-Item -Path (Join-Path $target '*') -Destination $destination -Recurse -Force
        }
        else {
            Copy-Item -LiteralPath $entry.FullName -Destination $destination -Recurse -Force
        }
    }
    else {
        Copy-Item -LiteralPath $entry.FullName -Destination $destination -Force
    }
}

if (Test-Path -LiteralPath (Join-Path $appDir 'data')) {
    throw "package must not carry an index: $((Join-Path $appDir 'data'))"
}
$requiredNames = if ($WithoutModels) { @('runtime', 'OmniRepere.exe') } else { @('models', 'runtime', 'OmniRepere.exe') }
foreach ($required in $requiredNames) {
    if (-not (Test-Path -LiteralPath (Join-Path $appDir $required))) {
        throw "package is missing $required"
    }
}

if ($WithoutModels) {
    $note = @"
OmniRepere $Version (no models)

This package intentionally omits models/.  Place the model tree described by
MODEL_BOM.json into a sibling directory named models/ next to OmniRepere.exe
before launching; the supervisor resolves models/ relative to its own
executable.
"@
    [System.IO.File]::WriteAllText(
        (Join-Path $appDir 'MODELS-NOT-INCLUDED.txt'),
        $note,
        [System.Text.UTF8Encoding]::new($false))
}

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
l2 = false
l2_clip = false
video_frames = true
video_asr_seconds = 600
concepts = true
watch = "journal"
poll_interval_secs = 300

[search]
vector_min_similarity = 0.55
clip_min_similarity = 0.3
"@
[System.IO.File]::WriteAllText(
    (Join-Path $appDir 'config.toml'),
    $config,
    [System.Text.UTF8Encoding]::new($false))

foreach ($doc in @('README.md', 'LICENSE', 'THIRD_PARTY.md', 'MODEL_BOM.json', 'CHANGELOG.md')) {
    $docPath = Join-Path $repo $doc
    if (-not (Test-Path -LiteralPath $docPath -PathType Leaf)) {
        throw "release document missing: $docPath"
    }
    Copy-Item -LiteralPath $docPath -Destination (Join-Path $appDir $doc) -Force
}

$files = Get-ChildItem -LiteralPath $appDir -Recurse -File -Force | Sort-Object FullName
$totalBytes = ($files | Measure-Object -Sum Length).Sum
$entries = foreach ($file in $files) {
    [ordered]@{
        name = $file.FullName.Substring($appDir.Length + 1).Replace('\', '/')
        bytes = $file.Length
        sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}
$manifest = [ordered]@{
    version = $Version
    configuration = $Configuration
    generated_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    source_staging = $source
    total_files = $files.Count
    total_bytes = $totalBytes
    files = $entries
}
[System.IO.File]::WriteAllText(
    $manifestPath,
    ($manifest | ConvertTo-Json -Depth 4),
    [System.Text.UTF8Encoding]::new($false))

if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}
Compress-Archive -LiteralPath $appDir -DestinationPath $zipPath -CompressionLevel Optimal

$zip = Get-Item -LiteralPath $zipPath
$zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
[ordered]@{
    package = $packageName
    app_dir = $appDir
    zip = $zipPath
    zip_bytes = $zip.Length
    zip_sha256 = $zipHash
    files = $files.Count
    bytes = $totalBytes
    manifest = $manifestPath
} | ConvertTo-Json -Compress
