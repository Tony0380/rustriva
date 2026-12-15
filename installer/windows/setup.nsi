Unicode true
Target x86-unicode
RequestExecutionLevel user
ManifestDPIAware true
CRCCheck force
SetCompressor /SOLID lzma
OutFile "${SETUP_NAME}"
Name "Rustriva"
BrandingText "Rustriva Developer Preview"
VIProductVersion "${PRODUCT_VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "Rustriva"
VIAddVersionKey /LANG=1033 "ProductVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1033 "FileVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1033 "FileDescription" "Rustriva Developer Preview Setup"
VIAddVersionKey /LANG=1033 "CompanyName" "Rustriva"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Rustriva contributors"

!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "x64.nsh"

Page custom Welcome
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Italian"

LangString WelcomeTitle ${LANG_ENGLISH} "Install Rustriva ${PRODUCT_VERSION}"
LangString WelcomeTitle ${LANG_ITALIAN} "Installa Rustriva ${PRODUCT_VERSION}"
LangString WelcomeCopy ${LANG_ENGLISH} "Close all Rustriva windows before installing this preview for your Windows account.$\r$\n$\r$\nYour browsing data stays in your profile. After setup, open Rustriva from the Start menu."
LangString WelcomeCopy ${LANG_ITALIAN} "Chiudi tutte le finestre di Rustriva prima di installare questa anteprima per il tuo account Windows.$\r$\n$\r$\nI dati di navigazione restano nel tuo profilo. Dopo l'installazione, apri Rustriva dal menu Start."
LangString InstallLabel ${LANG_ENGLISH} "&Install"
LangString InstallLabel ${LANG_ITALIAN} "&Installa"
LangString Unsupported ${LANG_ENGLISH} "This preview requires Windows x64."
LangString Unsupported ${LANG_ITALIAN} "Questa anteprima richiede Windows x64."
LangString Busy ${LANG_ENGLISH} "Close Rustriva and any other Rustriva setup in this account, then try again."
LangString Busy ${LANG_ITALIAN} "Chiudi Rustriva e le altre installazioni di Rustriva in corso per questo account, poi riprova."
LangString Older ${LANG_ENGLISH} "A newer Rustriva version is already installed. Use that version's installer."
LangString Older ${LANG_ITALIAN} "È già installata una versione più recente di Rustriva. Usa il programma di installazione di quella versione."
LangString Conflict ${LANG_ENGLISH} "Setup found a conflicting file or installation. Review the existing installation before trying again."
LangString Conflict ${LANG_ITALIAN} "Un file o un'installazione esistente è in conflitto con questa operazione. Controlla l'installazione esistente e riprova."
LangString Failed ${LANG_ENGLISH} "Setup could not complete. Check that the installation files are accessible, then try again."
LangString Failed ${LANG_ITALIAN} "Impossibile completare l'operazione. Controlla che i file dell'installazione siano accessibili e riprova."
LangString un.Busy ${LANG_ENGLISH} "Close Rustriva and any other Rustriva setup in this account, then try again."
LangString un.Busy ${LANG_ITALIAN} "Chiudi Rustriva e le altre installazioni di Rustriva in corso per questo account, poi riprova."
LangString un.Conflict ${LANG_ENGLISH} "Setup found a conflicting file or installation. Review the existing installation before trying again."
LangString un.Conflict ${LANG_ITALIAN} "Un file o un'installazione esistente è in conflitto con questa operazione. Controlla l'installazione esistente e riprova."
LangString un.Failed ${LANG_ENGLISH} "Rustriva could not be removed. Close any app using its installation files, then try again."
LangString un.Failed ${LANG_ITALIAN} "Impossibile rimuovere Rustriva. Chiudi le app che usano i file di installazione di Rustriva, poi riprova."

Function .onInit
    ${IfNot} ${IsNativeAMD64}
        IfSilent +2
        MessageBox MB_OK|MB_ICONSTOP "$(Unsupported)"
        SetErrorLevel 12
        Abort
    ${EndIf}
FunctionEnd

Function Welcome
    !insertmacro MUI_HEADER_TEXT "$(WelcomeTitle)" "Developer Preview"
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
        Abort
    ${EndIf}
    ${NSD_CreateLabel} 0 6u 100% 100u "$(WelcomeCopy)"
    Pop $0
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:$(InstallLabel)"
    nsDialogs::Show
FunctionEnd

!macro RunWorker Command Prefix
    nsExec::ExecToStack '"$PLUGINSDIR\InstallWorker.exe" ${Command}'
    Pop $0
    Pop $1
    ${If} $0 != 0
        ${If} $0 == 11
            StrCpy $2 "$(${Prefix}Busy)"
        ${ElseIf} $0 == 12
            StrCpy $2 "$(${Prefix}Conflict)"
        !if "${Prefix}" == ""
        ${ElseIf} $0 == 10
            StrCpy $2 "$(Older)"
        !endif
        ${Else}
            StrCpy $2 "$(${Prefix}Failed)"
            StrCpy $0 13
        ${EndIf}
        IfSilent +2
        MessageBox MB_OK|MB_ICONEXCLAMATION "$2"
        SetErrorLevel $0
        Abort
    ${EndIf}
!macroend

Section
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    File "InstallWorker.exe"
    SetOutPath "$PLUGINSDIR\payload"
    File "payload\*"
    # Keep the process out of its plugin directory so NSIS can remove it on exit.
    SetOutPath "$TEMP"
    ClearErrors
    WriteUninstaller "$PLUGINSDIR\Uninstall.exe"
    IfErrors 0 +5
    IfSilent +2
    MessageBox MB_OK|MB_ICONEXCLAMATION "$(Failed)"
    SetErrorLevel 13
    Abort
    !insertmacro RunWorker install ""
SectionEnd

Section "Uninstall"
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    File "InstallWorker.exe"
    SetOutPath "$TEMP"
    !insertmacro RunWorker uninstall un.
SectionEnd
