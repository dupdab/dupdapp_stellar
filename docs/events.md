# Contract Event XDR Schemas

This document describes the on-chain events emitted by each Soroban contract.
The NestJS `SorobanEventIndexerService` must be able to deserialise every event
listed here.  When an event's fields change, update this file and the
corresponding indexer test in the contract's `src/test.rs`.

---

## settlement_ledger

### `settlement_recorded`

Topic: `("SETTLEMENT_LEDGER", "settlement_recorded")`

| Field           | Soroban type    | Description                                      |
|----------------|-----------------|--------------------------------------------------|
| `payment_id`   | `BytesN<32>`    | Unique payment identifier                        |
| `merchant`     | `Address`       | Merchant receiving the settlement                |
| `amount`       | `i128`          | Gross amount (in USDC stroops)                   |
| `fee`          | `i128`          | Platform fee deducted                            |
| `net`          | `i128`          | Net remitted to merchant (`amount - fee`)        |
| `fiat_ref`     | `String`        | Bank / fiat-rail reference ID                    |
| `fiat_currency`| `String`        | ISO 4217 fiat currency code (e.g. "NGN", "KES") |

### `settlement_disputed`

Topic: `("SETTLEMENT_LEDGER", "settlement_disputed")`

| Field        | Soroban type | Description                                   |
|--------------|--------------|-----------------------------------------------|
| `payment_id` | `BytesN<32>` | Settlement flagged as disputed                |
| `merchant`   | `Address`    | Merchant the settlement belongs to            |
| `reason`     | `String`     | Why the settlement is disputed                |

---

## fee_calculator

### `tier_applied`

Topic: `("FEE", "tier_applied")`

| Field          | Soroban type | Description                                         |
|----------------|--------------|-----------------------------------------------------|
| `merchant`     | `Address`    | Merchant the fee was calculated for                 |
| `volume_usdc`  | `i128`       | Rolling 30-day volume after this payment            |
| `fee_bps`      | `u32`        | Basis-points rate applied (e.g. 150 = 1.5%)         |
| `fee`          | `i128`       | Fee amount in USDC stroops                          |
| `net`          | `i128`       | Net amount after fee                                |

---

## merchant_registry

### `merchant_registered`

Topic: `("REGISTRY", "merchant_registered")`

| Field      | Soroban type | Description            |
|-----------|--------------|------------------------|
| `merchant` | `Address`    | Registered merchant    |
| `name`     | `String`     | Business name          |

### `merchant_updated`

Topic: `("REGISTRY", "merchant_updated")`

| Field      | Soroban type | Description         |
|-----------|--------------|---------------------|
| `merchant` | `Address`    | Updated merchant    |
| `name`     | `String`     | New business name   |

### `merchant_country_updated`

Topic: `("REGISTRY", "merchant_country_updated")`

| Field          | Soroban type | Description                                         |
|----------------|--------------|-----------------------------------------------------|
| `merchant_id`  | `Address`    | Merchant whose country changed                      |
| `old_country`  | `String`     | Previous country (empty string if none was set)     |
| `new_country`  | `String`     | New country                                         |

### `merchant_suspended`

Topic: `("REGISTRY", "merchant_suspended")`

| Field      | Soroban type | Description       |
|-----------|--------------|-------------------|
| `merchant` | `Address`    | Suspended merchant|

### `merchant_reactivated`

Topic: `("REGISTRY", "merchant_reactivated")`

| Field      | Soroban type | Description          |
|-----------|--------------|----------------------|
| `merchant` | `Address`    | Reactivated merchant |

### `merchant_terminated`

Topic: `("REGISTRY", "merchant_terminated")`

| Field      | Soroban type | Description          |
|-----------|--------------|----------------------|
| `merchant` | `Address`    | Terminated merchant  |

### `kyc_status_updated`

Topic: `("REGISTRY", "kyc_status_updated")`

| Field      | Soroban type | Description            |
|-----------|--------------|------------------------|
| `merchant` | `Address`    | Merchant               |
| `verified` | `bool`       | New KYC verified state |

