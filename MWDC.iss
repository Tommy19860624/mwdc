#ifndef AppVersion
  #error AppVersion is required
#endif
#ifndef Payload
  #error Payload is required
#endif
#ifndef AppIdentity
  #define AppIdentity "MWDC"
#endif

[Setup]
AppId={#AppIdentity}
AppName=MWDC
AppVersion={#AppVersion}
AppPublisher=MWDC
VersionInfoVersion={#AppVersion}.0
VersionInfoProductName=MWDC
VersionInfoProductVersion={#AppVersion}
DefaultDirName={code:InstallDir}
UsePreviousAppDir=yes
DisableDirPage=auto
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
SetupIconFile=assets\app.ico
UninstallDisplayIcon={app}\MWDC.exe
OutputBaseFilename=MWDC-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=MWDC.exe
RestartApplications=no
AppMutex=Local\MWDC-SingleInstance-MyWorkDiskControl
SetupLogging=yes

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"

[Files]
Source: "{#Payload}"; DestDir: "{app}"; DestName: "MWDC.exe"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#AppIdentity}"; Filename: "{app}\MWDC.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\{#AppIdentity}"; Filename: "{app}\MWDC.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\MWDC.exe"; Description: "{cm:LaunchProgram,MWDC}"; Flags: nowait postinstall skipifsilent

[Code]
const
  LegacyKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#AppIdentity}';

function LegacyDir(): String;
var
  Dir: String;
begin
  Result := '';
  if RegQueryStringValue(HKCU, LegacyKey, 'InstallLocation', Dir) and
     (Dir <> '') and FileExists(AddBackslash(Dir) + 'MWDC.exe') then
    Result := RemoveBackslashUnlessRoot(Dir);
end;

function InstallDir(Param: String): String;
begin
  Result := LegacyDir();
  if Result = '' then
    Result := ExpandConstant('{localappdata}\Programs\{#AppIdentity}');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  OldDir: String;
begin
  if CurStep = ssPostInstall then
  begin
    OldDir := LegacyDir();
    if (OldDir <> '') and (CompareText(OldDir, ExpandConstant('{app}')) = 0) then
      RegDeleteKeyIncludingSubkeys(HKCU, LegacyKey);
  end;
end;