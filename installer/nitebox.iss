; Inno Setup script for the Nitebox Windows installer.
;
; Don't run this by hand: scripts/make-installer.ps1 builds the app, stages
; the files and calls ISCC with the defines below.
;
;   AppVersion  e.g. 0.1.0
;   StageDir    folder holding nitebox.exe, libmpv-2.dll and the notices
;   VcRedist    path to vc_redist.x64.exe
;   OutDir      where Nitebox-Setup-<version>.exe goes
;
; User data lives in %APPDATA%\Nitebox and %LOCALAPPDATA%\Nitebox (the app moves
; it there from older Ardeo / MediaPlayer folders). The installer
; and uninstaller never touch those folders, so settings, library, add-ons
; and watch progress survive uninstall and reinstall.

#ifndef AppVersion
  #error AppVersion is not defined (use scripts/make-installer.ps1)
#endif
#ifndef StageDir
  #error StageDir is not defined (use scripts/make-installer.ps1)
#endif
#ifndef VcRedist
  #error VcRedist is not defined (use scripts/make-installer.ps1)
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif

#define AppName "Nitebox"
#define AppExe "nitebox.exe"
#define RepoUrl "https://github.com/howdydev/nitebox"

[Setup]
; Never change AppId: upgrades and the uninstaller find the install by it.
AppId={{514ED108-835E-4810-8E3B-5EC8FEE81037}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Nitebox contributors
AppPublisherURL={#RepoUrl}
AppSupportURL={#RepoUrl}/issues
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup
AppCopyright=GPL-3.0-or-later
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Program Files and the VC++ runtime both need admin rights.
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\crates\app-desktop\assets\nitebox.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
OutputDir={#OutDir}
OutputBaseFilename=Nitebox-Setup-{#AppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
; Close a running Nitebox before replacing its files.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#VcRedist}"; DestDir: "{tmp}"; DestName: "vc_redist.x64.exe"; Flags: deleteafterinstall; Check: VCRedistNeeded

[InstallDelete]
; Leftovers from builds named Ardeo (same AppId, so they upgrade in place).
Type: files; Name: "{app}\ardeo.exe"
Type: files; Name: "{autoprograms}\Ardeo.lnk"
Type: files; Name: "{autodesktop}\Ardeo.lnk"

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{tmp}\vc_redist.x64.exe"; Parameters: "/install /quiet /norestart"; StatusMsg: "Installing the Microsoft Visual C++ runtime..."; Flags: waituntilterminated; Check: VCRedistNeeded
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
; In-app updates run this installer with /SILENT /RELAUNCH=1: start Ardeo
; again afterwards, as the signed-in user (not elevated).
Filename: "{app}\{#AppExe}"; Flags: nowait runasoriginaluser; Check: RelaunchRequested

[Code]
// Set by Nitebox's in-app updater (/RELAUNCH=1).
function RelaunchRequested: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

// The VC++ 2015-2022 x64 runtime (vcruntime140.dll) that nitebox.exe links
// against. Installed when this key is missing or not marked installed.
function VCRedistNeeded: Boolean;
var
  Installed: Cardinal;
begin
  Result := not (RegQueryDWordValue(HKLM64,
    'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Installed', Installed)
    and (Installed = 1));
end;
