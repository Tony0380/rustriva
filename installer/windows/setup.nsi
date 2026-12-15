Unicode true
Target x86-unicode
RequestExecutionLevel user
ManifestDPIAware true
CRCCheck force
SetCompressor /SOLID lzma
OutFile "${SETUP_NAME}"
Name "Rustriva"
BrandingText "Rustriva"
Icon "rustriva.ico"
UninstallIcon "rustriva.ico"
ShowInstDetails nevershow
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

Var Installed
Var OpenChoice
Var OpenCheckbox

!define MUI_ICON "rustriva.ico"
!define MUI_UNICON "rustriva.ico"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "rustriva-header.bmp"

Page custom Welcome
!define MUI_PAGE_HEADER_TEXT "$(InstallingTitle)"
!define MUI_PAGE_HEADER_SUBTEXT "$(InstallingCopy)"
!insertmacro MUI_PAGE_INSTFILES
Page custom Finish FinishLeave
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
LangString InstallingTitle ${LANG_ENGLISH} "Installing Rustriva"
LangString InstallingTitle ${LANG_ITALIAN} "Installazione di Rustriva"
LangString InstallingCopy ${LANG_ENGLISH} "Checking and installing Rustriva ${PRODUCT_VERSION}."
LangString InstallingCopy ${LANG_ITALIAN} "Verifica e installazione di Rustriva ${PRODUCT_VERSION}."
LangString FinishTitle ${LANG_ENGLISH} "Rustriva ${PRODUCT_VERSION} is ready"
LangString FinishTitle ${LANG_ITALIAN} "Rustriva ${PRODUCT_VERSION} è pronto"
LangString FinishCopy ${LANG_ENGLISH} "You can open Rustriva now or find it in the Start menu later."
LangString FinishCopy ${LANG_ITALIAN} "Puoi aprire Rustriva adesso o trovarlo più tardi nel menu Start."
LangString OpenLabel ${LANG_ENGLISH} "&Open Rustriva"
LangString OpenLabel ${LANG_ITALIAN} "&Apri Rustriva"
LangString DoneLabel ${LANG_ENGLISH} "&Finish"
LangString DoneLabel ${LANG_ITALIAN} "&Fine"
LangString LaunchFailed ${LANG_ENGLISH} "Rustriva is installed. Open it from the Start menu."
LangString LaunchFailed ${LANG_ITALIAN} "Rustriva è installato. Aprilo dal menu Start."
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
    !ifdef TEST_UI_LANGUAGE
    StrCpy $LANGUAGE "${TEST_UI_LANGUAGE}"
    !endif
    StrCpy $Installed 0
    StrCpy $OpenChoice 0
    ${IfNot} ${IsNativeAMD64}
        IfSilent +2
        MessageBox MB_OK|MB_ICONSTOP "$(Unsupported)"
        SetErrorLevel 12
        Abort
    ${EndIf}
FunctionEnd

Function Finish
    ${If} $Installed != 1
        Abort
    ${EndIf}
    !insertmacro MUI_HEADER_TEXT "$(FinishTitle)" "Developer Preview"
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
        Abort
    ${EndIf}
    ${NSD_CreateLabel} 0 6u 100% 32u "$(FinishCopy)"
    Pop $0
    ${NSD_CreateCheckbox} 0 34u 100% 16u "$(OpenLabel)"
    Pop $OpenCheckbox
    ${NSD_Uncheck} $OpenCheckbox
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:$(DoneLabel)"
    nsDialogs::Show
FunctionEnd

Function FinishLeave
    ${NSD_GetState} $OpenCheckbox $OpenChoice
FunctionEnd

Function .onInstSuccess
    IfSilent done
    ${If} $Installed == 1
    ${AndIf} $OpenChoice == ${BST_CHECKED}
        nsExec::ExecToStack '"$PLUGINSDIR\InstallWorker.exe" launch'
        Pop $0
        Pop $1
        ${If} $0 != 0
            MessageBox MB_OK|MB_ICONINFORMATION "$(LaunchFailed)"
        ${EndIf}
    ${EndIf}
    done:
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
    StrCpy $Installed 1
SectionEnd

Section "Uninstall"
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    File "InstallWorker.exe"
    SetOutPath "$TEMP"
    !insertmacro RunWorker uninstall un.
SectionEnd
