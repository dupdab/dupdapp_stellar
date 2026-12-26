#![no_std]

mod test;

use admin_timelock::TimelockAction;
use soroban_sdk::{
    contract, contractclient, contracterror, contractimpl, contracttype, token, Address, BytesN,
    Env, String, Vec,
};

#[contractclient(name = "MultisigAdminClient")]
#[allow(dead_code)]
trait MultisigAdmin {
    fn get_admins(env: Env) -> Vec<Address>;
    fn get_threshold(env: Env) -> u32;
}

#[contractclient(name = "AdminTimelockClient")]
#[allow(dead_code)]
trait AdminTimelock {
    fn queue_action(env: Env, caller: Address, action_id: BytesN<32>) -> TimelockAction;
    fn cancel_timelock(env: Env, caller: Address, action_id: BytesN<32>);
    fn execute_action(env: Env, caller: Address, action_id: BytesN<32>);
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ContractError {
    InvalidTtl = 1,
    TtlExceedsMaximum = 2,
    InvalidAmount = 3,
    DuplicatePaymentId = 4,
    MerchantNotApproved = 5,
    PaymentNotFound = 6,
    PaymentFullyReleased = 7,
    PaymentExpired = 8,
    PaymentHasNotExpired = 9,
    PaymentNotPending = 10,
    DisputeOpen = 11,
    DisputeNotOpen = 12,
    NotPaymentParticipant = 13,
    DisputeWindowExpired = 14,
    InvalidDisputeWinner = 15,
    NotAdmin = 16,
    ReleaseFundsExceedRemaining = 17,
    NotEmergencySigner = 18,
    EmergencyDrainCooldownActive = 19,
    NoFundsToDrain = 20,
    InvalidEmergencyCooldown = 21,
    InvalidSignerCount = 22,
    DuplicateEmergencySigners = 23,
    TooManyDisputes = 24,
    PaymentUnderDispute = 25,
    InvalidPaymentId = 26,
    InvalidDisputeNote = 27,
    AmountMismatch = 28,
    TokenTransferFailed = 29,
    AlreadyDeposited = 30,
    RecipientNotAllowed = 31,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum AssetType {
    Xlm,
    Usdc,
}

/// Thin client interface for the RBAC access contract (issue #1788).
#[contractclient(name = "RbacAccessClient")]
#[allow(dead_code)]
trait RbacAccess {
    fn version(env: Env) -> u32;
}

/// Thin client interface for the MerchantRegistry contract.
#[contractclient(name = "MerchantRegistryClient")]
#[allow(dead_code)]
trait MerchantRegistry {
    fn is_approved(env: Env, merchant: Address) -> MerchantStatus;
}

/// Mirror of `merchant_registry::MerchantStatus`, used to decode the
/// `is_approved` result across the contract boundary.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum MerchantStatus {
    NotFound,
    Active,
    Suspended,
    Terminated,
}

/// Closed set of reasons a dispute can be opened with. Constraining the reason
/// to these variants keeps analytics and routing well-defined.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum DisputeReason {
    NotDelivered,
    WrongAmount,
    DoubleCharge,
    Fraud,
    Other,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum PaymentStatus {
    Deposited,
    Pending,
    Disputed,
    Released,
    Expired,
    /// The release was authorised and the outbound token transfer was attempted
    /// but the token contract rejected it (e.g. a frozen trustline). The record
    /// is kept in this state so the payment is not silently lost and can be
    /// retried once the token contract accepts transfers again.
    ReleasedPending,
}

#[contracttype]
#[derive(Clone, Debug)]
pub struct PaymentEscrow {
    pub payment_id: BytesN<32>,
    pub amount: i128,
    pub released_amount: i128,
    /// The portion of the escrow locked at dispute time. Set by `dispute()` and
    /// used by `resolve_dispute()` so resolution never covers more than the
    /// amount that was actually in dispute (i.e. it ignores any partial releases
    /// that happened before the dispute was opened).
    pub disputed_amount: i128,
    pub merchant: Address,
    pub customer: Address,
    pub status: PaymentStatus,
    pub expiry: u32,
    pub dispute_window_end: u32,
    pub dispute_resolution_deadline: u32,
    pub dispute_reason: Option<DisputeReason>,
    /// Optional free-text detail. Only accepted when `dispute_reason` is `Other`.
    pub dispute_note: Option<String>,
    pub asset_type: AssetType,
}

// Storage strategy (see docs/storage-strategy.md for full rationale; terms such
// as instance/persistent/temporary storage, TTL and archival are defined in
// docs/glossary.md):
//
// * Instance storage holds contract-wide configuration (admin, token addresses,
//   registry, emergency signers, upgrade timelock, version, limits). It is
//   loaded on every invocation and shares the contract's TTL, so it is kept
//   alive by `extend_ttl` on each deposit.
// * Persistent storage holds per-payment `PaymentEscrow` records keyed by
//   `DataKey::Payment(payment_id)`. Each record is independently archivable and
//   must outlive its business expiry, so `deposit` extends its TTL to
//   `ttl_ledgers + 1` to keep the record readable at the refund point.
// * Temporary storage is not used: escrowed funds and their records must never
//   be silently evicted, so no data here is safe to lose on expiry.

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    XlmToken,
    UsdcToken,
    DefaultTtlLedgers,
    RegistryContract,
    EmergencySigners,
    EmergencyTreasury,
    EmergencyCooldownLedgers,
    EmergencyLastDrainLedger,
    UpgradeDelayLedgers,
    PendingUpgradeHash,
    PendingUpgradeLedger,
    TimelockContract,
    MultisigAdmin,
    LargeReleaseThreshold,
    Payment(BytesN<32>),
    Version,
    /// Minimum backend version required to operate against this contract
    /// (issue #1756).
    MinBackendVersion,
    /// Per-asset-type maximum single-payment amount in stroops (issue #1498).
    MaxPaymentAmount(AssetType),
    /// Reentrancy guard flag (issue #1494). Set to `true` while a guarded
    /// function is executing; any reentrant call will panic.
    Reentrancy,
    MaxDisputeWindowLedgers,
    MaxTtlLedgers,
    /// Address of the RBAC access contract (issue #1788).
    RbacContract,
    /// RBAC contract version pinned at initialization (issue #1788).
    RbacVersion,
    /// Admin-configurable minimum deposit amount in stroops (issue #1835).
    MinDepositAmount,
    /// Admin-configurable dispute resolution window in ledgers (issue #1753).
    DisputeResolutionWindowLedgers,
    /// Admin-managed allowlist of addresses that `emergency_drain` may send
    /// funds to (issue #1754).
    EmergencyDrainRecipients,
    /// Set once `DisputeResolutionDeadlinePassed` has been emitted for a
    /// payment (issue #1836), so the event fires at most once per dispute.
    DisputeDeadlineEmitted(BytesN<32>),
    /// Per-payer dispute rate-limit counter (issue #1822).
    DisputeCount(Address),
}

/// Per-payer dispute rate-limit window (issue #1822).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DisputeRateLimit {
    pub count: u32,
    pub window_start: u32,
}

#[contracttype]
struct DepositEvent {
    payment_id: BytesN<32>,
    customer: Address,
    merchant: Address,
    amount: i128,
    expiry: u32,
}

#[contracttype]
struct EscrowStateEvent {
    payment_id: BytesN<32>,
    /// Merchant that owns the payment (issue #1760). Carried on every payment
    /// lifecycle event so the backend indexer can route the event to the
    /// correct merchant without a database lookup.
    merchant_id: Address,
    amount: i128,
}

#[contracttype]
struct EscrowClosedEvent {
    payment_id: BytesN<32>,
    merchant_id: Address,
}

