# Contributing

## Rust formatting

All Rust code in the `dabdub_contracts/` workspace must be formatted with
`rustfmt`. CI runs `cargo fmt --all -- --check` and fails on any formatting
violation, so run the formatter before opening a pull request:

```sh
cd dabdub_contracts
cargo fmt --all
```

You can also enable the repository-managed pre-commit hook once per clone:

```sh
git config core.hooksPath .githooks
```

The hook runs the same `cargo fmt --all -- --check` check and blocks the commit
when formatting is off.
