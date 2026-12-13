# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Original,
    [Parameter(Mandatory = $true, Position = 1)]
    [string]$Updated
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

foreach ($directory in @($Original, $Updated)) {
    if (-not (Test-Path -LiteralPath $directory -PathType Container)) {
        throw "Tutorial directory does not exist: $directory"
    }
}

$document = Join-Path $Updated 'TIMER_CALLBACKS.md'
if (-not (Test-Path -LiteralPath $document -PathType Leaf)) {
    $document = Join-Path $Updated 'README.md'
}
if (-not (Test-Path -LiteralPath $document -PathType Leaf)) {
    throw "Missing tutorial documentation: $document"
}

$diff = Get-Command diff.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $diff) {
    $diff = Get-Command diff -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
}
if (-not $diff) {
    throw 'GNU diff is required to generate tutorial differences.'
}

$arguments = @('-uNr', '-x', 'README.md', '-x', 'TIMER_CALLBACKS.md',
    '-x', 'README.CN.md', '-x', 'README.ES.md', '-x', 'kernel8.img',
    '-x', 'Cargo.lock', '-x', 'target', '--', $Original, $Updated)
$previousOutputEncoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $lines = @(& $diff.Source @arguments)
    $diffExitCode = $LASTEXITCODE
} finally {
    [Console]::OutputEncoding = $previousOutputEncoding
}
if ($diffExitCode -ne 0 -and $diffExitCode -ne 1) {
    throw "diff failed with exit code $diffExitCode; documentation was not changed."
}

$reader = [System.IO.StreamReader]::new((Resolve-Path -LiteralPath $document).Path, $true)
try {
    $content = $reader.ReadToEnd()
    $encoding = $reader.CurrentEncoding
} finally {
    $reader.Dispose()
}
if ($encoding.CodePage -eq 65001) {
    $stream = [System.IO.File]::OpenRead((Resolve-Path -LiteralPath $document).Path)
    try {
        $hasBom = $stream.ReadByte() -eq 0xEF -and $stream.ReadByte() -eq 0xBB -and $stream.ReadByte() -eq 0xBF
    } finally {
        $stream.Dispose()
    }
    $encoding = [System.Text.UTF8Encoding]::new($hasBom)
}
$newlineMatch = [regex]::Match($content, '\r\n|\n|\r')
$newline = if ($newlineMatch.Success) { $newlineMatch.Value } else { [Environment]::NewLine }
$header = '## Diff to previous'
$headerMatch = [regex]::Match($content, '(?m)^## Diff to previous[^\r\n]*')
$originalText = if ($headerMatch.Success) { $content.Substring(0, $headerMatch.Index) } else { $content }
$originalText = $originalText.TrimEnd("`r", "`n")

$processed = foreach ($line in $lines) {
    $line = $line -replace '[12][90][127][0-9]-[0-9][0-9]-[0-9][0-9] .*', ''
    $line = $line.TrimEnd() -replace '%', 'modulo'
    if ($line.StartsWith('diff -uNr ')) {
        $line = $line -replace '^diff -uNr (?:-x [^ ]+ )+-- ', 'diff -uNr '
        ''
    }
    $line
}
$output = $originalText + $newline + $newline + $header + $newline + '```diff' + $newline +
    ($processed -join $newline) + $newline + $newline + '```' + $newline
[System.IO.File]::WriteAllText((Resolve-Path -LiteralPath $document).Path, $output, $encoding)
