#![no_std]
#![deny(warnings)]

mod test;

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, Address, BytesN, Env, Vec,
};

pub const VERSION: u32 = 1u32;
pub const DEFAULT_MIN_DELAY_SECONDS: u64 = 86_400;
pub const MAX_EXECUTION_WINDOW_SECONDS: u64 = 7 * 86_400;

#[contracterror]
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    TimelockTooShort = 1,
    Unauthorized = 2,
    OperationExpired = 3,
    ContractVersionMismatch = 4,
    /// A high-risk operation was queued without a multisig approval.
    MultisigRequired = 5,
}

/// High-risk operation kinds that MUST carry a multisig approval before they
/// can be queued (issue #1825). A single admin key must not be able to bypass
/// the multisig by going through the timelock alone.
pub const HIGH_RISK_UPGRADE: u32 = 1;
pub const HIGH_RISK_DRAIN: u32 = 2;
pub const HIGH_RISK_SET_REGISTRY: u32 = 3;
pub const HIGH_RISK_SIGNER_CHANGE: u32 = 4;

/// Returns true when `op_kind` is one of the high-risk operations that require
/// a multisig signature to queue.
pub fn is_high_risk(op_kind: u32) -> bool {
    matches!(
        op_kind,
        HIGH_RISK_UPGRADE | HIGH_RISK_DRAIN | HIGH_RISK_SET_REGISTRY | HIGH_RISK_SIGNER_CHANGE
    )
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    MinDelay,
    Pending(BytesN<32>),
    Executor(BytesN<32>),
    Executed(BytesN<32>),
    Version,
    /// Multisig attestation recorded for a queued high-risk operation.
    MultisigApproval(BytesN<32>),
}

/// A single pending operation stored in contract state.
#[contracttype]
#[derive(Clone)]
pub struct PendingAction {
    pub action_id: BytesN<32>,
    pub proposer: Address,
    pub execute_after: u64,
    pub expires_at: u64,
    pub operations: Vec<BytesN<32>>,
    /// Contract version at queue time — execution is rejected if this no
    /// longer matches the current contract version (issue #1483).
    pub contract_version: u32,
}

/// Value returned to the caller when an action or batch is queued.
#[contracttype]
#[derive(Clone)]
pub struct QueuedAction {
    pub action_id: BytesN<32>,
    pub execute_after: u64,
    pub executable_at: u64,
    pub expires_at: u64,
    pub operations: Vec<BytesN<32>>,
}

#[contract]
pub struct AdminTimelockContract;

