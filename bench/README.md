# Performance probes

## Two-window recovery

[restore_workload.py](restore_workload.py) runs the hidden desktop
`--check-recovery` check with CPython 3.11+ on Windows or macOS. Use a
trusted executable that implements the check. Run once for a native smoke
test. Run three times against each extracted package and compare its
SHA-256 with the package report. Choose a new output file or omit
`--output` to print JSON. The last command needs no browser.

```sh
python -I -B -S -W error bench/restore_workload.py target/debug/rustriva.exe --runs 1
python -I -B -S -W error bench/restore_workload.py target/release/rustriva.exe --runs 3 --output restore-windows.json
python3 -I -B -S -W error bench/restore_workload.py target/release/rustriva --runs 3 --output restore-macos.json
python -I -B -S -W error -m unittest discover -s bench -p "test_restore*.py" -v
```

Each launch gets a fresh working directory, temporary home and fixture
port. The [desktop check](../crates/browser/src/host/windows/recovery.rs)
starts a separate writer that exits at a committed checkpoint without
running destructors. The launcher restores two windows with five placeholder
tabs sharing the same address. It must report zero loaded tabs, rejection
of a delayed title read and successful cleanup in a single result line. The
driver checks those fields, a successful exit, absence of the test profile
and regular Rustriva directory in the temporary environment, and removal
of its own scratch directory.

The [import listener](import_workload.py) must answer a control request
before launch and another 250 ms after exit. Every other connection fails
the trial, even a preconnect or a request for the control path. Any bytes
count as one request per connection. Only this loopback port and observation
window are covered. The listener cannot identify senders or detect traffic
to other destinations.

The native `restore_us` timer covers profile attachment and saved graph
readback. `project_us` starts immediately afterwards and includes building
both hidden windows, toolbar readback and the first state verification.
It ends before switching windows and testing the delayed title. Both timers
must be positive and fit together within the driver's monotonic launch-to-exit
interval. That interval includes process creation, the seed, the hidden
desktop check, stdout closure and shutdown. It excludes the
listener controls and post-exit grace period. The 90-second deadline includes
launch time. OS process creation can block. On timeout, the driver stops
the Windows job or the new macOS process group and allows five seconds to
reap the launcher.

### Helper coverage

The observer requests a 10 ms pause between polls. OS scheduling can
delay the next sample. It uses PID and creation time in memory only.
`distinct_descendants` includes the seed when observed. The sampled peak
and engine count are lower bounds. Read failures include exit races.

- **Windows.** The driver assigns the suspended launcher to a fresh
  [job](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)
  before resuming it. Each sampled process must still belong to that job.
  At least one `msedgewebview2.exe` must be observed. Job accounting
  supplies total descendants, the difference from the sampled count,
  aggregate user and kernel CPU time and peak committed bytes through
  launcher exit. CPU and memory include the launcher. Peak commit differs
  from resident memory. The report records active processes at exit and
  after the grace period. Closing the job terminates any remaining members.
- **macOS.** The observer follows
  [child links](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c)
  within the launcher's new process group. It counts matching
  `com.apple.WebKit.*` names. Services started by launchd or outside that
  group can escape attribution. An `unobserved` result leaves WKWebView
  coverage open and permits the recovery test to pass. No comparable job
  resource totals are available here.

Reports omit paths, ports, identifiers, raw requests, child output and
exception text. All launches count. The default is three runs, with 1 to 30
allowed. Exit 0 requires a complete series and matching executable hashes
before and after. Only complete reports include medians in milliseconds.
Exit 1 retains the first failed trial or a binary change. Exit 2 indicates
invalid usage or failure to prepare, verify or write the report. Keep build,
engine and machine details with the results. Sampling can miss short-lived
helpers. Engine roles, process coverage against an OS trace, visible input
and tab wake costs remain unverified. These runs support no browser speed
comparison.

## Reversible import

