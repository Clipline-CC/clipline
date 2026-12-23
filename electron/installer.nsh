; electron-builder's default close action force-stops every process in the
; install directory, bypassing the recorder's finalization and replay queue.
!macro customCheckAppRunning
  StrCpy $R1 0
  clipline_wait_for_exit:
    ${nsProcess::FindProcess} "${APP_EXECUTABLE_FILENAME}" $R0
    ${If} $R0 != 0
      ${nsProcess::FindProcess} "clipline-recorder.exe" $R0
    ${EndIf}
    ${If} $R0 == 0
      ; The updater starts the installer immediately before exiting.
      ${If} ${isUpdated}
      ${AndIf} $R1 < 40
        IntOp $R1 $R1 + 1
        Sleep 250
        Goto clipline_wait_for_exit
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Quit Clipline Electron from the system tray before continuing." /SD IDCANCEL IDRETRY clipline_wait_for_exit
      SetErrorLevel 1
      Quit
    ${EndIf}
!macroend

!macro customUnInstall
  ${IfNot} ${isUpdated}
    Push $0
    StrCpy $0 "--keep-data"
    IfSilent clipline_cleanup
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Remove Clipline settings, credentials and caches? These are shared with other Clipline installations." IDNO clipline_cleanup
    StrCpy $0 ""
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete recordings created by Clipline?" IDNO clipline_cleanup
    StrCpy $0 "--delete-recordings"
    clipline_cleanup:
    nsExec::ExecToLog '"$INSTDIR\resources\target\release\clipline-recorder.exe" --uninstall-cleanup $0'
    Pop $0
    ${If} $0 != "0"
      MessageBox MB_OK|MB_ICONEXCLAMATION "Clipline cleanup failed ($0). Quit both versions from the tray and retry uninstalling." /SD IDOK
      SetErrorLevel 1
      Abort
    ${EndIf}
    Pop $0
  ${EndIf}
!macroend
