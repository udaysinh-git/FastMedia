# Tests the zip and the installer on a machine without the build output.
param(
    [Parameter(Mandatory)] [string] $Packages,
    [Parameter(Mandatory)] [string] $Corpus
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
    if ($missing.ExitCode -eq 0) { throw 'A missing file was opened' }
}

$temp = Join-Path ([IO.Path]::GetTempPath()) "fastmedia-smoke-$PID"

$zip = Get-Item "$Packages\FastMedia-*.zip"
Expand-Archive $zip $temp
$portable = Join-Path $temp $zip.BaseName
if (-not (Test-Path "$portable\data" -PathType Container)) { throw 'The zip has no data folder' }
# The runner image has the Visual C++ runtime, so a program that needs it would start here anyway.
$bytes = [IO.File]::ReadAllBytes("$portable\fastmedia.exe")
if ([Text.Encoding]::ASCII.GetString($bytes) -match 'VCRUNTIME\d+\w*\.dll') {
    throw "fastmedia.exe needs $($Matches[0])"
}
Test-Pictures "$portable\fastmedia.exe"

$setup = Get-Item "$Packages\FastMedia-*-setup.exe"
$installed = Join-Path $temp 'installed'
Invoke-Checked $setup '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$installed`""
if (Test-Path "$installed\data") { throw 'The installed copy must not be portable' }
Test-Pictures "$installed\fastmedia.exe"

Invoke-Checked "$installed\unins000.exe" '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
# The uninstaller finishes in a copy of itself after the first process has ended.
$deadline = (Get-Date).AddSeconds(30)
while (Test-Path "$installed\fastmedia.exe") {
    if ((Get-Date) -gt $deadline) { throw 'The uninstaller left fastmedia.exe behind' }
    Start-Sleep -Milliseconds 500
}
Write-Host 'Zip and installer work'
