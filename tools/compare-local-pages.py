"""Four paired, disposable Edge and Rustriva loopback document trials."""

import asyncio
from contextlib import suppress
import hashlib
from http.server import BaseHTTPRequestHandler
import json
import os
from pathlib import Path
import platform
import plistlib
import runpy
import secrets
import statistics
import subprocess
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "edge-capture"))
import capture

PERF = runpy.run_path(str(HERE.parent / "bench/startup.py"))
SMOKE = PERF["SMOKE"]  # Shared tools/smoke-browser.py stdio client.
PAIRS = 4
MARKER = "64 entries / 2080 / 64 px"
TITLE = "Verified document"
PAGE = b"""<!doctype html><meta charset="utf-8"><title>Pending</title>
<link rel=icon href="data:,">
<p id="result">Waiting</p>
<div id="items" style="width:64px;overflow:hidden;height:2px"></div>
<img id="proof" width="1" height="1" alt="">
<script>
addEventListener("DOMContentLoaded", () => {
    const list = document.getElementById("items");
    for (let i = 1; i <= 64; ++i) {
        const node = document.createElement("span");
        node.textContent = String(i);
        list.append(node);
    }
    const count = list.childElementCount;
    const sum = Array.from(list.children).reduce((n, node) => n + Number(node.textContent), 0);
    const width = list.getBoundingClientRect().width;
    if (count !== 64 || sum !== 2080 || width !== 64) return;
    document.getElementById("result").textContent = count + " entries / " + sum + " / " + width + " px";
    document.title = "Verified document";
    document.getElementById("proof").src = "./" + [count, sum, width].join("-") + ".svg";
}, {once:true});
</script>"""
PIXEL = b'<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>'
clock = time.perf_counter_ns


class Page(BaseHTTPRequestHandler):
    timeout = 3

    def log_message(self, *_):
        pass

    def do_GET(self):
        received = clock()
        server = self.server
        if self.headers.get_all("Host") != [server.authority]:
            self.send_error(404)
            return
        if self.path == server.prefix + "start":
            server.starts.append(received)
            body, kind = PAGE, "text/html; charset=utf-8"
        elif self.path == server.prefix + "64-2080-64.svg":
            server.proofs.append(received)
            server.ready.set()
            body, kind = PIXEL, "image/svg+xml"
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Security-Policy", "default-src 'none'; script-src 'unsafe-inline'; "
                         "style-src 'unsafe-inline'; img-src 'self' data:")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


async def verify_edge(process):
    output, _ = await process.communicate()
    capture.require(process.returncode == 0, "Edge process failed")
    capture.require(f'<p id="result">{MARKER}</p>'.encode() in output and
                    f"<title>{TITLE}</title>".encode() in output,
                    "Edge DOM verification failed")


async def verify_rustriva(process, url, ready):
    client = SMOKE["Client"](process)
    await client.initialize()
    await client.call("navigate", url=url)
    # Keep snapshot polling out of the measured interval.
    capture.require(await asyncio.to_thread(ready.wait, 15), "Rustriva did not signal readiness")
    await client.page(TITLE, MARKER)
    active, tabs = await client.inventory("tabs")
    capture.require(len(tabs) == 1 and tabs[active]["address"] == url,
                    "Unexpected Rustriva document")
    process.stdin.close()
    capture.require(await process.wait() == 0, "Rustriva process failed")


