# dabdub_contracts

Soroban smart contracts for the Dabdub protocol.

## Reproducible builds

WASM output must be byte-for-byte identical across machines and CI agents so
build verification is possible. The toolchain is pinned in
[`rust-toolchain.toml`](./rust-toolchain.toml) and dependencies are locked via
`Cargo.lock`; do not bump either without re-verifying the WASM hash.

### Build configuration

[`dabdub_contracts/.cargo/config.toml`](./.cargo/config.toml) standardises the
build flags across developer machines and CI agents:

- `[build] target = "wasm32v1-none"` — every `cargo build` in this directory
  targets the Soroban WASM target by default, so no `--target` flag is needed.
- `[profile.release]` — `opt-level = "z"`, `lto = true`, `codegen-units = 1`,
  `panic = "abort"`, `strip = true`, `incremental = false`,
  `overflow-checks = true`, `debug = false`, `debug-assertions = false`,
  `rpath = false`. These match the release profile used by
  `make build-optimised`, which then runs `wasm-opt -Oz` over the output.
- `[target.wasm32-unknown-unknown] rustflags` — deterministic codegen and
  `--remap-path-prefix` so identical sources produce identical WASM hashes.

Do not override these flags locally; if a change is required, update the
config file so every machine and CI agent builds the same artifact.

### Verification procedure

1. Ensure you are on the pinned toolchain (rustup installs it automatically
   from `rust-toolchain.toml`):

   ```sh
   rustup show active-toolchain
   ```

2. Build the contracts with the locked dependency graph:

   ```sh
   cargo build --locked --release --target wasm32-unknown-unknown
   ```

3. Compute the SHA-256 hash of each produced WASM artifact:

   ```sh
   sha256sum target/wasm32-unknown-unknown/release/*.wasm
   ```

4. Compare the hashes against the values reported by CI for the same commit.
   They must match exactly. If they differ, check that the toolchain version,
   `Cargo.lock`, and build flags are unchanged before investigating further.
