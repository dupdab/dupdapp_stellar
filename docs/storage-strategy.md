# Soroban Storage Strategy

This document describes how the Dabdub contracts use Soroban storage, why each
storage class was chosen for each key, what TTL (time-to-live) the code
actually sets, and what rent each choice implies. It also gives a decision
matrix for new storage, lists the gaps found in the current code, and estimates
the storage cost of a single payment.

Everything in the per-contract sections was checked against the contract
sources in `dabdub_contracts/contracts/*/src/lib.rs`. If you change a storage
call, update the matching section in the same PR.

## Storage classes in Soroban

| Class | Scope | Lifetime | Eviction | Cost / rent |
|-------|-------|----------|----------|-------------|
| `instance` | Per contract instance | Shares one TTL with the contract instance entry | If the instance TTL lapses, the instance is archived and all instance keys go with it | Every call reads the whole instance map, so cost grows with its size. Rent is paid on the shared instance TTL, not per key |
| `persistent` | Per key | Explicit TTL per entry, set with `extend_ttl` | If TTL lapses the entry is archived, not deleted. It can be restored, but restore costs a fee | Rent is paid per entry, per byte, for each ledger of TTL. Extending TTL pays rent up front |
| `temporary` | Per key | Explicit TTL per entry, set at write time | Deleted when TTL expires. Cannot be restored | Cheapest per entry, but data is gone on expiry |

## Decision matrix

Use the first row that matches. If none match, ask in review before adding a key.

| Question about the data | Use | Why |
|-------------------------|-----|-----|
| Small, contract-wide config (admin, token addresses, fee parameters, counters) that most calls read? | **Instance** | Read on the hot path; small and fixed-size, so the per-call read cost stays low |
| Per-user, per-merchant, or per-record data that must survive until a business event (claim, settlement, expiry, release) and must be recoverable if its TTL lapses? | **Persistent** | Durable. Archived, not deleted, when TTL lapses. Must have an explicit `extend_ttl` policy |
| Immutable audit record (settlement, payment, batch metadata)? | **Persistent**, never overwritten | Needs to be readable after the fact. Corrections are new keys (void/reversal markers), not overwrites |
| Data that is only valid for a bounded window, where losing it on expiry is the intended behaviour (replay guard, quote cache, rate-limit bucket)? | **Temporary** | Expiry is the cleanup. Set TTL to the window at write time. Never extend it |
| Data that is loss-tolerant but hard to bound (for example, a list that grows with every event)? | **Neither.** Page it across keys | A single entry that grows without bound will eventually exceed Soroban's per-entry size limit. See `settlement_ledger` below |
| Data that is read on most calls but large? | **Neither** in instance. Move it to persistent and read the key you need | Large instance maps raise the cost of every call |

Rules that follow from the matrix:

- Do not put per-user or per-record data in instance storage. Instance is
  shared, and its TTL archives every key at once.
- Do not use temporary storage for anything whose loss would move money or
  change an authorization outcome. An expired temporary entry is treated as
  absent.
- Any new persistent key needs an `extend_ttl` policy written in this document,
  or a comment in the contract explaining why it does not need one.

## Current state: storage classes in use

Across all contracts, as of this revision:

- **`temporary` is not used by any contract.** The previous revision of this
  document described temporary entries for `admin_auth` (proposal approvals),
  `batch_payments` (replay keys) and `liquidity_router` (quote cache). None of
  those exist in code. If replay or quote caching is needed, add it through the
  decision matrix above.
- **`stellar_confirmations` uses no storage.** It is stateless.
- **`rbac_access` uses no instance storage.** All of its state is persistent.

## Per-contract storage

Each entry lists the key families, why they are in that class, the TTL the code
sets, and the rent implication. "No extension" means the code never calls
`extend_ttl` on that key.

### `admin_auth`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Version`, `SuperAdmin`, `AdminIndex` | Read on every authorization check; small | No extension | Cheap per call. Instance TTL is not extended, so the contract is at risk of archival if idle |
| Persistent | `Admin(Address)` per admin record | Per-admin record that must persist until removed | No extension | Rent accrues per admin; removed records stop costing rent |
| Temporary | none | | | |

### `admin_timelock`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `MinDelay`, `Version` | Read on every queue, execute and cancel | No extension | Cheap per call |
| Persistent | `Pending(op_id)` queued operations and batches; `Executed(op_id)` markers; `Executor(op_id)` | A queued operation must survive until execution or cancellation, which can be many ledgers later. `Executed` markers guard against replay and must not expire | No extension | `Executed` markers accumulate forever, one per operation. Rent grows linearly with total operations. Accepted for replay protection |
| Temporary | none | | | |

