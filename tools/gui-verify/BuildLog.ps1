# Reads a build.log written by Build.ps1 and reports the two numbers a "the production build is
# warning-free" statement needs: how many warnings the log carries, and how many translation units the
# invocation actually compiled.  It lives beside, not inside, Build.ps1 so that BuildLogTests.ps1 can
# exercise the same code the driver runs instead of a copy that quietly drifts away from it.

function ConvertFrom-GuiBuildLogBytes {
    # Turns the bytes of a build log into text without being told the encoding, because the encoding
    # depends on which shell redirected MSBuild and the driver is runnable from more than one.
    # An empty log is a legal input -- a redirected run that produced nothing -- so the collection has
    # to be allowed to be empty even though the parameter itself is required.
    param([Parameter(Mandatory = $true)][AllowEmptyCollection()][byte[]]$Bytes)
    if ($Bytes.Length -ge 3 -and $Bytes[0] -eq 0xEF -and $Bytes[1] -eq 0xBB -and $Bytes[2] -eq 0xBF) {
        return [Text.Encoding]::UTF8.GetString($Bytes, 3, $Bytes.Length - 3)
    }
    if ($Bytes.Length -ge 2 -and $Bytes[0] -eq 0xFF -and $Bytes[1] -eq 0xFE) {
        return [Text.Encoding]::Unicode.GetString($Bytes, 2, $Bytes.Length - 2)
    }
    if ($Bytes.Length -ge 2 -and $Bytes[0] -eq 0xFE -and $Bytes[1] -eq 0xFF) {
        return [Text.Encoding]::BigEndianUnicode.GetString($Bytes, 2, $Bytes.Length - 2)
    }
    # No byte-order mark.  ASCII is ASCII in a single-byte codepage and in UTF-8 alike, so Latin-1 keeps
    # the patterns below intact for both and drops or invents no byte either way.  Unmarked UTF-16 is
    # the one case the bytes cannot settle on their own, so it is recognised by where the NULs sit --
    # the high half of most ASCII code units -- rather than by guessing, and the two byte orders are
    # told apart by which half carries them.
    $oddNul = 0
    $evenNul = 0
    for ($i = 0; $i -lt $Bytes.Length; $i = $i + 1) {
        if ($Bytes[$i] -ne 0) { continue }
        if ($i % 2) { $oddNul = $oddNul + 1 } else { $evenNul = $evenNul + 1 }
    }
    if ($oddNul -gt $evenNul) { return [Text.Encoding]::Unicode.GetString($Bytes) }
    if ($evenNul -gt $oddNul) { return [Text.Encoding]::BigEndianUnicode.GetString($Bytes) }
    [Text.Encoding]::GetEncoding(28591).GetString($Bytes)
}

function Measure-GuiBuildLog {
    param([Parameter(Mandatory = $true)][string]$Path)
    # Which encoding build.log carries is a property of whoever redirected it, not of MSBuild.  Both
    # routes are measured on this host, on this script: the -Rebuild run that captured the process
    # output holds UTF-8 and starts 0D 0A (_tmp/build/gui/audit1022full/Release/build.log), while the
    # incremental run redirected by Windows PowerShell 5.1 holds UTF-16LE with a byte-order mark and
    # starts FF FE (_tmp/build/gui/audit1022g/Release/build.log).  Reading a UTF-16 log one byte per
    # character interleaves a NUL between every character, so the patterns below match nothing and a
    # log that was never read is reported as "0 warnings, 0 units": an absent attestation dressed up
    # as a passing one.  That is what happened on 2026-10-22, so the encoding now comes from the bytes.
    $bytes = [IO.File]::ReadAllBytes($Path)
    $text = ConvertFrom-GuiBuildLogBytes -Bytes $bytes
    # A correctly decoded MSBuild log holds no NUL.  NUL after decoding means the sniff guessed, and a
    # guessed decode has to fail loudly rather than hand back a count that reads like a clean build.
    if ($text.IndexOf([char]0) -ge 0) {
        throw "Unrecognised build log encoding in $Path; refusing to report a warning count."
    }
    $codes = [ordered]@{}
    $warnings = 0
    foreach ($match in [regex]::Matches($text, 'warning ([A-Z]+[0-9]+)')) {
        $warnings = $warnings + 1
        $code = $match.Groups[1].Value
        if ($codes.Contains($code)) { $codes[$code] = $codes[$code] + 1 }
        else { $codes[$code] = 1 }
    }
    # A build that recompiled nothing reports zero warnings without having earned it, so the number of
    # compiled translation units travels beside the count and a whole-tree statement visibly needs
    # -Rebuild.  Compile lines are matched on the file name alone: it is the one part of such a line
    # that does not depend on the language of the diagnostics.  Counting them per line keeps the
    # result equal to what a reader tallying the log by eye would get.
    $compiledUnits = 0
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match '^\s+\S+\.cpp\s*$') { $compiledUnits = $compiledUnits + 1 }
    }
    [ordered]@{
        warnings = $warnings
        warning_codes = $codes
        compiled_units = $compiledUnits
    }
}
