[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Out,
    [int]$FileCount = 20000,
    [int]$Seed = 20261030,
    [ValidateSet('text', 'mixed', 'deep', 'wide')][string]$Profile = 'text',
    [int]$ContentBytes = 512,
    [int]$DuplicatePercent = 10,
    [switch]$EdgeMode,
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch { }

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
$Out = [System.IO.Path]::GetFullPath($Out)
if (-not $Out.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "corpus target must stay under _tmp: $Out"
}
if ($FileCount -lt 1 -or $FileCount -gt 2000000) { throw "FileCount out of range: $FileCount" }
if ($ContentBytes -lt 0 -or $ContentBytes -gt 1048576) { throw "ContentBytes out of range: $ContentBytes" }
if ($DuplicatePercent -lt 0 -or $DuplicatePercent -gt 100) { throw "DuplicatePercent out of range: $DuplicatePercent" }

if ([System.IO.Directory]::Exists($Out)) {
    if (-not $Force) { throw "corpus target already exists (use -Force to regenerate): $Out" }
    [System.IO.Directory]::Delete($Out, $true)
}

$drive = [System.IO.Path]::GetPathRoot($Out)
$driveInfo = [System.IO.DriveInfo]::new($drive)
$estimate = [int64]$FileCount * ([int64]4096 + [int64]$ContentBytes)
$required = [int64]($estimate * 1.3)
if ([int64]$driveInfo.AvailableFreeSpace -lt $required) {
    throw ("insufficient free space on {0}: need about {1} MB, have {2} MB" -f $drive,
        [int64]($required / 1MB), [int64]($driveInfo.AvailableFreeSpace / 1MB))
}

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.IO;
using System.Diagnostics;
using System.Text;

public static class CorpusGen
{
    public sealed class Result
    {
        public int Files;
        public long Bytes;
        public int Dirs;
        public double Ms;
        public int Duplicates;
        public int EdgeFiles;
    }

    private static ulong _state;

    private static uint NextU32()
    {
        _state ^= _state << 13;
        _state ^= _state >> 7;
        _state ^= _state << 17;
        return (uint)(_state >> 32);
    }

    private static int NextInt(int bound)
    {
        if (bound <= 0) { return 0; }
        return (int)(NextU32() % (uint)bound);
    }

    private static readonly string[] Words = new string[]
    {
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel",
        "india", "juliet", "kilo", "lima", "mike", "november", "oscar", "papa",
        "quebec", "romeo", "sierra", "tango", "uniform", "victor", "whiskey", "xray",
        "yankee", "zulu", "photo", "img", "dsc", "scan", "report", "invoice",
        "\u97F3\u4E50", "\u7535\u5F71", "\u626B\u63CF", "\u5BB6\u4EBA", "\u65E5\u8BB0", "\u7167\u7247"
    };

    private static readonly string[] Exts = new string[] { ".txt", ".md", ".log", ".json", ".csv", ".xml", ".ini" };
    private static readonly string[] MixedExts = new string[] { ".txt", ".md", ".txt", ".md", ".log", ".json", ".csv", ".jpg", ".png", ".pdf" };

    private static byte[] Body(int bytes, int variant)
    {
        if (bytes <= 0) { return Array.Empty<byte>(); }
        StringBuilder sb = new StringBuilder(bytes + 64);
        sb.Append("variant=").Append(variant).Append('\n');
        int line = 0;
        while (sb.Length < bytes)
        {
            sb.Append(line).Append(": ");
            for (int w = 0; w < 6; w++)
            {
                sb.Append(Words[NextInt(Words.Length)]).Append(' ');
            }
            sb.Append('\n');
            line++;
        }
        string text = sb.ToString();
        if (text.Length > bytes) { text = text.Substring(0, bytes); }
        return Encoding.UTF8.GetBytes(text);
    }

    public static Result Generate(string root, int count, int seed, string profile, int contentBytes, int dupPct, bool edge)
    {
        Stopwatch sw = Stopwatch.StartNew();
        _state = (ulong)(uint)seed | 0x9E3779B97F4A7C15UL;
        if (_state == 0) { _state = 0x9E3779B97F4A7C15UL; }
        Result result = new Result();

        Directory.CreateDirectory(root);

        List<string> dirs = new List<string>();
        int depthTarget = profile == "deep" ? 24 : (profile == "text" ? 4 : 1);
        if (profile == "wide")
        {
            string wide = Path.Combine(root, "wide");
            Directory.CreateDirectory(wide);
            dirs.Add(wide);
        }
        else if (profile == "deep")
        {
            string cur = root;
            dirs.Add(cur);
            for (int d = 0; d < depthTarget; d++)
            {
                cur = Path.Combine(cur, "d" + d.ToString("00"));
                Directory.CreateDirectory(cur);
                dirs.Add(cur);
            }
        }
        else
        {
            dirs.Add(root);
            int dirBudget = Math.Max(1, Math.Min(4096, count / 120));
            for (int d = 0; d < dirBudget; d++)
            {
                string name = "d" + d.ToString("0000");
                string full = Path.Combine(root, name);
                Directory.CreateDirectory(full);
                dirs.Add(full);
                if (d % 12 == 11)
                {
                    string sub = Path.Combine(full, "sub" + (d / 12).ToString("00"));
                    Directory.CreateDirectory(sub);
                    dirs.Add(sub);
                }
            }
        }
        result.Dirs = dirs.Count;

        string[] exts = profile == "mixed" ? MixedExts : Exts;
        int pool = 32;
        byte[][] poolBytes = new byte[pool][];
        for (int p = 0; p < pool; p++) { poolBytes[p] = Body(contentBytes, p); }

        for (int i = 0; i < count; i++)
        {
            string dir = dirs[i % dirs.Count];
            string ext = exts[NextInt(exts.Length)];
            string name = "f" + i.ToString("000000") + ext;
            string path = Path.Combine(dir, name);
            bool dup = (dupPct > 0) && (NextInt(100) < dupPct);
            byte[] data;
            if (dup)
            {
                data = poolBytes[NextInt(pool)];
                result.Duplicates++;
            }
            else
            {
                data = Body(contentBytes, i);
            }
            File.WriteAllBytes(path, data);
            result.Files++;
            result.Bytes += data.Length;
        }

        if (edge)
        {
            string edgeDir = Path.Combine(root, "_edge");
            Directory.CreateDirectory(edgeDir);
            result.Dirs++;

            string[] empty = new string[] { "empty.txt", "one_byte.txt", "no_ext", "space name.txt" };
            File.WriteAllBytes(Path.Combine(edgeDir, empty[0]), Array.Empty<byte>());
            File.WriteAllBytes(Path.Combine(edgeDir, empty[1]), new byte[] { 0x41 });
            File.WriteAllBytes(Path.Combine(edgeDir, empty[2]), Encoding.UTF8.GetBytes("no extension\n"));
            File.WriteAllBytes(Path.Combine(edgeDir, empty[3]), Encoding.UTF8.GetBytes("space name\n"));
            result.Files += 4;
            result.EdgeFiles += 4;

            string longBase = new string('a', 200);
            File.WriteAllBytes(Path.Combine(edgeDir, longBase + ".txt"), Encoding.UTF8.GetBytes("long name\n"));
            result.Files++;
            result.EdgeFiles++;

            string cjk = "\u4E2D\u6587\u6587\u4EF6\u540D\uFF08\u626B\u63CF\uFF09.txt";
            File.WriteAllBytes(Path.Combine(edgeDir, cjk), Encoding.UTF8.GetBytes("\u4E2D\u6587\u5185\u5BB9\n"));
            result.Files++;
            result.EdgeFiles++;

            string emoji = "\uD83D\uDCF7photo-\uD83C\uDF1F.txt";
            File.WriteAllBytes(Path.Combine(edgeDir, emoji), Encoding.UTF8.GetBytes("emoji name\n"));
            result.Files++;
            result.EdgeFiles++;

            string combining = "cafe\u0301-combining.txt";
            File.WriteAllBytes(Path.Combine(edgeDir, combining), Encoding.UTF8.GetBytes("combining\n"));
            result.Files++;
            result.EdgeFiles++;

            string prefixA = Path.Combine(edgeDir, "same_prefix_aaaaaaaa.txt");
            string prefixB = Path.Combine(edgeDir, "same_prefix_aaaaaaab.txt");
            File.WriteAllBytes(prefixA, Encoding.UTF8.GetBytes("prefix a\n"));
            File.WriteAllBytes(prefixB, Encoding.UTF8.GetBytes("prefix b\n"));
            result.Files += 2;
            result.EdgeFiles += 2;

            string dupName = "duplicate.txt";
            Directory.CreateDirectory(Path.Combine(edgeDir, "a"));
            Directory.CreateDirectory(Path.Combine(edgeDir, "b"));
            File.WriteAllBytes(Path.Combine(edgeDir, "a", dupName), Encoding.UTF8.GetBytes("same content duplicate\n"));
            File.WriteAllBytes(Path.Combine(edgeDir, "b", dupName), Encoding.UTF8.GetBytes("same content duplicate\n"));
            result.Files += 2;
            result.EdgeFiles += 2;
            result.Dirs += 2;
            result.Duplicates++;

            string readOnly = Path.Combine(edgeDir, "readonly.txt");
            File.WriteAllBytes(readOnly, Encoding.UTF8.GetBytes("read only\n"));
            try { File.SetAttributes(readOnly, FileAttributes.ReadOnly); } catch { }
            result.Files++;
            result.EdgeFiles++;
        }

        sw.Stop();
        result.Ms = sw.Elapsed.TotalMilliseconds;
        return result;
    }
}
"@

$result = [CorpusGen]::Generate($Out, $FileCount, $Seed, $Profile, $ContentBytes, $DuplicatePercent, $EdgeMode.IsPresent)

$manifestDir = [System.IO.Path]::GetFullPath((Join-Path $tmpRoot 'corpus'))
$null = [System.IO.Directory]::CreateDirectory($manifestDir)
$manifest = [ordered]@{
    out            = $Out
    seed           = $Seed
    requested      = $FileCount
    files          = $result.Files
    dirs           = $result.Dirs
    bytes          = $result.Bytes
    duplicates     = $result.Duplicates
    edge_files     = $result.EdgeFiles
    profile        = $Profile
    content_bytes  = $ContentBytes
    generated_ms   = [math]::Round($result.Ms, 1)
    files_per_sec  = if ($result.Ms -gt 0) { [math]::Round($result.Files * 1000.0 / $result.Ms, 1) } else { 0 }
    generated_at   = (Get-Date).ToString('o')
}
$manifestPath = Join-Path $manifestDir ((Split-Path -Leaf $Out) + '.manifest.json')
[System.IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 4), [System.Text.UTF8Encoding]::new($false))

Write-Host ("corpus: {0}" -f $Out) -ForegroundColor Green
Write-Host ("files={0} dirs={1} bytes={2} duplicates={3} edge={4} elapsed_ms={5} files_per_sec={6}" -f `
    $result.Files, $result.Dirs, $result.Bytes, $result.Duplicates, $result.EdgeFiles, `
    [math]::Round($result.Ms, 1), $manifest.files_per_sec)
Write-Host ("manifest: {0}" -f $manifestPath)
