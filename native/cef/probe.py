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
import re
import secrets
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
        return self.name_for(VERSION)

    def name_for(self, version):
        suffix = ".tar.bz2" if self.kind == "standard" else "_signed.tar.xz"
        return f"cef_binary_{version}_{self.target}{suffix}"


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


def upgrade_window(index):
    """Metadata only. Never feed an unpinned package to acquire or build."""
    available = []
    for package in (WINDOWS, SIGNED, MAC):
        builds = set()
        seen = set()
        for row in index[package.target]["versions"]:
            if row["channel"] != "stable" or row.get("sandbox_compat") != SANDBOX_ABI:
                continue
            chromium, version = row["chromium_version"], row["cef_version"]
            require(re.fullmatch(r"[0-9]+(?:\.[0-9]+){3}", chromium)
                    and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+\+g[0-9a-f]+\+chromium-"
                                     + re.escape(chromium), version), "invalid version tuple")
            require(version not in seen, "duplicate upgrade tuple")
            seen.add(version)
            files = [entry for entry in row["files"] if entry["type"] == package.kind]
            if not files:
                continue
            require(len(files) == 1, "ambiguous upgrade package")
            entry = files[0]
            require(entry["name"] == package.name_for(version) and type(entry["size"]) is int
                    and entry["size"] > 0 and re.fullmatch("[0-9a-f]{40}", entry["sha1"]),
                    "invalid upgrade package metadata")
            builds.add((tuple(map(int, chromium.split("."))), version))
        available.append(builds)
    return sorted(set.intersection(*available))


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


@dataclass(frozen=True, repr=False)
class Binding:
    profile: str
    launch: str
    native: int
    tab: int
    generation: int
    document: str


class Challenges:
    """One harness-owned profile root and random launch scope. No page supplies native IDs."""

    def __init__(self, directory, launch, profile):
        require(all(re.fullmatch("[0-9a-f]{32}", item) for item in (profile, launch)),
                "invalid profile or launch")
        self.directory = directory
        self.launch = launch
        self.profile = profile
        self.round = 0
        self.pending = None
        self.live = {}
        self.windows = {}
        self.retired = set()
        self.used = set()
        self.documents = set()

    def request(self):
        require(self.pending is None and self.round < len(PHASES), "duplicate challenge")
        sample = f"{self.launch}-{self.round + 1}"
        require(not (self.directory / (sample + ".native")).exists(), "old native sample")
        (self.directory / (sample + ".request")).touch(exist_ok=False)
        self.pending = sample

    def admit_close(self, target):
        require(self.live.get(target.tab) == target, "stale close")
        return {key: value for key, value in self.live.items() if key != target.tab}

    def verify(self, claims, windows, *, close=None, reload=None):
        # Consume the request even on rejection. No retry with partial answers.
        sample, self.pending = self.pending, None
        require(sample is not None, "unsolicited proof")
        path = self.directory / (sample + ".native")
        require(path.is_file() and path.stat().st_size <= 512, "missing native sample")
        with path.open("rb") as stream:
            lines = stream.read(513).split(b"\n")
        path.unlink()
        require(1 <= len(windows) <= 3 and type(claims) is list and
                len(lines) - 1 == len(claims) == len(windows) and
                lines[0] == f"{self.profile} {sample}".encode(), "wrong scope or incomplete proof")
        answers = {}
        for line in lines[1:]:
            match = re.fullmatch(rb"([1-9]\d{0,9}) ([1-9]\d{0,2}) ([1-9]\d{0,9}) ([a-f0-9]{32})", line)
            require(match, "invalid native sample")
            native, generation, root = map(int, match.groups()[:3])
            nonce = match[4].decode()
            require(max(native, root) <= 2147483647 and nonce not in self.used and
                    nonce not in answers, "ambiguous or replayed native challenge")
            answers[nonce] = (native, generation, root)
        self.used.update(answers)
        current, roots = {}, {}
        for claim in claims:
            require(type(claim) is list and len(claim) == 3, "invalid challenge response")
            tab, doc, nonce = claim
            require(type(tab) is int and 0 <= tab <= 2147483647 and tab in windows and tab not in current and
                    isinstance(doc, str) and re.fullmatch("[0-9A-F]{32}", doc) and
                    isinstance(nonce, str) and nonce in answers, "unmatched challenge")
            native, generation, root = answers.pop(nonce)
            current[tab] = Binding(self.profile, self.launch, native, tab, generation, doc)
            require(roots.setdefault(windows[tab], root) == root, "split native root")
        natives = {item.native for item in current.values()}
        docs = {item.document for item in current.values()}
        require(len(natives) == len(docs) == len(current) and
                len(set(roots.values())) == len(roots) and self.windows.items() <= roots.items(),
                "ambiguous or replaced native root or object")
        expected = self.admit_close(close) if close else self.live
        require(expected.keys() <= current.keys() and
                (reload is None or reload in expected), "missing live binding")
        retired = self.retired | ({close} if close else set())
        for tab, value in current.items():
            before = expected.get(tab)
            if before is None:
                require(value.document not in self.documents and all(
                    old.native != value.native and old.tab != tab for old in retired),
                    "retired native, tab or document")
            elif tab == reload:
                require(value.native == before.native and value.generation == before.generation + 1
                        and value.document not in self.documents, "stale replacement document")
            else:
                require(before == value, "rebound live tab")
        self.live, self.retired = current, retired
        self.windows = roots
        self.documents.update(docs)
        self.round += 1

    def check_exit(self, receipt, tab):
        require(self.round == 1 and set(self.live) == {tab}, "missing profile association")
        return check_profile(receipt, tab, self.live[tab].native)