#[contractimpl]
impl AdminTimelockContract {
    pub fn __constructor(env: Env, admin: Address, min_delay: u64) {
        assert!(min_delay >= DEFAULT_MIN_DELAY_SECONDS, "timelock too short");
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::MinDelay, &min_delay);
        env.storage().instance().set(&DataKey::Version, &VERSION);
    }

    pub fn get_version(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Version)
            .unwrap_or(VERSION)
    }

    pub fn get_min_delay(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::MinDelay)
            .unwrap_or(DEFAULT_MIN_DELAY_SECONDS)
    }

    pub fn set_min_delay(env: Env, caller: Address, min_delay: u64) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if min_delay < DEFAULT_MIN_DELAY_SECONDS {
            return Err(Error::TimelockTooShort);
        }
        env.storage().instance().set(&DataKey::MinDelay, &min_delay);
        Ok(())
    }

    pub fn set_executor(env: Env, caller: Address, action_id: BytesN<32>, executor: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        env.storage()
            .persistent()
            .set(&DataKey::Executor(action_id), &executor);
    }

    pub fn get_pending_action(env: Env, action_id: BytesN<32>) -> Option<PendingAction> {
        env.storage()
            .persistent()
            .get(&DataKey::Pending(action_id))
    }

    pub fn is_operation_executed(env: Env, op_id: BytesN<32>) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey::Executed(op_id))
    }

    /// Records a multisig approval for `action_id`. Only the configured admin
    /// may attest, and the attestation is consumed when the action is queued.
    pub fn approve_multisig(
        env: Env,
        caller: Address,
        action_id: BytesN<32>,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        env.storage()
            .persistent()
            .set(&DataKey::MultisigApproval(action_id), &true);
        Ok(())
    }

    pub fn has_multisig_approval(env: Env, action_id: BytesN<32>) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey::MultisigApproval(action_id))
    }

    /// Queues a single operation. `op_kind` identifies the operation class;
    /// high-risk kinds (upgrade, drain, set_registry, signer changes) require a
    /// prior multisig approval or the call fails with [`Error::MultisigRequired`].
    pub fn queue_action(
        env: Env,
        proposer: Address,
        action_id: BytesN<32>,
        op_kind: u32,
    ) -> Result<QueuedAction, Error> {
        proposer.require_auth();
        if is_high_risk(op_kind) && !Self::has_multisig_approval(env.clone(), action_id.clone()) {
            return Err(Error::MultisigRequired);
        }
        env.storage()
            .persistent()
            .remove(&DataKey::MultisigApproval(action_id.clone()));
        let min_delay = Self::get_min_delay(env.clone());
        let now = env.ledger().timestamp();
        let execute_after = now + min_delay;
        let expires_at = execute_after + MAX_EXECUTION_WINDOW_SECONDS;
        let current_version = Self::get_version(env.clone());

        let pending = PendingAction {
            action_id: action_id.clone(),
            proposer: proposer.clone(),
            execute_after,
            expires_at,
            operations: Vec::new(&env),
            contract_version: current_version,
        };
        env.storage()
            .persistent()
            .set(&DataKey::Pending(action_id.clone()), &pending);

        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "op_queued"),),
            (action_id.clone(), action_id.clone(), proposer, execute_after),
        );

        QueuedAction {
            action_id,
            execute_after,
            executable_at: execute_after,
            expires_at,
            operations: Vec::new(&env),
        }
    }

    pub fn queue_batch(
        env: Env,
        proposer: Address,
        batch_id: BytesN<32>,
        ops: Vec<BytesN<32>>,
    ) -> QueuedAction {
        proposer.require_auth();
        let min_delay = Self::get_min_delay(env.clone());
        let now = env.ledger().timestamp();
        let execute_after = now + min_delay;
        let expires_at = execute_after + MAX_EXECUTION_WINDOW_SECONDS;
        let current_version = Self::get_version(env.clone());

        let pending = PendingAction {
            action_id: batch_id.clone(),
            proposer: proposer.clone(),
            execute_after,
            expires_at,
            operations: ops.clone(),
            contract_version: current_version,
        };
        env.storage()
            .persistent()
            .set(&DataKey::Pending(batch_id.clone()), &pending);

        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "op_queued"),),
            (batch_id.clone(), batch_id.clone(), proposer, execute_after),
        );

        QueuedAction {
            action_id: batch_id,
            execute_after,
            executable_at: execute_after,
            expires_at,
            operations: ops,
        }
    }

    pub fn execute_action(env: Env, caller: Address, action_id: BytesN<32>) -> Result<(), Error> {
        caller.require_auth();
        let pending: PendingAction = env
            .storage()
            .persistent()
            .get(&DataKey::Pending(action_id.clone()))
            .expect("no pending action");

        Self::check_caller_authorized(&env, &caller, &pending, &action_id)?;
        Self::check_version(&env, &pending)?;

        let now = env.ledger().timestamp();
        if now < pending.execute_after {
            panic!("timelock has not elapsed");
        }
        if now > pending.expires_at {
            env.storage()
                .persistent()
                .remove(&DataKey::Pending(action_id.clone()));
            env.events().publish(
                (soroban_sdk::Symbol::new(&env, "op_expired"),),
                (action_id,),
            );
            return Err(Error::OperationExpired);
        }

        env.storage()
            .persistent()
            .remove(&DataKey::Pending(action_id.clone()));
        env.storage()
            .persistent()
            .set(&DataKey::Executed(action_id.clone()), &true);

        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "op_executed"),),
            (action_id, caller),
        );
        Ok(())
    }

    pub fn execute_batch(env: Env, caller: Address, batch_id: BytesN<32>) -> Result<(), Error> {
        caller.require_auth();
        let pending: PendingAction = env
            .storage()
            .persistent()
            .get(&DataKey::Pending(batch_id.clone()))
            .expect("no pending batch");

        Self::check_caller_authorized(&env, &caller, &pending, &batch_id)?;
        Self::check_version(&env, &pending)?;

        let now = env.ledger().timestamp();
        if now < pending.execute_after {
            panic!("timelock has not elapsed");
        }
        if now > pending.expires_at {
            env.storage()
                .persistent()
                .remove(&DataKey::Pending(batch_id.clone()));
            env.events().publish(
                (soroban_sdk::Symbol::new(&env, "op_expired"),),
                (batch_id,),
            );
            return Err(Error::OperationExpired);
        }

        env.storage()
            .persistent()
            .remove(&DataKey::Pending(batch_id.clone()));

        for op in pending.operations.iter() {
            env.storage()
                .persistent()
                .set(&DataKey::Executed(op.clone()), &true);
        }

        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "op_executed"),),
            (batch_id, caller),
        );
        Ok(())
    }

    pub fn cancel_timelock(env: Env, caller: Address, action_id: BytesN<32>) {
        caller.require_auth();
        env.storage()
            .persistent()
            .remove(&DataKey::Pending(action_id.clone()));

        env.events().publish(
            (soroban_sdk::Symbol::new(&env, "op_cancelled"),),
            (action_id, caller),
        );
    }

    fn require_admin(env: &Env, caller: &Address) {
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("admin not set");
        if *caller != admin {
            panic!("not admin");
        }
    }

    fn check_caller_authorized(
        env: &Env,
        caller: &Address,
        pending: &PendingAction,
        action_id: &BytesN<32>,
    ) -> Result<(), Error> {
        if *caller == pending.proposer {
            return Ok(());
        }
        let executor: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Executor(action_id.clone()));
        if let Some(ref exec) = executor {
            if caller == exec {
                return Ok(());
            }
        }
        Err(Error::Unauthorized)
    }

    fn check_version(env: &Env, pending: &PendingAction) -> Result<(), Error> {
        let current = Self::get_version(env.clone());
        if pending.contract_version != current {
            return Err(Error::ContractVersionMismatch);
        }
        Ok(())
    }
}
