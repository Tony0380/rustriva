"""Test the isolated Windows installer, or qualify exact setup on a disposable runner."""

import argparse
import asyncio
from contextlib import contextmanager
import ctypes
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from windows_runtime import verify_static_crt


RECOVERY_BENCH = Path(__file__).resolve().parents[1] / "bench" / "restore_workload.py"


@contextmanager
def locked_on_windows(path, sharing):
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateFileW.argtypes = (
        wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
        wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE,
    )
    kernel.CreateFileW.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    handle = kernel.CreateFileW(str(path), 0x80000000, sharing, None, 3, 0x80, None)
    if handle == ctypes.c_void_p(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        kernel.CloseHandle(handle)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def call(setup, environment, arguments="/S", expected=0):
    command = f'"{setup}" {arguments}'
    result = subprocess.run(command, executable=str(setup), cwd=setup.parent, env=environment, timeout=90)
    require(result.returncode == expected,
            f"Expected setup exit {expected}, received {result.returncode}.")


def read_build(archive):
    with zipfile.ZipFile(archive) as source:
        return json.loads(source.read("BUILD.json"))


def registry_values(key_path):
    import winreg

    access = winreg.KEY_READ | winreg.KEY_WOW64_64KEY
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key_path, 0, access) as key:
        names = ("DisplayVersion", "InstallLocation", "DisplayIcon", "QuietUninstallString")
        return {name: winreg.QueryValueEx(key, name)[0] for name in names}


def verify_install(archive, version, root, shortcut, key_path, marker):
    stored = registry_values(key_path)
    installed = root / "versions" / version
    require(stored["DisplayVersion"] == version, "Incorrect installed version in HKCU.")
    require(Path(stored["InstallLocation"]) == root, "Wrong per-user install location.")
    require(Path(stored["DisplayIcon"]) == installed / "rustriva.exe", "Wrong ARP executable.")
    require(stored["QuietUninstallString"] == f'"{root / "Uninstall.exe"}" /S', "Wrong uninstall command.")
    require(shortcut.is_file(), "Missing Start Menu shortcut.")
    system = Path(os.environ["SystemRoot"])
    target = subprocess.check_output(
        [system / "System32/WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-NonInteractive",
         "-Command", "(New-Object -ComObject WScript.Shell).CreateShortcut("
         "$env:RUSTRIVA_TEST_SHORTCUT).TargetPath"],
        env={**os.environ, "RUSTRIVA_TEST_SHORTCUT": str(shortcut)}, text=True, timeout=15,
    ).strip()
    require(Path(target) == installed / "rustriva.exe", "Wrong Start Menu shortcut target.")
    require((installed / ".rustriva-installed").read_bytes() == marker, "Wrong install marker.")
    with zipfile.ZipFile(archive) as source:
        for name in source.namelist():
            with source.open(name) as packaged, (installed / name).open("rb") as actual:
                require(hashlib.file_digest(actual, "sha256").digest() ==
                        hashlib.file_digest(packaged, "sha256").digest(), f"Installed {name} differs.")
    return stored


def wait_for_uninstall(root, shortcut, key_path):
    deadline = time.monotonic() + 30
    while os.path.lexists(root) and time.monotonic() < deadline:
        time.sleep(0.1)
    require(not os.path.lexists(root), "Asynchronous uninstall did not remove the installation.")
    require(not os.path.lexists(shortcut), "Start Menu shortcut survived uninstall.")
    require(not registry_exists(key_path), "Uninstall registry entry survived.")


def registry_exists(path):
    import winreg

    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path, 0,
                            winreg.KEY_READ | winreg.KEY_WOW64_64KEY):
            return True
    except FileNotFoundError:
        return False


def shell_folder(folder_id):
    from ctypes import wintypes

    shell = ctypes.WinDLL("shell32")
    shell.SHGetFolderPathW.argtypes = (
        wintypes.HWND, ctypes.c_int, wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR,
    )
    location = ctypes.create_unicode_buffer(260)
    require(shell.SHGetFolderPathW(None, folder_id, None, 0, location) == 0,
            "Cannot resolve the current user's Windows folders.")
    return Path(location.value)


