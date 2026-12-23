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
