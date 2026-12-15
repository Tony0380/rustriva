"""Verify the development browser and run the release inspector outside the checkout."""

from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import struct
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
WINDOWS = "x86_64-pc-windows-msvc"
MAC = "aarch64-apple-darwin"
HOSTS = {
    WINDOWS: ("win32", "amd64", "X64"),
    MAC: ("darwin", "arm64", "ARM64"),
}


class CheckFailed(Exception):
    """Only fixed diagnostic strings may reach the job log."""


def require(condition, message):
    if not condition:
        raise CheckFailed(message)


@contextmanager
def stage(name):
    """Report only fixed stages, categories and validation messages."""
    try:
        if os.getenv("GITHUB_ACTIONS") == "true":
            print(f"Native artifact check stage={name}", file=sys.stderr, flush=True)
        yield
    except CheckFailed as error:
        raise CheckFailed(f"stage={name} category=validation: {error}") from None
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        categories = (
            ((TimeoutError, subprocess.TimeoutExpired), "timeout"),
            (FileNotFoundError, "not-found"),
            (PermissionError, "permission"),
            (subprocess.SubprocessError, "process"),
            (ValueError, "format"),
            (OSError, "io"),
        )
        category = next(label for kind, label in categories if isinstance(error, kind))
        raise CheckFailed(f"stage={name} category={category}") from None


def executable_header(header, host):
    """Recognize the expected native executable type. The OS loader checks the body."""
    if host == WINDOWS and len(header) >= 64 and header[:2] == b"MZ":
        offset, = struct.unpack_from("<I", header, 60)
        if 64 <= offset <= len(header) - 26:
            signature, machine, sections, size, flags, magic = struct.unpack_from(
                "<4sHH12xHHH", header, offset
            )
            return (signature == b"PE\0\0" and machine == 0x8664 and sections > 0
                    and 2 <= size <= len(header) - offset - 24
                    and flags & 0x2002 == 0x0002 and magic == 0x20B)
    if host == MAC and len(header) >= 32:
        # The current matrix builds a thin arm64 executable, not a universal bundle.
        return struct.unpack_from("<II4xI", header) == (0xFEEDFACF, 0x0100000C, 2)
    return False


def digest(path, host=None):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        if host is not None:
            require(executable_header(stream.read(4096), host), "Unexpected executable header")
            stream.seek(0)
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(block)
    return checksum.hexdigest()


def check_windows_icon(path):
    """Require the executable's own large and small icons without launching it."""
    import ctypes
    from ctypes import wintypes

    extract = ctypes.WinDLL("shell32").ExtractIconExW
    icon_pointer = ctypes.POINTER(wintypes.HICON)
    extract.argtypes = [wintypes.LPCWSTR, ctypes.c_int, icon_pointer, icon_pointer, wintypes.UINT]
    extract.restype = wintypes.UINT
    destroy = ctypes.WinDLL("user32").DestroyIcon
    destroy.argtypes = [wintypes.HICON]
    destroy.restype = wintypes.BOOL
    filename = str(path)
    require(extract(filename, -1, None, None, 0) == 1, "Expected embedded application icon")
    large, small = wintypes.HICON(), wintypes.HICON()
    try:
        extracted = extract(filename, 0, ctypes.byref(large), ctypes.byref(small), 1)
        require(extracted in (1, 2) and large and small, "Could not load both application icon sizes")
    finally:
        for icon in (large, small):
            if icon:
                destroy(icon)


def run(args, cwd):
    return subprocess.run(args, cwd=cwd, stdin=subprocess.DEVNULL,
                          capture_output=True, timeout=15, check=False)


def metadata(*args):
    result = run(args, ROOT)
    require(result.returncode == 0, "Build metadata unavailable")
    return result.stdout.decode("ascii").strip()


