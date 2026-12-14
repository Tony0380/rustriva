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
- Create workspaces, switch tabs and save their order, addresses and active selections locally. Restored pages load on demand.
- Control an isolated browser session through 14 built-in [MCP tools](docs/mcp.md) over stdio or authenticated loopback HTTP.
- Inspect Edge favorites exports and Rustriva session files with the [read-only CLI](docs/migration.md). Live Edge migration, account linking and Edge Sync are unavailable.

## Quick start

Install [Rust stable](https://rustup.rs/). On Windows, install the MSVC C++ build tools, Windows SDK and WebView2 Runtime. On macOS, install the Xcode Command Line Tools.

```sh
cargo run --locked -p rustriva
```

Open the workspace menu to create a workspace. Use **Save** to store the current layout and interface language. Saved URLs can include private query parameters.

## Architecture

The [Rust desktop host](crates/browser/src/host.rs) owns the window, tabs and workspaces. Wry connects each loaded tab to WebView2 on Windows or WKWebView on macOS. The bundled toolbar runs in a separate view. [SQLite](crates/store/src/lib.rs) stores saved layouts. The [MCP server](crates/mcp/src/lib.rs) dispatches commands to the same UI thread in a disposable session.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

See [native tests](docs/validation.md), [contributing](CONTRIBUTING.md) and the [MIT License](LICENSE).

---

Rustriva is an independent project. It is not a Microsoft product. Microsoft does not sponsor or endorse Rustriva. Microsoft and Microsoft Edge are trademarks of the Microsoft group of companies.
