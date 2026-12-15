"""Stage native test evidence and promote one qualified Developer Preview."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_gate import (ARCHIVES, COMMIT, INSTALLERS, GateError, OWNER, REPOSITORY,
                          check_runs, eligible_candidates, load_json, require, verify_archive)
from preview_metadata import ROOT, digest, json_bytes, revision, version


API = f"repos/{REPOSITORY}"


def baseline():
    value = load_json(ROOT / "tools/release-predecessor.json")["revision"]
    require(COMMIT.fullmatch(value) and value != revision(), "Expected an independent rollback baseline commit")
    return value


def stage(platform, rollback_path, rehearsal_path, installer_path, output):
    build = load_json(ROOT / "target" / f"{platform}-release.json")
    rollback = load_json(rollback_path)
    rehearsal = load_json(rehearsal_path)
    installer_receipt = load_json(installer_path)
    predecessor = load_json(ROOT / "tools/release-predecessor.json")
    previous_platform = predecessor[platform]
    archive = ROOT / "target" / ARCHIVES[platform]
    installer = ROOT / "target" / INSTALLERS[platform]
    target = revision()
    release_version = version()
    verify_archive(archive, platform, target, release_version, build["archive_sha256"], build["binary_sha256"])
    rounds = rollback["rounds"]
    require(build["revision"] == target and build["version"] == release_version and build["platform"] == platform
            and rollback["platform"] == platform
            and rollback["candidate_sha256"] == build["binary_sha256"]
            and rollback["previous_sha256"] == previous_platform["binary_sha256"]
            and rollback["previous_sha256"] != rollback["candidate_sha256"]
            and rollback.get("seed_build") == "previous" and rollback.get("installed_candidate") is True
            and rollback["owned_processes_exited"] is True and rollback["cleanup"] is True
            and [row["build"] for row in rounds] == ["candidate", "previous", "candidate"]
            and all(row.get("graph_unchanged") is True and row.get("favorites_unchanged") is True
                    and row.get("history_unchanged") is True and row.get("windows") == 2
                    and row.get("exit_code") == 0 and row.get("new_fixture_requests") == 0 for row in rounds)
            and rehearsal["complete"] is True and rehearsal["synthetic_only"] is True,
            "Incomplete native recovery, upgrade or downgrade evidence")
    if platform == "windows-x64":
        installer_format = "rustriva-windows-installer-verification-v1"
        required_installer = ("native_recovery", "clean_uninstall", "profile_preserved")
    else:
        installer_format = "rustriva-macos-installer-v1"
        required_installer = ("native", "read_only", "clean_install", "replacement", "rollback", "profile_preserved")
        require(installer_receipt["previous_archive_sha256"] == previous_platform["archive_sha256"]
                and installer_receipt["previous_binary_sha256"] == previous_platform["binary_sha256"],
                "The disk image was not qualified against the released predecessor")
    require(installer.is_file() and not installer.is_symlink()
            and 0 < installer.stat().st_size <= 256 * 1024 * 1024
            and installer_receipt["format"] == installer_format
            and installer_receipt["platform"] == platform
            and installer_receipt["version"] == release_version and installer_receipt["revision"] == target
            and installer_receipt["archive_sha256"] == build["archive_sha256"]
            and installer_receipt["binary_sha256"] == build["binary_sha256"]
            and installer_receipt["installer_sha256"] == digest(installer)
            and all(installer_receipt.get(key) is True for key in required_installer),
            "Missing native proof for the exact installer")
    require(os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("GITHUB_REPOSITORY") == REPOSITORY
            and os.environ.get("GITHUB_SHA") == target
            and os.environ.get("GITHUB_REF") == "refs/heads/main", "Expected the hosted main packaging job")
    record = {"format": "rustriva-promotion-evidence-v2", "platform": platform,
              "version": release_version, "revision": target, "previous_revision": baseline(),
              "run_id": int(os.environ["GITHUB_RUN_ID"]), "attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]),
              "native": True, "upgrade": True, "downgrade": True, "rehearsal": True, "installer": True,
              "archive_sha256": build["archive_sha256"], "binary_sha256": build["binary_sha256"],
              "installer_sha256": installer_receipt["installer_sha256"], "installer_receipt_sha256": digest(installer_path),
              "previous_binary_sha256": rollback["previous_sha256"], "rollback_sha256": digest(rollback_path),
              "update_sha256": digest(rehearsal_path)}
    with output.open("xb") as stream:
        stream.write(json_bytes(record))


def gh(*arguments):
    return subprocess.check_output(["gh", *arguments], cwd=ROOT, timeout=120)


def api(path, *args):
    return json.loads(gh("api", f"{API}/{path}", *args))


def workflow_jobs(run_id):
    result = api(f"actions/runs/{run_id}/jobs?filter=latest&per_page=100")
    require(len(result["jobs"]) == result["total_count"], "Job list is incomplete")
    return result["jobs"]


def main_head(target):
    info = json.loads(gh("api", API))
    require(info["full_name"] == REPOSITORY and info["default_branch"] == "main",
            "Unexpected repository or default branch")
    require(api("branches/main")["commit"]["sha"] == target, "Main advanced after checkout")


def release_notes(target, release_version, checks_run, package_run):
    notes = f"""# Rustriva {release_version} Developer Preview

