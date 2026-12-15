"""Build and qualify a drag-to-Applications DMG from an exact preview ZIP."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_gate import COMMIT, SHA, VERSION, require, verify_archive
from preview_metadata import BUILD_FORMAT, digest


PLATFORM = "macos-arm64"
APP = "Rustriva.app"
DMG = "Rustriva-macOS-arm64.dmg"
BINARY = "Contents/MacOS/Rustriva"
BUNDLE_ID = "io.github.tony0380.rustriva.preview02"
MOUNT_METADATA = {".fseventsd", ".Spotlight-V100", ".Trashes"}


def run(tool, *args):
    result = subprocess.run((f"/usr/bin/{tool}", *args), check=True, timeout=120,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    return result.stdout


def archive_identity(archive, expected_sha):
    require(SHA.fullmatch(expected_sha), "Expected a lowercase SHA-256 for the preview ZIP")
    require(archive.is_file() and 0 < archive.stat().st_size <= 128 * 1024 * 1024,
            "Missing or oversized preview ZIP")
    require(digest(archive) == expected_sha, "Preview ZIP SHA-256 mismatch")
    with zipfile.ZipFile(archive) as source:
        require(source.getinfo("BUILD.json").file_size <= 32 * 1024,
                "Oversized BUILD.json in preview ZIP")
        build = json.loads(source.read("BUILD.json"))
    require(isinstance(build, dict) and build.get("format") == BUILD_FORMAT
            and build.get("platform") == PLATFORM, "Unexpected preview ZIP platform or format")
    revision, version = build.get("revision"), build.get("version")
    binaries = build.get("binaries")
    require(isinstance(revision, str) and COMMIT.fullmatch(revision)
            and isinstance(version, str) and VERSION.fullmatch(version)
            and isinstance(binaries, dict) and isinstance(binaries.get("Rustriva"), str)
            and SHA.fullmatch(binaries["Rustriva"]), "Invalid preview ZIP build identity")
    verify_archive(archive, PLATFORM, revision, version, expected_sha, binaries["Rustriva"])
    return build


def inventory(root):
    require(root.is_dir() and not root.is_symlink(), "Expected a regular directory")
    result = {}
    pending = [root]
    while pending:
        for path in pending.pop().iterdir():
            name, mode = path.relative_to(root).as_posix(), path.lstat().st_mode
            if stat.S_ISDIR(mode):
                result[name] = None
                pending.append(path)
            else:
                require(stat.S_ISREG(mode), "Unexpected symlink or special file in a bundle or fixture")
                result[name] = (digest(path), bool(mode & 0o111))
    return result


def verify_bundle(app, build):
    contents = inventory(app)
    require(contents.get(BINARY) == (build["binaries"]["Rustriva"], True),
            "Bundle executable digest or executable permission mismatch")
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(all(info.get(key) == value for key, value in {
        "CFBundleIdentifier": BUNDLE_ID, "CFBundleExecutable": "Rustriva",
        "CFBundlePackageType": "APPL", "RustrivaRevision": build["revision"],
        "CFBundleVersion": build["version"], "CFBundleShortVersionString": build["version"],
    }.items()), "Bundle identity does not match the preview ZIP")
    require(run("lipo", "-archs", app / BINARY).strip() == b"arm64", "Expected a single arm64 slice")
    run("codesign", "--verify", "--strict", "--deep", "--arch", "arm64", app)
    return contents


def extract(archive, expected_sha, work):
    require(archive.is_file() and 0 < archive.stat().st_size <= 128 * 1024 * 1024,
            "Missing or oversized preview ZIP")
    work.mkdir()
    snapshot = work / "exact.zip"
    run("ditto", "--qtn", archive, snapshot)
    build = archive_identity(snapshot, expected_sha)
    unpacked = work / "unpacked"
    run("ditto", "-x", "-k", "--qtn", snapshot, unpacked)
    app = unpacked / APP
    contents = verify_bundle(app, build)
    with zipfile.ZipFile(snapshot) as source:
        zip_files = {member.filename.removeprefix(APP + "/") for member in source.infolist()
                     if not member.is_dir() and member.filename.startswith(APP + "/")}
        require(zip_files == {name for name, file in contents.items() if file is not None},
                "Extracted bundle has unexpected files")
        for name in zip_files:
            with source.open(f"{APP}/{name}") as stream:
                require(hashlib.file_digest(stream, "sha256").hexdigest() == contents[name][0],
                        "Extracted bundle file differs from its ZIP member")
    return app, build, contents


def attached_device(image):
    listing = plistlib.loads(run("hdiutil", "info", "-plist"))
    for current in listing["images"]:
        if current.get("image-path") == str(image):
            devices = [entry["dev-entry"] for entry in current["system-entities"]
                       if re.fullmatch(r"/dev/disk\d+", entry.get("dev-entry", ""))]
            require(len(devices) == 1, "Cannot identify the owned disk image device")
            return devices[0]
    return None


@contextmanager
def mounted(image, mountpoint):
    mountpoint.mkdir()
    try:
        attachment = plistlib.loads(run(
            "hdiutil", "attach", "-readonly", "-verify", "-noignorebadchecksums",
            "-nobrowse", "-noautoopen", "-plist", "-mountpoint", mountpoint, image,
        ))
        points = [entry["mount-point"] for entry in attachment["system-entities"]
                  if "mount-point" in entry]
        require(points == [str(mountpoint)] and mountpoint.is_mount(),
                "Disk image did not mount at the owned mount point")
        require(os.statvfs(mountpoint).f_flag & os.ST_RDONLY, "Disk image did not mount read-only")
        yield mountpoint
    finally:
        # Check even after a partial attach. Only this uniquely named image or
        # its owned mount point can be detached.
        device = None
        try:
            device = attached_device(image)
        finally:
            if device or mountpoint.is_mount():
                detach(device or mountpoint)
        require(not mountpoint.is_mount() and attached_device(image) is None,
                "Test disk image was not detached")


def detach(device):
    try:
        run("hdiutil", "detach", device)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
        run("hdiutil", "detach", "-force", device)


def copy_bundle(source, destination, build, contents):
    require(not destination.exists() and not destination.is_symlink(), "Test copy destination exists")
    run("ditto", "--qtn", source, destination)
    require(verify_bundle(destination, build) == contents, "Copied bundle differs from its source")
    quarantine = b"com.apple.quarantine"
    if quarantine in run("xattr", source).splitlines():
        require(quarantine in run("xattr", destination).splitlines(), "Bundle copy lost quarantine metadata")


def verify_rollback_receipt(previous, installed, report):
    command = [
        sys.executable, "-I", "-B", "-S", "-W", "error",
        str(Path(__file__).with_name("check-release-rollback.py")),
        str(previous / "Contents/MacOS/Rustriva"), str(installed / "Contents/MacOS/Rustriva"),
        str(report), "--installed-candidate",
    ]
    try:
        result = subprocess.run(command, capture_output=True, check=True, timeout=220)
    except subprocess.CalledProcessError as error:
        raise ValueError(f"Native rollback verifier exited {error.returncode}.") from None
    expected = b"PASS: candidate, previous and candidate reopened the same profile with zero fixture requests\n"
    require(result.stdout == expected and not result.stderr, "Unexpected output from the native rollback verifier")
    sys.stderr.write(expected.decode("ascii"))


def exercise(source, build, contents, previous, work, rollback_report):
    home = work / "synthetic-home"
    applications = home / "Applications"
    profile = home / "Library/Application Support/Rustriva"
    applications.mkdir(parents=True)
    profile.mkdir(parents=True)
    for name in ("workspace", "favorites", "history"):
        (profile / name).write_bytes(f"Synthetic {name} fixture\n".encode("ascii"))
    before = inventory(profile)
    installed = applications / APP
    copy_bundle(source, installed, build, contents)
    require(inventory(profile) == before, "Clean bundle copy changed synthetic profile data")
    shutil.rmtree(installed)
    require(inventory(profile) == before, "Bundle removal changed synthetic profile data")
    if previous is not None:
        old_app, old_build, old_contents = previous
        copy_bundle(old_app, installed, old_build, old_contents)
        staged = work / "candidate.app"
        copy_bundle(source, staged, build, contents)
        backup = work / "previous.app"
        installed.rename(backup)
        staged.rename(installed)
        require(verify_bundle(installed, build) == contents and inventory(profile) == before,
                "Replacement changed candidate files or synthetic profile data")
        if rollback_report is not None:
            verify_rollback_receipt(old_app, installed, rollback_report)
        installed.rename(staged)
        backup.rename(installed)
        require(verify_bundle(installed, old_build) == old_contents and inventory(profile) == before,
                "Rollback changed previous bundle files or synthetic profile data")
        shutil.rmtree(installed)
        require(inventory(profile) == before, "Bundle removal after rollback changed synthetic profile data")


def build_installer(args):
    output = args.output.absolute()
    require(output.name == DMG and not output.exists() and not output.is_symlink(),
            f"Output must be a new {DMG}")
    require(output.parent.is_dir(), "Create the output directory first")
    published = False
    try:
        with tempfile.TemporaryDirectory(prefix="rustriva-dmg-", dir=output.parent) as temp:
            work = Path(temp).resolve()
            app, build, contents = extract(args.archive.absolute(), args.archive_sha256, work / "candidate")
            previous = None
            if args.previous_archive is not None:
                previous = extract(args.previous_archive.absolute(), args.previous_archive_sha256,
                                   work / "baseline")
                old_build = previous[1]
                require(tuple(map(int, build["version"].split(".")))
                        > tuple(map(int, old_build["version"].split(".")))
                        and old_build["revision"] != build["revision"]
                        and old_build["binaries"] != build["binaries"],
                        "Replacement needs a distinct earlier preview")
            layout = app.parent
            (layout / "BUILD.json").unlink()
            (layout / "Applications").symlink_to("/Applications", target_is_directory=True)
            image = work / DMG
            run("hdiutil", "create", "-srcfolder", layout, "-volname", "Rustriva",
                "-fs", "HFS+", "-format", "UDZO", image)
            run("hdiutil", "verify", image)
            image_sha = digest(image)
            with mounted(image, work / "mounted") as volume:
                require({entry.name for entry in volume.iterdir()} - MOUNT_METADATA == {APP, "Applications"},
                        "Unexpected disk image contents")
                link = volume / "Applications"
                require(link.is_symlink() and os.readlink(link) == "/Applications",
                        "Disk image has no Applications link")
                require(verify_bundle(volume / APP, build) == contents,
                        "Mounted app differs from the original preview ZIP")
                exercise(volume / APP, build, contents, previous, work, args.rollback_report)
            require(digest(image) == image_sha, "Disk image changed during verification")
            receipt = {
                "format": "rustriva-macos-installer-v1", "platform": PLATFORM,
                "version": build["version"], "revision": build["revision"],
                "archive_sha256": args.archive_sha256, "binary_sha256": build["binaries"]["Rustriva"],
                "installer_sha256": image_sha, "previous_archive_sha256": args.previous_archive_sha256,
                "previous_binary_sha256": previous[1]["binaries"]["Rustriva"] if previous else None,
                "native": True, "read_only": True, "clean_install": True, "profile_preserved": True,
                "replacement": previous is not None, "rollback": previous is not None,
            }
            # Atomic publication on the output filesystem, with no overwrite.
            os.link(image, output)
            published = True
    except BaseException:
        if published:
            output.unlink()
        raise
    return receipt


def interrupted(_signum, _frame):
    raise KeyboardInterrupt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True, help="exact candidate preview ZIP")
    parser.add_argument("--archive-sha256", required=True, help="trusted candidate ZIP SHA-256")
    parser.add_argument("--previous-archive", type=Path, help="exact earlier preview ZIP for replacement and rollback")
    parser.add_argument("--previous-archive-sha256", help="trusted earlier ZIP SHA-256")
    parser.add_argument("--rollback-report", type=Path, help="qualify the installed app on one real synthetic profile")
    parser.add_argument("--output", type=Path, required=True, help=f"path for the new {DMG}")
    args = parser.parse_args()
    if (args.previous_archive is None) != (args.previous_archive_sha256 is None):
        parser.error("--previous-archive and --previous-archive-sha256 must be supplied together")
    if args.rollback_report is not None and args.previous_archive is None:
        parser.error("--rollback-report requires the earlier preview")
    if sys.platform != "darwin" or platform.machine() != "arm64":
        parser.exit(1, "Run the DMG builder on native Apple silicon with the macOS command-line tools.\n")
    signal.signal(signal.SIGTERM, interrupted)
    try:
        receipt = build_installer(args)
    except KeyboardInterrupt:
        parser.exit(130, "DMG build interrupted.\n")
    except (OSError, ValueError, KeyError, TypeError, zipfile.BadZipFile, subprocess.SubprocessError) as error:
        parser.exit(1, f"DMG build failed: {error}\n")
    print(json.dumps(receipt, sort_keys=True))


if __name__ == "__main__":
    main()
