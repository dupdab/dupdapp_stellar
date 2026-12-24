import { NestFactory, Reflector } from '@nestjs/core';
import { ClassSerializerInterceptor } from '@nestjs/common';
import { DocumentBuilder, SwaggerModule } from '@nestjs/swagger';
import { Counter, Histogram, Registry, collectDefaultMetrics } from 'prom-client';
import { AppModule } from './app.module';

const metricsRegistry = new Registry();
collectDefaultMetrics({ register: metricsRegistry });

export const contractInvocationsTotal = new Counter({
  name: 'contract_invocations_total',
  help: 'Total number of contract invocations',
  labelNames: ['contract', 'function'] as const,
  registers: [metricsRegistry],
});

export const contractInvocationDurationSeconds = new Histogram({
  name: 'contract_invocation_duration_seconds',
  help: 'Contract invocation latency in seconds',
  labelNames: ['contract', 'function'] as const,
  registers: [metricsRegistry],
});

export const contractErrorsTotal = new Counter({
  name: 'contract_errors_total',
  help: 'Total number of contract invocation errors',
  labelNames: ['error_type'] as const,
  registers: [metricsRegistry],
});

const BACKEND_VERSION = 1;

/**
 * Query the payment_escrow contract's `get_min_backend_version()` entry point
 * via Soroban RPC simulation and refuse to start if this backend is older than
 * the minimum supported version (issue #1756).
 */
async function assertBackendVersionSupported(): Promise<void> {
  const rpcUrl = process.env.SOROBAN_RPC_URL;
  const contractId = process.env.PAYMENT_ESCROW_CONTRACT_ID;
  if (!rpcUrl || !contractId) {
    return;
  }

  const response = await fetch(rpcUrl, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 1,
      method: 'simulateTransaction',
      params: {
        transaction: {
          contractId,
          function: 'get_min_backend_version',
          args: [],
        },
      },
    }),
  });
  if (!response.ok) {
    throw new Error(`Soroban RPC returned HTTP ${response.status}`);
  }

  const body = (await response.json()) as {
    result?: { results?: Array<{ xdr?: string }> };
    error?: { message?: string };
  };
  if (body.error) {
    throw new Error(`Soroban RPC error: ${body.error.message ?? 'unknown'}`);
  }

  const raw = body.result?.results?.[0]?.xdr;
  const minBackendVersion = raw ? Number(BigInt(`0x${raw}`)) : NaN;
  if (!Number.isFinite(minBackendVersion)) {
    throw new Error('Unable to decode get_min_backend_version() result');
  }
  if (BACKEND_VERSION < minBackendVersion) {
    throw new Error(
      `Backend version ${BACKEND_VERSION} is below the minimum supported version ${minBackendVersion} required by payment_escrow`,
    );
  }
}

export const xlmRateFetchDurationSeconds = new Histogram({
  name: 'xlm_rate_fetch_duration_seconds',
  help: 'XLM/USD rate fetch latency in seconds',
  registers: [metricsRegistry],
});

export const xlmRateFetchErrorsTotal = new Counter({
  name: 'xlm_rate_fetch_errors_total',
  help: 'Total number of XLM/USD rate fetch errors',
  labelNames: ['error_type'] as const,
  registers: [metricsRegistry],
});

async function bootstrap() {
  await assertBackendVersionSupported();
  const app = await NestFactory.create(AppModule);

  app.setGlobalPrefix('api/v1');
  app.useGlobalInterceptors(new ClassSerializerInterceptor(app.get(Reflector)));

  const httpAdapter = app.getHttpAdapter();
  httpAdapter.get('/metrics', async (_req: unknown, res: any) => {
    res.setHeader('Content-Type', metricsRegistry.contentType);
    res.end(await metricsRegistry.metrics());
  });

  const config = new DocumentBuilder()
    .setTitle('DupDapp API')
    .setDescription('Merchant registration, API key auth, waitlist export & GDPR')
    .setVersion('1.0')
    .addBearerAuth()
    .addApiKey({ type: 'apiKey', in: 'header', name: 'x-api-key' }, 'x-api-key')
    .build();

  SwaggerModule.setup('docs', app, SwaggerModule.createDocument(app, config));

  await app.listen(process.env.PORT ?? 3000);
}

bootstrap();
