#![cfg(test)]

use crate::{Error, FeeCalculatorContract, FeeCalculatorContractClient, FeeTier};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    vec, Address, Env,
};

fn setup_env() -> (
    Env,
    FeeCalculatorContractClient<'static>,
    Address,
    Address,
    Address,
) {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let merchant = Address::generate(&env);
    let settlement_caller = Address::generate(&env);
    let tiers = vec![
        &env,
        FeeTier {
            threshold_usdc: 0,
            fee_bps: 150,
        },
        FeeTier {
            threshold_usdc: 1_000,
            fee_bps: 120,
        },
        FeeTier {
            threshold_usdc: 10_000,
            fee_bps: 100,
        },
    ];

    let contract_id = env.register(FeeCalculatorContract, (&admin, tiers, &10u32));
    let client = FeeCalculatorContractClient::new(&env, &contract_id);
    client.set_settlement_caller(&admin, &settlement_caller);

    (env, client, admin, merchant, settlement_caller)
}

#[test]
fn test_fee_rate_drops_when_volume_crosses_tier_threshold() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    let (_, _, bps_before) = client.calculate_fee(&settlement_caller, &merchant, &900);
    assert_eq!(bps_before, 150);

    let (_, _, bps_after) = client.calculate_fee(&settlement_caller, &merchant, &100);
    assert_eq!(bps_after, 120);
}

#[test]
fn test_highest_tier_applies_at_exact_boundary() {
    let (env, client, _admin, merchant, settlement_caller) = setup_env();

    client.calculate_fee(&settlement_caller, &merchant, &2_000);
    let (_, _, bps_before_reset) = client.calculate_fee(&settlement_caller, &merchant, &1);
    assert_eq!(bps_before_reset, 120);
    assert_eq!(client.get_merchant_volume(&merchant), 2_001);

    env.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60 + 1);
    assert_eq!(client.get_merchant_volume(&merchant), 0);
}

#[test]
fn test_volume_resets_after_30_days_by_timestamp() {
    let (env, client, _admin, merchant, settlement_caller) = setup_env();

    client.calculate_fee(&settlement_caller, &merchant, &2_000);
    env.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60 + 1);
    let (_, _, bps_after_reset) = client.calculate_fee(&settlement_caller, &merchant, &100);
    assert_eq!(bps_after_reset, 150);
    assert_eq!(client.get_merchant_volume(&merchant), 100);
}

#[test]
fn test_admin_can_update_fee_tiers() {
    let (env, client, admin, _merchant, _settlement_caller) = setup_env();

    let new_tiers = vec![
        &env,
        FeeTier {
            threshold_usdc: 0,
            fee_bps: 200,
        },
        FeeTier {
            threshold_usdc: 5_000,
            fee_bps: 80,
        },
    ];

    client.set_fee_tiers(&admin, &new_tiers);
    assert_eq!(client.get_fee_tiers(), new_tiers);
}

#[test]
fn test_fee_config_updated_event_emitted_on_tier_update() {
    use soroban_sdk::testutils::Events as _;
    use soroban_sdk::{symbol_short, IntoVal, TryFromVal};

    let (env, client, admin, _merchant, _settlement_caller) = setup_env();
    let old_tiers = client.get_fee_tiers();

    let new_tiers = vec![
        &env,
        FeeTier {
            threshold_usdc: 0,
            fee_bps: 200,
        },
        FeeTier {
            threshold_usdc: 5_000,
            fee_bps: 80,
        },
    ];

    env.ledger().with_mut(|li| li.timestamp = 1_700_000_000);
    client.set_fee_tiers(&admin, &new_tiers);

    let events = env.events().all();
    let (_, topics, data) = events.last().unwrap();
    assert_eq!(
        topics,
        (symbol_short!("FEE"), symbol_short!("config_updated")).into_val(&env)
    );

    let payload = crate::FeeConfigUpdated::try_from_val(&env, &data).unwrap();
    assert_eq!(payload.old_tiers, old_tiers);
    assert_eq!(payload.new_tiers, new_tiers);
    assert_eq!(payload.updated_by, admin);
    assert_eq!(payload.updated_at, 1_700_000_000);
}

