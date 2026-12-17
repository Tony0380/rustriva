"""Exercise an owned, permissionless MV3 worker in a disposable native host."""

import argparse
import base64
import hashlib
import json
from pathlib import Path
import platform
import runpy
import secrets
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
SOURCES = ROOT / "native/companion"
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
PAGE = """<!doctype html>
<meta charset="utf-8">
<title>waiting</title>
<script src="page.js" defer></script>
"""


def create_fixtures(root):
    companion = json.loads((SOURCES / "manifest.json").read_text(encoding="utf-8"))
    public_key = companion["key"]
    digest = hashlib.sha256(base64.b64decode(public_key, validate=True)).hexdigest()
    identity = digest[:32].translate(str.maketrans("0123456789abcdef", "abcdefghijklmnop"))
    for index, version in enumerate(("1.0.0", "1.0.1")):
        fixture = root / f"fixture-{index}"
        fixture.mkdir()
        manifest = {
            "manifest_version": 3,
            "name": "Rustriva extension host fixture",
            "version": version,
            "key": public_key,
            "background": {"service_worker": "worker.js"},
        }
        (fixture / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        (fixture / "probe.html").write_text(PAGE, encoding="utf-8")
        for script in ("page", "worker"):
            shutil.copyfile(SOURCES / f"extension-host-{script}.js", fixture / f"{script}.js")
    return identity


def build_webview2(root, packages):
    lock = ROOT / "Cargo.lock"
    original = packages(lock)

    def pin(name):
        versions = [version for package, version, source, _ in original if package == name and source]
        if len(versions) != 1:
            raise RuntimeError(f"Expected one locked version for {name}.")
        return f"={versions[0]}"

    manifest = f"""
[package]
name = "rustriva-extension-host-probe"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
serde_json = {json.dumps(pin("serde_json"))}
tao = {{ version = {json.dumps(pin("tao"))}, default-features = false, features = ["rwh_06"] }}
wry = {{ version = {json.dumps(pin("wry"))}, default-features = false }}
windows = {{ version = {json.dumps(pin("windows"))}, features = ["Win32_Foundation"] }}
webview2-com = {json.dumps(pin("webview2-com"))}
rustriva-webview2-filter = {{ path = {json.dumps(str(ROOT / "crates/webview2-filter"), ensure_ascii=False)} }}
"""
    (root / "Cargo.toml").write_text(manifest, encoding="utf-8")
    (root / "src").mkdir()
    shutil.copyfile(SOURCES / "extension-host-webview2.rs", root / "src/main.rs")
    lock_copy = root / "Cargo.lock"
    shutil.copyfile(lock, lock_copy)
    subprocess.run(["cargo", "metadata", "--offline", "--format-version", "1",
                    "--filter-platform", WINDOWS_TARGET], cwd=root, check=True,
                   stdout=subprocess.DEVNULL, timeout=30)
    if any(entry[2] and entry not in original for entry in packages(lock_copy)):
        raise RuntimeError("Probe dependencies diverged from the workspace lockfile.")
    subprocess.run(["cargo", "build", "--offline", "--locked", "--target", WINDOWS_TARGET,
                    "--target-dir", str(root / "target")], cwd=root, check=True, timeout=600)
    return root / "target" / WINDOWS_TARGET / "debug/rustriva-extension-host-probe.exe"


def build_webkit(root):
    os_version = tuple(map(int, platform.mac_ver()[0].split(".")[:2]))
    sdk = subprocess.check_output(["xcrun", "--sdk", "macosx", "--show-sdk-version"],
                                  text=True, timeout=10)
    sdk_version = tuple(map(int, sdk.strip().split(".")[:2]))
    if min(os_version, sdk_version) < (15, 4):
        raise RuntimeError("WKWebExtension requires macOS and Xcode macOS SDK 15.4 or newer.")
    binary = root / "rustriva-extension-host-probe"
    subprocess.run(["xcrun", "--sdk", "macosx", "swiftc", "-parse-as-library",
                    "-target", "arm64-apple-macos15.4", SOURCES / "extension-host-webkit.swift",
                    "-o", binary], cwd=root, check=True, timeout=90)
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trials", type=int, choices=range(1, 4), default=1)
    args = parser.parse_args()
    native = runpy.run_path(str(ROOT / "native/phase7/probe.py"))
    target = native["native_platform"]()
    try:
        with native["temporary_workspace"]() as scratch:
            binary = (build_webview2(scratch, native["packages"])
                      if target == WINDOWS_TARGET else build_webkit(scratch))
            for trial in range(1, args.trials + 1):
                root = scratch / f"trial-{trial}"
                root.mkdir()
                identity = create_fixtures(root)
                print(f"{target} local MV3 trial {trial}", flush=True)
                subprocess.run([binary, root, identity, secrets.token_hex(16), secrets.token_hex(16)],
                               cwd=root, check=True, timeout=90)
    except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
        native["report_scratch_cleanup"](error)
        raise
    print("PASS: disposable fixture and build directories removed")


if __name__ == "__main__":
    try:
        main()
    except subprocess.SubprocessError as error:
        sys.exit(f"Extension host probe subprocess stopped ({type(error).__name__})")
    except (OSError, RuntimeError, ValueError) as error:
        sys.exit(f"Extension host probe stopped ({type(error).__name__}): {error}")