### `batch_payments`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `MinAmount`, `MaxAmount`, `Counter` | Config and counter read on each batch | No extension | Cheap per call |
| Persistent | `Payment(id)` | Payment records are audit data and must be readable after the fact | No extension | Rent per payment record. Because there is no extension, records will archive when their TTL lapses (see Gaps) |
| Temporary | none | No replay keys exist in code | | |

### `contract_registry`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin` | Read on every registry write | No extension | Cheap per call |
| Persistent | `Address(name)` registry entries | Name-to-address mappings must not expire silently | No extension | One entry per registered name |
| Temporary | none | | | |

### `fee_calculator`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `FeeTiers`, `MinFeeStroops`, `MinFeeBps`, `MaxFeeBps`, `SettlementCaller` | Fee parameters read on every fee computation | No extension | Cheap per call. The tier list is in instance, so keep it short |
| Persistent | `MerchantVolume(merchant)` | Per-merchant running volume that selects a fee tier. It is a financial input, so it must survive | No extension | Rent per merchant. Because there is no extension, a dormant merchant's volume can archive and reset its tier (see Gaps) |
| Temporary | none | | | |

### `fee_distributor`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `Recipients`, `UsdcToken`, `AllowedCaller`, `AllowedRecipient(addr)`, `MaxRecipients`, `PendingRecipients` | Configuration and the recipient allowlist are read on every distribution | `extend_ttl` on the instance during recipient scheduling | Every `AllowedRecipient` key sits in instance, so the instance grows with the number of allowed recipients |
| Persistent | none | | | |
| Temporary | none | | | |

The earlier revision of this document said per-recipient accrued balances are
stored in persistent storage. The contract has no accrued-balance storage. It
distributes on each call.

### `liquidity_router`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `ApprovedPools`, `DepthThresholdBps`, `SlippageProtection`, `MaxOracleAgeSeconds`, `RouteDisabled(route)`, `RouteFailures(route)` | Router configuration and per-route circuit-breaker state, read on each route check | No extension | Per-route keys grow with the route count, so the instance grows too |
| Persistent | none | | | |
| Temporary | none | No quote cache exists in code | | |

`set_depth_threshold_bps` read `Admin` from persistent storage, but `Admin` is
written to instance storage. That check always failed with `admin not set`. It
now reads from instance storage, matching every other admin check in the
contract.

### `merchant_registry`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `PendingAdmin`, `MerchantCount` | Config and counter read on most calls | No extension | Cheap per call |
| Persistent | `Merchant(addr)` records; `MerchantAt(index)` index slots | Merchant records must survive. Index slots make the list enumerable | No extension | Rent per merchant. Records will archive when their TTL lapses (see Gaps) |
| Temporary | none | The module doc states that nothing here is safe to lose on expiry | | |

### `multisig_admin`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admins`, `Threshold`, `NextProposalId` | Signer set and threshold read on every approval | No extension | Cheap per call |
| Persistent | `Proposal(id)` | Proposals must survive until executed or expired | No extension | Rent per proposal |
| Temporary | none | | | |

### `payment_escrow`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `XlmToken`, `UsdcToken`, `DefaultTtlLedgers`, `MaxTtlLedgers`, `MaxDisputeWindowLedgers`, `RegistryContract`, `MultisigAdmin`, `TimelockContract`, `EmergencySigners`, `EmergencyTreasury`, `EmergencyCooldownLedgers`, `EmergencyLastDrainLedger`, `Reentrancy`, `UpgradeDelayLedgers`, `LargeReleaseThreshold`, `Version`, `PendingUpgradeHash`, `PendingUpgradeLedger`, `MaxPaymentAmount(asset)` | Hot config and emergency/upgrade state | `extend_ttl` on the instance during `deposit`, to `retention` | Instance is the largest map in the codebase. Its TTL is tied to the most recent deposit |
| Persistent | `Payment(id)`, partial-release, release, expire, refund and dispute keys | Escrowed funds must not be lost before their expiry. Each key is an escrow record | `extend_ttl` on write to `ttl_ledgers + 1` at deposit; to `MAX_TTL_LEDGERS` on partial, dispute and on read | Rent per escrow record for the full retention window. Reads extend TTL, so a read is a rent-paying operation |
| Temporary | none | | | |

This contract is the one place where read paths extend TTL. The earlier
revision said read paths never do. That was wrong. The `get_payment` read path
extends TTL on purpose, so a payment does not archive before its expiry.

