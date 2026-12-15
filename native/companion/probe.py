"""Exercise the unpacked test companion in a disposable Chromium-based browser profile."""

import argparse
import base64
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import queue
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import zipfile


HERE = Path(__file__).resolve().parent
VERSION = "158.0.8127.108"
PINS = {
    "win64": (215818553, "f1557a0cee38877c606b346e08a67f8704a46c1a30fa8b05955f23dbfcf1c971"),
    "mac-arm64": (200358025, "1f0623966c72612158b19f5fa7f4949863251a0f334aa4db19b67dab3af92796"),
}
CHROMIUM_SNAPSHOT = 1773025
CHROMIUM_GENERATION = 1797343279365179
CHROMIUM_WIN64 = (500199928, "09cde6357604d245b9de09a29ffaf77ad888eb8a22ef89b3f006144bef505787")
PHASES = {"startup", "duplicate", "gap", "group", "transfer", "sleep", "restart", "close",
          "replace", "reload", "verified"}
CHECKS = {"sameWindow", "duplicateUrl", "order", "selection", "oneOmittedMove", "recovered",
          "grouped", "pinned", "transferred", "documentState", "restarted", "retired"}
MAC_APP = "Google Chrome for Testing"


class Failed(Exception):
    """Fixed diagnostic only."""


def require(condition, message):
    if not condition:
        raise Failed(message)


def target():
    if sys.platform == "win32" and platform.machine().lower() == "amd64":
        import winreg
        for hive in (winreg.HKEY_CURRENT_USER, winreg.HKEY_LOCAL_MACHINE):
            for product in ("Google\\Chrome", "Google\\ChromeForTesting", "Chromium"):
                try:
                    with winreg.OpenKey(hive, "Software\\Policies\\" + product) as key:
                        for index in range(winreg.QueryInfoKey(key)[1]):
                            name = winreg.EnumValue(key, index)[0].lower()
                            require(name not in {"userdatadir", "diskcachedir", "roamingprofilelocation",
                                                 "cloudmanagementenrollmenttoken"}, "Managed data path")
                except FileNotFoundError:
                    pass
        return "win64"
    if sys.platform == "darwin" and platform.machine() == "arm64":
        for domain in ("com.google.Chrome.forTesting", "com.google.Chrome", "org.chromium.Chromium"):
            for key in ("UserDataDir", "DiskCacheDir", "RoamingProfileLocation",
                        "CloudManagementEnrollmentToken"):
                result = subprocess.run(["/usr/bin/defaults", "read", domain, key],
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                        check=False, timeout=5)
                require(result.returncode == 1, "Managed data path or unknown preference status")
        return "mac-arm64"
    raise Failed("Expected Windows x64 or macOS arm64")