This preview includes the Rust browser shell with workspaces, split and vertical tabs, local favorites and history, reversible imports, and isolated MCP. It includes notices and machine-readable package identity.

Windows x64 has a per-user setup with Start menu and uninstall registration. It uses the separately installed WebView2 Evergreen Runtime. On macOS arm64, open the disk image and drag Rustriva.app to Applications. Use macOS 14 or later. Both portable ZIPs are still available. Windows setup is unsigned. The macOS app uses ad hoc signing without notarization. Keep your system's app protections enabled.

Open Help → About Rustriva or enter `rustriva://settings/help` to check for updates. Rustriva checks the official immutable release and verifies the installer digest before offering a handoff. You choose when to download and install.

Verify the archive against `SHA256SUMS.txt`. Source revision `{target}`. Windows and macOS package identities and native rollback receipts are recorded in `PROVENANCE.json`. [CI](https://github.com/{REPOSITORY}/actions/runs/{checks_run}) and [native packages](https://github.com/{REPOSITORY}/actions/runs/{package_run}) passed on the same revision.

Shut down Rustriva and back up its app data before upgrading. Keep the prior verified binary in a separate directory. For profile locations, downgrade and portable uninstall, see the Getting Started document in the archive or [the guide](https://github.com/{REPOSITORY}/blob/{target}/docs/preview.md).

This is a Developer Preview. Independent Edge Sync, Microsoft browser-account linking, complete migration and extension store parity remain open. Rustriva is independent of Microsoft.
"""
    return notes.encode("utf-8")


def promote(checks_id, package_id):
    target = revision()
    release_version = version()
    tag = "v" + release_version
    require(os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("GITHUB_REPOSITORY") == REPOSITORY
            and os.environ.get("GITHUB_REF") == "refs/heads/main"
            and os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and os.environ.get("GITHUB_ACTOR") == OWNER
            and os.environ.get("GITHUB_TRIGGERING_ACTOR") == OWNER
            and os.environ.get("GITHUB_SHA") == target, "Expected owner dispatch on the repository main")
    main_head(target)
    require(api("immutable-releases").get("enabled") is True,
            "Immutable releases must be enabled before promotion")
    checks = api(f"actions/runs/{checks_id}")
    package_run = api(f"actions/runs/{package_id}")
    check_runs(checks, package_run, workflow_jobs(checks_id), workflow_jobs(package_id), target)
    attempt = package_run["run_attempt"]
    with tempfile.TemporaryDirectory(prefix="rustriva-promotion-") as raw:
        root = Path(raw)
        for platform in ARCHIVES:
            for artifact in (f"preview-{platform}-{attempt}", f"evidence-{platform}-{attempt}"):
                gh("run", "download", str(package_id), "-R", REPOSITORY, "--name", artifact,
                   "--dir", str(root / platform))
        platforms = eligible_candidates(root, target, release_version, package_id, attempt, baseline())
        sums = root / "SHA256SUMS.txt"
        asset_digests = {}
        for platform, (file, evidence) in platforms.items():
            asset_digests[file] = evidence["archive_sha256"]
            asset_digests[file.with_name(INSTALLERS[platform])] = evidence["installer_sha256"]
        sums.write_bytes("".join(f"{sha}  {file.name}\n" for file, sha in asset_digests.items()).encode("ascii"))
        provenance = root / "PROVENANCE.json"
        provenance.write_bytes(json_bytes({"revision": target, "tag": tag, "checks_run": checks_id,
                                           "package_run": package_id, "package_attempt": attempt,
                                           "platforms": {name: data[1] for name, data in platforms.items()}}))
        notes = root / "notes.md"
        notes.write_bytes(release_notes(target, release_version, checks_id, package_id))
        assets = [*asset_digests, sums, provenance]
        # No tag, draft or release is created until both qualified packages and CI have been checked.
        main_head(target)
        existing = gh("api", "--paginate", f"{API}/releases?per_page=100", "--jq", ".[].tag_name")
        require(tag not in existing.decode("utf-8").splitlines(), "A release with this tag already exists")
        ref = api("git/refs", "--method", "POST", "-f", f"ref=refs/tags/{tag}", "-f", f"sha={target}")
        require(ref["object"]["sha"] == target and ref["object"]["type"] == "commit",
                "GitHub did not create the intended immutable tag")
        gh("release", "create", tag, "-R", REPOSITORY, "--verify-tag", "--draft", "--prerelease",
           "--latest=false", "--title", f"Rustriva {release_version} Developer Preview",
           "--notes-file", str(notes), *(str(path) for path in assets))
        fetched = root / "downloaded"
        for asset in assets:
            gh("release", "download", tag, "-R", REPOSITORY, "--pattern", asset.name, "--dir", str(fetched))
            require(digest(fetched / asset.name) == digest(asset), "GitHub asset round-trip hash mismatch")
        pinned = api(f"git/ref/tags/{tag}")
        require(pinned["object"]["sha"] == target and pinned["object"]["type"] == "commit",
                "Tag target changed during release staging")
        main_head(target)
        gh("release", "edit", tag, "-R", REPOSITORY, "--draft=false", "--prerelease", "--latest=false")
        published = api(f"releases/tags/{tag}")
        require(published.get("immutable") is True and published.get("prerelease") is True
                and published.get("draft") is False,
                "The published Developer Preview did not report the expected release protection")
        print(f"https://github.com/{REPOSITORY}/releases/tag/{tag}")


def run_id(text):
    if not re.fullmatch(r"[1-9][0-9]{0,17}", text):
        raise argparse.ArgumentTypeError("Expected a GitHub Actions run ID")
    return int(text)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cmd = parser.add_subparsers(dest="command", required=True)
    cmd.add_parser("baseline")
    evidence = cmd.add_parser("stage")
    evidence.add_argument("platform", choices=ARCHIVES)
    for argument in ("rollback", "rehearsal", "installer_receipt", "output"):
        evidence.add_argument(argument, type=Path)
    publish = cmd.add_parser("promote")
    publish.add_argument("checks_run", type=run_id)
    publish.add_argument("package_run", type=run_id)
    args = parser.parse_args()
    try:
        if args.command == "baseline":
            print(baseline())
        elif args.command == "stage":
            stage(args.platform, args.rollback, args.rehearsal, args.installer_receipt, args.output)
        else:
            promote(args.checks_run, args.package_run)
    except GateError as error:
        sys.exit(f"Preview gate: {error}")
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError):
        sys.exit("Preview gate: evidence, archive or GitHub operation failed")


if __name__ == "__main__":
    main()
