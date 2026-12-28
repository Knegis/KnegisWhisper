import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import generate


class TemplateContracts(unittest.TestCase):
    def test_direct_uninstaller_has_no_user_data_deletion(self):
        text = generate.generate()
        self.assertNotIn("DeleteAppDataCheckbox", text)
        self.assertNotIn('RmDir /r "$APPDATA', text)
        self.assertNotIn('RmDir /r "$LOCALAPPDATA', text)
        self.assertIn("keeps user data and shared caches", text)
        uninstall = text.split("Section Uninstall", 1)[1]
        self.assertNotIn("CheckIfAppIsRunning", uninstall)
        self.assertNotIn("DeleteRegValue HKCU", uninstall)
        self.assertNotIn('nsis_tauri_utils::FindProcess', uninstall)
        self.assertIn('CreateFileW(w "$INSTDIR\\${MAINBINARYNAME}.exe"', uninstall)

    def test_registration_and_upgrades_have_separate_entry_points(self):
        text = generate.generate()
        self.assertIn('"UninstallString" "$\\"$INSTDIR\\knegiswhisper-uninstall.exe$\\""', text)
        self.assertIn('"QuietUninstallString" "$\\"$INSTDIR\\knegiswhisper-uninstall.exe$\\" --quiet"', text)
        self.assertEqual(text.count('ReadRegStr $R1 SHCTX "${UNINSTKEY}" "NSISUninstallString"'), 1)
        self.assertIn('!insertmacro CheckMachineRoot "$4" "--check-installed-root"', text)
        self.assertIn('!insertmacro CheckMachineRoot "$INSTDIR" "--check-install-root"', text)
        self.assertLess(text.index("!macro CheckMachineRoot"), text.index("!insertmacro CheckMachineRoot"))
        self.assertIn('StrCpy $R1 "$R1 /UPDATE"', text)
        self.assertIn('${AndIf} $0 <> 3010', text)
        self.assertIn('WriteRegDWORD SHCTX "${UNINSTKEY}" "NoElevateOnModify" 1', text)

    def assert_in_order(self, text, steps):
        place = 0
        for step in steps:
            found = text.find(step, place)
            self.assertNotEqual(found, -1, f"{step!r} is missing or comes too early")
            place = found + len(step)

    def test_the_previous_uninstaller_runs_from_a_protected_copy(self):
        # NSIS keeps the file it runs from open until it ends. Started in place with _?=, the
        # installed uninstaller could not move itself and stopped after the app was deleted.
        text = generate.generate()
        leave = text.split("Function PageLeaveReinstall", 1)[1].split("FunctionEnd", 1)[0]
        self.assert_in_order(leave, [
            '!insertmacro CheckMachineRoot "$4" "--check-installed-root"',
            'Delete "$MachineStage\\uninstall.exe"',
            'CopyFiles /SILENT "$4\\uninstall.exe" "$MachineStage"',
            'StrCpy $R1 \'"$MachineStage\\uninstall.exe"\'',
            'StrCpy $R1 "$R1 _?=$4"',
            "ExecWait '$R1' $0"])
        self.assertNotIn('\'"$4\\uninstall.exe"\'', leave)
        cleanup = text.split("Function CleanupMachineStage", 1)[1].split("FunctionEnd", 1)[0]
        self.assert_in_order(cleanup, ['Delete "$MachineStage\\uninstall.exe"', 'RMDir "$MachineStage"'])

    def test_nothing_is_deleted_before_the_uninstaller_is_known_to_be_movable(self):
        uninstall = generate.generate().split("Section Uninstall", 1)[1]
        self.assert_in_order(uninstall, [
            'CreateFileW(w "$INSTDIR\\uninstall.exe", i 0x00010000',
            'Delete "$INSTDIR\\${MAINBINARYNAME}.exe"'])

    def test_a_refused_folder_is_explained_in_a_visible_window(self):
        macro = generate.generate().split("!macro CheckMachineRoot", 1)[1].split("!macroend", 1)[0]
        self.assert_in_order(macro, ["BringToFront", "MessageBox MB_OK", "${PATH}", "${NEXT}", "/SD IDOK", 'Abort "'])

    def test_the_advice_after_a_refused_old_folder_leads_to_an_installation(self):
        # The next page starts with the refused folder, and the page for the same version has no
        # choice that says not to uninstall.
        leave = generate.generate().split("Function PageLeaveReinstall", 1)[1].split("FunctionEnd", 1)[0]
        self.assert_in_order(leave, [
            'StrCpy $R8 "$(dontUninstall)"',
            '${IfThen} $R0 = 0 ${|} StrCpy $R8 "$(addOrReinstall)" ${|}',
            '"--check-installed-root" "Choose $\\"$R8$\\" and, on the next page, a new folder under $PROGRAMFILES64."'])

    def test_a_finished_setup_reports_success(self):
        # A refused folder sets exit code 2, and the person can go on from there.
        success = generate.generate().split("Function .onInstSuccess", 1)[1]
        self.assert_in_order(success, ["SetErrorLevel 0", "FunctionEnd"])

    def test_prerequisite_runs_from_fresh_protected_staging(self):
        text = generate.generate()
        section = text.split("Section WebView2", 1)[1].split("SectionEnd", 1)[0]
        self.assertNotIn("$TEMP", section)
        self.assertIn('GetTempFileName $0 "$PROGRAMFILES64"', text)
        self.assertIn('O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)', text)
        self.assertIn('CreateDirectoryW(w "$MachineStage", p r3)', text)
        self.assertIn('File "/oname=$MachineStage\\MicrosoftEdgeWebview2Setup.exe"', section)
        self.assertIn('File "/oname=$MachineStage\\MicrosoftEdgeWebView2RuntimeInstaller.exe"', section)
        self.assertIn(r'--install-webview2 $6 ${WEBVIEW2INSTALLERARGS}', section)
        self.assertIn('--update-webview2', section)
        self.assertIn('StrCpy $6 "bootstrapper"', section)
        self.assertIn('StrCpy $6 "offline"', section)
        launches = [line for line in section.splitlines() if "ExecWait " in line]
        self.assertEqual(len(launches), 2)
        self.assertTrue(all(r'"$MachineStage\knegiswhisper-uninstall.exe"' in line for line in launches))
        self.assertNotIn('ReadRegStr $R1 HKCU', section)

    def test_entry_points_remain_recoverable_until_both_moves_succeed(self):
        text = generate.generate()
        uninstall = text.split("Section Uninstall", 1)[1]
        start = uninstall.index("; Begin recoverable uninstall entry-point removal")
        before, removal = uninstall[:start], uninstall[start:]
        self.assertNotIn('Rename "$INSTDIR\\\\{{this}}"', before)
        self.assertNotIn('Delete /REBOOTOK', before)
        first = removal.index('Rename "$INSTDIR\\uninstall.exe" "$R8"')
        second = removal.index('Rename "$INSTDIR\\knegiswhisper-uninstall.exe" "$R9"')
        self.assertLess(first, second)
        self.assertLess(second, removal.index('Delete /REBOOTOK "$R8"'))
        rollback = removal.split('uninstall_entry_points_rollback:', 1)[1]
        self.assertIn('Rename "$R8" "$INSTDIR\\uninstall.exe"', rollback)
        self.assertIn('IfErrors uninstall_entry_points_restore_failed', rollback)

    def test_cli_upgrade_requires_review(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "apps/desktop").mkdir(parents=True)
            (root / "apps/desktop/package-lock.json").write_text(json.dumps({
                "packages": {"node_modules/@tauri-apps/cli": {"version": "99.0.0"}}
            }))
            with patch.object(generate, "ROOT", root), self.assertRaisesRegex(ValueError, "Tauri CLI changed"):
                generate.generate()

    def test_template_tampering_requires_review(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "upstream.nsi"
            path.write_text("different template")
            with patch.object(generate, "UPSTREAM", path), self.assertRaisesRegex(ValueError, "hash changed"):
                generate.generate()


if __name__ == "__main__":
    unittest.main()