#[test]
fn test_reverse_ordered_tiers_are_sorted_and_applied() {
    let (env, client, admin, merchant, settlement_caller) = setup_env();

    let reverse_tiers = vec![
        &env,
        FeeTier {
            threshold_usdc: 10_000,
            fee_bps: 100,
        },
        FeeTier {
            threshold_usdc: 1_000,
            fee_bps: 120,
        },
        FeeTier {
            threshold_usdc: 0,
            fee_bps: 150,
        },
    ];

    client.set_fee_tiers(&admin, &reverse_tiers);

    let stored = client.get_fee_tiers();
    assert_eq!(stored.get(0).unwrap().threshold_usdc, 0);
    assert_eq!(stored.get(1).unwrap().threshold_usdc, 1_000);
    assert_eq!(stored.get(2).unwrap().threshold_usdc, 10_000);

    let (_, _, bps_low) = client.calculate_fee(&settlement_caller, &merchant, &900);
    assert_eq!(bps_low, 150);

    let (_, _, bps_mid) = client.calculate_fee(&settlement_caller, &merchant, &200);
    assert_eq!(bps_mid, 120);
}

#[test]
fn test_admin_can_set_min_fee() {
    let (_env, client, admin, _merchant, _settlement_caller) = setup_env();

    client.set_min_fee(&admin, &5);
    assert_eq!(client.get_min_fee(), 5);
}

#[test]
fn test_zero_bps_tier_still_charges_minimum_floor() {
    let (env, client, admin, merchant, settlement_caller) = setup_env();

    let zero_tiers = vec![
        &env,
        FeeTier {
            threshold_usdc: 0,
            fee_bps: 0,
        },
    ];
    client.set_fee_tiers(&admin, &zero_tiers);

    assert_eq!(client.get_min_fee(), 10);

    let amount: i128 = 10_000;
    let (fee, net, bps) = client.calculate_fee(&settlement_caller, &merchant, &amount);
    assert_eq!(bps, 10);
    assert_eq!(fee, amount * 10 / 10_000);
    assert_eq!(net, amount - fee);
    assert!(fee > 0);
}

#[test]
fn test_zero_amount_returns_invalid_amount() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    let result = client.try_calculate_fee(&settlement_caller, &merchant, &0);
    assert_eq!(result, Err(Ok(Error::InvalidAmount)));
}

#[test]
fn test_negative_amount_returns_invalid_amount() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    let result = client.try_calculate_fee(&settlement_caller, &merchant, &-1);
    assert_eq!(result, Err(Ok(Error::InvalidAmount)));
}

#[test]
fn test_one_stroop_returns_minimum_fee() {
    let (_env, client, admin, merchant, settlement_caller) = setup_env();

    client.set_min_fee(&admin, &10);
    let (fee, net, bps) = client.calculate_fee(&settlement_caller, &merchant, &1);
    assert_eq!(bps, 150);
    assert_eq!(fee, 10);
    assert_eq!(net, 0);
}

#[test]
#[should_panic(expected = "Not authorized")]
fn test_unauthorized_caller_cannot_calculate_fee() {
    let (env, client, _admin, merchant, _settlement_caller) = setup_env();
    let attacker = Address::generate(&env);

    client.calculate_fee(&attacker, &merchant, &1_000);
}

/// Helper: assert fee + net == amount and fee matches the expected bps math
/// with no precision loss for the given amount (already scaled to the token's
/// smallest unit).
fn assert_fee_no_precision_loss(
    client: &FeeCalculatorContractClient,
    settlement_caller: &Address,
    merchant: &Address,
    amount: i128,
    expected_bps: u32,
) {
    let (fee, net, bps) = client.calculate_fee(settlement_caller, merchant, &amount);
    assert_eq!(bps, expected_bps);
    // Exact integer math: fee is floor(amount * bps / 10_000).
    let expected_fee = amount * (expected_bps as i128) / 10_000;
    assert_eq!(fee, expected_fee, "fee mismatch for amount {amount}");
    // No value is created or destroyed.
    assert_eq!(fee + net, amount, "fee + net must equal amount");
    assert!(fee >= 0);
    assert!(net >= 0);
}

#[test]
fn test_fee_calculation_six_decimal_token() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    // 6-decimal token: 1 unit = 1_000_000 smallest units.
    // 100 tokens at the base 150 bps tier.
    let amount: i128 = 100 * 1_000_000;
    assert_fee_no_precision_loss(&client, &settlement_caller, &merchant, amount, 150);

    // A tiny amount that would round to zero fee at 150 bps.
    let tiny: i128 = 66; // 66 * 150 / 10_000 = 0 (floor)
    assert_fee_no_precision_loss(&client, &settlement_caller, &merchant, tiny, 150);
}

#[test]
fn test_fee_calculation_seven_decimal_token_usdc() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    // USDC on Stellar has 7 decimals: 1 unit = 10_000_000 smallest units.
    // 100 USDC at the base 150 bps tier.
    let amount: i128 = 100 * 10_000_000;
    assert_fee_no_precision_loss(&client, &settlement_caller, &merchant, amount, 150);

    // 1 USDC (10_000_000 stroops) at 150 bps = 150_000 stroops exactly.
    let one_usdc: i128 = 10_000_000;
    let (fee, net, bps) = client.calculate_fee(&settlement_caller, &merchant, &one_usdc);
    assert_eq!(bps, 150);
    assert_eq!(fee, 150_000);
    assert_eq!(net, one_usdc - 150_000);
    assert_eq!(fee + net, one_usdc);
}

