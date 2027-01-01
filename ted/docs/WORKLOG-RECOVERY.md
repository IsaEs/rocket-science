# Worklog recovery: positive evidence preview

An uncertain worklog stops the entire day's new submissions. This read-only
step lets a user verify an existing remote record without replaying an attempt
or changing even the local receipt. An older Radar that lacks the checked
evidence command yields unknown; TED never falls back to send.

1. Inspect the inventory using:

       ted worklog --config ted.toml inventory --date 2026-12-15

2. For a Jira uncertain typed attempt, inspect the appropriate worklog ID in
   Jira and run:

       ted worklog --config ted.toml reconcile-preview --date 2026-12-15 --issue DEMO-1 --revision INVENTORY_REVISION --jira-id 42

   For Tempo omit --jira-id: only the originally stored marker is checked.
   The dashboard action "Kaydı doğrula (salt okuma)" exposes this same
   operation. CLI, MCP ted_worklog_reconcile_preview, and authenticated local
   HTTP POST /api/worklog/{date}/reconcile/preview call the same Rust core.
   HTTP/MCP JSON includes date, issue, revision and optional Jira ID.
3. A positive result means that current matching remote facts were observed
   for that exact saved revision. It does not mark the local row as sent,
   unblock the day or permit another write. Missing, malformed, conflicting,
   stale, failed and partial evidence remain unknown. There is no new apply
   route, approval proof, correction, reset or remote replay here. Native
   effect-specific human approval and local CAS persistence are separate work.

The stored typed receipt and its canonical payload digest must match the
entry and original day. Opaque legacy failures and unrecognized attempted
outcomes stay blocked. A bounded no-follow, single-link regular-file inventory
snapshot (16 MiB / 1,000 entries) is read before and after proof; no day claim
is acquired. Results omit payloads, identities, tokens and raw diagnostic
strings. TED runs the configured Radar directly with bounded stdin payload
(32 KiB), no daemon/redirect/cache fallback, bounded stdout/stderr and at
most 30 seconds or a stricter configured timeout.

Radar's local proof action reads the full canonical attempted payload JSON
from stdin, not from process arguments, with --token and explicit
--id for Jira, no ID for Tempo. This is a trusted same-user diagnostic
contract, not remote authentication or approval: actual authenticated
profile/site/actor, stable issue ID, duration, author, exact start and comment
are checked. Jira reads the specified scoped positive ID twice. Tempo Data
Center v4 returns an unpaged array; the read-only POST search must have
one exact marker among <500 scoped rows; independent detail and repeated
search must agree. All evidence requires complete HTTP 200 observations, no
Content-Range, Link, incomplete envelopes, duplicate JSON fields, malformed
UTF-8 or bodies over 1 MiB. The proof-only transport sends Cache-Control:
no-cache, no-store, refuses any Warning or nonzero/malformed/duplicate Age response
header, and requires certificate-validated HTTPS (literal loopback HTTP
fixtures bypass all proxies). The ordinary context/add transport is unchanged.
An unreported intermediary cache or concurrent remote mutation cannot be
ruled out by repeated observations. Any failed or throttled read is unknown; one
25-second deadline bounds the complete observation. The version-2 proof
envelope carries the context digest rather than raw identity. Neither the
payload token nor the returned digest is an approval credential.

Tests use synthetic loopback APIs and actual local CLI/MCP/HTTP and Chromium
entry points. No company services, Jira/Tempo write or user data are used.

Paired-process smoke, also run by `.github/workflows/paired.yml` (freshly built
binaries; on Windows add .exe):

    python ted/tests/worklog_paired_smoke.py --ted ted/target/debug/ted --radar radar/target/debug/radar

It runs synthetic Jira and Tempo observations through the actual TED -> Radar
subprocess protocol, checks the positive IDs, audits every HTTP path and
asserts byte-identical saved draft contents.

## Review plan (read-only, no authority or mutation)

The same CLI, MCP and authenticated HTTP preview now returns an allowlisted
`diagnosis` field:

- `exact_positive_observation`: a fresh, correctly bound positive proof for
  an immutable uncertain attempted receipt.
- `exact_positive_preflight_blocked`: a fresh positive proof for an existing
  preflight-blocked receipt; this is not an attempted-send attestation.
- `remote_facts_unverified`: a valid bound unknown envelope.
- `proof_unavailable`: no parseable result (transport, timeout, unsupported
  or malformed proof). No raw provider errors are exposed.
- `proof_binding_mismatch`: parsed proof disagrees with immutable revision
  context, typed envelope version, token, backend, issue or exact ID, or
  carries an unrecognized outcome/ID combination.

Only the first category includes a proposed `review_plan` with
`action: record_positive_observation_only`, unchanged `uncertain` status,
native confirmation required, and local write, remote write and day unlock
all unavailable. The proposal is bound to the response's exact date, issue,
revision, backend and confirmed ID. It is not an approval nonce, reusable
capability, stored attestation or authorization to mark the receipt sent.
All other categories have a null plan. The UI displays the proposal and
why the existing fence remains but provides no execution control. Legacy
unrecognized outcomes are no longer presented by inventory as eligible for
the exact receipt proof. No production write path, retry or local receipt
update is introduced; actual native authority, atomic persistence and a
future explicit decision remain separate, held work.