[import_workload.py](import_workload.py) runs the desktop `--check-import`
probe on Windows or macOS with Python 3.11+. Supply a trusted native build
that includes the check. Choose a new report file or omit `--output` to print
JSON. The last command tests the driver with synthetic Python children and
local sockets, without a browser.

```sh
python -I -B -S -W error bench/import_workload.py target/release/rustriva.exe --runs 3 --output import-windows.json
python3 -I -B -S -W error bench/import_workload.py target/release/rustriva --runs 3 --output import-macos.json
python -I -B -S -W error -m unittest discover -s bench -p test_import_workload.py -v
```

Each run uses a fresh process, working directory, temporary home and
loopback port. The desktop embeds that port in its synthetic input. Its
single result must confirm three folders, four favorites, one skipped link,
two layouts, four tabs and zero active batches after undo. The desktop
checks the UI and readback. The driver validates the reported counts and
timings, exit status, removal of the disposable profile, absence of the
regular profile in the temporary home and final scratch cleanup.

The driver sends one HTTP control before launch and another after a 250 ms
post-exit observation window. Both must receive the expected response on
the same listener. Every other accepted TCP connection fails the trial,
including an idle preconnect. The server counts any data as one request
and closes the connection, regardless of method or path. A favicon or
subresource fetch therefore fails too. These counters cover only the
fixture port during the observation window. They cannot attribute traffic
to a process, detect requests to other destinations or prove network
isolation.

All launches count, including the first. The default is three runs, with
1 to 30 allowed. The desktop reports apply, same-process reopen and undo
in microseconds. The driver's monotonic launch-to-exit time includes process
creation, the whole native check, stdout closure and shutdown. It excludes
the control requests and post-exit wait. The 50-second timeout starts after
process creation. On timeout the driver kills only its child and allows
five seconds to reap it. OS process creation can block.

Exit 0 requires a complete series and matching executable hashes before and
after. Only complete reports have medians in milliseconds. Exit 1 retains
the first failed trial or reports a binary change. Exit 2 indicates invalid
usage or failure to prepare, verify or write the report. Reports omit
paths, ports, process IDs, raw requests, child output and exception text.
Keep the build revision, compiler settings and engine version with the
report. Cache state and background load can vary. This small synthetic
workflow measures neither restart recovery nor live migration. It provides
no process-tree resource measurements or browser speed comparison.

## Bounded tab workloads

[workloads.py](workloads.py) exercises the actual hidden Wry browser using the
[stdio client](../tools/smoke-browser.py). Use a trusted release executable
on Windows or hosted macOS and Python 3.11+. From the repository root run
the applicable command. Each output file must be new. Omit `--output` to
print JSON instead. The last command checks the harness offline.

```sh
python -I -B -S -W error bench/workloads.py target/release/rustriva.exe --role release --runs 3 --output perf.json
python3 -I -B -S -W error bench/workloads.py target/release/rustriva --role release --runs 3 --output perf.json
python -I -B -S -W error bench/workloads.py local/phase-2-integration/windows-x64/rustriva.exe --role previous --capacity 48 --runs 3 --output previous.json
python -I -B -S -W error -m unittest discover -s bench -v
```

Each block launches one fresh process per tier, then another for the
engine check. Even blocks reverse tier order. All blocks count, including
the first. Use `--runs 1` for smoke or up to 30 blocks. Each launch has
its own loopback server, working directory and disposable browser data.
The MCP allowlist contains that server's origin only. This does not isolate
all network traffic. The report retains timings, counts, platform, binary,
script and fixture hashes. Keep compiler, revision, lockfile, engine build
and host conditions with the report. Cache and background load can vary.

Use `--role release` for the package under test, `--role previous` for the
comparison build and the default `standalone` for an independent run. The
caller supplies this label. Verify the executable hash against the actual
build, including when both builds use the same path at different times.
Only the bounded tab workload accepts this flag.

