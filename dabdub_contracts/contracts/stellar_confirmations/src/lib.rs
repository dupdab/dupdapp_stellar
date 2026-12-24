#![no_std]

#[cfg(test)]
mod test;

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, panic_with_error, Address, BytesN, Env,
};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ContractError {
    NotAdmin = 1,
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    Confirmations(BytesN<32>),
}

/// Emitted on every successful confirmation so the backend can transition the payment to CONFIRMED
/// without polling contract state.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmationRecorded {
    pub tx_hash: BytesN<32>,
    pub payment_id: BytesN<32>,
    pub confirmed_at: u64,
}

#[contract]
pub struct StellarConfirmations;

#[contractimpl]
impl StellarConfirmations {
    pub fn __constructor(env: Env, admin: Address) {
        env.storage().instance().set(&DataKey::Admin, &admin);
    }

    /// Records one confirmation for `payment_id` backed by `tx_hash`, emits `ConfirmationRecorded`,
    /// and returns the new confirmation count.
    pub fn confirm_payment(
        env: Env,
        caller: Address,
        payment_id: BytesN<32>,
        tx_hash: BytesN<32>,
    ) -> u32 {
        caller.require_auth();
        let admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if caller != admin {
            panic_with_error!(&env, ContractError::NotAdmin);
        }

        let key = DataKey::Confirmations(payment_id.clone());
        let count: u32 = env.storage().persistent().get(&key).unwrap_or(0).saturating_add(1);
        env.storage().persistent().set(&key, &count);

        env.events().publish(
            ("STELLAR_CONFS", "confirmation_recorded"),
            ConfirmationRecorded {
                tx_hash,
                payment_id,
                confirmed_at: env.ledger().timestamp(),
            },
        );

        count
    }

    pub fn get_payment_confirmations(env: Env, payment_id: BytesN<32>) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Confirmations(payment_id))
            .unwrap_or(0)
    }
}
