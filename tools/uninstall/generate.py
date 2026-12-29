"""Rebase our small NSIS patch explicitly when the pinned Tauri CLI changes."""
import argparse
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
UPSTREAM = Path(__file__).with_name("upstream.nsi")
OUTPUT = ROOT / "apps/desktop/src-tauri/installer.nsi"
SHA256 = "20f4ecc730defb71f1342eaeaec4021df13be3d843abba0effe88ea5835fa079"


def generate():
    raw = UPSTREAM.read_bytes()
    if hashlib.sha256(raw).hexdigest() != SHA256:
        raise ValueError("Upstream NSIS template hash changed; review the rebase")
    lock = json.loads((ROOT / "apps/desktop/package-lock.json").read_text())
    if lock["packages"]["node_modules/@tauri-apps/cli"]["version"] != "2.11.4":
        raise ValueError("Tauri CLI changed; rebase and test the uninstall template")
    text = raw.decode()
    # Create a new staging directory in the machine's Program Files tree. The
    # elevated installer must never launch a prerequisite from the user's TEMP.
    text = text.replace("Var WixMode", r'''Var WixMode
Var MachineStage
!macro CheckMachineRoot PATH MODE NEXT
  ClearErrors
  ExecWait '"$MachineStage\knegiswhisper-uninstall.exe" ${MODE} "${PATH}\."' $R9
  ${If} ${Errors}
  ${OrIf} $R9 <> 0
    SetErrorLevel 2
    ; The page that asks about the old version has hidden the window by now, and Abort shows
    ; its text only while files are being installed.
    BringToFront
    ${If} $PassiveMode <> 1
      MessageBox MB_OK|MB_ICONEXCLAMATION "Setup can't use this folder:$\n${PATH}$\n$\nIt is missing, isn't on a local drive, or can be changed by people who are not administrators.$\n$\n${NEXT}" /SD IDOK
    ${EndIf}
    Abort "Choose an administrator-protected local installation directory. Check the folder, its parent directories and installed executables."
  ${EndIf}
!macroend''', 1)
    text = text.replace("Function .onInit", r'''Function CreateMachineStage
  ClearErrors
  GetTempFileName $0 "$PROGRAMFILES64"
  IfErrors machine_stage_failed
  StrCpy $MachineStage "$0.dir"
  ; NSIS is a 32-bit process, including the pinned x64 Tauri bundler's
  ; x86-unicode plugin host. SECURITY_ATTRIBUTES is 12 bytes in this process.
  System::Call 'advapi32::ConvertStringSecurityDescriptorToSecurityDescriptorW(w "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", i 1, *p .r2, p 0)i.r1'
  StrCmp $1 0 machine_stage_release_marker
  System::Call '*(i 12, p r2, i 0)p.r3'
  StrCpy $1 0
  StrCmp $3 0 machine_stage_release_descriptor
  System::Call 'kernel32::CreateDirectoryW(w "$MachineStage", p r3)i.r1'
  System::Free $3
  machine_stage_release_descriptor:
  System::Call 'kernel32::LocalFree(p r2)'
  machine_stage_release_marker:
  Delete "$0"
  StrCmp $1 1 machine_stage_ready
  machine_stage_failed:
    StrCpy $MachineStage ""
    SetErrorLevel 2
    Abort "Could not create a protected installer staging directory under Program Files."
  machine_stage_ready:
  SetOutPath "$MachineStage"
  {{#each binaries}}
    !if "{{this}}" == "knegiswhisper-uninstall.exe"
      File "/oname=$MachineStage\knegiswhisper-uninstall.exe" "{{no-escape @key}}"
    !endif
  {{/each}}
FunctionEnd

Function CleanupMachineStage
  StrCmp $MachineStage "" machine_stage_done
  Delete "$MachineStage\MicrosoftEdgeWebview2Setup.exe"
  Delete "$MachineStage\MicrosoftEdgeWebView2RuntimeInstaller.exe"
  Delete "$MachineStage\knegiswhisper-uninstall.exe"
  Delete "$MachineStage\uninstall.exe"
  ${If} $OUTDIR == $MachineStage
    SetOutPath "$PROGRAMFILES64"
  ${EndIf}
  RMDir "$MachineStage"
  StrCpy $MachineStage ""
  machine_stage_done:
FunctionEnd

Function .onGUIEnd
  Call CleanupMachineStage
FunctionEnd
Function .onInstFailed
  Call CleanupMachineStage
FunctionEnd

Function .onInit
  Call CreateMachineStage''', 1)
    # A refused folder has set exit code 2, and the person can go on from there.
    text = text.replace("Function .onInstSuccess\n", "Function .onInstSuccess\n  SetErrorLevel 0\n  Call CleanupMachineStage\n")
    text = text.replace("Section EarlyChecks\n", 'Section EarlyChecks\n  !insertmacro CheckMachineRoot "$INSTDIR" "--check-install-root" "Start Setup again and choose a new folder under $PROGRAMFILES64."\n')
    for exe in ("MicrosoftEdgeWebview2Setup.exe", "MicrosoftEdgeWebView2RuntimeInstaller.exe"):
        text = text.replace("$TEMP\\" + exe, "$MachineStage\\" + exe)
    text = text.replace(r'StrCpy $6 "$MachineStage\MicrosoftEdgeWebview2Setup.exe"', 'StrCpy $6 "bootstrapper"')
    text = text.replace(r'StrCpy $6 "$MachineStage\MicrosoftEdgeWebView2RuntimeInstaller.exe"', 'StrCpy $6 "offline"')
    text = text.replace('; $6 holds the path to the webview2 installer', '; The helper selects the fixed staged image and validates its signer before launch.')
    text = text.replace('ExecWait "$6 ${WEBVIEW2INSTALLERARGS} /install" $1',
                        r'''ClearErrors
        ExecWait '"$MachineStage\knegiswhisper-uninstall.exe" --install-webview2 $6 ${WEBVIEW2INSTALLERARGS}' $1
        IfErrors 0 +2
          Abort "$(webview2AbortError)"''')
    # Per-machine setup may launch only the machine-registered Edge updater.
    text = text.replace('''          ${If} $R1 == ""
            ReadRegStr $R1 HKCU "SOFTWARE\\Microsoft\\EdgeUpdate" "path"
          ${EndIf}''', "")
    text = text.replace('ExecWait `"$R1" /install appguid=${WEBVIEW2APPGUID}&needsadmin=true` $1',
                        r'''ClearErrors
            ExecWait '"$MachineStage\knegiswhisper-uninstall.exe" --update-webview2' $1
            IfErrors 0 +2
              Abort "$(webview2AbortError)"''')
    start = text.index("; 1. Confirm uninstall page")
    end = text.index("; 2. Uninstalling Page", start)
    text = text[:start] + '''; 1. Direct NSIS uninstall always retains user data.
!define MUI_UNCONFIRMPAGE_TEXT_TOP "This removes KnegisWhisper and keeps user data and shared caches. Use Windows Installed apps to choose data removal."
!define MUI_PAGE_CUSTOMFUNCTION_PRE un.SkipIfPassive
!insertmacro MUI_UNPAGE_CONFIRM

''' + text[end:]
    start = text.index("  ; Delete app data if the checkbox is selected")
    end = text.index("  !ifmacrodef NSIS_HOOK_POSTUNINSTALL", start)
    text = text[:start] + text[end:]
    # Uninstall must not kill an active recording, including the race after the
    # helper preflight and direct/silent invocations of the NSIS executable.
    start = text.index("Section Uninstall")
    head, uninstall = text[:start], text[start:]
    uninstall = uninstall.replace('  !insertmacro CheckIfAppIsRunning "${MAINBINARYNAME}.exe" "${PRODUCTNAME}"', r'''  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${MAINBINARYNAME}.exe", i 0x80010000, i 0, p 0, i 3, i 0, p 0)p.r0'
    ${If} $0 <> -1
      System::Call 'kernel32::CloseHandle(p r0)'
      Goto uninstall_image_idle
    ${EndIf}
    IfSilent uninstall_running_abort
    ${IfThen} $PassiveMode <> 1 ${|} MessageBox MB_OK "Close KnegisWhisper before uninstalling, then retry." ${|}
    uninstall_running_abort:
    SetErrorLevel 2
    Quit
    uninstall_image_idle:
  ${EndIf}

  ; Delete nothing unless uninstall.exe can be moved at the end. It can't when it was started
  ; in place with _?=, as the v0.2.0 installer does to go back to that version.
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\uninstall.exe", i 0x00010000, i 7, p 0, i 3, i 0, p 0)p.r0'
  ${If} $0 <> -1
    System::Call 'kernel32::CloseHandle(p r0)'
  ${Else}
    SetErrorLevel 2
    Quit
  ${EndIf}''')
    # Check each known packaged file immediately after removal. Leave the
    # registration in place when a file remains, so the user can retry.
    for path in [r'$INSTDIR\${MAINBINARYNAME}.exe', r'$INSTDIR\\{{this.[1]}}']:
        old_delete = f'Delete "{path}"'
        uninstall = uninstall.replace(old_delete, old_delete + f'''
    ${{If}} ${{FileExists}} "{path}"
      SetErrorLevel 2
      Quit
    ${{EndIf}}''')
    text = head + uninstall
    # HKCU in NSIS belongs to the elevated account. Personal registry cleanup
    # belongs to the unelevated coordinator, just like AppData and credentials.
    start = text.index("  ; Removes the Autostart entry")
    end = text.index("  !ifmacrodef NSIS_HOOK_POSTUNINSTALL", start)
    text = text[:start] + text[end:]
    old = r'  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""'
    assert text.count(old) == 1
    text = text.replace(old, r'''  ; ARP must not elevate this per-machine command before the asInvoker
  ; helper obtains consent. The helper elevates its own broker afterwards.
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoElevateOnModify" 1
  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\knegiswhisper-uninstall.exe$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "QuietUninstallString" "$\"$INSTDIR\knegiswhisper-uninstall.exe$\" --quiet"
  WriteRegStr SHCTX "${UNINSTKEY}" "NSISUninstallString" "$\"$INSTDIR\uninstall.exe$\""''')
    old = 'ReadRegStr $R1 SHCTX "${UNINSTKEY}" "UninstallString"'
    # Upgrades invoke only a copy of the checked uninstaller under the registered root.
    # A historical command string need not point to that file.
    prior = 'ReadRegStr $4 SHCTX "${MANUPRODUCTKEY}" ""\n      ' + old
    assert text.count(prior) == 1
    text = text.replace(prior, r'''ReadRegStr $4 SHCTX "${MANUPRODUCTKEY}" ""
      StrCpy $R8 "$(dontUninstall)"
      ${IfThen} $R0 = 0 ${|} StrCpy $R8 "$(addOrReinstall)" ${|} ; the same version has other choices
      !insertmacro CheckMachineRoot "$4" "--check-installed-root" "Choose $\"$R8$\" and, on the next page, a new folder under $PROGRAMFILES64."
      ; An NSIS program keeps its own file open until it ends, so the installed
      ; uninstaller can't remove itself. Run a copy from the protected stage.
      Delete "$MachineStage\uninstall.exe"
      CopyFiles /SILENT "$4\uninstall.exe" "$MachineStage"
      StrCpy $R1 '"$MachineStage\uninstall.exe"'
'''.rstrip())
    assert text.count(old) == 1
    text = text.replace(old, '''ReadRegStr $R1 SHCTX "${UNINSTKEY}" "NSISUninstallString"
  ${If} $R1 == ""
    ReadRegStr $R1 SHCTX "${UNINSTKEY}" "UninstallString"
  ${EndIf}''')
    # Keep the registered helper available until the uninstaller can move.
    # Only schedule removal after BOTH moves succeed; rollback needs the first
    # image intact when a lock prevents the second move.
    old = r'    Delete "$INSTDIR\\{{this}}"'
    assert text.count(old) == 1
    text = text.replace(old, r'''    ${If} "{{this}}" != "knegiswhisper-uninstall.exe"
      Delete "$INSTDIR\\{{this}}"
    ${EndIf}''')
    old = r'  Delete "$INSTDIR\uninstall.exe"'
    assert text.count(old) == 1
    text = text.replace(old, r'''  ; Begin recoverable uninstall entry-point removal
  ClearErrors
  GetTempFileName $R8 "$INSTDIR"
  IfErrors uninstall_entry_points_failed
  GetTempFileName $R9 "$INSTDIR"
  IfErrors uninstall_entry_points_release_first_slot
  Delete "$R8"
  Delete "$R9"
  IfErrors uninstall_entry_points_failed
  ClearErrors
  Rename "$INSTDIR\uninstall.exe" "$R8"
  IfErrors uninstall_entry_points_failed
  ${If} ${FileExists} "$INSTDIR\knegiswhisper-uninstall.exe"
    ClearErrors
    Rename "$INSTDIR\knegiswhisper-uninstall.exe" "$R9"
    IfErrors uninstall_entry_points_rollback
  ${EndIf}

  ; No fallible move remains. Unique names keep a reinstall before reboot safe.
  Delete /REBOOTOK "$R8"
  Delete /REBOOTOK "$R9"
  Goto uninstall_entry_points_done

  uninstall_entry_points_rollback:
    ClearErrors
    Rename "$R8" "$INSTDIR\uninstall.exe"
    IfErrors uninstall_entry_points_restore_failed
    Goto uninstall_entry_points_failed

  uninstall_entry_points_release_first_slot:
    Delete "$R8"
  uninstall_entry_points_failed:
    SetErrorLevel 2
    Quit

  uninstall_entry_points_restore_failed:
    ; A separate obstruction prevented rollback. Never report this as a
    ; retryable lock or success: keep the image and name its recovery location.
    IfSilent uninstall_entry_points_restore_failed_exit
    MessageBox MB_OK|MB_ICONSTOP "Uninstall could not restore its entry point. The uninstaller is preserved at $R8. Repair the installation before retrying."
    uninstall_entry_points_restore_failed_exit:
    SetErrorLevel 3
    Quit
  uninstall_entry_points_done:
  ; End recoverable uninstall entry-point removal''')
    text = text.replace('  RMDir "$INSTDIR"', '  RMDir /REBOOTOK "$INSTDIR"')
    # A previous coordinator may have left a running image awaiting reboot.
    # Treat Windows' success-with-reboot code as success during reinstall too.
    text = text.replace('    ${If} $0 <> 0\n', '    ${If} $0 <> 0\n    ${AndIf} $0 <> 3010\n', 1)
    text += '''
; The coordinator reports pending file removal honestly and never restarts.
Function un.onUninstSuccess
  IfRebootFlag 0 +2
    SetErrorLevel 3010
FunctionEnd
'''
    return "; Generated by tools/uninstall/generate.py. Do not edit by hand.\n" + text


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    generated = generate()
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != generated:
            raise SystemExit("Stale installer.nsi; run python tools/uninstall/generate.py")
    else:
        OUTPUT.write_text(generated, encoding="utf-8", newline="\n")
