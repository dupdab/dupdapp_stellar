#![no_std]

mod test;

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, panic_with_error, Address, Env, Vec,
};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    InvalidAmount = 1,
}

/// Hard ceiling for a single-transaction fee amount in stroops.
/// Prevents an integer overflow in `amount * fee_bps` when both are large.
/// i128::MAX / BPS_DENOMINATOR(10_000) ≈ 1.7 × 10^34, well above any real
/// Stellar balance, but we cap earlier to keep math well within safe range.
const MAX_AMOUNT_FOR_FEE: i128 = i128::MAX / BPS_DENOMINATOR;

const LEDGERS_PER_30_DAYS: u32 = 172_800;
const WINDOW_SECONDS: u64 = 30 * 24 * 60 * 60;
const BPS_DENOMINATOR: i128 = 10_000;
const DEFAULT_MIN_FEE_BPS: u32 = 10;

/// Number of decimal places for the only denomination this contract accepts
/// (USDC on Stellar, issue #1770).
pub const USDC_DECIMALS: u32 = 7;

/// 1 USDC expressed in microUSDC (smallest unit, 7 decimals).
pub const ONE_USDC: i128 = 10_000_000;

/// Denomination accepted by `calculate_fee`. Amounts are always expressed in
/// microUSDC (7 decimals) so the fee percentage is never applied to raw
/// amounts of differing units (issue #1770).
#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Denomination {
    Usdc,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct FeeTier {
    pub threshold_usdc: i128,
    pub fee_bps: u32,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct MerchantVolume {
    pub window_start_timestamp: u64,
    pub volume_usdc: i128,
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    SettlementCaller,
    Admin,
    FeeTiers,
    /// Upper bound (bps) that calculate_fee will accept; set by admin (issue #1507).
    MaxFeeBps,
    MinFeeStroops,
    MinFeeBps,
    MerchantVolume(Address),
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct TierAppliedEvent {
    pub merchant: Address,
    pub volume_usdc: i128,
    pub fee_bps: u32,
    pub fee: i128,
    pub net: i128,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct FeeTiersUpdatedEvent {
    pub admin: Address,
    pub tiers: Vec<FeeTier>,
}

/// Emitted whenever the fee tier table is replaced (issue #1769).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct FeeConfigUpdated {
    pub old_tiers: Vec<FeeTier>,
    pub new_tiers: Vec<FeeTier>,
    pub updated_by: Address,
    pub updated_at: u64,
}

#[contract]
pub struct FeeCalculatorContract;

#[contractimpl]
impl FeeCalculatorContract {
    pub fn __constructor(env: Env, admin: Address, tiers: Vec<FeeTier>, min_fee_bps: u32) {
        let tiers = Self::sort_tiers(tiers);
        Self::validate_tiers(&tiers);
        if min_fee_bps > 10_000 {
            panic!("min_fee_bps must be <= 10000");
        }
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::FeeTiers, &tiers);
        env.storage()
            .instance()
            .set(&DataKey::MinFeeStroops, &0i128);
        env.storage()
            .instance()
            .set(&DataKey::MinFeeBps, &min_fee_bps);
    }

    pub fn set_fee_tiers(env: Env, caller: Address, tiers: Vec<FeeTier>) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        let tiers = Self::sort_tiers(tiers);
        Self::validate_tiers(&tiers);
        let old_tiers: Vec<FeeTier> = env
            .storage()
            .instance()
            .get(&DataKey::FeeTiers)
            .unwrap_or_else(|| Vec::new(&env));
        env.storage().instance().set(&DataKey::FeeTiers, &tiers);

        env.events().publish(
            ("FEE", "tiers_updated"),
            FeeTiersUpdatedEvent {
                admin: caller.clone(),
                tiers: tiers.clone(),
            },
        );

        env.events().publish(
            ("FEE", "config_updated"),
            FeeConfigUpdated {
                old_tiers,
                new_tiers: tiers,
                updated_by: caller,
                updated_at: env.ledger().timestamp(),
            },
        );
    }

    pub fn set_settlement_caller(env: Env, caller: Address, settlement_caller: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        env.storage()
            .instance()
            .set(&DataKey::SettlementCaller, &settlement_caller);
        env.events().publish(
            ("FEE", "settlement_caller_updated"),
            (settlement_caller,),
        );
    }

    pub fn get_settlement_caller(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::SettlementCaller)
    }

    /// Set the maximum fee rate (bps) that calculate_fee will accept (issue #1507).
    /// Any tier that produces a rate above this ceiling will be rejected at calculation time.
    pub fn set_max_fee_bps(env: Env, caller: Address, max_bps: u32) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if max_bps > 10_000 {
            panic!("max_fee_bps must be <= 10000");
        }
        env.storage().instance().set(&DataKey::MaxFeeBps, &max_bps);
    }

    pub fn get_max_fee_bps(env: Env) -> Option<u32> {
        env.storage().instance().get(&DataKey::MaxFeeBps)
    }

    pub fn set_min_fee(ctx: Env, caller: Address, min_fee_bps: u32) {
        Self::set_min_fee_bps(ctx, caller, min_fee_bps);
    }

    pub fn get_min_fee(env: Env) -> u32 {
        Self::get_min_fee_bps(env)
    }

    pub fn set_min_fee_stroops(env: Env, caller: Address, min_fee_stroops: i128) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if min_fee_stroops < 0 {
            panic!("min_fee_stroops must be >= 0");
        }
        env.storage()
            .instance()
            .set(&DataKey::MinFeeStroops, &min_fee_stroops);
        env.events()
            .publish(("FEE", "min_fee_stroops_updated"), (min_fee_stroops,));
    }

    pub fn get_min_fee_stroops(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::MinFeeStroops)
            .unwrap_or(0)
    }

    pub fn set_min_fee_bps(env: Env, caller: Address, min_fee_bps: u32) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if min_fee_bps > 10_000 {
            panic!("min_fee_bps must be <= 10000");
        }
        env.storage()
            .instance()
            .set(&DataKey::MinFeeBps, &min_fee_bps);
        env.events()
            .publish(("FEE", "min_fee_bps_updated"), (min_fee_bps,));
    }

    pub fn get_min_fee_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MinFeeBps)
            .unwrap_or(DEFAULT_MIN_FEE_BPS)
    }

    pub fn get_fee_tiers(env: Env) -> Vec<FeeTier> {
        env.storage()
            .instance()
            .get(&DataKey::FeeTiers)
            .expect("tiers not initialized")
    }

    /// Compute the fee for `amount`, which must be denominated in microUSDC
    /// (7 decimals). The denomination is explicit so callers cannot silently
    /// pass amounts in a different unit (issue #1770).
    pub fn calculate_fee(
        env: Env,
        caller: Address,
        merchant: Address,
        amount: i128,
        denomination: Denomination,
    ) -> (i128, i128, u32) {
        caller.require_auth();
        Self::require_authorized_caller(&env, &caller);

        match denomination {
            Denomination::Usdc => {}
        }

        if amount <= 0 {
            panic_with_error!(&env, Error::InvalidAmount);
        }
        // Guard against overflow in amount * fee_bps (issue #1508).
        if amount > MAX_AMOUNT_FOR_FEE {
            panic!("amount exceeds maximum allowed for fee computation");
        }

        let volume = Self::update_and_get_volume(&env, &merchant, amount);
        let min_fee_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MinFeeBps)
            .unwrap_or(DEFAULT_MIN_FEE_BPS);
        let mut fee_bps = Self::select_fee_bps(&env, volume).max(min_fee_bps);

        // Validate the selected rate against the configured ceiling (issue #1507).
        if let Some(max_bps) = env.storage().instance().get::<DataKey, u32>(&DataKey::MaxFeeBps) {
            if fee_bps > max_bps {
                panic!("selected fee_bps exceeds configured max_fee_bps");
            }
        }

        let mut fee = Self::bps_fee_ceil(amount, fee_bps);

        let min_fee_from_bps = amount
            .checked_mul(min_fee_bps as i128)
            .expect("overflow")
            .checked_div(BPS_DENOMINATOR)
            .expect("division failure");
        if fee < min_fee_from_bps {
            fee = min_fee_from_bps;
        }

        let min_fee_stroops: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MinFeeStroops)
            .unwrap_or(0);
        if fee < min_fee_stroops {
            fee = min_fee_stroops;
        }
        if fee > amount {
            fee = amount;
        }

        let net = amount.checked_sub(fee).expect("underflow");

        env.events().publish(
            ("FEE", "tier_applied"),
            TierAppliedEvent {
                merchant,
                volume_usdc: volume,
                fee_bps,
                fee,
                net,
            },
        );

        (fee, net, fee_bps)
    }

    /// Returns the merchant's current rolling volume for the last 30 days.
    pub fn get_merchant_volume(env: Env, merchant: Address) -> i128 {
        let current_timestamp = env.ledger().timestamp();
        let key = DataKey::MerchantVolume(merchant);
        let data = env
            .storage()
            .persistent()
            .get::<DataKey, MerchantVolume>(&key)
            .unwrap_or(MerchantVolume {
                window_start_timestamp: current_timestamp,
                volume_usdc: 0,
            });

        if current_timestamp
            .saturating_sub(data.window_start_timestamp)
            >= WINDOW_SECONDS
        {
            0
        } else {
            data.volume_usdc
        }
    }

    /// Pure percentage-fee computation: `ceil(amount * fee_bps / 10_000)`.
    ///
    /// Fee is rounded UP (ceiling) so the platform is always favoured and a
    /// fractional-cents fee is never rounded down to zero. For positive
    /// `numerator` and `BPS_DENOMINATOR`, ceil(a / b) == (a + b - 1) / b.
    /// Callers must ensure `amount <= MAX_AMOUNT_FOR_FEE` to avoid overflow.
    fn bps_fee_ceil(amount: i128, fee_bps: u32) -> i128 {
        amount
            .checked_mul(fee_bps as i128)
            .expect("overflow")
            .checked_add(BPS_DENOMINATOR - 1)
            .expect("overflow")
            .checked_div(BPS_DENOMINATOR)
            .expect("division failure")
    }

    fn require_admin(env: &Env, caller: &Address) {
        let admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if &admin != caller {
            panic!("Not admin");
        }
    }

    fn require_authorized_caller(env: &Env, caller: &Address) {
        let admin: Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if caller == &admin {
            return;
        }
        if let Some(settlement_caller) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::SettlementCaller)
        {
            if caller == &settlement_caller {
                return;
            }
        }
        panic!("Not authorized");
    }

    /// Returns the tiers ordered by ascending `threshold_usdc` (issue #1767).
    /// Insertion sort keeps the ordering deterministic and avoids extra deps.
    fn sort_tiers(tiers: Vec<FeeTier>) -> Vec<FeeTier> {
        let mut sorted: Vec<FeeTier> = Vec::new(tiers.env());
        for i in 0..tiers.len() {
            let tier = tiers.get(i).unwrap();
            let mut pos = sorted.len();
            for j in 0..sorted.len() {
                if tier.threshold_usdc < sorted.get(j).unwrap().threshold_usdc {
                    pos = j;
                    break;
                }
            }
            sorted.insert(pos, tier);
        }
        sorted
    }

    fn validate_tiers(tiers: &Vec<FeeTier>) {
        if tiers.len() == 0 {
            panic!("tiers must not be empty");
        }

        let mut prev_threshold = -1;
        let mut prev_bps = u32::MAX;

        for i in 0..tiers.len() {
            let tier = tiers.get(i).unwrap();
            if tier.threshold_usdc <= prev_threshold {
                panic!("tiers must be sorted by ascending threshold");
            }
            if tier.fee_bps > prev_bps {
                panic!("fee_bps must be non-increasing");
            }
            if tier.fee_bps > 10_000 {
                panic!("fee_bps must be <= 10000");
            }
            prev_threshold = tier.threshold_usdc;
            prev_bps = tier.fee_bps;
        }
    }

    fn select_fee_bps(env: &Env, volume: i128) -> u32 {
        let tiers: Vec<FeeTier> = env
            .storage()
            .instance()
            .get(&DataKey::FeeTiers)
            .expect("tiers not initialized");

        let mut selected = tiers.get(0).unwrap().fee_bps;
        for i in 0..tiers.len() {
            let tier = tiers.get(i).unwrap();
            if volume >= tier.threshold_usdc {
                selected = tier.fee_bps;
            } else {
                break;
            }
        }
        selected
    }

    fn update_and_get_volume(env: &Env, merchant: &Address, amount: i128) -> i128 {
        let current_timestamp = env.ledger().timestamp();
        let key = DataKey::MerchantVolume(merchant.clone());
        let mut data = env
            .storage()
            .persistent()
            .get::<DataKey, MerchantVolume>(&key)
            .unwrap_or(MerchantVolume {
                window_start_timestamp: current_timestamp,
                volume_usdc: 0,
            });

        if current_timestamp
            .saturating_sub(data.window_start_timestamp)
            >= WINDOW_SECONDS
        {
            data.window_start_timestamp = current_timestamp;
            data.volume_usdc = 0;
        }

        data.volume_usdc = data.volume_usdc.saturating_add(amount);
        env.storage().persistent().set(&key, &data);
        data.volume_usdc
    }
}
