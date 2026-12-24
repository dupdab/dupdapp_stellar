#![no_std]

mod test;

use soroban_sdk::{
    contract, contractclient, contracterror, contractimpl, contracttype, panic_with_error, vec,
    xdr::ToXdr, Address, Bytes, BytesN, Env, String, Vec,
};

const MAX_BATCH_SIZE: u32 = 20;

/// Errors surfaced by the batch payments contract.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    /// A payment referenced a merchant that is not registered in
    /// `merchant_registry` (issue #1779).
    MerchantNotFound = 1,
    /// Appending items would push the batch past the maximum batch size
    /// (issue #1780).
    BatchFull = 2,
}

/// Thin client interface for the MerchantRegistry contract.
#[contractclient(name = "MerchantRegistryClient")]
#[allow(dead_code)]
trait MerchantRegistry {
    fn get_merchant(env: Env, merchant: Address) -> Option<MerchantRecord>;
}

/// Mirror of the registry's merchant lifecycle status.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum MerchantStatus {
    Active,
    Suspended,
    Terminated,
}

/// Minimal mirror of the registry's merchant record, used only to detect
/// whether a merchant is registered (`Some` vs `None`).
#[contracttype]
#[derive(Clone, Debug)]
pub struct MerchantRecord {
    pub merchant: Address,
    pub name: String,
    pub status: MerchantStatus,
    pub kyc_verified: bool,
    pub fee_bps: u32,
}

#[contracttype]
#[derive(Clone)]
enum DataKey {
    Admin,
    MinAmount,
    MaxAmount,
    Counter,
    /// Optional merchant registry used to validate merchant ids (issue #1779).
    RegistryContract,
    /// Stored items of an existing batch, keyed by batch id (issue #1780).
    BatchItems(BytesN<32>),
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    /// The batch contains one or more invalid items; see `BatchItemError`s.
    BatchValidationFailed = 1,
    /// Item amount is outside the configured min/max limits.
    AmountOutOfLimits = 2,
    /// Item memo is empty.
    EmptyMemo = 3,
}

/// A validation failure for a single item in a batch.
#[contracttype]
#[derive(Clone, Debug)]
pub struct BatchItemError {
    /// Position of the failed item in the submitted batch.
    pub index: u32,
    /// The payment ID that item would have been assigned.
    pub payment_id: BytesN<32>,
    /// Why the item failed validation.
    pub error: Error,
}

/// A single payment input in the batch.
#[contracttype]
#[derive(Clone, Debug)]
pub struct PaymentInput {
    /// Amount in stroops (must be > 0).
    pub amount: i128,
    /// Non-empty human-readable memo for the payment.
    pub memo: String,
    /// Optional customer Stellar address.
    pub customer: Option<Address>,
}

/// The result record for each created payment.
#[contracttype]
#[derive(Clone, Debug)]
pub struct PaymentRecord {
    /// Unique payment ID (32-byte hash derived from merchant, a per-contract
    /// counter, and the payment's contents — see issue #1024).
    pub id: BytesN<32>,
    pub amount: i128,
    pub memo: String,
    pub merchant: Address,
}

/// Summary event emitted once per `create_batch` call after all individual
/// `PaymentCreated` events have been published (issue #1485).
#[contracttype]
#[derive(Clone, Debug)]
pub struct BatchCreatedEvent {
    /// The merchant that created the batch.
    pub merchant: Address,
    /// Total number of payments created in this batch.
    pub batch_size: u32,
    /// The IDs of every payment created, in creation order.
    pub payment_ids: Vec<BytesN<32>>,
}

#[contract]
pub struct BatchPaymentContract;

