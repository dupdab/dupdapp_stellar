# Branch protection for `main`

This document describes the protection policy for the `main` branch of
`dupdab/dupdapp_stellar`: who must approve a change, which CI checks must pass,
and which history operations are blocked. It is the reference for the
GitHub repository settings (Settings → Rules → Rulesets, or Settings → Branches).

> **Verification status:** the repository's live GitHub settings are not
> stored in this repo. Each requirement below is the *documented policy*. A
> maintainer with admin access must confirm the live setting matches before
> relying on it. Items marked **TBC** have no value recorded in the repo yet.

## Policy summary

| Control | Policy | Live setting confirmed? |
|---|---|---|
| Direct pushes to `main` | Not allowed. All changes land through a pull request. | TBC |
| Force pushes to `main` | Blocked, for everyone including admins. | TBC |
| Branch deletion of `main` | Blocked. | TBC |
| Required approving reviews | TBC (minimum count not yet recorded). Stale approvals are dismissed on new commits. | TBC |
| Code owner review | Recommended; depends on a `CODEOWNERS` file (see below). | TBC |
| Required status checks | The CI jobs listed below must pass, and the branch must be up to date before merge. | TBC |
| Linear history | Required. Merge via squash or rebase; merge commits are not allowed. | TBC |
| Conversation resolution | All review threads must be resolved before merge. | TBC |

## Required reviewers

- Every change to `main` needs at least one approving review from someone other
  than the author. The minimum number of approvals is **TBC**.
- Changes under `dabdub_contracts/` (Soroban contracts) and `.github/workflows/`
  are the highest-risk paths. They should be routed to code owners once
  `CODEOWNERS` exists.
- Mainnet deployments are gated separately by the `mainnet` GitHub environment.
  Its required reviewers and the release-tag rules are described in
  [deployment.md](./deployment.md). A second admin must approve any mainnet
  rollback (see the runbook in `.github/workflows/deploy.yml`).

## Required status checks

These are the CI jobs defined in `.github/workflows/ci.yml` that run on pull
requests to `main`. Mark a job as required in the ruleset only after confirming
its exact name as shown in the Checks tab of a recent PR.

- Rust contract checks: `cargo fmt --check`, `cargo clippy -D warnings`,
  `cargo machete`, `cargo test --locked`, property-based tests, `cargo audit`,
  and the coverage gate (`--fail-under 70`).
- Clarinet unit tests and the `payment_escrow` + `merchant_registry` integration
  tests.
- `batch_payments` instruction benchmark.
- WASM size budget (`make check-wasm-size`) and reproducible-build verification.
- ABI docs freshness (`docs/abi/` must match `make generate-abi` output).
- Cargo audit (fails on HIGH or CRITICAL advisories).

Not required for merge: the **Testnet integration tests** job and the weekly
dependency audit. Both run only on pushes to `main` or on schedule.

## Linear history

`main` keeps a linear history so each commit maps to one reviewed change and
`git bisect` and rollbacks stay reliable.

- Use **Squash and merge** (preferred) or **Rebase and merge** for pull requests.
- Do not use **Create a merge commit**.
- Do not force-push `main` to rewrite history. If a bad commit lands, revert it
  with a new pull request.

## Force pushes and deletions

Force pushes and deletion of `main` are blocked. Protected release tags (`v*`)
drive the mainnet deploy, so tag rewrites are also off-limits. If an emergency
history fix is ever needed, it requires an admin decision and must be recorded
in the release notes.

## Before you merge

1. Branch from `main` and keep the branch up to date with `main`.
2. Open a pull request using the template in `.github/PULL_REQUEST_TEMPLATE.md`.
3. Wait for all required checks to pass. Do not bypass failing checks.
4. Get the required approval(s) and resolve all review threads.
5. Merge using squash or rebase.

## Open items for maintainers

- Record the minimum approving review count and whether code owner review is required.
- Add a `CODEOWNERS` file. `deploy.yml` already refers to one, but none exists in the repo.
- Confirm the live ruleset matches this document, and update the table above with the confirmed values.
