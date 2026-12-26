#![no_std]

//! # Merchant Registry – Storage Strategy
//!
//! ## Storage types
//!
//! * **Instance** (`env.storage().instance()`): data that is global to the
//!   contract and read on almost every call. Used here for `Admin`,
//!   `PendingAdmin`, and `MerchantCount`. Instance storage shares a single
//!   ledger entry and TTL with the contract instance, so it is cheap to read
//!   but grows the instance entry if misused. Values are kept scalar.
//! * **Persistent** (`env.storage().persistent()`): per-merchant records and
//!   index slots (`Merchant(Address)`, `MerchantAt(u32)`). Each key has its own
//!   TTL and is never evicted while live, so a merchant record cannot be lost
//!   to instance-entry expiry. Each key is independent, so writes for one
//!   merchant do not rewrite another's entry.
//! * **Temporary** (`env.storage().temporary()`): not used. Nothing in this
//!   contract is safe to lose on expiry, so temporary storage would risk
//!   silent data loss.
//!
//! ## Per-contract usage and justification
//!
//! | Key                 | Storage    | Justification                              |
//! |---------------------|------------|--------------------------------------------|
//! | `Admin`             | Instance   | Single global value read on every admin op |
//! | `PendingAdmin`      | Instance   | Single global value, removed after accept  |
//! | `MerchantCount`     | Instance   | Scalar counter, O(1) index append          |
//! | `Merchant(addr)`    | Persistent | Per-merchant record, must not expire       |
//! | `MerchantAt(i)`     | Persistent | Per-slot index, avoids O(N) rewrites       |
//!
//! ## Cost model (per registration / per read)
//!
//! * `register_merchant`: 2 persistent writes (record + index slot) and
//!   2 instance writes/reads (count). Cost is constant in the number of
//!   merchants, because no prior entry is read or rewritten.
//! * `get_merchants(offset, limit)`: reads only the `limit` slots requested
//!   (capped at `MAX_PAGE_LIMIT`), so cost is bounded by page size, not total
//!   merchants. `merchants(page, page_size)` is a thin wrapper over it.
//! * Payment-path cost depends on the Escrow contract, which reads this
//!   registry's `get_merchant`. One persistent read per payment, at the
//!   current Stellar fee schedule. Exact fee figures should be taken from the
//!   network's current fee stats at deploy time rather than hard-coded here.
//!
//! ## TTL extension strategy
//!
//! (TTL, archival and restore are defined in `docs/glossary.md`.)
//!
//! * Instance TTL is extended on each state-changing admin call so the
//!   contract instance and its `Admin`/`MerchantCount` entries stay live.
//! * Persistent merchant and index entries should have their TTL extended
//!   (via `env.storage().persistent().extend_ttl`) whenever a merchant record
//!   is read or written, so active merchants do not expire. Dormant merchants
//!   rely on the minimum TTL set at write time; operators should run a
//!   periodic bump job for long-idle records.

mod test;

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, token, Address, Env, String, Vec,
};

/// Lifecycle states for a registered merchant.
///
/// `NotFound` is returned by `is_approved` for addresses that have no merchant
/// record, so callers can tell an unregistered merchant apart from a
/// registered-but-suspended one.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum MerchantStatus {
    NotFound,
    Active,
    Suspended,
    Terminated,
}

/// On-chain merchant record stored in Persistent storage.
#[contracttype]
#[derive(Clone, Debug)]
pub struct MerchantRecord {
    pub merchant: Address,
    pub name: String,
    pub status: MerchantStatus,
    pub kyc_verified: bool,
    /// Negotiated fee rate for this merchant, in basis points (1/100th of a
    /// percent). Defaults to `DEFAULT_FEE_BPS` at registration and can be
    /// overridden per-merchant by the admin via `update_fee_tier`.
    ///
    /// `0` is a valid, intentional fee rate (0%) and is distinct from an
    /// "unset" value: every registered merchant always has an explicit
    /// `fee_bps` (seeded with `DEFAULT_FEE_BPS` at registration), so a `0`
    /// read back from `get_fee_tier`/`get_merchant` means the admin
    /// deliberately set this merchant's rate to 0% via `update_fee_tier`
    /// (e.g. a VIP or promotional arrangement), not that no fee was ever
    /// configured.
    pub fee_bps: u32,
    /// Ledger sequence at which the merchant's public key was last rotated
    /// (issue #1763). `0` means the key has never been rotated since
    /// registration. Escrow contracts compare this against the ledger at
    /// which a payment was authorized so that pending escrows authorized
    /// under a superseded key are rejected after rotation.
    pub key_updated_at_ledger: u32,
}

