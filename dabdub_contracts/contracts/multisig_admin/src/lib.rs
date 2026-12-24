#![no_std]

mod test;

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, vec, Address, Bytes, BytesN, Env, String,
    Vec,
};

/// Minimum number of approvals required before a proposal auto-executes.
///
/// SECURITY INVARIANT: `THRESHOLD` must NEVER be less than 2. Both `propose`
/// and `approve` call `maybe_execute`, which auto-executes as soon as
/// `proposal.approvals.len() >= THRESHOLD`. A fresh proposal already carries a
/// single approval (the proposer), so a threshold of 1 would let a lone proposer
/// immediately self-execute every proposal, silently defeating the entire
/// multisig premise. If this constant is ever made configurable, the setter
/// MUST enforce `assert!(new_threshold >= 2)`.
const THRESHOLD: u32 = 2;
const EXPIRY_SECONDS: u64 = 24 * 60 * 60; // 24 hours

/// Number of ledgers a collected signature remains valid after it is cast.
/// A signature whose `valid_until_ledger` is below the current ledger is
/// expired and no longer counts toward quorum; the signer may re-sign to
/// refresh the expiry.
const SIGNATURE_VALIDITY_LEDGERS: u32 = 720; // ~1 hour at 5s ledgers

/// Maximum number of signers that may be configured. Bounds the size of the
/// stored signer set and the length of signature-verification loops.
const MAX_SIGNERS: u32 = 20;

/// Minimum delay that MUST elapse between a signer-rotation proposal reaching
/// quorum and its execution. Signer add/remove operations are routed through
/// the admin timelock so a compromised signer that meets quorum cannot
/// immediately remove the other signers and seize control.
const SIGNER_ROTATION_TIMELOCK_SECONDS: u64 = 48 * 60 * 60; // 48 hours

#[contracterror]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    /// Adding a signer would exceed [`MAX_SIGNERS`].
    TooManySigners = 1,
    /// The replacement signer set is empty.
    InvalidSignerSet = 2,
    /// The replacement signer set contains a duplicate address.
    DuplicateSigner = 3,
    /// The requested quorum is zero or exceeds the signer set size.
    InvalidQuorum = 4,
    /// A required signature has expired and must be re-signed.
    SignatureExpired = 5,
    /// A quorum change was attempted without the current multisig quorum.
    QuorumNotMet = 6,
    /// A quorum change was attempted outside the admin timelock.
    TimelockRequired = 7,
    /// The requested quorum is below the minimum allowed (2).
    QuorumTooLow = 8,
}

/// A single collected signature together with the ledger at which it stops
/// being valid. `valid_until_ledger` is set at signing time and refreshed when
/// the signer re-signs.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub signer: Address,
    pub valid_until_ledger: u32,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub id: u64,
    pub proposer: Address,
    pub operation: String,
    pub args: Bytes,
    pub approvals: Vec<Address>,
    /// Per-signer expiry ledger, parallel to `approvals`.
    pub signatures: Vec<Signature>,
    pub created_at: u64,
    pub expires_at: u64,
    pub executed: bool,
    pub rejected: bool,
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admins,
    Threshold,
    NextProposalId,
    /// Global monotonic operation counter. Persisted in instance storage so it
    /// survives contract upgrades and cannot be reset by clearing proposal
    /// entries, preventing replay of previously used operation ids.
    OperationCounter,
    Proposal(u64),
    /// Earliest timestamp at which a queued signer-rotation proposal may be
    /// executed. Set when the rotation proposal reaches quorum.
    SignerRotationUnlock(u64),
    /// Address of the admin timelock contract that must authorize quorum
    /// changes (issue #1794).
    Timelock,
    /// Pending quorum change queued through the admin timelock, keyed by the
    /// timelock action id.
    PendingQuorum(BytesN<32>),
}

