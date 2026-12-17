# Contributing to DetForge Studio

Thank you for your interest in contributing to DetForge Studio.

## Contributor License Agreement (CLA)

DetForge Studio is dual-licensed under `AGPL-3.0-or-later` with a commercial licensing option.
Contributions require agreeing to a Contributor License Agreement.

## How to Contribute

1. Open an issue first for substantial features, physics model changes, or architectural proposals.
2. Fork the repository and create a focused branch from `main`.
3. Keep commits small, clear, and well-tested.
4. Before opening a pull request, run:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

5. Do not include proprietary data, unverified benchmark claims, or files larger than a few megabytes in pull requests.
