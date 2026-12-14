<p align="center">
  <img src="assets/rustriva.png" width="116" height="116" alt="Rustriva logo">
</p>

<h1 align="center">Rustriva</h1>

<p align="center"><strong>A Rust browser project for Windows and macOS that starts with your Edge workspaces.</strong></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/migration.md">Migration</a> ·
  <a href="docs/architecture.md">Architecture</a> ·
  <a href="docs/validation.md">Test plan</a>
</p>

When you reopen a research project, you want the article you were reading in front of you, the references still grouped, and the dashboard pinned. Rustriva aims to preserve that arrangement when you switch browsers.

**Current stage · Rust prototype.** You can inspect a favorites export, validate a session file, and test workspace behavior in memory. A desktop window, an integrated browser engine, persistent profiles, and Microsoft sign-in are planned.

## Quick start

Install [Rust stable](https://rustup.rs/) and run these commands from the repository root. Both examples use synthetic data.

```sh
cargo run --locked -- favorites fixtures/favorites.html
cargo run --locked -- session fixtures/session-v1.json
```

```text
folders=3 favorites=4 skipped_links=1
windows=2 labeled_windows=1 groups=1 tabs=4 pinned=1
```

The first example skips an internal Edge page. The second keeps two windows separate, even though both contain the same URL. Only one window has a workspace label.

- **Favorites** accepts a UTF-8 Netscape HTML export. Replace the sample path with a file you exported yourself.
- **Session** accepts [Rustriva session v1](docs/migration.md#session-json-v1). Edge does not produce this JSON directly.

The inspector reads one file up to 16 MiB and prints counts. It never searches browser profiles, opens the listed pages, or writes imported data. Keep personal exports outside the repository.

## What works today

- **[Workspaces](crates/core/src/workspaces.rs)** let you switch between layouts in memory. Closing a workspace preserves its tabs until you delete it or exit the process.
- **[Favorites](crates/edge-import/src/favorites.rs)** retain nested folders, order, duplicate links, and Unicode titles.
- **[Session validation](crates/edge-import/src/session.rs)** checks the active tab, pinned tabs, and group membership in each window.
- **[The inspector](crates/inspect/src/main.rs)** reports counts and explains errors without exposing private values.

**Next milestone.** Capture one workspace from a test profile with the user's consent. Reopen it after a restart and compare the tabs, groups, pins, and active selection with the original.

## Design decisions

**Identity and sync.** Signing into a Microsoft website, linking a Rustriva profile, and accessing Edge Sync are separate capabilities. Our [compatibility review](docs/migration.md#microsoft-accounts) found no documented public interface for third-party access to Edge Sync.

**Browser engine.** The first experiment will pair the Rust core with Chromium Embedded Framework in Chrome style. The [architecture proposal](docs/architecture.md) sets out when to move to a Chromium fork and how to evaluate Servo separately.

**Performance.** The [feasibility study](docs/feasibility.md) examines other Rust ports. The [benchmark plan](docs/validation.md#performance) measures startup, memory, and tab recovery across all browser processes. No browser performance results are available yet.

**Languages.** The browser will support multiple interface languages. The [localization plan](docs/architecture.md#localization) keeps interface language, website preferences, and user content independent.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

See [CI runs](https://github.com/Tony0380/rustriva/actions), the [release criteria](docs/validation.md#release-criteria), and the [contribution guide](CONTRIBUTING.md).

---

Rustriva is an independent project. Microsoft does not sponsor or endorse it.
