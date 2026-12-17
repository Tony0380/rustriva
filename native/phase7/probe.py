"""Build and run the standalone Phase 7 Wry capability control."""

import argparse
from collections import Counter
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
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
import threading
import time
import tomllib
import uuid


HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
BUILD_TARGETS = {"Windows": "x86_64-pc-windows-msvc", "Darwin": "aarch64-apple-darwin"}
ATTACHMENT = b"Rustriva synthetic attachment\n"
PAYLOAD = b"Rustriva offline fixture\n"
MANIFEST = {
    "name": "Rustriva offline fixture", "short_name": "Offline fixture",
    "id": "./index", "start_url": "./index", "scope": "./", "display": "standalone",
}
PAGE = b"""<!doctype html>
<meta charset="utf-8">
<title>Rustriva engine fixture</title>
<link rel="manifest" href="app.webmanifest">
<script src="fixture.js" defer></script>
"""


def pdf_fixture():
    stream = b"BT /F1 14 Tf 12 60 Td (Rustriva fixture) Tj ET\n"
    objects = (
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 100] "
        b"/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"endstream",
    )
    pdf = bytearray(b"%PDF-1.4\n")
    offsets = []
    for index, obj in enumerate(objects, 1):
        offsets.append(len(pdf))
        pdf += b"%d 0 obj\n" % index + obj + b"\nendobj\n"
    xref = len(pdf)
    pdf += b"xref\n0 6\n0000000000 65535 f \n"
    for offset in offsets:
        pdf += b"%010d 00000 n \n" % offset
    pdf += b"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % xref
    return bytes(pdf)


class Fixture(ThreadingHTTPServer):
    daemon_threads = False

    def __init__(self):
        self.nonce = uuid.uuid4().hex
        self.lock = threading.Lock()
        self.counts = Counter()
        self.offline = False
        self.routes = {
            "index": ("text/html", PAGE),
            "fixture.js": ("text/javascript", (HERE / "fixture.js").read_bytes()),
            "worker.js": ("text/javascript", (HERE / "worker.js").read_bytes()),
            "app.webmanifest": ("application/manifest+json", json.dumps(MANIFEST).encode()),
            "cached.txt": ("text/plain", PAYLOAD),
            "document.pdf": ("application/pdf", pdf_fixture()),
            "deny": ("application/octet-stream", ATTACHMENT),
            "allow": ("application/octet-stream", ATTACHMENT),
        }
        super().__init__(("127.0.0.1", 0), Handler)


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        self.request.settimeout(4)
        super().setup()

    def log_message(self, *_):
        pass

    def do_GET(self):
        prefix = f"/{self.server.nonce}/"
        route = self.path.removeprefix(prefix) if self.path.startswith(prefix) else ""
        if self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}":
            self.reply(403)
            return
        if route == "simulate-origin-failure":
            with self.server.lock:
                self.server.offline = True
                self.server.counts[route] += 1
            self.reply(204)
            return
        if route in {"cached.txt", "cached.txt?network"}:
            with self.server.lock:
                offline = self.server.offline
                stage = "unavailable" if offline else "available"
                self.server.counts[f"{route}/{stage}"] += 1
            if offline:
                self.reply(503)
                return
        elif route in self.server.routes:
            with self.server.lock:
                self.server.counts[route] += 1
        kind, body = self.server.routes.get(route, ("text/plain", b""))
        self.reply(200 if route in self.server.routes else 404, kind, body, route)

    def reply(self, status, kind="text/plain", body=b"", route=""):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Content-Security-Policy",
                         "default-src 'none'; script-src 'self'; connect-src 'self'; "
                         "worker-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'")
        self.send_header("Permissions-Policy", "camera=(), microphone=(), display-capture=()")
        if route in {"allow", "deny"}:
            # Unique, inert names even before Wry redirects or cancels the destination.
            self.send_header("Content-Disposition",
                             f'attachment; filename="rustriva-{self.server.nonce}-{route}.txt"')
        elif route == "document.pdf":
            self.send_header("Content-Disposition", "inline")
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass


def packages(lock_path):
    entries = tomllib.loads(lock_path.read_text(encoding="utf-8"))["package"]
    return {(entry["name"], entry["version"], entry.get("source"), entry.get("checksum"))
            for entry in entries}


