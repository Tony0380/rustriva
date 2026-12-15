"""Verify that Windows preview executables do not require a separate VC runtime."""

import json
import os
from pathlib import Path
import re
import subprocess


DLL = re.compile(rb"^[ \t]+([a-z0-9_.-]+\.dll)[ \t]*\r?$", re.IGNORECASE | re.MULTILINE)
CLR_HEADER = re.compile(rb"^[ \t]+clr Header:[ \t]*\r?$", re.IGNORECASE | re.MULTILINE)
IL_ONLY = re.compile(rb"^[ \t]+IL Only[ \t]*\r?$", re.MULTILINE)
REDISTRIBUTABLE = re.compile(
    rb"(?:vcruntime|msvcp|msvcr|concrt|vcomp|vccorlib)[0-9][a-z0-9_]*\.dll"
    rb"|api-ms-win-crt-[a-z0-9-]+\.dll|ucrtbase[d]?\.dll"
)
PREDECESSOR = Path(__file__).with_name("release-predecessor.json")


def previous_runtime_fixture(test_id, version, revision, hashes):
    """Permit only the pinned predecessor bytes in an isolated setup rehearsal."""
    if not test_id:
        return False
    previous = json.loads(PREDECESSOR.read_bytes())
    major, minor, patch = (int(part) for part in previous["version"].split("."))
    known = previous["windows-x64"]
    return (
        version in (previous["version"], f"{major}.{minor}.{patch + 1}")
        and revision == previous["revision"]
        and hashes["rustriva.exe"] == known["binary_sha256"]
        and hashes["rustriva-inspect.exe"] == known["inspector_sha256"]
    )


def verify_import_listing(listing, name, *, managed_worker=False):
    imports = {dll.lower() for dll in DLL.findall(listing)}
    if managed_worker and not (CLR_HEADER.search(listing) and IL_ONLY.search(listing)):
        raise ValueError(f"No managed IL-only header was read for {name}.")
    if not imports and not managed_worker:
        raise ValueError(f"No Windows import list was read for {name}.")
    dynamic = sorted(dll.decode("ascii") for dll in imports if REDISTRIBUTABLE.fullmatch(dll))
    if dynamic:
        raise ValueError(f"{name} requires a dynamic Visual C++ runtime: {', '.join(dynamic)}.")


def dumpbin():
    installer = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    candidates = subprocess.check_output(
        [installer, "-latest", "-products", "*", "-requires",
         "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-find",
         r"VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe", "-utf8"],
        timeout=30, encoding="utf-8-sig",
    ).splitlines()
    for candidate in candidates:
        path = Path(candidate)
        if path.is_file():
            return path
    raise ValueError("The x64 MSVC dumpbin tool was not found.")


def verify_static_crt(*files):
    tool = dumpbin()
    for binary in files:
        worker = binary.name == "InstallWorker.exe"
        flags = ["/DEPENDENTS", "/CLRHEADER"] if worker else ["/DEPENDENTS"]
        listing = subprocess.check_output([tool, "/NOLOGO", *flags, binary], timeout=30)
        verify_import_listing(listing, binary.name, managed_worker=worker)
    print("PASS: verified Windows runtime imports for " + ", ".join(file.name for file in files))