### `payment_request`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `NextId` | Config and counter | No extension | Cheap per call |
| Persistent | `Request(id)` | Payment requests are referenced until settled | No extension | Rent per request |
| Temporary | none | | | |

### `platform_stats`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `TotalMerchants`, `TotalPayments`, `TotalSettledVolumeUsd`, `PartnerOk`, `StatsHistoryDays` | Counters and config read on every stats query | No extension | Cheap per call |
| Persistent | `ActiveBucket(bucket)` rolling window buckets; `StatsSnapshot(day)` daily snapshots | Buckets are a rolling window, so they are short-lived by design but must survive that window. Snapshots are kept for the history window | `extend_ttl` to `ACTIVE_BUCKET_TTL_LEDGERS` on bucket write; to `STATS_SNAPSHOT_TTL_LEDGERS` on snapshot write | Rent per bucket and per snapshot. Old snapshots are removed when history is trimmed |
| Temporary | none | `ActiveBucket` is a candidate for temporary storage, since its TTL is set to the window. Not migrated | | |

### `rbac_access`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | none | | | |
| Persistent | `Role(addr)`, `RoleCount(addr)`, `SuperAdminCount` | Role assignments are authorization state and must not expire | No extension | Rent per account with a role. A lapsed role entry would silently remove access, so this is a high-priority gap (see Gaps) |
| Temporary | none | | | |

### `reconciliation`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `CurrentBatch` (the latest batch only), `NextBatchId` | Config, counter and the latest batch | No extension | Each batch write also overwrites `CurrentBatch` in instance, so instance rent is bounded by one batch |
| Persistent | `Batch(id)` | Every batch is kept in full for audit | No extension | Rent per batch |
| Temporary | none | | | |

### `settlement_ledger`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `FeeCalculatorContract`, `AllCount` | Config and counter | No extension | Cheap per call |
| Persistent | `Settlement(id)`, `Void(id)`, `Reversal(id)`, `RecordedLedger(id)`, `MerchantCount(addr)`, `MerchantPage(addr, page)`, `MerchantReversalIndex(addr)`, `MerchantReversalCount(addr)`, `AllIndex` | Settlements are immutable financial records. Void and reversal markers are append-only corrections | `Archived(id)` is extended to `ARCHIVE_TTL_EXTEND_TO` (about 30 days) when `archive_settlements` runs, at a threshold of `ARCHIVE_TTL_THRESHOLD` (about 1 day). Live `Settlement(id)` entries have no extension until archived | Rent per record. `AllIndex` is a single entry that holds every settlement ID and is rewritten on each settlement (see Gaps) |
| Temporary | none | | | |

### `slippage_protection`

| Class | Keys | Why | TTL in code | Rent implication |
|-------|------|-----|-------------|------------------|
| Instance | `Admin`, `MaxSlippageBps`, `TwapWindow`, `PairMaxSlippageBps(pair)` | Config read on every quote check | No extension | Per-pair keys grow with the pair count |
| Persistent | `PriceSample(pair_a, pair_b)` | A TWAP sample buffer, pruned on each write | No extension | Rent per pair. Samples are pruned to the TWAP window, so the buffer stays bounded |
| Temporary | none | `PriceSample` is a rolling window and is a candidate for temporary storage. Not migrated | | |

## TTL policy in code

The contracts currently call `extend_ttl` in four places. Everywhere else,
TTL is set once at write time and never refreshed.

| Contract | Class | When | Threshold / target |
|----------|-------|------|--------------------|
| `fee_distributor` | Instance | Recipient update scheduling | `RECIPIENT_UPDATE_DELAY_LEDGERS` |
| `payment_escrow` | Instance | `deposit` | `retention` |
| `payment_escrow` | Persistent | `deposit`, partial release, dispute, read | `ttl_ledgers + 1` at deposit; `MAX_TTL_LEDGERS` elsewhere |
| `platform_stats` | Persistent | Bucket write; snapshot write | `ACTIVE_BUCKET_TTL_LEDGERS`; `STATS_SNAPSHOT_TTL_LEDGERS` |
| `settlement_ledger` | Persistent | Archive | `ARCHIVE_TTL_THRESHOLD` (17,280) / `ARCHIVE_TTL_EXTEND_TO` (518,400) |

`DEFAULT_MAX_TTL_LEDGERS` in `payment_escrow` is 518,400 ledgers (about 30 days
at 5 seconds per ledger). Use the constant names above, not literal numbers,
when you change a value.