/// Emitted when a payment transitions to Expired status (issue #1496).
/// The backend indexer listens for this event to transition the payment
/// to EXPIRED status without polling.
#[contracttype]
pub struct PaymentExpiredEvent {
    pub payment_id: BytesN<32>,
    pub merchant_id: Address,
    pub amount: i128,
}

/// Emitted once when a dispute's resolution deadline has passed without an
/// admin ruling (issue #1836). The backend indexer listens for this event to
/// auto-escalate the dispute to a senior reviewer.
#[contracttype]
pub struct DisputeResolutionDeadlinePassedEvent {
    pub payment_id: BytesN<32>,
    pub opened_at: u32,
    pub deadline_at: u32,
}

#[contracttype]
struct EmergencyDrainEvent {
    amount: i128,
    caller: Address,
}

/// Emitted when `drain_tokens` moves a token balance to the emergency treasury.
#[contracttype]
struct EmergencyTokenDrainEvent {
    token_contract: Address,
    recipient: Address,
    amount: i128,
    caller: Address,
}

/// Emitted when `drain_xlm` moves the native XLM balance to the emergency treasury.
#[contracttype]
struct EmergencyXlmDrainEvent {
    recipient: Address,
    amount: i128,
    caller: Address,
}

#[contracttype]
struct RegistryUpdatedEvent {
    previous: Option<Address>,
    new: Option<Address>,
    caller: Address,
}

#[contracttype]
struct LimitUpdatedEvent {
    previous: u32,
    new: u32,
}

#[contracttype]
struct UpgradeScheduledEvent {
    new_wasm_hash: BytesN<32>,
    apply_ledger: u32,
}

#[contracttype]
struct UpgradeCancelledEvent {
    new_wasm_hash: BytesN<32>,
}

/// Defaults used until the admin overrides them via `set_max_dispute_window_ledgers`
/// / `set_max_ttl_ledgers`.
const DEFAULT_MAX_DISPUTE_WINDOW_LEDGERS: u32 = 51_840;
// 518,400 ledgers is approximately 30 days at 5 seconds per ledger. This
// default bounds how long a new payment may tie up capital while allowing a
// settlement window; it is not a wall-clock or regulatory deadline. The admin
// can change the cap for future deposits via set_max_ttl_ledgers. Business
// expiry and Soroban archival are separate: deposit extends storage through
// expiry + 1 so the first refundable ledger remains accessible.
const DEFAULT_MAX_TTL_LEDGERS: u32 = 518_400;
/// Default dispute resolution window: 2160 ledgers (~3 days at 5s/ledger).
/// Admin-configurable via `set_dispute_resolution_window_ledgers` (issue #1753).
const DEFAULT_DISPUTE_RESOLUTION_DELAY_LEDGERS: u32 = 2_160;
const MAX_DISPUTE_NOTE_BYTES: u32 = 256;
const EMERGENCY_SIGNER_COUNT: u32 = 3;
const DEFAULT_UPGRADE_DELAY_LEDGERS: u32 = 17_280;
/// Minimum backend version required to operate against this contract
/// (issue #1756). The backend refuses to start if its own version is lower.
const MIN_BACKEND_VERSION: u32 = 1;
const LARGE_RELEASE_THRESHOLD_USDC: i128 = 10_000;
/// Maximum disputes a single payer may open per rate-limit window (issue #1822).
const MAX_DISPUTES_PER_WINDOW: u32 = 5;
/// Dispute rate-limit window in ledgers (~24h at 5s per ledger, issue #1822).
const DISPUTE_RATE_LIMIT_WINDOW_LEDGERS: u32 = 17_280;

#[contract]
pub struct PaymentEscrowContract;

#[contractimpl]
impl PaymentEscrowContract {
    pub fn __constructor(
        env: Env,
        admin: Address,
        xlm_token: Address,
        usdc_token: Address,
        default_ttl_ledgers: u32,
        registry: Option<Address>,
        emergency_signers: Vec<Address>,
        emergency_treasury: Address,
        emergency_cooldown_ledgers: u32,
    ) -> Result<(), ContractError> {
        if default_ttl_ledgers == 0 {
            return Err(ContractError::InvalidTtl);
        }
        if emergency_cooldown_ledgers == 0 {
            return Err(ContractError::InvalidEmergencyCooldown);
        }
        if emergency_signers.len() != EMERGENCY_SIGNER_COUNT {
            return Err(ContractError::InvalidSignerCount);
        }
        let signer_0 = emergency_signers.get(0).unwrap();
        let signer_1 = emergency_signers.get(1).unwrap();
        let signer_2 = emergency_signers.get(2).unwrap();
        if signer_0 == signer_1 || signer_0 == signer_2 || signer_1 == signer_2 {
            return Err(ContractError::DuplicateEmergencySigners);
        }

        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::XlmToken, &xlm_token);
        env.storage()
            .instance()
            .set(&DataKey::UsdcToken, &usdc_token);
        env.storage()
            .instance()
            .set(&DataKey::DefaultTtlLedgers, &default_ttl_ledgers);
        if let Some(reg) = registry {
            env.storage()
                .instance()
                .set(&DataKey::RegistryContract, &reg);
        }
        env.storage()
            .instance()
            .set(&DataKey::EmergencySigners, &emergency_signers);
        env.storage()
            .instance()
            .set(&DataKey::EmergencyTreasury, &emergency_treasury);
        // The configured emergency treasury is the initial drain recipient
        // (issue #1754). Further recipients are added by the admin through
        // `set_emergency_drain_recipients`.
        let mut drain_recipients: Vec<Address> = Vec::new(&env);
        drain_recipients.push_back(emergency_treasury.clone());
        env.storage()
            .instance()
            .set(&DataKey::EmergencyDrainRecipients, &drain_recipients);
        env.storage().instance().set(
            &DataKey::EmergencyCooldownLedgers,
            &emergency_cooldown_ledgers,
        );
        env.storage()
            .instance()
            .set(&DataKey::EmergencyLastDrainLedger, &0u32);

        // Initialize reentrancy guard to false.
        env.storage().instance().set(&DataKey::Reentrancy, &false);

        // Initialize the upgrade timelock delay to a safe default.
        env.storage()
            .instance()
            .set(&DataKey::UpgradeDelayLedgers, &DEFAULT_UPGRADE_DELAY_LEDGERS);
        env.storage()
            .instance()
            .set(&DataKey::LargeReleaseThreshold, &LARGE_RELEASE_THRESHOLD_USDC);