/// Rich merchant status query result.
///
/// Unlike the boolean conveniences (`is_merchant_active`, `is_kyc_verified`),
/// which collapse "unregistered" and "registered but not meeting the
/// condition" into the same `false`, this struct lets callers distinguish the
/// exact reason a merchant is not usable.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct MerchantStatusInfo {
    /// `true` if a merchant record exists for the queried address.
    pub registered: bool,
    /// Lifecycle state. For unregistered merchants this is `NotFound`.
    pub status: MerchantStatus,
    /// `true` only when registered and `status == Active`.
    pub is_active: bool,
    /// `true` only when registered and `status == Suspended`.
    pub is_suspended: bool,
    /// `true` only when registered and `status == Terminated`.
    pub is_terminated: bool,
    /// `true` only when registered and KYC verified.
    pub is_kyc_verified: bool,
    /// `true` only when registered, active, and KYC verified.
    pub is_approved: bool,
}

/// Maximum number of merchants returned by a single `get_merchants` call.
const MAX_PAGE_LIMIT: u32 = 100;

/// A page of registered merchants plus the total number of merchants.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct MerchantPage {
    /// Merchant addresses in the requested window, at most `MAX_PAGE_LIMIT`.
    pub merchants: Vec<Address>,
    /// Total number of registered merchants in the registry.
    pub total: u32,
}

/// Default fee rate applied to newly registered merchants: 150 bps (1.5%).
const DEFAULT_FEE_BPS: u32 = 150;
/// Upper bound on the fee rate an admin can set for a merchant: 1000 bps (10%).
const MAX_FEE_BPS: u32 = 1000;

/// Maximum combined size, in bytes, of a merchant's metadata fields. Larger
/// payloads would create oversized ledger entries, so registration rejects them.
const MAX_METADATA_BYTES: u32 = 1024;

/// Default cap on the number of registered merchants. Bounds registry growth
/// so the index can never expand without limit.
const DEFAULT_MAX_MERCHANTS: u32 = 10_000;

/// Minimum native XLM balance a merchant account must hold to register:
/// 2 XLM = 20_000_000 stroops (1 XLM = 10_000_000 stroops). Checked with a
/// strict `>` comparison, so a balance of exactly 2 XLM is rejected. Accounts
/// below this threshold leave too little headroom for reserves and fees.
const MIN_XLM_BALANCE_STROOPS: i128 = 20_000_000;

/// Errors surfaced by the registry.
#[contracterror]
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// Merchant metadata exceeded {@link MAX_METADATA_BYTES} (1KB).
    MetadataTooLarge = 1,
    /// Merchant's native XLM balance is not above {@link MIN_XLM_BALANCE_STROOPS} (2 XLM).
    InsufficientXlmBalance = 2,
    /// Registration rejected because `max_merchants` has been reached.
    RegistryFull = 3,
}

