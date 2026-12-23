#![no_std]

mod test;

use soroban_sdk::{contract, contracterror, contractevent, contractimpl, contracttype, Address, Env, Vec};

/// Errors surfaced by the RBAC contract.
#[contracterror]
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The account does not hold the role being revoked (#1787).
    RoleNotFound = 1,
}

#[contracttype]
enum DataKey {
    Role(Address),
    RoleCount(Address),
    SuperAdminCount,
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

/// Contract ABI version. Bumped on every WASM upgrade; consumers such as
/// `payment_escrow` pin this value at initialization and refuse to operate
/// once it changes (issue #1788).
pub const VERSION: u32 = 1u32;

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
    pub fn revoke_role(env: Env, caller: Address, account: Address) -> Result<(), Error> {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::SuperAdmin);

        let key = DataKey::Role(account.clone());
        let role: Role = match env.storage().persistent().get(&key) {
            Some(role) => role,
            None => return Err(Error::RoleNotFound),
        };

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

        Ok(())
    }

    /// Current ABI version of this contract (issue #1788).
    pub fn version(_env: Env) -> u32 {
        VERSION
    }

    pub fn get_role(env: Env, account: Address) -> Option<Role> {
        env.storage().persistent().get(&DataKey::Role(account))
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
