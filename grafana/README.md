# Grafana Dashboards

This directory contains the provisioned Grafana dashboards for the Dupdab platform.
Every panel carries a Grafana **Description** field (shown in the panel's info
tooltip) explaining what the panel measures and how to read it.

## Layout

| Dashboard | File | Datasource | Refresh | Time range | Purpose |
| --- | --- | --- | --- | --- | --- |
| API Latency (p95 per Endpoint) | `dashboards/api-latency.json` | Prometheus | 30s | now-1h | Request latency per route and overall percentiles |
| Cache Performance | `dashboards/cache-metrics.json` | Prometheus | 15s | now-1h | Cache lookup volume and exchange-rate hit rate |
| Queue Depths and Processing Rate | `dashboards/queue-depth.json` | Prometheus | 15s | now-1h | Queue backlog, throughput and failed jobs |
| Settlement Success/Failure Rate | `dashboards/settlement-rate.json` | Prometheus | 30s | now-24h | Settlement success ratio and status breakdown |
| Backend Logs Dashboard | `dashboards/loki-dashboard.json` | Loki | manual | now-1h | Log volume by level and searchable application logs |

## Panels

### API Latency (`api-latency.json`)
- **p95 Latency by Endpoint** — 95th percentile request duration per route (5m window). Alerts above 2s.
- **p50 / p95 / p99 Overall** — overall latency percentiles across all routes.

### Cache Performance (`cache-metrics.json`)
- **Cache Lookups by Key Pattern (req/s)** — lookup rate per key pattern, split by hit/miss.
- **Exchange Rate Cache Hit Rate** — hit ratio over time (red < 80%, green >= 90%).
- **Exchange Rate Cache Hit Rate (Current)** — current hit ratio as a stat.

### Queue Depths and Processing Rate (`queue-depth.json`)
- **Queue Depth by Queue** — pending messages per queue. Alerts above 1000.
- **Processing Rate (msg/s)** — messages processed per second per queue.
- **Current Queue Depths** — instantaneous backlog per queue (yellow 500, red 1000).
- **Failed Jobs (1h)** — failed jobs per queue in the last hour (yellow 10, red 50).

### Settlement Success/Failure Rate (`settlement-rate.json`)
- **Settlement Success Rate** — completed settlements as a percentage of all settlements. Alerts below 90%.
- **Settlements by Status Over Time** — throughput per status.
- **Failed Settlements (1h)** — failed settlements in the last hour (yellow 5, red 20).

### Backend Logs (`loki-dashboard.json`)
- **Log Rate by Level** — log line rate grouped by level.
- **Application Logs** — raw logs, filterable by the `Correlation ID` variable.

## Screenshots

Screenshots of each dashboard live in `grafana/screenshots/`:

- `screenshots/api-latency.png`
- `screenshots/cache-metrics.png`
- `screenshots/queue-depth.png`
- `screenshots/settlement-rate.png`
- `screenshots/loki-dashboard.png`

![API Latency](screenshots/api-latency.png)
![Cache Performance](screenshots/cache-metrics.png)
![Queue Depths](screenshots/queue-depth.png)
![Settlement Rate](screenshots/settlement-rate.png)
![Backend Logs](screenshots/loki-dashboard.png)

## Provisioning

Dashboards are provisioned from `provisioning/dashboards/dashboards.yaml`, with
datasources defined in `provisioning/datasources/` and alert rules in
`provisioning/alerting/`.
