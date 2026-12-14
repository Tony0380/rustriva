# Browser architecture

**Product targets · Windows and macOS.** Keep workspace behavior, migration, and persistence in Rust. Use desktop Chromium as the compatibility baseline. First test whether the Chromium Embedded Framework (CEF) exposes enough control over native tabs and windows. Maintaining a Chromium fork becomes an option only if that test fails and we can sustain engine updates.

The [development browser](../crates/browser/src/host.rs) uses Tao for desktop windows and Wry for WebView2 on Windows and WKWebView on macOS. This lets interface and agent work proceed while [CEF qualification](../native/cef/README.md) runs separately. The inspector remains usable without a browser runtime.

See the host investigation, platform matrix and runtime contracts for the selection gates on both platforms.

## Engine options

| Candidate | Advantage | Deciding constraint |
| --- | --- | --- |
| [CEF](https://chromiumembedded.github.io/cef/architecture) with [cef-rs](https://github.com/tauri-apps/cef-rs/tree/6c4b3df07387a600a2dc77e0a8cf2f4c87cdcb46) | Rust can host packaged Chromium binaries. Chrome style retains many native browser features. | A Chrome-style window can host at most one Chrome-style BrowserView. Windowless rendering requires Alloy. Test native tab control first. |
| Desktop Chromium, `//chrome` | Direct access to tab models, profiles, extensions, developer tools, and process management | Substantial C++ integration, build costs, and continuous maintenance of local changes |
| [WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/browser-features) | A Windows integration experiment with an Evergreen runtime maintained by Microsoft | Edge profile sync is disabled. Embedded web sign-in restrictions and extension distribution affect compatibility. |
| [Servo](https://book.servo.org/embedding/lts-release.html) | A largely Rust engine and an opportunity to contribute upstream | Evolving APIs, best-effort LTS, and documented risks for arbitrary web content. Evaluate on a separate research branch. |

The Chromium path retains Blink and V8. A full engine rewrite would also need the DOM, CSS, layout, JavaScript, WebAssembly, networking, media, accessibility, site isolation, developer tools, and extensions. Evaluating a Rust engine separately makes it possible to distinguish browser behavior changes from engine regressions.

### First experiment with CEF

The [CEF runtime definitions](https://github.com/chromiumembedded/cef/blob/master/include/internal/cef_types_runtime.h) constrain how native Chrome-style views can be combined. Verify that Rustriva can observe and control the hosted browser's own tabs. Creating a separate Chrome-style view for each tab in one window would conflict with that limit.

Use native windows with the sandbox enabled. Open, select, reorder, transfer, and close tabs across two profiles and three workspaces. Exercise a Manifest V3 extension with a popup and test recovery after a crash. Check installation, permissions, updates, and store terms separately from loading an unpacked extension.

Evaluate a desktop Chromium fork if controlling native tabs depends on private interfaces, required window behavior is unavailable, or essential extensions require weaker protections. Reject a design that needs the sandbox disabled.

### Chromium integration

Keep `WebContents`, `TabStripModel`, Views, native profiles, renderers, networking, GPU processes, and site permission handling in Chromium. Give browser code a narrow interface to Rust. The [Chromium Rust guide](https://chromium.googlesource.com/chromium/src/+/main/docs/rust/README.md) describes GN's `rust_static_library`, `cxx` for interoperability, and Mojo for separate services. Keep Cargo as the fast path for domain tests. Verify each dependency in the Chromium build before integrating it.

The [Windows build instructions](https://chromium.googlesource.com/chromium/src/+/main/docs/windows_build_instructions.md) call for at least 100 GB of free NTFS storage and 8 GB of RAM, with more than 16 GB recommended. Before choosing a fork, measure clean builds, incremental builds, testing, signing, and emergency releases on a dedicated runner. Track a small patch set against a pinned upstream revision.

### WebView2 and Servo experiments

Microsoft's [WebView2Browser sample](https://github.com/MicrosoftEdge/WebView2Browser) provides a useful window management reference. [AddBrowserExtension](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2profile7) accepts local unpacked extensions when the capability is enabled. [Runtime distribution](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution) assigns update responsibility to Microsoft for Evergreen and the distributor for Fixed Version. Review the [applicable runtime terms](https://developer.microsoft.com/en-us/microsoft-edge/webview2/), including the application's added functionality and end-user obligations, before distribution.

Start Servo testing with a controlled web corpus. Require evidence for isolation, accessibility, authentication, media, and extensions in priority workflows. Use synthetic profiles and test identities only.

## Component boundaries

```text
Local toolbar ──┐
                ├── Rust UI thread ── tab views ── WebView2 or WKWebView
MCP session ────┘          │
                           └── explicit save ── SQLite (regular mode only)

Favorites HTML or session JSON ── read-only inspector ── coverage and counts
```

| Component | Role in the development build |
| --- | --- |
| [Browser](../crates/browser/src/host.rs) | Owns [regular and temporary windows](../crates/browser/src/host/windows.rs), one local toolbar per window and a separate view per loaded tab. Remote pages have no toolbar command handler. |
| [Desktop](../crates/desktop/src/lib.rs) | Provides command names, keyboard mappings and locale resources. The toolbar exposes a subset of the catalog. |
| [Core](../crates/core/src/lib.rs) | Defines web addresses, workspace models, identities and validation for delayed operations. |
| [Store](../crates/store/src/lib.rs) | Commits ordered window graphs through one writer per profile with a revision and replay receipt. |
| [MCP](mcp.md) | Dispatches opt-in agent commands over stdio or authenticated loopback HTTP. Agent mode uses a temporary context with no layout database. |
| [Import](../crates/edge-import/src/lib.rs) and [inspector](../crates/inspect/src/main.rs) | Read specified inputs offline. The library tracks original occurrences and unavailable categories. The CLI reports counts. |
| Transfer | Maps explicit inputs to ordered items. A [desktop worker](../crates/browser/src/host/worker.rs) serializes reviews and commits to an independent SQLite ledger. The toolbar receives counts, opaque handles and status codes. Item review also exposes bounded titles and origins. |
| Identity and trust | Test capability, cancellation, diagnostics and build routing contracts with synthetic inputs. Live account and policy services remain future integrations. |

Version 0.5 keeps profile 1 under `%LOCALAPPDATA%\Rustriva\Preview-0.2` or `~/Library/Application Support/Rustriva/Preview-0.2`. Profile 2 uses the sibling `Preview-0.4-Profile-2`. Each has a separate `Desktop-0.4` graph, `Imports` collection, optional Favorites database and engine storage. Process policy is immutable during each launch. Native shortcuts carry view lifetime and activation identity. Windows uses separate WebView2 directories. macOS 14 and later uses two WebKit identifiers. Disposable checks, private windows and agents use temporary storage.

The window controller restores up to eight windows per profile. Each supports 16 workspaces, 128 logical tabs and 48 loaded views. Layouts are saved automatically, including full addresses and query strings without application-level encryption. Reopening restores placeholders until the user submits an address. Page history and form contents stay out of the layout. **Save** requests a fresh read of loaded addresses in that window.

Imported layouts have no live views. A local review binds consent to the regular profile and policy. Only a separate confirmed open can launch a single item in a disposable window. Agent sessions cannot request these operations.

### State ownership

**The engine** owns live pages, HTTP sessions, cookies, site storage, processes, isolation, certificates, and permission prompts. Give each profile its own browser context. Never open Edge's live profile directory.

**Rustriva** owns workspace identity and the desired tab arrangement. [Layout format v3](../crates/browser/src/saved.rs) persists workspace, group and tab IDs, the highest number issued, pin and group state, selection, interface language and compact mode. IDs belong to one profile. Duplicate URLs and names remain distinct. Closing the highest numbered tab does not release its ID for reuse after saving. Native views, titles, agent control indices and callbacks are excluded from the record.

The reader verifies the stored revision and receipt. It upgrades v1 positions or v2 identities in memory and writes v3 only on an explicit save. Version 0.2 opens a separate directory so the previous preview retains its original profile. Do not copy a v3 layout to a v1 or v2 build. The normalized profile store has its own schema and recovery copy. Its migration is an explicit library call, outside the desktop startup path. The [core reducer](../crates/core/src/reducer.rs) validates multi-window candidates separately. The desktop currently keeps one layout per workspace.

**The bridge** carries profile, window, workspace, tab, generation, and operation IDs with commands and events. Discard delayed responses after a switch. Checking only the current workspace ID misses a switch from A to B and back to A. The [core contracts](../crates/core/tests/contracts.rs) exercise generations and stale receipts. The [desktop controller](../crates/browser/src/engine.rs) treats native notifications as hints. The UI thread reads the selected view and accepts only the latest title and document operations for that activation. Switching away and back invalidates both reads. Full multi-window reconciliation, close vetoes and loss recovery remain open.

**Recovery** keeps a reference to the native session and a verifiable layout. Assign a single owner for reopening tabs so native session recovery and Rustriva cannot both open the same page.

### Persistence and conflicts

Store workspaces, windows, groups, ordered tabs, the active selection, and import batches per profile. Use foreign keys. Move tabs across workspaces in one transaction. Restoring an older session must respect subsequent deletions. Private windows never enter persistent storage.

For optional Rustriva sync, version each object and make each operation safe to repeat. Resolve concurrent moves, deletions, and offline edits explicitly. Preserve both versions when a conflict requires a user decision. Design encryption, key distribution, device revocation, data export, and deletion before enabling replication.

## Localization

The browser must support multiple interface languages. Keep English as the source language for development and the fallback language for the desktop interface. The first acceptance tests should exercise English and Italian. Both are proposed test locales, and no desktop language packs ship with the CLI.

- Store complete messages under stable English keys in locale-specific resources. Support plural rules, date and number formatting, keyboard access, and translated accessibility labels. Avoid concatenating translated fragments.
- Let users override the operating system language. Resolve the preferred locale, its base language, then English for missing strings. Test long labels and right-to-left layouts.
- Keep interface language separate from the website language list, spell checking, and translation preferences. A display language change must leave imported names, addresses, page titles, workspace IDs, and session files unchanged.
- Keep the developer CLI, logs, serialized field names, and source documentation in English. A localized interface maps structured errors to translated copy without parsing developer messages.

## Security and operations

1. Preserve sandboxing, site isolation, engine updates, and TLS validation. Keep privileged browser commands unavailable to arbitrary pages. Isolate internal pages from remote content.
2. Treat import files as untrusted. Never navigate during inspection. Add generative tests for malformed inputs and limits on memory, entry count, and field length before accepting unrestricted real-world exports.
3. Produce signed packages, a dependency inventory, and build provenance. Verify versions and signatures, test schema-compatible rollback, and rehearse emergency patches. [Chrome Stable](https://developer.chrome.com/blog/chrome-two-week-start) has used a two-week release cycle since version 153.
4. Review the [Chromium license](https://github.com/chromium/chromium/blob/main/LICENSE), [CEF license](https://github.com/chromiumembedded/cef/blob/master/LICENSE.txt), third-party notices, and [Servo licensing](https://github.com/servo/servo) as applicable. Evaluate codecs, DRM, reputation services, [Google APIs](https://www.chromium.org/developers/how-tos/api-keys/), and extension distribution independently. Access to source code does not grant access to vendor services.

[Migration and identity](migration.md) · [Validation](validation.md) · [Overview](../README.md)
