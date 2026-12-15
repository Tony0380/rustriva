"""A bounded loopback fixture for the visible phase 10 browser probes."""

from contextlib import contextmanager, suppress
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading
import time

from import_workload import unique_fields

PAGES = ("launch", "restore")
LIMIT = 128
PAGE = """<!doctype html><meta charset="utf-8"><title>Browser fixture PAGE</title>
<link rel="icon" href="data:,">
<button id="probe" disabled>Confirm fixture</button><output id="result"></output>
<script>
const button = document.querySelector('#probe');
const result = document.querySelector('#result');
const documentID = DOCUMENT_ID;
async function report(kind) {
    const body = JSON.stringify({kind, id: documentID, visible: !document.hidden,
        width: innerWidth, height: innerHeight, scale: devicePixelRatio});
    const response = await fetch('/event', {method: 'POST', body, cache: 'no-store'});
    if (!response.ok) throw new Error('Rejected fixture event');
}
button.addEventListener('click', async event => {
    if (!event.isTrusted || document.hidden) return;
    button.disabled = true;
    await report('click');
    result.textContent = 'Verified PAGE';
});
report('ready').then(() => { button.disabled = false; });
</script>"""


def fixture_digest():
    return hashlib.sha256(PAGE.encode("ascii")).hexdigest()


def event_fields(data):
    return (set(data) == {"kind", "id", "visible", "width", "height", "scale"}
            and data["kind"] in ("ready", "click") and type(data["id"]) is int
            and type(data["visible"]) is bool
            and all(type(data[key]) is int and 0 < data[key] <= 16384 for key in ("width", "height"))
            and type(data["scale"]) in (int, float) and 0.25 <= data["scale"] <= 8)


class Fixture(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = False

    def __init__(self, port=0):
        self.lock = threading.Lock()
        self.generation = 0
        self.begin()
        super().__init__(("127.0.0.1", port), Handler)
        self.authority = f"127.0.0.1:{self.server_port}"
        self.origin = f"http://{self.authority}"

    def begin(self):
        with self.lock:
            self.generation += 1
            self.documents = {}
            self.events = []
            self.rejected = 0

    def record(self):
        with self.lock:
            return {"events": list(self.events), "rejected": self.rejected}

    def request(self, page):
        with self.lock:
            if len(self.events) >= LIMIT:
                self.rejected += 1
                return None
            identity = self.generation * LIMIT + len(self.documents)
            self.documents[identity] = page, None
            self.events.append({"kind": "get", "id": identity, "page": page,
                                "ns": time.perf_counter_ns()})
            return PAGE.replace("PAGE", page).replace("DOCUMENT_ID", str(identity)).encode("ascii")

    def receipt(self, data):
        with self.lock:
            previous = self.documents.get(data["id"])
            if previous is None or len(self.events) >= LIMIT:
                return False
            page, prior = previous
            kind = data["kind"]
            if ((kind == "ready" and prior is not None)
                    or (kind == "click" and (prior != "ready" or not data["visible"]))):
                return False
            self.documents[data["id"]] = page, kind
            self.events.append({"page": page, "ns": time.perf_counter_ns(), **data})
            return True


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        self.request.settimeout(2)
        super().setup()

    def log_message(self, *_):
        pass

    def reply(self, status, body=b""):
        with suppress(OSError):
            self.send_response(status)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Security-Policy",
                             "default-src 'none'; script-src 'unsafe-inline'; connect-src 'self'; img-src data:")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def reject(self):
        with self.server.lock:
            self.server.rejected += 1
        self.reply(400)

    def trusted_request(self):
        return (self.headers.get_all("Host") == [self.server.authority]
                and "Cookie" not in self.headers and "Authorization" not in self.headers)

    def do_GET(self):
        if self.trusted_request() and self.path[1:] in PAGES and self.path.startswith("/"):
            body = self.server.request(self.path[1:])
            if body is not None:
                self.reply(200, body)
                return
        self.reject()

    def do_POST(self):
        if (self.path != "/event" or not self.trusted_request()
                or self.headers.get("Origin") != self.server.origin):
            self.reject()
            return
        try:
            size = int(self.headers.get("Content-Length", "0"))
            if not 1 <= size <= 512 or "Transfer-Encoding" in self.headers:
                raise ValueError
            data = json.loads(self.rfile.read(size), object_pairs_hook=unique_fields)
            if type(data) is dict and event_fields(data) and self.server.receipt(data):
                self.reply(204)
                return
        except (ValueError, UnicodeError, RecursionError, OSError):
            pass
        self.reject()

    def send_error(self, *_args, **_kwargs):
        self.reject()


@contextmanager
def listen(port=0):
    with Fixture(port) as fixture:
        worker = threading.Thread(target=fixture.serve_forever, kwargs={"poll_interval": 0.05})
        worker.start()
        try:
            yield fixture
        finally:
            fixture.shutdown()
            worker.join()
