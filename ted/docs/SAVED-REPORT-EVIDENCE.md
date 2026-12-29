# Opt-in saved Analyzer report metadata (read-only)

Saved reports used to contain only an environment display name, query display
label and raw groups. A matching ID or label is **not** enough authority to
return a report to an agent: a settings change can reuse the same names for an
unrelated source or query. Older records remain available to the existing
authenticated human UI, but are never promoted or backfilled.

## Capture

When a person runs the detailed Analyzer in a uniquely configured
`mcp_summary=true` environment with explicitly selected configured streams
(the empty UI selection resolves to the exact configured stream list), TED
attempts a *local-only* Radar source-id lookup. If an older Radar does not
support it, detailed scanning remains available and its eventual report stays
unverified. Ordinary summary scans never save a report.

New Radar provides:

- `radar --json --no-daemon --graylog-environment NAME graylog source-id`:
  a local config-only SHA-256 identity of the explicit profile, named Graylog
  environment and canonical configured API endpoint. It does not resolve an
  authentication token or make a network call. URL userinfo, query and fragment
  are refused, as are non-loopback plaintext HTTP and HTTPS with disabled
  certificate validation. Literal loopback HTTP is restricted to direct
  transport for synthetic/local fixtures. The identifier is not a server identity/credential
  attestation; a credential rotation at the same endpoint is not verified.
- `graylog search --provenance`: requires JSON, an explicit environment,
  absolute interval, one stream, and an unprojected bounded result. Radar
  bypasses the daemon and cache construction, disables redirects, sends
  Cache-Control: no-cache, no-store, and requires complete HTTP 200 with no
  Content-Range, Link, Warning, nonzero/malformed/duplicate Age headers, invalid
  UTF-8 or duplicate JSON keys. Decoded response body is capped at 4 MiB;
  malformed rows or more than the exact requested limit are refused. Error
  bodies are not consumed. It stamps its own version-2 source + window digest
  only on a valid observation. The window digest is SHA-256 of the serialized JSON array
  `["radar-graylog-window-v1", query, from, to, limit, stream]`. Any upstream
  field with the same name is overwritten.

TED verifies every received exact window's marker against the source and actual
query/interval/stream arguments, rejects stale/error markers as evidence, and
checks the configured source again at the end. Missing, mixed, changed,
malformed or failed evidence leaves that detailed run unverified. No fallback
remote search is attempted after a provenanced search fails. A partial scan due
to its bounds can be recorded as partial if all attempted responses were
verified; a failed request invalidates capture.

The saved-report operation takes only the in-process completed job result, not
caller-supplied provenance. Versioned captured evidence binds the source ID,
explicit stream IDs, configured query ID and SHA-256 of its exact query and
grouping/scan configuration. The saved immutable payload digest binds report ID,
creation time, environment, query label, interval, counts, groups and captured
evidence. This catches copy/corruption/mismatch; it is not an authentication
signature against a same-user process that can already edit the local store.
Human mutable name, status, notes and reviewed flags are deliberately separate.
No new report format migration is necessary; missing or prior version-1
provenance means hidden. The stricter capture and source lookup protocol is
version 2; a legacy Radar response must not authenticate saved evidence.
The stored receipt itself is omitted from detailed HTTP responses as well.

## Read-only metadata parity

CLI:

```
ted log-inspect --config ted.toml analyzer-report-inventory --env NAME
ted log-inspect --config ted.toml analyzer-report-summary --env NAME --id ID
```

STDIO MCP tools `ted_analyzer_report_inventory` (environment), and
`ted_analyzer_report_summary` (environment + id), and authenticated desktop HTTP
`POST /api/log-inspect/analyzer-report-inventory` and
`POST /api/log-inspect/analyzer-report-summary` share the same Rust contract.
The tools are read-only, local metadata operations, not background jobs.

Each read rechecks the exact unique opt-in environment/stream policy of the
loaded TED configuration (restart a running MCP/desktop after local settings
changes),
effective query fingerprint and immutable payload integrity. It compares the
current explicit configured Radar source digest with captured source. Two local
store observations around the source check must select the identical immutable
record and summary; the local source digest must also remain unchanged. A new,
deleted or concurrently patched report is not returned from an older snapshot.
The source-id lookup is local-only and skipped when there are no candidates. The
report store is read with the existing bounded, no-follow regular-file guard
(single link, identity/size/mtime recheck, 8 MiB maximum, at most 50 reports).
Ambiguous IDs, legacy, opted-out, malformed provenance, changed source/query or
disallowed streams are omitted from inventory, and unavailable for exact read.

Only ID, normalized timestamps, allowed environment/query ID, typed report status
and counts, partial flag, warning count, and provenance verification indicator
are returned. No raw report name/label, query text/hash, endpoint, profile,
stream IDs, source digest, group keys, samples, URLs, log/stack/messages, note
text, credentials or warning text. No remote log query, source content write,
report mutation or replay. The human UI's original detailed operations retain
their existing same-user boundary and are not exposed by these tools.

This evidence describes the configured source, exact captured windows and
current local opt-in policy, not a claim about a current server user's rights,
tenant identity, live log completeness or proof against same-user file edits.
An intermediary that omits or falsifies cache metadata is not detectable by
these observations.
