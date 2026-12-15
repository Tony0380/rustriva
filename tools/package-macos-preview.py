"""Build an Apple silicon Developer Preview and test the exact archive contents."""

import hashlib
import json
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_metadata import build_metadata, digest, json_bytes, notices


ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "target/Rustriva-macOS-arm64.zip"


def run(*args, capture=False, timeout=120):
    result = subprocess.run(args, cwd=ROOT, check=True, timeout=timeout,
                            stdout=subprocess.PIPE if capture else None)
    if capture:
        return result.stdout.decode("utf-8").strip()


def make_icon(work, resources):
    icons = work / "Rustriva.iconset"
    icons.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            dimensions = str(size * scale)
            path = icons / f"icon_{size}x{size}{suffix}.png"
            run("sips", "-z", dimensions, dimensions, "assets/rustriva.png",
                "--out", path, capture=True)
    run("iconutil", "-c", "icns", icons, "-o", resources / "Rustriva.icns")


def bundle(work):
    metadata = json.loads(run("cargo", "metadata", "--locked", "--no-deps",
                              "--format-version", "1", capture=True))
    version, = (p["version"] for p in metadata["packages"] if p["name"] == "rustriva")
    app = work / "Rustriva.app"
    contents = app / "Contents"
    binaries = contents / "MacOS"
    resources = contents / "Resources"
    binaries.mkdir(parents=True)
    resources.mkdir()
    shutil.copy2(Path(metadata["target_directory"]) / "release/rustriva", binaries / "Rustriva")
    shutil.copyfile(ROOT / "LICENSE", resources / "LICENSE")
    shutil.copyfile(ROOT / "docs" / "preview.md", resources / "GETTING-STARTED.md")
    (resources / "THIRD-PARTY-NOTICES.txt").write_bytes(notices("macos-arm64"))
    make_icon(work, resources)
    info = {
        "CFBundleName": "Rustriva",
        "CFBundleDisplayName": "Rustriva",
        "CFBundleExecutable": "Rustriva",
        "CFBundleIdentifier": "io.github.tony0380.rustriva.preview02",
        "LSMinimumSystemVersion": "14.0",
        "CFBundlePackageType": "APPL",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleIconFile": "Rustriva.icns",
        "CFBundleDevelopmentRegion": "en",
        "CFBundleLocalizations": ["en", "it"],
        "NSHighResolutionCapable": True,
        "RustrivaRevision": run("git", "rev-parse", "HEAD", capture=True),
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    run("plutil", "-lint", contents / "Info.plist")
    # Local ad hoc seal only. No signing identity, keychain or notarization.
    run("codesign", "--force", "--sign", "-", "--timestamp=none", app)
    return app


def main():
    if sys.platform != "darwin" or platform.machine() != "arm64":
        sys.exit("Run this preview build on Apple silicon.")
    if PACKAGE.exists() or any((PACKAGE.parent / f"macos-arm64{suffix}.json").exists()
                               for suffix in ("", "-imports", "-restore", "-release")):
        sys.exit("A preview or measurement file already exists.")
    run("cargo", "build", "--release", "--locked", "-p", "rustriva", timeout=900)
    PACKAGE.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=PACKAGE.parent) as temp:
        work = Path(temp)
        archive = work / PACKAGE.name
        signed = bundle(work)
        metadata = build_metadata("macos-arm64", {"Rustriva": signed / "Contents" / "MacOS" / "Rustriva"})
        run("ditto", "-c", "-k", "--norsrc", "--keepParent", signed, archive)
        with zipfile.ZipFile(archive, "a") as package:
            package.writestr("BUILD.json", json_bytes(metadata))
        run("ditto", "-x", "-k", archive, work / "unpacked")
        app = work / "unpacked/Rustriva.app"
        binary = app / "Contents/MacOS/Rustriva"
        if run("lipo", "-archs", binary, capture=True) != "arm64":
            sys.exit("Unexpected executable architecture.")
        run("codesign", "--verify", "--strict", "--deep", "--arch", "arm64", app)
        # Preserve the identity of this candidate before any launch. A failed
        # smoke test must remain distinguishable from a failed baseline.
        with (PACKAGE.parent / "macos-arm64-release.json").open("x", encoding="ascii") as stream:
            json.dump({**metadata, "role": "release", "binary_sha256": digest(binary),
                       "archive_sha256": digest(archive)}, stream)
        run(binary, "--check-shell", timeout=65)
        run(sys.executable, "-I", "-B", "-S", "tools/smoke-browser.py", binary, timeout=320)
        for script in ("tools/check-isolation.py", "tools/check-profiles.py", "tools/check-open.py",
                       "tools/check-desktop.py", "tools/check-desktop-surfaces.py",
                       "tools/check-phase7-trust.py"):
            run(sys.executable, "-I", "-B", "-S", script, binary, timeout=320)
        run(sys.executable, "-I", "-B", "-S", "-W", "error", "bench/import_workload.py",
            binary, "--runs", "3", "--output", PACKAGE.parent / "macos-arm64-imports.json", timeout=190)
        run(sys.executable, "-I", "-B", "-S", "-W", "error", "bench/restore_workload.py",
            binary, "--runs", "3", "--output", PACKAGE.parent / "macos-arm64-restore.json", timeout=330)
        run(sys.executable, "-I", "-B", "-S", "-W", "error", "bench/workloads.py",
            binary, "--role", "release", "--runs", "3", "--output", PACKAGE.parent / "macos-arm64.json", timeout=360)
        print(f"SHA256 {hashlib.sha256(archive.read_bytes()).hexdigest()} {archive.name}")
        archive.rename(PACKAGE)


if __name__ == "__main__":
    main()
