# Cross-Contract Trust Model

This document records the implicit trust assumptions behind every cross-contract
call in `dabdub_contracts/contracts/`. Soroban has no built-in notion of a
"trusted callee": a contract that calls another contract trusts whatever code
currently lives at the address it was configured with. This page makes those
assumptions explicit so reviewers can check them.

## Trust relationship diagram

```
                        ┌──────────────────────┐
                        │   admin_auth         │  (VERSION = 1, ABI version
                        │  role registry       │   checked against Cargo.toml)
                        └──────────┬───────────┘
                                   │ admin/role lookups are off-chain
                                   │ (no on-chain cross-contract call)
        ┌──────────────────────────┼───────────────────────────┐
        │                          │                           │
┌───────▼────────┐        ┌────────▼─────────┐        ┌────────▼─────────┐
│ payment_escrow │        │ settlement_ledger│        │ liquidity_router │
│                │        │                  │        │                  │
│ registry:      │        │ fee_calculator:  │        │ slippage_        │
│ Option<Address>│        │ Address (ctor)   │        │ protection:      │
│ set_registry() │        │                  │        │ Address (admin)  │
└───┬────────┬───┘        └────────┬─────────┘        └───┬──────────┬───┘
    │        │                     │                      │          │
    │        │ is_approved()       │ calculate_fee()      │ check_   │ transfer()
    │        │                     │                      │ slippage │
    │        ▼                     ▼                      ▼          ▼
    │  ┌──────────────────┐  ┌──────────────────┐  ┌────────────────────┐
    │  │ merchant_registry│  │  fee_calculator  │  │ slippage_protection│
    │  │ (admin-gated     │  │ (pure, no auth   │  │ (pure, no auth     │
    │  │  approvals)      │  │  on read path)   │  │  on read path)     │
    │  └──────────────────┘  └──────────────────┘  └────────────────────┘
    │
    │ token::Client::transfer()
    ▼
┌──────────────────────────────────────────────────────────────────────┐
│ SEP-41 token contracts (XLM, USDC, fiat) — trusted by address only   │
└──────────────────────────────────────────────────────────────────────┘

┌──────────────────────┐        ┌──────────────────────┐
│ admin_timelock       │        │ multisig_admin       │
│ no cross-contract    │        │ no cross-contract    │
│ calls; version check │        │ calls; proposals are │
│ is self-referential  │        │ never dispatched     │
└──────────────────────┘        └──────────────────────┘
```

## Trusted contracts and how trust is verified

| Caller | Callee | How the address is trusted | Auth on the call | Version check |
| --- | --- | --- | --- | --- |
| `payment_escrow` | `merchant_registry` | `DataKey::RegistryContract`, set only by admin via `set_registry`; removal requires two distinct emergency signers | none (read-only `is_approved`) | none |
| `payment_escrow` | token contracts | `xlm_token` / `usdc_token` fixed in `__constructor` | token `transfer` requires the escrow's own auth | none |
| `settlement_ledger` | `fee_calculator` | `DataKey::FeeCalculatorContract`, fixed in `__constructor` | none (read-only `calculate_fee`) | none |
| `liquidity_router` | `slippage_protection` | `DataKey::SlippageProtection`, set only by admin via `set_slippage_protection` | none (read-only `check_slippage`) | none |
| `liquidity_router` | token contracts | `usdc_token` / `fiat_token` passed per call by the authenticated merchant | token `transfer` requires the router's own auth | none |
| `liquidity_router` | AMM pool | `ApprovedPools` allowlist, admin-gated via `add_pool` (max 100) | none (read-only `get_reserves`) | none |
| `fee_distributor` | USDC token | `usdc_token` fixed at construction | token `transfer` requires the distributor's own auth | none |

### Address check

Every cross-contract target is an `Address` stored in contract state and
written only by an admin-gated setter (`set_registry`,
`set_slippage_protection`, `add_pool`) or fixed in the constructor. There is no
caller-supplied callee address on any value-moving path, so a caller cannot
redirect a call to an attacker contract. `liquidity_router::check_and_route`
does take a `pool_address` argument, but it is only used to read reserves and
the route decision is bounded by the admin allowlist and depth threshold.

### Auth

Soroban auth is per-address, not per-contract: a callee cannot tell whether its
caller is a contract or a user. The model therefore relies on:

* `require_auth()` on the *entry* point of every state-changing function
  (`caller.require_auth()` / `admin.require_auth()` / `merchant.require_auth()`),
  so the sub-invocation inherits the authorisation of the top-level caller.
* Read-only cross-contract calls (`is_approved`, `calculate_fee`,
  `check_slippage`, `get_reserves`) perform no auth and are safe to call by
  anyone; they must never mutate state.
* `admin_auth` and `rbac_access` are consulted off-chain by the backend and
  deployment scripts. No contract cross-checks them on-chain, so role
  separation is a deployment convention, not an on-chain guarantee.

### Version check

Only `admin_timelock` performs a version check, and it is self-referential: a
queued `PendingAction` records `contract_version` at queue time and
`execute_action` / `execute_batch` reject with `Error::ContractVersionMismatch`
if the contract's own `VERSION` has since changed (issue #1483). `admin_auth`
exposes `VERSION` and stores it in `DataKey::Version`, and `payment_escrow`
stores `DataKey::Version = 1`, but neither is compared against a callee.

**Gap:** no caller verifies the ABI version of a callee before invoking it. A
WASM upgrade of `fee_calculator`, `slippage_protection` or `merchant_registry`
that changes an entrypoint signature will surface as a host-level invocation
failure (the whole transaction reverts), not as a typed error. Callers must
therefore treat callee upgrades as breaking changes and re-verify the
integration in the same release.

## Assumptions a reviewer must confirm

1. The admin key for each contract is held by the same trusted operator set;
   an admin can point a caller at an arbitrary callee address.
2. Callee contracts are immutable between upgrades, and upgrades go through
   `admin_timelock` / `multisig_admin` where configured.
3. Token contracts are genuine SEP-41 assets; a malicious token address would
   be able to re-enter or lie about balances.
4. Read-only callees never gain write access through the caller's auth, since
   Soroban auth is scoped to the addresses that signed the top-level
   invocation.
