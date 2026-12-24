import { Injectable, Logger } from '@nestjs/common';
import { ConfigService } from '@nestjs/config';
import { Gauge, Registry } from 'prom-client';

/**
 * Number of ledgers remaining on a persistent Soroban storage entry below
 * which an alert must be emitted (issue #1817).
 */
export const STORAGE_TTL_ALERT_THRESHOLD_LEDGERS = 10_000;

interface LedgerKeyEntry {
  key: unknown;
  liveUntilLedgerSeq?: number;
}

interface GetLedgerEntriesResult {
  entries?: LedgerKeyEntry[];
  latestLedger?: number;
}

interface RpcResponse {
  result?: GetLedgerEntriesResult;
  error?: { code: number; message: string };
}

export interface StorageTtlStatus {
  contractId: string;
  key: string;
  liveUntilLedgerSeq: number;
  remainingLedgers: number;
  belowThreshold: boolean;
}

/**
 * Monitors the TTL of critical Soroban persistent storage entries and emits an
 * alert when any entry has fewer than STORAGE_TTL_ALERT_THRESHOLD_LEDGERS
 * ledgers remaining, so entries are extended before they silently expire.
 */
@Injectable()
export class StorageTtlMonitorService {
  private readonly logger = new Logger(StorageTtlMonitorService.name);
  private readonly rpcUrl: string;
  private readonly contractIds: string[];
  private readonly network: string;
  private readonly adminAlertWebhookUrl: string | undefined;
  private readonly registry = new Registry();
  private requestId = 0;

  private readonly storageTtlRemainingLedgers = new Gauge({
    name: 'soroban_storage_ttl_remaining_ledgers',
    help: 'Ledgers remaining before a critical Soroban persistent storage entry expires',
    labelNames: ['contract', 'key'] as const,
    registers: [this.registry],
  });

  constructor(config: ConfigService) {
    this.rpcUrl = config.get<string>('SOROBAN_RPC_URL') ?? 'https://soroban-testnet.stellar.org';
    this.contractIds = (config.get<string>('SOROBAN_EVENT_CONTRACT_IDS') ?? '')
      .split(',')
      .map((contractId) => contractId.trim())
      .filter(Boolean);
    this.network = config.get<string>('STELLAR_NETWORK') ?? 'testnet';
    this.adminAlertWebhookUrl = config.get<string>('ADMIN_ALERT_WEBHOOK_URL');
  }

  /**
   * Evaluates a single entry's TTL, updates the gauge and alerts when the
   * remaining ledger count is below the threshold.
   */
  evaluateEntry(
    contractId: string,
    key: string,
    liveUntilLedgerSeq: number,
    currentLedger: number,
  ): StorageTtlStatus {
    const remainingLedgers = Math.max(0, liveUntilLedgerSeq - currentLedger);
    const belowThreshold = remainingLedgers < STORAGE_TTL_ALERT_THRESHOLD_LEDGERS;
    this.storageTtlRemainingLedgers.set({ contract: contractId, key }, remainingLedgers);

    if (belowThreshold) {
      this.logger.warn(
        `Soroban storage TTL near expiry: contract=${contractId} key=${key} ` +
          `live_until_ledger=${liveUntilLedgerSeq} current_ledger=${currentLedger} ` +
          `remaining_ledgers=${remainingLedgers} (threshold=${STORAGE_TTL_ALERT_THRESHOLD_LEDGERS})`,
      );
    }

    return { contractId, key, liveUntilLedgerSeq, remainingLedgers, belowThreshold };
  }

  /**
   * Fetches the current ledger and the live-until ledger for each configured
   * contract's persistent entries, then evaluates them.
   */
  async checkStorageTtls(): Promise<StorageTtlStatus[]> {
    if (this.contractIds.length === 0) return [];

    const latestLedger = await this.getLatestLedger();
    const statuses: StorageTtlStatus[] = [];

    for (const contractId of this.contractIds) {
      const entries = await this.getContractEntries(contractId);
      for (const entry of entries) {
        if (typeof entry.liveUntilLedgerSeq !== 'number') continue;
        const status = this.evaluateEntry(
          contractId,
          this.describeKey(entry.key),
          entry.liveUntilLedgerSeq,
          latestLedger,
        );
        statuses.push(status);
        if (status.belowThreshold) {
          await this.alertAdmin(status);
        }
      }
    }

    return statuses;
  }

  private describeKey(key: unknown): string {
    if (typeof key === 'string') return key;
    try {
      return JSON.stringify(key);
    } catch {
      return String(key);
    }
  }

  private async getLatestLedger(): Promise<number> {
    const response = await fetch(this.rpcUrl, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: ++this.requestId,
        method: 'getLatestLedger',
        params: {},
      }),
    });
    if (!response.ok) {
      throw new Error(`Soroban RPC returned HTTP ${response.status}`);
    }
    const body = (await response.json()) as RpcResponse & { result?: { sequence?: number } };
    if (body.error) {
      throw new Error(`Soroban RPC ${body.error.code}: ${body.error.message}`);
    }
    const sequence = body.result?.sequence;
    if (typeof sequence !== 'number' || !Number.isSafeInteger(sequence)) {
      throw new Error('Soroban RPC returned an invalid getLatestLedger response');
    }
    return sequence;
  }

  private async getContractEntries(contractId: string): Promise<LedgerKeyEntry[]> {
    const response = await fetch(this.rpcUrl, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: ++this.requestId,
        method: 'getLedgerEntries',
        params: {
          keys: [JSON.stringify({ contractData: { contract: contractId, key: 'instance' } })],
        },
      }),
    });
    if (!response.ok) {
      throw new Error(`Soroban RPC returned HTTP ${response.status}`);
    }
    const body = (await response.json()) as RpcResponse;
    if (body.error) {
      throw new Error(`Soroban RPC ${body.error.code}: ${body.error.message}`);
    }
    if (!body.result || !Array.isArray(body.result.entries)) {
      throw new Error('Soroban RPC returned an invalid getLedgerEntries response');
    }
    return body.result.entries;
  }

  private async alertAdmin(status: StorageTtlStatus): Promise<void> {
    const message =
      `Soroban storage TTL near expiry: contract=${status.contractId} key=${status.key} ` +
      `remaining_ledgers=${status.remainingLedgers} ` +
      `(threshold=${STORAGE_TTL_ALERT_THRESHOLD_LEDGERS})`;
    this.logger.warn(`ADMIN ALERT: ${message}`);

    if (!this.adminAlertWebhookUrl) return;
    try {
      const response = await fetch(this.adminAlertWebhookUrl, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          severity: 'critical',
          event: 'storage_ttl_near_expiry',
          network: this.network,
          contract_id: status.contractId,
          key: status.key,
          live_until_ledger: status.liveUntilLedgerSeq,
          remaining_ledgers: status.remainingLedgers,
          threshold_ledgers: STORAGE_TTL_ALERT_THRESHOLD_LEDGERS,
          message,
        }),
      });
      if (!response.ok) {
        this.logger.error(`Storage TTL alert failed: HTTP ${response.status}`);
      }
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      this.logger.error(`Storage TTL alert failed: ${detail}`);
    }
  }
}