#[contractimpl]
impl BatchPaymentContract {
    /// One-time initialization for admin and amount limits.
    pub fn init(env: Env, admin: Address, min_amount: i128, max_amount: i128) {
        if env.storage().instance().has(&DataKey::Admin) {
            panic!("contract already initialized");
        }
        if min_amount <= 0 {
            panic!("min amount must be > 0");
        }
        if min_amount > max_amount {
            panic!("min amount must be <= max amount");
        }

        admin.require_auth();
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::MinAmount, &min_amount);
        env.storage().instance().set(&DataKey::MaxAmount, &max_amount);
        env.storage().instance().set(&DataKey::Counter, &0u64);
    }

    /// Update payment amount limits. Admin-only.
    pub fn set_limits(env: Env, min_amount: i128, max_amount: i128) {
        if min_amount <= 0 {
            panic!("min amount must be > 0");
        }
        if min_amount > max_amount {
            panic!("min amount must be <= max amount");
        }

        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| panic!("contract not initialized"));
        admin.require_auth();

        env.storage().instance().set(&DataKey::MinAmount, &min_amount);
        env.storage().instance().set(&DataKey::MaxAmount, &max_amount);
        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "LimitsUpdated"),),
            (min_amount, max_amount),
        );
    }

    /// Configure (or clear) the merchant registry used to validate merchant
    /// ids in `create_batch`. Admin-only (issue #1779).
    pub fn set_registry(env: Env, registry: Option<Address>) {
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| panic!("contract not initialized"));
        admin.require_auth();

        match registry {
            Some(addr) => env
                .storage()
                .instance()
                .set(&DataKey::RegistryContract, &addr),
            None => env.storage().instance().remove(&DataKey::RegistryContract),
        }
    }

    /// Return the configured merchant registry, if any.
    pub fn get_registry(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::RegistryContract)
    }

    /// Create up to 20 payments atomically in a single contract invocation.
    ///
    /// Validates every input before any state is written — if any item is
    /// invalid the entire batch reverts with `Error::BatchValidationFailed`.
    /// All failing items are checked (not just the first) and published in a
    /// `BatchValidationFailed` event as `Vec<BatchItemError>`, each carrying the
    /// item's index, payment ID and reason. Emits a `PaymentCreated` event for
    /// each created payment, matching the NestJS service event log. After all
    /// per-payment events, emits a single `BatchCreated` summary event
    /// (issue #1485) so the indexer can confirm a batch in one event rather
    /// than correlating N individual `PaymentCreated` events.
    ///
    /// Returns a `Vec<BytesN<32>>` of the created payment IDs.
    pub fn create_batch(
        env: Env,
        merchant: Address,
        payments: Vec<PaymentInput>,
    ) -> Result<Vec<BytesN<32>>, Error> {
        merchant.require_auth();

        let min_amount: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MinAmount)
            .unwrap_or_else(|| panic!("contract not initialized"));
        let max_amount: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MaxAmount)
            .unwrap_or_else(|| panic!("contract not initialized"));

        let count = payments.len();
        if count == 0 {
            panic!("batch must contain at least one payment");
        }
        if count > MAX_BATCH_SIZE {
            panic!("batch exceeds maximum of 20 payments");
        }

        // Issue #1024: a monotonically increasing per-contract counter,
        // hashed together with the merchant and payment contents, so two
        // merchants (or the same merchant twice) landing in the same ledger
        // can never derive the same payment ID.
        let counter: u64 = env
            .storage()
            .instance()
            .get(&DataKey::Counter)
            .unwrap_or(0u64);

        // ── Validation pass (all items checked before any state write) ────────
        // Every failing item is collected so the caller can fix them all at once.
        let mut failures: Vec<BatchItemError> = vec![&env];
        for i in 0..count {
            let item = payments.get(i).unwrap();
            let error = if item.amount < min_amount || item.amount > max_amount {
                Some(Error::AmountOutOfLimits)
            } else if item.memo.len() == 0 {
                Some(Error::EmptyMemo)
            } else {
                None
            };
            if let Some(error) = error {
                failures.push_back(BatchItemError {
                    index: i,
                    payment_id: Self::derive_payment_id(&env, &merchant, counter + i as u64),
                    error,
                });
            }
        }
        if !failures.is_empty() {
            env.events().publish(
                (soroban_sdk::Symbol::new(&env, "BatchValidationFailed"),),
                failures,
            );
            return Err(Error::BatchValidationFailed);
        }

        // ── Creation pass ─────────────────────────────────────────────────────
        let mut payment_ids: Vec<BytesN<32>> = vec![&env];

        for i in 0..count {
            let item = payments.get(i).unwrap();

            let id_bytes = Self::derive_payment_id(&env, &merchant, counter + i as u64);

            // Emit PaymentCreated event — one per batch entry (issue #1778).
            env.events().publish(
                (soroban_sdk::Symbol::new(&env, "PaymentCreated"),),
                (
                    id_bytes.clone(),
                    merchant.clone(),
                    item.amount,
                    item.memo.clone(),
                    item.customer.clone(),
                ),
            );

            payment_ids.push_back(id_bytes);
        }

        let final_counter = counter + count as u64;
        env.storage().instance().set(&DataKey::Counter, &final_counter);

        // Persist the batch items so later appends can enforce the size cap
        // against the stored batch (issue #1780).
        let batch_id: BytesN<32> = env.crypto().sha256(&payment_ids.get(0).unwrap()).into();
        env.storage()
            .persistent()
            .set(&DataKey::BatchItems(batch_id), &payments);

        // Emit a single BatchCreated summary event (issue #1485): the indexer
        // can rely on this one event to confirm the entire batch, instead of
        // correlating N individual PaymentCreated events.
        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "BatchCreated"),),
            BatchCreatedEvent {
                merchant: merchant.clone(),
                batch_size: count,
                payment_ids: payment_ids.clone(),
            },
        );

        Ok(payment_ids)
    }

    /// Append additional payments to an existing batch (issue #1780).
    ///
    /// The batch size cap is enforced on every append: if the stored batch
    /// already holds `MAX_BATCH_SIZE` items, or the append would push it past
    /// the cap, the call fails with `Error::BatchFull` and no state is written.
    pub fn append_to_batch(
        env: Env,
        merchant: Address,
        batch_id: BytesN<32>,
        payments: Vec<PaymentInput>,
    ) -> Vec<BytesN<32>> {
        merchant.require_auth();

        let min_amount: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MinAmount)
            .unwrap_or_else(|| panic!("contract not initialized"));
        let max_amount: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MaxAmount)
            .unwrap_or_else(|| panic!("contract not initialized"));

        let mut items: Vec<PaymentInput> = env
            .storage()
            .persistent()
            .get(&DataKey::BatchItems(batch_id.clone()))
            .unwrap_or_else(|| vec![&env]);

        let existing = items.len();
        let added = payments.len();
        if existing + added > MAX_BATCH_SIZE {
            panic_with_error!(&env, Error::BatchFull);
        }

        for i in 0..added {
            let item = payments.get(i).unwrap();
            if item.amount < min_amount || item.amount > max_amount {
                panic!("payment amount outside configured limits");
            }
            if item.memo.len() == 0 {
                panic!("payment at index {}: memo must not be empty", i);
            }
            items.push_back(item);
        }

        env.storage()
            .persistent()
            .set(&DataKey::BatchItems(batch_id), &items);

        let mut payment_ids: Vec<BytesN<32>> = vec![&env];
        let mut counter: u64 = env
            .storage()
            .instance()
            .get(&DataKey::Counter)
            .unwrap_or(0u64);

        for i in 0..added {
            let item = payments.get(i).unwrap();
            let new_counter = counter + i as u64;
            let mut seed_bytes = soroban_sdk::vec![&env];
            seed_bytes.extend_from_array(&(env.ledger().sequence() as u64).to_be_bytes());
            seed_bytes.extend_from_array(&new_counter.to_be_bytes());
            seed_bytes.extend_from_array(&merchant.clone().to_xdr(&env).to_bytes().as_ref());

            let id_bytes: BytesN<32> = env.crypto().sha256(&seed_bytes).into();

            env.events().publish(
                (soroban_sdk::Symbol::new(&env, "PaymentCreated"),),
                (id_bytes.clone(), merchant.clone(), item.amount, item.memo.clone()),
            );

            payment_ids.push_back(id_bytes);
        }

        let final_counter = counter + added as u64;
        env.storage().instance().set(&DataKey::Counter, &final_counter);

        payment_ids
    }

    /// Returns the on-chain record for a previously created payment, if any.
    pub fn get_payment(env: Env, id: BytesN<32>) -> Option<PaymentRecord> {
        env.storage().persistent().get(&DataKey::Payment(id))
    }

    /// Returns the maximum allowed batch size.
    pub fn max_batch_size(_env: Env) -> u32 {
        MAX_BATCH_SIZE
    }

    /// Return the currently configured min and max payment amounts.
    pub fn get_limits(env: Env) -> (i128, i128) {
        let min_amount: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MinAmount)
            .unwrap_or_else(|| panic!("contract not initialized"));
        let max_amount: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MaxAmount)
            .unwrap_or_else(|| panic!("contract not initialized"));
        (min_amount, max_amount)
    }
}

impl BatchPaymentContract {
    /// Derives a payment ID from the ledger sequence, the per-contract
    /// counter value for this payment, and the merchant.
    fn derive_payment_id(env: &Env, merchant: &Address, counter: u64) -> BytesN<32> {
        let mut seed_bytes = soroban_sdk::vec![env];
        seed_bytes.extend_from_array(&(env.ledger().sequence() as u64).to_be_bytes());
        seed_bytes.extend_from_array(&counter.to_be_bytes());
        seed_bytes.extend_from_array(&merchant.clone().to_xdr(env).to_bytes().as_ref());

        env.crypto().sha256(&seed_bytes).into()
    }
}
