#!/usr/bin/env bash
# Verifies that the contract WASMs built in this repository are within the
# deployment constraints enforced by CI (the 64KB per-contract WASM budget).
#
# Usage: scripts/verify-deployment.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

WASM_DIR="${WASM_DIR:-$REPO_ROOT/dupdub_contracts/target/wasm32v1-none/release}"
WASM_SIZE_LIMIT="${WASM_SIZE_LIMIT:-65536}"
WASM_SIZE_WARN="${WASM_SIZE_WARN:-52428}"

export WASM_DIR WASM_SIZE_LIMIT WASM_SIZE_WARN

echo "==> Verifying contract WASM size budget in $WASM_DIR"
bash "$SCRIPT_DIR/check-wasm-size.sh"

# ---------------------------------------------------------------------------
# Verify that every contract ID recorded in deployments/*.json actually
# exists on-chain. A written ID that the network does not know about means
# the deployment manifest is lying about what was deployed, so fail loudly.
# ---------------------------------------------------------------------------
DEPLOYMENTS_DIR="${DEPLOYMENTS_DIR:-$REPO_ROOT/deployments}"
STELLAR_NETWORK="${STELLAR_NETWORK:-testnet}"

verify_contract_ids() {
  local file="$1"
  local ids
  ids="$(node -e '
    const fs = require("node:fs");
    const deployment = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
    const contracts = deployment.contracts || {};
    for (const [name, value] of Object.entries(contracts)) {
      const id = typeof value === "string" ? value : (value && value.id) || "";
      if (id) console.log(`${name} ${id}`);
    }
  ' "$file")"

  if [[ -z "$ids" ]]; then
    echo "==> No contract IDs recorded in $file; skipping on-chain verification."
    return 0
  fi

  local failed=0
  while read -r name id; do
    [[ -n "$id" ]] || continue
    if ! stellar contract info --id "$id" --network "$STELLAR_NETWORK" >/dev/null 2>&1; then
      echo "error: $name contract ID $id from $file does not exist on $STELLAR_NETWORK" >&2
      failed=1
    else
      echo "OK    $name: $id"
    fi
  done <<< "$ids"
  return "$failed"
}

if [[ -d "$DEPLOYMENTS_DIR" ]]; then
  for deployment_file in "$DEPLOYMENTS_DIR"/*.json; do
    [[ -e "$deployment_file" ]] || continue
    echo "==> Verifying contract IDs in $deployment_file"
    verify_contract_ids "$deployment_file"
  done
fi

echo "==> Deployment verification passed."
