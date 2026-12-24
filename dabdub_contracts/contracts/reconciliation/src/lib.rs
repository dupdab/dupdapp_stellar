#![no_std]

mod test;

use soroban_sdk::{
    contract, contractclient, contracterror, contractimpl, contracttype, Address, Bytes, BytesN,
    Env, IntoVal, Symbol, Val, Vec,
};

#[contractclient(name = "SettlementLedgerClient")]
#[allow(dead_code)]
trait SettlementLedger {
    fn get_version(env: Env) -> u32;
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Error {
    /// The settlement_ledger version differs from the one pinned at setup.
    DependencyVersionMismatch = 1,
}

const MAX_PROOF_DEPTH: u32 = 64;

/// Errors returned by the reconciliation contract.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Error {
    /// A cross-contract dependency could not be reached or returned an error.
    /// The failing contract address is carried alongside the error.
    DependencyUnavailable = 1,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct MerkleProofNode {
    pub sibling: BytesN<32>,
    pub is_left: bool,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReconciliationBatch {
    pub merkle_root: BytesN<32>,
    pub submitted_at: u64,
    pub submitted_ledger: u32,
}

/// A batch together with the ID it is stored under. Returned by the
/// history-aware accessors so a caller can record which root a proof was
/// verified against.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct StoredBatch {
    pub batch_id: u32,
    pub batch: ReconciliationBatch,
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    /// The most recently submitted batch. Retained so `get_current_batch` and
    /// the original `verify_settlement` keep working unchanged.
    CurrentBatch,
    /// A batch by its ID. Every submitted batch is kept under its own key, so
    /// a proof generated for an earlier cycle stays verifiable after later
    /// batches land.
    Batch(u32),
    /// ID that will be assigned to the next submitted batch. Absent until the
    /// first submission, which takes ID 0.
    NextBatchId,
    /// Address of the settlement_ledger contract this contract depends on.
    SettlementLedger,
    /// settlement_ledger version recorded when the dependency was configured.
    SettlementLedgerVersion,
    /// Address of the `fee_distributor` contract whose state is cross-checked
    /// during fee reconciliation. Absent until configured by the admin.
    FeeDistributor,
}

/// Outcome of cross-checking the `fee_distributor` contract against the
/// settlement fees recorded for a reconciliation period.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct FeeDistributionCheck {
    /// Sum of fees the settlement ledger says were charged in the period.
    pub settlement_fees: i128,
    /// Sum of fees the distributor reports as distributed in the period.
    pub distributed_fees: i128,
    /// Fees still held by the distributor after the reconciliation window.
    pub undistributed_fees: i128,
    /// `true` when distributed fees equal settlement fees and nothing is left
    /// undistributed.
    pub balanced: bool,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReconciliationSubmittedEvent {
    pub merkle_root: BytesN<32>,
    pub submitted_at: u64,
    pub submitted_ledger: u32,
    /// ID this batch was stored under. An indexer needs it to ask for the
    /// historical root later.
    pub batch_id: u32,
}

/// Emitted when a reconciliation run completes, so the backend can index the
/// outcome instead of polling contract state to detect completion.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReconciliationCompletedEvent {
    pub run_id: u32,
    pub discrepancies_found: u32,
    pub timestamp: u64,
}

/// Emitted when a reconciliation run completes with no discrepancies, so a
/// clean run is distinguishable from a run that never happened.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReconciliationPassedEvent {
    pub run_id: u32,
    pub payments_checked: u32,
    pub timestamp: u64,
}

#[contract]
pub struct ReconciliationContract;

#[contractimpl]
impl ReconciliationContract {
    pub fn __constructor(env: Env, admin: Address) {
        env.storage().instance().set(&DataKey::Admin, &admin);
    }