### `fee_tier_updated`

Topic: `("REGISTRY", "fee_tier_updated")`

| Field      | Soroban type | Description                  |
|-----------|--------------|------------------------------|
| `merchant` | `Address`    | Merchant                     |
| `fee_bps`  | `u32`        | New basis-points fee rate    |

### `admin_transferred`

Topic: `("REGISTRY", "admin_transferred")`

| Field       | Soroban type | Description    |
|------------|--------------|----------------|
| `old_admin` | `Address`    | Previous admin |
| `new_admin` | `Address`    | New admin      |

---

## admin_auth

### `admin_added`

Topic: `("ADMIN_AUTH", "admin_added")`

| Field   | Soroban type | Description        |
|---------|--------------|--------------------|
| `admin` | `Address`    | Added admin        |
| `role`  | `AdminRole`  | Assigned role      |

### `admin_role_changed`

Topic: `("ADMIN_AUTH", "admin_role_changed")`

| Field      | Soroban type | Description        |
|------------|--------------|--------------------|
| `admin`    | `Address`    | Admin whose role changed |
| `old_role` | `AdminRole`  | Previous role      |
| `new_role` | `AdminRole`  | New role           |

### `super_admin_transferred`

Topic: `("ADMIN_AUTH", "super_admin_transferred")`

| Field      | Soroban type | Description        |
|------------|--------------|--------------------|
| `previous` | `Address`    | Previous super admin |
| `new`      | `Address`    | New super admin    |

---

## admin_timelock

### `op_queued`

Topic: `("op_queued",)`

Payload: `(BytesN<32>, BytesN<32>, Address, u64)` — `(action_id, action_id, proposer, execute_after)`.

### `op_executed`

Topic: `("op_executed",)`

Payload: `(BytesN<32>, Address)` — `(action_id, caller)`.

### `op_expired`

Topic: `("op_expired",)`

Payload: `(BytesN<32>,)` — `(action_id,)`.

---

## batch_payments

### `LimitsUpdated`

Topic: `("LimitsUpdated",)`

Payload: `(i128, i128)` — `(min_amount, max_amount)`.

### `PaymentCreated`

Topic: `("PaymentCreated",)`

Payload: `(BytesN<32>, Address, i128, String)` — `(payment_id, merchant, amount, memo)`.

### `BatchCreated`

Topic: `("BatchCreated",)`

| Field         | Soroban type        | Description                          |
|---------------|---------------------|--------------------------------------|
| `merchant`    | `Address`           | Merchant that created the batch      |
| `batch_size`  | `u32`               | Number of payments in the batch      |
| `payment_ids` | `Vec<BytesN<32>>`   | IDs of every payment, in order       |

---

## fee_calculator

### `tiers_updated`

Topic: `("FEE", "tiers_updated")`

| Field   | Soroban type     | Description        |
|---------|------------------|--------------------|
| `admin` | `Address`        | Admin caller       |
| `tiers` | `Vec<FeeTier>`   | New fee tiers      |

### `settlement_caller_updated`

Topic: `("FEE", "settlement_caller_updated")`

Payload: `(Address,)` — `(settlement_caller,)`.

---

## fee_distributor

### `FeeDistributed`

Topic: `("FEE_DISTRIBUTOR", "FeeDistributed")`

| Field        | Soroban type | Description              |
|--------------|--------------|--------------------------|
| `recipient`  | `Address`    | Recipient paid           |
| `amount`     | `i128`       | Amount transferred       |
| `payment_id` | `u64`        | Payment the fee came from |

### `fee_distributed`

Topic: `("FEE_DISTRIBUTOR", "fee_distributed")`

| Field          | Soroban type        | Description              |
|----------------|---------------------|--------------------------|
| `total_amount` | `i128`              | Total distributed        |
| `payouts`      | `Vec<FeePayout>`    | Per-recipient payouts    |

### `recipients_updated`

Topic: `("FEE_DISTRIBUTOR", "recipients_updated")`

