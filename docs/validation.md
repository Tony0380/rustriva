# Validation and release criteria

## Native browser checks

Run these commands from the repository root with Python 3.11+ and the [desktop prerequisites](../README.md#quick-start). Use `python3` on macOS and omit the `.exe` suffix there.

```sh
cargo build --locked -p rustriva -p rustriva-inspect
target/debug/rustriva.exe --check-shell
python -I -B -S tools/smoke-browser.py target/debug/rustriva.exe
python -I -B -S tools/check-isolation.py target/debug/rustriva.exe
python -I -B -S tools/check-profiles.py target/debug/rustriva.exe
python -I -B -S tools/check-open.py target/debug/rustriva.exe
python -I -B -S -W error tools/check-desktop.py target/debug/rustriva.exe
python -I -B -S -W error tools/rehearse-update.py --output target/rehearsal.json
python -I -B -S -W error bench/restore_workload.py target/debug/rustriva.exe --runs 1
python -I -B -S -W error bench/import_workload.py target/debug/rustriva.exe --runs 1
```

The first check opens the bundled toolbar in a temporary window, tests workspace and tab edits, switches to Italian and compact mode, saves and reopens the SQLite record. It requires the new workspace to contain a pin, a collapsed green group and a separate active tab. The second starts a loopback fixture and runs `--check-engine PORT` in a temporary profile. Two different documents with the same URL open in separate workspaces. The [probe](../crates/browser/src/host/check.rs) withholds an actual title read until the first workspace becomes active again. It requires rejection of that result, then saves both layouts, drops the content views, reopens SQLite and checks the restored toolbar. Exactly two fixture requests are allowed. This is a store reopen in the same window. A separate [process test](../crates/browser/src/saved.rs) covers interruption after an explicit save.

The harness then drives all 14 [MCP tools](mcp.md) over both stdio and authenticated loopback HTTP and checks actual DOM changes, redirect destinations, same-document URL readback, a controlled HTTP 410 document, history, stale controls after a new snapshot or workspace switch, disallowed addresses and fresh-session isolation. The isolation check opens simultaneous disposable sessions and a fresh successor. It reports page-initiated network side effects separately from the result of navigation controls. Neither check uses an Edge profile. These checks do not cover the OS accessibility tree, signed packages or public website compatibility.

The [desktop probe](../tools/check-desktop.py) refuses denied or malformed activations before storage. A separate regular fixture selects profile 2, opens a loopback page and a favorite, and checks edits, stale writes and workspace transfer. The controller builds 44 additional blank tabs without sending UI events. A fresh process reads both toolbars and the retained favorite. The listener must observe only the two explicit page loads and its two controls. The Mac fixture uses a visible window and posts a synthetic F6 only to that process. The update rehearsal requires a fresh output path and never installs a package.

The [import workload](../bench/import_workload.py) uses the bundled English and Italian toolbar, two positive listener checks and a temporary collection. It cancels one review, imports two batches, undoes both and requires zero browser connections to the fixture. The test substitutes synthetic input for the native file chooser. It does not measure unrelated network traffic. Separate transaction tests exercise writer exits, replay and conflicting edits.

The profile checks verify synthetic cookies and storage across simultaneous views. The [open probe](../tools/check-open.py) withholds confirmation until its listener reports zero connections, then expects one isolated document request. The [restore workload](../bench/restore_workload.py) interrupts a separate writer after commit, checks the two native toolbars, rejects a stale move and a delayed title read and counts fixture contacts. For failures during a transaction, run `cargo test --locked -p rustriva-store desktop`.

The latest handoff separates local results, independent [CEF checks](../native/cef/README.md), hosted [workflow runs](https://github.com/Tony0380/rustriva/actions) and outstanding device tests.

For the packaged binaries use the phase three procedure. It requires Python 3.11+ for the workload suite.

## First end-to-end test

**Transfer a workspace and reopen it after restarting the browser.** Use authorized test profiles in both applications. Record the expected layout by hand before capture.

1. In profile A, create a workspace with a pinned tab, two groups of different colors, one collapsed group, an active tab, and two tabs sharing a URL. Open a regular window and leave a second workspace closed. In profile B, create a workspace with the same name but different tabs. Add an InPrivate window using synthetic data.
2. Export favorites with empty folders, Unicode titles, and duplicates. Compare the parsed tree with the inventory. Account for each exclusion.
3. In a development extension limited to the test profile, record which fields `windows`, `tabs`, and `tabGroups` expose. Check visibility of the closed workspace and saved groups. Repeat after explicitly opening that workspace. Exclude private windows.
4. If the workspace name or ID is missing, request an explicit association. Record assisted migration and automatic discovery as distinct outcomes.
5. Compare the preview with the inventory, then apply it to an empty Rustriva profile. Restart, switch workspaces, close, and reopen. Check tab order, duplicates, groups, names, colors, active selection, and pins.
6. Import the same batch again, interrupt a second import midway, and test undo and recovery. Require zero unintended duplicates, cross-profile changes, or writes to the source by the importer.

Every item claimed as supported must match the reference. Count exclusions separately. If the API cannot expose a category, report that gap explicitly.

## Compatibility tests

| Area | Scenarios to exercise |
| --- | --- |
| Navigation | Back, forward, reload, address bar, search, popups, external links, downloads, PDF, printing, and restoration |
| Tabs | Vertical and horizontal tabs, windows, dragging, pinning, muting, groups, split screen, reopen closed tab, shortcuts, and restart |
| Workspaces | Blank and populated creation, recent ordering, rapid A-B-A switching, multiple windows, color, deletion, separate profiles, and late events |
| Web and media | Targeted [Web Platform Tests](https://web-platform-tests.org/), Outlook, OneDrive, Teams via WebRTC with microphone and screen sharing, protected video, and GPU acceleration. Record technical support, permissions, and licensing separately |
| Accounts | Test MSA and Entra identities, MFA, cancellation, denied consent, passwordless sign-in, switching, noncompliant devices, expiry, logout, and revocation. Test website login, account linking, SSO, and Edge Sync independently |
| Extensions | One MV3 extension with a popup, service worker, and content script, a password manager, and a content blocker. Verify installation, permissions, operation, updates, and removal |
| Accessibility | Keyboard-only use, focus after switching, Narrator on Windows, VoiceOver on macOS, high contrast, zoom, and mixed-scale displays |
| Localization | Switch English and Italian, change the OS language, simulate missing translations, and test plural forms, long labels, and right-to-left layouts. Preserve website preferences and imported data |
| Security and privacy | Sandbox, site isolation, separate profiles, permission prompts, TLS, download handling, data deletion, private browsing teardown, and signed updates |
| Microsoft services | Check SmartScreen, tracking prevention, Copilot, translation, read-aloud, wallet, enterprise policies, and IE mode separately. Disclose every unsupported feature |

## Performance

Measure application overhead separately from page execution. Compare Edge Stable, the candidate, and, where possible, a minimal shell built against the same Chromium revision. Use release builds on the same machine with consistent power settings, OS, resolution, profiles, extensions, and page corpus. Record engine versions and background activity.

Run one series with product defaults and another with comparable settings. Publish both. Include all child processes and identify each process by PID and creation time. Separate repeatable local pages from variable online services.

| Workload | Primary measures | Controls |
| --- | --- | --- |
| Startup with no surviving processes and a warm launch | First accepted input and first usable page | Record cache state, Edge Startup Boost, and already-running background processes |
| 1, 10, and 50 tabs across three workspaces | Aggregate private memory, peak usage, idle CPU, and process count at 60 seconds and 10 minutes | Include rendering, GPU, utility, and extension processes. Avoid double-counting shared pages |
| Resume a 50-tab workspace | Active-tab interaction time, p95 tab reactivation latency, and network requests | Check the last restored tab, unsent forms, position, and audio |
| Video calls, sharing, and playback | CPU, GPU, energy where measurable, frame drops, and latency | Match codec, resolution, and duration. Protect active audio, calls, and downloads from suspension |
| Import 1,000 and 10,000 favorites | Runtime, peak memory, eligible and excluded entries | Use the same input tree and verify structure. Report reader results separately from browser results |

For latency, alternate candidates and collect at least 30 runs per condition. Report median, p95, variability, and anomalies. For sustained workloads, run at least five sessions per candidate and publish individual samples. Retain sanitized raw measurements and use system-level traces such as [Windows Performance Recorder](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-recorder).

### Proposed performance targets

Require zero data loss and all protections enabled. Aim for at least 15% lower private memory with 50 tabs after 10 minutes. Keep p95 startup and reactivation latency within 10% of Edge, with no critical functional regressions. Agree on these targets before testing. Treat differences within measurement variability as inconclusive. The targets are proposals, and no comparative browser measurements exist yet.

### Experiments to isolate

- Restore the active tab first and create other views on demand. Compare the time to use the first and last tab with Edge.
- Freeze or discard eligible tabs only. [Edge distinguishes sleeping from discarding](https://www.microsoft.com/en-us/edge/features/sleeping-tabs). Verify page state on wake, media exceptions, and resource use.
- Batch layout writes and measure the maximum state loss after a crash. Persist explicit user actions before acknowledging them.
- Reduce string conversions and copies across the Rust and C++ boundary where traces show a measurable cost. Repeat the same scenario after each change.

## Release criteria

| Stage | Evidence required to proceed |
| --- | --- |
| 0 · Prototype | Local checks complete for the documented readers and in-memory model. External dependencies and limitations recorded |
| 1 · Interoperability | Migrate a test workspace, distinguish assisted and automatic discovery, validate Microsoft sign-in, and resolve the requirement for Edge Sync |
| 2 · Engine | Exercise CEF Chrome style with the sandbox enabled. Evaluate desktop Chromium if CEF lacks required controls |
| 3 · Local browser | Navigation, per-profile persistence, V2 workflows, selected extensions, reversible migration, and crash recovery |
| 4 · Performance and maintenance | Reproducible benchmarks, two consecutive engine updates, and a signed emergency update drill. Proposed target of 24 hours from upstream availability |
| 5 · Distribution | Review redistribution terms, security, accessibility, signing, updates, branding, and disclosed limitations. Review any cloud service separately |

Keep the browser in a controlled test environment if timely patching cannot be sustained. If two-way Edge Sync is mandatory, stage 1 stays open until authorized access is demonstrated, even when local migration succeeds.

[Feasibility](feasibility.md) · [Migration and identity](migration.md) · [Architecture](architecture.md) · [Overview](../README.md)
