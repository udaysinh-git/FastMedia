# Lets the shell of Windows, which is the Explorer, copy a file or paste into a folder.
param([string]$Verb, [string]$Path)
$ErrorActionPreference = 'Stop'
$full = (Resolve-Path $Path).Path
$shell = New-Object -ComObject Shell.Application
$folder = $shell.NameSpace((Split-Path $full))
$folder.ParseName((Split-Path $full -Leaf)).InvokeVerb($Verb)
Add-Type -AssemblyName System.Windows.Forms
# The shell works while this window handles messages, and a copied file is gone after it.
foreach ($step in 1..$(if ($Verb -eq 'copy') { 600 } else { 50 })) {
    [System.Windows.Forms.Application]::DoEvents()
    Start-Sleep -Milliseconds 100
}
