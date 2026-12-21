; Установщик Luma для OBS (Inno Setup 6). Версию передаёт build.ps1 из Cargo.toml.
; Установка без прав администратора, настройки и плейлисты лежат рядом с exe.

#ifndef AppVersion
  #define AppVersion "0.0"
#endif
#ifndef SrcDir
  #define SrcDir "dist\CP_Player"
#endif

[Setup]
AppId={{3F1C9A52-7B4E-4E0D-A8C6-91D2E5B7F604}
AppName=Luma
AppVersion={#AppVersion}
AppPublisher=Luma
DefaultDirName={localappdata}\Programs\CP_Player
DefaultGroupName=Luma
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=dist
OutputBaseFilename=CP_Player_Setup_{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\CP_Player.exe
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
Source: "{#SrcDir}\CP_Player.exe"; DestDir: "{app}"; Flags: ignoreversion
#include "build\rust-tools\yt-dlp-files.iss"
Source: "{#SrcDir}\tools\ffmpeg.exe"; DestDir: "{app}\tools"; Flags: ignoreversion
Source: "{#SrcDir}\tools\deno.exe"; DestDir: "{app}\tools"; Flags: ignoreversion

[Icons]
Name: "{group}\Luma"; Filename: "{app}\CP_Player.exe"
Name: "{group}\{cm:UninstallProgram,Luma}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Luma"; Filename: "{app}\CP_Player.exe"; Tasks: desktopicon

[Run]
; первый запуск сам откроет панель на вкладке «Twitch»
Filename: "{app}\CP_Player.exe"; Description: "{cm:LaunchProgram,Luma}"; Flags: nowait postinstall skipifsilent
