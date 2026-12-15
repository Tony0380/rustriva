"""Build identity and dependency notices for the tested preview archives."""

import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib


ROOT = Path(__file__).resolve().parents[1]
BUILD_FORMAT = "rustriva-preview-v1"
TARGETS = {
    "windows-x64": "x86_64-pc-windows-msvc",
    "macos-arm64": "aarch64-apple-darwin",
}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def revision():
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()


def version():
    with (ROOT / "Cargo.toml").open("rb") as stream:
        value = tomllib.load(stream)["workspace"]["package"]["version"]
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value):
        raise ValueError("Expected a numeric workspace version")
    return value


def build_metadata(platform, files):
    return {"format": BUILD_FORMAT, "platform": platform, "version": version(),
            "revision": revision(), "binaries": {name: digest(path) for name, path in files.items()}}


def json_bytes(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode("ascii")


NOTICE_NAME = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|authors)(?:$|[._-])",
                         re.IGNORECASE)
WRAPPER_LICENSES = {
    ("webview2-com", "0.39.1"),
    ("webview2-com-sys", "0.39.1"),
    ("webview2-com-macros", "0.8.1"),
}
SDK_LOADER_SHA = "89c6b872783b8f6c3cedbff618adb42082d455c615453ae10cfc753f1e8f25d8"
OBJC_LICENSES = {
    ("block2", "0.6.2"), ("dispatch2", "0.3.1"), ("objc2", "0.6.5"),
    ("objc2-encode", "4.1.0"), ("objc2-exception-helper", "0.1.1"),
    *((f"objc2-{framework}", "0.3.2") for framework in
      ("app-kit", "core-foundation", "foundation", "uniform-type-identifiers", "web-kit")),
}


def notices(platform):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1",
         "--filter-platform", TARGETS[platform]], cwd=ROOT, timeout=120))
    packages = {package["id"]: package for package in metadata["packages"]}
    graph = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    included = {"rustriva", "rustriva-inspect"} if platform == "windows-x64" else {"rustriva"}
    pending = [identifier for identifier in metadata["workspace_members"]
               if packages[identifier]["name"] in included]
    seen = set()
    while pending:
        identifier = pending.pop()
        if identifier in seen:
            continue
        seen.add(identifier)
        pending.extend(dep["pkg"] for dep in graph[identifier]
                       if any(edge["kind"] != "dev" for edge in dep["dep_kinds"]))
    lines = ["Rustriva third-party notices",
             "This conservative inventory includes runtime and build dependencies for this target.",
             "Licenses below apply to their respective components.", ""]
    for package in sorted((packages[key] for key in seen if packages[key]["source"]),
                          key=lambda pkg: (pkg["name"], pkg["version"])):
        name, release = package["name"], package["version"]
        if not package["source"].startswith("registry+") or not (package["license"] or package["license_file"]):
            raise ValueError(f"Unreviewed source or license for {name} {release}")
        folder = Path(package["manifest_path"]).parent
        files = {path for path in folder.iterdir() if path.is_file() and NOTICE_NAME.match(path.name)}
        if package["license_file"]:
            files.add(folder / package["license_file"])
        if (name, release) in WRAPPER_LICENSES:
            files.add(ROOT / "licenses" / "webview2-rs-MIT.txt")
        if (name, release) in OBJC_LICENSES:
            files.update(ROOT / "licenses" / filename for filename in ("objc2-LICENSE.md", "SPDX-MIT.txt"))
        if name == "webview2-com-sys":
            if digest(folder / "x64" / "WebView2LoaderStatic.lib") != SDK_LOADER_SHA:
                raise ValueError("Review license provenance for the changed WebView2 loader")
            files.update(ROOT / "licenses" / f"WebView2-SDK-1.0.3800.47-{kind}.txt"
                         for kind in ("LICENSE", "NOTICE"))
        if not files:
            raise ValueError(f"Missing license material for {name} {release}")
        lines += [f"{name} {release} | {package['license'] or 'see included license text'}"]
        for path in sorted(files, key=lambda source: source.name):
            lines += [path.name, path.read_text(encoding="utf-8-sig"), ""]
    return "\n".join(lines).encode("utf-8")
