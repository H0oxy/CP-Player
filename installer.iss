; Установщик Luma для OBS (Inno Setup 6). Версию передаёт build.ps1 из Cargo.toml.
; Установка без прав администратора, настройки и плейлисты лежат рядом с exe.

#ifndef AppVersion
  #define AppVersion "0.0"
#endif
#ifndef SrcDir
  #define SrcDir "dist\Luma"
#endif

[Setup]
AppId={{3F1C9A52-7B4E-4E0D-A8C6-91D2E5B7F604}
AppName=Luma
AppVersion={#AppVersion}
AppPublisher=Luma
DefaultDirName={localappdata}\Programs\Luma
DefaultGroupName=Luma
UsePreviousGroup=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=dist
OutputBaseFilename=Luma_Setup_{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\luma.exe
SetupIconFile=assets\cp-player.ico
CloseApplications=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[InstallDelete]
; обновление: старые библиотеки прошлой версии не должны остаться рядом с новыми
Type: filesandordirs; Name: "{app}\_internal"

[Files]
; Список файлов yt-dlp создаётся из проверенного архива при сборке.
Source: "{#SrcDir}\Гайд.html"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SrcDir}\luma.exe"; DestDir: "{app}"; Flags: ignoreversion
#include "build\rust-tools\yt-dlp-files.iss"
Source: "{#SrcDir}\tools\ffmpeg.exe"; DestDir: "{app}\tools"; Flags: ignoreversion
Source: "{#SrcDir}\tools\deno.exe"; DestDir: "{app}\tools"; Flags: ignoreversion

[Icons]
Name: "{group}\Luma"; Filename: "{app}\luma.exe"
Name: "{group}\{cm:UninstallProgram,Luma}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Luma"; Filename: "{app}\luma.exe"; Tasks: desktopicon

[Run]
; первый запуск сам откроет панель на вкладке «Twitch»
Filename: "{app}\luma.exe"; Description: "{cm:LaunchProgram,Luma}"; Flags: nowait postinstall skipifsilent

[Code]
var
  Upgrading: Boolean;

procedure RegisterExtraCloseApplicationsResources;
begin
  RegisterExtraCloseApplicationsResource(False, ExpandConstant('{app}\CP_Player.exe'));
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  PreviousDir, OldExe, OldGroup: String;
begin
  if CurStep = ssInstall then
  begin
    Upgrading := RegQueryStringValue(HKCU,
      'Software\Microsoft\Windows\CurrentVersion\Uninstall\{3F1C9A52-7B4E-4E0D-A8C6-91D2E5B7F604}_is1',
      'InstallLocation', PreviousDir) and
      (CompareText(RemoveBackslashUnlessRoot(PreviousDir), ExpandConstant('{app}')) = 0) and
      FileExists(ExpandConstant('{app}\CP_Player.exe'));
  end;
  if (CurStep = ssPostInstall) and Upgrading and FileExists(ExpandConstant('{app}\luma.exe')) then
  begin
    OldExe := ExpandConstant('{app}\CP_Player.exe');
    if FileExists(OldExe) and not DeleteFile(OldExe) then
      Log('The old executable is still in use.');
    OldGroup := ExpandConstant('{userprograms}\CP Плеер');
    DeleteFile(OldGroup + '\CP Плеер.lnk');
    DeleteFile(OldGroup + '\' + ExpandConstant('{cm:UninstallProgram,CP Плеер}') + '.lnk');
    RemoveDir(OldGroup);
    DeleteFile(ExpandConstant('{autodesktop}\CP Плеер.lnk'));
  end;
end;
