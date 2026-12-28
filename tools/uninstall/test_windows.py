"""Execute the generated removal fragment against disposable files, never an installed app.

On Windows, requires NSIS_MAKENSIS or the compiler cached by a Tauri NSIS build.
No registry, credentials, elevation or profile cleanup is involved.
"""
import contextlib
import ctypes
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import generate


@contextlib.contextmanager
def deny_delete_sharing(path):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateFileW.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32,
                                  ctypes.c_uint32, ctypes.c_void_p,
                                  ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
    kernel.CreateFileW.restype = ctypes.c_void_p
    kernel.CloseHandle.argtypes = [ctypes.c_void_p]
    kernel.CloseHandle.restype = ctypes.c_int
    # GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING. Readers may run; rename may not.
    handle = kernel.CreateFileW(str(path), 0x80000000, 1, None, 3, 0, None)
    if handle == ctypes.c_void_p(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        kernel.CloseHandle(handle)


@unittest.skipUnless(sys.platform == "win32", "Native NSIS file-sharing regression")
class WindowsEntryPointRecovery(unittest.TestCase):
    def test_security_staging_and_root_checks_compile_with_the_packaged_nsis(self):
        # Compile the checked-in fragments. Never run the administrative installer.
        import re
        compiler = Path(os.environ.get("NSIS_MAKENSIS", str(
            Path(os.environ["LOCALAPPDATA"]) / "tauri/NSIS/makensis.exe")))
        text = generate.generate()
        macro = text[text.index("Var MachineStage"):text.index("!macroend", text.index("Var MachineStage")) + len("!macroend")]
        start = text.index("Function CreateMachineStage")
        stage = text[start:text.index("Function .onInit", start)]
        stage = re.sub(r"  \{\{#each binaries\}\}.*?  \{\{/each\}\}", "", stage, flags=re.S)
        webview = text.split("Section WebView2", 1)[1].split("SectionEnd", 1)[0]
        launches = [line for line in webview.splitlines() if "ExecWait " in line]
        self.assertEqual(len(launches), 2)
        script = ('Unicode true\nName "Compile-only machine staging"\nOutFile "stage.exe"\n'
                  'RequestExecutionLevel user\n!include "LogicLib.nsh"\nVar PassiveMode\n' + macro + '\n' + stage
                  + '\n!define WEBVIEW2INSTALLERARGS "/silent"\nSection\n  StrCpy $PassiveMode 0\n  Call CreateMachineStage\n'
                  + '  !insertmacro CheckMachineRoot "$INSTDIR" "--check-install-root" "Next step."\n'
                  + '\n'.join(launches) + '\nSectionEnd\n')
        with tempfile.TemporaryDirectory(dir=self.root) as scratch:
            fixture = Path(scratch) / "stage.nsi"
            fixture.write_text(script, encoding="utf-8")
            subprocess.run([str(compiler), "/V2", str(fixture)], cwd=scratch, check=True)

    @classmethod
    def setUpClass(cls):
        compiler = Path(os.environ.get("NSIS_MAKENSIS", str(
            Path(os.environ["LOCALAPPDATA"]) / "tauri/NSIS/makensis.exe")))
        if not compiler.is_file():
            raise RuntimeError("Build the NSIS installer first or set NSIS_MAKENSIS")
        cls.temporary = tempfile.TemporaryDirectory(prefix="knegis-uninstall-regression-")
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.root = Path(cls.temporary.name).resolve()
        text = generate.generate()
        start = text.index("  ; Begin recoverable uninstall entry-point removal")
        end = text.index("  ; End recoverable uninstall entry-point removal", start)
        # Compile the exact generated production fragment, including error
        # branches and delayed-delete instructions, rather than reimplementing it.
        fragment = text[start:end]
        script = r'''Unicode true
Name "Knegis disposable entry-point regression"
OutFile "fixture.exe"
RequestExecutionLevel user
SilentInstall silent
!include "LogicLib.nsh"
Section
  ${If} $EXEFILE == "knegiswhisper-uninstall.exe"
    SetErrorLevel 0
    Quit
  ${EndIf}
  StrCpy $INSTDIR "$EXEDIR\payload"
''' + fragment + r'''
  SetErrorLevel 0
SectionEnd
'''
        # A real uninstaller, from the start of the generated section to the main program's removal
        # and then the same fragment, and the installer's own lines that start it before an upgrade.
        # Unlike the dummy file, it holds its own image open.
        section = text.split("Section Uninstall", 1)[1]
        section = section[:section.index("  ; Delete resources")]
        leave = text.split("Function PageLeaveReinstall", 1)[1].split("FunctionEnd", 1)[0]
        begin = leave.index("\n", leave.index('"--check-installed-root"')) + 1
        upgrade = leave[begin:leave.index("    ${EndIf}", begin)]
        completion = text[text.index("Function un.onUninstSuccess"):]
        setup = r'''Unicode true
Name "Knegis disposable uninstaller regression"
OutFile "setup.exe"
RequestExecutionLevel user
SilentInstall silent
SilentUnInstall silent
!include "LogicLib.nsh"
!define MAINBINARYNAME "knegiswhisper-desktop"
Var MachineStage
Var PassiveMode
Var UpdateMode
Section
  StrCpy $4 "$EXEDIR\payload"
  StrCpy $MachineStage "$EXEDIR\stage"
  ${IfNot} ${FileExists} "$4\uninstall.exe"
    WriteUninstaller "$4\uninstall.exe"
    SetErrorLevel 0
    Quit
  ${EndIf}
  ClearErrors
''' + upgrade + r'''
  ${IfThen} ${Errors} ${|} StrCpy $0 99 ${|}
  SetErrorLevel $0
  Quit
SectionEnd
Section Uninstall
''' + section + fragment + r'''
SectionEnd
''' + completion
        for name, source in (("fixture.nsi", script), ("setup.nsi", setup)):
            (cls.root / name).write_text(source, encoding="utf-8")
            result = subprocess.run([str(compiler), "/V2", name], cwd=cls.root,
                                    capture_output=True, text=True, timeout=60)
            if result.returncode:
                raise RuntimeError(result.stdout + result.stderr)

    def setUp(self):
        self.temporary_case = tempfile.TemporaryDirectory(dir=self.root)
        self.addCleanup(self.temporary_case.cleanup)
        self.case = Path(self.temporary_case.name).resolve()
        assert self.case.is_relative_to(self.root)
        self.runner = self.case / "fixture.exe"
        shutil.copy2(self.root / "fixture.exe", self.runner)
        self.payload = self.case / "payload"
        self.payload.mkdir()
        self.helper = self.payload / "knegiswhisper-uninstall.exe"
        self.uninstaller = self.payload / "uninstall.exe"
        shutil.copy2(self.runner, self.helper)
        self.uninstaller.write_bytes(b"fictional uninstall image")
        self.sentinel = self.case / "unrelated"
        self.sentinel.write_bytes(b"retain")
        self.originals = {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                          for p in self.payload.iterdir()}

    def run_fragment(self):
        return subprocess.run([str(self.runner), "/S"], cwd=self.case, timeout=30).returncode

    def install_real_uninstaller(self):
        self.installer = self.case / "setup.exe"
        shutil.copy2(self.root / "setup.exe", self.installer)
        self.stage = self.case / "stage"
        self.stage.mkdir()
        self.uninstaller.unlink()
        self.assertEqual(self.run_installer(), 0)
        (self.payload / "knegiswhisper-desktop.exe").write_bytes(b"fictional application")
        self.originals = {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                          for p in self.payload.iterdir()}
        self.assertEqual(set(self.originals), {"uninstall.exe", "knegiswhisper-uninstall.exe",
                                               "knegiswhisper-desktop.exe"})

    def run_installer(self):
        return subprocess.run([str(self.installer), "/S"], cwd=self.case, timeout=30).returncode

    def run_uninstaller(self, image):
        # NSIS takes everything after _?= as the folder, so it comes last and unquoted.
        return subprocess.run(f'"{image}" /S _?={self.payload}', cwd=self.case,
                              timeout=30).returncode

    def assert_retryable(self):
        self.assertEqual({p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                          for p in self.payload.iterdir()}, self.originals)
        # Both registry command forms would still resolve to a loadable helper.
        # This does not simulate ARP/UAC: it only verifies the paths survived.
        for args in [[], ["--quiet"]]:
            self.assertEqual(subprocess.run([str(self.helper), *args], timeout=30).returncode, 0)
        self.assertEqual(self.sentinel.read_bytes(), b"retain")

    def assert_completed(self):
        self.assertEqual(list(self.payload.iterdir()), [])
        self.assertEqual(self.sentinel.read_bytes(), b"retain")

    def test_locked_uninstaller_keeps_helper_and_retry_works(self):
        with deny_delete_sharing(self.uninstaller):
            self.assertEqual(self.run_fragment(), 2)
            self.assert_retryable()
            self.assertEqual(self.run_fragment(), 2)
            self.assert_retryable()
        self.assertEqual(self.run_fragment(), 0)
        self.assert_completed()

    def test_locked_helper_restores_uninstaller_and_retry_works(self):
        with deny_delete_sharing(self.helper):
            self.assertEqual(self.run_fragment(), 2)
            self.assert_retryable()
        self.assertEqual(self.run_fragment(), 0)
        self.assert_completed()

    def test_success_removes_both_images_and_keeps_sibling(self):
        self.assertEqual(self.run_fragment(), 0)
        self.assert_completed()

    def test_an_uninstaller_started_in_place_deletes_nothing(self):
        # It can't move itself at the end. The v0.2.0 installer starts it like this to go back.
        self.install_real_uninstaller()
        self.assertEqual(self.run_uninstaller(self.uninstaller), 2)
        self.assert_retryable()

    def test_a_copy_finishes_what_v0_2_0_left_half_done(self):
        self.install_real_uninstaller()
        (self.payload / "knegiswhisper-desktop.exe").unlink()
        copy = self.stage / "uninstall.exe"
        shutil.copy2(self.uninstaller, copy)
        self.assertEqual(self.run_uninstaller(copy), 0)
        self.assert_completed()

    def test_a_copy_beside_the_installed_uninstaller_removes_everything_but_itself(self):
        self.install_real_uninstaller()
        copy = self.payload / "uninstall-copy.exe"
        shutil.copy2(self.uninstaller, copy)
        self.assertEqual(self.run_uninstaller(copy), 0)
        copy.unlink()
        self.assert_completed()

    def test_the_upgrade_lines_remove_a_real_uninstaller(self):
        self.install_real_uninstaller()
        self.assertEqual(self.run_installer(), 0)
        self.assert_completed()


if __name__ == "__main__":
    unittest.main()