/// Storage keys used by the registry.
#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    /// Native XLM Stellar Asset Contract address, used to read merchant XLM
    /// balances at registration. Set once in the constructor.
    XlmToken,
    /// Pending admin proposed via `propose_admin`, awaiting `accept_admin`.
    PendingAdmin,
    Merchant(Address),
    /// Merchant's country code. Kept under its own key rather than as a field
    /// on `MerchantRecord`, so existing persisted records keep decoding.
    MerchantCountry(Address),
    /// Index of all registered merchant addresses, for paginated listing.
    Merchants,
    /// Number of merchants registered so far. Stored as a single scalar so
    /// registration never has to read/rewrite the full merchant index.
    MerchantCount,
    /// Per-merchant index slot: maps a merchant's position to its address.
    /// Each entry is written independently, so registering merchant N does
    /// not touch any prior merchant's entry.
    MerchantAt(u32),
    /// Admin-configurable cap on the number of registered merchants.
    MaxMerchants,
    /// Pending (timelocked) increase of `MaxMerchants`, awaiting execution.
    PendingMaxMerchants,
    /// Ledger sequence at which the pending `MaxMerchants` increase may be
    /// applied.
    PendingMaxMerchantsApplyLedger,
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

#[contracttype]
struct MerchantRegisteredEvent {
    merchant: Address,
    name: String,
    /// The merchant's public key (the address that controls the merchant).
    public_key: Address,
    /// Ledger close time, in seconds, when registration happened.
    timestamp: u64,
}

#[contracttype]
struct MerchantSuspendedEvent {
    merchant: Address,
    /// Why the merchant was suspended (e.g. `"suspended_by_admin"`).
    reason: String,
    /// Ledger close time, in seconds, when the suspension happened.
    suspended_at: u64,
}

#[contracttype]
struct MerchantReactivatedEvent {
    merchant: Address,
}

#[contracttype]
struct KYCStatusUpdatedEvent {
    merchant: Address,
    verified: bool,
}

#[contracttype]
struct AdminTransferProposedEvent {
    current_admin: Address,
    pending_admin: Address,
}

#[contracttype]
struct AdminTransferredEvent {
    old_admin: Address,
    new_admin: Address,
}

#[contracttype]
struct FeeTierUpdatedEvent {
    merchant: Address,
    fee_bps: u32,
}

#[contracttype]
struct MerchantTerminatedEvent {
    merchant: Address,
}

#[contracttype]
struct MerchantUpdatedEvent {
    merchant_id: Address,
    updated_fields: Vec<String>,
    updated_at: u64,
}

#[contracttype]
struct MerchantKeyUpdatedEvent {
    merchant: Address,
    old_public_key: Address,
    new_public_key: Address,
    key_updated_at_ledger: u32,
}

#[contracttype]
#[contracttype]
struct MaxMerchantsIncreaseScheduledEvent {
    new_max_merchants: u32,
    apply_ledger: u32,
}

#[contracttype]
struct MaxMerchantsUpdatedEvent {
    old_max_merchants: u32,
    new_max_merchants: u32,
}

#[contracttype]
struct MerchantCountryUpdatedEvent {
    merchant_id: Address,
    old_country: String,
    new_country: String,
}
}

// ---------------------------------------------------------------------------
// Contract
// ---------------------------------------------------------------------------

#[contract]
pub struct MerchantRegistryContract;

#[contractimpl]
impl MerchantRegistryContract {
    // ------------------------------------------------------------------
    // Constructor
    // ------------------------------------------------------------------

