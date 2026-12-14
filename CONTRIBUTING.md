# Contributing to Rustriva

## Project language

Use English for source code, identifiers, comments, documentation, examples, file names, test descriptions, CLI output, commit messages, and pull requests. Write a short, imperative commit subject that describes the behavior being added or fixed. For example, `Preserve pinned tabs when reopening a workspace`.

The browser interface supports multiple languages. Keep localized copy in translation resources, separate from application logic. Use descriptive English keys and provide an English fallback. Preserve the original language and spelling of user content. See the [localization plan](docs/architecture.md#localization).

## Local checks

Use a stable Rust toolchain with Cargo, rustfmt, and Clippy. Run all checks at the workspace root.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```


For changes to an input format, update its [contract](docs/migration.md#input-formats), a synthetic fixture, and both success and failure tests. For CLI changes, verify both inspector examples in the handoff. For desktop changes, run the [native browser checks](docs/validation.md#native-browser-checks).

## Privacy and test data

- Use synthetic profiles and reserved example domains. Keep real exports, credentials, cookies, traces, and profile directories out of Git, CI artifacts, and issue reports.
- Keep error messages useful without echoing paths, page titles, URLs, or raw input. Cover both standard output and standard error in tests.
- Work on explicit exports. Treat a missing permission or an unobservable category as a limitation to report.

## Reviewing changes

Explain the user-visible behavior and the test that demonstrates it. Separate local checks from CI, engine integration tests, and tests with a real account. For performance claims, include the workload, baseline, build configuration, process coverage, and repeat count from the [benchmark plan](docs/validation.md#performance).
