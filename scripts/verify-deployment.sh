#!/usr/bin/env bash
# Verifies that every deployed contract recorded in deployments/*.json has a
# WASM SHA-256 hash that matches the locally built WASM artifact.
#
# Usage: scripts/verify-deployment.sh
# Environment overrides:
#   DEPLOYMENTS_DIR (default: <repo>/deployments)
#   WASM_DIR        (default: <repo>/dabdub_contracts/target/wasm32v1-none/release)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

export DEPLOYMENTS_DIR="${DEPLOYMENTS_DIR:-$REPO_ROOT/deployments}"
export WASM_DIR="${WASM_DIR:-$REPO_ROOT/dabdub_contracts/target/wasm32v1-none/release}"

if ! command -v node >/dev/null 2>&1; then
  echo "error: node is required to verify deployment hashes" >&2
  exit 1
fi

echo "==> Verifying deployed WASM hashes in $DEPLOYMENTS_DIR against $WASM_DIR"
node <<'NODE'
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const deploymentsDir = process.env.DEPLOYMENTS_DIR;
const wasmDir = process.env.WASM_DIR;
const failures = [];
let checked = 0;

const files = fs
  .readdirSync(deploymentsDir)
  .filter((file) => file.endsWith(".json"))
  .sort();

if (files.length === 0) {
  console.error(`FAIL: no deployment manifests found in ${deploymentsDir}`);
  process.exit(1);
}

for (const file of files) {
  const manifestPath = path.join(deploymentsDir, file);
  let deployment;
  try {
    deployment = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  } catch (error) {
    failures.push(`${file}: invalid JSON (${error.message})`);
    continue;
  }

  const contracts = deployment.contracts || {};
  const entries = Object.entries(contracts);
  if (entries.length === 0) {
    console.log(`OK   ${file}: no deployed contracts recorded yet`);
    continue;
  }

  for (const [name, entry] of entries) {
    const recorded =
      entry && typeof entry === "object"
        ? entry.wasm_sha256 || entry.wasm_hash || entry.sha256
        : deployment.wasm_sha256 && deployment.wasm_sha256[name];

    if (typeof recorded !== "string" || !/^[0-9a-fA-F]{64}$/.test(recorded)) {
      failures.push(`${file}: ${name} is missing a valid wasm_sha256 hash`);
      continue;
    }

    const wasmPath = path.join(wasmDir, `${name}.wasm`);
    if (!fs.existsSync(wasmPath)) {
      failures.push(`${file}: built WASM not found for ${name} at ${wasmPath}`);
      continue;
    }

    const built = crypto
      .createHash("sha256")
      .update(fs.readFileSync(wasmPath))
      .digest("hex");
    if (built !== recorded.toLowerCase()) {
      failures.push(
        `${file}: ${name} hash mismatch (recorded ${recorded.toLowerCase()}, built ${built})`
      );
      continue;
    }

    console.log(`OK   ${file}: ${name} ${built}`);
    checked++;
  }
}

if (failures.length > 0) {
  for (const failure of failures) {
    console.error(`FAIL ${failure}`);
  }
  console.error(
    `==> Deployment hash verification failed (${failures.length} problem(s)).`
  );
  process.exit(1);
}

console.log(`==> Deployment verification passed (${checked} contract(s) checked).`);
NODE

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

# Initialization check (issue #1833)
#
# A contract can be deployed successfully yet never initialized (e.g. its
# constructor/initialize call failed or was skipped). We probe each deployed
# contract with a read-only entry point and fail if the contract reports an
# uninitialized error.
#
# Inputs (all optional — the check is skipped when no contract IDs are given):
#   DEPLOYED_CONTRACTS_ENV  path to a `name=contract_id` env file written by
#                           the deploy workflow (default: deployed-contracts.env)
#   STELLAR_NETWORK         network name passed to the stellar CLI (default: testnet)
#   STELLAR_SOURCE          source account for the read-only call (default: deployer)
# ---------------------------------------------------------------------------
DEPLOYED_CONTRACTS_ENV="${DEPLOYED_CONTRACTS_ENV:-$REPO_ROOT/deployed-contracts.env}"
STELLAR_NETWORK="${STELLAR_NETWORK:-testnet}"
STELLAR_SOURCE="${STELLAR_SOURCE:-deployer}"

# Read-only entry point per contract. Contracts that expose `get_version()`
# are probed with it; the rest use their closest read-only getter.
declare -A INIT_PROBE=(
  [admin_auth]=get_version
  [admin_timelock]=get_version
  [payment_escrow]=get_version
  [merchant_registry]=get_admin
  [slippage_protection]=get_admin
  [payment_request]=admin
  [contract_registry]=admin
  [batch_payments]=get_limits
  [fee_calculator]=get_min_fee
  [fee_distributor]=get_allowed_caller
  [liquidity_router]=get_max_oracle_age_seconds
  [rbac_access]=get_role
  [reconciliation]=get_current_batch
  [settlement_ledger]=get_settlement
  [platform_stats]=get_stats_history
  [stellar_confirmations]=get_version
)

verify_initialized() {
  local name="$1"
  local contract_id="$2"
  local probe="${INIT_PROBE[$name]:-get_version}"
  local output status

  set +e
  output="$(stellar contract invoke \
    --id "$contract_id" \
    --source "$STELLAR_SOURCE" \
    --network "$STELLAR_NETWORK" \
    -- "$probe" 2>&1)"
  status=$?
  set -e

  if [ "$status" -ne 0 ] || printf '%s' "$output" | grep -qiE 'uninitialized|not initialized|NotInitialized'; then
    echo "error: contract '$name' ($contract_id) is not initialized (probe: $probe)" >&2
    printf '%s\n' "$output" >&2
    return 1
  fi
  echo "  ok: $name ($contract_id) initialized"
}

if [ -f "$DEPLOYED_CONTRACTS_ENV" ]; then
  echo "==> Verifying contract initialization state from $DEPLOYED_CONTRACTS_ENV"
  if ! command -v stellar >/dev/null 2>&1; then
    echo "error: stellar CLI is required to verify contract initialization" >&2
    exit 1
  fi
  init_failed=0
  while IFS='=' read -r key value; do
    [ -n "${key:-}" ] || continue
    case "$key" in
      *_id) ;;
      *) continue ;;
    esac
    name="${key%_id}"
    [ -n "${value:-}" ] || continue
    if ! verify_initialized "$name" "$value"; then
      init_failed=1
    fi
  done < "$DEPLOYED_CONTRACTS_ENV"
  if [ "$init_failed" -ne 0 ]; then
    echo "error: one or more contracts are deployed but not initialized" >&2
    exit 1
  fi
else
  echo "==> Skipping initialization check (no $DEPLOYED_CONTRACTS_ENV found)"
fi

echo "==> Deployment verification passed."