def qualify(archive, expected_sha, setup, setup_sha, receipt, previous, rollback_report):
    require(all(os.environ.get(name) == value for name, value in {
        "GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted", "RUNNER_OS": "Windows",
    }.items()), "Exact production setup qualification requires a disposable GitHub-hosted Windows runner.")
    tool = runpy.run_path(str(Path(__file__).with_name("install-windows-preview.py")))
    digest, marker = tool["digest"], tool["MARKER"]
    require(setup.name == tool["SETUP"] and digest(setup) == setup_sha, "Incorrect production setup identity.")
    require(digest(archive) == expected_sha, "Incorrect qualified ZIP SHA-256.")
    require(not os.path.lexists(receipt), "The receipt already exists.")

    local = shell_folder(0x1C)  # CSIDL_LOCAL_APPDATA
    root = local / "Programs" / "Rustriva"
    profile = local / "Rustriva"
    shortcut = shell_folder(0x02) / "Rustriva.lnk"  # CSIDL_PROGRAMS
    pending_shortcut = shortcut.with_name("Rustriva Setup (in progress).lnk")
    key_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rustriva"
    require(not any(os.path.lexists(path) for path in (root, profile, shortcut, pending_shortcut))
            and not registry_exists(key_path), "A Rustriva installation, profile or shell entry already exists.")
    uninstaller = root / "Uninstall.exe"
    metadata = read_build(archive)
    version = metadata["version"]
    require(isinstance(version, str) and tool["VERSION"].fullmatch(version), "Invalid preview version.")
    with zipfile.ZipFile(archive) as source:
        require(sorted(source.namelist()) == sorted(tool["FILES"]), "Unexpected portable file inventory.")

    recovery = runpy.run_path(str(Path(__file__).with_name("check-package-launch.py")))
    harness = runpy.run_path(str(RECOVERY_BENCH))
    startup = harness["startup"]
    installed = root / "versions" / version / "rustriva.exe"
    profile.mkdir()
    fixture = profile / "synthetic-uninstall-fixture.txt"
    try:
        fixture.write_bytes(b"synthetic Rustriva uninstall fixture\n")
        with startup.temporary_profile() as runtime, startup.temporary_profile() as directory:
            installer_env = {**os.environ, "TEMP": runtime, "TMP": runtime}
            scratch = Path(directory).resolve(strict=True)
            try:
                call(setup, installer_env)
                verify_install(archive, version, root, shortcut, key_path, marker)
                binary_sha = metadata["binaries"]["rustriva.exe"]
                require(digest(installed) == binary_sha, "Wrong installed browser SHA-256.")
                verify_static_crt(setup, installed, installed.with_name("rustriva-inspect.exe"))
                asyncio.run(recovery["check"](str(installed), scratch, harness))
                require(digest(installed) == binary_sha, "Installed browser changed during recovery.")
                subprocess.run([
                    sys.executable, "-I", "-B", "-S", "-W", "error",
                    str(Path(__file__).with_name("check-release-rollback.py")), str(previous),
                    str(installed), str(rollback_report), "--installed-candidate",
                ], check=True, timeout=220)
                graph = scratch / "home/AppData/Local/Rustriva/Preview-0.2/Desktop-0.4"
                before = recovery["read_graph"](graph)
            finally:
                if uninstaller.is_file():
                    # The exact setup registered this executable after the empty-runner preflight.
                    call(uninstaller, installer_env)
                    wait_for_uninstall(root, shortcut, key_path)
            require(recovery["read_graph"](graph) == before, "Uninstall changed the test browsing profile.")
            require(fixture.read_bytes() == b"synthetic Rustriva uninstall fixture\n",
                    "Uninstall changed the synthetic default-location profile.")
        require(not os.path.lexists(scratch), "The isolated recovery home remained after the check.")
        require(not os.path.lexists(runtime), "The isolated installer temporary directory remained.")
        wait_for_uninstall(root, shortcut, key_path)
        require(not os.path.lexists(pending_shortcut), "The temporary shortcut survived uninstall.")
    finally:
        fixture.unlink(missing_ok=True)
        profile.rmdir()

    require(digest(setup) == setup_sha, "Production setup changed during qualification.")
    result = {
        "format": "rustriva-windows-installer-verification-v1",
        "platform": "windows-x64",
        "version": version,
        "revision": metadata["revision"],
        "archive_sha256": expected_sha,
        "installer_sha256": setup_sha,
        "binary_sha256": binary_sha,
        "native_recovery": True,
        "static_crt": True,
        "clean_uninstall": True,
        "profile_preserved": True,
    }
    with receipt.open("x", encoding="ascii", newline="\n") as stream:
        json.dump(result, stream, sort_keys=True, indent=2)
        stream.write("\n")
    print("PASS exact production setup install, native recovery, profile preservation and uninstall")


