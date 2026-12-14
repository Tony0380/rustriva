"""Run CEF package, direct lifecycle and optional combined companion controls."""

import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from urllib.parse import quote
from urllib.request import urlopen


CDN = "https://cef-builds.spotifycdn.com/"
CHROMIUM = "158.0.8127.108"
VERSION = f"158.0.7+g8900448+chromium-{CHROMIUM}"
SANDBOX_ABI = "289b33a8be8a12a3"
BOOTSTRAP = "9276dd95368eec72db195b27ab28c712b89defd6801c0845ddbb6445e71ed00b"


@dataclass(frozen=True)
class Package:
    target: str
    kind: str
    size: int
    sha1: str
    sha256: str

    @property
    def name(self):
        suffix = ".tar.bz2" if self.kind == "standard" else "_signed.tar.xz"
        return f"cef_binary_{VERSION}_{self.target}{suffix}"


WINDOWS = Package(
    "windows64", "standard", 371287712, "b6d85537648a55226a158301d9f9668d3fd027fc",
    "8053a019ecee15f7c0bb45bdd5d9a9b2176409fec18b47ce5679181f0ef92e53",
)
SIGNED = Package(
    "windows64", "signed", 145473732, "4fa981d4e0ca96554fa055845651cf75155a3bd1",
    "7f60fe3af9b22a252b314aa1da1172e89120a04236aaf2b7771aa0e155a936d6",
)
MAC = Package(
    "macosarm64", "standard", 317346151, "2f7c88edad247ca465a96e1521fd48fdeb6ba677",
    "fbece39bc7360b686d7aad21acdc9af706884e4f3c856483618b3c7485280c10",
)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def check_index(index, package):
    versions = [
        row for row in index[package.target]["versions"]
        if row["cef_version"] == VERSION and row["channel"] == "stable"
    ]
    require(len(versions) == 1, "missing or ambiguous stable CEF tuple")
    row = versions[0]
    require(row["chromium_version"] == CHROMIUM, "Chromium mismatch")
    require(row["sandbox_compat"] == SANDBOX_ABI, "sandbox ABI mismatch")
    files = [entry for entry in row["files"] if entry["type"] == package.kind]
    require(len(files) == 1, "missing or ambiguous package")
    entry = files[0]
    require(
        (entry["name"], entry["size"], entry["sha1"])
        == (package.name, package.size, package.sha1),
        "index metadata differs from pin",
    )


def stage(source, destination, package):
    sha1 = hashlib.sha1(usedforsecurity=False)
    sha256 = hashlib.sha256()
    with destination.open("xb") as output:
        while chunk := source.read(1024 * 1024):
            require(output.tell() + len(chunk) <= package.size, "oversized archive")
            output.write(chunk)
            sha1.update(chunk)
            sha256.update(chunk)
        require(output.tell() == package.size, "truncated archive")
        require(sha256.hexdigest() == package.sha256, "archive SHA-256 mismatch")
        require(sha1.hexdigest() == package.sha1, "archive index SHA-1 mismatch")


def acquire(root, archives, package):
    path = root / package.name
    source = ((archives / package.name).open("rb") if archives
              else urlopen(CDN + quote(package.name), timeout=60))
    with source:
        stage(source, path, package)
    print(f"{package.target} {package.kind} verified {package.sha256}", flush=True)
    return path


def extract_windows(path, root):
    # Only called after checking the exact archive against the reviewed hashes.
    with tarfile.open(path, "r|*") as archive:
        for member in archive:
            require(member.isfile() or member.isdir(), "unexpected archive link")
            archive.extract(member, root, filter="data")


def check_mac(path):
    # Static inspection of the SDK only. Never invoke a Mach-O file here.
    framework = path.name.removesuffix(".tar.bz2") + "/Release/Chromium Embedded Framework.framework/"
    expected = {framework + name for name in (
        "Chromium Embedded Framework", "Libraries/libcef_sandbox.dylib",
    )}
    with tarfile.open(path, "r|bz2") as archive:
        for member in archive:
            if member.name in expected:
                require(member.isfile(), "expected Mach-O file")
                header = archive.extractfile(member).read(8)
                require(header == bytes.fromhex("cffaedfe0c000001"), "expected arm64 Mach-O")
                expected.remove(member.name)
    require(not expected, "missing macOS framework or sandbox")
    print("Release framework and sandbox arm64 headers verified. No native run.")


