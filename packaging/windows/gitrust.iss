#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif

[Setup]
AppId={{8F6C3E4A-2B9D-4C1E-9A7B-5D8E1F2A3B4C}
AppName=gitRUST
AppVersion={#AppVersion}
AppVerName=gitRUST {#AppVersion}
AppPublisher=Enthony Araujo
AppPublisherURL=https://github.com/enthonyaraujo/gitRUST
AppSupportURL=https://github.com/enthonyaraujo/gitRUST/issues
AppUpdatesURL=https://github.com/enthonyaraujo/gitRUST/releases
DefaultDirName={autopf}\gitRUST
DefaultGroupName=gitRUST
AllowNoIcons=yes
LicenseFile=..\..\LICENSE
OutputDir=..\..\dist\windows
OutputBaseFilename=gitrust-{#AppVersion}-windows-x86_64-setup
SetupIconFile=..\..\dist\windows\gitrust.ico
UninstallDisplayIcon={app}\gitrust.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\gitrust.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\dist\windows\gitrust.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\gitRUST"; Filename: "{app}\gitrust.exe"; IconFilename: "{app}\gitrust.ico"
Name: "{group}\{cm:UninstallProgram,gitRUST}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\gitRUST"; Filename: "{app}\gitrust.exe"; IconFilename: "{app}\gitrust.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\gitrust.exe"; Description: "{cm:LaunchProgram,gitRUST}"; Flags: nowait postinstall skipifsilent

[CustomMessages]
english.PurgeUserDataPrompt=Do you also want to remove gitRUST local settings, data, and saved GitHub authentication?%n%nYour Git repositories will not be touched.
brazilianportuguese.PurgeUserDataPrompt=Deseja também remover as configurações locais, dados do gitRUST e a autenticação salva do GitHub?%n%nSeus repositórios Git não serão alterados.

[Code]
function HasUninstallParam(const Param: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), Param) = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
  ShouldPurge: Boolean;
  ExePath: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    ExePath := ExpandConstant('{app}\gitrust.exe');
    if not FileExists(ExePath) then
      Exit;

    if UninstallSilent then
      ShouldPurge := HasUninstallParam('/PURGEUSERDATA')
    else
      ShouldPurge :=
        MsgBox(CustomMessage('PurgeUserDataPrompt'), mbConfirmation, MB_YESNO) = IDYES;

    if ShouldPurge then
      Exec(ExePath, '--purge-user-data', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;
