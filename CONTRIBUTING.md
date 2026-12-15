# Contributing to Rustriva

Use English for code, commits and repository documentation. Preserve supported UI languages. Use synthetic fixtures for screenshots, browsing, import and account tests. Keep personal profiles, credentials, machine paths and operational reports outside the repository.

Run formatting, strict Clippy and the locked workspace tests. For desktop changes follow the [native checks](docs/validation.md). Add deterministic tests for input validation, persistence and recovery as applicable. A portable build cannot establish native desktop behavior.

When opening a pull request, describe the change, the checks you ran and acceptance gaps. Review the [Developer Preview workflow](docs/releasing.md) for packaging and promotion.