def command(args, stage_name, timeout=1200):
    result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            timeout=timeout)
    require(result.returncode == 0, f"{stage_name} failed ({result.returncode})")
    return result.stdout


def build(root, cmake, signtool):
    sdk = root / WINDOWS.name.removesuffix(".tar.bz2")
    target = root / "build"
    command([cmake, "-S", Path(__file__).resolve().parent, "-B", target,
             "-G", "Visual Studio 17 2022", "-A", "x64", f"-DCEF_ROOT={sdk}",
             "-DUSE_SANDBOX=ON", "-DUSE_INSTALLER=OFF", "-DUSE_ATL=OFF"],
            "CMake configure")
    command([cmake, "--build", target, "--config", "Release", "--parallel", "2"],
            "CEF client build")
    out = target / "Release"
    exe = out / "rustriva_probe.exe"
    for bootstrap in [exe, target / "stock/Release/cefsimple.exe"]:
        require(hashlib.sha256(bootstrap.read_bytes()).hexdigest() == BOOTSTRAP,
                "unexpected bootstrap")
    # The signed package supplies only the catalog. Keep SDK binaries intact.
    payload = [p for p in out.iterdir() if p.is_file() and p.stem != "rustriva_probe"]
    require({p.name for p in payload} >= {"chrome_elf.dll", "libcef.dll"},
            "runtime DLL missing")
    command([signtool, "verify", "/pa", "/c", root / "signed/catalog.cat",
             *payload, out / "locales/*"], "Windows signed catalog verification")
    print("Stock and control built. Bootstrap hashes and runtime catalog verified.",
          flush=True)
    return exe


def mac_build(root, archive_path):
    # Stage only verified SDK inputs. Keep its CMake packaging, helper names
    # and bundle resources. Both process entry points are repository-owned.
    with tarfile.open(archive_path, "r|bz2") as archive:
        archive.extractall(root, filter="data")
    sdk = root / MAC.name.removesuffix(".tar.bz2")
    sample = sdk / "tests/cefsimple"
    here = Path(__file__).resolve().parent
    shutil.copyfile(here / "control.h", sample / "control.h")
    shutil.copyfile(here / "control_mac.mm", sample / "cefsimple_mac.mm")
    (sample / "process_helper_mac.mm").write_text(
        '#define RUSTRIVA_HELPER\n#include "cefsimple_mac.mm"\n', encoding="ascii")
    cmake = sample / "CMakeLists.txt"
    source = cmake.read_text(encoding="utf-8")
    require(source.count("process_helper_mac.cc") == 1, "unexpected helper target")
    cmake.write_text(source.replace("process_helper_mac.cc", "process_helper_mac.mm"),
                     encoding="utf-8")
    target = root / "build"
    for args in (
        ["cmake", "-S", sdk, "-B", target, "-G", "Xcode", "-DPROJECT_ARCH=arm64",
         "-DCMAKE_OSX_ARCHITECTURES=arm64", "-DUSE_SANDBOX=ON"],
        ["cmake", "--build", target, "--config", "Release", "--target", "cefsimple",
         "--parallel", "3"],
    ):
        result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=1200)
        if result.returncode:
            # Print public build diagnostics only, without local paths.
            errors = [line.replace(str(root), "<trial>") for line in
                      result.stdout.decode("utf-8", "replace").splitlines()
                      if "error:" in line.lower() or "CMake Error" in line or "Undefined symbols" in line]
            print("\n".join(errors[:12]))
            raise ValueError(f"macOS CEF build failed ({result.returncode})")
    app, = target.rglob("cefsimple.app")
    frameworks = app / "Contents/Frameworks"
    framework = frameworks / "Chromium Embedded Framework.framework"
    helpers = sorted(frameworks.glob("cefsimple Helper*.app"))
    require(len(helpers) >= 3, "missing bundled helper apps")
    # Local ad hoc seals only, inside this disposable build. Never sign Edge.
    for bundle in [framework, *helpers, app]:
        command(["/usr/bin/codesign", "--force", "--sign", "-", "--timestamp=none",
                 bundle], f"ad hoc {bundle.name} seal")
        command(["/usr/bin/codesign", "--verify", "--strict", "--arch", "arm64", bundle],
                f"{bundle.name} verification")
    command(["/usr/bin/codesign", "--verify", "--strict", "--deep", "--arch", "arm64",
             app], "macOS nested bundle verification")
    print("Local arm64 bundle and helper seals verified.", flush=True)
    return app / "Contents/MacOS/cefsimple"


