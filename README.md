<p align="center">
  <img src="assets/rustriva.png" width="104" height="104" alt="Rustriva logo">
</p>

<h1 align="center">Rustriva</h1>

<p align="center">An independent rewrite of Microsoft Edge in Rust for Windows and macOS.</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/architecture.md">Architecture</a> ·
  <a href="docs/mcp.md">Agent integration</a> ·
  <a href="docs/migration.md">Migration</a>
</p>

**Developer preview.** Rustriva brings Edge-style tabs and workspaces to a Rust browser shell with built-in MCP support. The current build renders pages with WebView2 on Windows and WKWebView on macOS. Use test data while the browser is in development.

## Features

- Navigate with an address bar, back, forward and reload. Switch between English and Italian.
- Create, rename and delete workspaces. Pin and reorder tabs, organize them in colored groups and collapse groups you want to set aside.
- Work across multiple windows in two local profiles, or open a temporary private window. Move unloaded tabs and workspaces between windows.
- Save, rename and open local favorites independently in each regular profile.
- Use vertical tabs, view two loaded tabs side by side, read article text and reopen pages from local history.
- Restore window layouts, active tabs, language and compact mode automatically. Restored pages load on demand.
- Open **Options → Settings** or enter `rustriva://settings` for startup, search, page zoom, contrast, density and import. Search suggestions and automatic searches are off. You can opt in to submit a search to DuckDuckGo or Bing from the address bar.
- Control an isolated browser session through 14 built-in [MCP tools](docs/mcp.md) over stdio or authenticated loopback HTTP.
- [Import Edge favorites and saved Rustriva sessions](docs/migration.md) into a separate local collection. Browse individual items, open a page in isolation or undo a batch.

## Quick start

When a packaged Developer Preview is available, follow the [installation guide](docs/preview.md). For a source build, use the commands below.

Install [Rust stable](https://rustup.rs/). On Windows, install the MSVC C++ build tools, Windows SDK and WebView2 Runtime. On Apple silicon, use macOS 14 or later with the Xcode Command Line Tools.

```sh
cargo run --locked -p rustriva
```

Use the workspace menu to create a workspace and the selected tab’s menu to pin, move or group it. Use the profile menu to create or switch windows. Closing a window keeps its layout for the next launch. Choose **Forget window** to remove it. Use **Browser options → Preview import** to try the sample files. Saved and imported URLs can include private query parameters.

Press **F6** to focus the address bar from regular web content. Use **Ctrl+D** on Windows or **⌘D** on macOS to add a favorite. Add **Shift** and use **O** instead of **D** to open the list.

To launch a link in a specific profile, run `cargo run --locked -p rustriva -- --profile 2 --open https://example.org/`. On Windows, an already open profile in the same Windows account can accept the link. On macOS, close that profile before using this command. Rustriva does not register itself as a default browser or change system associations.

On eligible addresses, Settings can save a new `.txt` copy of a small public plain-text response after you choose a destination. The request sends no browser cookies. File downloads initiated by a web page remain disabled.

Regular profiles are separate from Edge. Edge Sync, account linking, live migration and extension installation are unavailable.

## Architecture

The [Rust desktop host](crates/browser/src/host.rs) manages windows, tabs and workspaces. A [profile controller](crates/browser/src/controller.rs) commits each layout change to SQLite. Wry connects each loaded tab to WebView2 on Windows or WKWebView on macOS. The bundled toolbar runs in a separate view. The [MCP server](crates/mcp/src/lib.rs) dispatches commands to the same UI thread in a disposable session.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

See [native tests](docs/validation.md), [contributing](CONTRIBUTING.md) and the [MIT License](LICENSE).

---

Rustriva is an independent project. It is not a Microsoft product. Microsoft does not sponsor or endorse Rustriva. Microsoft and Microsoft Edge are trademarks of the Microsoft group of companies.
