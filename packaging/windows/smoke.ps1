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
        Invoke-Checked $Program "`"$($picture.FullName)`"", '--exit-after-first-frame'
    }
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
