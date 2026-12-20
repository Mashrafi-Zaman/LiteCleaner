[Setup]
AppId={{C4A7E291-6B38-4D12-9F54-2E8C71A0B539}
AppName=LiteCleaner
AppVersion=1.0.0
AppPublisher=LiteCleaner
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={autopf}\LiteCleaner
DefaultGroupName=LiteCleaner
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=no
OutputDir=dist
OutputBaseFilename=setup
SetupIconFile=assets\litecleaner.ico
UninstallDisplayIcon={app}\LiteCleaner.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "dist\LiteCleaner.exe"; DestDir: "{app}"; DestName: "LiteCleaner.exe"; Flags: ignoreversion

[Icons]
Name: "{group}\LiteCleaner"; Filename: "{app}\LiteCleaner.exe"; IconFilename: "{app}\LiteCleaner.exe"; IconIndex: 0
Name: "{group}\{cm:UninstallProgram,LiteCleaner}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\LiteCleaner"; Filename: "{app}\LiteCleaner.exe"; IconFilename: "{app}\LiteCleaner.exe"; IconIndex: 0; Tasks: desktopicon

[Run]
Filename: "{app}\LiteCleaner.exe"; Description: "{cm:LaunchProgram,LiteCleaner}"; Flags: nowait postinstall skipifsilent shellexec

[Code]
procedure StopRunningLiteCleaner();
var
  ResultCode: Integer;
  Tries: Integer;
begin
  for Tries := 1 to 3 do
  begin
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM LiteCleaner.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    if ResultCode <> 0 then
      Break;
    Sleep(300);
  end;
  Sleep(300);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningLiteCleaner();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningLiteCleaner();
  Result := True;
end;
