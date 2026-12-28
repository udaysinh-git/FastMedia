# Lets the shell of Windows, which is the Explorer, copy a file or paste into a folder.
param([string]$Verb, [string]$Path)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$full = (Resolve-Path $Path).Path
$shell = New-Object -ComObject Shell.Application
$folder = $shell.NameSpace((Split-Path $full))
$folder.ParseName((Split-Path $full -Leaf)).InvokeVerb($Verb)

# The shell works while messages are handled.
function Wait-Shell([int]$Seconds, [scriptblock]$Until) {
    foreach ($step in 1..(10 * $Seconds)) {
        [System.Windows.Forms.Application]::DoEvents()
        if (& $Until) { return $true }
        Start-Sleep -Milliseconds 100
    }
    return $false
}

if ($Verb -ne 'copy') {
    $null = Wait-Shell 5 { $false }
    exit
}
$there = { [System.Windows.Forms.Clipboard]::GetFileDropList().Contains($full) }
if (Wait-Shell 15 $there) {
    Write-Output 'The shell has copied the file'
} else {
    Set-Clipboard -Path $full
    Write-Output 'PowerShell has copied the file, since the shell did not'
}
Set-Content -Path copied -Value yes
# What the shell has copied is gone after this window.
$null = Wait-Shell 60 { $false }