| Logical tabs | Workspace sizes | Pages loaded | Blank tabs |
| ---: | --- | ---: | ---: |
| 1 | 1 | 1 | 0 |
| 10 | 4 / 3 / 3 | 3 | 7 |
| 48 | 16 / 16 / 16 | 3 | 45 |
| 50 | 17 / 17 / 16 | 3 | 47 |
| 100 | 34 / 33 / 33 | 3 | 97 |
| 128 | 43 / 43 / 42 | 3 | 125 |

The default expects rejection of tab 129. With `--capacity 48` the probe
requires rejection of tab 49 and lists 50, 100 and 128 as excluded. Earlier
rejections fail the run. The driver checks ordered, distinct native session
IDs and selection, then navigates only the first tab of each workspace.
The other tabs remain blank with no address. They represent neither sleeping
pages nor restored addresses. These tiers stay below the 48-view cap and
cannot establish the cost of 48 or more loaded views.

### Reading the report

- **Startup** spans process creation, initialization, tool discovery and
  verification of one blank tab. The tier is created afterwards. The first
  fixture GET includes this setup. Neither marker measures visible input.
- **Navigation** starts at each navigate request. Each entry gives elapsed
  time through acknowledgement, the expected document and the post-click
  DOM echo. The same address serves distinct 150-byte documents in order.
  Each document must retain its own changed button. Snapshot probes target
  20 ms between starts. The harness checks the exact fixture response count
  after shutdown. It has no general network observer.
- **Workspace selection** starts on A. After one second without driver input,
  the two measured selections A to B and B to A end at the retained DOM
  response. Separate checks revisit C and A and verify order, selection and
  addresses. The single-tab trial has no switch. No discarded page wakes.
- **Save and reopen** runs the [native engine check](../crates/browser/src/host/check.rs)
  once per block. Its time covers process launch through exit, two live views
  of a duplicate URL, a delayed title, SQLite save and reopen of three tabs
  in the same process, and a lazy toolbar restore with no additional fixture
  navigation. MCP does not save. There is no separate restore timer, restart
  recovery or scaled restore measurement.

[Host samples](host_metrics.py) cover **only the launched Rustriva process**
in MCP trials. The driver checks PID and creation time without exporting them.
It reads counters at the blank layout, after loading, after idle and after
the retention checks. Windows reports [private commit and working set](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex)
and [user plus kernel CPU](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes).
macOS uses [rusage_info_v0](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/resource.h)
for physical footprint, resident size and user plus system CPU with the
[Mach timebase](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/task.c).
CPU is cumulative except for the idle delta over the actual elapsed window.
A zero delta can reflect counter granularity. Memory samples are snapshots.
WebView helpers, GPU, renderer and shared services are outside the measured
scope. Never compare these values to whole-browser totals or across OSes.

### Interrupted runs

With `--output`, the harness publishes a complete JSON document before the
first trial, at phase transitions and on exit. Use a fresh path on a local
filesystem supporting hard links and atomic replacement. The first snapshot
claims the path exclusively. Later writes replace the harness's own snapshot.
No trial resumes or retries. Without a file, stdout only carries the final
report. Checkpoint I/O can affect startup, elapsed times, host samples and
timeouts. Keep the same harness and output mode for paired measurements.

Read `role`, `binary_sha256`, `harness_sha256` and `stage` first. The last
block contains the active or failed MCP row with `requested_tabs`, or the
separate `engine_check` row. Its `phase` identifies the last operation.
`exit_code` stays null until observed. `kill_requested` distinguishes a
harness intervention from a natural exit. `shutdown_ns` spans the stdin
close request to observed MCP exit. The [shared stderr reader](../tools/smoke-browser.py)
exports only fixed labels, including `empty`, `unrecognized` and
`agent_directory_busy`. A failed read is `unavailable`. The harness checks
for an agent directory before removing its outer disposable directory.

| Result | Interpretation |
| --- | --- |
| Exit 0, `complete: true` | All checks passed and executable and harness hashes stayed stable. Only this result has medians. |
| Exit 1, `failed` | The first failing observation or changed hash stops the series. Missing telemetry, failed diagnostic capture and residual agent directories invalidate it. |
| Exit 2 | Invalid arguments, setup, verification or report I/O failure. A failed write may leave only the preceding snapshot. |
| Exit 130, `interrupted` | A handled interruption preserves the observations available after child cleanup. |
| `running` after termination | An abrupt stop may leave the last published phase. Missing outcomes are unknown. |