Operators should monitor TTLs on the contracts that do not extend them (see
Gaps). Re-invoking a mutating path is the only current way to refresh TTL for
those contracts.

## Gaps

These are places where the code does not match what the strategy requires.
They are listed by risk. None are fixed in this change, because each one
changes TTL policy or contract behaviour and needs a product decision.

1. **`rbac_access` persistent roles have no TTL extension.** A lapsed
   `Role(addr)` entry archives and the account loses its role. Highest
   priority. Decide on a TTL and extend it on role grant and on use.
2. **Most contracts never extend their instance TTL.** Instance storage shares
   one TTL with the contract. If no call extends it, the whole contract's config
   can archive. The earlier revision claimed every state-changing entry point
   extends it. Only `fee_distributor` and `payment_escrow` do.
3. **`merchant_registry` module doc promises TTL extension that is not there.**
   The module doc says instance and persistent TTL are extended on each
   state-changing admin call. There are no `extend_ttl` calls in the contract.
   Either implement the policy or change the doc.
4. **`settlement_ledger` `AllIndex` is one unbounded entry.** Every
   `record_settlement` loads, appends to and rewrites the whole vector. Soroban
   caps a single ledger entry at 64 KiB (verify against the current network
   config). At 32 bytes per ID, plus XDR overhead, this will fail somewhere in
   the low thousands of settlements. Estimate, roughly 70% confidence. The fix is
   to page `AllIndex` the same way `MerchantPage` is paged.
5. **`settlement_ledger` live `Settlement(id)` entries have no TTL extension**
   until they are archived. A settlement that is never archived can lapse and
   be archived by the network without the contract's knowledge.
6. **`fee_calculator` `MerchantVolume` and `batch_payments` `Payment` have no
   TTL extension.** A dormant merchant's volume can archive and reset its fee
   tier. Payment records can archive before audit.
7. **`slippage_protection` `PriceSample` is persistent with no TTL.** The buffer
   is pruned on write, so it is bounded, but a stale pair's samples can archive.
   This is a decision: keep it persistent and accept archival, or move it to
   temporary and let expiry clean it up.
8. **`admin_timelock` `Executed` markers accumulate forever.** This is
   intentional for replay protection. Note it when estimating long-term rent.

## Storage cost per payment

This estimate uses the Stellar fee schedule as of the Soroban mainnet launch
(refer to `https://developers.stellar.org/docs/learn/fees` for the current
values). The relevant inputs are:

- **Base inclusion fee**: 100 stroops per operation (1 stroop = 1e-7 XLM).
- **Resource fee**: charged for CPU instructions, ledger reads/writes, and
  rent. Rent is charged per ledger-entry-byte per ledger, currently on the order
  of `1e-5` stroops per byte per ledger for persistent entries.
- **Ledger entry size**: a payment record (recipient `Address` + `i128` amount +
  metadata) is roughly 120 bytes serialized.

For a single payment through `batch_payments`:

1. **Instance read/write**: ~2 reads + 1 write of the small instance entry
   (~200 bytes). Negligible rent; dominated by the base resource fee.
2. **Persistent write**: one payment record (~120 bytes). The estimate assumes a
   30-day TTL (~518,400 ledgers). `batch_payments` does not set or extend that
   TTL in code (see Gaps, item 6), so the real rent is only what the default TTL
   provides. Rent at the assumed TTL ≈ `120 bytes × 518,400 ledgers × 1e-5
   stroops` ≈ **622 stroops** (~0.0000622 XLM).
3. **Replay protection**: none in code today, so no temporary write is counted.
4. **Base + resource fee**: the inclusion fee plus CPU/memory resource fee is
   typically a few hundred stroops for a simple transfer.

**Total estimated storage cost per payment: ~1,000–1,500 stroops
(~0.0001–0.00015 XLM)**, dominated by the persistent payment record's rent over
its TTL window. This is an order-of-magnitude estimate. The rent rate is
unverified, and the 30-day TTL is an assumption the code does not yet enforce.
Re-run the estimate whenever the fee schedule or record layout changes.

## Assumptions and caveats

- Ledger close time is assumed to be ~5 seconds.
- Rent rates, resource fees and the 64 KiB entry-size cap are taken from the
  published Stellar and Soroban documentation. They may change via protocol
  upgrades. Verify before relying on them for budgeting.
- Sizes are approximate serialized sizes. Use `env.storage()` instrumentation or
  the Soroban CLI to measure exact footprints before relying on these numbers.
