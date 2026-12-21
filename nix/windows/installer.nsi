; Ferrex Player's Windows installer (nix/windows/release.nix). Per user, no administrator rights:
; the player goes to %LOCALAPPDATA%\Programs\Ferrex Player, with a Start-menu entry and an
; uninstaller listed in Settings' installed apps. `setup.exe /S` installs silently; an installed
; copy is replaced in place. makensis defines SOURCE (the staged folder), OUT, VERSION,
; PRODUCT_VERSION and REVISION.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!define NAME "Ferrex Player"
!define EXE "ferrex-player.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FerrexPlayer"

Name "${NAME}"
OutFile "${OUT}"
; A fixed folder of the installer's own: removal deletes only what it put there.
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
BrandingText "${NAME} ${VERSION}"
Icon "${SOURCE}\ferrex-player.ico"
UninstallIcon "${SOURCE}\ferrex-player.ico"

VIProductVersion "${PRODUCT_VERSION}"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} installer"
VIAddVersionKey "LegalCopyright" "Ferrex contributors"
VIAddVersionKey "Comments" "Ferrex ${VERSION}, revision ${REVISION}"

!include "MUI2.nsh"
!define MUI_ICON "${SOURCE}\ferrex-player.ico"
!define MUI_UNICON "${SOURCE}\ferrex-player.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Only the kinds of file the installer puts in $INSTDIR.
!macro RemoveInstalledFiles
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\*.dll"
  Delete "$INSTDIR\ferrex-player.ico"
  RMDir /r "$INSTDIR\licenses"
!macroend

Section "Install"
  ; A running copy holds its files open; ask it to close first.
  nsExec::Exec 'taskkill /IM "${EXE}"'
  Sleep 500
  ; Replace the previous version's files rather than mixing two versions' DLLs.
  !insertmacro RemoveInstalledFiles
  SetOutPath "$INSTDIR"
  File /r "${SOURCE}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\ferrex-player.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Ferrex"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\ferrex-player.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  nsExec::Exec 'taskkill /IM "${EXE}"'
  Sleep 500
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; The player's settings and library cache live in the user's profile, not here, and stay.
  !insertmacro RemoveInstalledFiles
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