The MCP exercise budget is 90 seconds after launch, with 20 seconds per
navigation and 10 seconds for EOF shutdown. The native engine check has a
50-second budget. Budget expiry fails the trial even when a forced exit
returns a code. Do not compare incomplete series.

### Windows shutdown controls

On local Windows x64, three rotating rounds with the archived 0.2, 0.3
and 0.4 packages each exercised 10 tabs, 50 tabs and the native engine
check in separate disposable directories. All 18 MCP and nine engine
processes exited 0 with empty stderr and no remaining agent directory.
The archived binaries differ from the failed same-runner rebuilds.
In a separate 0.2 control, holding a synthetic file open inside the agent
directory through stdin closure at 50 tabs produced exit 1 and
`agent_directory_busy` after 4.107 seconds. All three fixture responses
had completed. The outer directory was removed after releasing the handle.
This reproduces one failure mechanism. Both hosted causes remain open.

### Windows 0.1.0 reference

The [previous release report](windows-phase2.json) covers three blocks on
Windows x64 build 26300, CPython 3.11.9, executable SHA-256
`fa9301e122fb22d2b1d0902cdc0c4c026734f028161998b90be8bfad2cead8c2`.
All nine MCP trials and all three native checks passed. The previous binary
rejected tab 49 every time. Times below are medians in milliseconds.

| Tabs | Launch to blank | First navigation to click echo | A to B | B to A | Host private commit after idle (MiB) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 343.413 | 69.004 | n/a | n/a | 4.918 |
| 10 | 340.195 | 104.573 | 5.610 | 5.984 | 5.188 |
| 48 | 335.695 | 73.121 | 6.000 | 7.535 | 5.219 |

Median engine check time was 1,085.488 ms. Idle CPU deltas were zero in
eight sessions and 31.25 ms in one 48-tab session. These short runs establish
reproducibility only. Full performance validation
still requires matched hardware and workloads, process tracing, observer
calibration, sustained idle runs, visible input and independent replication.

### Separate Edge fixture

Use the [paired local page probe](../tools/compare-local-pages.py) for a
different, single-document workload. On Windows run
`python -I -B -S -W error tools/compare-local-pages.py --run target/release/rustriva.exe`.
It checks the Microsoft signature and profile policy before launching a
fresh Edge Stable profile. On hosted Apple silicon use only the verified
extracted package through the probe's hosted entry point. The M04 hold
still applies to the MacBook installation. The page proof is shared within
each pair. Edge headless startup and Rustriva MCP startup follow different
control paths. Keep this result separate from the tab suite. Neither
experiment establishes a browser speedup.

## Hidden MCP startup

[startup.py](startup.py) measures one native Rustriva process and its first
useful synthetic document through stdio MCP. Run from the repository root
with Python 3.11+ on a Windows or macOS desktop. Supply an existing trusted
executable. Use `python3` on macOS and omit `.exe`.

```sh
python -I -B -S -W error bench/startup.py local/phase-2/windows-x64/rustriva.exe
python -I -B -S -W error bench/startup.py target/release/rustriva.exe
```

Each command is a separate series. The first path was used for the Windows
checkpoint below. Use the second command after an integrated release build
with the default Cargo target directory. Record the actual binary hash and
build settings for each run. The harness does not build or replace the app.

One warm-up precedes 30 sequential measured launches. Each uses a new
working and temporary directory, a disposable browser context and one
loopback HTTP origin on an ephemeral port. The same 150-byte document is
served with caching disabled. Only the child receives the temporary paths
and necessary Windows system directory variables. The [smoke client](../tools/smoke-browser.py)
handles JSON-RPC. The driver's monotonic `perf_counter_ns` markers are
cumulative from `launch_request`, immediately before process creation.

