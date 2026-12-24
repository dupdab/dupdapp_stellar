# Admin Key Management

This document describes how operators must store and manage the **admin Stellar
keypair** that controls `admin_timelock`, `multisig_admin`, and the other
privileged contracts. It complements the contract-level guidance in
[`contract-audit-checklist.md`](./contract-audit-checklist.md) and the
ceremony transcript requirements in
[`admin-key-ceremony.md`](./admin-key-ceremony.md).

> Scope: the admin keypair only. User keys, merchant signing keys, and the
> backend `ENCRYPTION_KEY` are covered elsewhere (see
> [`encryption-key-rotation.md`](./encryption-key-rotation.md)).

## 1. Golden rules

- The admin secret key MUST NEVER exist in plaintext on a networked machine,
  in a shell history, in a `.env` file, in CI variables, or in a chat/issue.
- The admin key MUST be a **multisig / threshold** key (minimum 2-of-3) or an
  **HSM-backed non-exportable** key. A single-signature admin key is not
  permitted on mainnet.
- Every use of the admin key MUST be preceded by a queued, timelocked action
  and recorded in the operations log.
- No single operator may hold enough material to sign alone.

## 2. Storage requirements

| Environment | Minimum storage |
| --- | --- |
| Mainnet | HSM (non-exportable key) or MPC shares on airgapped hardware wallets, geographically distributed |
| Testnet | Hardware wallet, one key per operator |
| Local dev | Throwaway key generated per developer, never reused |

- Back up shares/seed phrases on **tamper-evident offline media** (steel or
  paper), stored in separate physically secured locations.
- Never photograph, scan, or type a seed phrase into any networked device.
- Access to any share requires **dual control** (two custodians present) and is
  logged in the custody register.
- Record only public keys, commitments, and checksums in the repo; never secret
  material.

## 3. Hardware wallet usage

1. Use a dedicated hardware wallet that supports Stellar and has a verified,
   reproducible firmware build (check the vendor's published hash).
2. Initialize the device yourself, offline, with a PIN you have never used
   elsewhere. Write the recovery phrase by hand.
3. Verify the **receive address on the device screen** before every signing
   operation; never trust an address shown only by the host computer.
4. Sign transactions on the device; the secret key never leaves the secure
   element.
5. Keep firmware and the companion app updated from a verified source, and
   re-verify the device's public key after any firmware change.

## 4. Offline signing

Admin transactions are built and signed on an **airgapped** machine:

1. On an online machine, build the unsigned transaction envelope (XDR) with
   `stellar tx new` / the SDK and export it to removable media.
2. Move the media to the airgapped signing machine. Verify the transaction
   hash and every operation (contract id, function, args, amounts) against the
   approved change request.
3. Sign with the hardware wallet / MPC share holders. Collect the required
   threshold of signatures.
4. Move the signed envelope back to the online machine, verify the signatures
   and the transaction hash again, then submit.
5. Destroy the removable media contents after the operation and archive the
   signed envelope in the operations log.

Never connect the signing machine to a network, and never enable Wi-Fi,
Bluetooth, or Ethernet on it (`rfkill list` must show all radios blocked).

## 5. Key ceremony procedure

The full ceremony (roles, preconditions, MPC/HSM generation, verification, and
transcript) is defined in [`admin-key-ceremony.md`](./admin-key-ceremony.md).
Operators performing a ceremony MUST follow it, including:

- airgapped, reproducible tooling with verified checksums;
- at least two independent entropy sources;
- an independent observer who verifies the airgap and the transcript;
- a test signature verified against the recorded public key before the key is
  used on mainnet;
- the public key registered on-chain with `admin_timelock` / `multisig_admin`
  and confirmed by the observer.

## 6. Emergency key rotation

Rotate the admin key immediately when a share is suspected compromised, a
custodian leaves, or a device is lost.

1. **Declare and contain.** Open an incident, notify the security lead, and
   freeze non-essential admin operations. Do not reuse the suspect key.
2. **Generate the replacement key.** Run a new ceremony (Section 5) to produce
   a fresh threshold key or HSM key. The new key MUST NOT be derived from or
   related to the old one.
3. **Register the new key.** Queue the admin-change operation through
   `admin_timelock` (see Section 7) so the new admin/signer set is applied
   after the timelock delay. Signer changes in `multisig_admin` are subject to
   the 48-hour `SIGNER_ROTATION_TIMELOCK_SECONDS` delay.
4. **Verify.** Confirm on-chain that the new admin/signer set is active and
   that the old key can no longer authorise admin operations.
5. **Retire the old key.** After the verification window, destroy the old
   shares/HSM key material and record the destruction in the custody register.
6. **Post-incident.** Document the timeline, root cause, and any process
   changes in the incident record.

## 7. Timelock bypass procedure

`admin_timelock` enforces a minimum delay (`DEFAULT_MIN_DELAY_SECONDS`, 24h)
and a maximum execution window (`MAX_EXECUTION_WINDOW_SECONDS`, 7 days) on
every privileged operation. **There is no on-chain bypass.** Operators must
never attempt to circumvent the timelock by:

- calling privileged contracts directly with the admin key outside the
  timelock;
- lowering `min_delay` below `DEFAULT_MIN_DELAY_SECONDS` (the contract rejects
  this with `TimelockTooShort`);
- re-queueing or cancelling an action to shorten its delay.

When an emergency genuinely cannot wait for the timelock:

1. The incident commander declares emergency mode and records the
   justification.
2. Use the contract-specific emergency entry points instead of bypassing the
   timelock — for example `emergency_drain` in `payment_escrow` (see
   [`payment_escrow/EMERGENCY_RUNBOOK.md`](../../dabdub_contracts/contracts/payment_escrow/EMERGENCY_RUNBOOK.md)),
   which requires 2 of 3 emergency signers and enforces a cooldown.
3. If no emergency entry point exists, escalate to the security lead. The only
   remaining option is a coordinated contract upgrade/migration following
   [`docs/deployment.md`](../deployment.md), which itself must be queued
   through the timelock.
4. Record the emergency action, its authorisers, and the on-chain transaction
   hashes in the incident record.

## 8. Operational checklist

- [ ] Admin key is multisig (>= 2-of-3) or HSM-backed, never single-sig.
- [ ] Shares/seed phrases stored offline, distributed, tamper-evident.
- [ ] Hardware wallet firmware verified; address verified on device.
- [ ] Signing performed on an airgapped machine.
- [ ] Ceremony transcript committed under `docs/security/`.
- [ ] Rotation and emergency procedures rehearsed at least annually.
