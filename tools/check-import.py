"""Verify hidden Setup and Settings import routes on Windows or macOS. Python 3.10+."""

import argparse
import asyncio
import importlib.util
import os
from pathlib import Path
import re
import sys
import tempfile


spec = importlib.util.spec_from_file_location("isolation", Path(__file__).with_name("check-isolation.py"))
isolation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(isolation)
require = isolation.require

NATIVE_PASS = b"PASS: native Setup and Settings imports en/it, two copies and two undos"
CONTROL = b"GET /control HTTP/1.0\r\n\r\n"
REPLY = b"HTTP/1.0 204 No Content\r\nConnection: close\r\n\r\n"
DIAGNOSTIC = re.compile(
    rb"Rustriva: Import routes failed\. stage=([a-z-]+) "
    rb"cause=(closed|toolbar|isolation|checkpoint|timeout|desktop|sqlite|unexpected-command|intent"
    rb"|await-(initial|checkpoint|settings|import-view|close|close-focus|language)"
    rb"|control|label|dialog-state|focus|accessibility|content|preview-counts|duplicate-consent"
    rb"|busy-controls|history|desktop-state)"
)


async def check(executable, root, sandbox):
    connections = 0

    async def serve(reader, writer):
        nonlocal connections
        connections += 1
        try:
            if await asyncio.wait_for(reader.readexactly(len(CONTROL)), 5) == CONTROL:
                writer.write(REPLY)
                await writer.drain()
        except (asyncio.IncompleteReadError, asyncio.TimeoutError, OSError):
            pass
        finally:
            writer.close()

    async with await asyncio.start_server(serve, "127.0.0.1", 0) as listener:
        port = listener.sockets[0].getsockname()[1]

        async def control():
            reader, writer = await asyncio.open_connection("127.0.0.1", port)
            try:
                writer.write(CONTROL)
                await writer.drain()
                require(await asyncio.wait_for(reader.read(), 5) == REPLY, "Loopback control failed")
            finally:
                writer.close()
                await writer.wait_closed()

        await control()
        child = await asyncio.create_subprocess_exec(
            executable, "--check-import-routes", str(port),
            env=sandbox.env, cwd=root, stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
        )
        try:
            out, err = await asyncio.wait_for(child.communicate(), 65)
        finally:
            if child.returncode is None:
                child.kill()
                await child.communicate()
        # Give late connections from the WebView helper a chance to reach the listener.
        await asyncio.sleep(0.25)
        await control()
        require(connections == 2, f"Unexpected loopback connections (observed {connections}, expected two controls)")
        require(not os.path.lexists(sandbox.regular) and not any(sandbox.scratch.iterdir()),
                "Unexpected profile directory or isolated state survived shutdown")
        if child.returncode != 0:
            for line in err.splitlines():
                if marker := DIAGNOSTIC.fullmatch(line):
                    raise isolation.IsolationError(marker[0].decode("ascii"))
        require(child.returncode == 0 and out.splitlines() == [NATIVE_PASS] and not err,
                f"Native import routes did not complete cleanly (exit {child.returncode})")
    print(NATIVE_PASS.decode("ascii"))
    print("PASS: read-only SQLite checkpoints, zero browser loopback connections, isolated profile cleaned")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    executable = parser.parse_args().executable.resolve()
    require(sys.platform in ("win32", "darwin") and executable.is_file(), "Expected a Windows or macOS browser executable")
    require(not any(name in os.environ for name in (
        "RUSTRIVA_MANAGED_POLICY", "WEBVIEW2_USER_DATA_FOLDER", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
    )), "Use an unmanaged test environment without WebView2 overrides")
    with tempfile.TemporaryDirectory(prefix="rustriva-check-import-") as directory:
        root = Path(directory).resolve()
        asyncio.run(check(executable, root, isolation.Sandbox(root)))


if __name__ == "__main__":
    try:
        main()
    except asyncio.TimeoutError:
        sys.exit("FAIL: native import routes or loopback control timed out")
    except isolation.IsolationError as error:
        sys.exit(f"FAIL: {error}")
    except OSError as error:
        sys.exit(f"FAIL: import route runner error ({type(error).__name__})")
