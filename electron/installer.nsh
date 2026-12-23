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
    ${AndIfNot} ${Silent}
      MessageBox MB_OK|MB_ICONEXCLAMATION "Clipline cleanup failed ($0). Some data may remain."
    ${EndIf}
    Pop $0
  ${EndIf}
!macroend