Payload: `(Vec<FeeRecipient>, Vec<FeeRecipient>)` — `(previous, new)`.

### `recipients_update_cancelled`

Topic: `("FEE_DISTRIBUTOR", "recipients_update_cancelled")`

Payload: `()`.

### `recipient_allowed`

Topic: `("FEE_DISTRIBUTOR", "recipient_allowed")`

Payload: `Address` — the allowlisted recipient.

### `recipient_disallowed`

Topic: `("FEE_DISTRIBUTOR", "recipient_disallowed")`

Payload: `Address` — the removed recipient.

### `allowed_caller_updated`

Topic: `("FEE_DISTRIBUTOR", "allowed_caller_updated")`

Payload: `(Address, Address)` — `(old_allowed_caller, new_allowed_caller)`.

### `admin_updated`

Topic: `("FEE_DISTRIBUTOR", "admin_updated")`

Payload: `(Address, Address)` — `(previous_admin, new_admin)`.

---

## liquidity_router

### `slippage_protection_updated`

Topic: `("LIQUIDITY_ROUTER", "slippage_protection_updated")`

Payload: `(Option<Address>, Address)` — `(previous, new)`.

### `PoolAddedEvent`

Topic: `("PoolAddedEvent",)`

| Field     | Soroban type | Description     |
|-----------|--------------|-----------------|
| `pool_id` | `Address`    | Added pool      |

### `PoolRemovedEvent`

Topic: `("PoolRemovedEvent",)`

| Field     | Soroban type | Description     |
|-----------|--------------|-----------------|
| `pool_id` | `Address`    | Removed pool    |

### `depth_threshold_updated`

Topic: `("LIQUIDITY_ROUTER", "depth_threshold_updated")`

Payload: `(u32, u32)` — `(previous_bps, new_bps)`.

---

## merchant_registry (additional)

### `admin_transfer_proposed`

Topic: `("REGISTRY", "admin_transfer_proposed")`

| Field           | Soroban type | Description        |
|-----------------|--------------|--------------------|
| `current_admin` | `Address`    | Current admin      |
| `pending_admin` | `Address`    | Proposed new admin |

---

## multisig_admin

### `proposal_created`

Topic: `("MULTISIG", "proposal_created")`

| Field         | Soroban type | Description        |
|---------------|--------------|--------------------|
| `proposal_id` | `u64`        | Proposal ID        |
| `proposer`    | `Address`    | Proposer           |
| `operation`   | `String`     | Operation label    |
| `expires_at`  | `u64`        | Expiry timestamp   |

### `proposal_executed`

Topic: `("MULTISIG", "proposal_executed")`

| Field         | Soroban type | Description        |
|---------------|--------------|--------------------|
| `proposal_id` | `u64`        | Proposal ID        |
| `operation`   | `String`     | Operation label    |

---

## payment_escrow

### `upgrade_scheduled`

Topic: `("ESCROW", "upgrade_scheduled")`

| Field           | Soroban type  | Description        |
|-----------------|---------------|--------------------|
| `new_wasm_hash` | `BytesN<32>`  | New wasm hash      |
| `apply_ledger`  | `u32`         | Ledger to apply at |

### `upgrade_cancelled`

Topic: `("ESCROW", "upgrade_cancelled")`

| Field           | Soroban type  | Description        |
|-----------------|---------------|--------------------|
| `new_wasm_hash` | `BytesN<32>`  | Cancelled wasm hash |

---

## payment_request

### `status_updated`

Topic: `("PAYMENT_REQUEST", "status_updated")`

Payload: `(u64, PaymentRequestStatus, PaymentRequestStatus)` — `(id, old_status, new_status)`.

---

## platform_stats

### `payment_recorded`

Topic: `("PLATFORM_STATS", "payment_recorded")`

Payload: `(i128, bool, u64)` — `(amount_usd, settled, next_tp)`.

---

## rbac_access

### `role_granted`

Topic: `("RBAC", "role_granted")`

