"""Verify benchmark inputs and observe only processes owned by the harness."""

import asyncio
from contextlib import ExitStack, asynccontextmanager, suppress
import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import runpy
import signal
import subprocess
import sys
import time
import zipfile

import host_metrics
import restore_workload as recovery
from import_workload import unique_fields

ROOT = Path(__file__).resolve().parents[1]
WINDOWS = "windows-x64"
MAC = "macos-arm64"
SHA = re.compile(r"[0-9a-f]{64}")
REVISION = re.compile(r"[0-9a-f]{40}")
VERSION = re.compile(r"[0-9]+(?:\.[0-9]+){2,3}")
WINDOWS_EDGE = ("msedge.exe", "msedge.dll", "msedge_renderer.dll")
EDGE_APP = "com.microsoft.edgemac"
EDGE_TEAM = "UBF8T346G9"
EDGE_PROFILE_POLICIES = ("UserDataDir", "DiskCacheDir", "RoamingProfileLocation",
                         "CloudManagementEnrollmentToken")
AUTHENTICODE = """
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $env:RUSTRIVA_D33_IMAGE
$sig = Get-AuthenticodeSignature -LiteralPath $file.FullName
[pscustomobject]@{Version=$file.VersionInfo.FileVersion; Status=[string]$sig.Status;
  Publisher=$sig.SignerCertificate.GetNameInfo('SimpleName',$false)} | ConvertTo-Json -Compress
"""


class ObservationError(Exception):
    """Fixed diagnostic codes suitable for the private report."""


def require(condition, reason):
    if not condition:
        raise ObservationError(reason)


def native_platform():
    if sys.platform == "win32" and platform.machine().lower() in {"amd64", "x86_64"}:
        api = ctypes.WinDLL("kernel32")
        api.GetCurrentProcess.restype = ctypes.c_void_p
        require(hasattr(api, "IsWow64Process2"), "windows_native_architecture_unavailable")
        api.IsWow64Process2.argtypes = [ctypes.c_void_p] + [ctypes.POINTER(ctypes.c_uint16)] * 2
        process, machine = ctypes.c_uint16(), ctypes.c_uint16()
        require(api.IsWow64Process2(api.GetCurrentProcess(), ctypes.byref(process), ctypes.byref(machine))
                and process.value == 0 and machine.value == 0x8664, "expected_native_windows_x64")
        return WINDOWS
    if sys.platform == "darwin" and platform.machine() == "arm64":
        return MAC
    raise ObservationError("requires_windows_x64_or_macos_arm64")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def sha_matches(path, sha, reason):
    require(isinstance(sha, str) and SHA.fullmatch(sha) and digest(path) == sha, reason)


def native_tool(command, *, env=None, reason):
    result = subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                            timeout=90, check=False)
    require(result.returncode == 0, reason)
    return result.stdout.strip()


def mach_arch(path):
    arch = native_tool(["/usr/bin/lipo", "-archs", path], reason="mach_arch_unavailable")
    require(b"arm64" in arch.split(), "missing_arm64_slice")
    return arch.decode("ascii")


def check_pe(path, *, dll=False):
    with path.open("rb") as stream:
        header = stream.read(4096)
    offset = int.from_bytes(header[60:64], "little")
    require(header[:2] == b"MZ" and 64 <= offset <= len(header) - 26
            and header[offset:offset + 6] == b"PE\0\0\x64\x86"
            and header[offset + 24:offset + 26] == b"\x0b\x02"
            and bool(header[offset + 23] & 0x20) == dll, "expected_x64_pe")


