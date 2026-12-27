# Installs the pinned Inno Setup compiler into the given folder. The CI image has an older version.
param([Parameter(Mandatory)] [string] $Folder)
$ErrorActionPreference = 'Stop'

$url = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
$sha256 = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'

$setup = Join-Path ([IO.Path]::GetTempPath()) 'innosetup.exe'
Invoke-WebRequest $url -OutFile $setup
if ((Get-FileHash $setup -Algorithm SHA256).Hash -ne $sha256) { throw "Wrong hash for $url" }

$options = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=`"$Folder`""
$process = Start-Process $setup -ArgumentList $options -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "Inno Setup installer returned $($process.ExitCode)" }
if (-not (Test-Path "$Folder\ISCC.exe")) { throw "No ISCC.exe in $Folder" }
