# Iris

Self-hosted, lightweight product analytics — Rust backend, tiny JS SDK. PostHog-style
feature set: event tracking, autocapture, session replay, funnels, retention.

Used in production by [OxaDash](https://oxalisheberg.fr), the dashboard of
[OxalisHeberg.fr](https://oxalisheberg.fr).

## Layout

- `crates/iris-core` — pure domain logic: models, funnel/retention math, session
  boundary rules, user-agent → device/browser/OS detection (automatic, no client work),
  feature flag / experiment bucketing, A/B stats engine.
- `crates/iris-server` — Axum server. GraphQL API (`/graphql`, `async-graphql`) for
  querying, plus a lightweight REST ingestion path (`/capture`, `/batch`, `/replay`)
  so high-volume writes skip GraphQL parsing overhead. SQLite storage via `sqlx`
  (swap the `DATABASE_URL` for Postgres-compatible storage later without touching
  the query layer's shape).
- `sdk/iris.js` — dependency-free browser tracker (~6kb unminified). Autocapture for
  pageviews/clicks/form submits, session management, session replay (DOM snapshot +
  incremental mutation/scroll/mouse/input capture), custom `capture()` API, batched
  delivery with `sendBeacon` on unload.

See `DOC.md` for a full, non-technical feature walkthrough.

## Running

```
cargo run -p iris-server
```

Server listens on `:8791` (override with `PORT`). Then open `http://localhost:8791/graphql`
for GraphiQL.

## Embedding in your own site

```html
<script src="https://your-iris-host/sdk/iris.js"></script>
<script>
  Iris.init({
    apiHost: "https://your-iris-host",
    projectId: "your-project",
    autocapture: true,
    sessionReplay: true,
  });
  Iris.capture("custom_event", { foo: "bar" });
  Iris.identify("user-123");
</script>
```

## GraphQL API

Queries: `events`, `eventCounts`, `sessions`, `replay`, `funnel`, `retention`,
`featureFlags`, `isFeatureEnabled`, `experimentVariant`, `experiments`, `experimentResults`,
`cohorts`, `groups`, `surveys`, `errors`, `destinations`, `exportEventsCsv`, `runQuery`.

Mutations: `capture` (prefer `/capture`/`/batch` REST routes for the SDK's own
traffic — GraphQL mutation is for server-side/backend integrations),
`upsertFeatureFlag`, `upsertExperiment`, `createCohort`, `groupIdentify`,
`setPersonProperties`, `createDestination`, `createSurvey`.

## Performance

Benchmarked on SQLite with WAL mode + batched transactions:

| Events | Time | Rate |
|---|---|---|
| 100,000 | ~13s | ~7,500/s |
| 1,000,000 | ~120s | ~7,460/s |

DB size: ~190 bytes/event. Server RAM stays under 20MB even at 1M stored events.

## Windows build note

MSVC toolchain is required for `libsqlite3-sys`'s C build step. If `cc-rs` picks up
an unrelated `CC` env var (e.g. from a Python/Triton install), `.cargo/config.toml`
in this repo forces it empty so `cc-rs` falls back to `cl.exe`.

## What's implemented

Event capture, autocapture, pageviews, session identification, session replay with
real incremental DOM diffs (add/remove/attribute/text/input, each targeting a stable
per-element id, replayable with a real-time scrubber), funnels, retention, UA-based
device/browser/OS detection, channel/referrer classification, feature flags
(consistent-hash rollout %), groups/group-identify, person `$set` properties,
cohorts (event+property filter membership), A/B experiments with weighted variant
assignment and a two-proportion z-test significance engine, webhook destinations
(fire an HTTP POST on matching events), error tracking (`window.onerror` + unhandled
rejections, grouped by message), web vitals (LCP/CLS), rageclick detection, click
heatmap coordinates, surveys (fetch + inline widget + response capture), CSV event
export, and a sandboxed read-only SQL insights query (`runQuery`, `events` table
only, project-scoped, keyword/table denylist).

## Deliberately out of scope

ClickHouse-scale storage (SQLite here — fine up to several million events, swap the
storage layer for real scale), billing, and RBAC/multi-tenant auth. Because there's
no authn/RBAC layer, the GraphQL API and webhook destinations are trust-the-caller
— don't expose this server directly to the internet without adding an auth layer in
front of it. Also not implemented: a full rrweb-grade replay encoder (this one
mutates the live page DOM with a `data-iris-id` attribute rather than maintaining an
out-of-band virtual mirror — a deliberate size/complexity tradeoff for staying
dependency-free) and a data-warehouse sync (dbt-style external table connectors) —
webhooks cover the common "get data out" case instead. Everything above is
structured as an `iris-core` module + GraphQL field, so remaining gaps are
additive, not architectural rewrites.
