#![no_std]

mod test;

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, Address, Env, Vec,
};

#[contracterror]
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Unauthorized = 1,
}

#[contracttype]
enum DataKey {
    Role(Address),
    SuperAdminCount,
    RoleCount(Address),
    Delegate(Address),
    /// Issue #1786: optional ledger at which an account's role expires.
    RoleExpiry(Address),
    /// Issue #1786: list of accounts holding an expiring role.
    ExpiringAccounts,
}

/// Issue #1786: an account whose role expires at a given ledger.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ExpiringRole {
    pub account: Address,
    pub role: Role,
    pub expires_at_ledger: u32,
}

// ── Role ────────────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    ReadOnly,
    ComplianceAdmin,
    OperationsAdmin,
    SuperAdmin,
}

use soroban_sdk::{contract, contractevent, contractimpl, contracttype, Address, Env, Vec};

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RoleGrantedEvent {
    pub account: Address,
    pub role: Role,
    pub granted_by: Address,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RoleRevokedEvent {
    pub account: Address,
    pub revoked_by: Address,
}

/// Maximum number of roles that may be assigned to a single account.
/// Issue #1534: cap roles per account to prevent unbounded storage growth.
pub const MAX_ROLES_PER_ACCOUNT: u32 = 10;

#[contract]
pub struct RbacAccessContract;

#[contractimpl]
impl RbacAccessContract {
    pub fn __constructor(env: Env, super_admin: Address) {
        env.storage()
            .persistent()
            .set(&DataKey::Role(super_admin), &Role::SuperAdmin);
        env.storage()
            .persistent()
            .set(&DataKey::SuperAdminCount, &1u32);
    }

    pub fn grant_role(env: Env, caller: Address, account: Address, role: Role) {
        Self::grant_role_with_expiry(env, caller, account, role, None);
    }

    /// Issue #1786: grant a role that expires at `expires_at_ledger`.
    pub fn grant_role_with_expiry(
        env: Env,
        caller: Address,
        account: Address,
        role: Role,
        expires_at_ledger: Option<u32>,
    ) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::SuperAdmin);

        // Issue #1534: enforce a maximum number of roles per account.
        let current_count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::RoleCount(account.clone()))
            .unwrap_or(0);
        if current_count >= MAX_ROLES_PER_ACCOUNT {
            panic!("too many roles");
        }

        let is_new_super_admin = role == Role::SuperAdmin
            && !env
                .storage()
                .persistent()
                .has(&DataKey::Role(account.clone()));

        env.storage()
            .persistent()
            .set(&DataKey::Role(account.clone()), &role);
        env.storage()
            .persistent()
            .set(&DataKey::RoleCount(account.clone()), &(current_count + 1));

        // Issue #1786: record or clear the role expiry and track the account
        // in the expiring-roles index.
        match expires_at_ledger {
            Some(ledger) => {
                env.storage()
                    .persistent()
                    .set(&DataKey::RoleExpiry(account.clone()), &ledger);
                let mut expiring: Vec<Address> = env
                    .storage()
                    .persistent()
                    .get(&DataKey::ExpiringAccounts)
                    .unwrap_or(Vec::new(&env));
                if !expiring.contains(&account) {
                    expiring.push_back(account.clone());
                    env.storage()
                        .persistent()
                        .set(&DataKey::ExpiringAccounts, &expiring);
                }
            }
            None => {
                env.storage()
                    .persistent()
                    .remove(&DataKey::RoleExpiry(account.clone()));
            }
        }

        if is_new_super_admin {
            let count: u32 = env
                .storage()
                .persistent()
                .get(&DataKey::SuperAdminCount)
                .unwrap_or(0);
            env.storage()
                .persistent()
                .set(&DataKey::SuperAdminCount, &(count + 1));
        }

        env.events().publish(
            ("RBAC", "role_granted"),
            RoleGrantedEvent {
                account,
                role,
                granted_by: caller,
            },
        );
    }

    /// Revoke the role of `account`. Caller must be a SuperAdmin.
    ///
    /// A SuperAdmin may revoke their own role (self-step-down) provided at
    /// least one other SuperAdmin remains — the `count <= 1` guard below
    /// prevents removing the last SuperAdmin regardless of whether the
    /// revocation is self-directed or not (#1480).
    pub fn revoke_role(env: Env, caller: Address, account: Address) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::SuperAdmin);

        let key = DataKey::Role(account.clone());
        if !env.storage().persistent().has(&key) {
            panic!("role not assigned");
        }

        let role: Role = env
            .storage()
            .persistent()
            .get(&key)
            .expect("role not assigned");

        if role == Role::SuperAdmin {
            let count: u32 = env
                .storage()
                .persistent()
                .get(&DataKey::SuperAdminCount)
                .unwrap_or(0);
            if count <= 1 {
                panic!("cannot revoke last super admin");
            }
            env.storage().persistent().set(
                &DataKey::SuperAdminCount,
                &count.checked_sub(1).expect("SuperAdminCount underflow"),
            );
        }

        env.storage().persistent().remove(&key);
        env.storage()
            .persistent()
            .remove(&DataKey::RoleExpiry(account.clone()));

        // Issue #1534: decrement the per-account role count on revoke.
        let current_count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::RoleCount(account.clone()))
            .unwrap_or(0);
        env.storage().persistent().set(
            &DataKey::RoleCount(account.clone()),
            &current_count.saturating_sub(1),
        );

        env.events().publish(
            ("RBAC", "role_revoked"),
            RoleRevokedEvent {
                account,
                revoked_by: caller,
            },
        );
    }

    pub fn get_role(env: Env, account: Address) -> Option<Role> {
        env.storage().persistent().get(&DataKey::Role(account))
    }

    /// Delegate `account`'s role checks to `delegate`. Caller must be `account`.
    pub fn delegate(env: Env, account: Address, delegate: Address) {
        account.require_auth();
        env.storage()
            .persistent()
            .set(&DataKey::Delegate(account), &delegate);
    }

    /// Remove a previously granted delegation. Caller must be `account`.
    pub fn revoke_delegate(env: Env, account: Address) {
        account.require_auth();
        env.storage().persistent().remove(&DataKey::Delegate(account));
    }

    /// Check whether `account` holds at least `role`.
    ///
    /// Issue #1785: the check requires authorization — `account` must be the
    /// transaction source, or an explicitly delegated address must authorize.
    pub fn has_permission(env: Env, account: Address, role: Role) -> Result<bool, Error> {
        Self::authorize_account(&env, &account)?;

        let account_role: Option<Role> = env
            .storage()
            .persistent()
            .get(&DataKey::Role(account));
        match account_role {
            Some(r) => Ok(Self::role_rank(r) >= Self::role_rank(role)),
            None => Ok(false),
        }
    }

    /// Internal helper: returns `Error::Unauthorized` when the caller is
    /// neither the account itself nor an explicitly delegated address.
    fn authorize_account(env: &Env, account: &Address) -> Result<(), Error> {
        let delegate: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Delegate(account.clone()));
        match delegate {
            Some(delegate) => delegate.require_auth(),
            None => account.require_auth(),
        }
        Ok(())
    }

    pub fn execute_operations_task(env: Env, caller: Address) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::OperationsAdmin);
    }

    pub fn execute_compliance_task(env: Env, caller: Address) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::ComplianceAdmin);
    }

    pub fn execute_read_task(env: Env, caller: Address) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::ReadOnly);
    }

    pub fn transfer_super_admin(env: Env, caller: Address, new_admin: Address) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::SuperAdmin);

        if caller == new_admin {
            panic!("cannot transfer to self");
        }

        let caller_key = DataKey::Role(caller.clone());
        env.storage()
            .persistent()
            .set(&DataKey::Role(new_admin.clone()), &Role::SuperAdmin);
        env.storage().persistent().remove(&caller_key);

        env.events().publish(
            ("RBAC", "super_admin_transferred"),
            RoleGrantedEvent {
                account: new_admin,
                role: Role::SuperAdmin,
                granted_by: caller,
            },
        );
    }

    fn require_role(env: &Env, caller: &Address, minimum_role: Role) {
        let caller_role = env
            .storage()
            .persistent()
            .get::<DataKey, Role>(&DataKey::Role(caller.clone()))
            .expect("role not assigned");

        if Self::role_rank(caller_role) < Self::role_rank(minimum_role) {
            panic!("insufficient role");
        }
    }

    fn role_rank(role: Role) -> u32 {
        match role {
            Role::ReadOnly => 1,
            Role::ComplianceAdmin => 2,
            Role::OperationsAdmin => 3,
            Role::SuperAdmin => 4,
        }
    }
}