def verify_candidate(executable, archive, manifest, revision, target):
    doc = json.loads(manifest.read_text(encoding="utf-8"), object_pairs_hook=unique_fields)
    require(doc["format"] == "rustriva-preview-v1" and doc["role"] == "release"
            and doc["platform"] == target and doc["revision"] == revision
            and REVISION.fullmatch(revision) and VERSION.fullmatch(doc["version"]),
            "candidate_manifest_mismatch")
    exe_name = "rustriva.exe" if target == WINDOWS else "Rustriva"
    member = exe_name if target == WINDOWS else "Rustriva.app/Contents/MacOS/Rustriva"
    sha = doc["binary_sha256"]
    require(doc["binaries"][exe_name] == sha and executable.name == exe_name,
            "candidate_binary_manifest_mismatch")
    sha_matches(archive, doc["archive_sha256"], "candidate_archive_hash_mismatch")
    sha_matches(executable, sha, "candidate_binary_hash_mismatch")
    with zipfile.ZipFile(archive) as source:
        require(source.namelist().count(member) == source.namelist().count("BUILD.json") == 1,
                "candidate_binary_or_metadata_member_missing")
        with source.open(member) as stream:
            require(hashlib.file_digest(stream, "sha256").hexdigest() == sha,
                    "candidate_binary_member_mismatch")
        build = json.loads(source.read("BUILD.json"), object_pairs_hook=unique_fields)
        require(all(build[key] == doc[key] for key in ("platform", "version", "revision", "binaries")),
                "candidate_archive_build_metadata_mismatch")
    files = {executable: sha}
    if target == WINDOWS:
        check_pe(executable)
        architecture = "x64"
    else:
        app = executable.parents[2]
        plist = app / "Contents/Info.plist"
        local_plist = plist.read_bytes()
        with zipfile.ZipFile(archive) as source:
            require(source.read("Rustriva.app/Contents/Info.plist") == local_plist,
                    "candidate_plist_mismatch")
        info = plistlib.loads(local_plist)
        require(info["CFBundleIdentifier"] == "io.github.tony0380.rustriva.preview02"
                and info["CFBundleExecutable"] == exe_name and info["RustrivaRevision"] == revision
                and info["CFBundleVersion"] == info["CFBundleShortVersionString"] == doc["version"],
                "candidate_bundle_identity_mismatch")
        architecture = mach_arch(executable)
        require(architecture == "arm64", "candidate_expected_thin_arm64")
        native_tool(["/usr/bin/codesign", "--verify", "--strict", "--deep", "--arch", "arm64", app],
                    reason="candidate_bundle_signature_failed")
        files[plist] = hashlib.sha256(local_plist).hexdigest()
    return files, {"revision": revision, "version": doc["version"], "architecture": architecture,
                   "archive_sha256": doc["archive_sha256"], "binary_sha256": sha,
                   "manifest_sha256": digest(manifest)}


def verify_edge(executable, version, pins, target):
    require(VERSION.fullmatch(version), "invalid_edge_version")
    if target == WINDOWS:
        require(executable.name == WINDOWS_EDGE[0] and executable.parent.name == version
                and set(pins) == set(WINDOWS_EDGE), "edge_versioned_layout_or_pins_mismatch")
        files = {executable.with_name(name): pins[name] for name in WINDOWS_EDGE}
        for path, sha in files.items():
            sha_matches(path, sha, "edge_hash_mismatch")
            check_pe(path, dll=path != executable)
            actual = native_tool(
                ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", AUTHENTICODE],
                env=dict(os.environ, RUSTRIVA_D33_IMAGE=str(path)), reason="edge_signature_unavailable")
            require(json.loads(actual) == {"Version": version, "Status": "Valid",
                                           "Publisher": "Microsoft Corporation"},
                    "edge_signature_or_version_mismatch")
        architecture = "x64"
        signature = "microsoft_authenticode"
    else:
        app = executable.parents[2]
        plist = app / "Contents/Info.plist"
        framework = app / "Contents/Frameworks/Microsoft Edge Framework.framework"
        main, engine = "Microsoft Edge", "Microsoft Edge Framework"
        require(executable.name == main and set(pins) == {main, engine},
                "edge_macos_layout_or_pins_mismatch")
        files = {executable: pins[main], framework / engine: pins[engine]}
        for path, sha in files.items():
            sha_matches(path, sha, "edge_hash_mismatch")
            mach_arch(path)
        info = plistlib.loads(plist.read_bytes())
        require(info["CFBundleIdentifier"] == EDGE_APP and info["CFBundleExecutable"] == main
                and info["CFBundleShortVersionString"] == version, "edge_bundle_identity_mismatch")
        requirement = (f'=anchor apple generic and identifier "{EDGE_APP}" and '
                       f'certificate leaf[subject.OU] = "{EDGE_TEAM}"')
        native_tool(["/usr/bin/codesign", "--verify", "--strict", "--deep", "--arch", "arm64",
                     "-R", requirement, app], reason="edge_bundle_signature_failed")
        native_tool(["/usr/bin/codesign", "--verify", "--strict", "--arch", "arm64",
                     "-R", requirement, executable], reason="edge_executable_signature_failed")
        native_tool(["/usr/sbin/spctl", "--assess", "--type", "execute", app],
                    reason="edge_gatekeeper_assessment_failed")
        files[plist] = digest(plist)
        architecture = "arm64"
        signature = "microsoft_developer_id_and_gatekeeper"
    return files, {"version": version, "architecture": architecture, "signature": signature,
                   "file_sha256": pins}


