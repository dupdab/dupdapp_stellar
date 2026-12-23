extern crate std;

use soroban_sdk::{testutils::Address as _, Address, Env, String};

use crate::{MerchantRegistryContract, MerchantRegistryContractClient};

fn setup(env: &Env) -> (MerchantRegistryContractClient<'_>, Address) {
    let admin = Address::generate(env);
    let contract_id = env.register(MerchantRegistryContract, (&admin,));
    (MerchantRegistryContractClient::new(env, &contract_id), admin)
}

fn register(env: &Env, client: &MerchantRegistryContractClient<'_>, admin: &Address) -> Address {
    let merchant = Address::generate(env);
    client.register_merchant(admin, &merchant, &String::from_str(env, "m"));
    merchant
}

#[test]
fn get_merchants_empty_registry() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, _admin) = setup(&env);

    let page = client.get_merchants(&0, &10);
    assert_eq!(page.total, 0);
    assert_eq!(page.merchants.len(), 0);
}

#[test]
fn get_merchants_pages_through_all_merchants() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, admin) = setup(&env);

    let mut expected = std::vec::Vec::new();
    for _ in 0..5 {
        expected.push(register(&env, &client, &admin));
    }

    let first = client.get_merchants(&0, &2);
    assert_eq!(first.total, 5);
    assert_eq!(first.merchants.len(), 2);
    assert_eq!(first.merchants.get(0).unwrap(), expected[0]);
    assert_eq!(first.merchants.get(1).unwrap(), expected[1]);

    let last = client.get_merchants(&4, &2);
    assert_eq!(last.total, 5);
    assert_eq!(last.merchants.len(), 1);
    assert_eq!(last.merchants.get(0).unwrap(), expected[4]);
}

#[test]
fn get_merchants_offset_past_end_returns_empty_page() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, admin) = setup(&env);

    register(&env, &client, &admin);
    register(&env, &client, &admin);

    let page = client.get_merchants(&10, &5);
    assert_eq!(page.total, 2);
    assert_eq!(page.merchants.len(), 0);
}

#[test]
fn get_merchants_zero_limit_returns_empty_page_with_total() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, admin) = setup(&env);

    register(&env, &client, &admin);

    let page = client.get_merchants(&0, &0);
    assert_eq!(page.total, 1);
    assert_eq!(page.merchants.len(), 0);
}

#[test]
fn get_merchants_caps_limit_at_max_page_limit() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, admin) = setup(&env);

    for _ in 0..105 {
        register(&env, &client, &admin);
    }

    let page = client.get_merchants(&0, &1000);
    assert_eq!(page.total, 105);
    assert_eq!(page.merchants.len(), 100);

    let tail = client.get_merchants(&100, &1000);
    assert_eq!(tail.total, 105);
    assert_eq!(tail.merchants.len(), 5);
}
