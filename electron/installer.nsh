; electron-builder's default close action force-stops every process in the
; install directory, bypassing the recorder's finalization and replay queue.
!macro CliplineCheckImage file
  ; Windows denies write access to a mapped executable. OPEN_EXISTING never
  ; creates or truncates it. Ignore copies running from other installations.
  ${If} ${FileExists} "${file}"
    System::Call 'kernel32::CreateFileW(w "${file}", i 0x40000000, i 7, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 P= -1
      Goto clipline_image_busy
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

!macro customCheckAppRunning
  StrCpy $R1 0
  clipline_wait_for_exit:
    !insertmacro CliplineCheckImage "$INSTDIR\${APP_EXECUTABLE_FILENAME}"
    !insertmacro CliplineCheckImage "$INSTDIR\resources\target\release\clipline-recorder.exe"
    Goto clipline_images_free
  clipline_image_busy:
    ; The updater starts the installer immediately before exiting.
    ${If} ${isUpdated}
    ${AndIf} $R1 < 40
      IntOp $R1 $R1 + 1
      Sleep 250
      Goto clipline_wait_for_exit
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Quit Clipline Electron from the system tray and check write access to $INSTDIR before continuing." /SD IDCANCEL IDRETRY clipline_wait_for_exit
    SetErrorLevel 1
    Quit
  clipline_images_free:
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
