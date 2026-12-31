; The preview of Control Spawn 2: window, core service and plugins, beside today's app. Unsigned. Inno Setup 6.3+.
; /DCI_BUILD lets it run on Windows Server, for the CI machine. A build with it is never published.
#ifndef PayloadDir
  #define PayloadDir "..\..\build\out\preview"
#endif
#ifndef SetupOutputDir
  #define SetupOutputDir "..\..\build\out"
#endif
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
; Not today's AppId: the two are separate programs to Windows.
AppId={{5B0E8C2A-9D47-4F16-A3C1-7E2B6D94F058}
AppName=Control Spawn Preview
AppVersion={#AppVersion}
AppVerName=Control Spawn Preview {#AppVersion} (unsigned)
AppPublisher=Control Spawn
SetupIconFile=..\..\src\ControlSpawn.App\Assets\ControlSpawn.ico
DefaultDirName={autopf}\Control Spawn Preview
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.22000
OutputDir={#SetupOutputDir}
OutputBaseFilename=ControlSpawnPreviewSetup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
InfoBeforeFile=Preview.txt
UninstallDisplayName=Control Spawn Preview
UninstallDisplayIcon={app}\unins000.exe
; The helper ends what runs from our folders. New files go to "incoming", where nothing runs.
CloseApplications=no
SetupLogging=yes

[Files]
Source: "{#PayloadDir}\*"; DestDir: "{app}\incoming"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "Configure-Preview.ps1"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{commonprograms}\Control Spawn Preview\Control Spawn Preview"; Filename: "{app}\current\ControlSpawn-Preview.exe"; WorkingDir: "{app}\current"; AppUserModelID: "ControlSpawn.Preview"
Name: "{commonprograms}\Control Spawn Preview\Go back to the earlier preview"; Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\Configure-Preview.ps1"" -Mode GoBack -InstallDir ""{app}"""

[UninstallDelete]
; The helper moves folders around, so Inno's own list of files doesn't match where they end up.
Type: filesandordirs; Name: "{app}\current"
Type: filesandordirs; Name: "{app}\previous"
Type: filesandordirs; Name: "{app}\incoming"
Type: filesandordirs; Name: "{app}\dropped"

[Code]
var
  Failed: Boolean;

#ifndef CI_BUILD
function InitializeSetup: Boolean;
var Version: TWindowsVersion;
begin
  GetWindowsVersionEx(Version);
  Result := Version.ProductType = VER_NT_WORKSTATION;
  if not Result then
    SuppressibleMsgBox('Control Spawn requires Windows 11 x64 (a desktop edition).', mbCriticalError, MB_OK, IDOK);
end;
#endif

// The helper's exit code, or -1 when it could not be run.
function RunHelper(const Script, Mode: String): Integer;
var Code: Integer;
begin
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + Script +
    '" -Mode ' + Mode + ' -InstallDir "' + ExpandConstant('{app}') + '"',
    '', SW_HIDE, ewWaitUntilTerminated, Code) then Code := -1;
  Result := Code;
end;

// What to tell the user. 3 is the helper's word for an unpacked preview that is open, 4 for a restart that is owed.
// Logged for a silent setup.
function WhatFailed(Code: Integer; const General: String): String;
begin
  Result := General;
  if Code = 3 then Result := 'Close the other preview first.';
  if Code = 4 then Result := 'Restart the PC first. Choose Restart, not Shut down. Windows still has to delete what is left of the preview''s old service profile when it starts, and would delete the new one with it.';
  Log(Result);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var Code: Integer;
begin
  Result := '';
  ExtractTemporaryFile('Configure-Preview.ps1');
  Code := RunHelper(ExpandConstant('{tmp}\Configure-Preview.ps1'), 'Prepare');
  if Code <> 0 then
    Result := WhatFailed(Code, 'Setup can''t go on. See ControlSpawnPreview-setup.log in the temp folder.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var Code: Integer;
begin
  // Nested, so that the helper can't run at another step.
  if CurStep = ssPostInstall then begin
    Code := RunHelper(ExpandConstant('{app}\Configure-Preview.ps1'), 'Install');
    if Code <> 0 then begin
      Failed := True;
      SuppressibleMsgBox(WhatFailed(Code,
        'The preview''s service could not be set up. See ControlSpawnPreview-setup.log in the temp folder.'),
        mbCriticalError, MB_OK, IDOK);
    end;
  end;
end;

// An error after the files are copied doesn't change Setup's exit code by itself.
function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if Failed then Result := 1;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    if RunHelper(ExpandConstant('{app}\Configure-Preview.ps1'), 'Uninstall') <> 0 then
      RaiseException('The preview''s service could not be removed, so its files stay. See ControlSpawnPreview-setup.log.');
end;
