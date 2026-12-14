"""Verify the development browser and run the release inspector outside the checkout."""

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
    return {"head": revision, "rustc": version[1], "target": host,
            "lock_sha256": digest(ROOT / "Cargo.lock")}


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
    with tempfile.TemporaryDirectory(prefix="rustriva-inspect-") as directory:
        work = Path(directory).resolve()
        require(not work.is_relative_to(ROOT), "Expected an external temporary directory")
        exe = work / source.name
        shutil.copy(source, exe)
        require(digest(exe) == checksum, "Inspector copy mismatch")
        for filename in ("favorites.html", "session-v1.json"):
            shutil.copyfile(ROOT / "fixtures" / filename, work / filename)
        (work / "canary-name.json").write_bytes(b'{"version":1,"windows":"canary-value"}')
        cases = {
            "favorites": check_case(exe, "favorites", "favorites.html",
                                    "folders=3 favorites=4 skipped_links=1"),
            "session": check_case(exe, "session", "session-v1.json",
                                  "windows=2 labeled_windows=1 groups=1 tabs=4 pinned=1"),
            "malformed": check_case(exe, "session", "canary-name.json",
                                    "Expected a valid Rustriva session file.", failure=True),
            "missing": check_case(exe, "favorites", "canary-missing.html",
                                  "Could not open the input file.", failure=True),
        }
        require(digest(exe) == checksum, "Inspector changed during execution")
        return cases


def main(args):
    require(len(args) == 2 and args[0] in HOSTS, "Expected native Rust target and browser path")
    host, browser = args
    report = identity(host)
    suffix = ".exe" if host == WINDOWS else ""
    binary = ROOT / "target" / "debug" / ("rustriva" + suffix)
    inspector = ROOT / "target" / "release" / ("rustriva-inspect" + suffix)
    require(Path(browser).resolve() == binary and inspector.resolve() == inspector,
            "Expected standard local build outputs")
    report["browser_debug_sha256"] = digest(binary, host)
    report["inspector_release_sha256"] = digest(inspector, host)
    report["inspector"] = check_inspector(inspector, report["inspector_release_sha256"])
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except CheckFailed as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, ValueError, subprocess.SubprocessError, shutil.Error):
        sys.exit("FAIL: native artifact check could not run")
