; QHFileManager's installer: Arke's (arke.iss) with QHFileManager's name, exe and install
; folder, and its own AppId so it installs beside Arke rather than over it.
;
;   iscc /DAppVersion=0.12.2 /DSourceExe=..\target\release\QHFileManager.exe /O<out> installer\qhfilemanager.iss
;
; cap-nhat-tu-arke.ps1 (beside the repository) runs this after a release build. It installs for
; all users by default (C:\Program Files\QHFileManager, with administrator approval); the first
; dialog also offers "only for me" (%LOCALAPPDATA%\Programs\QHFileManager). Settings stay in %APPDATA%\Arke.
; See arke.iss for RedirectionGuard, the COM class and the uninstall steps, which work the same.

; 6.7.0 to 6.7.3 pass RedirectionGuard on to the programs [Run] starts (see above).
; A warning here, not an error: the app restarts itself through the desktop shell when it gets the
; mitigation (redirection_guard.rs), so 6.7.0 to 6.7.3 still make a working installer.
#if Ver < EncodeVer(6,7,4)
  #pragma warning "Inno Setup 6.7.4 or later is better: 6.7.0 to 6.7.3 pass RedirectionGuard on to the app it starts (#406)"
#endif

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
; Previews only: /DWizardMode=light or dark; releases follow Windows (dynamic).
#ifndef WizardMode
  #define WizardMode "dynamic"
#endif
#ifndef SourceExe
  #error Pass /DSourceExe=<path to QHFileManager.exe>
#endif
#if Arch == "arm64"
  #define ArchSuffix "-arm64"
  #define ArchAllowed "arm64"
#else
  #define ArchSuffix ""
  #define ArchAllowed "x64compatible"
#endif

