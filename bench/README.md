# PERF-01 · Short-lived helper calibration

This is the synthetic part of P01.
It checks whether a sampler sees a known set of direct children. **Browser
comparisons remain blocked.** No browser, profile, network service, process
inventory, external package or temporary file is needed.

## Run

From the repository root with Python 3.11 or later on Windows or macOS,
use `python3` in place of `python` if needed.

```sh
python -I -B -S bench/calibrate.py
python -I -B -S -W error -m unittest discover -s bench -v
```

The second command is the portable CI check. For a negative control, run
`python -I -B -S bench/calibrate.py --coarse`. Its first sample is due at
1,000 ms instead of 10 ms. Any missed helper makes the command exit 1.
An unusually long-lived process may still be observed. The test suite also
forces misses by placing the first tick beyond the helper deadline.

## What the counts mean

- Fixture `synthetic-pipes-v1` runs two blocks, AB then BA. A and B run the
  same interpreter, [helper](helper.py) and requests. Each control starts
  one fresh process for an input echo and another for an in-memory page
  lookup. Eight children run sequentially. Each flushes one reply, requests
  a 40 ms sleep and exits. Interpreter startup and scheduling add time.
- The [driver](calibrate.py) uses a monotonic `perf_counter_ns` clock.
  `launch_request` is zero for each replay. `launched` records return from
  process creation and `probe_request` precedes the pipe write. A reader
  timestamps the exact expected reply as `input_echo` or `page_ready`.
  These measure pipe responses. Visible keyboard input, rendering and
  browser page readiness require separate live tests.
- Each launch has its own process handle and pipes. The driver counts
  successful launches and confirmed exits, including failed children.
  Only a scheduled poll that finds the child alive counts as a capture.
  `first_live_sample` records the first such poll. Multiple hits count once.
  A reply or an exit alone cannot establish capture. Missed equals launched
  minus captured. Late polls never reconstruct earlier observations.
- Exit 0 requires all eight launches, captures, valid responses and clean
  exits. Exit 1 retains failures in the JSON report, including missed
  samples, invalid replies and timeouts. The driver kills and waits for
  its own overdue child after a three-second deadline. OS process creation
  itself can block. Exit 2 indicates invalid usage or an incomplete run.
  Output omits paths, PIDs, raw replies and exception messages.

## Windows evidence · 2026-12-14

Local Windows x64 build 26300, CPython 3.11.9, base revision `b19af4f`
with this harness. One run per mode. The reported clock resolution was
100 ns. The ranges measure launch request through observed exit.

| Sampling interval | Launched | Exited | Valid replies | Captured | Missed | Range (ms) | Exit |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10 ms | 8 | 8 | 8 | 8 | 0 | 56.24–59.66 | 0 |
| 1,000 ms | 8 | 8 | 8 | 0 | 8 | 56.03–58.73 | 1 |

Both runs had empty standard error. The coarse run reported only
`missed_helper`. All seven local tests passed. No CI or native macOS
result is claimed. These small control blocks do not establish latency
percentiles, overhead or a performance gain.

## Remaining evidence

Repeat both modes and the tests on native macOS. The driver only knows
its own direct children. It cannot discover detached or pre-existing
helpers, validate browser roles, or attribute CPU, memory, GPU or disk
activity. No WPR/ETW or Instruments System Trace was collected. Independently
reconcile process identities, creation times, exits and CPU with those OS
traces on each platform before using the browser protocol.
Edge, a minimal host and the full shell remain unmeasured here. Mac Edge
launches remain suspended under M04.