def verify_edge_profile_scope(target):
    if target == WINDOWS:
        import winreg

        for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
            for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
                try:
                    key = winreg.OpenKey(hive, r"SOFTWARE\Policies\Microsoft\Edge", 0, winreg.KEY_READ | view)
                except FileNotFoundError:
                    continue
                with key:
                    for name in EDGE_PROFILE_POLICIES:
                        try:
                            winreg.QueryValueEx(key, name)
                        except FileNotFoundError:
                            continue
                        raise ObservationError("edge_managed_profile_or_cache")
    else:
        for name in EDGE_PROFILE_POLICIES:
            result = subprocess.run(["/usr/bin/defaults", "read", EDGE_APP, name],
                                    env=dict(os.environ, LC_ALL="C"), stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=10, check=False)
            require(result.returncode == 1 and b"does not exist" in result.stderr,
                    "edge_profile_preferences_managed_or_unavailable")


def unchanged(files):
    for path, sha in files.items():
        sha_matches(path, sha, "artifact_changed")


def memory_totals(before, readings, after, keys, root):
    require(root in before and before == after == readings.keys(), "process_membership_changed")
    require(all(type(row.get(key)) is int and row[key] >= 0
                for row in readings.values() for key in keys), "process_counters_invalid")
    totals = {key: sum(row[key] for row in readings.values()) for key in keys}
    require(all(totals.values()), "process_counters_empty")
    return {"processes": len(before), **totals}


class OwnedWindows:
    scope = "windows_job"
    keys = ("working_set_bytes", "private_commit_bytes")

    def __init__(self, job, executable):
        self.job = job
        self.pid = job.pid
        self.wait = job.wait
        self.engine_image = WINDOWS_EDGE[0] if Path(executable).name == WINDOWS_EDGE[0] else recovery.WEBVIEW2
        self.api = runpy.run_path(str(ROOT / "tools/check-package-launch.py"))["Windows"]()
        job.api.K32GetProcessMemoryInfo.argtypes = [
            ctypes.c_void_p, ctypes.POINTER(host_metrics.ProcessMemoryCountersEx), ctypes.c_uint32,
        ]

    def window_ready(self):
        # Reuse the visibility and bounded WM_NULL checks, without titles from
        # unrelated windows or any input to the foreground desktop.
        windows = []

        @self.api.callback
        def visit(hwnd, _):
            if self.api.owner(hwnd) == self.pid and self.api.visible(hwnd):
                windows.append(hwnd)
            return True

        require(self.api.user.EnumWindows(visit, 0), "window_enumeration_failed")
        return any(self.api.responds(hwnd, self.pid, self.api.title(hwnd)) for hwnd in windows)

    def foreground(self):
        self.api.user.GetForegroundWindow.restype = ctypes.c_void_p
        hwnd = self.api.user.GetForegroundWindow()
        return bool(hwnd and self.api.owner(hwnd) == self.pid)

    def pids(self):
        listing = self.job.query(3, recovery.JobPids())
        require(listing.count == listing.assigned, "job_pid_list_incomplete")
        return set(listing.pids[:listing.count])

    def memory(self):
        import _winapi

        before = self.pids()
        rows, handles, engine_versions = {}, [], set()
        engine_members = 0
        with ExitStack() as stack:
            for pid in before:
                # Read only through a handle confirmed to belong to this job.
                # Holding it until the final check prevents PID reuse.
                handle = _winapi.OpenProcess(0x00100410, False, pid)
                stack.callback(_winapi.CloseHandle, handle)
                handles.append(handle)
                times = [ctypes.c_uint64() for _ in range(4)]
                member = ctypes.c_int()
                require(self.job.api.IsProcessInJob(handle, self.job.job, ctypes.byref(member))
                        and member.value
                        and self.job.api.GetProcessTimes(handle, *(ctypes.byref(t) for t in times))
                        and times[0].value, "job_process_identity_changed")
                counters = host_metrics.ProcessMemoryCountersEx()
                counters.cb = ctypes.sizeof(counters)
                require(self.job.api.K32GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb),
                        "job_process_memory_unavailable")
                rows[pid] = {"working_set_bytes": counters.working_set,
                             "private_commit_bytes": counters.private_usage}
                if pid != self.pid:
                    size = ctypes.c_uint32(len(self.job.image))
                    require(self.job.api.QueryFullProcessImageNameW(handle, 0, self.job.image, ctypes.byref(size)),
                            "job_process_image_unavailable")
                    image = Path(self.job.image.value)
                    if image.name.casefold() == self.engine_image:
                        engine_members += 1
                        if VERSION.fullmatch(image.parent.name):
                            engine_versions.add(image.parent.name)
            after = self.pids()
            require(all(_winapi.WaitForSingleObject(handle, 0) == _winapi.WAIT_TIMEOUT
                        for handle in handles), "job_process_exited_during_sample")
            return {**memory_totals(before, rows, after, self.keys, self.pid),
                    "engine_processes": engine_members, "engine_versions": sorted(engine_versions)}

    async def drained(self):
        return self.job.query(1, recovery.JobAccounting()).active == 0

    async def stop(self):
        if not await self.drained():
            self.job.stop()


