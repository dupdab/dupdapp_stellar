# Contributing

## Prerequisites

- Rust (via [rustup](https://rustup.rs)) with the `wasm32v1-none` target:
  `rustup target add wasm32v1-none`
- See [README.md](README.md) for the full development setup.

## Git hooks

The repository ships its hooks in `.githooks/`. Enable them once per clone:

```sh
git config core.hooksPath .githooks
```

### pre-commit

Runs `cargo fmt --all -- --check` in `dabdub_contracts/`. Fix failures with
`cargo fmt --all` in `dabdub_contracts/`.

### pre-push

Runs before every `git push`, in two steps:

1. **WASM build** of the contracts affected by the push, using
   `cargo build --locked --target wasm32v1-none --release -p <contract>`.
2. **`cargo clippy -- -D warnings`** across the workspace.

The build step runs in fast mode. It compares your commits against
`origin/main` (`git diff --name-only origin/main...HEAD`) and builds only:

- contracts with changes under `dabdub_contracts/contracts/<name>/`, and
- contracts that depend on those via a `path` dependency (for example,
  changing `merchant_registry` also rebuilds `payment_escrow` and
  `liquidity_router`).

If the push touches anything outside `contracts/` (workspace `Cargo.toml`,
`Cargo.lock`, `test-utils/`, ...), or `origin/main` is not available locally,
every contract is built. If nothing under `dabdub_contracts/` changed, the
build step is skipped.

Fetch `origin/main` first if the hook reports it is missing:

```sh
git fetch origin main
```

To skip the hooks for a single push (not recommended; CI will still run the
checks), use `git push --no-verify`.
