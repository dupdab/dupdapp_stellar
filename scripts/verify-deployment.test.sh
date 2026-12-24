#!/usr/bin/env bash
# Focused self-check for scripts/verify-deployment.sh.
# Usage: bash scripts/verify-deployment.test.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VERIFY_SCRIPT="$SCRIPT_DIR/verify-deployment.sh"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

WASM_DIR="$TMP_DIR/wasm"
DEPLOYMENTS_DIR="$TMP_DIR/deployments"
mkdir -p "$WASM_DIR" "$DEPLOYMENTS_DIR"

printf 'escrow-wasm-bytes' > "$WASM_DIR/payment_escrow.wasm"
printf 'registry-wasm-bytes' > "$WASM_DIR/merchant_registry.wasm"

HASH_ESCROW="$(node -e 'const fs = require("node:fs"); const crypto = require("node:crypto"); process.stdout.write(crypto.createHash("sha256").update(fs.readFileSync(process.argv[1])).digest("hex"));' "$WASM_DIR/payment_escrow.wasm")"
HASH_REGISTRY="$(node -e 'const fs = require("node:fs"); const crypto = require("node:crypto"); process.stdout.write(crypto.createHash("sha256").update(fs.readFileSync(process.argv[1])).digest("hex"));' "$WASM_DIR/merchant_registry.wasm")"

run_verify() {
  DEPLOYMENTS_DIR="$DEPLOYMENTS_DIR" WASM_DIR="$WASM_DIR" bash "$VERIFY_SCRIPT" >"$TMP_DIR/output.txt" 2>&1
}

write_manifest() {
  local file="$1"
  local content="$2"
  printf '%s\n' "$content" > "$DEPLOYMENTS_DIR/$file"
}

reset_manifests() {
  rm -f "$DEPLOYMENTS_DIR"/*.json
}

# 1. Matching hashes (object and legacy top-level map formats) pass.
reset_manifests
write_manifest "testnet.json" "{
  \"network\": \"testnet\",
  \"contracts\": {
    \"payment_escrow\": { \"contract_id\": \"C1\", \"wasm_sha256\": \"$HASH_ESCROW\" }
  },
  \"wasm_sha256\": { \"merchant_registry\": \"$HASH_REGISTRY\" }
}"
write_manifest "mainnet.json" '{ "network": "mainnet", "contracts": {} }'
run_verify || { cat "$TMP_DIR/output.txt"; echo "FAIL: expected valid manifests to pass"; exit 1; }

# 2. Hash mismatch fails.
reset_manifests
write_manifest "testnet.json" "{
  \"network\": \"testnet\",
  \"contracts\": {
    \"payment_escrow\": { \"contract_id\": \"C1\", \"wasm_sha256\": \"$(printf '0%.0s' {1..64})\" }
  }
}"
if run_verify; then
  cat "$TMP_DIR/output.txt"
  echo "FAIL: expected hash mismatch to fail verification"
  exit 1
fi

# 3. Missing hash fails.
reset_manifests
write_manifest "testnet.json" '{
  "network": "testnet",
  "contracts": { "payment_escrow": { "contract_id": "C1" } }
}'
if run_verify; then
  cat "$TMP_DIR/output.txt"
  echo "FAIL: expected missing wasm_sha256 to fail verification"
  exit 1
fi

# 4. Missing built WASM fails.
reset_manifests
write_manifest "testnet.json" "{
  \"network\": \"testnet\",
  \"contracts\": {
    \"payment_escrow\": { \"contract_id\": \"C1\", \"wasm_sha256\": \"$HASH_ESCROW\" },
    \"missing_contract\": { \"contract_id\": \"C2\", \"wasm_sha256\": \"$HASH_ESCROW\" }
  }
}"
if run_verify; then
  cat "$TMP_DIR/output.txt"
  echo "FAIL: expected missing built WASM to fail verification"
  exit 1
fi

# 5. Empty manifests pass (no deployments recorded yet).
reset_manifests
write_manifest "testnet.json" '{ "network": "testnet", "contracts": {} }'
write_manifest "mainnet.json" '{ "network": "mainnet", "contracts": {} }'
run_verify || { cat "$TMP_DIR/output.txt"; echo "FAIL: expected empty manifests to pass"; exit 1; }

echo "verify-deployment tests passed"
