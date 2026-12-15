"""Package and exercise the exact Windows x64 binaries for a Developer Preview."""

import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_metadata import build_metadata, digest, json_bytes, notices
from windows_runtime import verify_static_crt


ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target"
PACKAGE = OUT / "Rustriva-Windows-x64.zip"
TARGET = "x86_64-pc-windows-msvc"


def check(*args, timeout=120, env=None):
    return subprocess.run(args, cwd=ROOT, timeout=timeout, check=True, env=env, stdout=subprocess.PIPE).stdout


def main():
    if sys.platform != "win32" or platform.machine().lower() not in ("amd64", "x86_64"):
        sys.exit("Run this preview build on Windows x64.")
    if PACKAGE.exists() or any((OUT / f"windows-x64{suffix}.json").exists()
                               for suffix in ("", "-imports", "-restore", "-release")):
        sys.exit("A preview or measurement file already exists.")
    # Keep compiler plugins on the host settings and link the two shipped
    # target programs against the static MSVC runtime.
    env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "-C\x1ftarget-feature=+crt-static"}
    check("cargo", "build", "--target", TARGET, "--release", "--locked",
          "-p", "rustriva", "-p", "rustriva-inspect", timeout=900, env=env)
    files = {name: OUT / TARGET / "release" / name for name in ("rustriva.exe", "rustriva-inspect.exe")}
    metadata = build_metadata("windows-x64", files)
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        work = Path(directory)
        archive = work / PACKAGE.name
        with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as package:
            for name, binary in files.items():
                with binary.open("rb") as stream:
                    stream.seek(60)
                    stream.seek(int.from_bytes(stream.read(4), "little"))
                    if stream.read(6) != b"PE\0\0\x64\x86":
                        sys.exit("Expected Windows x64 executable.")
                package.write(binary, name)
            package.write(ROOT / "LICENSE", "LICENSE")
            package.write(ROOT / "docs" / "preview.md", "GETTING-STARTED.md")
            package.writestr("REVISION", metadata["revision"] + "\n")
            package.writestr("BUILD.json", json_bytes(metadata))
            package.writestr("THIRD-PARTY-NOTICES.txt", notices("windows-x64"))
        with zipfile.ZipFile(archive) as package:
            package.extractall(work)
        verify_static_crt(*(work / name for name in files))
        browser = work / "rustriva.exe"
        # Preserve the identity of this candidate before any launch. A failed
        # smoke test must remain distinguishable from a failed baseline.
        with (PACKAGE.parent / "windows-x64-release.json").open("x", encoding="ascii") as stream:
            json.dump({**metadata, "role": "release", "binary_sha256": digest(browser),
                       "archive_sha256": digest(archive)}, stream)
        if b"PASS:" not in check(browser, "--check-shell", timeout=65):
            sys.exit("Missing toolbar evidence.")
        if check(work / "rustriva-inspect.exe", "favorites", "fixtures/favorites.html").strip() != (
                b"folders=3 favorites=4 skipped_links=1"):
            sys.exit("Inspector failed to read the synthetic export.")
        for script in ("tools/smoke-browser.py", "tools/check-isolation.py",
                       "tools/check-profiles.py", "tools/check-open.py", "tools/check-desktop.py",
                       "tools/check-desktop-surfaces.py", "tools/check-package-launch.py",
                       "tools/check-phase7-trust.py"):
            print(check(sys.executable, "-I", "-B", "-S", script, browser,
                        timeout=320).decode("utf-8").strip())
        check(sys.executable, "-I", "-B", "-S", "-W", "error", "bench/import_workload.py",
              browser, "--runs", "3", "--output", OUT / "windows-x64-imports.json", timeout=190)
        check(sys.executable, "-I", "-B", "-S", "-W", "error", "bench/restore_workload.py",
              browser, "--runs", "3", "--output", OUT / "windows-x64-restore.json", timeout=330)
        check(sys.executable, "-I", "-B", "-S", "-W", "error", "bench/workloads.py",
              browser, "--role", "release", "--runs", "3", "--output", OUT / "windows-x64.json", timeout=360)
        print(f"SHA256 {hashlib.sha256(archive.read_bytes()).hexdigest()} {archive.name}")
        archive.rename(PACKAGE)


if __name__ == "__main__":
    main()