def identity(host):
    system, cpu, runner_arch = HOSTS[host]
    require(sys.platform == system and platform.machine().lower() == cpu, "Wrong native host")
    compiler = metadata("rustc", "-vV")
    require(f"host: {host}" in compiler.splitlines(), "Rust host mismatch")
    version = re.search(r"^release: (\d+\.\d+\.\d+)$", compiler, re.MULTILINE)
    require(version, "Expected stable Rust")
    revision = metadata("git", "rev-parse", "--verify", "HEAD")
    require(re.fullmatch(r"[a-f0-9]{40}", revision), "Invalid revision")
    if os.getenv("GITHUB_ACTIONS") == "true":
        require(os.getenv("GITHUB_SHA") == revision, "CI revision mismatch")
        require(os.getenv("RUNNER_ARCH") == runner_arch, "Runner architecture mismatch")
        require(os.getenv("RUSTUP_TOOLCHAIN") == version[1], "CI toolchain mismatch")
    return {"head": revision, "rustc": version[1], "target": host}


def check_case(exe, mode, filename, expected, *, failure=False):
    result = run([exe, mode, filename], exe.parent)
    line = expected.encode("ascii") + b"\n"
    actual = (result.returncode, result.stdout, result.stderr)
    wanted = (1, b"", line) if failure else (0, line, b"")
    require(actual == wanted, "Unexpected inspector exit or output")
    # Only the exact, known synthetic output can enter a report.
    return {"exit": result.returncode, "stdout": result.stdout.decode("ascii"),
            "stderr": result.stderr.decode("ascii")}


def check_inspector(source, checksum):
    with stage("scratch-create"):
        scratch = tempfile.TemporaryDirectory(prefix="rustriva-inspect-")
    try:
        with stage("inspector-copy"):
            work = Path(scratch.name).resolve()
            require(not work.is_relative_to(ROOT), "Expected an external temporary directory")
            exe = work / source.name
            shutil.copy(source, exe)
            require(digest(exe) == checksum, "Inspector copy mismatch")
        with stage("fixtures"):
            for filename in ("favorites.html", "session-v1.json"):
                shutil.copyfile(ROOT / "fixtures" / filename, work / filename)
            (work / "canary-name.json").write_bytes(b'{"version":1,"windows":"canary-value"}')

        checks = (
            ("favorites", "favorites", "favorites.html",
             "folders=3 favorites=4 skipped_links=1", False),
            ("session", "session", "session-v1.json",
             "windows=2 labeled_windows=1 groups=1 tabs=4 pinned=1", False),
            ("malformed", "session", "canary-name.json",
             "Expected a valid Rustriva session file.", True),
            ("missing", "favorites", "canary-missing.html",
             "Could not open the input file.", True),
        )
        cases = {}
        for name, mode, filename, expected, failure in checks:
            with stage(f"inspector-{name}"):
                cases[name] = check_case(exe, mode, filename, expected, failure=failure)
        with stage("inspector-recheck"):
            require(digest(exe) == checksum, "Inspector changed during execution")
    finally:
        with stage("scratch-cleanup"):
            scratch.cleanup()
    return cases


def main(args):
    with stage("arguments"):
        require(len(args) == 2 and args[0] in HOSTS, "Expected native Rust target and browser path")
        host, browser = args
    with stage("metadata"):
        report = identity(host)
    with stage("lock-digest"):
        report["lock_sha256"] = digest(ROOT / "Cargo.lock")
    with stage("build-paths"):
        suffix = ".exe" if host == WINDOWS else ""
        binary = ROOT / "target" / "debug" / ("rustriva" + suffix)
        inspector = ROOT / "target" / "release" / ("rustriva-inspect" + suffix)
        require(Path(browser).resolve() == binary and inspector.resolve() == inspector,
                "Expected standard local build outputs")
    with stage("browser-digest"):
        report["browser_debug_sha256"] = digest(binary, host)
    if host == WINDOWS:
        with stage("browser-icon"):
            check_windows_icon(binary)
            report["browser_embedded_icon"] = True
    with stage("inspector-digest"):
        report["inspector_release_sha256"] = digest(inspector, host)
    report["inspector"] = check_inspector(inspector, report["inspector_release_sha256"])
    with stage("report"):
        print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except CheckFailed as error:
        sys.exit(f"FAIL: {error}")