class OwnedMac:
    # WebKit hosts services outside the process group. Their RAM cannot be
    # inferred from a launchd child list, process names or the browser's RSS.
    scope = "macos_same_group_descendants_partial"
    keys = ("resident_bytes", "physical_footprint_bytes")

    def __init__(self, process):
        self.pid = process.pid
        self.wait = process.wait
        self.process = process
        self.helpers = recovery.Helpers()
        self.children = recovery.MacChildren(self.pid, self.helpers)

    def pids(self):
        require(self.process.returncode is None, "macos_root_exited")
        failures = self.helpers.failures
        members = self.children.snapshot()
        require(failures == self.helpers.failures, "macos_descendant_observation_incomplete")
        return set(members)

    def memory(self):
        before = self.pids()
        pids = {identity[0] for identity in before} | {self.pid}
        readings = {pid: host_metrics.macos(pid) for pid in pids}
        require(before == self.pids(), "macos_descendant_membership_changed")
        require(all(created > 0 and host_metrics.macos(pid)[0] == created
                    for pid, (created, _) in readings.items()), "macos_process_identity_changed")
        return memory_totals(pids, {pid: row for pid, (_, row) in readings.items()},
                             pids, self.keys, self.pid)

    async def drained(self):
        try:
            os.killpg(self.pid, 0)
        except ProcessLookupError:
            return True
        return False

    async def stop(self):
        with suppress(ProcessLookupError):
            os.killpg(self.pid, signal.SIGKILL)


async def wait_drained(owned):
    async with asyncio.timeout(7):
        while not await owned.drained():
            await asyncio.sleep(0.05)


@asynccontextmanager
async def launch(command, root, env, target):
    with ExitStack() as stack:
        started = time.perf_counter_ns()
        if target == WINDOWS:
            job = recovery.WindowsJob(stack)
            reader = await job.start(command, root, env, stack, recovery.Helpers())
            output = asyncio.create_task(recovery.drain(reader))
            stack.callback(output.cancel)
            owned = OwnedWindows(job, command[0])
        else:
            process = await asyncio.create_subprocess_exec(
                *command, cwd=root, env=env, start_new_session=True,
                stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL)
            try:
                owned = OwnedMac(process)
            except BaseException:
                with suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
                await process.wait()
                raise
        try:
            yield owned, started
        finally:
            await owned.stop()
            async with asyncio.timeout(8):
                await owned.wait()
                await wait_drained(owned)
