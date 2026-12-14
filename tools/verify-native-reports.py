"""Verify Windows and macOS JSON report lines, in that order, against local HEAD."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
TARGETS = ("x86_64-pc-windows-msvc", "aarch64-apple-darwin")
RUSTC = "1.100.1"
BINARIES = ("browser_debug_sha256", "inspector_release_sha256")
FIELDS = {"head", "target", "rustc", "lock_sha256", "inspector", *BINARIES}
MAX_BYTES = 8192

# Independent expectations: matching reports can both be wrong.
CASES = {
    "favorites": {"exit": 0, "stdout": "folders=3 favorites=4 skipped_links=1\n", "stderr": ""},
    "session": {"exit": 0, "stdout": "windows=2 labeled_windows=1 groups=1 tabs=4 pinned=1\n",
                "stderr": ""},
    "malformed": {"exit": 1, "stdout": "", "stderr": "Expected a valid Rustriva session file.\n"},
    "missing": {"exit": 1, "stdout": "", "stderr": "Could not open the input file.\n"},
}


class InvalidReport(Exception):
    """Use only fixed messages. Never echo input, paths or child diagnostics."""


def git(*args):
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, timeout=15,
        env={**os.environ, "GIT_NO_LAZY_FETCH": "1", "GIT_NO_REPLACE_OBJECTS": "1"},
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    ).stdout


def checkout():
    head = git("rev-parse", "--verify", "HEAD^{commit}").decode("ascii").strip()
    if not re.fullmatch(r"[a-f0-9]{40}", head):
        raise InvalidReport("Invalid checkout revision")
    # Read the committed bytes even when another build has changed the worktree.
    lock = git("cat-file", "blob", f"{head}:Cargo.lock")
    return head, hashlib.sha256(lock).hexdigest()


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise InvalidReport("Duplicate JSON field")
    return result


def verify(data, head, lock):
    lines = data.splitlines()
    if len(data) > MAX_BYTES or len(lines) != len(TARGETS):
        raise InvalidReport("Expected two JSON lines, Windows then macOS")
    used = {lock, "0" * 64}
    for line, target in zip(lines, TARGETS):
        try:
            report = json.loads(line.decode("ascii"), object_pairs_hook=unique_fields)
        except (ValueError, RecursionError):
            raise InvalidReport("Malformed native report") from None
        if not isinstance(report, dict) or report.keys() != FIELDS:
            raise InvalidReport("Unexpected native report fields")
        if report["target"] != target:
            raise InvalidReport("Unexpected native target or report order")
        if report["head"] != head or report["lock_sha256"] != lock:
            raise InvalidReport("Commit or lockfile mismatch")
        if report["rustc"] != RUSTC:
            raise InvalidReport("Unexpected Rust compiler")
        cases = report["inspector"]
        # JSON booleans and floats compare equal to integer exit codes in Python.
        if cases != CASES or any(type(case["exit"]) is not int for case in cases.values()):
            raise InvalidReport("Inspector fixture or negative control mismatch")
        for field in BINARIES:
            value = report[field]
            if not isinstance(value, str) or not re.fullmatch(r"[a-f0-9]{64}", value) or value in used:
                raise InvalidReport("Invalid or repeated executable digest")
            used.add(value)


def main():
    if len(sys.argv) != 1:
        sys.exit("Usage: verify-native-reports.py < reports.jsonl (Windows then macOS)")
    try:
        head, lock = checkout()
        verify(sys.stdin.buffer.read(MAX_BYTES + 1), head, lock)
    except InvalidReport as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("FAIL: unable to read the checkout or reports")
    print(f"PASS: Windows x64 and macOS arm64, four inspector cases each, "
          f"head={head} rustc={RUSTC} lock_sha256={lock}")


if __name__ == "__main__":
    main()
