; Per-user installer built with Inno Setup. Build with packaging/release.ps1.
; The wizard switches to Update when an older SnapLauncher is installed and
; shows the changelog for the version being installed.
;
; Portable mode needs no installer changes: SnapLauncher decides portability
; from a `portable.txt` file or a `portable` directory next to snaplauncher.exe;
; any `--portable` switch is handled by the app. The installer never creates
; those markers, so an installed copy stays a normal per-user install.
#ifndef AppVersion
  #error "Pass /DAppVersion=x.y.z"
#endif
#ifndef Dist
  #error "Pass /DDist=<directory containing snaplauncher.exe>"
#endif
#ifndef ChangelogFile
  #error "Pass /DChangelogFile=<plain-text changelog for this version>"
#endif

#define AppName "SnapLauncher"
#define AppExe "snaplauncher.exe"
#define AppPublisher "Cog Works"
#define AppURL "https://github.com/Cog-Works/snaplauncher"
#define AppReleasesURL "https://github.com/Cog-Works/snaplauncher/releases"
#define AppId "B4E7F1C2-3A5D-4E8B-9C1F-2D6A8B0E5F71"
#define InnoUninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\{" + AppId + "}_is1"
#define LegacyUninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapLauncher"

[Setup]
AppId={{B4E7F1C2-3A5D-4E8B-9C1F-2D6A8B0E5F71}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppUpdatesURL={#AppReleasesURL}
AppSupportURL={#AppReleasesURL}
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
VersionInfoVersion={#AppVersion}.0
WizardStyle=modern dark
SetupIconFile=SnapLauncher.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
DefaultDirName={localappdata}\Programs\{#AppName}
DisableDirPage=yes
UsePreviousAppDir=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0
DisableWelcomePage=no
CloseApplications=no
RestartApplications=no
OutputDir={#Dist}
OutputBaseFilename={#AppName}-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{#Dist}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\crates\snaplauncher\fonts\OFL.txt"; DestDir: "{app}"; DestName: "Geist font license.txt"; Flags: ignoreversion
Source: "{#ChangelogFile}"; DestName: "CHANGELOG.txt"; Flags: dontcopy

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"

[Registry]
; URL protocol handler: snaplauncher://... opens the installed app with the URI.
; uninsdeletekey on the root removes the whole protocol tree on uninstall.
Root: HKCU; Subkey: "Software\Classes\snaplauncher"; ValueType: string; ValueName: ""; ValueData: "URL:SnapLauncher Protocol"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\snaplauncher"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\snaplauncher\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExe},0"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\snaplauncher\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""; Flags: uninsdeletekey

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
var
  InstalledVersion: String;
  InstalledFound: Boolean;
  IsUpdate: Boolean;
  SameVersion: Boolean;
  ChangelogPage: TOutputMsgMemoWizardPage;

function ReadInstalledVersion: String;
var
  Value: String;
begin
  Result := '';
  if RegQueryStringValue(HKCU64, '{#InnoUninstallKey}', 'DisplayVersion', Value) then
    Result := Value
  else if RegQueryStringValue(HKCU, '{#InnoUninstallKey}', 'DisplayVersion', Value) then
    Result := Value
  else if RegQueryStringValue(HKCU64, '{#LegacyUninstallKey}', 'DisplayVersion', Value) then
    Result := Value
  else if RegQueryStringValue(HKCU, '{#LegacyUninstallKey}', 'DisplayVersion', Value) then
    Result := Value
  else if RegQueryStringValue(HKLM64, '{#InnoUninstallKey}', 'DisplayVersion', Value) then
    Result := Value
  else if RegQueryStringValue(HKLM, '{#LegacyUninstallKey}', 'DisplayVersion', Value) then
    Result := Value;
end;

function InitializeSetup: Boolean;
var
  InstalledPacked, CurrentPacked: Int64;
begin
  Result := True;
  InstalledVersion := ReadInstalledVersion;
  InstalledFound := InstalledVersion <> '';
  if not InstalledFound then
    InstalledFound := FileExists(ExpandConstant('{localappdata}\Programs\{#AppName}\{#AppExe}'));
  IsUpdate := InstalledFound;
  if InstalledFound and (InstalledVersion <> '') then begin
    if StrToVersion(InstalledVersion + '.0', InstalledPacked) and
       StrToVersion('{#AppVersion}.0', CurrentPacked) then begin
      if ComparePackedVersion(InstalledPacked, CurrentPacked) > 0 then begin
        MsgBox('SnapLauncher ' + InstalledVersion + ' is already installed, which is newer than this setup (' + '{#AppVersion}' + ').',
          mbError, MB_OK);
        Result := False;
      end;
      SameVersion := ComparePackedVersion(InstalledPacked, CurrentPacked) = 0;
    end;
  end;
end;

procedure InitializeWizard;
var
  ChangelogText: String;
  SubCaption: String;
  Lines: TArrayOfString;
  I: Integer;
begin
  ExtractTemporaryFile('CHANGELOG.txt');
  if LoadStringsFromFile(ExpandConstant('{tmp}\CHANGELOG.txt'), Lines) then begin
    ChangelogText := '';
    for I := 0 to GetArrayLength(Lines) - 1 do begin
      if I > 0 then
        ChangelogText := ChangelogText + #13#10;
      ChangelogText := ChangelogText + Lines[I];
    end;
  end else
    ChangelogText := 'See the release notes at {#AppReleasesURL}.';
  if IsUpdate then
    SubCaption := 'Changes in this update (version {#AppVersion}):'
  else
    SubCaption := 'Changes in version {#AppVersion}:';
  ChangelogPage := CreateOutputMsgMemoPage(wpWelcome, 'What''s new',
    'SnapLauncher {#AppVersion}', SubCaption, ChangelogText);
  ChangelogPage.RichEditViewer.ReadOnly := True;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if IsUpdate then begin
    if CurPageID = wpWelcome then begin
      WizardForm.WelcomeLabel1.Caption := 'Update SnapLauncher';
      if SameVersion then
        WizardForm.WelcomeLabel2.Caption :=
          'SnapLauncher ' + InstalledVersion + ' is already installed.' + #13#10#13#10 +
          'Setup will reinstall version {#AppVersion} and show you what''s new. Your settings, scripts and clipboard history are kept.'
      else if InstalledVersion <> '' then
        WizardForm.WelcomeLabel2.Caption :=
          'SnapLauncher ' + InstalledVersion + ' is already installed.' + #13#10#13#10 +
          'This will update it to version {#AppVersion}. Your settings, scripts and clipboard history are kept.'
      else
        WizardForm.WelcomeLabel2.Caption :=
          'SnapLauncher is already installed. This will update it to version {#AppVersion}. ' +
          'Your settings, scripts and clipboard history are kept.';
      WizardForm.NextButton.Caption := '&Update';
    end else if CurPageID = wpReady then begin
      WizardForm.PageNameLabel.Caption := 'Ready to Update';
      WizardForm.PageDescriptionLabel.Caption :=
        'Setup is now ready to update SnapLauncher on your computer.';
      WizardForm.ReadyLabel.Caption := 'Click Update to continue with the update.';
      WizardForm.NextButton.Caption := '&Update';
    end else if CurPageID = wpFinished then begin
      WizardForm.FinishedHeadingLabel.Caption := 'SnapLauncher has been updated';
      WizardForm.FinishedLabel.Caption :=
        'SnapLauncher was updated to version {#AppVersion}.' + #13#10#13#10 +
        'Press Finish to close this wizard.';
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  NeedsRestart := False;
  // Windows locks a running program's file: close it, then let it finish exiting.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM snaplauncher.exe', '',
    SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(600);
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then begin
    // Migrate from the old NSIS setup: remove its uninstaller and Add/Remove entry.
    DeleteFile(ExpandConstant('{app}\Uninstall.exe'));
    RegDeleteKeyIncludingSubkeys(HKCU64, '{#LegacyUninstallKey}');
    RegDeleteKeyIncludingSubkeys(HKCU, '{#LegacyUninstallKey}');
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then begin
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM snaplauncher.exe', '',
      SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(300);
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'SnapLauncher');
    RegDeleteValue(HKCU, 'Software\Microsoft\DirectX\UserGpuPreferences',
      ExpandConstant('{app}\{#AppExe}'));
  end else if CurUninstallStep = usPostUninstall then begin
    if (not UninstallSilent) and
       (MsgBox('Also delete your settings, scripts and clipboard history?',
         mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES) then
      DelTree(ExpandConstant('{userappdata}\{#AppName}'), True, True, True);
  end;
end;
