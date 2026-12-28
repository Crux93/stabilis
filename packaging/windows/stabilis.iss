; SPDX-License-Identifier: GPL-3.0-or-later
; The Windows installer, for Inno Setup 6.3 or newer. build.sh calls it with
;   Version  the version, such as 0.2.1
;   Stage    the folder with what gets installed: Stabilis.ofx.bundle, scripts, integration,
;            and the two pages of text
; It installs for all users, because Resolve looks for OpenFX plugins only in the folder below
; Common Files. The user's own files (%LOCALAPPDATA%\Stabilis) are never touched.

#define Plugin "{commoncf64}\OFX\Plugins\Stabilis.ofx.bundle"
#define Resolve "{commonappdata}\Blackmagic Design\DaVinci Resolve"
#define Integration Resolve + "\Support\Workflow Integration Plugins\io.github.hocide.stabilis"

[Setup]
; Never change AppId: Windows and later installers know Stabilis by it
AppId=io.github.hocide.stabilis
AppName=Stabilis
AppVersion={#Version}
AppVerName=Stabilis {#Version}
AppPublisher=Hocide
AppPublisherURL=https://github.com/Hocide/stabilis
AppSupportURL=https://github.com/Hocide/stabilis/issues
AppUpdatesURL=https://github.com/Hocide/stabilis/releases
VersionInfoVersion={#Version}
UninstallDisplayName=Stabilis
UninstallDisplayIcon={uninstallexe}
SetupIconFile=stabilis.ico
; Holds only the uninstaller: the bundle stays as it is on the other systems
DefaultDirName={commonpf64}\Stabilis
DisableDirPage=yes
DisableProgramGroupPage=yes
InfoBeforeFile={#Stage}\welcome.txt
InfoAfterFile={#Stage}\conclusion.txt
WizardStyle=modern
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; Setup would close Resolve for the user, and in a silent installation without asking. See [Code]
CloseApplications=no
SolidCompression=yes

[Messages]
UninstalledAll=%1 was removed.%n%nIts log and its notes about your timelines are still in the folder AppData\Local\Stabilis of your user account. You can delete that folder.

[InstallDelete]
; Files of an earlier version
Type: filesandordirs; Name: "{#Plugin}"
Type: filesandordirs; Name: "{#Integration}"

[Files]
Source: "{#Stage}\Stabilis.ofx.bundle\*"; DestDir: "{#Plugin}"; Flags: ignoreversion recursesubdirs
Source: "{#Stage}\integration\*"; DestDir: "{#Integration}"; Flags: ignoreversion
Source: "{#Stage}\scripts\*"; DestDir: "{#Resolve}\Fusion\Scripts\Edit"; Flags: ignoreversion

[UninstallDelete]
Type: filesandordirs; Name: "{#Plugin}"
Type: filesandordirs; Name: "{#Integration}"

[Code]
// Resolve keeps the plugin's file open and can have unsaved work, so the user has to quit it.
// If Windows cannot list the programs, Setup goes on: a file in use then stops it later.
function ResolveIsRunning: Boolean;
var
  Locator, Service, Processes: Variant;
begin
  Result := False;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('', 'root\CIMV2', '', '');
    Processes := Service.ExecQuery('SELECT Name FROM Win32_Process WHERE Name = "Resolve.exe"');
    Result := Processes.Count > 0;
  except
    Log('Cannot list the running programs: ' + GetExceptionMessage);
  end;
end;

// Asks until Resolve is closed. False if the user gives up, or if nobody can be asked.
function UserQuitResolve: Boolean;
begin
  Result := True;
  while Result and ResolveIsRunning do
    Result := SuppressibleMsgBox('DaVinci Resolve is running. Save your work, quit Resolve and click Retry.',
      mbError, MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not UserQuitResolve then
    Result := 'DaVinci Resolve is running. Nothing was installed. Quit Resolve and start this installer again.';
end;

function InitializeUninstall: Boolean;
begin
  Result := UserQuitResolve;
end;
