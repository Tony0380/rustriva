"""Fail-closed identity and evidence checks for Developer Preview promotion."""

import hashlib
import json
from pathlib import Path
import re
import zipfile

from preview_metadata import BUILD_FORMAT, digest


REPOSITORY = "Tony0380/rustriva"
OWNER = "Tony0380"
ARCHIVES = {"windows-x64": "Rustriva-Windows-x64.zip", "macos-arm64": "Rustriva-macOS-arm64.zip"}
INSTALLERS = {"windows-x64": "Rustriva-Windows-x64-Setup.exe", "macos-arm64": "Rustriva-macOS-arm64.dmg"}
PACK_JOBS = {"Package windows-x64", "Package macos-arm64"}
CHECK_JOBS = {"test", "Browser on windows-2025", "Browser on macos-15"}
SHA = re.compile(r"[a-f0-9]{64}")
COMMIT = re.compile(r"[a-f0-9]{40}")
VERSION = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
RECORDS = ("archive_sha256", "binary_sha256", "previous_binary_sha256", "rollback_sha256", "update_sha256",
           "installer_sha256", "installer_receipt_sha256")
MAC_PREFIX = "Rustriva.app/Contents/"


class GateError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise GateError(message)


def load_json(path):
    require(path.is_file() and path.stat().st_size <= 256 * 1024, "Missing or oversized evidence receipt")
    try:
        return json.loads(path.read_bytes())
    except (UnicodeDecodeError, json.JSONDecodeError):
        raise GateError(f"Malformed JSON evidence receipt: {path.name}") from None


def check_runs(checks, packages, check_jobs, package_jobs, commit):
    for run, workflow, event in ((checks, "checks.yml", "push"),
                                 (packages, "macos-preview.yml", "workflow_dispatch")):
        require(run["path"].split("@", 1)[0] == ".github/workflows/" + workflow
                and run["head_sha"] == commit and run["head_branch"] == "main"
                and run["head_repository"]["full_name"] == REPOSITORY
                and run["repository"]["full_name"] == REPOSITORY
                and run["event"] == event and run["status"] == "completed"
                and run["conclusion"] == "success", f"Missing successful {workflow} at main SHA")
    require(packages["actor"]["login"] == OWNER and packages["triggering_actor"]["login"] == OWNER,
            "The packaging run and its attempt must belong to the maintainer")
    for jobs, expected in ((check_jobs, CHECK_JOBS), (package_jobs, PACK_JOBS)):
        names = [job["name"] for job in jobs]
        require(len(names) == len(expected) and set(names) == expected
                and all(job["head_sha"] == commit and job["conclusion"] == "success"
                        and job["status"] == "completed" and job["steps"] for job in jobs),
                "A required native or portable job did not pass")


