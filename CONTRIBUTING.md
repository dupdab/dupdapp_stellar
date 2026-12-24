# Contributing

Thanks for contributing to dabdub. This guide covers how to branch, what a pull
request needs, which checks must pass, and the Rust conventions used in
`dabdub_contracts/`. For repository layout and build commands, see the
[README](README.md).

## Getting set up

1. Install Rust with the `wasm32v1-none` target (see the README's Prerequisites).
2. Enable the repository-managed hooks once per clone:

   ```sh
   git config core.hooksPath .githooks
   ```

   The pre-commit hook runs `cargo fmt --all -- --check`. The pre-push hook runs
   `cargo clippy -- -D warnings`.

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

## Branch naming

Branch from `main` and use a `<type>/<short-description>` name, where `<type>`
is one of:

| Type | Use for |
|---|---|
| `feat/` | New behaviour or a new contract capability |
| `fix/` | Bug fixes |
| `docs/` | Documentation-only changes |
| `refactor/` | Code changes that do not alter behaviour |
| `chore/` | Dependency updates, tooling, CI |

Use lowercase words separated by hyphens, and include the issue number when
there is one, for example `fix/issue-1847-contributing-guide` or
`feat/merchant-metadata`. Keep one logical change per branch.

## Branch protection

`main` is protected. Direct pushes and force pushes are not allowed, and merges
require approval plus passing CI checks. History stays linear, so use squash or
rebase merges. The full policy, required checks, and open items are in
[docs/branch-protection.md](docs/branch-protection.md).

## Pull requests

- Open PRs against `main`.
- Fill in the PR template (`.github/PULL_REQUEST_TEMPLATE.md`). Link the issue
  with `Closes #<number>`, tick the type of change, and complete the checklist.
- Keep PRs focused. Split unrelated changes into separate PRs.
- If you change a contract's behaviour or bump its version, add an entry under
  `## [Unreleased]` in [`CHANGELOG.md`](CHANGELOG.md). Include the contract
  name, the version bump, and whether the change is breaking.
- If you change a dependency, update `dabdub_contracts/Cargo.lock` in the same
  PR (see "Reproducible builds" in the README).
- If you change a contract's public ABI, follow the "Bumping a contract version"
  steps in the README and note the change in the PR description.

### Review process

- CI must pass before a PR is merged. The CI workflow is
  [`.github/workflows/ci.yml`](.github/workflows/ci.yml).
- Expect a maintainer review before merge. Respond to review comments in the
  PR. Push follow-up commits rather than force-pushing once review has started,
  so reviewers can see what changed.
- Merges to `main` trigger the testnet deployment workflow, so treat `main` as
  deployable at all times.
- Security-sensitive changes (auth, RBAC, fund movement, upgrades, admin
  controls) need an explicit security note in the PR description.

## Deployments

Mainnet deploys are gated by the `mainnet` environment and release tags. See
[docs/deployment.md](docs/deployment.md) before touching release or deploy
workflows.

## Tests

- Every behaviour change needs a test. Bug fixes should include a regression
  test that fails before the fix.
- Put unit tests next to the code they cover, and use `test-utils/` for shared
  helpers.
- Cover failure paths as well as the success path, including authorization
  failures and invalid inputs.
- Before opening a PR, run from `dabdub_contracts/`:

  ```sh
  cargo fmt --all -- --check
  cargo clippy --locked -- -D warnings
  cargo test --locked
  ```

  Use `make test` from the repository root to run the workspace tests.
- Commit `Cargo.lock` unchanged unless you intentionally changed a dependency.
  CI uses `--locked` and fails if the lock file is out of date.

## Rust style

- Formatting is enforced by `rustfmt` with the settings in
  [`dabdub_contracts/rustfmt.toml`](dabdub_contracts/rustfmt.toml)
  (`edition = "2021"`, `max_width = 100`). Run `cargo fmt --all` before committing.
- Clippy warnings are errors. Fix them rather than adding `#[allow(...)]`. If an
  `allow` is truly necessary, put it on the narrowest item and explain why in a
  comment.
- Contract entry points must check authorization before doing any work, and must
  validate all inputs. Reject invalid input with a clear error.
- Use integer arithmetic for money and fees, in the smallest unit. Use basis
  points as described in the README's "Fee accuracy" section. Never use floats.
- Use checked arithmetic (`checked_add`, `checked_mul`, and so on) or otherwise
  make overflow impossible, and say which in a comment if it is not obvious.
- Emit events for state changes using the `(CONTRACT, action_name)` topic format
  described in the README's "Soroban contract events" section.
- Prefer small, explicit functions and clear error types over comments that
  explain tangled logic. Comments should explain *why*, not restate *what*.
- Do not add dependencies without a reason. Keep `cargo machete` clean, since CI
  checks for unused dependencies.

## Documentation

Update the relevant docs in the same PR as the code. Public ABI changes should
be reflected in [`docs/abi/`](docs/abi/), and event or storage changes in
[`docs/events.md`](docs/events.md) or [`docs/storage-keys.md`](docs/storage-keys.md).

## Questions

If you are unsure whether a change fits, open an issue first and describe the
problem you want to solve. This avoids spending time on a PR that will not be
merged.
