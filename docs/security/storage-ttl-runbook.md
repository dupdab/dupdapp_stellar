# Soroban Storage TTL Runbook

Soroban persistent storage entries expire if their TTL is not extended. When an
entry expires it is silently evicted from the ledger, which can break contract
state (escrow records, merchant registry entries, settlement ledger rows, etc.).

## Alerting

`StorageTtlMonitorService` (`backend/src/soroban-events/storage-ttl-monitor.service.ts`)
polls `getLedgerEntries` for the configured contracts and compares each entry's
`liveUntilLedgerSeq` against the current ledger.

- Threshold: `STORAGE_TTL_ALERT_THRESHOLD_LEDGERS` (default `10000`).
- Metric: `soroban_storage_ttl_remaining_ledgers{contract,key}`.
- Alert: a `critical` `storage_ttl_near_expiry` webhook is posted to
  `ADMIN_ALERT_WEBHOOK_URL` and a warning is logged whenever an entry has fewer
  than 10,000 ledgers remaining.

## Response procedure

1. Confirm the alert: check the `soroban_storage_ttl_remaining_ledgers` gauge
   and the warning log line for the affected `contract` and `key`.
2. Identify the entry: the `key` label identifies the persistent storage key
   (e.g. `instance`, or a serialized `DataKey`).
3. Extend the TTL by invoking the contract's admin/extension entrypoint, or by
   submitting a `ExtendFootprintTTLOperation` transaction that includes the
   affected ledger key with a `extendTo` value at least 100,000 ledgers ahead of
   the current ledger.
4. Verify: re-run the monitor (or query `getLedgerEntries`) and confirm
   `remaining_ledgers` is back above the threshold.
5. Record the incident and, if the entry was already expired, follow the
   contract's recovery procedure in its `EMERGENCY_RUNBOOK.md`.

## Prevention

- Keep `extend_ttl` calls in state-changing contract entrypoints (see
  `payment_escrow`, `merchant_registry`, `platform_stats`, `settlement_ledger`).
- Review the TTL gauge on dashboards and alert before entries approach expiry.
