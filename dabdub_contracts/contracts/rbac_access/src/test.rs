#![cfg(test)]

use super::*;
use soroban_sdk::{testutils::Address as _, Address, Env};

#[test]
fn revoke_role_returns_role_not_found_for_account_without_role() {
    let env = Env::default();
    env.mock_all_auths();

    let super_admin = Address::generate(&env);
    let stranger = Address::generate(&env);

    let contract_id = env.register(RbacAccessContract, (&super_admin,));
    let client = RbacAccessContractClient::new(&env, &contract_id);

    assert_eq!(
        client.revoke_role(&super_admin, &stranger),
        Err(Error::RoleNotFound)
    );
}