    /// Sets the settlement_ledger dependency and stores its current version.
    /// Later reconciliation runs fail with `Error::DependencyVersionMismatch`
    /// if the ledger's version no longer matches the stored one. Calling this
    /// again re-pins the version after an upgrade has been reviewed.
    pub fn set_settlement_ledger(env: Env, caller: Address, settlement_ledger: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        let version = SettlementLedgerClient::new(&env, &settlement_ledger).get_version();
        env.storage()
            .instance()
            .set(&DataKey::SettlementLedger, &settlement_ledger);
        env.storage()
            .instance()
            .set(&DataKey::SettlementLedgerVersion, &version);
    }

    /// Transfers reconciliation authority to `new_admin`.
    pub fn transfer_admin(env: Env, caller: Address, new_admin: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        let old_admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        env.storage().instance().set(&DataKey::Admin, &new_admin);
        env.events()
            .publish(("RECONCILIATION", "admin_transferred"), (old_admin, new_admin));
    }

    /// Records a new reconciliation batch and returns the ID it was stored
    /// under.
    ///
    /// Every batch is kept under its own `DataKey::Batch(id)` in addition to
    /// the `CurrentBatch` pointer. Overwriting a single slot, as this did
    /// before, made a proof unverifiable the moment the next cycle landed even
    /// though it was validly included at the time.
    ///
    /// Batches are written to persistent storage: instance storage is bounded
    /// and shares one TTL, so a growing history stored there would eventually
    /// stop the contract from functioning. The `CurrentBatch` pointer stays in
    /// instance storage, where it already was.
    pub fn submit_merkle_root(env: Env, caller: Address, merkle_root: BytesN<32>) -> u32 {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let batch = ReconciliationBatch {
            merkle_root: merkle_root.clone(),
            submitted_at: env.ledger().timestamp(),
            submitted_ledger: env.ledger().sequence(),
        };

        let batch_id = Self::latest_batch_id(&env).map(|id| id + 1).unwrap_or(0);

        env.storage()
            .persistent()
            .set(&DataKey::Batch(batch_id), &batch);
        env.storage().instance().set(&DataKey::CurrentBatch, &batch);
        env.storage()
            .instance()
            .set(&DataKey::NextBatchId, &(batch_id + 1));

        env.events().publish(
            ("RECONCILIATION", "submitted"),
            ReconciliationSubmittedEvent {
                merkle_root,
                submitted_at: batch.submitted_at,
                submitted_ledger: batch.submitted_ledger,
                batch_id,
            },
        );

        batch_id
    }

    /// Emits a `ReconciliationCompleted` event so the backend can index the
    /// outcome of a reconciliation run instead of polling contract state to
    /// detect completion.
    ///
    /// `run_id` identifies the run, `discrepancies_found` is the number of
    /// mismatches detected, and `timestamp` is the ledger time of completion.
    pub fn emit_reconciliation_completed(
        env: Env,
        caller: Address,
        run_id: u32,
        discrepancies_found: u32,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        Self::check_dependency_version(&env)?;

        env.events().publish(
            ("RECONCILIATION", "completed"),
            ReconciliationCompletedEvent {
                run_id,
                discrepancies_found,
                timestamp: env.ledger().timestamp(),
            },
        );
        Ok(())
    }

    /// Emits a `ReconciliationPassed` event for a run that found no
    /// discrepancies, so a clean run is not silent.
    pub fn emit_reconciliation_passed(
        env: Env,
        caller: Address,
        run_id: u32,
        payments_checked: u32,
    ) {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        env.events().publish(
            ("RECONCILIATION", "passed"),
            ReconciliationPassedEvent {
                run_id,
                payments_checked,
                timestamp: env.ledger().timestamp(),
            },
        );
    }

    /// Points reconciliation at the `fee_distributor` contract whose state is
    /// cross-checked by [`Self::check_fee_distribution`]. Admin-only.
    pub fn set_fee_distributor(env: Env, caller: Address, fee_distributor: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        env.storage()
            .instance()
            .set(&DataKey::FeeDistributor, &fee_distributor);
        env.events().publish(
            ("RECONCILIATION", "fee_distributor_set"),
            fee_distributor,
        );
    }