async def trial(name, binary):
    with capture.temporary_root() as root:
        scratch = root / "profile"
        scratch.mkdir()
        # This is the entire child environment. No inherited WebView override,
        # enabled remote debugging or development account configuration.
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR") if k in os.environ}
        env.update(TEMP=str(scratch), TMP=str(scratch), TMPDIR=str(scratch))
        with PERF["fixture"](Page) as server:
            server.starts, server.proofs = [], []
            server.ready = threading.Event()
            server.prefix = "/" + secrets.token_urlsafe(24) + "/"
            origin = "http://" + server.authority
            url = origin + server.prefix + "start"
            edge = name == "edge"
            args = (["--headless=new", "--no-first-run", "--no-default-browser-check",
                     "--disable-background-networking", "--dump-dom",
                     f"--user-data-dir={scratch / 'edge'}", url] if edge else
                    ["--hidden", "--mcp", "--allow-origin", origin])
            launch = clock()
            process = await asyncio.create_subprocess_exec(
                str(binary), *args, cwd=scratch, env=env,
                stdin=asyncio.subprocess.DEVNULL if edge else asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL, limit=2**20,
            )
            try:
                async with asyncio.timeout(30):
                    if edge:
                        await verify_edge(process)
                    else:
                        await verify_rustriva(process, url, server.ready)
            finally:
                if process.returncode is None:
                    with suppress(ProcessLookupError):
                        process.kill()
                    await asyncio.wait_for(process.wait(), 5)
        capture.require(not server.failed and len(server.starts) == len(server.proofs) == 1,
                        "Expected one successful document and one verification request")
        start, proof = server.starts[0], server.proofs[0]
        capture.require(launch < start < proof, "Invalid marker order")
        return {"launch_to_request_ms": round((start - launch) / 1e6, 3),
                "request_to_proof_ms": round((proof - start) / 1e6, 3),
                "launch_to_proof_ms": round((proof - launch) / 1e6, 3)}


async def compare(rustriva, edge, version):
    binaries = {"edge": edge, "rustriva": Path(rustriva).resolve(strict=True)}
    digests = {name: PERF["digest"](exe) for name, exe in binaries.items()}
    report = {"fixture_sha256": hashlib.sha256(PAGE).hexdigest(),
              "executable_sha256": digests, "edge_version": version, "os": sys.platform,
              "machine": platform.machine(), "python": platform.python_version(),
              "os_version": sys.getwindowsversion().build if sys.platform == "win32" else platform.mac_ver()[0],
              "pairs_requested": PAIRS, "pairs": []}
    try:
        for index in range(PAIRS):
            order = ["edge", "rustriva"] if index % 2 == 0 else ["rustriva", "edge"]
            pair = {"order": order}
            report["pairs"].append(pair)
            for name in order:
                pair[name] = await trial(name, binaries[name])
        for name, exe in binaries.items():
            capture.require(PERF["digest"](exe) == digests[name], "Executable changed")
        report["median_ms"] = {
            name: {key: round(statistics.median(p[name][key] for p in report["pairs"]), 3)
                   for key in report["pairs"][0][name]} for name in binaries
        }
    except (OSError, ValueError, LookupError, TypeError, RuntimeError, SMOKE["Rejected"],
            capture.Failure) as error:
        report["failure"] = str(error) if isinstance(error, capture.Failure) else type(error).__name__
        raise capture.Failure("Comparison stopped without a summary") from None
    finally:
        print(json.dumps(report, indent=2), flush=True)


def compare_hosted(rustriva, app, executable):
    """Call inside hosted_macos.py's package lifetime, after its vendor checks."""
    capture.require(sys.platform == "darwin" and platform.machine() == "arm64" and
                    os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and
                    os.environ.get("GITHUB_ACTIONS") == "true", "Hosted Apple silicon required")
    import hosted_macos

    capture.require(app.name == "Microsoft Edge.app" and
                    any(p.name == "expanded" and p.parent.name.startswith("rustriva-edge-package-")
                        for p in app.parents) and
                    executable == app / "Contents/MacOS/Microsoft Edge" and
                    executable.resolve(strict=True) == executable, "Expected extracted vendor build")
    with (app / "Contents/Info.plist").open("rb") as stream:
        info = plistlib.load(stream)
    capture.require(info["CFBundleShortVersionString"] == hosted_macos.VERSION and
                    info["CFBundleIdentifier"] == "com.microsoft.edgemac", "Unexpected Edge product")
    hosted_macos.verify_vendor(app, executable)
    capture.mac_preflight(app, executable)
    asyncio.run(compare(rustriva, executable, hosted_macos.VERSION))


if __name__ == "__main__":
    if sys.version_info < (3, 11) or sys.platform != "win32" or len(sys.argv) != 3 or sys.argv[1] != "--run":
        sys.exit("Usage on Windows with Python 3.11+: compare-local-pages.py --run RUSTRIVA_EXE")
    try:
        asyncio.run(compare(sys.argv[2], *capture.installation()))
    except capture.Failure as error:
        sys.exit(f"FAIL {error}")
    except (OSError, ValueError, LookupError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f"FAIL comparison preflight ({type(error).__name__})")