def build(scratch, target):
    lock = REPO / "Cargo.lock"
    original = packages(lock)

    def pin(name):
        versions = [version for package, version, source, _ in original if package == name and source]
        if len(versions) != 1:
            raise RuntimeError(f"Expected one locked version for {name}.")
        return f"={versions[0]}"

    def quoted(value):
        return json.dumps(str(value), ensure_ascii=False)

    manifest = f"""
[package]
name = "rustriva-phase7-probe"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
serde_json = {quoted(pin("serde_json"))}
tao = {{ version = {quoted(pin("tao"))}, default-features = false, features = ["rwh_06"] }}
wry = {{ version = {quoted(pin("wry"))}, default-features = false }}

[target.'cfg(windows)'.dependencies]
windows = {{ version = {quoted(pin("windows"))}, features = ["Win32_Foundation"] }}
webview2-com = {quoted(pin("webview2-com"))}
rustriva-webview2-filter = {{ path = {quoted(REPO / "crates/webview2-filter")} }}

[target.'cfg(target_os = "macos")'.dependencies]
rustriva-webkit-filter = {{ path = {quoted(REPO / "crates/webkit-filter")} }}
"""
    (scratch / "Cargo.toml").write_text(manifest, encoding="utf-8")
    (scratch / "src").mkdir()
    for filename in ("main.rs", "windows.rs"):
        shutil.copyfile(HERE / filename, scratch / "src" / filename)
    probe_lock = scratch / "Cargo.lock"
    shutil.copyfile(lock, probe_lock)
    subprocess.run(["cargo", "metadata", "--offline", "--format-version", "1",
                    "--filter-platform", target], cwd=scratch, check=True, stdout=subprocess.DEVNULL)
    probe_packages = packages(probe_lock)
    if any(entry[2] and entry not in original for entry in probe_packages):
        raise RuntimeError("Probe dependencies diverged from the workspace lockfile.")
    subprocess.run(["cargo", "build", "--offline", "--locked", "--target", target,
                    "--target-dir", str(scratch / "target")], cwd=scratch, check=True)
    exe = "rustriva-phase7-probe.exe" if os.name == "nt" else "rustriva-phase7-probe"
    return scratch / "target" / target / "debug" / exe


def native_platform():
    system, machine = platform.system(), platform.machine().lower()
    if (system, machine) not in {("Windows", "amd64"), ("Windows", "x86_64"), ("Darwin", "arm64")}:
        raise RuntimeError("The probe requires Windows x64 or Apple silicon macOS.")
    if system == "Darwin" and int(platform.mac_ver()[0].split(".")[0]) < 14:
        raise RuntimeError("The probe requires macOS 14 or later.")
    if system == "Windows":
        import winreg

        if any(name.upper().startswith("WEBVIEW2_") for name in os.environ):
            raise RuntimeError("An active WebView2 environment override prevents an isolated launch.")
        for root in (winreg.HKEY_CURRENT_USER, winreg.HKEY_LOCAL_MACHINE):
            for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
                for key in (r"Software\Policies\Microsoft\Edge\WebView2",
                            r"Software\Policies\Microsoft\EmbeddedBrowserWebView\LoaderOverride"):
                    try:
                        with winreg.OpenKey(root, key, access=winreg.KEY_READ | view) as config:
                            subkeys, values, _ = winreg.QueryInfoKey(config)
                    except FileNotFoundError:
                        continue
                    if subkeys or values:
                        raise RuntimeError("An active WebView2 loader policy prevents an isolated launch.")
    return BUILD_TARGETS[system]


def run(binary, scratch, target):
    with Fixture() as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            finished = subprocess.run([str(binary), str(server.server_port), server.nonce, str(scratch)],
                                      cwd=scratch, capture_output=True, text=True, timeout=90)
        finally:
            server.shutdown()
            thread.join()
        if finished.returncode:
            stage = re.search(r"Phase seven probe failed at [\w ]+\.", finished.stderr)
            raise RuntimeError(stage[0] if stage else f"Native probe exit {finished.returncode}.")
    report = json.loads(finished.stdout)
    counts = dict(server.counts)
    report.update(target=target, os_version=platform.mac_ver()[0] or platform.version(),
                  executable_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  lock_sha256=hashlib.sha256((REPO / "Cargo.lock").read_bytes()).hexdigest(),
                  requests=counts)
    print(json.dumps(report, indent=2, sort_keys=True))

    mandatory = ("secure_context", "manifest", "canvas_2d")
    capabilities = ("worker", "webgl", "offline_audio", "rtc_track_stop")
    page = report["page"]
    native = report["native"]
    windows_checks = (native.get("devtools_disabled_enabled_disabled") is True
                      and native.get("pdf_toolbar_readback") is True
                      and native.get("permission_store_camera_microphone_deny_reset") == [0, 2, 0])
    host_checks = windows_checks if os.name == "nt" else native.get("devtools_disabled") is True
    if (not host_checks or report["download_matches"] is not True or report["pdf_navigation"] is not True
            or any(page.get(key) != "passed" for key in mandatory)
            or any(page.get(key) not in {"passed", "unavailable"} for key in capabilities)
            or any(counts.get(route) != 1 for route in ("index", "deny", "allow"))
            or counts.get("document.pdf", 0) < 1 or counts.get("app.webmanifest", 0) < 1):
        raise RuntimeError("The capability receipt did not match the fixture expectations.")
    if page["worker"] == "passed":
        expected = {"worker.js": 1, "cached.txt/available": 1,
                    "simulate-origin-failure": 1, "cached.txt?network/unavailable": 1}
        if any(counts.get(route) != count for route, count in expected.items()) \
                or counts.get("cached.txt/unavailable", 0):
            raise RuntimeError("Worker response was not independently confirmed by the listener.")


