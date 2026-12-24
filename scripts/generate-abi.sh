#!/usr/bin/env bash
# Regenerates the machine-readable ABI JSON under docs/abi/ from the built
# contract WASMs using `stellar contract inspect`. Run via `make generate-abi`.
#
# Usage: scripts/generate-abi.sh [contract ...]
#   With no arguments every contract in CONTRACTS is regenerated.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WASM_DIR="${REPO_ROOT}/dabdub_contracts/target/wasm32v1-none/release"
ABI_DIR="${REPO_ROOT}/docs/abi"

# Contracts that have a committed ABI file under docs/abi/.
DEFAULT_CONTRACTS=(
  admin_auth
  admin_timelock
  batch_payments
  fee_calculator
  fee_distributor
  liquidity_router
)

if [ "$#" -gt 0 ]; then
  CONTRACTS=("$@")
else
  CONTRACTS=("${DEFAULT_CONTRACTS[@]}")
fi

if ! command -v stellar >/dev/null 2>&1; then
  echo "error: stellar CLI is required (install stellar-cli)" >&2
  exit 1
fi

mkdir -p "${ABI_DIR}"

for contract in "${CONTRACTS[@]}"; do
  wasm="${WASM_DIR}/${contract}.wasm"
  if [ ! -f "${wasm}" ]; then
    echo "error: missing WASM for ${contract} (${wasm}). Run 'make build' first." >&2
    exit 1
  fi
  echo "==> generating ABI for ${contract}"
  stellar contract inspect --wasm "${wasm}" --output json > "${ABI_DIR}/${contract}.json"
done

echo "ABI JSON written to docs/abi/."
