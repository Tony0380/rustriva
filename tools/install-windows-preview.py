"""Wrap the exact qualified Windows preview ZIP in a per-user Windows setup."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import urllib.request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_metadata import BUILD_FORMAT, digest
from windows_runtime import previous_runtime_fixture, verify_static_crt


ROOT = Path(__file__).resolve().parents[1]
SOURCES = ROOT / "installer" / "windows"
SETUP = "Rustriva-Windows-x64-Setup.exe"
NSIS_VERSION = "3.13"
NSIS_NAME = f"nsis-{NSIS_VERSION}"
# Published SHA-256 on the upstream SourceForge download page.
NSIS_URL = f"https://downloads.sourceforge.net/project/nsis/NSIS%203/{NSIS_VERSION}/{NSIS_NAME}.zip"
NSIS_SHA256 = "ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8"
NSIS_MAX_SIZE = 3_000_000
MARKER = b"Rustriva developer preview installation v1\n"
FILES = (
    "rustriva.exe", "rustriva-inspect.exe", "LICENSE", "GETTING-STARTED.md",
    "REVISION", "BUILD.json", "THIRD-PARTY-NOTICES.txt",
)
SHA256 = re.compile(r"[a-f0-9]{64}")
VERSION = re.compile(r"(0|[1-9][0-9]{0,3})\.(0|[1-9][0-9]{0,3})\.(0|[1-9][0-9]{0,3})")


def extract_payload(archive, expected_sha, payload):
    with archive.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected_sha:
            raise ValueError("The Windows ZIP does not match the qualified archive SHA-256.")
        stream.seek(0)
        with zipfile.ZipFile(stream) as package:
            if sorted(package.namelist()) != sorted(FILES):
                raise ValueError("Unexpected Windows ZIP file inventory.")
            if any(member.is_dir() or stat.S_ISLNK(member.external_attr >> 16)
                   for member in package.infolist()):
                raise ValueError("The Windows ZIP must contain only regular files.")
            for name in FILES:
                with package.open(name) as source, (payload / name).open("xb") as target:
                    shutil.copyfileobj(source, target)
    build = json.loads((payload / "BUILD.json").read_bytes())
    if not isinstance(build, dict):
        raise ValueError("Invalid Windows preview metadata.")
    if (set(build) != {"format", "platform", "version", "revision", "binaries"}
            or build["format"] != BUILD_FORMAT or build["platform"] != "windows-x64"
            or not VERSION.fullmatch(str(build["version"]))
            or not re.fullmatch(r"[a-f0-9]{40}", str(build["revision"]))
            or (payload / "REVISION").read_bytes() != f'{build["revision"]}\n'.encode("ascii")):
        raise ValueError("Invalid Windows preview metadata.")
    hashes = {name: digest(payload / name) for name in FILES}
    if build["binaries"] != {name: hashes[name] for name in FILES[:2]}:
        raise ValueError("The Windows binaries do not match BUILD.json.")
    for binary in FILES[:2]:
        with (payload / binary).open("rb") as stream:
            if stream.read(2) != b"MZ":
                raise ValueError("Expected Windows x64 executable.")
            stream.seek(60)
            stream.seek(int.from_bytes(stream.read(4), "little"))
            if stream.read(6) != b"PE\0\0\x64\x86":
                raise ValueError("Expected Windows x64 executable.")
    (payload / ".rustriva-installed").write_bytes(MARKER)
    (payload / ".rustriva-archive-sha256").write_text(expected_sha + "\n", encoding="ascii", newline="\n")
    for name in (".rustriva-installed", ".rustriva-archive-sha256"):
        hashes[name] = digest(payload / name)
    return build["version"], hashes


def compiler(work, nsis_zip):
    if nsis_zip is None:
        with urllib.request.urlopen(NSIS_URL, timeout=30) as source:
            data = source.read(NSIS_MAX_SIZE + 1)
    else:
        with nsis_zip.open("rb") as source:
            data = source.read(NSIS_MAX_SIZE + 1)
    if hashlib.sha256(data).hexdigest() != NSIS_SHA256:
        raise ValueError("The NSIS portable archive does not match its pinned upstream SHA-256.")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        archive.extractall(work)
    makensis = work / NSIS_NAME / "makensis.exe"
    reported = subprocess.check_output([makensis, "/VERSION"], cwd=work, timeout=30, text=True)
    if reported.strip() != f"v{NSIS_VERSION}":
        raise ValueError("Unexpected MakeNSIS compiler version.")
    return makensis


def build_installer(archive, expected_sha, output, nsis_zip=None, test_id="", test_language=None):
    if sys.platform != "win32" or platform.machine().lower() not in ("amd64", "x86_64"):
        raise ValueError("Run the installer build on Windows x64.")
    if not SHA256.fullmatch(expected_sha):
        raise ValueError("Provide the lowercase SHA-256 of the qualified Windows ZIP.")
    if test_id and not re.fullmatch(r"[a-f0-9]{32}", test_id):
        raise ValueError("A test ID must contain 32 lowercase hexadecimal digits.")
    if test_language is not None and (not test_id or test_language not in ("en", "it")):
        raise ValueError("Choose en or it for an isolated test installer.")
    output = output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    name = SETUP if not test_id else "Rustriva-Windows-x64-TEST-Setup.exe"
    setup = output / name
    if setup.exists():
        raise FileExistsError(f"Installer output already exists: {name}")
    with tempfile.TemporaryDirectory(prefix="rustriva-installer-", dir=output) as directory:
        work = Path(directory)
        payload = work / "payload"
        payload.mkdir()
        version, hashes = extract_payload(archive, expected_sha, payload)
        makensis = compiler(work, nsis_zip)
        # Windows provides this compiler with .NET Framework. No SDK or NuGet restore is needed.
        csc = Path(os.environ["SystemRoot"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
        files = ",\n".join(f'        {{ "{name}", "{checksum}" }}' for name, checksum in hashes.items())
        (work / "BuildInfo.cs").write_text(
            "using System.Collections.Generic;\n"
            "internal static class BuildInfo {\n"
            f'    internal static readonly string TestId = "{test_id}";\n'
            f'    internal const string Version = "{version}";\n'
            "    internal static readonly Dictionary<string, string> Files = "
            "new Dictionary<string, string> {\n" + files + "\n    };\n}\n",
            encoding="ascii",
        )
        subprocess.run(
            [csc, "/nologo", "/warnaserror+", "/optimize+", "/platform:x64", "/target:exe",
             "/out:InstallWorker.exe", "/reference:Microsoft.CSharp.dll", "BuildInfo.cs",
             SOURCES / "InstallWorker.cs"],
            cwd=work, timeout=60, check=True,
        )
        subprocess.run(
            [csc, "/nologo", "/warnaserror+", "/optimize+", "/platform:x64", "/target:exe",
             "/out:InstallerArtwork.exe", "/reference:System.Drawing.dll",
             SOURCES / "InstallerArtwork.cs"],
            cwd=work, timeout=60, check=True,
        )
        subprocess.run([work / "InstallerArtwork.exe", ROOT / "assets" / "rustriva.png"],
                       cwd=work, timeout=30, check=True)
        shutil.copyfile(SOURCES / "setup.nsi", work / "setup.nsi")
        locale = {"en": 1033, "it": 1040}.get(test_language)
        language = [f"/DTEST_UI_LANGUAGE={locale}"] if locale is not None else []
        subprocess.run(
            [makensis, "/NOCONFIG", "/WX", "/V2", "/INPUTCHARSET", "UTF8", *language,
             f"/DPRODUCT_VERSION={version}",
             f"/DSETUP_NAME={name}", "setup.nsi"],
            cwd=work, timeout=120, check=True,
        )
        wrapped = [work / name, work / "InstallWorker.exe"]
        revision = (payload / "REVISION").read_text(encoding="ascii").strip()
        if not previous_runtime_fixture(test_id, version, revision, hashes):
            wrapped.extend(payload / binary for binary in FILES[:2])
        verify_static_crt(*wrapped)
        (work / name).rename(setup)
    print(f"SHA256 {digest(setup)} {setup.name}")
    return setup


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="exact qualified Windows x64 preview ZIP")
    parser.add_argument("--sha256", required=True, help="qualified archive SHA-256")
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target")
    parser.add_argument("--nsis-zip", type=Path, help="use a local copy of the exact pinned NSIS ZIP")
    parser.add_argument("--test-id", help="build an isolated test installer under a distinct filename")
    parser.add_argument("--test-language", choices=("en", "it"), help="force the isolated setup UI language")
    args = parser.parse_args()
    try:
        build_installer(args.archive, args.sha256, args.output_dir, args.nsis_zip,
                        args.test_id or "", args.test_language)
    except (OSError, ValueError, subprocess.SubprocessError, zipfile.BadZipFile) as error:
        parser.exit(1, f"Installer build failed: {error}\n")


if __name__ == "__main__":
    main()
