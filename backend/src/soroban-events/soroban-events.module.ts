import { Module } from '@nestjs/common';
import { TypeOrmModule } from '@nestjs/typeorm';
import { SorobanIndexedEvent } from './soroban-indexed-event.entity';
import { SorobanIndexerState } from './soroban-indexer-state.entity';
import { SorobanEventsService } from './soroban-events.service';
import { ContractRegistryService } from './contract-registry.service';
import { SorobanIndexerLagService } from './soroban-indexer-lag.service';
import { ContractTxMetricsService } from './contract-tx-metrics.service';
import { StorageTtlMonitorService } from './storage-ttl-monitor.service';

@Module({
  imports: [TypeOrmModule.forFeature([SorobanIndexedEvent, SorobanIndexerState])],
  providers: [
    SorobanEventsService,
    ContractRegistryService,
    SorobanIndexerLagService,
    ContractTxMetricsService,
    StorageTtlMonitorService,
  ],
  exports: [
    SorobanEventsService,
    ContractRegistryService,
    SorobanIndexerLagService,
    ContractTxMetricsService,
    StorageTtlMonitorService,
  ],
})
export class SorobanEventsModule {}
