# Tests the zip and the installer on a machine without the build output.
param(
    [Parameter(Mandatory)] [string] $Packages,
    [Parameter(Mandatory)] [string] $Corpus,
    [Parameter(Mandatory)] [string] $Video
)
$ErrorActionPreference = 'Stop'

function Invoke-Checked([string] $Program, [string[]] $Options) {
    Write-Host "$Program $Options"
    $process = Start-Process $Program -ArgumentList $Options -PassThru
    # Without a cached handle, ExitCode stays empty after the process ends.
    $null = $process.Handle
    if (-not $process.WaitForExit(60000)) {
        $process.Kill()
        throw "$Program did not exit within 60 s"
    }
    if ($process.ExitCode -ne 0) { throw "$Program returned $($process.ExitCode)" }
}

function Test-Pictures([string] $Program) {
    $pictures = Get-ChildItem $Corpus -File | Where-Object Extension -In '.jpg', '.png'
    if (-not $pictures) { throw "No pictures in $Corpus" }
    foreach ($picture in $pictures) {
        $timing = Join-Path $temp 'timing.json'
        Remove-Item $timing -ErrorAction Ignore
        $options = "`"$($picture.FullName)`"", '--exit-after-first-frame', '--timing-json', "`"$timing`""
        Invoke-Checked $Program $options
        $marks = Get-Content $timing -Raw | ConvertFrom-Json
        foreach ($mark in 'file_read', 'preview_ready', 'fit_ready', 'device_ready', 'first_present') {
            if ($null -eq $marks.$mark) { throw "$($picture.Name): $mark is missing in $(Get-Content $timing)" }
        }
        Write-Host "$($picture.Name): first picture after $($marks.first_present) ms"
    }
    $missing = Start-Process $Program 'missing.jpg', '--exit-after-first-frame' -PassThru
    $null = $missing.Handle
    if (-not $missing.WaitForExit(60000)) {
        $missing.Kill()
        throw 'The program waits for ever when the file is missing'
    }
    if ($missing.ExitCode -ne 1) { throw "The program returned $($missing.ExitCode) for a missing file, not 1" }
}

# Opens a file or folder until the program or its worker has the library in memory, and for some
# seconds after that.
function Test-Library([string] $Program, [string] $Open, [string] $Library, [string] $In = 'fastmedia') {
    $process = Start-Process $Program "`"$Open`"" -PassThru
    try {
        $deadline = (Get-Date).AddSeconds(60)
        do {
            if ($process.HasExited) { throw "The program ended with a video: $($process.ExitCode)" }
            if ((Get-Date) -gt $deadline) { throw "The program does not load $Library for $Open" }
            Start-Sleep -Milliseconds 500
            # A worker may end while it is looked at.
            $names = Get-Process $In -ErrorAction Ignore | ForEach-Object { try { $_.Modules.ModuleName } catch { } }
        } until ($names -contains $Library)
        Start-Sleep -Seconds 5
        if ($process.HasExited) { throw "The program ended with a video: $($process.ExitCode)" }
    }
    finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    }
    Write-Host "$Open opens with $Library"
}

# Plays a clip, and shows a folder with a thumbnail of it.
function Test-Video([string] $Program) {
    Test-Library $Program $Video 'libmpv-2.dll'
    $folder = Join-Path $temp 'films'
    New-Item $folder -ItemType Directory -Force | Out-Null
    Copy-Item $Video $folder
    Test-Library $Program $folder 'avformat-63.dll' 'fm-worker'
}

$temp = Join-Path ([IO.Path]::GetTempPath()) "fastmedia-smoke-$PID"

$zip = Get-Item "$Packages\FastMedia-*.zip"
Expand-Archive $zip $temp
$portable = Join-Path $temp $zip.BaseName
if (-not (Test-Path "$portable\data" -PathType Container)) { throw 'The zip has no data folder' }
# The runner image has the Visual C++ runtime, so a program that needs it would start here anyway.
foreach ($name in 'fastmedia.exe', 'fm-worker.exe') {
    $bytes = [IO.File]::ReadAllBytes("$portable\$name")
    if ([Text.Encoding]::ASCII.GetString($bytes) -match 'VCRUNTIME\d+\w*\.dll') {
        throw "$name needs $($Matches[0])"
    }
}
Test-Pictures "$portable\fastmedia.exe"
Test-Video "$portable\fastmedia.exe"

$setup = Get-Item "$Packages\FastMedia-*-setup.exe"
$installed = Join-Path $temp 'installed'
Invoke-Checked $setup '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$installed`""
if (Test-Path "$installed\data") { throw 'The installed copy must not be portable' }
Test-Pictures "$installed\fastmedia.exe"
Test-Video "$installed\fastmedia.exe"

Invoke-Checked "$installed\unins000.exe" '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
# The uninstaller finishes in a copy of itself after the first process has ended.
$deadline = (Get-Date).AddSeconds(30)
while (Test-Path "$installed\fastmedia.exe") {
    if ((Get-Date) -gt $deadline) { throw 'The uninstaller left fastmedia.exe behind' }
    Start-Sleep -Milliseconds 500
}
Write-Host 'Zip and installer work'
