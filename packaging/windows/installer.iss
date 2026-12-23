#define AppName "Writer's Workshop"
#define AppExe "Writer's Workshop.exe"
#define AppAuthor "Светозар Крылов"
#define Version "0.3.17"
#define ProjectExtension ".writerproj"
#define ProjectProgId "WriterWorkshop.Project"
#define MainIcon "branding\workshop.ico"
#ifdef SignedApplication
  #define AppSource SignedApplication
  #define AppFlags "ignoreversion signcheck"
  #define ReleaseSuffix "-Signed"
#else
#ifndef AppSource
  #define AppSource "..\..\src-slint\target\release\writer-archive-slint.exe"
#endif
  #define AppFlags "ignoreversion"
  #define ReleaseSuffix ""
#endif
#ifndef VCRuntimeMinimum
  #define VCRuntimeMinimum "14.51.36247.0"
#endif
#ifndef DependencyNotices
  #error Generate the Windows notices with collect-notices.py and pass /DDependencyNotices=path
#endif
#if !FileExists(DependencyNotices + "\NOTICES.txt")
  #error DependencyNotices must point to the generated notices directory
#endif

[Setup]
AppId={{72D883CB-CF07-438B-A575-A21014117056}
AppName={#AppName}
AppVersion={#Version}
AppPublisher={#AppAuthor}
VersionInfoVersion={#Version}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup
VersionInfoCopyright=Copyright 2026 {#AppAuthor}
DefaultDirName={localappdata}\Programs\Writer's Workshop
DefaultGroupName={#AppName}
DisableDirPage=no
DisableProgramGroupPage=no
OutputDir=..\..\dist\windows
OutputBaseFilename=Writer-Workshop-{#Version}-Windows-x64-Setup{#ReleaseSuffix}
#ifdef SignedApplication
SignTool=WriterWorkshopRelease
SignedUninstaller=yes
#endif
SetupIconFile={#MainIcon}
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest
ShowLanguageDialog=yes
CloseApplications=yes
RestartApplications=no
SetupLogging=yes
ChangesAssociations=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[CustomMessages]
english.AppLanguageTitle=Application language
russian.AppLanguageTitle=Язык приложения
english.AppLanguageSubtitle=Choose the Writer's Workshop interface language.
russian.AppLanguageSubtitle=Выберите язык интерфейса Writer's Workshop.
english.AppLanguageDescription=You can change this language later in Settings.
russian.AppLanguageDescription=Язык можно изменить в настройках приложения.
english.RemoveShortcut=Uninstall Writer's Workshop
russian.RemoveShortcut=Удалить Writer's Workshop
english.LicensesShortcut=Third-party licenses
russian.LicensesShortcut=Лицензии сторонних компонентов
#ifndef VCRuntime
english.VCRuntimeRequired=Writer's Workshop requires Microsoft Visual C++ Redistributable (x64) version {#VCRuntimeMinimum} or later. Install it from Microsoft and run Setup again.%n%nhttps://aka.ms/vc14/vc_redist.x64.exe
russian.VCRuntimeRequired=Для Writer's Workshop нужен Microsoft Visual C++ Redistributable (x64) версии {#VCRuntimeMinimum} или новее. Установите его с сайта Microsoft и повторите установку.%n%nhttps://aka.ms/vc14/vc_redist.x64.exe
english.VCRuntimeDownload=Open the Microsoft download now?
russian.VCRuntimeDownload=Открыть загрузку на сайте Microsoft?
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

#ifndef VCRuntime
[InstallDelete]
Type: files; Name: "{app}\vcruntime140.dll"; Check: ReplacingWorkshopRuntime
#endif

[Files]
Source: "{#AppSource}"; DestDir: "{app}"; DestName: "{#AppExe}"; Flags: {#AppFlags}
#ifdef VCRuntime
Source: "{#VCRuntime}"; DestDir: "{app}"; DestName: "vcruntime140.dll"
#endif
Source: "{#DependencyNotices}\*"; DestDir: "{app}\Licenses"; Flags: ignoreversion recursesubdirs

[INI]
Filename: "{app}\workshop-setup.ini"; Section: "Setup"; Key: "Language"; String: "{code:WorkshopLanguage}"; Flags: uninsdeletesection; Check: IsNewInstallation
Filename: "{app}\workshop-setup.ini"; Section: "Setup"; Key: "ChoiceId"; String: "{code:LanguageChoiceId}"; Flags: uninsdeletesection; Check: IsNewInstallation

[Registry]
Root: HKA; Subkey: "Software\Classes\{#ProjectExtension}"; ValueType: string; ValueData: "{#ProjectProgId}"; Check: ProjectAssociationIsFree
Root: HKA; Subkey: "Software\Classes\{#ProjectExtension}\OpenWithProgids"; ValueType: string; ValueName: "{#ProjectProgId}"; ValueData: ""; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\{#ProjectProgId}"; ValueType: string; ValueData: "Writer's Workshop Project"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#ProjectProgId}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\{#ProjectProgId}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"
Name: "{group}\{cm:RemoveShortcut}"; Filename: "{uninstallexe}"
Name: "{group}\{cm:LicensesShortcut}"; Filename: "{app}\Licenses\NOTICES.txt"
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\workshop-setup.ini"

[Code]
var
  AppLanguagePage: TInputOptionWizardPage;
  ExistingInstallation: Boolean;

function ProjectAssociationIsFree: Boolean;
begin
  Result := not RegValueExists(HKCR, '{#ProjectExtension}', '');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Association: String;
begin
  if (CurUninstallStep = usPostUninstall) and
     RegQueryStringValue(HKCU, 'Software\Classes\{#ProjectExtension}', '', Association) and
     (CompareText(Association, '{#ProjectProgId}') = 0) then
  begin
    RegDeleteValue(HKCU, 'Software\Classes\{#ProjectExtension}', '');
    RegDeleteKeyIfEmpty(HKCU, 'Software\Classes\{#ProjectExtension}');
  end;
end;

function IsNewInstallation: Boolean;
begin
  Result := not ExistingInstallation;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    ExistingInstallation := FileExists(ExpandConstant('{app}\Writer''s Workshop.exe'));
end;

#ifndef VCRuntime
function ReplacingWorkshopRuntime: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\Writer''s Workshop.exe'));
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  InstalledVersion, MinimumVersion: Int64;
  ErrorCode: Integer;
begin
  Result := '';
  if GetPackedVersion(ExpandConstant('{sys}\vcruntime140.dll'), InstalledVersion) and
     StrToVersion('{#VCRuntimeMinimum}', MinimumVersion) and
     (ComparePackedVersion(InstalledVersion, MinimumVersion) >= 0) then
    Exit;

  Result := CustomMessage('VCRuntimeRequired');
  if WizardSilent then
    Exit;
  if SuppressibleMsgBox(Result + #13#10#13#10 + CustomMessage('VCRuntimeDownload'),
       mbConfirmation, MB_YESNO, IDNO) = IDYES then
    ShellExec('open', 'https://aka.ms/vc14/vc_redist.x64.exe', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
end;
#endif

procedure InitializeWizard;
begin
  AppLanguagePage := CreateInputOptionPage(wpWelcome,
    CustomMessage('AppLanguageTitle'), CustomMessage('AppLanguageSubtitle'),
    CustomMessage('AppLanguageDescription'), True, False);
  AppLanguagePage.Add('English');
  AppLanguagePage.Add('Русский');
  if ActiveLanguage = 'russian' then
    AppLanguagePage.SelectedValueIndex := 1
  else
    AppLanguagePage.SelectedValueIndex := 0;
end;

function WorkshopLanguage(Param: String): String;
begin
  if AppLanguagePage.SelectedValueIndex = 1 then
    Result := 'ru'
  else
    Result := 'en';
end;

function LanguageChoiceId(Param: String): String;
begin
  Result := GetDateTimeString('yyyymmddhhnnss', '-', ':');
end;
