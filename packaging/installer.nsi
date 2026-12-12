Unicode true
RequestExecutionLevel user
Name "OMP GUI"
OutFile "${OUTPUT_FILE}"
!ifdef SIGNING_THUMBPRINT
    !uninstfinalize '"${SIGNTOOL}" sign /s My /sha1 ${SIGNING_THUMBPRINT} /fd SHA256 ${SIGNING_TIMESTAMP_ARGS} "%1"' = 0
!endif
InstallDir "$LOCALAPPDATA\Programs\OMP GUI"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\OMP GUI"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"

!include "x64.nsh"

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

!macro RequireClosed executable failure
    IfFileExists "$INSTDIR\${executable}" 0 +5
    ClearErrors
    FileOpen $0 "$INSTDIR\${executable}" a
    IfErrors ${failure}
    FileClose $0
!macroend

Function .onInit
    ${IfNot} ${RunningX64}
        IfSilent +2
        MessageBox MB_ICONSTOP "OMP GUI requires 64-bit Windows."
        SetErrorLevel 1
        Quit
    ${EndIf}
FunctionEnd

Section "OMP GUI"
    !insertmacro RequireClosed "omp-gui.exe" install_error
    !insertmacro RequireClosed "omp-host.exe" install_error
    SetOutPath "$INSTDIR"
    File "${BIN_DIR}\omp-gui.exe"
    File "${BIN_DIR}\omp-host.exe"
    File "${INSTALL_DOC}"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    IfErrors install_error
    ReadRegStr $1 HKCU "${UNINSTALL_KEY}" "InstallLocation"
    ClearErrors
    ; Explorer may still have the existing shortcut open during an in-place upgrade.
    ${If} $1 != $INSTDIR
    ${OrIfNot} ${FileExists} "$SMPROGRAMS\OMP GUI.lnk"
        CreateShortcut "$SMPROGRAMS\OMP GUI.lnk" "$INSTDIR\omp-gui.exe"
        IfErrors install_error
    ${EndIf}
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "OMP GUI"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\omp-gui.exe"'
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    IfErrors install_error
    Goto install_done

install_error:
    IfSilent +2
    MessageBox MB_ICONSTOP "Installation could not finish. Close OMP GUI and its background host, then try again."
    SetErrorLevel 1
    Quit
install_done:
SectionEnd

Section "Uninstall"
    !insertmacro RequireClosed "omp-gui.exe" uninstall_error
    !insertmacro RequireClosed "omp-host.exe" uninstall_error
    ClearErrors
    Delete "$INSTDIR\omp-gui.exe"
    Delete "$INSTDIR\omp-host.exe"
    Delete "$INSTDIR\install.md"
    Delete "$SMPROGRAMS\OMP GUI.lnk"
    IfErrors uninstall_error
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    IfErrors uninstall_error
    Delete "$INSTDIR\uninstall.exe"
    IfErrors uninstall_error
    RMDir "$INSTDIR"
    Goto uninstall_done

uninstall_error:
    IfSilent +2
    MessageBox MB_ICONSTOP "Uninstall could not finish. Close OMP GUI and its background host, then try again."
    SetErrorLevel 1
    Quit
uninstall_done:
SectionEnd
