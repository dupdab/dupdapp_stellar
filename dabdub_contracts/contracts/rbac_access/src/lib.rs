#![no_std]

mod test;

use soroban_sdk::{contract, contractevent, contractimpl, contracttype, Address, Env, Vec};

#[contracttype]
enum DataKey {
    Role(Address),
    RoleCount(Address),
    RoleHolders(Role),
    DeprecatedRole(Role),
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

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RoleMigratedEvent {
    pub old_role: Role,
    pub new_role: Role,
    pub migrated_by: Address,
    pub count: u32,
}

/// Emitted when a deprecated role is used in a successful permission check.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DeprecatedRoleUsedEvent {
    pub account: Address,
    pub deprecated_role: Role,
    pub replacement: Role,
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

        Self::set_role(&env, &account, role.clone());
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
        Self::index_remove(&env, &role, &account);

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
        Self::set_role(&env, &new_admin, Role::SuperAdmin);
        env.storage().persistent().remove(&caller_key);
        Self::index_remove(&env, &Role::SuperAdmin, &caller);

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

        if Self::role_rank(caller_role.clone()) < Self::role_rank(minimum_role) {
            panic!("insufficient role");
        }

        if let Some(replacement) = env
            .storage()
            .persistent()
            .get::<DataKey, Role>(&DataKey::DeprecatedRole(caller_role.clone()))
        {
            env.events().publish(
                ("RBAC", "deprecated_role_used"),
                DeprecatedRoleUsedEvent {
                    account: caller.clone(),
                    deprecated_role: caller_role,
                    replacement,
                },
            );
        }
    }

    /// Move every account holding `old_role` onto `new_role`.
    ///
    /// Caller must be a SuperAdmin. The whole migration runs in one contract
    /// invocation, so it either applies to all holders or panics and writes
    /// nothing. `old_role` is marked deprecated afterwards: any check made by
    /// an account still holding it emits `DeprecatedRoleUsed`.
    pub fn migrate_role(env: Env, caller: Address, old_role: Role, new_role: Role) {
        caller.require_auth();
        Self::require_role(&env, &caller, Role::SuperAdmin);

        if old_role == new_role {
            panic!("old and new role must differ");
        }

        let holders: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::RoleHolders(old_role.clone()))
            .unwrap_or(Vec::new(&env));
        let count = holders.len();

        let super_admin_count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::SuperAdminCount)
            .unwrap_or(0);
        if old_role == Role::SuperAdmin && new_role != Role::SuperAdmin {
            if super_admin_count <= count {
                panic!("cannot migrate last super admin");
            }
            env.storage().persistent().set(
                &DataKey::SuperAdminCount,
                &(super_admin_count - count),
            );
        } else if new_role == Role::SuperAdmin && old_role != Role::SuperAdmin {
            env.storage().persistent().set(
                &DataKey::SuperAdminCount,
                &(super_admin_count + count),
            );
        }

        for account in holders.iter() {
            Self::set_role(&env, &account, new_role.clone());
        }
        env.storage()
            .persistent()
            .remove(&DataKey::RoleHolders(old_role.clone()));
        env.storage()
            .persistent()
            .set(&DataKey::DeprecatedRole(old_role.clone()), &new_role);

        env.events().publish(
            ("RBAC", "role_migrated"),
            RoleMigratedEvent {
                old_role,
                new_role,
                migrated_by: caller,
                count,
            },
        );
    }

    /// Assign `role` to `account`, keeping the previous role's holder index in sync.
    fn set_role(env: &Env, account: &Address, role: Role) {
        if let Some(prior) = env
            .storage()
            .persistent()
            .get::<DataKey, Role>(&DataKey::Role(account.clone()))
        {
            if prior != role {
                Self::index_remove(env, &prior, account);
            }
        }

        env.storage()
            .persistent()
            .set(&DataKey::Role(account.clone()), &role);
        Self::index_add(env, &role, account);
    }

    fn index_add(env: &Env, role: &Role, account: &Address) {
        let key = DataKey::RoleHolders(role.clone());
        let mut holders: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(env));
        if !holders.contains(account) {
            holders.push_back(account.clone());
            env.storage().persistent().set(&key, &holders);
        }
    }

    fn index_remove(env: &Env, role: &Role, account: &Address) {
        let key = DataKey::RoleHolders(role.clone());
        let holders: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(env));
        let mut kept: Vec<Address> = Vec::new(env);
        for holder in holders.iter() {
            if holder != *account {
                kept.push_back(holder);
            }
        }
        env.storage().persistent().set(&key, &kept);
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