#[test]
fn test_fee_calculation_zero_decimal_token() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    // 0-decimal token: 1 unit = 1 smallest unit. Amounts are whole units.
    let amount: i128 = 1_000;
    assert_fee_no_precision_loss(&client, &settlement_caller, &merchant, amount, 150);

    // Smallest possible non-zero amount: 1 unit at 150 bps floors to 0 fee.
    let one: i128 = 1;
    let (fee, net, bps) = client.calculate_fee(&settlement_caller, &merchant, &one);
    assert_eq!(bps, 150);
    assert_eq!(fee, 0);
    assert_eq!(net, 1);
    assert_eq!(fee + net, one);
}

#[test]
fn test_fee_calculation_no_precision_loss_across_decimals() {
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    // Same nominal amount expressed in each token's smallest unit.
    // 0-decimal: 1_000 units; 6-decimal: 1_000 * 10^6; 7-decimal: 1_000 * 10^7.
    let amounts: [i128; 3] = [1_000, 1_000 * 1_000_000, 1_000 * 10_000_000];

    for amount in amounts.iter() {
        assert_fee_no_precision_loss(&client, &settlement_caller, &merchant, *amount, 150);
    }
}

#[test]
fn test_fee_rounds_up_to_favor_platform() {
    // 100 USDC at 1.5% (150 bps) = 1.5 USDC, which must round UP to 2 USDC.
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    let (fee, net, bps) = client.calculate_fee(&settlement_caller, &merchant, &100);
    assert_eq!(bps, 150);
    assert_eq!(fee, 2);
    assert_eq!(net, 98);
}

#[test]
fn test_fee_ceiling_never_rounds_fractional_cent_down() {
    // 1 USDC at 150 bps = 0.015 USDC -> rounds up to 1 (never 0).
    let (_env, client, _admin, merchant, settlement_caller) = setup_env();

    let (fee, _net, _bps) = client.calculate_fee(&settlement_caller, &merchant, &1);
    assert_eq!(fee, 1);
}

// ── Minimum fee in stroops (issue #1509) ────────────────────────────────────

#[test]
fn test_min_fee_stroops_defaults_to_zero() {
    let (_env, client, _admin, _merchant, _settlement_caller) = setup_env();
    assert_eq!(client.get_min_fee_stroops(), 0);
}

#[test]
fn test_admin_can_set_min_fee_stroops() {
    let (_env, client, admin, _merchant, _settlement_caller) = setup_env();

    client.set_min_fee_stroops(&admin, &500);
    assert_eq!(client.get_min_fee_stroops(), 500);
}

#[test]
#[should_panic(expected = "Not admin")]
fn test_non_admin_cannot_set_min_fee_stroops() {
    let (env, client, _admin, _merchant, _settlement_caller) = setup_env();
    let random = Address::generate(&env);

    client.set_min_fee_stroops(&random, &500);
}

#[test]
fn test_fee_is_max_of_percentage_and_min_fee_stroops() {
    let (_env, client, admin, merchant, settlement_caller) = setup_env();

    // 100 at 150 bps rounds up to 2, which is below the 10-stroop minimum.
    client.set_min_fee_stroops(&admin, &10);
    let (fee, net, bps) = client.calculate_fee(&settlement_caller, &merchant, &100);
    assert_eq!(bps, 150);
    assert_eq!(fee, 10);
    assert_eq!(net, 90);
}

#[test]
fn test_payment_below_minimum_threshold_uses_min_fee_stroops() {
    let (_env, client, admin, merchant, settlement_caller) = setup_env();

    // A tiny payment whose percentage fee is sub-cent must still charge the
    // configured minimum (issue #1509 acceptance criterion).
    client.set_min_fee_stroops(&admin, &10);
    let (fee, _net, _bps) = client.calculate_fee(&settlement_caller, &merchant, &100);
    assert_eq!(fee, 10);
}

#[test]
fn test_min_fee_stroops_never_exceeds_payment() {
    let (_env, client, admin, merchant, settlement_caller) = setup_env();

    // A minimum larger than the payment is capped at the payment so `net`
    // never underflows.
    client.set_min_fee_stroops(&admin, &1_000);
    let (fee, net, _bps) = client.calculate_fee(&settlement_caller, &merchant, &5);
    assert_eq!(fee, 5);
    assert_eq!(net, 0);
}