PHASES = ("duplicate", "duplicate", "gap", "gap", "group", "transfer", "transfer",
          "restart", "close", "replace", "reload")


class Bridge:
    """Keep ordered, bounded IDs inside one trial. Never forward a page or URL."""

    def __init__(self, verifier, challenges):
        self.verifier = verifier
        self.challenges = challenges
        self.history = b""
        self.count = 0
        self.original = self.copy = self.replacement = None
        self.reordered = False
        self.worker = None
        self.sleeping = False
        self.lock = threading.Lock()

    def observe(self, record):
        require(type(record) is dict and set(record) == {"status", "phase", "proof"},
                "invalid observation")
        with self.lock:
            if record["status"] == "reorder":
                require(self.count == 2 and not self.reordered and record["phase"] == "gap"
                        and record["proof"] == {}, "unexpected reorder")
                (self.challenges.directory / "reorder").touch(exist_ok=False)
                self.reordered = True
                return True
            if record["status"] not in ("challenge", "inventory"):
                if record["status"] == "waiting":
                    require(self.count == 7 and not self.sleeping, "incomplete transfer")
                    self.sleeping = True
                if record["status"] == "pass":
                    require(self.count == len(PHASES) and self.reordered, "incomplete recovery")
                return False
            require(self.count < len(PHASES) and record["phase"] == PHASES[self.count],
                    "unexpected inventory phase")
            proof = record["proof"]
            require(type(proof) is dict and isinstance(proof.get("worker"), str)
                    and re.fullmatch("[0-9a-f]{32}", proof["worker"]), "invalid worker epoch")
            if record["status"] == "challenge":
                require(set(proof) == {"worker"}, "unexpected challenge input")
                if record["phase"] == "restart":
                    require(self.sleeping and proof["worker"] != self.worker, "worker did not restart")
                else:
                    require(self.worker in (None, proof["worker"]), "wrong worker")
                self.challenges.request()
                self.worker = proof["worker"]
                self.sleeping = False
                return True
            require(set(proof) == {"rows", "claims", "worker"} and self.worker == proof["worker"]
                    and self.challenges.pending is not None, "invalid inventory")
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
            windows = {tab: window for window, tab, *_ in rows}
            require(len(windows) == len(rows), "duplicate tab")
            previous = set(self.challenges.live)
            self.challenges.verify(proof["claims"], windows,
                                   close=self.copy if record["phase"] == "close" else None,
                                   reload=self.replacement.tab if record["phase"] == "reload" else None)
            live = self.challenges.live
            if self.count in (0, 1, 9):
                # The bijection already exists here. Identify the subject of
                # each fixture action by set difference, independent of order.
                new, = set(live) - previous
                if self.count == 0:
                    self.original = live[new]
                elif self.count == 1:
                    self.copy = live[new]
                else:
                    self.replacement = live[new]
                    # Replay B's close after D has occupied the same strip position.
                    try:
                        self.challenges.admit_close(self.copy)
                    except ValueError:
                        pass
                    else:
                        raise ValueError("late close still routable")
            self.count += 1
            self.history = prefix
            return True