def build(archive, sha, output, nsis_zip, test_id):
    cmd = [
        sys.executable, "-I", "-B", "-S", "-W", "error",
        str(Path(__file__).with_name("install-windows-preview.py").resolve()),
        str(archive), "--sha256", sha, "--output-dir", str(output), "--test-id", test_id,
        "--nsis-zip", str(nsis_zip),
    ]
    subprocess.run(cmd, check=True, timeout=180)
    return output / "Rustriva-Windows-x64-TEST-Setup.exe"


def exercise(archive, expected_sha, nsis_zip, upgrade_archive, upgrade_sha, runtime):
    import winreg

    tool = runpy.run_path(str(Path(__file__).with_name("install-windows-preview.py")))
    marker, digest = tool["MARKER"], tool["digest"]
    require(digest(archive) == expected_sha, "Incorrect baseline ZIP SHA-256.")
    base = read_build(archive)["version"]
    test_id = uuid.uuid4().hex
    root = runtime / f"RustrivaInstallerTest-{test_id}"
    key_path = rf"Software\RustrivaInstallerTest-{test_id}"
    require(not root.exists(), "The isolated setup directory already exists.")
    shortcut = root / "Shortcuts" / "Rustriva.lnk"
    def registration():
        return registry_values(key_path)

    def verify(archive, version):
        return verify_install(archive, version, root, shortcut, key_path, marker)

    try:
        with tempfile.TemporaryDirectory(prefix="rustriva-native-installer-") as directory:
            work = Path(directory)
            if nsis_zip is None:
                # The build routine verifies the pinned SHA-256 each time before compilation.
                import urllib.request

                nsis_zip = work / "nsis.zip"
                with urllib.request.urlopen(tool["NSIS_URL"], timeout=30) as source:
                    nsis_zip.write_bytes(source.read(tool["NSIS_MAX_SIZE"] + 1))
            prefix = "Qualified upgrade ZIP"
            if upgrade_archive is None:
                parts = [int(part) for part in base.split(".")]
                parts[2] += 1
                upgrade_archive = work / "synthetic-upgrade.zip"
                with zipfile.ZipFile(archive) as source, zipfile.ZipFile(
                    upgrade_archive, "x", zipfile.ZIP_DEFLATED
                ) as output:
                    metadata = read_build(archive)
                    metadata["version"] = ".".join(map(str, parts))
                    for name in source.namelist():
                        raw = json.dumps(metadata).encode("ascii") if name == "BUILD.json" else source.read(name)
                        output.writestr(name, raw)
                upgrade_sha = digest(upgrade_archive)
                prefix = "Synthetic version increment with unchanged browser binaries"
            require(digest(upgrade_archive) == upgrade_sha, "Incorrect upgrade ZIP SHA-256.")
            version = read_build(upgrade_archive)["version"]
            require(tuple(map(int, version.split("."))) > tuple(map(int, base.split("."))),
                    "The upgrade version must exceed the baseline.")
            print(prefix, flush=True)

            old_setup = build(archive, expected_sha, work / "baseline", nsis_zip, test_id)
            new_setup = build(upgrade_archive, upgrade_sha, work / "upgrade", nsis_zip, test_id)
            with zipfile.ZipFile(archive) as source:
                require(".rustriva-installed" not in source.namelist(), "Portable ZIP contains a marker.")
            profile = work / "Local App Data" / "Rustriva"
            profile.mkdir(parents=True)
            fixture = profile / "synthetic-profile.txt"
            fixture.write_bytes(b"synthetic Rustriva 0.8.0 profile\n")
            roaming = work / "Roaming App Data"
            roaming.mkdir()
            environment = {**os.environ, "LOCALAPPDATA": str(profile.parent), "APPDATA": str(roaming),
                           "TEMP": str(runtime), "TMP": str(runtime)}
            call(old_setup, environment)
            verify(archive, base)
            call(old_setup, environment)
            before = verify(archive, base)
            link_before = shortcut.read_bytes()
            require(not (root / ".test-open-request").exists(), "Silent setup requested browser launch.")
            print("PASS install, byte identity, marker, shortcut, ARP and same-version retry", flush=True)

            # Readers may inspect the existing shortcut, but ReplaceFile cannot commit it.
            with locked_on_windows(shortcut, 3):
                call(new_setup, environment, expected=13)
            require(registration() == before and shortcut.read_bytes() == link_before,
                    "Interrupted activation changed the previous registration or shortcut.")
            require(not (root / "versions" / version).exists(), "Failed activation left a candidate version.")
            verify(archive, base)
            print("PASS activation failure restored prior version and registration", flush=True)

            call(new_setup, environment)
            verify(upgrade_archive, version)
            require(shortcut.read_bytes() != link_before, "Upgrade shortcuts still match the old version.")
            require(digest(root / "versions" / base / "rustriva.exe") ==
                    read_build(archive)["binaries"]["rustriva.exe"], "Upgrade changed the retained binary.")
            call(old_setup, environment, expected=10)
            verify(upgrade_archive, version)
            require(not (root / ".test-open-request").exists(), "An unattended upgrade requested launch.")
            print("PASS side-by-side upgrade, prior binary preservation and downgrade guard", flush=True)

            uninstaller = root / "Uninstall.exe"
            copied = work / "Uninstall.exe"
            shutil.copyfile(uninstaller, copied)
            with locked_on_windows(root / "versions" / version / "rustriva.exe", 1):
                # NSIS normally detaches an uninstall copy. Here its equivalent is already in scratch.
                call(copied, environment, f"/S _?={root}", expected=11)
            verify(upgrade_archive, version)
            call(uninstaller, environment)
            wait_for_uninstall(root, shortcut, key_path)
            require(fixture.read_bytes() == b"synthetic Rustriva 0.8.0 profile\n", "Profile sentinel changed.")
            print("PASS locked-file guard, native uninstaller cleanup and synthetic profile preservation")
    finally:
        # Only this invocation knows the new random test namespace.
        if root.exists():
            require(root.resolve().parent == root.parent.resolve() and not root.is_symlink(),
                    "The disposable install root moved outside the test namespace.")
            shutil.rmtree(root)
        try:
            winreg.DeleteKeyEx(winreg.HKEY_CURRENT_USER, key_path, winreg.KEY_WOW64_64KEY)
        except FileNotFoundError:
            pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--nsis-zip", type=Path)
    parser.add_argument("--upgrade-archive", type=Path)
    parser.add_argument("--upgrade-sha256")
    parser.add_argument("--production-setup", type=Path)
    parser.add_argument("--setup-sha256")
    parser.add_argument("--receipt", type=Path)
    parser.add_argument("--previous-browser", type=Path)
    parser.add_argument("--rollback-report", type=Path)
    args = parser.parse_args()
    if sys.platform != "win32" or not os.environ.get("LOCALAPPDATA"):
        parser.exit(1, "The native rehearsal requires Windows.\n")
    if bool(args.upgrade_archive) != bool(args.upgrade_sha256):
        parser.error("--upgrade-archive and --upgrade-sha256 must be provided together")
    production = (args.production_setup, args.setup_sha256, args.receipt, args.previous_browser, args.rollback_report)
    if any(production):
        if not all(production):
            parser.error("Production verification requires setup, digest, predecessor, and both reports")
        qualify(args.archive, args.sha256, args.production_setup.resolve(), args.setup_sha256,
                args.receipt, args.previous_browser.resolve(strict=True), args.rollback_report)
    else:
        startup = runpy.run_path(str(RECOVERY_BENCH))["startup"]
        with startup.temporary_profile() as directory:
            exercise(args.archive, args.sha256, args.nsis_zip, args.upgrade_archive, args.upgrade_sha256,
                     Path(directory))
        require(not os.path.lexists(directory), "The isolated installer temporary directory remained.")


if __name__ == "__main__":
    main()