class ScratchCleanupError(RuntimeError):
    """A fixed error category with no operating-system path or message."""


def scratch_relative(scratch, path):
    try:
        relative = Path(path).relative_to(scratch)
    except (TypeError, ValueError):
        return None
    return relative if ".." not in relative.parts else None


def scratch_cleanup_error(scratch, error):
    relative = scratch_relative(scratch, error.filename)
    scope = "unknown"
    if relative is not None:
        first, *rest = relative.parts or (None,)
        if first is None:
            scope = "root"
        elif first in {"target", "src"}:
            scope = "build"
        elif re.fullmatch(r"trial-[1-3]", first):
            scope = "trial-profile" if rest and rest[0] in {"profile", "Profile"} else "trial"
        else:
            scope = "other-owned"
    if isinstance(error, PermissionError):
        kind = "permission"
    elif isinstance(error, FileNotFoundError):
        kind = "missing"
    else:
        kind = "os"
    code = "".join(f" {key}={value}" for key in ("errno", "winerror")
                   if type(value := getattr(error, key, None)) is int and 0 <= value <= 0xffffffff)
    return ScratchCleanupError(f"scratch-cleanup scope={scope} error={kind}{code}")


def scratch_identity(path):
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    if (not stat.S_ISDIR(info.st_mode) or not info.st_ino
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ScratchCleanupError("scratch-cleanup scope=root error=ownership")
    return info.st_dev, info.st_ino


def remove_scratch(scratch, identity):
    def handle_error(_call, value, exception):
        error = exception[1]
        relative = scratch_relative(scratch, value)
        if isinstance(error, FileNotFoundError) and relative is not None and relative.parts:
            child = scratch / relative
            try:
                owned_parent = child.parent.resolve().is_relative_to(scratch)
            except (OSError, RuntimeError):
                raise error from None
            if owned_parent:
                try:
                    child.lstat()
                except FileNotFoundError:
                    return
        raise error

    deadline = time.monotonic() + 6
    while True:
        try:
            current = scratch_identity(scratch)
            if current is None:
                return
            if current != identity:
                raise ScratchCleanupError("scratch-cleanup scope=root error=ownership")
            shutil.rmtree(scratch, onerror=handle_error)
            if scratch_identity(scratch) is not None:
                raise ScratchCleanupError("scratch-cleanup scope=root error=incomplete")
            return
        except PermissionError as error:
            if time.monotonic() >= deadline:
                raise scratch_cleanup_error(scratch, error) from None
            time.sleep(0.1)
        except OSError as error:
            raise scratch_cleanup_error(scratch, error) from None


def report_scratch_cleanup(error):
    secondary = getattr(error, "probe_scratch_cleanup", None)
    if isinstance(secondary, ScratchCleanupError):
        print(f"Secondary {secondary}", file=sys.stderr)


@contextmanager
def temporary_workspace():
    scratch = Path(tempfile.mkdtemp(prefix="rustriva-phase7-native-")).resolve()
    identity = scratch_identity(scratch)
    if identity is None:
        raise ScratchCleanupError("scratch-cleanup scope=root error=ownership")
    try:
        yield scratch
    except BaseException as primary:
        try:
            remove_scratch(scratch, identity)
        except ScratchCleanupError as cleanup:
            primary.probe_scratch_cleanup = cleanup
        raise
    else:
        remove_scratch(scratch, identity)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trials", type=int, choices=range(1, 4), default=1)
    args = parser.parse_args()
    try:
        target = native_platform()
        with temporary_workspace() as scratch:
            binary = build(scratch, target)
            for trial in range(1, args.trials + 1):
                root = scratch / f"trial-{trial}"
                root.mkdir()
                run(binary, root, target)
    except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
        report_scratch_cleanup(error)
        print(f"Phase seven probe stopped. {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