def created_ids(events, count):
    ids = [e[8:] for e in events if e.startswith(b"created ")]
    require(len(ids) == len(set(ids)) == count and all(
        v.isdigit() and len(v) <= 10 and not v.startswith(b"0") and int(v) <= 2147483647
        for v in ids), "invalid CEF browser IDs")
    return ids


def check_combined(status, receipt, helpers, bridge):
    require(status == 0, f"combined control exited with code {status}")
    require(all(helpers[role] > 0 for role in ("renderer", "gpu-process", "utility")),
            "incomplete combined helper sample")
    events = (receipt or b"").split(b"\n")
    session = bridge.challenges
    require(session.round == len(PHASES) and len(session.live) == 3 and session.retired == {bridge.copy},
            "incomplete challenge history")
    bindings = set(session.live.values()) | session.retired
    native_ids = {str(binding.native).encode() for binding in bindings}
    created = set(created_ids(events, 5))
    require(len(native_ids) == 4 and native_ids < created, "unknown native lifetime")
    popup, = created - native_ids
    a = str(bridge.original.native).encode()
    b = str(bridge.copy.native).encode()
    # Renderer context callbacks can arrive on either side of the load callback.
    # Distinguish those from the browser's ordered lifecycle.
    require(events.count(b"restricted") == 5, "incomplete renderer observations")
    require([e for e in events if e != b"restricted" and not e.startswith((b"closed ", b"created "))] == [
        VERSION.encode(), b"entry", b"entry", b"page", b"installed", b"armed",
        b"veto " + a, b"retained A", b"sample 1", b"page", b"sample 2", b"reorder " + a,
        b"sample 3", b"sample 4", b"sample 5", b"page", b"sample 6", b"sample 7",
        b"sample 8", b"sample 9", b"page", b"sample 10", b"page", b"sample 11",
    ], "unexpected combined CEF lifecycle")
    closed = [e[7:] for e in events if e.startswith(b"closed ")]
    require(len(closed) == 5 and set(closed) == created and closed[:2] == [popup, b]
            and events.index(b"closed " + popup) < events.index(b"sample 1")
            and events.index(b"sample 8") < events.index(b"closed " + b) < events.index(b"sample 9")
            and all(events.index(b"closed " + ident) > events.index(b"sample 11")
                    for ident in closed[2:]),
            "unexpected combined retirement")
    return sum(item.native == item.tab for item in bindings)


def check_profile(receipt, tab, native):
    events = receipt.split(b"\n")
    identity, = created_ids(events, 1)
    require(int(identity) == native and events.count(b"restricted") == 1 and
            [e for e in events if e != b"restricted"] == [
                VERSION.encode(), b"created " + identity, b"entry", b"sample 1", b"closed " + identity,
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
            session = Challenges(directory, server.run, secrets.token_hex(16))
            server.bridge = Bridge(verifier, session)
            env = dict(os.environ, RUSTRIVA_CONTROL_ROOT=str(directory),
                       RUSTRIVA_CONTROL_SCOPE=session.profile,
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
                                   helpers, server.bridge)
            matched += equal
            print(f"Combined trial {index}: CEF/extension IDs equal {equal}/4, same native root, veto, "
                  f"native reorder, transfer, gap, restart, replacement, reload, four verified bindings, "
                  f"{server.bridge.count} Rust inventories, {proof['before']} + {proof['after']} events, "
                  f"helpers {dict(helpers)}", flush=True)
    try:
        matched += companion.profile_trials(exe, root, trials, Challenges)
    except companion.Failed as error:
        raise ValueError(f"CEF profile trial: {error}") from None
    total = trials * 9
    print(f"CEF/extension tab ID equality: {matched}/{total}", flush=True)
    if matched != total:
        print("BLOCKED: CEF identifiers cannot directly address extension tabs.", flush=True)
        require(not require_matching_ids, "CEF and extension tab IDs differ")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("index", "upgrade-index", "mac-sdk", "macos", "windows"))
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
    if args.action == "upgrade-index":
        pin = tuple(map(int, CHROMIUM.split(".")))
        builds = upgrade_window(index)
        for _, version in builds:
            print(f"Paired stable metadata: {version}")
        newer = {chromium for chromium, _ in builds if chromium > pin}
        print(f"Newer paired Chromium versions at this sandbox ABI: {len(newer)}. No SDK downloaded.")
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
