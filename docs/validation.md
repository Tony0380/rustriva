# Validation

## Portable checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
python3 -I -B -S -W error -m unittest discover -s tools -v
```

## Native browser checks

Use Windows x64 and a separate Apple silicon macOS machine with the [desktop prerequisites](../README.md#quick-start). Use Python 3.11 or newer. On macOS use `python3`, omit `.exe` and skip the Windows link relay check. The WKWebExtension probe needs macOS and SDK 15.4 or newer. The extension probe covers local installation and replacement of a synthetic extension.

```sh
cargo build --locked -p rustriva -p rustriva-inspect
target/debug/rustriva.exe --check-shell
python -I -B -S -W error tools/smoke-browser.py target/debug/rustriva.exe
python -I -B -S -W error tools/check-isolation.py target/debug/rustriva.exe
python -I -B -S -W error tools/check-profiles.py target/debug/rustriva.exe
python -I -B -S -W error tools/check-desktop.py target/debug/rustriva.exe --runs 3
python -I -B -S -W error tools/check-link-activation.py target/debug/rustriva.exe
python -I -B -S -W error tools/check-extension-hosts.py --trials 3
python -I -B -S -W error tools/check-desktop-surfaces.py target/debug/rustriva.exe
python -I -B -S -W error tools/check-open.py target/debug/rustriva.exe
python -I -B -S -W error bench/restore_workload.py target/debug/rustriva.exe --runs 1
python -I -B -S -W error bench/import_workload.py target/debug/rustriva.exe --runs 1
```

The desktop and MCP tests use synthetic profiles, loopback documents and explicit permissions. Confirm named windows, selected tabs, duplicate occurrences, pinned tabs, groups, side-by-side views, focus and history. After restart, check the graph before loading documents. On import, verify source exclusions and undo before claiming supported coverage. Check MCP discovery and interactions over both stdio and authenticated loopback HTTP. Fixture listeners establish traffic at the fixture origin only.

## Package and compatibility checks

The [release workflow](releasing.md) requires separate native packages, archive identity and a two-version profile round trip on both platforms. Cross-compilation provides compiler evidence alone. Account linking, enterprise SSO, service sync, extension stores, accessibility, localization, device permissions and website compatibility require separate acceptance tests. Take repeated matched measurements for performance work and report which processes and workloads were measured.
