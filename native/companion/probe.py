"""ENG-02. Exercise the test companion with a disposable Chrome for Testing profile."""

import argparse
import base64
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import platform
import queue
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
PHASES = {"startup", "duplicate", "gap", "group", "transfer", "sleep", "restart", "close", "verified"}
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


def acquire(root, build, archive):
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
        executable = root / "chrome-win64/chrome.exe"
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


def trial(executable, root, index):
    directory = root / f"trial-{index}"
    with fixture(directory) as (server, origin, extension):
        profile = directory / "profile"
        profile.mkdir()
        args = [executable, "--headless=new", "--no-first-run", "--no-default-browser-check",
                "--disable-background-networking", "--disable-component-update", "--disable-sync",
                "--disable-background-mode", f"--user-data-dir={profile}", f"--disk-cache-dir={directory / 'cache'}",
                f"--disable-extensions-except={extension}", f"--load-extension={extension}",
                origin + "/start/" + server.run]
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trials", type=int, choices=range(1, 6), default=3)
    parser.add_argument("--archive", type=Path, help="Local copy of the exact official ZIP")
    args = parser.parse_args()
    build = target()
    with tempfile.TemporaryDirectory(prefix="rustriva-companion-") as work:
        root = Path(work).resolve()
        executable = acquire(root, build, args.archive)
        print(f"Chrome for Testing {VERSION} {build}, archive verified", flush=True)
        for index in range(1, args.trials + 1):
            trial(executable, root, index)
    print("PASS: disposable profiles removed")


if __name__ == "__main__":
    try:
        main()
    except Failed as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, ValueError, subprocess.SubprocessError, zipfile.BadZipFile) as error:
        sys.exit("FAIL: browser harness error (" + type(error).__name__ + ")")
