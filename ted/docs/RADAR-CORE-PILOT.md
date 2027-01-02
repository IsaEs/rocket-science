# Radar-core direct-read fixture pilot

This is an experimental **test-only** boundary, not an application setting,
a direct Jira connector, or replacement for Radar's executable. TED's runtime
CLI/MCP/HTTP/desktop all continue to use the existing RadarBridge. The shared
private `radar-core` crate is a TED **dev-dependency only**.

## Contract under evaluation

- Reuse the existing TED request checks, including the 1–100 search limit, and
  the exact single-issue identity/shape check.
- Inject an explicit synthetic transport for only typed IssueReadRequest and
  SearchReadRequest/SearchPageRequest. No raw command, arbitrary URL, generic
  method, HTTP, credentials, profile lookup, cache, fallback or network.
- Reuse SearchPager for bounded paging, typed first/late error disposition
  and the existing result shape; the production Radar client also uses the
  injected async driver in radar-core with its existing authorized transport. A capped
  or unknown-total search remains a successful **incomplete** observation;
  never coerce it into a complete list. A late transport or malformed-page
  error returns an error carrying typed partial evidence, not an OK value.
  A first-page error returns no search result. The stricter malformed fixture
  guard is a pilot choice: it does not change or claim full parity with real
  Radar's existing malformed remote payload semantics. The synchronous TED
  fixture and asynchronous Radar fixture use the same core bounded
  accept/finish operations; TED retains its explicit page-advancement
  assertion and exact errors.
- Issue and search fixtures enforce separate decoded-input and pretty-JSON
  output (including newline) budgets. The default fixture input/output
  budgets are each 1 MiB. Materialized fixture Values are charged their
  explicit compact synthetic JSON byte length; raw fixtures check their
  actual in-memory UTF-8 string length before parsing. These are fixture
  bytes, not real HTTP/decompressed transport measurements. Budget
  exhaustion stops before the next request; an errored partial is internal
  evidence and never successful output.
- The subprocess control uses the actual TED RadarBridge I/O/validation path
  with a compiled, fixed synthetic child, isolated temporary files and known
  payloads. Output files are pretty JSON plus a newline, matching Radar's
  wire format, so the exact output limit and one-byte-short case can be
  compared in both fixture lanes. It never launches a real Radar or reaches
  configured services.

## Reproduction

Run the regression cases in the consolidated test gate:

```bash
cargo test --locked -p ted --lib radar_bridge::fixture_pilot
```

Report-only timing, scheduled separately:

```bash
cargo test --release --locked -p ted --lib radar_bridge::fixture_pilot::benchmark_fixture_boundary_abba -- --ignored --nocapture
```

The benchmark first checks exact wire equality, warms both paths, then collects
32 observations per lane in ABBA order on a 100-returned/200-total fixture.
It prints P50/P95 wall time, without a speed assertion. It compares the typed
in-memory parse/paging adapter against synthetic subprocess I/O of an assembled
result (including file read, process startup, stdio and parsing); it is **not**
a real Radar/daemon/HTTP or VDI speed comparison. CPU/RSS remain unknown until
a comparable process-tree measurement is collected for both lanes. This
pretty-wire/bounded-fixture revision is not directly comparable to earlier
compact-wire, unbounded timing observations.

Any later runtime pilot would require an explicitly selected, pinned transport
profile and scoped TLS/auth/config/cancellation/diagnostic ownership, bounded
responses and independent parity/error review of the real Radar integration.
None of those capabilities is added by this test. The subprocess implementation
remains the production default and only real route.