| Marker | Observation by the driver |
| --- | --- |
| `launched` | Process creation and stdio pipe setup returned. |
| `mcp_discovered` | MCP initialization, initialized notification and tool discovery succeeded. |
| `first_command` | The first browser tool returned one active blank tab. |
| `navigate_request`, `navigate_ack` | Navigation was requested and acknowledged for that tab. A commit can occur later. |
| `document_seen` | A snapshot matched the fixture title, text and single Start button. |
| `click_ack`, `dom_echo` | MCP accepted a click using the fresh control index. A subsequent snapshot showed the expected changed text and button name. **The latter is the document endpoint.** |
| `exited` | After verifying the same active tab and exact address, the driver closed stdin and observed process exit. |

Each snapshot phase probes immediately, then targets 20 ms between probe
starts without overlapping requests. Scheduling, IPC and validation affect
the observed times. One successful fixture response, a clean exit and
scratch cleanup are required. The interaction budget is 15 s from launch
request. OS process creation can block. After 10 s waiting for EOF shutdown
the driver kills only its own child and waits up to 5 s. A failure stops
the series with exit 1 and retains the failed row. Only a complete series
with matching executable hashes before and after has a summary and exits
0. Invalid usage or inability to verify the run exits 2. JSON omits paths,
ports, PIDs and page or tool replies.

### Windows MCP checkpoint · 2026-12-14

[Ordered samples and SHA-256 digests](windows-startup.json) from the supplied
Windows x64 executable on build 26300, CPython 3.11.9, WebView2 development
host. The executable's source revision, compiler flags and engine build
were not independently established. The clock reported 100 ns resolution.
The warm-up and all 30 measured launches passed with one fixture response
each. No samples were excluded. Times in ms use nearest-rank p95 and the
inclusive interquartile range.

| From launch request to | Median | p95 | IQR |
| --- | ---: | ---: | ---: |
| Process and pipes | 4.379 | 5.021 | 0.250 |
| MCP discovery | 266.375 | 307.522 | 19.299 |
| First browser tool | 269.588 | 310.778 | 19.103 |
| Matched document | 326.902 | 372.621 | 18.365 |
| Verified click response | 329.137 | 376.021 | 20.237 |

The click response ranged from 310.958 to 393.458 ms. Exit occurred as
late as 1,417.539 ms from launch and is outside the document endpoint.
This hidden test exercises DOM input through MCP. Visible keyboard echo,
frame presentation and user-perceived readiness require separate replays.
OS cache state and background load were uncontrolled. No helper inventory,
OS trace, memory, CPU, Edge, minimal host or macOS result was collected.
The comparative protocol
and PERF-02 acceptance checks remain open.

## PERF-01 · Short-lived helper calibration

This is the synthetic part of P01.
It checks whether a sampler sees a known set of direct children. **Browser
comparisons remain blocked.** No browser, profile, network service, process
inventory, external package or temporary file is needed.

### Run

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

### What the counts mean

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

### Windows evidence · 2026-12-14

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

### Remaining evidence

Repeat both modes and the tests on native macOS. The driver only knows
its own direct children. It cannot discover detached or pre-existing
helpers, validate browser roles, or attribute CPU, memory, GPU or disk
activity. No WPR/ETW or Instruments System Trace was collected. Independently
reconcile process identities, creation times, exits and CPU with those OS
traces on each platform before using the browser protocol.
Edge, a minimal host and the visible shell remain unmeasured here. Mac Edge
launches remain suspended under M04.

## Integrated Windows release

The [second sample](windows-integrated.json) records the integrated Windows
x64 binary identified by SHA-256 `fa9301e122fb22d2b1d0902cdc0c4c026734f028161998b90be8bfad2cead8c2`.
The warm-up and all 30 measured runs passed. Launch to the verified click
response took 329.350 ms at the median and 394.770 ms at p95. This measures a
hidden client using stdio and a local fixture. No visible startup, resource
usage or comparative Edge result follows from these timings.