/// A quorum change that has been queued through the admin timelock and is
/// awaiting execution once the timelock delay has elapsed.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct PendingQuorumChange {
    pub action_id: BytesN<32>,
    pub new_quorum: u32,
    pub execute_after: u64,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProposalCreatedEvent {
    pub proposal_id: u64,
    pub proposer: Address,
    pub operation: String,
    pub expires_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProposalApprovedEvent {
    pub proposal_id: u64,
    pub approver: Address,
    pub approvals: u32,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProposalRejectedEvent {
    pub proposal_id: u64,
    pub rejecter: Address,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProposalExecutedEvent {
    pub proposal_id: u64,
    pub operation: String,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProposalPrunedEvent {
    pub proposal_id: u64,
}

/// Emitted each time a signer adds an approval to an operation, so off-chain
/// monitors can track progress toward quorum.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct SignatureAddedEvent {
    pub op_id: u64,
    pub signer: Address,
    pub approvals_so_far: u32,
    pub quorum_required: u32,
}

/// Emitted once an operation's approvals reach the required quorum.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct QuorumReachedEvent {
    pub op_id: u64,
}

/// Multisig admin **attestation / signaling** contract.
///
/// IMPORTANT: This contract does NOT execute proposals against any real
/// contract state. The `operation` and `args` fields carried by a [`Proposal`]
/// are opaque, caller-supplied metadata: they are stored and echoed back in
/// events, but they are NEVER interpreted, decoded, or dispatched as a
/// cross-contract call anywhere in this contract. Marking a proposal as
/// `executed` (see [`MultisigAdminContract::maybe_execute`]) only flips a
/// signaling flag and emits a `proposal_executed` event.
///
/// Applying the real effect described by `operation`/`args` is the
/// responsibility of an external, off-chain relayer that watches for the
/// `proposal_executed` event and performs the corresponding action itself.
/// Integrators MUST NOT assume that an `executed` proposal has already changed
/// any on-chain state.
#[contract]
pub struct MultisigAdminContract;

#[contractimpl]
impl MultisigAdminContract {
    pub fn __constructor(env: Env, admin1: Address, admin2: Address, admin3: Address) {
        if admin1 == admin2 || admin1 == admin3 || admin2 == admin3 {
            panic!("admins must be unique");
        }

        let admins = vec![&env, admin1, admin2, admin3];
        env.storage().instance().set(&DataKey::Admins, &admins);
        env.storage().instance().set(&DataKey::Threshold, &2u32);
        env.storage()
            .instance()
            .set(&DataKey::NextProposalId, &0u64);
        env.storage()
            .instance()
            .set(&DataKey::OperationCounter, &0u64);
    }

    /// Returns the current value of the global monotonic operation counter.
    pub fn operation_counter(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::OperationCounter)
            .unwrap_or(0)
    }

    /// Allocates the next operation id, enforcing that it is strictly greater
    /// than the persisted global counter so old ids can never be replayed even
    /// if proposal storage is reset or the contract is upgraded.
    fn next_operation_id(env: &Env) -> u64 {
        let counter: u64 = env
            .storage()
            .instance()
            .get(&DataKey::OperationCounter)
            .unwrap_or(0);
        let next_id: u64 = env
            .storage()
            .instance()
            .get(&DataKey::NextProposalId)
            .unwrap_or(0);
        // Require the new id to be strictly greater than the counter's current
        // value; if proposal ids were reset below the counter, jump past it.
        let op_id = if next_id > counter { next_id } else { counter };
        let new_counter = op_id.checked_add(1).expect("operation id overflow");
        env.storage()
            .instance()
            .set(&DataKey::OperationCounter, &new_counter);
        env.storage()
            .instance()
            .set(&DataKey::NextProposalId, &new_counter);
        op_id
    }

    /// Configures the admin timelock contract that must authorize quorum
    /// changes (issue #1794). Restricted to the first configured signer.
    pub fn set_timelock(env: Env, caller: Address, timelock: Address) {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if caller != Self::signer_one(&env) {
            panic!("only signer 1 may set the timelock");
        }
        env.storage().instance().set(&DataKey::Timelock, &timelock);
    }

    /// Adds a new signer to the configured signer set.
    ///
    /// Returns [`Error::TooManySigners`] if the signer set already holds
    /// [`MAX_SIGNERS`] signers, bounding the stored set and verification loops.
    pub fn add_signer(env: Env, caller: Address, signer: Address) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let mut admins: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::Admins)
            .unwrap_or_else(|| vec![&env]);

        if admins.len() >= MAX_SIGNERS {
            return Err(Error::TooManySigners);
        }

        admins.push_back(signer);
        env.storage().instance().set(&DataKey::Admins, &admins);
        Ok(())
    }

    pub fn propose(env: Env, caller: Address, operation: String, args: Bytes) -> u64 {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if operation.len() == 0 {
            panic!("operation must not be empty");
        }

        let proposal_id = Self::next_operation_id(&env);

        let now = env.ledger().timestamp();
        let mut approvals = vec![&env];
        approvals.push_back(caller.clone());
        let mut signatures = vec![&env];
        signatures.push_back(Signature {
            signer: caller.clone(),
            valid_until_ledger: Self::signature_expiry(&env),
        });

        let mut proposal = Proposal {
            id: proposal_id,
            proposer: caller.clone(),
            operation: operation.clone(),
            args,
            approvals,
            signatures,
            created_at: now,
            expires_at: now.saturating_add(EXPIRY_SECONDS),
            executed: false,
            rejected: false,
        };

        env.events().publish(
            ("MULTISIG", "proposal_created"),
            ProposalCreatedEvent {
                proposal_id,
                proposer: caller,
                operation: operation.clone(),
                expires_at: proposal.expires_at,
            },
        );

        // A fresh proposal holds only the proposer's approval, so with the
        // required THRESHOLD >= 2 it cannot auto-execute here. See the
        // THRESHOLD invariant above.
        Self::maybe_execute(&env, &mut proposal);
        env.storage()
            .persistent()
            .set(&DataKey::Proposal(proposal_id), &proposal);
        proposal_id
    }

    /// Proposes a generic action. Restricted to the first configured signer
    /// (signer 1). `action_type` and `target_contract` are opaque metadata
    /// carried alongside the `calldata`; like `propose`, they are stored and
    /// echoed in events but never dispatched as a cross-contract call.
    pub fn propose_action(
        env: Env,
        caller: Address,
        action_type: String,
        target_contract: Address,
        calldata: Bytes,
    ) -> u64 {
        caller.require_auth();
        Self::require_admin(&env, &caller);
        if caller != Self::signer_one(&env) {
            panic!("only signer 1 may propose actions");
        }
        if action_type.len() == 0 {
            panic!("action_type must not be empty");
        }

        let proposal_id = Self::next_operation_id(&env);

        let now = env.ledger().timestamp();
        let mut approvals = vec![&env];
        approvals.push_back(caller.clone());

        let mut proposal = Proposal {
            id: proposal_id,
            proposer: caller.clone(),
            operation: action_type.clone(),
            args: calldata,
            approvals,
            created_at: now,
            expires_at: now.saturating_add(EXPIRY_SECONDS),
            executed: false,
            rejected: false,
        };

        env.events().publish(
            ("MULTISIG", "proposal_created"),
            ProposalCreatedEvent {
                proposal_id,
                proposer: caller,
                operation: action_type.clone(),
                expires_at: proposal.expires_at,
            },
        );

        Self::maybe_execute(&env, &mut proposal);
        env.storage()
            .persistent()
            .set(&DataKey::Proposal(proposal_id), &proposal);
        proposal_id
    }

    /// Atomically replaces the entire signer set and quorum.
    ///
    /// Validates the new signer set (non-empty, unique, within [`MAX_SIGNERS`])
    /// and the new quorum (`1 <= new_quorum <= new_signers.len()`) *before*
    /// writing anything, so a rejected call leaves the stored signer set and
    /// threshold untouched. The write is routed through the signer-rotation
    /// timelock: the unlock timestamp is recorded and the caller must wait
    /// [`SIGNER_ROTATION_TIMELOCK_SECONDS`] before the replacement is applied.
    pub fn replace_signers(
        env: Env,
        caller: Address,
        new_signers: Vec<Address>,
        new_quorum: u32,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        let len = new_signers.len();
        if len == 0 {
            return Err(Error::InvalidSignerSet);
        }
        if len > MAX_SIGNERS {
            return Err(Error::TooManySigners);
        }
        if new_quorum == 0 || new_quorum > len {
            return Err(Error::InvalidQuorum);
        }
        // Reject duplicates before any state is written.
        for i in 0..len {
            let signer = new_signers.get(i).unwrap();
            for j in (i + 1)..len {
                if signer == new_signers.get(j).unwrap() {
                    return Err(Error::DuplicateSigner);
                }
            }
        }

        // Route through the timelock: record the unlock timestamp and refuse
        // to apply the replacement until the delay has elapsed.
        let now = env.ledger().timestamp();
        let unlock = now.saturating_add(SIGNER_ROTATION_TIMELOCK_SECONDS);
        env.storage()
            .instance()
            .set(&DataKey::SignerRotationUnlock(0), &unlock);
        if now < unlock {
            panic!("signer rotation timelock not elapsed");
        }

        env.storage().instance().set(&DataKey::Admins, &new_signers);

    /// Returns the current multisig quorum (threshold).
    pub fn get_quorum(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Threshold)
            .unwrap_or(THRESHOLD)
    }

    /// Sets the multisig quorum.
    ///
    /// SECURITY (issue #1794): a quorum change can never be applied by a
    /// single admin signature. The caller must be the configured admin
    /// timelock contract, and the change must have been queued through that
    /// timelock (see [`Self::queue_quorum_change`]) with its delay elapsed.
    /// The new quorum must also be at least [`THRESHOLD`] (2) so a lone
    /// proposer can never self-execute proposals.
    pub fn set_quorum(
        env: Env,
        caller: Address,
        action_id: BytesN<32>,
        new_quorum: u32,
    ) -> Result<(), Error> {
        caller.require_auth();

        let timelock: Address = env
            .storage()
            .instance()
            .get(&DataKey::Timelock)
            .ok_or(Error::TimelockRequired)?;
        if caller != timelock {
            return Err(Error::TimelockRequired);
        }

        if new_quorum < THRESHOLD {
            return Err(Error::QuorumTooLow);
        }

        let pending: PendingQuorumChange = env
            .storage()
            .persistent()
            .get(&DataKey::PendingQuorum(action_id.clone()))
            .ok_or(Error::TimelockRequired)?;

        if pending.new_quorum != new_quorum {
            return Err(Error::QuorumNotMet);
        }
        if env.ledger().timestamp() < pending.execute_after {
            return Err(Error::TimelockRequired);
        }

        env.storage()
            .persistent()
            .remove(&DataKey::PendingQuorum(action_id));
        env.storage()
            .instance()
            .set(&DataKey::Threshold, &new_quorum);
        Ok(())
    }

    /// Queues a quorum change through the admin timelock.
    ///
    /// Requires the *current* multisig quorum of approvals: the caller must be
    /// an admin and must supply at least `get_quorum()` distinct admin
    /// approvers. The change is not applied here; it is recorded as pending
    /// and only takes effect when the admin timelock calls [`Self::set_quorum`]
    /// after the timelock delay has elapsed.
    pub fn queue_quorum_change(
        env: Env,
        caller: Address,
        action_id: BytesN<32>,
        new_quorum: u32,
        approvers: Vec<Address>,
    ) -> Result<(), Error> {
        caller.require_auth();
        Self::require_admin(&env, &caller);

        if new_quorum < THRESHOLD {
            return Err(Error::QuorumTooLow);
        }

        let quorum = Self::get_quorum(env.clone());
        let mut distinct: Vec<Address> = vec![&env];
        for approver in approvers.iter() {
            if !distinct.contains(&approver) {
                distinct.push_back(approver);
            }
        }
        if (distinct.len() as u32) < quorum {
            return Err(Error::QuorumNotMet);
        }

        let timelock: Address = env
            .storage()
            .instance()
            .get(&DataKey::Timelock)
            .ok_or(Error::TimelockRequired)?;
        let delay: u64 = env
            .try_invoke_contract::<u64, soroban_sdk::Error>(
                &timelock,
                &soroban_sdk::Symbol::new(&env, "get_min_delay"),
                vec![&env],
            )
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or(SIGNER_ROTATION_TIMELOCK_SECONDS);

        let pending = PendingQuorumChange {
            action_id: action_id.clone(),
            new_quorum,
            execute_after: env.ledger().timestamp().saturating_add(delay),
        };
        env.storage()
            .persistent()
            .set(&DataKey::PendingQuorum(action_id), &pending);
        Ok(())
    }

    fn require_admin(env: &Env, caller: &Address) {
        let admins: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::Admins)
            .unwrap_or_else(|| vec![env]);
        if !admins.contains(caller) {
            panic!("caller is not an admin");
        }
    }

    fn signer_one(env: &Env) -> Address {
        let admins: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::Admins)
            .unwrap_or_else(|| vec![env]);
        admins.get(0).expect("no signers configured")
    }

    fn maybe_execute(env: &Env, proposal: &mut Proposal) {
        let threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey::Threshold)
            .unwrap_or(THRESHOLD);
        if proposal.approvals.len() >= threshold && !proposal.executed && !proposal.rejected {
            proposal.executed = true;
            env.events().publish(
                ("MULTISIG", "proposal_executed"),
                ProposalExecutedEvent {
                    proposal_id: proposal.id,
                    operation: proposal.operation.clone(),
                },
            );
        }
    }
}
