"""Exercise the unpacked browser's isolated open path against a local listener."""

import asyncio
from pathlib import Path
import sys


async def check(executable):
    requests = []
    connections = []

    async def serve(reader, writer):
        connections.append(True)
        try:
            head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 5)
            first, _, headers = head.partition(b"\r\n")
            requests.append((first.split(b" ")[:2], b"cookie:" in headers.lower()))
            body = b'<!doctype html><title>Opened fixture</title><link rel="icon" href="data:,">'
            writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n"
                         b"Content-Length: %d\r\n\r\n" % len(body) + body)
            await writer.drain()
        except (ConnectionError, asyncio.IncompleteReadError, asyncio.TimeoutError):
            pass
        finally:
            writer.close()

    async with await asyncio.start_server(serve, "127.0.0.1", 0) as listener:
        port = listener.sockets[0].getsockname()[1]
        control = ([b"GET", b"/control"], False)

        async def probe():
            reader, writer = await asyncio.open_connection("127.0.0.1", port)
            try:
                writer.write(b"GET /control HTTP/1.0\r\n\r\n")
                await writer.drain()
                if b"Opened fixture" not in await asyncio.wait_for(reader.read(), 5):
                    raise RuntimeError("Listener control failed")
            finally:
                writer.close()
                await writer.wait_closed()

        await probe()
        process = await asyncio.create_subprocess_exec(
            executable, "--check-open", str(port),
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        )
        try:
            line = await asyncio.wait_for(process.stdout.readline(), 45)
            if line.strip() != b"READY: reviewed":
                raise RuntimeError("Browser did not reach isolated review")
            await asyncio.sleep(.25)
            if requests != [control] or len(connections) != 1:
                raise RuntimeError("Traffic observed before confirmation")
            process.stdin.write(b"confirm\n")
            await process.stdin.drain()
            await asyncio.wait_for(process.wait(), 45)
            if process.returncode or (await process.stdout.read()).strip() != (
                    b"PASS: one confirmed isolated item, source unchanged"):
                raise RuntimeError("Isolated navigation failed")
        finally:
            process.stdin.close()
            if process.returncode is None:
                process.kill()
                await process.wait()
        await asyncio.sleep(.25)
        await probe()
        if requests != [control, ([b"GET", b"/lectures"], False), control]:
            raise RuntimeError("Unexpected requests or credential carryover")
    print("PASS: 2 controls, 0 connections before consent, 1 isolated GET, 0 cookies")


if __name__ == "__main__":
    asyncio.run(check(Path(sys.argv[1]).resolve(strict=True)))