def mac_roles(lines, parent):
    roles = Counter()
    for line in lines.splitlines():
        fields = line.strip().split(None, 1)
        if len(fields) != 2 or fields[0] != str(parent):
            continue
        if "/cefsimple Helper" not in fields[1]:
            continue
        words = fields[1].split()
        require(not {"--no-sandbox", "--disable-gpu-sandbox", "--single-process"}.intersection(words),
                "unexpected sandbox or process override")
        for word in words:
            if word in ("--type=gpu-process", "--type=renderer", "--type=utility"):
                roles[word.split("=")[1]] += 1
    return roles


def sample_helpers(pid):
    if sys.platform == "darwin":
        # Select this trial's children before requesting any command lines.
        selected = subprocess.run(["/usr/bin/pgrep", "-P", str(pid)],
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                  timeout=10)
        if selected.returncode == 1:
            return Counter()
        children = selected.stdout.decode("ascii").split()
        require(selected.returncode == 0 and children and all(p.isdigit() for p in children),
                "macOS child enumeration failed")
        output = command(["/bin/ps", "-ww", "-p", ",".join(children), "-o", "ppid=,command="],
                         "macOS helper sample", timeout=10)
        return mac_roles(output.decode("utf-8", "replace"), pid)
    # Only emit role names for this run. Never return command lines or paths.
    script = r"""
    Get-CimInstance Win32_Process -Filter "ParentProcessId=PROBE_PID AND Name='rustriva_probe.exe'" |
      ForEach-Object {
        if ($_.CommandLine -match '--(no-sandbox|disable-gpu-sandbox|single-process)') {exit 1}
        if ($_.CommandLine -match '--type=(gpu-process|renderer|utility)\b') {$Matches[1]}
      }
    """
    output = command(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                      script.replace("PROBE_PID", str(pid))], "helper sample", timeout=10)
    return Counter(output.decode("ascii").split())


def check_run(status, receipt, helpers, *, require_same_window=False):
    require(status == 0, f"control exited with code {status}")
    # Compare exact ordered events from this single run. Never infer a native
    # tab strip from successful command dispatch or two lifecycle callbacks.
    events = (receipt or b"").split(b"\n")
    require(len(events) == 13 and events[4] in (b"same root", b"distinct roots"),
            "missing or wrong completion receipt")
    topology = events[4].decode("ascii")
    require(events == [
        VERSION.encode("ascii"), b"created A", b"ready A", b"created B", events[4],
        b"ready B", b"veto A", b"retained A", b"accept A", b"closed A",
        b"retired A", b"retained B", b"closed B",
    ], "incomplete or inconsistent lifecycle")
    require(all(helpers[role] > 0 for role in ("renderer", "gpu-process", "utility")),
            "incomplete helper sample")
    require(not require_same_window or topology == "same root",
            "native duplicate used distinct top-level windows")
    return topology


