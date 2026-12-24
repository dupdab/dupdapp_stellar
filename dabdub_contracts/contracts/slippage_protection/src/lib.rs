#![no_std]

mod test;

use soroban_sdk::{contract, contracterror, contractimpl, contracttype, Address, Env, Vec};

const DEFAULT_MAX_SLIPPAGE_BPS: u32 = 100; // 1%
const MIN_TWAP_WINDOW: u32 = 12; // ledgers (~1 minute at 5s/ledger)
const DEFAULT_TWAP_WINDOW: u32 = 12; // ledgers
const MAX_TWAP_WINDOW: u32 = 1_000; // ledgers

#[contracterror]
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    SlippageTooLow = 1,
    TwapWindowTooShort = 2,
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    MaxSlippageBps,
    PairMaxSlippageBps(Address, Address),
    TwapWindow,
    PriceSample(Address, Address),
}

#[contracttype]
#[derive(Clone)]
pub struct PriceSample {
    pub price: i128,
    pub ledger: u32,
}

#[contracttype]
struct SlippageExceededEvent {
    expected: i128,
    actual: i128,
    max_bps: u32,
}

#[contracttype]
struct SlippageNearLimitEvent {
    actual_slippage_bps: u32,
    limit_bps: u32,
}

#[contracttype]
struct MaxSlippageUpdatedEvent {
    old_bps: u32,
    new_bps: u32,
}

#[contracttype]
struct PairMaxSlippageUpdatedEvent {
    asset_a: Address,
    asset_b: Address,
    old_bps: u32,
    new_bps: u32,
}

#[contracttype]
struct TwapWindowUpdatedEvent {
    old_window: u32,
    new_window: u32,
}

#[contracttype]
#[derive(Clone)]
pub struct SlippageConfig {
    pub max_slippage_bps: u32,
    pub twap_window: u32,
}

#[contracttype]
struct SlippageConfigUpdatedEvent {
    old_config: SlippageConfig,
    new_config: SlippageConfig,
    updated_by: Address,
    updated_at: u32,
}

#[contracttype]
struct ConfigQueriedEvent {
    caller: Address,
    config_key: Symbol,
}

#[contract]
pub struct SlippageProtectionContract;

#[contractimpl]
impl SlippageProtectionContract {
    pub fn __constructor(env: Env, admin: soroban_sdk::Address) {
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage()
            .instance()
            .set(&DataKey::MaxSlippageBps, &DEFAULT_MAX_SLIPPAGE_BPS);
        env.storage()
            .instance()
            .set(&DataKey::TwapWindow, &DEFAULT_TWAP_WINDOW);
    }

    /// Reverts if the actual rate deviates from expected by more than max_slippage_bps.
    /// expected and actual are prices in the same unit (e.g. stroops per USDC).
    pub fn check_slippage(env: Env, expected: i128, actual: i128) {
        let max_bps = Self::global_max_slippage(&env);
        Self::assert_within_tolerance(&env, expected, actual, max_bps);
    }

    /// Slippage check that accounts for a platform fee taken from the
    /// converted output. `actual` is the gross (pre-fee) rate; the fee is
    /// deducted to obtain the net rate, and slippage is measured on that net
    /// amount. A fee therefore never counts towards the slippage budget.
    pub fn check_slippage_with_fee(
        env: Env,
        expected: i128,
        actual: i128,
        fee_bps: u32,
    ) {
        if fee_bps > 10_000 {
            panic!("fee_bps must be <= 10000");
        }
        let max_bps = Self::global_max_slippage(&env);
        let net_actual = Self::net_after_fee(actual, fee_bps);
        Self::assert_within_tolerance(&env, expected, net_actual, max_bps);
    }

    /// Same as `check_slippage_with_fee`, but uses the per-pair override for
    /// (asset_a, asset_b) when one has been set, falling back to the global
    /// `MaxSlippageBps` otherwise.
    pub fn check_slippage_for_pair_with_fee(
        env: Env,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
        expected: i128,
        actual: i128,
        fee_bps: u32,
    ) {
        if fee_bps > 10_000 {
            panic!("fee_bps must be <= 10000");
        }
        let max_bps = Self::pair_max_slippage(&env, &asset_a, &asset_b);
        let net_actual = Self::net_after_fee(actual, fee_bps);
        Self::assert_within_tolerance(&env, expected, net_actual, max_bps);
    }

