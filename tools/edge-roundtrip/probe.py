"""Check local Edge interoperability on a fresh synthetic Windows profile."""

from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "edge-capture"))
import capture


def main():
    capture.require(sys.argv[1:] == ["--run"], "Use --run for an isolated local trial")
    browser, version = capture.installation()
    with capture.temporary_root() as root:
        observed = capture.capture(browser, root, worker=HERE / "worker.js",
                                   permissions=("tabGroups", "bookmarks"))
        capture.require(observed == {
            "bookmarks": ["create", "duplicate", "edit", "move", "delete"],
            "tabs": ["duplicate", "group", "rename", "ungroup", "close"],
            "scope": "local",
        }, "Missing or unexpected local observation")
    print(f"PASS Edge {version} local duplicate favorites, edit, reorder, delete and grouped tabs")
    print("UNTESTED Edge Sync, other devices, accounts, workspaces and store installation")


if __name__ == "__main__":
    try:
        main()
    except capture.Failure as error:
        sys.exit(f"FAIL {error}")
    except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError, IndexError):
        sys.exit("FAIL preflight, transport or capture format")
