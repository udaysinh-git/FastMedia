; Installs for the current user, without admin rights. Compiled by `cargo xtask package`, which
; passes AppVersion, SourceDir, OutputDir and OutputName.

[Setup]
; Never change AppId: updates and removal find the installed copy through it.
AppId={{A05D44BB-5C0D-47B6-94AD-88D131D1F215}
AppName=FastMedia
AppVersion={#AppVersion}
AppPublisher=FastMedia
AppPublisherURL=https://github.com/udaysinh-git/FastMedia
VersionInfoVersion={#AppVersion}
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest
DefaultDirName={autopf}\FastMedia
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\fastmedia.exe
WizardStyle=modern dynamic
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
; The program gives Windows the same id, see crates/fm-platform/src/windows/mod.rs.
Name: "{autoprograms}\FastMedia"; Filename: "{app}\fastmedia.exe"; AppUserModelID: "FastMedia.FastMedia"

[Run]
Filename: "{app}\fastmedia.exe"; Description: "Start FastMedia"; Flags: nowait postinstall skipifsilent
