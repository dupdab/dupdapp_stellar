#!/usr/bin/env bash
#
# Integration test runner for the dabdub contracts.
#
# Determinism (issue #1829)
# -------------------------
# The integration tests share mutable state on the Stellar testnet: a single
# set of deployed contract instances (see CONTRACT_IDS_FILE /
# TESTNET_CONTRACT_IDS_FILE) plus the accounts and balances those contracts
# hold. Running the test binary with the default thread pool lets two tests
# mutate that shared state concurrently, which produces flaky failures that
# depend on scheduling order.
#
# Chosen approach: run the integration suite serially with
# `--test-threads 1`. Every test therefore observes the state left behind by
# the previous one, in a fixed order, and the suite is reproducible.
#
# The alternative (deploying a unique contract instance per test) was rejected
# for now: it multiplies testnet deploy cost and runtime, and the tests are
# written against the contract IDs exported by the deploy step.
#
# If you add a new integration test, do not assume parallelism: it will run
# alone, one at a time, against the shared testnet state.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# Serial execution: shared testnet state is not safe for concurrent tests.
cargo test --manifest-path dabdub_contracts/Cargo.toml \
  --features testnet-integration \
  --test testnet_integration \
  -- --nocapture --test-threads 1
