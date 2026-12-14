"""One offline PERF-01 replay. The driver owns this process and both pipes."""

import sys
import time


def main():
    request = sys.stdin.buffer.readline(64)
    if request == b"input R42\n":
        reply = request.removeprefix(b"input ")
    elif request.startswith(b"activate "):
        pages = {b"42\n": b"fixture ready\n"}
        reply = pages.get(request.removeprefix(b"activate "))
        if reply is None:
            return 2
    else:
        return 2
    sys.stdout.buffer.write(reply)
    sys.stdout.buffer.flush()
    # Give the independent live sampler a short, known observation window.
    time.sleep(0.040)
    return 0


if __name__ == "__main__":
    sys.exit(main())