def acquire(root, build, archive, *, chromium_snapshot=False):
    if chromium_snapshot:
        require(build == "win64", "Chromium snapshot requires Windows x64")
        size, expected = CHROMIUM_WIN64
        url = ("https://storage.googleapis.com/download/storage/v1/b/chromium-browser-snapshots/o/"
               f"Win_x64%2F{CHROMIUM_SNAPSHOT}%2Fchrome-win.zip?alt=media&generation={CHROMIUM_GENERATION}")
    else:
        size, expected = PINS[build]
        url = f"https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{build}/chrome-{build}.zip"
    path = root / "browser.zip"
    checksum = hashlib.sha256()
    with (archive.open("rb") if archive else urllib.request.urlopen(url, timeout=90)) as stream:
        if not archive:
            require(stream.geturl() == url, "Unexpected archive redirect")
        with path.open("xb") as output:
            while block := stream.read(1024 * 1024):
                require(output.tell() + len(block) <= size, "Oversized archive")
                output.write(block)
                checksum.update(block)
    require(path.stat().st_size == size and checksum.hexdigest() == expected, "Archive mismatch")
    if build == "win64":
        with zipfile.ZipFile(path) as package:
            package.extractall(root)
        binary_directory = "chrome-win" if chromium_snapshot else "chrome-win64"
        executable = root / binary_directory / "chrome.exe"
        # Temp directories need not grant the AppContainer read access. Limit
        # inheritance to the disposable binary tree, outside all profile data.
        subprocess.run(["icacls.exe", executable.parent, "/grant",
                        "*S-1-15-2-1:(OI)(CI)(RX)", "*S-1-15-2-2:(OI)(CI)(RX)"],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
    else:
        subprocess.run(["/usr/bin/ditto", "-x", "-k", path, root], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=90)
        executable = root / "chrome-mac-arm64" / (MAC_APP + ".app") / "Contents/MacOS" / MAC_APP
    require(executable.is_file() and executable.resolve().is_relative_to(root), "Missing test binary")
    return executable


def extension_origin(manifest):
    key = base64.b64decode(manifest["key"], validate=True)
    identity = "".join(chr(97 + int(i, 16)) for i in hashlib.sha256(key).hexdigest()[:32])
    return "chrome-extension://" + identity


def validate(record, waiting):
    require(type(record) is dict and set(record) == {"phase", "proof", "status"}, "Bad record")
    phase, proof = record["phase"], record["proof"]
    require(isinstance(phase, str) and phase in PHASES and type(proof) is dict, "Unknown phase")
    if record["status"] == "fail":
        raise Failed("Companion rejected " + phase)
    if not waiting:
        require(record["status"] == "waiting" and phase == "sleep" and not proof, "Missing sleep checkpoint")
        return
    require(record["status"] == "pass" and phase == "verified", "Missing verification")
    require(set(proof) == CHECKS | {"before", "after"}, "Incomplete proof")
    require(all(proof[field] is True for field in CHECKS), "Missing native observation")
    require(all(type(proof[k]) is int and 0 < proof[k] < 256 for k in ("before", "after")),
            "Invalid event count")


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def handle(self):
        try:
            super().handle()
        except ConnectionError:
            # A deliberately interrupted browser can drop a speculative socket.
            # Only a complete, validated report advances the trial.
            pass

    def send(self, code, body=b""):
        self.send_response(code)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def valid_host(self):
        return self.headers.get_all("Host") == [f"127.0.0.1:{self.server.server_port}"]

    def do_GET(self):
        if not self.valid_host():
            self.send(403)
        elif self.path == "/start/" + self.server.run:
            self.send(200, b"<!doctype html><title>Probe</title>")
        elif self.path == "/page":
            self.send(200, b'<!doctype html><title>Same URL</title><input id="sample" autocomplete="off">')
        else:
            self.send(404)

    def do_POST(self):
        if (not self.valid_host() or self.path != "/result/" + self.server.run
                or self.headers.get_all("Origin") != [self.server.extension]
                or self.headers.get_all("Content-Type") != ["application/json"]
                or self.headers.get("Transfer-Encoding") is not None):
            self.send(403)
            return
        try:
            self.connection.settimeout(3)
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 2048:
                raise ValueError()
            self.record(json.loads(self.rfile.read(size)))
        except (ValueError, queue.Full, TimeoutError):
            self.send(400)
            return
        self.send(200)

    def record(self, record):
        self.server.reports.put_nowait(record)


def consume(server, process):
    for waiting in (False, True):
        limit = time.monotonic() + (80 if waiting else 30)
        while True:
            require(time.monotonic() < limit, "Worker wake timeout" if waiting else "Startup timeout")
            try:
                record = server.reports.get(timeout=0.25)
            except queue.Empty:
                require(process.poll() is None, "Browser exited before proof")
                continue
            validate(record, waiting)
            if waiting:
                return record["proof"]
            print("  Ordered duplicates, gap, group and transfer passed. Waiting for MV3 idle.", flush=True)
            break


@contextmanager
def fixture(directory, handler=Fixture, *, combined=False):
    extension = directory / "companion"
    extension.mkdir(parents=True)
    manifest = json.loads((HERE / "manifest.json").read_text(encoding="utf-8"))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        server.run = secrets.token_hex(16)
        server.reports = queue.Queue(maxsize=3)
        server.extension = extension_origin(manifest)
        origin = f"http://127.0.0.1:{server.server_port}"
        (extension / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        (extension / "worker.js").write_bytes((HERE / "worker.js").read_bytes())
        if combined:
            (extension / "challenge.js").write_bytes((HERE / "challenge.js").read_bytes())
        (extension / "config.js").write_text(
            f"const origin = {json.dumps(origin)}, run = {json.dumps(server.run)};\n"
            f"const cefProbe = {json.dumps(combined)};\n", encoding="utf-8")
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server, origin, extension
        finally:
            server.shutdown()
            thread.join(timeout=3)


def chrome_args(executable, directory, origin, run):
    profile, extension = directory / "profile", directory / "companion"
    return [executable, "--headless=new", "--no-first-run", "--no-default-browser-check",
            "--disable-background-networking", "--disable-component-update", "--disable-sync",
            "--disable-background-mode", f"--user-data-dir={profile}", f"--disk-cache-dir={directory / 'cache'}",
            f"--disable-extensions-except={extension}", f"--load-extension={extension}",
            origin + "/start/" + run]


def trial(executable, root, index):
    directory = root / f"trial-{index}"
    with fixture(directory) as (server, origin, _):
        (directory / "profile").mkdir()
        args = chrome_args(executable, directory, origin, server.run)
        with subprocess.Popen(args, cwd=directory, stdin=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as process:
            try:
                proof = consume(server, process)
            finally:
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.terminate()
                    process.wait(timeout=10)
    print(f"PASS trial {index}: {proof['before']} events before restart, {proof['after']} after", flush=True)


VERSIONS = {"seed": "0.1.0", "update": "0.1.1", "restricted": "0.1.1", "interrupt": "0.1.2",
            "recover": "0.1.2", "reopen": "0.1.0"}
FAILURES = ("metadata", "inventory", "storage", "document", "alarms", "receipt", "close")


def close_profile(child, *, mac_chrome):
    # On macOS closing the final window can leave the application running.
    # Only request shutdown of the specific Chrome child after its receipt.
    # The separate interruption trial uses kill() and requires a nonzero exit.
    try:
        status = child.wait(timeout=2 if mac_chrome else 20)
    except subprocess.TimeoutExpired:
        if not mac_chrome:
            raise
        child.terminate()
        status = child.wait(timeout=15)
        print(f"  macOS Chrome shutdown requested after receipt, exit {status}", flush=True)
    require(status == 0, "Profile close failed")


def validate_profile(record, launch, version, *, lifecycle=False):
    require(type(record) is dict, "Invalid profile record")
    if "failed" in record:
        require(record["failed"] in FAILURES, "Unknown profile failure")
        raise Failed("Profile check failed at " + record["failed"])
    if lifecycle:
        record = record.copy()
        alarm = record.pop("alarm", None)
        enabled = launch not in ("update", "restricted")
        require(type(alarm) is dict and set(alarm) == {"declared", "granted", "operation"}
                and alarm["declared"] is enabled and alarm["granted"] is enabled
                and alarm["operation"] == ("created-cleared" if enabled else "unavailable"),
                "Alarm permission mismatch")
    require(set(record) == {"launch", "version", "tab", "document"} and
            record["launch"] == launch and record["version"] == version and
            type(record["tab"]) is int and 0 <= record["tab"] <= 2147483647 and
            isinstance(record["document"], str) and
            re.fullmatch(r"[0-9A-F]{32}", record["document"]),
            "Invalid profile observation")
    return record["tab"], record["document"]


class ProfileFixture(Fixture):
    def do_GET(self):
        if self.valid_host() and self.path == "/start/" + self.server.run:
            received = self.headers.get_all("Cookie", [])
            if received != self.server.cookies or self.server.loaded:
                self.server.reports.put_nowait(Failed("Unexpected cookie or duplicate load"))
                self.send(403)
                return
            self.server.loaded = True
        super().do_GET()

    def record(self, record):
        server = self.server
        try:
            require(server.loaded, "Missing profile load")
            if server.binding and record == {"challenge": server.launch}:
                server.binding.request()
                return
            nonce = record.pop("nonce", None) if server.binding and type(record) is dict else None
            pair = validate_profile(record, server.launch, VERSIONS[server.launch],
                                    lifecycle=server.lifecycle)
            if server.binding:
                server.binding.verify([[pair[0], pair[1], nonce]], {pair[0]: 0})
            server.reports.put_nowait(pair)
        except ValueError:
            server.reports.put_nowait(Failed("Profile binding rejected"))
            raise
        except Failed as error:
            server.reports.put_nowait(error)
            raise ValueError() from None


def publish_version(directory, version, *, withdraw_alarms=False):
    manifest = json.loads((HERE / "manifest.json").read_text(encoding="utf-8"))
    manifest["version"] = version
    if withdraw_alarms:
        manifest["permissions"].remove("alarms")
    path = directory / "companion/manifest.json"
    staged = path.with_suffix(".new")
    staged.write_text(json.dumps(manifest), encoding="utf-8")
    staged.replace(path)


def profile_launch(executable, directory, server, origin, launch, marker, reopen, stages,
                   scope, cef_check):
    server.launch = launch
    server.run = stages[launch]
    server.loaded = False
    server.cookies = [] if launch == "seed" else ["owner=" + marker]
    script = directory / "companion"
    if launch == "seed":
        script.mkdir(parents=True, exist_ok=True)
        (script / "worker.js").write_bytes((HERE / "profile.js").read_bytes())
        if cef_check:
            (script / "challenge.js").write_bytes((HERE / "challenge.js").read_bytes())
        config = dict(origin=origin, identity=server.extension.split("//")[1], testAlarms=server.lifecycle,
                      marker=marker, stages={v: k for k, v in stages.items()}, cefProbe=bool(cef_check))
        (script / "config.js").write_text(
            "".join(f"const {name} = {json.dumps(value)};\n" for name, value in config.items()),
            encoding="utf-8")
    if launch in ("seed", "update", "interrupt"):
        publish_version(directory, VERSIONS[launch], withdraw_alarms=server.lifecycle and launch == "update")
    env = os.environ.copy()
    server.binding = cef_check(directory, server.run, scope) if cef_check else None
    if cef_check:
        env.pop("RUSTRIVA_CONTROL_REOPEN", None)
        if launch != "seed":
            env["RUSTRIVA_CONTROL_REOPEN"] = reopen
            (directory / "finished").unlink(missing_ok=True)
            (directory / "passed").unlink(missing_ok=True)
        env.update(RUSTRIVA_CONTROL_ROOT=str(directory), RUSTRIVA_CONTROL_RUN=server.run,
                   RUSTRIVA_CONTROL_SCOPE=scope,
                   RUSTRIVA_CONTROL_PORT=str(server.server_port))
        args = [executable]
    else:
        args = chrome_args(executable, directory, origin, server.run)
    with subprocess.Popen(args, cwd=directory, env=env, stdin=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as child:
        matched = False
        try:
            try:
                observed = server.reports.get(timeout=30)
            except queue.Empty:
                raise Failed("Profile timeout during " + launch) from None
            if isinstance(observed, Failed):
                raise Failed(f"{launch}: {observed}")
            require(child.poll() is None or not cef_check and launch != "interrupt", "Early exit")
            if launch == "interrupt":
                child.kill()
                require(child.wait(timeout=15) != 0, "Missing browser interruption")
            else:
                if cef_check:
                    (directory / "finished").touch(exist_ok=False)
                close_profile(child, mac_chrome=sys.platform == "darwin" and not cef_check)
                if cef_check:
                    matched = server.binding.check_exit((directory / "passed").read_bytes(), observed[0])
                    if launch == "seed":
                        (directory / "state" / reopen).touch(exist_ok=False)
            require(server.reports.empty(), "Unexpected profile reports")
            return observed[1], matched
        finally:
            if child.poll() is None:
                child.kill()


def profile_trials(executable, root, trials, cef_check=None, *, lifecycle=False):
    require(not (lifecycle and cef_check), "Use the standalone lifecycle control")
    sequence = [("A", "seed"), ("B", "seed"), ("A", "update")]
    if lifecycle:
        sequence.append(("A", "restricted"))
    sequence.extend([("A", "interrupt"), ("A", "recover"), ("B", "reopen")])
    total = 0
    for index in range(1, trials + 1):
        base = root / f"profiles-{index}"
        with fixture(base / "A", ProfileFixture, combined=bool(cef_check)) as (server, origin, _):
            server.lifecycle = lifecycle
            profiles = {key: (secrets.token_hex(16), secrets.token_hex(16),
                              {stage: secrets.token_hex(16) for owner, stage in sequence if owner == key},
                              secrets.token_hex(16)) for key in "AB"}
            documents = set()
            matched = 0
            for key, launch in sequence:
                document, equal = profile_launch(executable, base / key, server, origin, launch,
                                                 *profiles[key], cef_check)
                require(document not in documents, "Stale profile document")
                documents.add(document)
                matched += equal
        total += matched
        if lifecycle:
            print(f"PASS lifecycle trial {index}: two roots, seven documents, five alarm controls, "
                  "permission absent across two launches, restored across interruption", flush=True)
            continue
        comparison = f", CEF/extension IDs equal {matched}/5, six challenge proofs" if cef_check else ""
        print(f"PASS profile trial {index}: two roots, two unpacked version changes, "
              f"clean reopen, interrupted process recovery, six documents{comparison}", flush=True)
    return total


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trials", type=int, choices=range(1, 6), default=3)
    parser.add_argument("--archive", type=Path, help="Local copy of the selected official ZIP")
    parser.add_argument("--chromium-snapshot", action="store_true",
                        help="Use the pinned official unbranded Chromium snapshot on Windows x64")
    parser.add_argument("--lifecycle-only", action="store_true",
                        help="Exercise MV3 permission withdrawal and restoration across version changes")
    args = parser.parse_args()
    build = target()
    with tempfile.TemporaryDirectory(prefix="rustriva-companion-") as work:
        root = Path(work).resolve()
        executable = acquire(root, build, args.archive, chromium_snapshot=args.chromium_snapshot)
        if args.chromium_snapshot:
            print(f"Chromium snapshot {CHROMIUM_SNAPSHOT} {build}, archive verified", flush=True)
        else:
            print(f"Chrome for Testing {VERSION} {build}, archive verified", flush=True)
        if not args.lifecycle_only:
            for index in range(1, args.trials + 1):
                trial(executable, root, index)
        profile_trials(executable, root, args.trials, lifecycle=args.lifecycle_only)
    print("PASS: disposable profiles removed")


if __name__ == "__main__":
    try:
        main()
    except Failed as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, ValueError, subprocess.SubprocessError, zipfile.BadZipFile) as error:
        sys.exit("FAIL: browser harness error (" + type(error).__name__ + ")")