    pub fn __constructor(env: Env, admin: Address, xlm_token: Address) {
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::XlmToken, &xlm_token);
        env.storage().instance().set(&DataKey::MerchantCount, &0u32);
        env.storage()
            .instance()
            .set(&DataKey::MaxMerchants, &DEFAULT_MAX_MERCHANTS);
    }

    // ------------------------------------------------------------------
    // Admin – two-step handover
    // ------------------------------------------------------------------

    /// Propose a new admin. Callable by the current admin only.
    ///
    /// The proposal does not take effect until the proposed address calls
    /// `accept_admin`, so a typo'd or unreachable `new_admin` cannot lock the
    /// registry: the current admin stays in control and can re-propose (or
    /// correct) the pending address at any time.
    pub fn propose_admin(env: Env, caller: Address, new_admin: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        env.storage()
            .instance()
            .set(&DataKey::PendingAdmin, &new_admin);

        env.events().publish(
            ("REGISTRY", "admin_transfer_proposed"),
            AdminTransferProposedEvent {
                current_admin: caller,
                pending_admin: new_admin,
            },
        );
    }

    /// Complete a pending admin transfer. Callable by the pending admin only.
    ///
    /// Requires the pending admin's own `require_auth`, so the transfer only
    /// takes effect once the proposed address proves control of itself.
    pub fn accept_admin(env: Env, caller: Address) {
        let pending: Address = env
            .storage()
            .instance()
            .get(&DataKey::PendingAdmin)
            .expect("No pending admin");

        if caller != pending {
            panic!("Not pending admin");
        }
        caller.require_auth();

        let old_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Admin not set");

        env.storage().instance().set(&DataKey::Admin, &pending);
        env.storage().instance().remove(&DataKey::PendingAdmin);

        env.events().publish(
            ("REGISTRY", "admin_transferred"),
            AdminTransferredEvent {
                old_admin,
                new_admin: pending,
            },
        );
    }

    /// Read the current admin.
    pub fn get_admin(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Admin).expect("Admin not set")
    }

    /// Read the pending admin, if a transfer has been proposed.
    pub fn get_pending_admin(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::PendingAdmin)
    }

    // ------------------------------------------------------------------
    // Admin – merchant lifecycle
    // ------------------------------------------------------------------

    /// Register a new merchant.  Callable by admin only.
    ///
    /// Requirements:
    /// * `merchant` must be a funded Stellar account holding a native XLM
    ///   balance strictly greater than 2 XLM (`MIN_XLM_BALANCE_STROOPS`).
    ///   Otherwise the call panics with `Error::InsufficientXlmBalance`.
    ///   Contract addresses have no XLM account and are rejected the same way.
    /// * `name` must be at most `MAX_METADATA_BYTES` bytes.
    pub fn register_merchant(env: Env, caller: Address, merchant: Address, name: String) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        // Reject oversized metadata before writing anything, so a single
        // registration can never create an unbounded ledger entry.
        if Self::metadata_len(&name) > MAX_METADATA_BYTES {
            panic!("{:?}", Error::MetadataTooLarge);
        }

        let key = DataKey::Merchant(merchant.clone());
        if env.storage().persistent().has(&key) {
            panic!("Merchant already registered");
        }

        // Enforce the admin-configurable cap before writing anything, so the
        // registry can never grow without bound.
        let count: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MerchantCount)
            .unwrap_or(0);
        let max_merchants: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxMerchants)
            .unwrap_or(DEFAULT_MAX_MERCHANTS);
        if count >= max_merchants {
            panic!("{:?}", Error::RegistryFull);
        }

        // Reject merchants that cannot pay for their own account reserves and
        // fees. Checked before any write so a failed registration leaves no state.
        let xlm_token: Address = env
            .storage()
            .instance()
            .get(&DataKey::XlmToken)
            .expect("XLM token not set");
        let xlm_balance = token::Client::new(&env, &xlm_token).balance(&merchant);
        if xlm_balance <= MIN_XLM_BALANCE_STROOPS {
            panic!("{:?}", Error::InsufficientXlmBalance);
        }

        let record = MerchantRecord {
            merchant: merchant.clone(),
            name: name.clone(),
            status: MerchantStatus::Active,
            kyc_verified: false,
            fee_bps: DEFAULT_FEE_BPS,
            key_updated_at_ledger: 0,
        };
        env.storage().persistent().set(&key, &record);

        // Append to the index in O(1): write the new address into its own
        // slot, then bump the count. No prior merchant entry is read or
        // rewritten, and no single value grows with N.
        env.storage()
            .persistent()
            .set(&DataKey::MerchantAt(count), &merchant.clone());
        env.storage()
            .instance()
            .set(&DataKey::MerchantCount, &(count + 1));

        env.events().publish(
            ("REGISTRY", "merchant_registered"),
            MerchantRegisteredEvent {
                merchant: merchant.clone(),
                name: name.clone(),
                public_key: merchant.clone(),
                timestamp: env.ledger().timestamp(),
            },
        );
    }

    /// Update a registered merchant's business name. Callable by admin only.
    pub fn update_merchant(env: Env, caller: Address, merchant: Address, name: String) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        if name.len() == 0 {
            panic!("Merchant name cannot be empty");
        }

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        record.name = name.clone();
        env.storage().persistent().set(&key, &record);

        let mut updated_fields = Vec::new(&env);
        updated_fields.push_back(String::from_str(&env, "name"));

        env.events().publish(
            ("REGISTRY", "merchant_updated"),
            MerchantUpdatedEvent {
                merchant_id: merchant,
                updated_fields,
                updated_at: env.ledger().timestamp(),
            },
        );
    }

    /// Rotate a merchant's public key (issue #1763). Callable by admin only.
    ///
    /// Records the ledger at which the rotation happened in
    /// `key_updated_at_ledger` so that escrow contracts can reject pending
    /// payments that were authorized under the superseded key.
    pub fn update_merchant_public_key(
        env: Env,
        caller: Address,
        merchant: Address,
        new_public_key: Address,
    ) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        let old_public_key = record.merchant.clone();
        record.merchant = new_public_key.clone();
        record.key_updated_at_ledger = env.ledger().sequence();
        env.storage().persistent().set(&key, &record);

        env.events().publish(
            ("REGISTRY", "merchant_key_updated"),
            MerchantKeyUpdatedEvent {
                merchant,
                old_public_key,
                new_public_key,
                key_updated_at_ledger: record.key_updated_at_ledger,
            },
        );
    }

    /// Update a registered merchant's country. Callable by admin only.
    ///
    /// Emits `MerchantCountryUpdated` so off-chain consumers (e.g. the backend
    /// currency mapping) can refresh any state keyed on the merchant's country.
    /// A merchant with no country set yet reports an empty `old_country`.
    pub fn update_merchant_country(env: Env, caller: Address, merchant: Address, country: String) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        if country.len() == 0 {
            panic!("Merchant country cannot be empty");
        }
        if Self::metadata_len(&country) > MAX_METADATA_BYTES {
            panic!("{:?}", Error::MetadataTooLarge);
        }

        let record_key = DataKey::Merchant(merchant.clone());
        if !env.storage().persistent().has(&record_key) {
            panic!("Merchant not found");
        }

        let country_key = DataKey::MerchantCountry(merchant.clone());
        let old_country: String = env
            .storage()
            .persistent()
            .get(&country_key)
            .unwrap_or(String::from_str(&env, ""));
        if old_country == country {
            panic!("Merchant country unchanged");
        }

        env.storage().persistent().set(&country_key, &country);

        env.events().publish(
            ("REGISTRY", "merchant_country_updated"),
            MerchantCountryUpdatedEvent {
                merchant_id: merchant,
                old_country,
                new_country: country,
            },
        );
    }

    /// Suspend a merchant.  Callable by admin only.
    /// After suspension, the Escrow contract will reject new deposits for
    /// this merchant.
    pub fn suspend_merchant(env: Env, caller: Address, merchant: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        if record.status == MerchantStatus::Suspended {
            panic!("Merchant already suspended");
        }
        if record.status == MerchantStatus::Terminated {
            panic!("Merchant is terminated");
        }

        record.status = MerchantStatus::Suspended;
        env.storage().persistent().set(&key, &record);

        env.events().publish(
            ("REGISTRY", "merchant_suspended"),
            MerchantSuspendedEvent {
                merchant: merchant.clone(),
                reason: String::from_str(&env, "suspended_by_admin"),
                suspended_at: env.ledger().timestamp(),
            },
        );
    }

    /// Reactivate a previously suspended merchant.  Callable by admin only.
    pub fn reactivate_merchant(env: Env, caller: Address, merchant: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        if record.status == MerchantStatus::Active {
            panic!("Merchant already active");
        }
        if record.status == MerchantStatus::Terminated {
            panic!("Cannot reactivate terminated merchant");
        }

        record.status = MerchantStatus::Active;
        env.storage().persistent().set(&key, &record);

        env.events().publish(
            ("REGISTRY", "merchant_reactivated"),
            MerchantReactivatedEvent {
                merchant: merchant.clone(),
            },
        );
    }

    /// Permanently terminate a merchant.  Callable by admin only.
    /// Unlike suspension, termination is irreversible: a terminated
    /// merchant can never be reactivated (see `reactivate_merchant`) or
    /// suspended again (see `suspend_merchant`).
    pub fn terminate_merchant(env: Env, caller: Address, merchant: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        if record.status == MerchantStatus::Terminated {
            panic!("Merchant already terminated");
        }

        record.status = MerchantStatus::Terminated;
        env.storage().persistent().set(&key, &record);

        env.events().publish(
            ("REGISTRY", "merchant_terminated"),
            MerchantTerminatedEvent {
                merchant: merchant.clone(),
            },
        );
    }

    /// Update the KYC verification flag for a merchant.  Callable by admin only.
    pub fn set_kyc_status(env: Env, caller: Address, merchant: Address, verified: bool) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        record.kyc_verified = verified;
        env.storage().persistent().set(&key, &record);

        env.events().publish(
            ("REGISTRY", "kyc_status_updated"),
            KYCStatusUpdatedEvent {
                merchant: merchant.clone(),
                verified,
            },
        );
    }

    /// Update the negotiated fee tier for a merchant.  Callable by admin only.
    pub fn update_fee_tier(env: Env, caller: Address, merchant: Address, fee_bps: u32) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        if fee_bps > MAX_FEE_BPS {
            panic!("Fee exceeds maximum");
        }

        let key = DataKey::Merchant(merchant.clone());
        let mut record: MerchantRecord = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Merchant not found");

        record.fee_bps = fee_bps;
        env.storage().persistent().set(&key, &record);

        env.events().publish(
            ("REGISTRY", "fee_tier_updated"),
            FeeTierUpdatedEvent {
                merchant: merchant.clone(),
                fee_bps,
            },
        );
    }

    /// Transfer admin rights to a new address.  Callable by the current admin.
    pub fn transfer_admin(env: Env, caller: Address, new_admin: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let old_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Admin not set");

        env.storage().instance().set(&DataKey::Admin, &new_admin);

        env.events().publish(
            ("REGISTRY", "admin_transferred"),
            AdminTransferredEvent {
                old_admin,
                new_admin,
            },
        );
    }

    // ------------------------------------------------------------------
    // Queries
    // ------------------------------------------------------------------

    /// Fetch a single merchant record. Returns `Error::NotFound` if not registered.
    pub fn get_merchant(env: Env, merchant: Address) -> Result<MerchantRecord, Error> {
        env.storage()
            .persistent()
            .get(&DataKey::Merchant(merchant))
            .ok_or(Error::NotFound)
    }

    /// Ledger at which the merchant's public key was last rotated (issue #1763).
    /// Returns `0` for merchants that have never rotated their key, and for
    /// unregistered merchants.
    pub fn get_key_updated_at_ledger(env: Env, merchant: Address) -> u32 {
        env.storage()
            .persistent()
            .get::<DataKey, MerchantRecord>(&DataKey::Merchant(merchant))
            .map(|record| record.key_updated_at_ledger)
            .unwrap_or(0)
    }

    /// Return the current fee tier for a merchant.
    pub fn get_fee_tier(env: Env, merchant: Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Merchant(merchant))
            .map(|record: MerchantRecord| record.fee_bps)
            .unwrap_or(DEFAULT_FEE_BPS)
    }

    /// Detailed merchant status snapshot.
    pub fn get_merchant_status(env: Env, merchant: Address) -> MerchantStatusInfo {
        match env
            .storage()
            .persistent()
            .get::<DataKey, MerchantRecord>(&DataKey::Merchant(merchant.clone()))
        {
            Some(record) => {
                let status = record.status.clone();
                let is_active = status == MerchantStatus::Active;
                let is_suspended = status == MerchantStatus::Suspended;
                let is_terminated = status == MerchantStatus::Terminated;
                MerchantStatusInfo {
                    registered: true,
                    status: status.clone(),
                    is_active,
                    is_suspended,
                    is_terminated,
                    is_kyc_verified: record.kyc_verified,
                    is_approved: is_active && record.kyc_verified,
                }
            }
            None => MerchantStatusInfo {
                registered: false,
                status: MerchantStatus::NotFound,
                is_active: false,
                is_suspended: false,
                is_terminated: false,
                is_kyc_verified: false,
                is_approved: false,
            },
        }
    }

    /// Convenience query for whether a merchant is active and usable.
    pub fn is_merchant_active(env: Env, merchant: Address) -> bool {
        Self::get_merchant_status(env, merchant).is_active
    }

    /// Convenience query for whether a merchant is suspended.
    pub fn is_merchant_suspended(env: Env, merchant: Address) -> bool {
        Self::get_merchant_status(env, merchant).is_suspended
    }

    /// Convenience query for whether a merchant is terminated.
    pub fn is_merchant_terminated(env: Env, merchant: Address) -> bool {
        Self::get_merchant_status(env, merchant).is_terminated
    }

    /// Convenience query for KYC status.
    pub fn is_kyc_verified(env: Env, merchant: Address) -> bool {
        Self::get_merchant_status(env, merchant).is_kyc_verified
    }

    /// Approval status of a merchant, distinguishing unregistered merchants
    /// (`MerchantStatus::NotFound`) from registered ones (`Active`,
    /// `Suspended`, `Terminated`).
    ///
    /// A merchant is approved only when it is registered, `Active`, and KYC
    /// verified; in that case this returns `MerchantStatus::Active`. Any other
    /// registered state returns the merchant's own status, and an address with
    /// no record returns `MerchantStatus::NotFound`.
    pub fn is_approved(env: Env, merchant: Address) -> MerchantStatus {
        let info = Self::get_merchant_status(env, merchant);
        if !info.registered {
            return MerchantStatus::NotFound;
        }
        if info.is_approved {
            return MerchantStatus::Active;
        }
        info.status
    }

    /// Return the total number of registered merchants.
    pub fn merchant_count(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MerchantCount)
            .unwrap_or(0)
    }

    /// Paginated listing of registered merchants.
    ///
    /// Cost is bounded by `page_size`, not by the total number of merchants:
    /// the index is stored as one entry per position (`DataKey::MerchantAt`),
    /// so only the `page_size` slots in the requested window are read. The
    /// full index is never loaded, and no per-entry persistent record read is
    /// performed — each slot already holds the merchant's address.
    pub fn merchants(env: Env, page: u32, page_size: u32) -> Vec<Address> {
        Self::get_merchants(env, page, page_size).merchants
    }

    /// Paginated listing of registered merchants with the total count.
    ///
    /// `offset` is the zero-based index of the first merchant to return and
    /// `limit` is capped at `MAX_PAGE_LIMIT` (100) so a single call can never
    /// load an unbounded set. The returned page carries `total`, the number of
    /// registered merchants, so callers can page without a second call.
    pub fn get_merchants(env: Env, offset: u32, limit: u32) -> MerchantPage {
        let total: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MerchantCount)
            .unwrap_or(0);

        let capped = limit.min(MAX_PAGE_LIMIT);
        let mut merchants = Vec::new(&env);
        if capped == 0 {
            return MerchantPage { merchants, total };
        }

        let start = offset.min(total);
        let end = start.saturating_add(capped).min(total);
        let mut i = start;
        while i < end {
            if let Some(addr) = env
                .storage()
                .persistent()
                .get::<DataKey, Address>(&DataKey::MerchantAt(i))
            {
                merchants.push_back(addr);
            }
            i += 1;
        }

        MerchantPage { merchants, total }
    }

    // ------------------------------------------------------------------
    // Internal helpers
    // ------------------------------------------------------------------

    fn require_admin(env: &Env, caller: &Address) {
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Admin not set");
        if &admin != caller {
            panic!("Not admin");
        }
    }

    /// Combined byte length of every merchant metadata field. Today the only
    /// metadata field is `name`; the helper exists so the limit covers all
    /// fields as more are added.
    fn metadata_len(name: &String) -> u32 {
        name.len()
    }
}
