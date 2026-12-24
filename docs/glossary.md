# Glossary

Definitions of the Soroban and Stellar terms used across this repository. Terms
are grouped by area. Where a term is defined in more depth in this repo, the
related doc is linked. Official Stellar references are linked where they exist.

Official docs: [Stellar developer docs](https://developers.stellar.org/docs) ·
[Soroban smart contracts](https://developers.stellar.org/docs/build/smart-contracts/overview)

## Ledger and network

**Ledger**
: One block of the Stellar network's shared state. Ledgers close roughly every
  5 seconds. Contract storage TTLs are measured in ledgers, not wall-clock time.
  Used throughout `contracts/` (for example `DEFAULT_MAX_TTL_LEDGERS = 518_400`
  in `dabdub_contracts/contracts/payment_escrow/src/lib.rs`).

**Ledger entry**
: A single stored record in the ledger, such as an account, a trustline, a
  contract's code, or one key of contract storage. Each entry carries its own
  TTL and can be archived independently.

**Stroop**
: The smallest unit of XLM: 1 XLM = 10,000,000 stroops (1 stroop = 1e-7 XLM).
  Fees and rent are paid in stroops. The `docs/storage-strategy.md` cost
  estimates are denominated in stroops.

**Horizon**
: The HTTP API that serves historical and account-level data from the Stellar
  network (balances, transactions, payments, streams). The backend uses it to
  watch deposit addresses and fetch fee stats. See the
  [Horizon API reference](https://developers.stellar.org/docs/data/apis/horizon).

**Soroban RPC**
: The JSON-RPC endpoint that simulates, submits and reads Soroban transactions
  and events. Configured through `SOROBAN_RPC_URL`. Distinct from Horizon: RPC
  serves contract state and events, Horizon serves classic account data and
  history. See the
  [Soroban RPC reference](https://developers.stellar.org/docs/data/apis/rpc).

**XDR (External Data Representation)**
: The binary encoding Stellar uses for transactions, ledger entries, and
  contract events. Event payloads in this repo are described in
  [`docs/events.md`](events.md), and the indexer must decode them. See
  [Stellar XDR](https://developers.stellar.org/docs/learn/fundamentals/stellar-data-structures/xdr).

## Smart contracts

**Soroban**
: Stellar's smart-contract platform. Contracts are compiled to WebAssembly
  (WASM), run in a sandbox, and are written here in Rust with `soroban-sdk`.

**WASM (WebAssembly)**
: The compiled contract bytecode. This repo targets `wasm32v1-none` and enforces
  a 64 KB size budget per contract (`WASM_SIZE_LIMIT` in the `Makefile`). Larger
  WASM means higher ledger rent.

**WASM hash**
: The SHA-256 hash of a contract's WASM. Uploading the same bytecode twice
  produces the same hash. Deployment and upgrade records in
  [`docs/deployment.md`](deployment.md) and
  [`docs/escrow_upgrade_procedure.md`](escrow_upgrade_procedure.md) record it so
  the exact artifact can be verified.

**Contract ID (C-address)**
: The address of a deployed contract instance, starting with `C`. Callers and the
  indexer refer to contracts by this ID (`SOROBAN_EVENT_CONTRACT_IDS` in the
  README). A contract upgrade in place keeps its ID; redeploying a new instance
  produces a new one.

**Contract instance**
: The per-contract entry that holds the contract's executable reference and its
  instance storage. It has its own TTL, which governs all instance storage keys.

**Constructor**
: Initialization logic run once at deployment, which sets the contract's
  initial state (for example its admin and token addresses).

**Upgrade (in-place WASM upgrade)**
: Replacing a contract's WASM with `env.deployer().update_current_contract_wasm`
  while keeping the contract ID and storage. Only `payment_escrow` does this;
  see [`docs/escrow_upgrade_procedure.md`](escrow_upgrade_procedure.md).

**Multisig (`multisig_admin`)**
: An account or contract configuration that requires a threshold of signers to
  authorize an action. Used for privileged admin calls.

## Storage, TTL and rent

**Storage class**
: Soroban exposes three classes of contract storage, each with a different
  lifetime and cost. See the full table in
  [`docs/storage-strategy.md`](storage-strategy.md).

**Instance storage**
: Contract-wide configuration (admin, token addresses, counters, limits) shared
  by all calls. It is loaded on every invocation, so it should stay small. It
  shares the contract instance's TTL, so every instance key expires together.

**Persistent storage**
: Per-key data that must survive and be recoverable, such as per-payment records
  or merchant records. It has its own TTL and is archived, not deleted, if the
  TTL lapses.

**Temporary storage**
: Per-key data that is only valid for a bounded window, such as nonces or
  short-lived approvals. It is deleted when its TTL expires and cannot be
  restored.

**TTL (time to live)**
: The number of ledgers an entry remains live before it expires or is archived.
  Contracts extend it with `extend_ttl(key, threshold, extend_to)`. The `_LEDGERS`
  constants in the contracts define the window.

**Rent**
: The fee for keeping ledger entries live. Rent is charged in stroops by byte
  and by ledger for persistent and instance entries. Extending TTL is how a
  contract pays rent.

**Archival (state archival)**
: When a persistent entry's TTL lapses, the entry is moved out of live state into
  an archive. It is not deleted and can be restored. Archived records are the
  main data-loss risk the TTL extension code guards against. See
  [Stellar state archival](https://developers.stellar.org/docs/learn/fundamentals/contract-development/storage/state-archival).

**Restore**
: Bringing an archived persistent entry back to live state, with a transaction
  that pays rent. A restore can only apply to persistent entries; temporary
  entries are never restored.

**Eviction**
: Automatic deletion of temporary entries when their TTL expires. The term
  distinguishes temporary data (evicted) from persistent data (archived).

## Transactions and fees

**Footprint**
: The set of ledger keys a transaction reads and writes. A Soroban transaction
  must declare its footprint up front, which is why simulation is required before
  submitting. Storage used by a contract is kept small so the footprint stays
  within network limits (see `platform_stats` for an example that avoids growing
  the shared instance footprint).

**Simulation**
: A dry run of a Soroban transaction through Soroban RPC. It returns the
  footprint, resource fees, and auth entries needed to submit the transaction.
  Use it before any deployment or invocation; never estimate by hand.

**Resource fee**
: The Soroban-specific fee for instructions, read and write bytes, ledger reads
  and writes, and rent, on top of the base inclusion fee. Derived from simulation.

**Base inclusion fee**
: The classic per-operation fee, 100 stroops per operation at the current
  network setting, paid regardless of resource use. See the cost breakdown in
  [`docs/storage-strategy.md`](storage-strategy.md).

**Auth entry (SorobanAuthorizationEntry)**
: A signed authorization that lets a contract act for an address, such as
  authorizing a token transfer on a user's behalf. Multisig and admin checks
  depend on these being signed by the correct addresses.

**Sequence number**
: The per-account counter every transaction must use in order. Replayed or
  out-of-order transactions with an old sequence number are rejected.

**Memo**
: An optional text, ID, or hash attached to a classic payment. Used to match
  deposits to merchant or payment records when the account address alone is
  not enough.

## Assets and tokens

**Asset**
: A token on Stellar, identified by code and issuer (classic), or by a contract
  address (Soroban). USDC and XLM are the assets used by the escrow contracts.

**Trustline**
: A classic account's opt-in to hold a non-native asset. Accounts cannot receive
  an asset without a trustline.

**SAC (Stellar Asset Contract)**
: A built-in Soroban contract that wraps a classic asset (for example USDC or
  XLM) so smart contracts can transfer it through the token interface.

**SEP-41 (token interface)**
: The Stellar Ecosystem Proposal that defines the standard Soroban token
  interface: `transfer`, `allowance`, `balance`, `approve`, and related
  functions. The escrow contracts use `soroban_sdk::token::Client` against this
  interface. See the
  [SEP-41 specification](https://github.com/stellar/stellar-protocol/blob/master/ecosystem/sep-0041.md).

**Stellar (SEP)**
: Stellar Ecosystem Proposals, the numbered specifications for interoperability
  (for example SEP-41 for tokens). Looked up at
  [stellar-protocol](https://github.com/stellar/stellar-protocol/tree/master/ecosystem).

**USDC (on this repo)**
: The stablecoin used for settlement. Amounts in `payment_escrow`, `events.md`
  and the fee contracts are USDC stroops, where 1 USDC = 10,000,000 units
  (7 decimals). The `i128` amount fields carry these raw units.

**Amount units (`i128`)**
: Token amounts are stored as the raw integer unit of the asset (stroops for
  XLM and USDC). Never store display amounts or floats for money.

## Repo-specific terms

**Settlement**
: The step that moves a payment's funds to the merchant and records the result
  on chain (`settlement_ledger`). Net amount is `amount - fee`.

**Escrow**
: Funds held by `payment_escrow` until a payment is released, refunded or
  expired.

**Payment expiry / refund**
: A payment past its TTL (`ttl_ledgers`) can be expired and the customer
  refunded. This is distinct from storage TTL, though the two are linked: the
  record's storage TTL must outlive the business expiry.

**Reconciliation**
: Matching on-chain settlement and payment records with off-chain (fiat or bank)
  records to confirm no funds were lost or duplicated.

**Confirmation (`stellar_confirmations`)**
: The tracked state of a Stellar transaction until it is considered final
  enough to act on.

**Indexer**
: The backend service (`SorobanEventIndexerService`) that reads contract events
  from Soroban RPC, decodes their XDR, and stores them in Postgres. See
  [`docs/events.md`](events.md).