| Field        | Soroban type | Description        |
|--------------|--------------|--------------------|
| `account`    | `Address`    | Account granted    |
| `role`       | `Role`       | Granted role       |
| `granted_by` | `Address`    | Caller             |

### `role_revoked`

Topic: `("RBAC", "role_revoked")`

| Field        | Soroban type | Description        |
|--------------|--------------|--------------------|
| `account`    | `Address`    | Account revoked    |
| `revoked_by` | `Address`    | Caller             |

### `super_admin_transferred`

Topic: `("RBAC", "super_admin_transferred")`

| Field        | Soroban type | Description        |
|--------------|--------------|--------------------|
| `account`    | `Address`    | New super admin    |
| `role`       | `Role`       | `Role::SuperAdmin` |
| `granted_by` | `Address`    | Previous super admin |

---

## reconciliation

### `submitted`

Topic: `("RECONCILIATION", "submitted")`

| Field              | Soroban type  | Description        |
|--------------------|---------------|--------------------|
| `merkle_root`      | `BytesN<32>`  | Merkle root        |
| `submitted_at`     | `u64`         | Timestamp          |
| `submitted_ledger` | `u32`         | Ledger             |
| `batch_id`         | `u32`         | Batch ID           |

### `completed`

Topic: `("RECONCILIATION", "completed")`

| Field                 | Soroban type | Description        |
|-----------------------|--------------|--------------------|
| `run_id`              | `u32`        | Run ID             |
| `discrepancies_found` | `u32`        | Mismatch count     |
| `timestamp`           | `u64`        | Completion time    |

---

## settlement_ledger (additional)

### `settlement_archived`

Topic: `("SETTLEMENT_LEDGER", "settlement_archived")`

| Field                | Soroban type  | Description        |
|----------------------|---------------|--------------------|
| `payment_id`         | `BytesN<32>`  | Payment ID         |
| `merchant`           | `Address`     | Merchant           |
| `archived_at_ledger` | `u32`         | Ledger archived at |

### `settlement_reversed`

Topic: `("SETTLEMENT_LEDGER", "settlement_reversed")`

| Field        | Soroban type  | Description        |
|--------------|---------------|--------------------|
| `payment_id` | `BytesN<32>`  | Payment ID         |
| `merchant`   | `Address`     | Merchant           |
| `amount`     | `i128`        | Reversed amount    |
| `reason`     | `String`      | Reversal reason    |

---

## slippage_protection

### `max_slippage_set`

Topic: `("SLIPPAGE_PROTECTION", "max_slippage_set")`

| Field     | Soroban type | Description        |
|-----------|--------------|--------------------|
| `old_bps` | `u32`        | Previous max bps   |
| `new_bps` | `u32`        | New max bps        |

### `pair_max_slippage_set`

Topic: `("SLIPPAGE_PROTECTION", "pair_max_slippage_set")`

| Field     | Soroban type | Description        |
|-----------|--------------|--------------------|
| `asset_a` | `Address`    | First asset        |
| `asset_b` | `Address`    | Second asset       |
| `old_bps` | `u32`        | Previous max bps   |
| `new_bps` | `u32`        | New max bps        |

### `twap_window_set`

Topic: `("SLIPPAGE_PROTECTION", "twap_window_set")`

| Field        | Soroban type | Description        |
|--------------|--------------|--------------------|
| `old_window` | `u32`        | Previous window    |
| `new_window` | `u32`        | New window         |

### `exceeded`

Topic: `("SLIPPAGE", "exceeded")`

| Field     | Soroban type | Description        |
|-----------|--------------|--------------------|
| `expected`| `i128`       | Expected amount    |
| `actual`  | `i128`       | Actual amount      |
| `max_bps` | `u32`        | Max allowed bps    |

---

## Notes for the indexer

- All `i128` values represent **USDC stroops** (1 USDC = 10,000,000 stroops).
- `fiat_currency` is an ISO 4217 code; historical records written before
  multi-currency support default to `"NGN"`.
- If a new field is added to any event struct, bump the version comment in
  `SorobanEventIndexerService` and update this file.
