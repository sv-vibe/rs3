; Installs rs3 native for the current user, without administrator rights.
; package.sh passes VERSION, FILES (what to install), SIZE (in KB), ICONS and OUT.
Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh

!define NAME "rs3 native"
!define ID "rs3-native"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ID}"
!define SCHEME "Software\Classes\${ID}"

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${ID}"
InstallDirRegKey HKCU "Software\${ID}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "${NAME} ${VERSION}"
VIProductVersion "${NUMBERS}.0"
VIAddVersionKey ProductName "${NAME}"
VIAddVersionKey FileDescription "${NAME} setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright ""

!define MUI_ICON "${ICONS}/rs3-native.ico"
!define MUI_UNICON "${ICONS}/rs3-native.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${ID}.exe"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Your threads and settings on this computer stay, in $LOCALAPPDATA\${ID}."
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE English

!ifdef SIGN
  !finalize '${SIGN} "%1"'
  !uninstfinalize '${SIGN} "%1"'
!endif

; Waits until neither the app nor its server runs, because Windows does not replace running programs.
; A silent run gives up after 20 seconds.
!macro WaitUntilClosed un
Function ${un}WaitUntilClosed
  StrCpy $1 0
  again:
  StrCpy $2 ""
  ${If} ${FileExists} "$INSTDIR\${ID}.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\${ID}.exe" a
    ${If} ${Errors}
      StrCpy $2 1
    ${Else}
      FileClose $0
    ${EndIf}
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\server\rs3.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\server\rs3.exe" a
    ${If} ${Errors}
      StrCpy $2 1
    ${Else}
      FileClose $0
    ${EndIf}
  ${EndIf}
  ${If} $2 == ""
    Return
  ${EndIf}
  IntOp $1 $1 + 1
  ${If} $1 < 20
    ; Its server takes a moment to stop after the window has closed.
    ${If} ${Silent}
    ${OrIf} $1 < 3
      Sleep 1000
      Goto again
    ${EndIf}
  ${EndIf}
  ${If} ${Silent}
    SetErrorLevel 2
    Abort
  ${EndIf}
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${NAME} is running. Close it, then try again." IDRETRY retry
  Abort
  retry:
  StrCpy $1 0
  Goto again
FunctionEnd
!macroend
!insertmacro WaitUntilClosed ""
!insertmacro WaitUntilClosed "un."

; Only what the installer has written, never the whole folder, which the user may have chosen.
!macro RemoveFiles
  RMDir /r "$INSTDIR\server"
  Delete "$INSTDIR\${ID}.exe"
  Delete "$INSTDIR\rs3-webhost.exe"
  Delete "$INSTDIR\${ID}.ico"
  Delete "$INSTDIR\wsl-runtime.tar.gz"
  Delete "$INSTDIR\wsl-runtime.tar.gz.sha256"
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "${NAME} needs 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section
  Call WaitUntilClosed
  ; An upgrade leaves nothing of the old version behind.
  !insertmacro RemoveFiles
  SetOutPath "$INSTDIR"
  File /r "${FILES}/*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${ID}.exe" "" "$INSTDIR\${ID}.ico"

  WriteRegStr HKCU "Software\${ID}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${SCHEME}" "" "URL:${NAME}"
  WriteRegStr HKCU "${SCHEME}" "URL Protocol" ""
  WriteRegStr HKCU "${SCHEME}\DefaultIcon" "" "$INSTDIR\${ID}.ico"
  WriteRegStr HKCU "${SCHEME}\shell\open\command" "" '"$INSTDIR\${ID}.exe" "%1"'

  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\${ID}.ico"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "rs3"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" ${SIZE}
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

Section Uninstall
  Call un.WaitUntilClosed
  !insertmacro RemoveFiles
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${SCHEME}"
  DeleteRegKey HKCU "Software\${ID}"
  DeleteRegKey HKCU "${UNINSTALL}"
SectionEnd
