"""Verify the released predecessor and exercise the new platform installer."""

import argparse
from pathlib import Path
import subprocess
import sys
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_gate import ARCHIVES, INSTALLERS, REPOSITORY, load_json, require, verify_archive
from preview_metadata import ROOT, digest, revision, version


TARGET = ROOT / "target"
PREDECESSOR = ROOT / "tools/release-predecessor.json"


def run(*arguments, stdout=None):
    subprocess.run(arguments, cwd=ROOT, timeout=360, check=True, stdout=stdout)


def python(script, *arguments, stdout=None):
    run(sys.executable, "-I", "-B", "-S", "-W", "error", ROOT / "tools" / script,
        *arguments, stdout=stdout)


def unpack(platform, archive, directory):
    require(not directory.exists(), "Use a fresh extraction directory")
    if platform == "windows-x64":
        with zipfile.ZipFile(archive) as package:
            package.extractall(directory)
        return directory / "rustriva.exe"
    run("ditto", "-x", "-k", archive, directory)
    return directory / "Rustriva.app/Contents/MacOS/Rustriva"


def fetch_baseline(platform):
    previous = load_json(PREDECESSOR)
    folder = TARGET / "predecessor"
    folder.mkdir()
    tag = "v" + previous["version"]
    archive = folder / ARCHIVES[platform]
    run("gh", "release", "download", tag, "--repo", REPOSITORY, "--pattern", archive.name, "--dir", folder)
    run("gh", "release", "verify-asset", tag, archive, "--repo", REPOSITORY)
    check_baseline(platform, previous, archive)


def check_baseline(platform, previous, archive):
    entry = previous[platform]
    verify_archive(archive, platform, previous["revision"], previous["version"],
                   entry["archive_sha256"], entry["binary_sha256"])


def qualify(platform):
    previous = load_json(PREDECESSOR)
    older = TARGET / "predecessor" / ARCHIVES[platform]
    check_baseline(platform, previous, older)
    archive = TARGET / ARCHIVES[platform]
    build = load_json(TARGET / f"{platform}-release.json")
    verify_archive(archive, platform, revision(), version(), build["archive_sha256"], build["binary_sha256"])
    installer = TARGET / INSTALLERS[platform]
    receipt = TARGET / "installer.json"
    rollback = TARGET / "rollback.json"
    if platform == "windows-x64":
        python("install-windows-preview.py", archive, "--sha256", build["archive_sha256"],
               "--output-dir", TARGET)
        python("test_windows_installer.py", archive, "--sha256", build["archive_sha256"],
               "--production-setup", installer, "--setup-sha256", digest(installer), "--receipt", receipt,
               "--previous-browser", unpack(platform, older, TARGET / "previous-reopen"),
               "--rollback-report", rollback)
    else:
        with receipt.open("xb") as output:
            python("install-macos-preview.py", "--archive", archive, "--archive-sha256", build["archive_sha256"],
                   "--previous-archive", older, "--previous-archive-sha256", previous[platform]["archive_sha256"],
                   "--output", installer, "--rollback-report", rollback, stdout=output)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("operation", choices=("baseline", "qualify"))
    parser.add_argument("platform", choices=ARCHIVES)
    args = parser.parse_args()
    (fetch_baseline if args.operation == "baseline" else qualify)(args.platform)


if __name__ == "__main__":
    main()
