!macro customUnInstall
  ${IfNot} ${isUpdated}
  ${AndIfNot} ${Silent}
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Remove Clipline settings, credentials and caches? These are shared with other Clipline installations." IDNO clipline_cleanup_done
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete recordings created by Clipline?" IDNO clipline_keep_recordings
    nsExec::ExecToLog '"$INSTDIR\resources\target\release\clipline-app.exe" --uninstall-cleanup --delete-recordings'
    Goto clipline_cleanup_done
    clipline_keep_recordings:
    nsExec::ExecToLog '"$INSTDIR\resources\target\release\clipline-app.exe" --uninstall-cleanup'
    clipline_cleanup_done:
  ${EndIf}
!macroend
