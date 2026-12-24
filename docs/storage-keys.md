# Storage Keys Reference

This file lists every storage key used by the DabDub Soroban contracts, its storage type, and the rationale. See `storage-strategy.md` for the policy behind these choices.

## Storage types and TTL policy

Soroban exposes three storage classes, each with its own lifetime and TTL
extension rules. See the Soroban storage TTL documentation for the underlying
model: <https://developers.stellar.org/docs/learn/smart-contracts/storage>
(and the `extend_ttl` reference at
<https://developers.stellar.org/docs/learn/smart-contracts/storage#ttl>).

| Storage type | Scope | TTL behaviour | Extension policy in these contracts |
|--------------|-------|---------------|-------------------------------------|
| **Instance** | Per contract instance | One shared TTL for all instance keys; archived with the instance | Extended on every state-changing entry point via `env.storage().instance().extend_ttl(threshold, extend_to)` (1 day threshold / 7 days target). |
| **Persistent** | Per key | Explicit per-key TTL; archived (restorable) if it lapses | Extended on write and on mutating read paths via `env.storage().persistent().extend_ttl(&key, threshold, extend_to)` (7 days threshold / 30 days target). Read-only paths do not extend TTL. |
| **Temporary** | Per key | Explicit per-key TTL; evicted permanently on expiry, never restored | Set at write time to the minimum window covering the feature's validity (e.g. replay window, proposal lifetime). Never extended — expiry is the cleanup mechanism. |

## settlement_ledger

| Key | Storage Type | Value | TTL Notes |
|-----|--------------|-------|-----------|
| `Admin` | Instance | `Address` | Shared instance TTL; extended on every state-changing call (1 day threshold / 7 days target). |
| `FeeCalculatorContract` | Instance | `Address` | Shared instance TTL; extended with the instance on every state-changing call. |
| `Settlement(BytesN<32>)` | Persistent | `SettlementRecord` struct | Financial record retained for audit. TTL extended on write/mutating read (7 days threshold / 30 days target); moved to `Archived` by `archive_settlements`. |
| `Archived(BytesN<32>)` | Persistent | `SettlementRecord` struct | Written by `archive_settlements` with an explicit `extend_ttl` to `ARCHIVE_TTL_EXTEND_TO` (518,400 ledgers ≈ 30 days) once remaining TTL drops below `ARCHIVE_TTL_THRESHOLD` (17,280 ledgers ≈ 1 day). |
| `RecordedLedger(BytesN<32>)` | Persistent | `u32` ledger sequence | Used by `archive_settlements` to decide eligibility; extended on write with the persistent policy. |
| `MerchantIndex(Address)` | Persistent | `Vec<BytesN<32>>` | Legacy unbounded index; extended on write with the persistent policy. |
| `MerchantPage(Address, u32)` | Persistent | `Vec<BytesN<32>>` | Bounded page of payment IDs; extended on write with the persistent policy. |
| `MerchantCount(Address)` | Persistent | `u32` | Per-merchant settlement count; extended on write with the persistent policy. |
| `AllCount` | Persistent | `u32` | Platform-wide settlement count; extended on write with the persistent policy. |
| `AllIndex` | Persistent | `Vec<BytesN<32>>` | Platform-wide ordered settlement IDs; extended on write with the persistent policy. |
| `Void(BytesN<32>)` | Persistent | `SettlementVoid` struct | Append-only void marker; extended on write with the persistent policy. |
| `Reversal(BytesN<32>)` | Persistent | `SettlementReversal` struct | Append-only reversal marker; extended on write with the persistent policy. |
| `MerchantReversalIndex(Address)` | Persistent | `Vec<BytesN<32>>` | Ordered reversal IDs per merchant; extended on write with the persistent policy. |
| `MerchantReversalCount(Address)` | Persistent | `u32` | Per-merchant reversal count; extended on write with the persistent policy. |

> Note: the `settlement_ledger` contract currently declares no `Temporary`
> storage keys. Replay protection is enforced by the backend/escrow layer, not
> by a `Nonce` key in this contract.