def verify_archive(path, platform, commit, version, expected_sha, binary_sha):
    require(path.is_file() and 0 < path.stat().st_size <= 128 * 1024 * 1024,
            f"Missing or oversized {platform} archive")
    require(digest(path) == expected_sha, f"Archive hash mismatch for {platform}")
    if platform == "windows-x64":
        binaries = {"rustriva.exe": "rustriva.exe", "rustriva-inspect.exe": "rustriva-inspect.exe"}
        resources = {"LICENSE", "REVISION", "GETTING-STARTED.md", "THIRD-PARTY-NOTICES.txt", "BUILD.json"}
        directories = set()
        primary = "rustriva.exe"
    else:
        binaries = {"Rustriva": MAC_PREFIX + "MacOS/Rustriva"}
        resources = {"BUILD.json", *(MAC_PREFIX + item for item in (
            "Info.plist", "_CodeSignature/CodeResources", "Resources/LICENSE", "Resources/Rustriva.icns",
            "Resources/GETTING-STARTED.md", "Resources/THIRD-PARTY-NOTICES.txt"))}
        directories = {"Rustriva.app/", MAC_PREFIX, *(MAC_PREFIX + sub + "/"
                         for sub in ("MacOS", "Resources", "_CodeSignature"))}
        primary = "Rustriva"
    expected = resources | set(binaries.values())
    with zipfile.ZipFile(path) as archive:
        members = archive.infolist()
        names = {member.filename for member in members}
        require(len(members) == len(names) and expected <= names <= expected | directories
                and all(member.file_size <= 128 * 1024 * 1024
                        and (member.external_attr >> 28) in (0, 4, 8)
                        and (not member.is_dir() or member.file_size == 0) for member in members),
                f"Unexpected {platform} archive inventory")
        require(archive.testzip() is None, "Archive CRC verification failed")
        build = json.loads(archive.read("BUILD.json"))
        require(build == {"format": BUILD_FORMAT, "platform": platform, "version": version,
                          "revision": commit, "binaries": build["binaries"]}
                and set(build["binaries"]) == set(binaries)
                and build["binaries"][primary] == binary_sha, "Archive build identity mismatch")
        for name, member in binaries.items():
            data = archive.read(member)
            require(hashlib.sha256(data).hexdigest() == build["binaries"][name],
                    "Executable hash mismatch")
            if platform == "windows-x64":
                offset = int.from_bytes(data[60:64], "little")
                require(data[:2] == b"MZ" and data[offset:offset + 6] == b"PE\0\0\x64\x86",
                        "Expected Windows x64 executable")
            else:
                require(data[:8] == b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01", "Expected arm64 Mach-O")
        if platform == "windows-x64":
            require(archive.read("REVISION").decode("ascii").strip() == commit, "REVISION mismatch")
        prefix = "" if platform == "windows-x64" else MAC_PREFIX + "Resources/"
        require(archive.read(prefix + "THIRD-PARTY-NOTICES.txt").startswith(b"Rustriva third-party notices"),
                "Third-party notices are missing")


def approval(record, platform, commit, version, run_id, attempt, previous_revision):
    require(record["format"] == "rustriva-promotion-evidence-v2"
            and record["platform"] == platform
            and COMMIT.fullmatch(commit) and COMMIT.fullmatch(previous_revision)
            and VERSION.fullmatch(version)
            and record["revision"] == commit and record["version"] == version
            and record["previous_revision"] == previous_revision and previous_revision != commit
            and record["run_id"] == run_id and record["attempt"] == attempt
            and all(record.get(key) is True for key in ("native", "upgrade", "downgrade", "rehearsal", "installer"))
            and all(SHA.fullmatch(record.get(key, "")) for key in RECORDS),
            f"Missing or mismatched native and upgrade evidence for {platform}")


def verify_candidate(folder, platform, commit, version, run_id, attempt, previous_revision):
    path = folder / ARCHIVES[platform]
    evidence = load_json(folder / "promotion.json")
    approval(evidence, platform, commit, version, run_id, attempt, previous_revision)
    verify_archive(path, platform, commit, version, evidence["archive_sha256"], evidence["binary_sha256"])
    installer = folder / INSTALLERS[platform]
    require(installer.is_file() and not installer.is_symlink()
            and 0 < installer.stat().st_size <= 256 * 1024 * 1024
            and digest(installer) == evidence["installer_sha256"],
            f"Missing or mismatched native installer for {platform}")
    for name, key in (("installer.json", "installer_receipt_sha256"),
                      ("rollback.json", "rollback_sha256"),
                      ("rehearsal.json", "update_sha256")):
        receipt = folder / name
        require(receipt.is_file() and not receipt.is_symlink()
                and 0 < receipt.stat().st_size <= 1024 * 1024
                and digest(receipt) == evidence[key],
                f"Missing or mismatched {name} for {platform}")
    return path, evidence


def eligible_candidates(root, commit, version, run_id, attempt, previous_revision):
    return {platform: verify_candidate(root / platform, platform, commit, version, run_id, attempt,
                                       previous_revision)
            for platform in ARCHIVES}