[Setup]
AppId={{6A1C2E54-7B3D-4F8E-9A21-5D0C3B7E9F12}
AppName=QHFileManager
AppVersion={#AppVersion}
AppVerName=QHFileManager {#AppVersion}
AppPublisher=Quang Huy (based on Arke by Koimsurai)
AppPublisherURL=https://github.com/Dinh-Ngoc-Quang-Huy/QHFileManager
VersionInfoVersion={#Copy(AppVersion, 1, Pos("-", AppVersion + "-") - 1)}
VersionInfoProductName=QHFileManager
VersionInfoDescription=QHFileManager setup
DefaultDirName={autopf}\QHFileManager
DisableProgramGroupPage=yes
DisableReadyPage=yes
; All users (C:\Program Files\QHFileManager) by default, which asks for administrator approval;
; the first dialog still offers "only for me" (%LOCALAPPDATA%\Programs, no approval).
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchAllowed}
MinVersion=10.0.17763
OutputBaseFilename=QHFileManager-{#AppVersion}{#ArchSuffix}-setup
SetupIconFile=..\crates\app\assets\brand\arke.ico
UninstallDisplayIcon={app}\QHFileManager.exe
UninstallDisplayName=QHFileManager
WizardStyle=modern {#WizardMode}
WizardSizePercent=100
WizardImageFile=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp
; Dynamic mode takes separate images for dark; the transparent ones work on both backgrounds.
WizardImageFileDynamicDark=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp
WizardSmallImageFileDynamicDark=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp
WizardImageAlphaFormat=defined
WizardImageStretch=no
WizardImageBackColor=$fbfbfb
WizardImageBackColorDynamicDark=$272727
Compression=lzma2/max
SolidCompression=yes
; Arke is asked to quit first (PrepareToInstall); whatever is left is closed by Windows.
CloseApplications=force
CloseApplicationsFilter=QHFileManager.exe
RestartApplications=no

; Traditional and Simplified Chinese when this Inno Setup has them (they ship as unofficial
; translations in some versions).
#define ZhTw FileExists(CompilerPath + "Languages\ChineseTraditional.isl")
#define ZhCn FileExists(CompilerPath + "Languages\ChineseSimplified.isl")

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if ZhTw
Name: "zhtw"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#endif
#if ZhCn
Name: "zhcn"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[Messages]
; The tasks page starts the install (no Ready page), and its button says so.
en.SelectTasksLabel2=Select the additional tasks you would like Setup to perform while installing [name], then click Install.

[CustomMessages]
en.KeepSettings=Keep your QHFileManager settings, pinned folders and workspaces for next time?
#if ZhTw
zhtw.KeepSettings=要保留 QHFileManager 的設定、釘選的資料夾和工作區，下次安裝時繼續使用嗎？
#endif
#if ZhCn
zhcn.KeepSettings=要保留 QHFileManager 的设置、固定的文件夹和工作区，下次安装时继续使用吗？
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "QHFileManager.exe"; Flags: ignoreversion

[Icons]
; The installed copy's AppUserModelID (`crates/platform/src/windows/app_id.rs`): pinned from
; these, Arke shares the taskbar button of its windows (#589).
Name: "{autoprograms}\QHFileManager"; Filename: "{app}\QHFileManager.exe"; AppUserModelID: "Koimsurai.Arke"
Name: "{autodesktop}\QHFileManager"; Filename: "{app}\QHFileManager.exe"; AppUserModelID: "Koimsurai.Arke"; Tasks: desktopicon

[Registry]
; All users only (#451): "Open folders in Arke" points folders at Arke's COM class from HKCU, but a
; program running as administrator doesn't read per-user COM classes, so it got "Class not
; registered". The class in HKLM lets it reach Arke; RunAs "Interactive User" makes COM start
; QHFileManager.exe as the signed-in user, never as administrator. On its own (the setting off) nothing uses
; it. Uninstalling deletes both keys.
Root: HKLM; Subkey: "Software\Classes\CLSID\{{8F3B6C21-4E7A-4D2B-9C5E-A1D04F7E3340}"; ValueType: string; ValueName: ""; ValueData: "Arke"; Flags: uninsdeletekey; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\CLSID\{{8F3B6C21-4E7A-4D2B-9C5E-A1D04F7E3340}"; ValueType: string; ValueName: "AppID"; ValueData: "{{8F3B6C21-4E7A-4D2B-9C5E-A1D04F7E3340}"; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\CLSID\{{8F3B6C21-4E7A-4D2B-9C5E-A1D04F7E3340}\LocalServer32"; ValueType: string; ValueName: ""; ValueData: """{app}\QHFileManager.exe"""; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\AppID\{{8F3B6C21-4E7A-4D2B-9C5E-A1D04F7E3340}"; ValueType: string; ValueName: "RunAs"; ValueData: "Interactive User"; Flags: uninsdeletekey; Check: IsAdminInstallMode

[Run]
Filename: "{app}\QHFileManager.exe"; Description: "{cm:LaunchProgram,QHFileManager}"; Flags: nowait postinstall skipifsilent runasoriginaluser
; After an update Arke reopens the tabs that were open (`--after-update`; 0: the old process is
; already gone, there is nothing to wait for).
Filename: "{app}\QHFileManager.exe"; Parameters: "--after-update 0"; Check: LaunchAfterUpdate; Flags: nowait runasoriginaluser
; Updated while Arke ran in the background with no window open: back in the background.
Filename: "{app}\QHFileManager.exe"; Parameters: "--background"; Check: LaunchInBackground; Flags: nowait runasoriginaluser

[Code]
var
  KeepSettings: Boolean;

function HasParam(Name: String): Boolean;
begin
  Result := Pos(Uppercase(Name), Uppercase(GetCmdTail)) > 0;
end;

{ Arke's updater passes /LAUNCH so the new version starts when the silent update is done. }
function LaunchAfterUpdate: Boolean;
begin
  Result := WizardSilent and HasParam('/LAUNCH') and not HasParam('/BACKGROUND');
end;

{ /LAUNCH /BACKGROUND: Arke ran in the background with no window, and goes back to that. }
function LaunchInBackground: Boolean;
begin
  Result := WizardSilent and HasParam('/LAUNCH') and HasParam('/BACKGROUND');
end;

{ Without the Ready page, the page before it starts the install: say so on its button. }
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectTasks then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

{ Ask a running QHFileManager to quit before its exe is replaced, and back up settings JSON
  files so an update never loses user preferences. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  AppDataDir, Src: String;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\QHFileManager.exe')) then
  begin
    { Returns once QHFileManager is gone (up to 10 s); whatever is left is closed by Windows. }
    Exec(ExpandConstant('{app}\QHFileManager.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
  AppDataDir := ExpandConstant('{userappdata}\Arke');
  Src := AppDataDir + '\settings.json';
  if FileExists(Src) then
    CopyFile(Src, AppDataDir + '\settings.backup-before-install.json', False);
  Src := AppDataDir + '\workspaces.json';
  if FileExists(Src) then
    CopyFile(Src, AppDataDir + '\workspaces.backup-before-install.json', False);
  Src := AppDataDir + '\folder_views.json';
  if FileExists(Src) then
    CopyFile(Src, AppDataDir + '\folder_views.backup-before-install.json', False);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Params: String;
  Code, I: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    if HasParam('/KEEPSETTINGS') then
      KeepSettings := True
    else if HasParam('/REMOVESETTINGS') then
      KeepSettings := False
    else if UninstallSilent then
      KeepSettings := True
    else
      KeepSettings := MsgBox(CustomMessage('KeepSettings'), mbConfirmation, MB_YESNO) = IDYES;
    Params := '--uninstall --quiet';
    if KeepSettings then
      Params := Params + ' --keep-settings';
    Exec(ExpandConstant('{app}\QHFileManager.exe'), Params, '', SW_HIDE, ewWaitUntilTerminated, Code);
    { Arke has quit, but Windows may hold its exe a moment longer: wait until it can go. }
    for I := 1 to 30 do
    begin
      if not FileExists(ExpandConstant('{app}\QHFileManager.exe')) then
        Break;
      if DeleteFile(ExpandConstant('{app}\QHFileManager.exe')) then
        Break;
      Sleep(500);
    end;
  end;
end;