    /// Same as `check_slippage`, but uses the per-pair override for
    /// (asset_a, asset_b) when one has been set, falling back to the
    /// global `MaxSlippageBps` otherwise.
    pub fn check_slippage_for_pair(
        env: Env,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
        expected: i128,
        actual: i128,
    ) {
        let max_bps = Self::pair_max_slippage(&env, &asset_a, &asset_b);
        Self::assert_within_tolerance(&env, expected, actual, max_bps);
    }

    /// Records a price sample for (asset_a, asset_b) at the current ledger.
    /// Samples older than the TWAP window are pruned. Used to build the TWAP
    /// that slippage checks are validated against, so a single-transaction
    /// (flash-loan) spot manipulation cannot move the reference price.
    pub fn record_price(
        env: Env,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
        price: i128,
    ) {
        if price <= 0 {
            panic!("price must be > 0");
        }
        let now = env.ledger().sequence();
        let window = Self::twap_window(&env);
        let key = DataKey::PriceSample(asset_a.clone(), asset_b.clone());
        let mut samples: Vec<PriceSample> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(&env));

        // Prune samples that fall outside the TWAP window.
        let mut pruned: Vec<PriceSample> = Vec::new(&env);
        for s in samples.iter() {
            if now.saturating_sub(s.ledger) <= window {
                pruned.push_back(s);
            }
        }
        pruned.push_back(PriceSample { price, ledger: now });
        env.storage().persistent().set(&key, &pruned);
    }

    /// Returns the time-weighted average price for (asset_a, asset_b) over
    /// the configured TWAP window. Panics if no samples are available.
    pub fn get_twap(
        env: Env,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
    ) -> i128 {
        Self::twap(&env, &asset_a, &asset_b)
    }

    /// Slippage check that validates `actual` against the TWAP reference
    /// price for the pair rather than the current spot price. This is the
    /// flash-loan-resistant variant: a spot price moved within a single
    /// transaction does not affect the TWAP reference.
    pub fn check_slippage_twap(
        env: Env,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
        actual: i128,
    ) {
        let max_bps = Self::pair_max_slippage(&env, &asset_a, &asset_b);
        let twap = Self::twap(&env, &asset_a, &asset_b);
        Self::assert_within_tolerance(&env, twap, actual, max_bps);
    }

    /// Admin: update the maximum allowed slippage in basis points.
    pub fn set_max_slippage(
        env: Env,
        caller: soroban_sdk::Address,
        bps: u32,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if bps < MIN_SLIPPAGE_BPS {
            return Err(Error::SlippageTooLow);
        }
        if bps > 10_000 {
            panic!("bps must be <= 10000");
        }

        let old_bps = Self::global_max_slippage(&env);
        let old_config = Self::config(&env);
        env.storage().instance().set(&DataKey::MaxSlippageBps, &bps);

        env.events().publish(
            ("SLIPPAGE_PROTECTION", "max_slippage_set"),
            MaxSlippageUpdatedEvent {
                old_bps,
                new_bps: bps,
            },
        );
        Self::emit_config_updated(&env, old_config, &caller);
        Ok(())
    }

    /// Admin: set a per-pair override for the maximum allowed slippage in
    /// basis points. The pair is unordered from the caller's perspective;
    /// lookups are keyed on the exact (asset_a, asset_b) order passed in.
    pub fn set_pair_max_slippage(
        env: Env,
        caller: soroban_sdk::Address,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
        bps: u32,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if bps < MIN_SLIPPAGE_BPS {
            return Err(Error::SlippageTooLow);
        }
        if bps > 10_000 {
            panic!("bps must be <= 10000");
        }

        let old_bps = Self::pair_max_slippage(&env, &asset_a, &asset_b);
        env.storage().instance().set(
            &DataKey::PairMaxSlippageBps(asset_a.clone(), asset_b.clone()),
            &bps,
        );

        env.events().publish(
            ("SLIPPAGE_PROTECTION", "pair_max_slippage_set"),
            PairMaxSlippageUpdatedEvent {
                asset_a,
                asset_b,
                old_bps,
                new_bps: bps,
            },
        );
        Ok(())
    }

    /// Admin: set the TWAP window (in ledgers) used for slippage reference
    /// prices. Must be between MIN_TWAP_WINDOW and MAX_TWAP_WINDOW ledgers.
    /// A window shorter than MIN_TWAP_WINDOW degenerates to a spot price and
    /// is rejected with `Error::TwapWindowTooShort`.
    pub fn set_twap_window(
        env: Env,
        caller: soroban_sdk::Address,
        window: u32,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if window < MIN_TWAP_WINDOW {
            return Err(Error::TwapWindowTooShort);
        }
        if window > MAX_TWAP_WINDOW {
            panic!("window out of bounds");
        }

        let old_window = Self::twap_window(&env);
        let old_config = Self::config(&env);
        env.storage().instance().set(&DataKey::TwapWindow, &window);

        env.events().publish(
            ("SLIPPAGE_PROTECTION", "twap_window_set"),
            TwapWindowUpdatedEvent {
                old_window,
                new_window: window,
            },
        );
        Self::emit_config_updated(&env, old_config, &caller);
        Ok(())
    }

    /// Admin: returns the global max slippage (bps). Emits a `ConfigQueried`
    /// event so reads of slippage configuration can be audited.
    pub fn get_max_slippage(env: Env, caller: soroban_sdk::Address) -> u32 {
        Self::require_admin_read(&env, &caller, "max_slippage_bps");
        Self::global_max_slippage(&env)
    }

    /// Admin: returns the effective max slippage (bps) for the given pair: the
    /// per-pair override if one exists, otherwise the global default.
    /// Emits a `ConfigQueried` event.
    pub fn get_pair_max_slippage(
        env: Env,
        caller: soroban_sdk::Address,
        asset_a: soroban_sdk::Address,
        asset_b: soroban_sdk::Address,
    ) -> u32 {
        Self::require_admin_read(&env, &caller, "pair_max_slippage_bps");
        Self::pair_max_slippage(&env, &asset_a, &asset_b)
    }

    /// Admin: returns the TWAP window (ledgers). Emits a `ConfigQueried` event.
    pub fn get_twap_window(env: Env, caller: soroban_sdk::Address) -> u32 {
        Self::require_admin_read(&env, &caller, "twap_window");
        Self::twap_window(&env)
    }

    pub fn get_admin(env: Env) -> soroban_sdk::Address {
        env.storage().instance().get(&DataKey::Admin).unwrap()
    }

    fn require_admin(env: &Env, caller: &soroban_sdk::Address) {
        let admin: soroban_sdk::Address = env.storage().instance().get(&DataKey::Admin).unwrap();
        if caller != &admin {
            panic!("Not admin");
        }
    }

    /// Authenticates an admin read of slippage config and emits a
    /// `ConfigQueried` event naming the caller and the key that was read.
    fn require_admin_read(env: &Env, caller: &soroban_sdk::Address, config_key: &str) {
        caller.require_auth();
        Self::require_admin(env, caller);
        env.events().publish(
            ("SLIPPAGE_PROTECTION", "config_queried"),
            ConfigQueriedEvent {
                caller: caller.clone(),
                config_key: Symbol::new(env, config_key),
            },
        );
    }

    fn global_max_slippage(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxSlippageBps)
            .unwrap_or(DEFAULT_MAX_SLIPPAGE_BPS)
    }

    fn twap_window(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::TwapWindow)
            .unwrap_or(DEFAULT_TWAP_WINDOW)
    }

    fn config(env: &Env) -> SlippageConfig {
        SlippageConfig {
            max_slippage_bps: Self::global_max_slippage(env),
            twap_window: Self::twap_window(env),
        }
    }

    fn emit_config_updated(env: &Env, old_config: SlippageConfig, updated_by: &Address) {
        env.events().publish(
            ("SLIPPAGE_PROTECTION", "slippage_config_updated"),
            SlippageConfigUpdatedEvent {
                old_config,
                new_config: Self::config(env),
                updated_by: updated_by.clone(),
                updated_at: env.ledger().sequence(),
            },
        );
    }

    /// Computes the time-weighted average price over the configured window.
    /// Each sample is weighted by the number of ledgers it was in effect
    /// (until the next sample, or until `now` for the latest sample).
    fn twap(env: &Env, asset_a: &Address, asset_b: &Address) -> i128 {
        let now = env.ledger().sequence();
        let window = Self::twap_window(env);
        let key = DataKey::PriceSample(asset_a.clone(), asset_b.clone());
        let samples: Vec<PriceSample> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));

        let mut weighted_sum: i128 = 0;
        let mut total_weight: i128 = 0;
        let len = samples.len();
        for i in 0..len {
            let s = samples.get(i).unwrap();
            if now.saturating_sub(s.ledger) > window {
                continue;
            }
            let next_ledger = if i + 1 < len {
                samples.get(i + 1).unwrap().ledger
            } else {
                now
            };
            let weight = next_ledger.saturating_sub(s.ledger) as i128;
            if weight <= 0 {
                continue;
            }
            weighted_sum = weighted_sum
                .checked_add(s.price.checked_mul(weight).expect("overflow"))
                .expect("overflow");
            total_weight = total_weight.checked_add(weight).expect("overflow");
        }

        if total_weight == 0 {
            panic!("no price samples");
        }
        weighted_sum / total_weight
    }

    /// Resolves the effective max slippage for a pair: the per-pair
    /// override when present, otherwise the global default.
    fn pair_max_slippage(env: &Env, asset_a: &Address, asset_b: &Address) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::PairMaxSlippageBps(
                asset_a.clone(),
                asset_b.clone(),
            ))
            .unwrap_or_else(|| Self::global_max_slippage(env))
    }

    /// Deducts `fee_bps` basis points from `amount`, returning the net amount.
    fn net_after_fee(amount: i128, fee_bps: u32) -> i128 {
        if amount <= 0 {
            panic!("actual must be > 0");
        }
        let fee = amount
            .checked_mul(fee_bps as i128)
            .expect("overflow")
            .checked_div(10_000)
            .expect("div by zero");
        amount.checked_sub(fee).expect("overflow")
    }

    fn assert_within_tolerance(env: &Env, expected: i128, actual: i128, max_bps: u32) {
        if expected <= 0 {
            panic!("expected must be > 0");
        }

        // deviation_bps = abs(expected - actual) * 10_000 / expected
        let diff = if actual >= expected {
            actual - expected
        } else {
            expected - actual
        };

        let deviation_bps_i128 = diff
            .checked_mul(10_000)
            .expect("overflow")
            .checked_add(expected - 1)
            .expect("overflow")
            .checked_div(expected)
            .expect("div by zero");

        // Saturate instead of truncating-casting: an i128 deviation that
        // overflows u32 is always far beyond any sane max_bps, so clamping
        // to u32::MAX preserves the "reject extreme deviation" behavior
        // instead of silently wrapping into a small, passable value.
        let deviation_bps: u32 = deviation_bps_i128.try_into().unwrap_or(u32::MAX);

        if deviation_bps > max_bps {
            env.events().publish(
                ("SLIPPAGE", "exceeded"),
                SlippageExceededEvent {
                    expected,
                    actual,
                    max_bps,
                },
            );
            panic!("SlippageExceeded");
        }

        // Near-miss: passed, but deviation is above 80% of the limit.
        // Computed in u64 so `deviation_bps * 100` cannot overflow.
        if (deviation_bps as u64) * 100 > (max_bps as u64) * 80 {
            env.events().publish(
                ("SLIPPAGE", "near_limit"),
                SlippageNearLimitEvent {
                    actual_slippage_bps: deviation_bps,
                    limit_bps: max_bps,
                },
            );
        }
    }
}
