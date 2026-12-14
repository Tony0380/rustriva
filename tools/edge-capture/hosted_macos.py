"""Verify the matching Microsoft package without installing it on the runner."""

import hashlib
import os
from pathlib import Path
import platform
import plistlib
import runpy
import subprocess
import sys
import tempfile
from urllib.request import urlopen

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "edge-roundtrip")]
import capture
import probe as roundtrip

# Microsoft Edge for Business Stable macOS universal package, 2026-12-14.
VERSION = "159.0.4402.55"
URL = ("https://msedge.sf.dl.delivery.mp.microsoft.com/filestreamingservice/files/"
       f"511a859a-8e58-4a29-a57e-a2a80dc94ae1/MicrosoftEdge-{VERSION}.pkg")
SIZE = 449964105
SHA256 = "69eacea288d49d56826a486b33dfeaed2619f194481440e1b44f4e2de59ac667"


def extract(root):
    package = root / "stable.pkg"
    digest = hashlib.sha256()
    with urlopen(URL, timeout=90) as source, package.open("xb") as output:
        while chunk := source.read(1024 * 1024):
            capture.require(output.tell() + len(chunk) <= SIZE, "Oversized package")
            output.write(chunk)
            digest.update(chunk)
    capture.require(package.stat().st_size == SIZE and digest.hexdigest() == SHA256,
                    "Edge package mismatch")
    result = subprocess.run(["/usr/sbin/pkgutil", "--check-signature", package],
                            capture_output=True, timeout=90)
    capture.require(result.returncode == 0 and
                    b"Developer ID Installer: Microsoft Corporation (UBF8T346G9)" in result.stdout,
                    "Installer identity mismatch")
    print(f"Verified installer and SHA-256 for Edge {VERSION}", flush=True)
    expanded = root / "expanded"
    # Expand only. Do not execute package scripts, invoke installer or edit the bundle.
    subprocess.run(["/usr/sbin/pkgutil", "--expand-full", package, expanded],
                   capture_output=True, timeout=240, check=True)
    candidates = list(expanded.rglob("Microsoft Edge.app"))
    capture.require(len(candidates) == 1, "Unexpected package layout")
    app = candidates[0]
    executable = app / "Contents/MacOS/Microsoft Edge"
    capture.require(executable.is_file() and executable.resolve() == executable,
                    "Unexpected executable")
    with (app / "Contents/Info.plist").open("rb") as stream:
        info = plistlib.load(stream)
    capture.require(info["CFBundleShortVersionString"] == VERSION and
                    info["CFBundleIdentifier"] == "com.microsoft.edgemac",
                    "Unexpected Edge product or version")
    return app, executable


def verify_vendor(app, executable):
    # Check basic OS acceptance independently from the team requirement.
    # An external signature hold is distinct from a broken harness.
    for kind, path in (("bundle", app), ("executable", executable)):
        result = subprocess.run(["/usr/bin/codesign", "--verify", "--strict", "--arch",
                                 "arm64", path], capture_output=True, timeout=90)
        if result.returncode:
            if not any(reason in result.stderr.lower() for reason in (
                b"code or signature have been modified", b"invalid signature",
                b"sealed resource", b"code object is not signed",
            )):
                raise capture.Failure(f"Unexpected codesign error on {kind}")
            raise capture.SignatureFailure(f"Strict OS signature check failed on {kind}")
    print("Both strict arm64 signature checks passed", flush=True)


def main():
    capture.require(sys.platform == "darwin" and platform.machine() == "arm64" and
                    os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and
                    os.environ.get("GITHUB_ACTIONS") == "true", "Hosted Apple silicon required")
    with tempfile.TemporaryDirectory(prefix="rustriva-edge-package-") as directory:
        app, executable = extract(Path(directory).resolve())
        try:
            verify_vendor(app, executable)
        except capture.SignatureFailure as error:
            message = f"BLOCKED Edge {VERSION}: {error}. Zero trials. No launch."
            print("::warning::" + message)
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
                summary.write(f"**{message}**\n")
            return
        # A failed identity requirement or policy check fails the job.
        capture.mac_preflight(app, executable)
        for _ in range(3):
            capture.trial(executable, VERSION)
            roundtrip.trial(executable, VERSION)
        compare = runpy.run_path(str(HERE.parent / "compare-local-pages.py"))["compare_hosted"]
        compare(Path("target/release/rustriva").resolve(), app, executable)
    print("PASS three captures, three local round trips and package cleanup")


if __name__ == "__main__":
    try:
        main()
    except capture.Failure as error:
        sys.exit(f"FAIL {error}")
    except (OSError, ValueError, subprocess.SubprocessError, KeyError, TypeError, IndexError) as error:
        sys.exit(f"FAIL hosted Edge check ({type(error).__name__})")