        // Initialize contract version to 1.
        env.storage().instance().set(&DataKey::Version, &1u32);
        env.storage()
            .instance()
            .set(&DataKey::MinBackendVersion, &MIN_BACKEND_VERSION);
        Ok(())
    }

    /// Schedule a WASM upgrade. Admin-only. The upgrade does not take effect
    /// immediately: it must wait out the configured timelock delay and then be
    /// applied via `apply_upgrade`. This gives affected parties time to notice
    /// and react before new code can control escrowed funds.
    pub fn schedule_upgrade(env: Env, caller: Address, new_wasm_hash: BytesN<32>) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        if let Some(timelock_addr) = env.storage().instance().get(&DataKey::TimelockContract) {
            let timelock = AdminTimelockClient::new(&env, &timelock_addr);
            timelock.queue_action(&caller, &new_wasm_hash);
        }

        let delay: u32 = env
            .storage()
            .instance()
            .get(&DataKey::UpgradeDelayLedgers)
            .unwrap_or(DEFAULT_UPGRADE_DELAY_LEDGERS);
        let apply_ledger = env.ledger().sequence().saturating_add(delay);

        env.storage()
            .instance()
            .set(&DataKey::PendingUpgradeHash, &new_wasm_hash);
        env.storage()
            .instance()
            .set(&DataKey::PendingUpgradeLedger, &apply_ledger);

        env.events().publish(
            ("ESCROW", "upgrade_scheduled"),
            UpgradeScheduledEvent {
                new_wasm_hash,
                apply_ledger,
            },
        );
    }

    pub fn set_timelock_contract(env: Env, caller: Address, timelock: Option<Address>) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        env.storage()
            .instance()
            .set(&DataKey::TimelockContract, &timelock);
    }

    pub fn get_timelock_contract(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::TimelockContract)
    }

    pub fn set_multisig_admin(env: Env, caller: Address, multisig_admin: Option<Address>) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        env.storage()
            .instance()
            .set(&DataKey::MultisigAdmin, &multisig_admin);
    }

    pub fn get_multisig_admin(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::MultisigAdmin)
    }

    /// Replace the allowlist of addresses that `emergency_drain` may send
    /// funds to (issue #1754). Admin-only, and additionally gated by the
    /// configured multisig admin and timelock contracts: the caller must be a
    /// multisig signer, the multisig threshold must be at least 2, and the
    /// timelock must have queued and executed the action id derived from the
    /// new allowlist.
    pub fn set_emergency_drain_recipients(
        env: Env,
        caller: Address,
        recipients: Vec<Address>,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        Self::require_admin(&env, &caller)?;

        let multisig_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::MultisigAdmin)
            .expect("Multisig admin not configured");
        let multisig = MultisigAdminClient::new(&env, &multisig_addr);
        let admins = multisig.get_admins();
        if !admins.iter().any(|admin| admin == caller) {
            panic!("Allowlist update requires multisig signer");
        }
        if multisig.get_threshold() < 2 {
            panic!("Allowlist update requires 2-of-3 quorum");
        }

        let timelock_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::TimelockContract)
            .expect("Timelock contract not configured");
        let timelock = AdminTimelockClient::new(&env, &timelock_addr);
        let action_id = Self::drain_recipients_action_id(&env, &recipients);
        timelock.execute_action(&caller, &action_id);

        env.storage()
            .instance()
            .set(&DataKey::EmergencyDrainRecipients, &recipients);
        env.events().publish(
            ("ESCROW", "drain_recipients_updated"),
            recipients,
        );
        Ok(())
    }

    /// Return the current `emergency_drain` recipient allowlist.
    pub fn get_emergency_drain_recipients(env: Env) -> Vec<Address> {
        env.storage()
            .instance()
            .get(&DataKey::EmergencyDrainRecipients)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Cancel a previously scheduled upgrade. Admin-only.
    pub fn cancel_upgrade(env: Env, caller: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        if let Some(timelock_addr) = env.storage().instance().get(&DataKey::TimelockContract) {
            let pending: BytesN<32> = env
                .storage()
                .instance()
                .get(&DataKey::PendingUpgradeHash)
                .unwrap_or_else(|| panic!("No pending upgrade"));
            let timelock = AdminTimelockClient::new(&env, &timelock_addr);
            timelock.cancel_timelock(&caller, &pending);
            env.storage().instance().remove(&DataKey::PendingUpgradeHash);
            env.storage().instance().remove(&DataKey::PendingUpgradeLedger);
            env.events().publish(
                ("ESCROW", "upgrade_cancelled"),
                UpgradeCancelledEvent {
                    new_wasm_hash: pending,
                },
            );
            return;
        }

        let pending: BytesN<32> = env
            .storage()
            .instance()
            .get(&DataKey::PendingUpgradeHash)
            .unwrap_or_else(|| panic!("No pending upgrade"));

        env.storage()
            .instance()
            .remove(&DataKey::PendingUpgradeHash);
        env.storage()
            .instance()
            .remove(&DataKey::PendingUpgradeLedger);

        env.events().publish(
            ("ESCROW", "upgrade_cancelled"),
            UpgradeCancelledEvent {
                new_wasm_hash: pending,
            },
        );
    }

    /// Apply a previously scheduled upgrade once the timelock delay has
    /// elapsed. Admin-only. Reverts if no upgrade is pending or the delay has
    /// not yet passed.
    pub fn apply_upgrade(env: Env, caller: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller)?;

        let new_wasm_hash: BytesN<32> = env
            .storage()
            .instance()
            .get(&DataKey::PendingUpgradeHash)
            .unwrap_or_else(|| panic!("No pending upgrade"));
        let apply_ledger: u32 = env
            .storage()
            .instance()
            .get(&DataKey::PendingUpgradeLedger)
            .unwrap_or_else(|| panic!("No pending upgrade"));

        if env.ledger().sequence() < apply_ledger {
            panic!("Upgrade timelock has not elapsed");
        }

        env.storage()
            .instance()
            .remove(&DataKey::PendingUpgradeHash);
        env.storage()
            .instance()
            .remove(&DataKey::PendingUpgradeLedger);

        let version: u32 = env.storage().instance().get(&DataKey::Version).unwrap_or(0);
        env.storage()
            .instance()
            .set(&DataKey::Version, &(version + 1));

        env.deployer()
            .update_current_contract_wasm(new_wasm_hash.clone());
        env.events().publish(
            ("ESCROW", "upgrade_applied"),
            (new_wasm_hash, version + 1, apply_ledger),
        );
    }

    /// Return the current contract version.
    pub fn get_version(env: Env) -> u32 {
        env.storage().instance().get(&DataKey::Version).unwrap_or(0)
    }

    /// Return the minimum backend version required to operate against this
    /// contract (issue #1756). The backend queries this at startup and refuses
    /// to start if its own version is below the returned value.
    pub fn get_min_backend_version(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MinBackendVersion)
            .unwrap_or(MIN_BACKEND_VERSION)
    }

    /// Return the currently pending upgrade hash and its apply ledger, if any.
    pub fn get_pending_upgrade(env: Env) -> Option<(BytesN<32>, u32)> {
        let hash: Option<BytesN<32>> = env.storage().instance().get(&DataKey::PendingUpgradeHash);
        let apply_ledger: Option<u32> =
            env.storage().instance().get(&DataKey::PendingUpgradeLedger);
        match (hash, apply_ledger) {
            (Some(h), Some(l)) => Some((h, l)),
            _ => None,
        }
    }

    /// Update (or remove) the merchant registry address.  Admin-only.
    ///
    /// Removing the registry (`None`) disables merchant approval/KYC gating for
    /// ALL future deposits, so it additionally requires co-authorization from two
    /// distinct emergency signers. Every call emits a `REGISTRY` event whose topic
    /// is `set`, `changed` or `removed`, with the previous and new addresses.
    pub fn set_registry(
        env: Env,
        caller: Address,
        registry: Option<Address>,
        removal_signers: Option<(Address, Address)>,
    ) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let previous: Option<Address> = env.storage().instance().get(&DataKey::RegistryContract);
        let action = match (&previous, &registry) {
            (_, None) => {
                let (s1, s2) =
                    removal_signers.expect("Registry removal requires emergency signers");
                if s1 == s2 {
                    panic!("Emergency signers must be distinct");
                }
                s1.require_auth();
                s2.require_auth();
                Self::require_emergency_signer(&env, &s1);
                Self::require_emergency_signer(&env, &s2);
                env.storage().instance().remove(&DataKey::RegistryContract);
                "removed"
            }
            (prev, Some(reg)) => {
                env.storage()
                    .instance()
                    .set(&DataKey::RegistryContract, reg);
                if prev.is_some() {
                    "changed"
                } else {
                    "set"
                }
            }
        };

        env.events().publish(
            ("REGISTRY", action),
            RegistryUpdatedEvent {
                previous,
                new: registry,
                caller,
            },
        );
    }

    /// Update the maximum dispute window (in ledgers). Admin-only; must be > 0.
    pub fn set_max_dispute_window_ledgers(env: Env, caller: Address, value: u32) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if value == 0 {
            panic!("Max dispute window must be > 0");
        }
        let previous = Self::get_max_dispute_window_ledgers(env.clone());
        env.storage()
            .instance()
            .set(&DataKey::MaxDisputeWindowLedgers, &value);
        env.events().publish(
            ("CONFIG", "max_dispute_window"),
            LimitUpdatedEvent {
                previous,
                new: value,
            },
        );
    }

    /// Update the maximum payment TTL (in ledgers). Admin-only; must be > 0.
    /// Only affects future deposits.
    pub fn set_max_ttl_ledgers(env: Env, caller: Address, value: u32) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if value == 0 {
            panic!("Max TTL must be > 0");
        }
        let previous = Self::get_max_ttl_ledgers(env.clone());
        env.storage()
            .instance()
            .set(&DataKey::MaxTtlLedgers, &value);
        env.events().publish(
            ("CONFIG", "max_ttl"),
            LimitUpdatedEvent {
                previous,
                new: value,
            },
        );
    }

    /// Update the dispute resolution window (in ledgers). Admin-only; must be > 0.
    /// Only affects disputes opened after the change (issue #1753).
    pub fn set_dispute_resolution_window_ledgers(env: Env, caller: Address, value: u32) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if value == 0 {
            panic!("Dispute resolution window must be > 0");
        }
        let previous = Self::get_dispute_resolution_window_ledgers(env.clone());
        env.storage()
            .instance()
            .set(&DataKey::DisputeResolutionWindowLedgers, &value);
        env.events().publish(
            ("CONFIG", "dispute_resolution_window"),
            LimitUpdatedEvent {
                previous,
                new: value,
            },
        );
    }

    /// Return the registry contract address if one is configured.
    pub fn get_registry(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::RegistryContract)
    }

    /// Set or clear the maximum payment amount for an asset type (issue #1498). Admin-only.
    pub fn set_max_payment_amount(env: Env, caller: Address, asset_type: AssetType, max_amount: Option<i128>) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        let key = DataKey::MaxPaymentAmount(asset_type);
        match max_amount {
            Some(limit) => {
                if limit <= 0 {
                    panic!("Max payment amount must be > 0");
                }
                env.storage().instance().set(&key, &limit);
            }
            None => { env.storage().instance().remove(&key); }
        }
    }

    pub fn get_max_payment_amount(env: Env, asset_type: AssetType) -> Option<i128> {
        env.storage().instance().get(&DataKey::MaxPaymentAmount(asset_type))
    }

    /// Default minimum deposit amount: 1 USDC = 10,000,000 stroops (issue #1835).
    pub const DEFAULT_MIN_DEPOSIT_AMOUNT: i128 = 10_000_000;

    /// Set the minimum deposit amount in stroops (issue #1835). Admin-only.
    pub fn set_min_deposit_amount(env: Env, caller: Address, min_amount: i128) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if min_amount <= 0 {
            panic!("Min deposit amount must be > 0");
        }
        env.storage()
            .instance()
            .set(&DataKey::MinDepositAmount, &min_amount);
    }

    /// Return the configured minimum deposit amount, or the default.
    pub fn get_min_deposit_amount(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::MinDepositAmount)
            .unwrap_or(Self::DEFAULT_MIN_DEPOSIT_AMOUNT)
    }

    pub fn deposit(
        env: Env,
        customer: Address,
        payment_id: BytesN<32>,
        merchant: Address,
        amount: i128,
        ttl_ledgers: u32,
        asset_type: AssetType,
    ) -> Result<BytesN<32>, ContractError> {
        // Reentrancy guard (issue #1494): prevent reentrant calls via a
        // malicious or compromised token contract.
        Self::enter_reentrancy_guard(&env);

        customer.require_auth();

        // Issue #1757: reject empty or all-zero payment IDs.
        if payment_id.to_array().iter().all(|b| *b == 0) {
            return Err(ContractError::InvalidPaymentId);
        }

        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }
        // Enforce per-asset maximum payment amount (issue #1498).
        if let Some(max) = env.storage().instance().get::<DataKey, i128>(&DataKey::MaxPaymentAmount(asset_type.clone())) {
            if amount > max {
                panic!("Amount exceeds maximum allowed payment amount");
            }
        }
        // Enforce admin-configured cap to prevent single large deposits locking liquidity.
        if let Some(max_amount) = env.storage().instance().get::<DataKey, i128>(&DataKey::MaxPaymentAmount) {
            if amount > max_amount {
                panic!("Amount exceeds maximum payment cap");
            }
        }
        if ttl_ledgers == 0 {
            return Err(ContractError::InvalidTtl);
        }
        if ttl_ledgers > Self::get_max_ttl_ledgers(env.clone()) {
            panic!("TTL exceeds maximum");
        }

        // Storage TTL is relative to the current ledger and live-until is
        // inclusive. Refunds require sequence > expiry, hence one extra ledger.
        let retention = ttl_ledgers
            .checked_add(1)
            .filter(|ttl| *ttl <= env.storage().max_ttl())
            .expect("TTL exceeds storage retention limit");
        let expiry = env
            .ledger()
            .sequence()
            .checked_add(ttl_ledgers)
            .expect("Payment expiry overflow");

        let key = DataKey::Payment(payment_id.clone());
        if let Some(existing) = env
            .storage()
            .persistent()
            .get::<DataKey, PaymentEscrow>(&key)
        {
            if existing.status == PaymentStatus::Deposited {
                return Err(ContractError::AlreadyDeposited);
            }
            return Err(ContractError::DuplicatePaymentId);
        }

        // If a registry contract is configured, verify the merchant is approved.
        if let Some(registry_addr) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::RegistryContract)
        {
            let registry_client = MerchantRegistryClient::new(&env, &registry_addr);
            if !registry_client.is_approved(&merchant) {
                return Err(ContractError::MerchantNotApproved);
            }
        }

        // Transfer funds into the contract via the appropriate token interface.
        let token_addr = Self::token_address(&env, &asset_type);
        token::Client::new(&env, &token_addr).transfer(
            &customer,
            &env.current_contract_address(),
            &amount,
        );

        let dispute_window_end = {
            let max_window_end = env
                .ledger()
                .sequence()
                .saturating_add(Self::get_max_dispute_window_ledgers(env.clone()));
            if expiry < max_window_end {
                expiry
            } else {
                max_window_end
            }
        };

        let payment = PaymentEscrow {
            payment_id: payment_id.clone(),
            amount,
            released_amount: 0,
            disputed_amount: 0,
            merchant: merchant.clone(),
            customer: customer.clone(),
            status: PaymentStatus::Deposited,
            expiry,
            dispute_window_end,
            dispute_resolution_deadline: 0,
            dispute_reason: None,
            dispute_note: None,
            asset_type,
        };

        env.storage().persistent().set(&key, &payment);
        env.storage()
            .persistent()
            .extend_ttl(&key, retention, retention);
        // Keep the escrow code and configuration callable for the same period.
        // Extending for a shorter new payment never shortens existing TTLs.
        env.storage().instance().extend_ttl(retention, retention);

        env.events().publish(
            ("ESCROW", "deposit"),
            DepositEvent {
                payment_id: payment_id.clone(),
                customer,
                merchant,
                amount,
                expiry,
            },
        );

        Ok(payment_id)
    }

    /// Release the full remaining escrow balance to the merchant.
    ///
    /// The caller must be the admin OR the payment's own merchant (issue #1497).
    /// A merchant can only release their own payments; calling release on a
    /// payment belonging to a different merchant panics with "Unauthorized".
    /// An admin-initiated release also requires the payment's merchant to
    /// co-sign the invocation (issue #1838).
    pub fn release(env: Env, caller: Address, payment_id: BytesN<32>) -> Result<(), ContractError> {
        // Reentrancy guard (issue #1494).
        Self::enter_reentrancy_guard(&env);

        caller.require_auth();

        let mut payment = Self::get_payment(env.clone(), payment_id.clone())?;

        // Issue #1497: verify the caller is the admin or the payment's own merchant.
        Self::require_admin_or_payment_merchant(&env, &caller, &payment);

        Self::require_releasable(&env, &payment)?;

        // The transfer amount is derived from the stored deposit, never from the
        // caller. Reject any record where already-released funds exceed the
        // deposit: `remaining_amount` saturates to 0 in that case, which would
        // mark the payment Released while transferring nothing.
        if payment.released_amount < 0 || payment.released_amount > payment.amount {
            return Err(ContractError::AmountMismatch);
        }

        let remaining = Self::remaining_amount(&payment);
        Self::require_large_action_authorization(&env, &caller, remaining);

        // CEI: mark the payment settled before invoking the token callback so a
        // malicious recipient cannot re-enter `release` / `refund` and double-claim
        // funds while the status is still `Pending`. The record is persisted in
        // `ReleasedPending` first so that a rejected token transfer (e.g. a frozen
        // trustline) leaves the payment in a consistent, retryable state instead of
        // losing the record or reverting to `Pending`.
        payment.released_amount = payment.amount;
        payment.status = PaymentStatus::ReleasedPending;
        let release_key = DataKey::Payment(payment_id.clone());
        env.storage().persistent().set(&release_key, &payment);

        Self::transfer_from_contract(&env, &payment.merchant, remaining, &payment.asset_type)?;

        env.storage().persistent().remove(&release_key);

        env.events().publish(
            ("ESCROW", "release"),
            EscrowStateEvent {
                payment_id: payment_id.clone(),
                merchant_id: payment.merchant.clone(),
                amount: remaining,
            },
        );
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent {
                payment_id: payment_id.clone(),
                merchant_id: payment.merchant.clone(),
            },
        );

        Self::exit_reentrancy_guard(&env);

        Ok(())
    }

    pub fn release_partial(env: Env, caller: Address, payment_id: BytesN<32>, amount: i128) -> Result<(), ContractError> {
        caller.require_auth();
        Self::require_admin(&env, &caller)?;

        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }

        let mut payment = Self::get_payment(env.clone(), payment_id.clone())?;
        Self::require_releasable(&env, &payment)?;

        let remaining = Self::remaining_amount(&payment);
        if remaining <= 0 {
            return Err(ContractError::PaymentFullyReleased);
        }
        if amount > remaining {
            return Err(ContractError::ReleaseFundsExceedRemaining);
        }

        Self::transfer_from_contract(&env, &payment.merchant, amount, &payment.asset_type);
        payment.released_amount += amount;
        let fully_released = payment.released_amount == payment.amount;
        if fully_released {
            payment.status = PaymentStatus::Released;
        }
        let partial_key = DataKey::Payment(payment_id.clone());
        if fully_released {
            env.storage().persistent().remove(&partial_key);
        } else {
            env.storage().persistent().set(&partial_key, &payment);
            env.storage()
                .persistent()
                .extend_ttl(&partial_key, MAX_TTL_LEDGERS, MAX_TTL_LEDGERS);
        }

        env.events().publish(
            ("ESCROW", "release"),
            EscrowStateEvent {
                payment_id: payment_id.clone(),
                merchant_id: payment.merchant.clone(),
                amount,
            },
        );
        if fully_released {
            env.events().publish(
                ("ESCROW", "EscrowClosed"),
                EscrowClosedEvent {
                    payment_id: payment_id.clone(),
                    merchant_id: payment.merchant.clone(),
                },
            );
        }
        Ok(())
    }

    /// Expire a payment that has passed its TTL and refund the customer.
    ///
    /// Emits `PaymentExpired { payment_id, merchant_id, amount }` so the
    /// backend indexer can transition the payment to EXPIRED status on-chain
    /// without polling (issue #1496).
    pub fn expire(env: Env, payment_id: BytesN<32>) -> Result<(), ContractError> {
        let mut payment = Self::get_payment(env.clone(), payment_id.clone())?;
        Self::require_expirable(&env, &payment)?;

        let remaining = Self::remaining_amount(&payment);
        if remaining <= 0 {
            return Err(ContractError::PaymentFullyReleased);
        }
        Self::transfer_from_contract(&env, &payment.customer, remaining, &payment.asset_type);

        payment.released_amount = payment.amount;
        payment.status = PaymentStatus::Expired;
        let expire_key = DataKey::Payment(payment_id.clone());
        env.storage().persistent().remove(&expire_key);

        // Issue #1496: emit a PaymentExpired event so the backend indexer can
        // detect expired escrows without polling.
        env.events().publish(
            ("ESCROW", "PaymentExpired"),
            PaymentExpiredEvent {
                payment_id: payment_id.clone(),
                merchant_id: payment.merchant.clone(),
                amount: remaining,
            },
        );

        // Also emit the legacy event for backward-compatible indexers.
        env.events().publish(
            ("ESCROW", "expired"),
            EscrowStateEvent {
                payment_id: payment_id.clone(),
                merchant_id: payment.merchant.clone(),
                amount: remaining,
            },
        );
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent {
                payment_id: payment_id.clone(),
                merchant_id: payment.merchant.clone(),
            },
        );
        Ok(())
    }

    pub fn refund(env: Env, payment_id: BytesN<32>) -> Result<(), ContractError> {
        let mut payment = Self::get_payment(env.clone(), payment_id.clone())?;
        Self::require_expirable(&env, &payment)?;

        let remaining = Self::remaining_amount(&payment);
        if remaining <= 0 {
            return Err(ContractError::PaymentFullyReleased);
        }

        // CEI: the status must be set before the token transfer so the recipient
        // cannot re-enter `release` / `refund` and settle the same payment twice.
        payment.released_amount = payment.amount;
        payment.status = PaymentStatus::Expired;
        let refund_key = DataKey::Payment(payment_id.clone());
        Self::transfer_from_contract(&env, &payment.customer, remaining, &payment.asset_type);
        env.storage().persistent().remove(&refund_key);

        env.events().publish(
            ("ESCROW", "refund"),
            EscrowStateEvent {
                payment_id: payment_id.clone(),
                amount: remaining,
            },
        );
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent {
                payment_id: payment_id.clone(),
            },
        );
        Ok(())
    }

    /// Opens a dispute on a payment still in `Pending` status.
    ///
    /// Note (#1023): `release_partial` keeps a payment `Pending` until it is
    /// fully released, so a payment that already had one or more partial
    /// releases sent to the merchant can still be disputed here. This is
    /// intentional: `resolve_dispute` only ever moves `disputed_amount`
    /// (locked at dispute-open time) to the winner, so a customer disputing
    /// after accepting partial delivery recovers only the undelivered
    /// remainder — funds already released to the merchant are not clawed
    /// back. See `test_dispute_after_partial_release_resolves_to_customer`
    /// and `test_dispute_after_partial_release_resolves_to_merchant`.
    pub fn dispute(
        env: Env,
        caller: Address,
        payment_id: BytesN<32>,
        reason: DisputeReason,
        note: Option<String>,
    ) -> Result<(), ContractError> {
        caller.require_auth();

        let mut payment = Self::get_payment(env.clone(), payment_id.clone())?;
        if payment.status == PaymentStatus::Disputed {
            return Err(ContractError::DisputeOpen);
        }
        if payment.status != PaymentStatus::Pending && payment.status != PaymentStatus::Deposited {
            return Err(ContractError::PaymentNotPending);
        }
        if caller != payment.customer && caller != payment.merchant {
            return Err(ContractError::NotPaymentParticipant);
        }
        if env.ledger().sequence() > payment.dispute_window_end {
            return Err(ContractError::DisputeWindowExpired);
        }
        if let Some(ref text) = note {
            if reason != DisputeReason::Other || text.len() > MAX_DISPUTE_NOTE_BYTES {
                return Err(ContractError::InvalidDisputeNote);
            }
        }

        // Per-payer dispute rate limiting (issue #1822).
        let now = env.ledger().sequence();
        let limit_key = DataKey::DisputeCount(caller.clone());
        let mut rate_limit: DisputeRateLimit = env
            .storage()
            .persistent()
            .get(&limit_key)
            .unwrap_or(DisputeRateLimit {
                count: 0,
                window_start: now,
            });
        if now.saturating_sub(rate_limit.window_start) >= DISPUTE_RATE_LIMIT_WINDOW_LEDGERS {
            rate_limit.count = 0;
            rate_limit.window_start = now;
        }
        if rate_limit.count >= MAX_DISPUTES_PER_WINDOW {
            return Err(ContractError::TooManyDisputes);
        }
        rate_limit.count += 1;
        env.storage().persistent().set(&limit_key, &rate_limit);
        env.storage()
            .persistent()
            .extend_ttl(&limit_key, MAX_TTL_LEDGERS, MAX_TTL_LEDGERS);

        let resolution_deadline = env
            .ledger()
            .sequence()
            .checked_add(Self::get_dispute_resolution_window_ledgers(env.clone()))
            .expect("Dispute resolution deadline overflow");
        payment.status = PaymentStatus::Disputed;
        payment.dispute_resolution_deadline = resolution_deadline;
        payment.dispute_reason = Some(reason);
        payment.dispute_note = note;
        let dispute_key = DataKey::Payment(payment_id.clone());
        env.storage().persistent().set(&dispute_key, &payment);
        env.storage()
            .persistent()
            .extend_ttl(&dispute_key, MAX_TTL_LEDGERS, MAX_TTL_LEDGERS);

        env.events().publish(
            ("ESCROW", "dispute"),
            EscrowStateEvent {
                payment_id,
                amount: payment.disputed_amount,
            },
        );
        Ok(())
    }

    /// Resets the dispute rate-limit counter for a specific payer. Admin-only
    /// (issue #1822).
    pub fn reset_dispute_count(env: Env, caller: Address, payer: Address) -> Result<(), ContractError> {
        caller.require_auth();
        Self::require_admin(&env, &caller)?;
        env.storage()
            .persistent()
            .remove(&DataKey::DisputeCount(payer));
        Ok(())
    }

    /// Returns the current dispute rate-limit record for a payer, if any.
    pub fn get_dispute_count(env: Env, payer: Address) -> Option<DisputeRateLimit> {
        env.storage().persistent().get(&DataKey::DisputeCount(payer))
    }

    /// Refunds the remaining disputed balance to the customer after the admin
    /// resolution window has elapsed. Anyone may trigger this fallback.
    pub fn auto_resolve_dispute(env: Env, payment_id: BytesN<32>) {
        let mut payment = Self::get_payment(env.clone(), payment_id.clone());
        if payment.status != PaymentStatus::Disputed {
            panic!("Dispute is not open");
        }
        if env.ledger().sequence() <= payment.dispute_resolution_deadline {
            panic!("Dispute resolution deadline has not passed");
        }

        let remaining = Self::remaining_amount(&payment);
        if remaining <= 0 {
            panic!("Payment fully released");
        }

        Self::transfer_from_contract(&env, &payment.customer, remaining, &payment.asset_type);
        payment.status = PaymentStatus::Expired;
        payment.released_amount = payment.amount;
        env.storage()
            .persistent()
            .remove(&DataKey::Payment(payment_id.clone()));

        env.events().publish(
            ("ESCROW", "DeadlinePassed"),
            DisputeDeadlinePassedEvent {
                payment_id: payment_id.clone(),
                deadline: payment.dispute_resolution_deadline,
            },
        );
        env.events().publish(
            ("ESCROW", "dispute_auto_resolved"),
            EscrowStateEvent {
                payment_id: payment_id.clone(),
                amount: remaining,
            },
        );
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent {
                payment_id: payment_id.clone(),
            },
        );
    }

    /// Emits `DisputeResolutionDeadlinePassed { payment_id, opened_at, deadline_at }`
    /// once the admin resolution deadline has passed without a ruling (issue #1836).
    /// Anyone may call this. It moves no funds and is idempotent: repeated calls
    /// after the first emission are no-ops. Funds are still returned via
    /// `auto_resolve_dispute`.
    pub fn emit_dispute_deadline_passed(env: Env, payment_id: BytesN<32>) {
        let payment = Self::get_payment(env.clone(), payment_id.clone());
        if payment.status != PaymentStatus::Disputed {
            panic!("Dispute is not open");
        }
        if env.ledger().sequence() <= payment.dispute_resolution_deadline {
            panic!("Dispute resolution deadline has not passed");
        }

        let emitted_key = DataKey::DisputeDeadlineEmitted(payment_id.clone());
        if env.storage().persistent().has(&emitted_key) {
            return;
        }
        env.storage().persistent().set(&emitted_key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&emitted_key, MAX_TTL_LEDGERS, MAX_TTL_LEDGERS);

        // `dispute()` sets `dispute_resolution_deadline = opened_ledger + DEFAULT_DISPUTE_RESOLUTION_DELAY_LEDGERS`.
        let opened_at = payment
            .dispute_resolution_deadline
            .saturating_sub(DEFAULT_DISPUTE_RESOLUTION_DELAY_LEDGERS);
        env.events().publish(
            ("ESCROW", "DisputeResolutionDeadlinePassed"),
            DisputeResolutionDeadlinePassedEvent {
                payment_id,
                opened_at,
                deadline_at: payment.dispute_resolution_deadline,
            },
        );
    }

    pub fn resolve_dispute(env: Env, caller: Address, payment_id: BytesN<32>, winner: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller)?;

        let mut payment = Self::get_payment(env.clone(), payment_id.clone());
        // Intentionally NO expiry check (unlike `require_releasable` /
        // `require_expirable`): a dispute can only be opened before
        // `dispute_window_end` (which is <= `expiry`), and once open the funds are
        // frozen until the admin rules on it. Enforcing expiry here would leave a
        // disputed payment that outlives its expiry with no settlement path, since
        // `expire`/`refund` reject non-Pending payments. The dispute resolution
        // deadline instead bounds this admin path and enables the customer refund
        // fallback.
        if payment.status != PaymentStatus::Disputed {
            return Err(ContractError::DisputeNotOpen);
        }
        if env.ledger().sequence() > payment.dispute_resolution_deadline {
            panic!("Dispute resolution deadline has passed");
        }
        if winner != payment.customer && winner != payment.merchant {
            return Err(ContractError::InvalidDisputeWinner);
        }

        let remaining = Self::remaining_amount(&payment);
        if remaining <= 0 {
            return Err(ContractError::PaymentFullyReleased);
        }
        Self::require_large_action_authorization(&env, &caller, remaining);

        payment.status = if winner == payment.merchant {
            PaymentStatus::Released
        } else {
            PaymentStatus::Expired
        };
        payment.released_amount = payment.amount;
        let resolve_key = DataKey::Payment(payment_id.clone());
        Self::transfer_from_contract(&env, &winner, remaining, &payment.asset_type);
        env.storage().persistent().remove(&resolve_key);

        let topic = if winner == payment.merchant {
            "release"
        } else {
            "refund"
        };
        env.events().publish(
            ("ESCROW", topic),
            EscrowStateEvent {
                payment_id: payment_id.clone(),
                amount: remaining,
            },
        );
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent {
                payment_id: payment_id.clone(),
            },
        );
        Ok(())
    }

    /// Resolves an open dispute by splitting the remaining balance between the
    /// merchant and the customer. Admin-only. `merchant_amount` is released to
    /// the merchant and `customer_amount` is refunded to the customer; the two
    /// must sum to the remaining balance. Emits a separate `release` event for
    /// the merchant portion and a `refund` event for the customer portion.
    pub fn resolve_dispute_split(
        env: Env,
        caller: Address,
        payment_id: BytesN<32>,
        merchant_amount: i128,
        customer_amount: i128,
    ) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let mut payment = Self::get_payment(env.clone(), payment_id.clone());
        if payment.status != PaymentStatus::Disputed {
            panic!("Dispute is not open");
        }
        if env.ledger().sequence() > payment.dispute_resolution_deadline {
            panic!("Dispute resolution deadline has passed");
        }

        let remaining = Self::remaining_amount(&payment);
        if remaining <= 0 {
            panic!("Payment fully released");
        }
        if merchant_amount < 0 || customer_amount < 0 {
            panic!("Split amounts must be >= 0");
        }
        if merchant_amount.saturating_add(customer_amount) != remaining {
            panic!("Split amounts must equal remaining balance");
        }

        Self::require_large_action_authorization(&env, &caller, remaining);

        payment.released_amount = payment.amount;
        payment.status = PaymentStatus::Released;
        env.storage()
            .persistent()
            .remove(&DataKey::Payment(payment_id.clone()));

        if merchant_amount > 0 {
            Self::transfer_from_contract(
                &env,
                &payment.merchant,
                merchant_amount,
                &payment.asset_type,
            );
            env.events().publish(
                ("ESCROW", "release"),
                EscrowStateEvent {
                    payment_id: payment_id.clone(),
                    amount: merchant_amount,
                },
            );
        }
        if customer_amount > 0 {
            Self::transfer_from_contract(
                &env,
                &payment.customer,
                customer_amount,
                &payment.asset_type,
            );
            env.events().publish(
                ("ESCROW", "refund"),
                EscrowStateEvent {
                    payment_id: payment_id.clone(),
                    amount: customer_amount,
                },
            );
        }
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent {
                payment_id: payment_id.clone(),
            },
        );
    }

    /// Allow the merchant to cancel a Pending escrow and return funds to the
    /// customer before release (issue #1500).  Only callable on a `Pending`
    /// payment that has not yet expired; the full remaining balance is
    /// transferred back to the customer.
    pub fn cancel(env: Env, caller: Address, payment_id: BytesN<32>) {
        caller.require_auth();

        let mut payment = Self::get_payment(env.clone(), payment_id.clone());
        if caller != payment.merchant {
            panic!("Only the merchant can cancel");
        }
        if payment.status != PaymentStatus::Pending && payment.status != PaymentStatus::Deposited {
            panic!("Payment is not pending");
        }

        let remaining = Self::remaining_amount(&payment);
        if remaining > 0 {
            Self::transfer_from_contract(&env, &payment.customer, remaining, &payment.asset_type);
        }

        payment.released_amount = payment.amount;
        payment.status = PaymentStatus::Expired;
        env.storage()
            .persistent()
            .remove(&DataKey::Payment(payment_id.clone()));

        env.events().publish(
            ("ESCROW", "cancel"),
            EscrowStateEvent { payment_id: payment_id.clone(), amount: remaining },
        );
        env.events().publish(
            ("ESCROW", "EscrowClosed"),
            EscrowClosedEvent { payment_id: payment_id.clone() },
        );
    }

    pub fn get_payment(env: Env, payment_id: BytesN<32>) -> PaymentEscrow {
        let key = DataKey::Payment(payment_id);
        let payment: PaymentEscrow = env
            .storage()
            .persistent()
            .get(&key)
            .expect("Payment not found");
        // Extend TTL on every read to prevent archival before payment expiry.
        env.storage()
            .persistent()
            .extend_ttl(&key, MAX_TTL_LEDGERS, MAX_TTL_LEDGERS);
        payment
    }

    pub fn get_balance(env: Env, payment_id: BytesN<32>) -> Result<i128, ContractError> {
        let payment = Self::get_payment(env, payment_id)?;
        Ok(Self::remaining_amount(&payment))
    }

    pub fn get_expiry(env: Env, payment_id: BytesN<32>) -> Result<u32, ContractError> {
        Ok(Self::get_payment(env, payment_id)?.expiry)
    }

    pub fn get_admin(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Admin).unwrap()
    }

    pub fn get_xlm_token(env: Env) -> Address {
        env.storage().instance().get(&DataKey::XlmToken).unwrap()
    }

    pub fn get_usdc_token(env: Env) -> Address {
        env.storage().instance().get(&DataKey::UsdcToken).unwrap()
    }

    pub fn get_default_ttl_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::DefaultTtlLedgers)
            .unwrap()
    }

    pub fn get_max_dispute_window_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxDisputeWindowLedgers)
            .unwrap_or(DEFAULT_MAX_DISPUTE_WINDOW_LEDGERS)
    }

    pub fn get_max_ttl_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxTtlLedgers)
            .unwrap_or(DEFAULT_MAX_TTL_LEDGERS)
    }

    pub fn get_dispute_resolution_window_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::DisputeResolutionWindowLedgers)
            .unwrap_or(DEFAULT_DISPUTE_RESOLUTION_DELAY_LEDGERS)
    }

    pub fn emergency_drain(env: Env, caller: Address, signer_one: Address, signer_two: Address) -> Result<i128, ContractError> {
        caller.require_auth();
        if signer_one == signer_two {
            return Err(ContractError::DuplicateEmergencySigners);
        }

        if caller != signer_one && caller != signer_two {
            return Err(ContractError::NotEmergencySigner);
        }
        if signer_one != caller {
            signer_one.require_auth();
        }
        if signer_two != caller && signer_two != signer_one {
            signer_two.require_auth();
        }

        Self::require_emergency_signer(&env, &signer_one)?;
        Self::require_emergency_signer(&env, &signer_two)?;

        let current_ledger = env.ledger().sequence();
        let last_drain_ledger: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EmergencyLastDrainLedger)
            .unwrap_or(0);
        let cooldown_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EmergencyCooldownLedgers)
            .unwrap();
        if last_drain_ledger != 0
            && current_ledger < last_drain_ledger.saturating_add(cooldown_ledgers)
        {
            return Err(ContractError::EmergencyDrainCooldownActive);
        }

        let usdc_token: Address = env.storage().instance().get(&DataKey::UsdcToken).unwrap();
        let xlm_token: Address = env.storage().instance().get(&DataKey::XlmToken).unwrap();
        let treasury: Address = env
            .storage()
            .instance()
            .get(&DataKey::EmergencyTreasury)
            .unwrap();
        let recipients: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::EmergencyDrainRecipients)
            .unwrap_or_else(|| Vec::new(&env));
        if recipients.iter().all(|allowed| allowed != treasury) {
            return Err(ContractError::RecipientNotAllowed);
        }

    /// Drain a single token contract's balance held by this escrow to
    /// `recipient` (issue #1824). Requires its own multisig + timelock
    /// authorization and emits a distinct `emergency_drain_tokens` event.
    pub fn drain_tokens(
        env: Env,
        caller: Address,
        signer_one: Address,
        signer_two: Address,
        token_contract: Address,
        recipient: Address,
        amount: i128,
    ) -> Result<i128, ContractError> {
        Self::authorize_emergency_drain(&env, &caller, &signer_one, &signer_two)?;
        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }

        let contract_address = env.current_contract_address();
        let token_client = token::Client::new(&env, &token_contract);
        let available = token_client.balance(&contract_address);
        if available < amount {
            return Err(ContractError::NoFundsToDrain);
        }

        token_client.transfer(&contract_address, &recipient, &amount);
        env.storage().instance().set(
            &DataKey::EmergencyLastDrainLedger,
            &env.ledger().sequence(),
        );
        env.events().publish(
            ("ESCROW", "emergency_drain_tokens"),
            EmergencyTokenDrainEvent {
                token_contract,
                recipient,
                amount,
                caller,
            },
        );

        Ok(amount)
    }

    /// Drain the native XLM balance held by this escrow to `recipient`
    /// (issue #1824). Requires its own multisig + timelock authorization and
    /// emits a distinct `emergency_drain_xlm` event.
    pub fn drain_xlm(
        env: Env,
        caller: Address,
        signer_one: Address,
        signer_two: Address,
        recipient: Address,
        amount: i128,
    ) -> Result<i128, ContractError> {
        Self::authorize_emergency_drain(&env, &caller, &signer_one, &signer_two)?;
        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }

        let xlm_token: Address = env.storage().instance().get(&DataKey::XlmToken).unwrap();
        let contract_address = env.current_contract_address();
        let xlm_client = token::Client::new(&env, &xlm_token);
        let available = xlm_client.balance(&contract_address);
        if available < amount {
            return Err(ContractError::NoFundsToDrain);
        }

        xlm_client.transfer(&contract_address, &recipient, &amount);
        env.storage().instance().set(
            &DataKey::EmergencyLastDrainLedger,
            &env.ledger().sequence(),
        );
        env.events().publish(
            ("ESCROW", "emergency_drain_xlm"),
            EmergencyXlmDrainEvent {
                recipient,
                amount,
                caller,
            },
        );

        Ok(amount)
    }

    // ── Private helpers ───────────────────────────────────────────────────────

    fn require_admin(env: &Env, caller: &Address) -> Result<(), ContractError> {
        let admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if caller != &admin {
            return Err(ContractError::NotAdmin);
        }
        Ok(())
    }

    fn require_large_action_authorization(env: &Env, caller: &Address, amount: i128) {
        let threshold: i128 = env
            .storage()
            .instance()
            .get(&DataKey::LargeReleaseThreshold)
            .unwrap_or(LARGE_RELEASE_THRESHOLD_USDC);
        if amount <= threshold {
            return;
        }
        let Some(multisig_addr) = env.storage().instance().get(&DataKey::MultisigAdmin) else {
            return;
        };
        let multisig = MultisigAdminClient::new(env, &multisig_addr);
        let admins = multisig.get_admins();
        if !admins.iter().any(|admin| admin == *caller) {
            panic!("Large payout requires multisig signer");
        }
        if multisig.get_threshold() < 2 {
            panic!("Large payout requires 2-of-3 quorum");
        }
    }

    /// Allow caller if they are the admin OR the payment's own merchant.
    /// This prevents one merchant from releasing another merchant's escrow
    /// (issue #1497).
    ///
    /// When the caller is the admin, the payment's merchant must also
    /// authorize the invocation (co-signature). A compromised admin key alone
    /// therefore cannot move merchant funds out of escrow (issue #1838).
    fn require_admin_or_payment_merchant(env: &Env, caller: &Address, payment: &PaymentEscrow) {
        let admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if caller == &admin {
            payment.merchant.require_auth();
            return;
        }
        if caller == &payment.merchant {
            return;
        }
        panic!("Unauthorized: caller is not the admin or the payment's merchant");
    }

    /// Set the reentrancy guard. Panics if the guard is already held (issue #1494).
    fn enter_reentrancy_guard(env: &Env) {
        let locked: bool = env
            .storage()
            .instance()
            .get(&DataKey::Reentrancy)
            .unwrap_or(false);
        if locked {
            panic!("Reentrant call detected");
        }
        env.storage().instance().set(&DataKey::Reentrancy, &true);
    }

    /// Release the reentrancy guard (issue #1494).
    fn exit_reentrancy_guard(env: &Env) {
        env.storage().instance().set(&DataKey::Reentrancy, &false);
    }

    fn require_releasable(env: &Env, payment: &PaymentEscrow) -> Result<(), ContractError> {
        if payment.status == PaymentStatus::Disputed {
            return Err(ContractError::PaymentUnderDispute);
        }
        if payment.status == PaymentStatus::Released {
            return Err(ContractError::PaymentFullyReleased);
        }
        if payment.status == PaymentStatus::Expired {
            return Err(ContractError::PaymentExpired);
        }
        if env.ledger().sequence() > payment.expiry {
            return Err(ContractError::PaymentExpired);
        }
        Ok(())
    }

    fn require_expirable(env: &Env, payment: &PaymentEscrow) -> Result<(), ContractError> {
        if payment.status == PaymentStatus::Disputed {
            return Err(ContractError::DisputeOpen);
        }
        if payment.status == PaymentStatus::Released {
            return Err(ContractError::PaymentFullyReleased);
        }
        if payment.status != PaymentStatus::Pending && payment.status != PaymentStatus::Deposited {
            return Err(ContractError::PaymentNotPending);
        }
        if env.ledger().sequence() <= payment.expiry {
            return Err(ContractError::PaymentHasNotExpired);
        }
        Ok(())
    }

    fn remaining_amount(payment: &PaymentEscrow) -> i128 {
        payment.amount.saturating_sub(payment.released_amount)
    }

    fn token_address(env: &Env, asset_type: &AssetType) -> Address {
        match asset_type {
            AssetType::Xlm => env.storage().instance().get(&DataKey::XlmToken).unwrap(),
            AssetType::Usdc => env.storage().instance().get(&DataKey::UsdcToken).unwrap(),
        }
    }

    /// Single outbound transfer path used by `release`, `release_partial`, `expire`,
    /// `refund` and `resolve_dispute`. There is deliberately no per-payment fallback:
    /// if the configured token contract becomes non-functional (paused by its issuer,
    /// SAC reverting, etc.) every settlement call for payments in that asset fails
    /// atomically and the payment record is left unchanged. See the "Stuck payment
    /// recovery" section of `EMERGENCY_RUNBOOK.md` for the operator procedure.
    fn transfer_from_contract(
        env: &Env,
        recipient: &Address,
        amount: i128,
        asset_type: &AssetType,
    ) -> Result<(), ContractError> {
        let token_addr = Self::token_address(env, asset_type);
        token::Client::new(env, &token_addr)
            .try_transfer(&env.current_contract_address(), recipient, &amount)
            .map_err(|_| ContractError::TokenTransferFailed)?;
        Ok(())
    }

    /// Shared multisig + timelock authorization for the split emergency drain
    /// entry points (issue #1824). Each drain path calls this independently so
    /// token and XLM drains are separately authorized.
    fn authorize_emergency_drain(
        env: &Env,
        caller: &Address,
        signer_one: &Address,
        signer_two: &Address,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        if signer_one == signer_two {
            return Err(ContractError::DuplicateEmergencySigners);
        }
        if caller != signer_one && caller != signer_two {
            return Err(ContractError::NotEmergencySigner);
        }
        if signer_one != caller {
            signer_one.require_auth();
        }
        if signer_two != caller && signer_two != signer_one {
            signer_two.require_auth();
        }

        Self::require_emergency_signer(env, signer_one)?;
        Self::require_emergency_signer(env, signer_two)?;

        let current_ledger = env.ledger().sequence();
        let last_drain_ledger: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EmergencyLastDrainLedger)
            .unwrap_or(0);
        let cooldown_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EmergencyCooldownLedgers)
            .unwrap();
        if last_drain_ledger != 0
            && current_ledger < last_drain_ledger.saturating_add(cooldown_ledgers)
        {
            return Err(ContractError::EmergencyDrainCooldownActive);
        }

        Ok(())
    }

    fn require_emergency_signer(env: &Env, signer: &Address) -> Result<(), ContractError> {
        let signers: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::EmergencySigners)
            .unwrap();
        if signers.iter().all(|configured| configured != *signer) {
            return Err(ContractError::NotEmergencySigner);
        }
        Ok(())
    }
}
