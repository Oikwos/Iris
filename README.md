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

### GeoIP (optional)

Set `GEOIP_DB_PATH` to a local MaxMind GeoLite2-City/GeoIP2-City `.mmdb` file to resolve
each session's country/city/coordinates from its IP — entirely offline, no IPs are sent
to a third-party geolocation API. Without it (or if the file can't be read), geo fields
just stay empty; nothing else is affected.

```
GEOIP_DB_PATH=/path/to/GeoLite2-City.mmdb cargo run -p iris-server
```

Get a free `GeoLite2-City.mmdb` from
[MaxMind's GeoLite2 sign-up](https://www.maxmind.com/en/geolite2/signup) (free account,
no code changes needed — any GeoIP2/GeoLite2 City-schema `.mmdb` works). Query it once
data has flowed in:

```graphql
query {
  sessionGeo(projectId: "your-project", sessionId: "some-session-id") {
    countryCode
    countryName
    city
    region
    latitude
    longitude
  }
  sessionsByCountry(projectId: "your-project") {
    countryName
    count
  }
}
```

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
`cohorts`, `groups`, `surveys`, `errors`, `destinations`, `exportEventsCsv`, `runQuery`,
`sessionGeo`, `sessionsByCountry`.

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
device/browser/OS detection, channel/referrer classification, GeoIP-based session
location (country/city/coordinates, via a local MaxMind mmdb — offline, optional),
feature flags (consistent-hash rollout %), groups/group-identify, person `$set` properties,
cohorts (event+property filter membership), A/B experiments with weighted variant
assignment and a two-proportion z-test significance engine, webhook destinations
(fire an HTTP POST on matching events), error tracking (`window.onerror` + unhandled
rejections, grouped by message), web vitals (LCP/CLS), rageclick detection, click
heatmap coordinates, surveys (fetch + inline widget + response capture), CSV event
export, and a sandboxed read-only SQL insights query (`runQuery`, `events` table
only, project-scoped, keyword/table denylist).
