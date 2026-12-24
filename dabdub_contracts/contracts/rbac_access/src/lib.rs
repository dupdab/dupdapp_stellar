#![no_std]

mod test;

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, Address, Env, Vec,
};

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
    RoleHolders(Role),
    DeprecatedRole(Role),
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

        Self::set_role(&env, &account, role.clone());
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
        Self::index_remove(&env, &role, &account);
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

        Ok(())
    }

    /// Current ABI version of this contract (issue #1788).
    pub fn version(_env: Env) -> u32 {
        VERSION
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