def run(exe, root, *, require_same_window=False):
    root.mkdir()
    env = dict(os.environ, RUSTRIVA_CONTROL_ROOT=str(root))
    with subprocess.Popen([exe], cwd=root, env=env, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as child:
        try:
            time.sleep(1)
            helpers = sample_helpers(child.pid)
            if sys.platform == "darwin":
                for _ in range(12):
                    if child.poll() is not None or len(helpers) == 3:
                        break
                    time.sleep(0.25)
                    helpers |= sample_helpers(child.pid)
            status = child.wait(timeout=20)
        finally:
            if child.poll() is None:
                child.kill()
    passed = root / "passed"
    topology = check_run(status, passed.read_bytes() if passed.exists() else None, helpers,
                         require_same_window=require_same_window)
    isolation = "CEF helper sandbox initialized" if sys.platform == "darwin" else "restricted renderers"
    print(f"Chrome style, {isolation}, duplicate URL, close veto and "
          f"independent form state verified. Window topology: {topology}. Helpers {dict(helpers)}")


class Bridge:
    """Keep ordered, bounded IDs inside one trial. Never forward a page or URL."""

    def __init__(self, verifier):
        self.verifier = verifier
        self.history = b""
        self.count = 0
        self.bindings = []
        self.lock = threading.Lock()

    def observe(self, record):
        require(type(record) is dict and set(record) == {"status", "phase", "proof"},
                "invalid observation")
        with self.lock:
            if record["status"] != "inventory":
                if record["status"] == "waiting":
                    require(self.count == 6, "incomplete transfer")
                if record["status"] == "pass":
                    require(self.count == 8, "incomplete recovery")
                return False
            phases = ("duplicate", "duplicate", "gap", "gap", "group", "transfer", "restart", "close")
            require(self.count < len(phases) and record["phase"] == phases[self.count],
                    "unexpected inventory phase")
            proof = record["proof"]
            require(type(proof) is dict and set(proof) == {"rows"}, "invalid inventory")
            rows = proof["rows"]
            require(type(rows) is list and 1 <= len(rows) <= 3 and all(
                type(row) is list and len(row) == 5 and all(
                    type(v) is int and -1 <= v <= 2147483647 for v in row) for row in rows
            ), "invalid inventory rows")
            line = " ".join(str(v) for row in rows for v in row) + "\n"
            prefix = self.history + line.encode("ascii")
            result = subprocess.run([self.verifier], input=prefix, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, timeout=5)
            require(result.returncode == 0 and result.stdout.strip() == str(self.count + 1).encode(),
                    "Rust rejected tab identity or placement")
            for _, tab, *_ in rows:
                if tab not in self.bindings:
                    self.bindings.append(tab)
            self.count += 1
            self.history = prefix
            return True


def created_ids(events, count):
    ids = [e[8:] for e in events if e.startswith(b"created ")]
    require(len(ids) == len(set(ids)) == count and all(
        v.isdigit() and len(v) <= 10 and not v.startswith(b"0") and int(v) <= 2147483647
        for v in ids), "invalid CEF browser IDs")
    return ids


def check_combined(status, receipt, helpers, bindings):
    require(status == 0, f"combined control exited with code {status}")
    require(all(helpers[role] > 0 for role in ("renderer", "gpu-process", "utility")),
            "incomplete combined helper sample")
    events = (receipt or b"").split(b"\n")
    require(len(bindings) == len(set(bindings)) == 3, "missing tab identities")
    popup, a, b, c = created_ids(events, 4)
    # Renderer context callbacks can arrive on either side of the load callback.
    # Distinguish those from the browser's ordered lifecycle.
    require(events.count(b"restricted") == 4, "incomplete renderer observations")
    require([e for e in events if e != b"restricted" and not e.startswith(b"closed ")] == [
        VERSION.encode(), b"created " + popup, b"entry", b"created " + a, b"entry", b"positioned",
        b"page", b"installed", b"armed", b"veto A", b"retained A", b"created " + b,
        b"page", b"same root", b"created " + c, b"page", b"distinct roots",
        b"transfer " + b, b"restart " + b,
    ], "unexpected combined CEF lifecycle")
    closed = [e[7:] for e in events if e.startswith(b"closed ")]
    require(closed[:2] == [popup, b] and sorted(closed[2:]) == sorted([a, c])
            and events.index(b"closed " + b) > events.index(b"restart " + b),
            "unexpected combined retirement")
    # Compare the documented ID equality independently of the physical move.
    # Never use the fixture order as a command routing table.
    return sum(int(native) == tab for native, tab in zip((a, b, c), bindings))


def check_profile(receipt, tab):
    events = receipt.split(b"\n")
    identity, = created_ids(events, 1)
    require(events.count(b"restricted") == 1 and
            [e for e in events if e != b"restricted"] == [
                VERSION.encode(), b"created " + identity, b"entry", b"closed " + identity,
            ], "unexpected CEF profile lifecycle")
    return int(identity) == tab


def combined_trials(exe, root, trials=3, *, require_matching_ids=False):
    here = Path(__file__).resolve().parent
    spec = importlib.util.spec_from_file_location("companion", here.parent / "companion/probe.py")
    companion = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(companion)
    require(companion.VERSION == CHROMIUM, "companion and CEF Chromium pins differ")
    verifier = root / ("bridge.exe" if sys.platform == "win32" else "bridge")
    command(["rustc", "--edition=2021", "-Dwarnings", here / "bridge.rs", "-o", verifier],
            "build inventory verifier")

    class CombinedFixture(companion.Fixture):
        def record(self, record):
            if not self.server.bridge.observe(record):
                super().record(record)

    matched = 0
    for index in range(1, trials + 1):
        directory = root / f"combined-{index}"
        with companion.fixture(directory, CombinedFixture, combined=True) as (server, _, _):
            server.bridge = Bridge(verifier)
            env = dict(os.environ, RUSTRIVA_CONTROL_ROOT=str(directory),
                       RUSTRIVA_CONTROL_RUN=server.run, RUSTRIVA_CONTROL_PORT=str(server.server_port))
            with subprocess.Popen([exe], cwd=directory, env=env, stdin=subprocess.DEVNULL,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as child:
                try:
                    time.sleep(1)
                    helpers = sample_helpers(child.pid)
                    try:
                        proof = companion.consume(server, child)
                    except companion.Failed as error:
                        raise ValueError(f"combined trial {index}: {error}") from None
                    finally:
                        (directory / "finished").touch(exist_ok=False)
                        status = child.wait(timeout=25)
                finally:
                    if child.poll() is None:
                        child.kill()
            equal = check_combined(status, (directory / "passed").read_bytes() if status == 0 else None,
                                   helpers, server.bridge.bindings)
            matched += equal
            print(f"Combined trial {index}: CEF/extension IDs equal {equal}/3, same native root, veto, "
                  f"native transfer, gap, restart, "
                  f"{server.bridge.count} Rust inventories, {proof['before']} + {proof['after']} events, "
                  f"helpers {dict(helpers)}", flush=True)
    try:
        matched += companion.profile_trials(exe, root, trials, check_profile)
    except companion.Failed as error:
        raise ValueError(f"CEF profile trial: {error}") from None
    total = trials * 8
    print(f"CEF/extension tab ID equality: {matched}/{total}", flush=True)
    if matched != total:
        print("BLOCKED: CEF identifiers cannot directly address extension tabs.", flush=True)
        require(not require_matching_ids, "CEF and extension tab IDs differ")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("index", "mac-sdk", "macos", "windows"))
    parser.add_argument("--archives", type=Path, help="Reuse local CEF archives by exact name")
    parser.add_argument("--cmake", default="cmake.exe")
    parser.add_argument("--signtool", default="signtool.exe")
    parser.add_argument("--combined", action="store_true",
                        help="Also test native CEF with the first-party MV3 companion")
    parser.add_argument("--require-matching-ids", action="store_true",
                        help="Fail if any CEF identifier differs from the extension tab ID")
    parser.add_argument("--require-same-window", action="store_true",
                        help="Fail if the native duplicate uses another top-level window")
    args = parser.parse_args()
    require(not args.require_matching_ids or args.combined, "ID checks require --combined")
    require(not args.combined or args.action in ("windows", "macos") and shutil.which("rustc"),
            "combined trials require a native OS and rustc")
    require(not args.require_same_window or args.action in ("windows", "macos"),
            "same-window checks require a native trial")
    if args.action == "macos":
        require(sys.platform == "darwin" and platform.machine() == "arm64",
                "Apple silicon required")
    if args.action == "windows":
        require(sys.platform == "win32" and platform.machine().lower() == "amd64",
                "Windows x64 required")
        require(shutil.which(args.cmake) and shutil.which(args.signtool),
                "CMake and Windows SDK SignTool required")
    with urlopen(CDN + "index.json", timeout=30) as source:
        index = json.load(source)
    for package in (WINDOWS, SIGNED, MAC):
        check_index(index, package)
    print(f"Stable package metadata verified for {VERSION} ABI {SANDBOX_ABI}", flush=True)
    if args.action == "index":
        return
    with tempfile.TemporaryDirectory(prefix="rustriva-eng01-") as directory:
        root = Path(directory).resolve()
        if args.action == "mac-sdk":
            check_mac(acquire(root, args.archives, MAC))
            return
        if args.action == "macos":
            exe = mac_build(root, acquire(root, args.archives, MAC))
        else:
            for package, subdirectory in [(WINDOWS, root), (SIGNED, root / "signed")]:
                extract_windows(acquire(root, args.archives, package), subdirectory)
            exe = build(root, args.cmake, args.signtool)
        for trial in range(3):
            run(exe, root / f"trial-{trial}", require_same_window=args.require_same_window)
        if args.combined:
            combined_trials(exe, root, require_matching_ids=args.require_matching_ids)


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, TypeError, tarfile.TarError, subprocess.SubprocessError) as error:
        sys.exit(f"CEF check stopped ({type(error).__name__})")
    except ValueError as error:
        sys.exit(str(error))
