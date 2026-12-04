"""Operation-private scratch directories for maintainer downloads and audio."""
import os
import stat
import subprocess
import sys
import tempfile
import uuid
from contextlib import contextmanager
from pathlib import Path


def _trusted_posix_parent(directory):
    for parent in (*reversed(directory.parents), directory):
        info = parent.lstat()
        trusted = info.st_uid in (0, os.getuid())
        replaceable = info.st_mode & 0o022 and not info.st_mode & stat.S_ISVTX
        acl_can_write = False
        if sys.platform == "darwin":
            listing = subprocess.check_output(["/bin/ls", "-lden", str(parent)], text=True, env={**os.environ, "LC_ALL": "C"})
            for line in listing.splitlines():
                index, separator, entry = line.strip().partition(":")
                if not separator or not index.isdecimal() or " deny " in entry:
                    continue
                _, allowed, rights = entry.partition(" allow ")
                read_only = {"list", "search", "read", "readattr", "readextattr", "readsecurity"}
                if not allowed or not set(rights.strip().split(",")).issubset(read_only):
                    acl_can_write = True
                    break
        if not stat.S_ISDIR(info.st_mode) or not trusted or replaceable or acl_can_write:
            raise ValueError(f"Scratch directory ancestry permits replacement by another account: {parent}")


@contextmanager
def private_directory(prefix, parent=None):
    directory = Path(parent if parent is not None else tempfile.gettempdir()).resolve(strict=True)
    if os.name != "nt":
        _trusted_posix_parent(directory)
        with tempfile.TemporaryDirectory(prefix=prefix, dir=directory) as scratch:
            yield Path(scratch)
        return

    scratch = directory / (prefix + uuid.uuid4().hex)
    powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    source = Path(__file__).with_name("WindowsPrivateStage.cs")
    script = "$ErrorActionPreference='Stop'\nAdd-Type -Path $env:KW_PIN_GUARD_SOURCE\n[PrivateStage]::Run($env:KW_PIN_STAGE_PATH)"
    with subprocess.Popen(
        [str(powershell), "-NoProfile", "-NonInteractive", "-Command", script],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        env={**os.environ, "KW_PIN_STAGE_PATH": str(scratch), "KW_PIN_GUARD_SOURCE": str(source)},
        creationflags=subprocess.CREATE_NO_WINDOW,
    ) as guard:
        try:
            if guard.stdout.readline().strip() != b"ready":
                raise OSError("Could not secure the scratch directory: " + guard.stderr.read().decode(errors="replace"))
            yield scratch
            if guard.poll() is not None:
                raise OSError("Scratch directory guard exited unexpectedly")
        finally:
            guard.stdin.close()
            if guard.wait() != 0:
                raise OSError("Could not retire the guarded scratch directory: " + guard.stderr.read().decode(errors="replace"))
