"""MIG-04 input for the transfer test. Run on a network-disabled Windows guest."""

import json
from pathlib import Path
import subprocess
import sys

# Isolated Python omits the script directory from sys.path.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture


def require_isolated_windows():
    capture.require(sys.platform == "win32", "Windows fixture only")
    # Reject active non-loopback interfaces, including LAN and virtual adapters.
    # The guest must also have networking disabled at the hypervisor.
    check = (
        "$ErrorActionPreference = 'Stop'; "
        "$addresses = @(Get-NetIPAddress); "
        "if (!$addresses -or ($addresses | Where-Object { "
        "$_.IPAddress -notmatch '^127\\.' -and $_.IPAddress -ne '::1' })) { exit 1 }"
    )
    result = subprocess.run(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", check],
        capture_output=True, stdin=subprocess.DEVNULL, timeout=15, check=False,
    )
    capture.require(result.returncode == 0, "Network-disabled Windows guest required")


def confirmed_session(observed):
    keys = ("original", "restored", "retry", "collapsed")
    capture.require(set(observed) == set(keys))
    previous = -1
    for key in keys:
        read = observed[key]
        capture.require(set(read) == {"generation", "windows"})
        generation = read["generation"]
        capture.require(type(generation) is int and generation > previous,
                        "A change did not invalidate the previous read")
        previous = generation
    original, restored, retry, collapsed = (observed[key]["windows"] for key in keys)
    before = capture.project(original)
    session = capture.project(retry)
    capture.require(original == restored and before == session and original[0] == retry[0]
                    and original[1]["id"] == retry[1]["id"]
                    and original[1]["tabs"][0]["id"] != retry[1]["tabs"][0]["id"],
                    "Reversal or same-URL replacement was not observed")
    # This label is explicitly approved for the fixture by --run. The read
    # contains no Edge workspace identity or label.
    label = {"name": "University", "color": "teal"}
    session["windows"][0]["workspace"] = label
    capture.compare_inventory(session)
    session["windows"][0]["groups"][0]["collapsed"] = True
    session["windows"][0]["tabs"][0]["active"] = True
    session["windows"][0]["tabs"][1]["active"] = False
    final = capture.project(collapsed)
    final["windows"][0]["workspace"] = label
    capture.require(final == session and capture.identities(retry) == capture.identities(collapsed),
                    "Collapse changed identities or produced unexpected metadata")
    return final


def trial():
    require_isolated_windows()
    browser, version = capture.installation()
    with capture.temporary_root() as root:
        session = confirmed_session(capture.capture(browser, root))
    print(json.dumps({"edge_version": version, "session": session}))


if __name__ == "__main__":
    try:
        capture.require(sys.argv[1:] == ["--run"], "Use --run to approve the synthetic capture")
        trial()
    except capture.Failure as error:
        sys.exit(f"FAIL {error}")
    except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError, IndexError):
        sys.exit("FAIL preflight, transport or capture format")