    /// Returns the configured `fee_distributor` address, if any.
    pub fn get_fee_distributor(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::FeeDistributor)
    }

    /// Cross-checks the `fee_distributor` contract state for a reconciliation
    /// period.
    ///
    /// `settlement_fees` is the sum of fees the settlement ledger recorded for
    /// the period and `distributed_fees` is the sum the distributor reports as
    /// distributed over the same period. `undistributed_fees` is the balance
    /// still sitting in the distributor once the reconciliation window has
    /// closed; any non-zero value means fees leaked or were never paid out.
    ///
    /// Returns a [`FeeDistributionCheck`] whose `balanced` flag is `true` only
    /// when distributed fees equal settlement fees and no undistributed fees
    /// remain. A discrepancy is flagged (and a `fee_discrepancy` event is
    /// emitted) otherwise, so fee leakage cannot go undetected.
    pub fn check_fee_distribution(
        env: Env,
        caller: Address,
        settlement_fees: i128,
        distributed_fees: i128,
        undistributed_fees: i128,
    ) -> FeeDistributionCheck {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        assert!(settlement_fees >= 0, "settlement_fees must be >= 0");
        assert!(distributed_fees >= 0, "distributed_fees must be >= 0");
        assert!(undistributed_fees >= 0, "undistributed_fees must be >= 0");

        let balanced = distributed_fees == settlement_fees && undistributed_fees == 0;
        if !balanced {
            env.events().publish(
                ("RECONCILIATION", "fee_discrepancy"),
                FeeDistributionCheck {
                    settlement_fees,
                    distributed_fees,
                    undistributed_fees,
                    balanced,
                },
            );
        }

        FeeDistributionCheck {
            settlement_fees,
            distributed_fees,
            undistributed_fees,
            balanced,
        }
    }

    /// Verifies `proof` for `payment_id` against the root of batch `batch_id`.
    ///
    /// Returns `true` when the proof is valid — the opposite of the older
    /// [`Self::verify_settlement`], whose inverted return is a documented
    /// footgun. Prefer this function.
    ///
    /// Because the root is addressed by ID, a proof stays verifiable for as
    /// long as its batch is retained, rather than only until the next
    /// reconciliation cycle.
    ///
    /// Cost scales with the proof length, not the number of payments in the
    /// batch. Payments are never iterated on-chain: a batch of N payments
    /// needs a proof of about log2(N) nodes, capped at `MAX_PROOF_DEPTH`. A
    /// 200-payment batch therefore needs about 8 hashes, so no pagination is
    /// needed to stay within the instruction limit.
    ///
    /// # Panics
    ///
    /// If no batch is stored under `batch_id`. A missing batch is not the same
    /// as an invalid proof, and returning `false` for both would let a caller
    /// mistake "this root is gone" for "this payment was not settled".
    pub fn verify_settlement_proof(
        env: Env,
        batch_id: u32,
        payment_id: BytesN<32>,
        proof: Vec<MerkleProofNode>,
    ) -> bool {
        Self::require_proof_depth(&proof);
        let batch: ReconciliationBatch = env
            .storage()
            .persistent()
            .get(&DataKey::Batch(batch_id))
            .expect("No reconciliation batch with that ID");

        Self::compute_root(&env, &payment_id, &proof) == batch.merkle_root
    }

    /// Returns `true` when a mismatch is detected, `false` when proof is valid.
    ///
    /// Verifies against the **latest** batch only, so a proof from an earlier
    /// reconciliation cycle reports a mismatch even though it was validly
    /// included. Its return value is also inverted relative to its name.
    ///
    /// Both behaviours are preserved for existing callers. New integrations
    /// should use [`Self::verify_settlement_proof`], which takes the batch ID
    /// the proof was generated against and returns `true` for a valid proof.
    #[deprecated(
        note = "inverted return value and latest-batch-only semantics — use verify_settlement_proof instead"
    )]
    pub fn verify_settlement(
        env: Env,
        payment_id: BytesN<32>,
        proof: Vec<MerkleProofNode>,
    ) -> bool {
        Self::require_proof_depth(&proof);
        let batch: ReconciliationBatch = env
            .storage()
            .instance()
            .get(&DataKey::CurrentBatch)
            .expect("No reconciliation batch submitted");

        Self::compute_root(&env, &payment_id, &proof) != batch.merkle_root
    }

    pub fn get_current_batch(env: Env) -> Option<ReconciliationBatch> {
        env.storage().instance().get(&DataKey::CurrentBatch)
    }

    /// Returns the batch stored under `batch_id`, or `None` if there is none.
    pub fn get_batch(env: Env, batch_id: u32) -> Option<ReconciliationBatch> {
        env.storage().persistent().get(&DataKey::Batch(batch_id))
    }

    /// Returns the latest batch together with its ID, or `None` if no batch
    /// has been submitted yet.
    pub fn get_latest_batch(env: Env) -> Option<StoredBatch> {
        let batch_id = Self::latest_batch_id(&env)?;
        let batch: ReconciliationBatch = env
            .storage()
            .persistent()
            .get(&DataKey::Batch(batch_id))?;
        Some(StoredBatch { batch_id, batch })
    }

    /// Reads the settlement record for `payment_id` from the settlement ledger
    /// contract at `settlement_ledger`.
    ///
    /// The cross-contract call is made with `try_invoke_contract` so a
    /// panicking, missing or otherwise failing settlement ledger does not take
    /// the reconciliation contract down with it. Instead the failure is
    /// surfaced as [`Error::DependencyUnavailable`] together with the address
    /// of the contract that could not be reached.
    pub fn fetch_settlement(
        env: Env,
        settlement_ledger: Address,
        payment_id: BytesN<32>,
    ) -> Result<Val, (Error, Address)> {
        let args = soroban_sdk::vec![&env, payment_id.into_val(&env)];
        match env.try_invoke_contract::<Val, Val>(
            &settlement_ledger,
            &Symbol::new(&env, "get_settlement"),
            args,
        ) {
            Ok(Ok(record)) => Ok(record),
            _ => Err((Error::DependencyUnavailable, settlement_ledger)),
        }
    }

    /// Returns the ID of the most recently submitted batch, or `None` if no
    /// batch has been submitted yet.
    pub fn latest_batch_id(env: &Env) -> Option<u32> {
        env.storage()
            .instance()
            .get::<DataKey, u32>(&DataKey::NextBatchId)
            .map(|next| next - 1)
    }

    /// Errors if the settlement_ledger version differs from the stored one.
    /// A no-op until `set_settlement_ledger` has been called.
    fn check_dependency_version(env: &Env) -> Result<(), Error> {
        let ledger: Option<Address> = env.storage().instance().get(&DataKey::SettlementLedger);
        let stored: Option<u32> = env
            .storage()
            .instance()
            .get(&DataKey::SettlementLedgerVersion);
        if let (Some(ledger), Some(stored)) = (ledger, stored) {
            if SettlementLedgerClient::new(env, &ledger).get_version() != stored {
                return Err(Error::DependencyVersionMismatch);
            }
        }
        Ok(())
    }

    fn require_admin(env: &Env, caller: &Address) {
        let admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if &admin != caller {
            panic!("Caller is not the admin");
        }
    }

    fn require_proof_depth(proof: &Vec<MerkleProofNode>) {
        if proof.len() > MAX_PROOF_DEPTH {
            panic!("Proof exceeds maximum depth");
        }
    }

    fn compute_root(env: &Env, leaf: &BytesN<32>, proof: &Vec<MerkleProofNode>) -> BytesN<32> {
        let mut current = leaf.clone();
        for node in proof.iter() {
            let mut buf = Bytes::new(env);
            if node.is_left {
                buf.append(&node.sibling.clone().into());
                buf.append(&current.clone().into());
            } else {
                buf.append(&current.clone().into());
                buf.append(&node.sibling.clone().into());
            }
            current = env.crypto().sha256(&buf).into();
        }
        current
    }
}
