# Worklog: evidence-based local recovery (#102)

TED's existing dispatch fence remains authoritative: an uncertain send stops
the **whole day's** new submissions. Recovery is not a send or a retry.
The three local entry points call the same Rust operations and require the
paired Radar build providing `jira worklog-proof` and `tempo worklog-proof`.
Old Radar, missing records, ambiguous markers, incomplete search, malformed
facts, transport failure and identity drift leave the entry unknown/blocked.

| Operation | CLI (`ted worklog --config ...`) | MCP | Authenticated local HTTP |
|---|---|---|---|
| Read local metadata | `inventory --date 2026-12-15` | `ted_worklog_inventory` | GET `/api/worklog/{date}/inventory` |
| Positive proof preview | `reconcile-preview --date ... --issue DEMO-1` | `ted_worklog_reconcile_preview` | POST `.../reconcile/preview` |
| Record positive proof | `reconcile-apply` (denied) | `ted_worklog_reconcile_apply` (denied) | POST `.../reconcile/apply` (desktop proof required) |
| Correct verified no-dispatch | `correct-preview --date ... --issue DEMO-1 --minutes 45 --comment "corrected"` | `ted_worklog_correct_preview` | POST `.../correct/preview` |
| Save correction | `correct-apply` (denied) | `ted_worklog_correct_apply` (denied) | POST `.../correct/apply` (desktop proof required) |

**Trusted local approval:** the new reconciliation/correction apply surfaces require a one-time,
purpose-specific proof from the actual TED desktop dashboard after a native Windows confirmation.
The preview digest is freshness evidence only, not human approval. The browser is read-only;
CLI and MCP cannot receive/mint a proof, and HTTP requires a valid proof. Preview outputs include
a full exact review and review digest only if the whole effect can be safely displayed. The
native command captures the shared approval epoch before preparation, recomputes the exact
stored revision, original receipt (including authenticated backend/profile/site/actor,
date/start/duration/comment/attributes), current positive remote ID or replacement payload,
original/canonical local path and effect under the day claim, compares the reviewed digest, and
rejects oversized/ambiguous text rather than shortening it. Receipt token is a SHA-256 payload digest, not authentication. Legacy free-form diagnostics (including arbitrary uncertain receipt outcome/blocker fields) may contain secrets: inventory and review expose only recognized enum labels, canonical receipt IDs, or unknown-legacy labels. The review binds original diagnostics by SHA-256 and explicitly states they are preserved exactly in history; it never returns their raw text in the new preview. Credential-like attributes or URL credentials reject the effect instead of hiding any business payload value. The proof is opaque, memory-only,
one-time and expiring; replay, forged proof, wrong purpose and changes in the approved effect
fail closed. Apply recomputes under the claim, redeems and rechecks the pinned stored revision
before atomic local persistence. Existing main send behavior is unchanged.

For Jira, reconciliation requires the explicit positive numeric remote ID
(`--jira-id 42`, `jira_id: "42"` in JSON). Tempo uses only the exact immutable
marker; providing a manual Tempo ID is refused. HTTP apply requires a trusted `proof` and the exact preview `expected`. The legacy `confirmed` boolean has no approval authority; CLI/MCP always fail closed. The transaction core holds the
cross-process day claim, repeats the positive remote proof and verifies the
same revision and facts before one atomic local replacement. The original
attempt token/payload and previous receipt facts are preserved. A successful
reconciliation does not authorize auto-send of other rows.

Radar obtains fresh authenticated profile/site/actor and current stable issue
identity. Jira uses a single explicitly identified worklog via numeric issue
ID; it requires matching full author, issue scope, start, seconds and comment.
Tempo Data Center v4's documented search returns a complete array: scoped
date/issue/worker, unique exact marker, current full facts, independent detail
GET by positive ID, then repeated unique search. If the server returns a
paginated/partial envelope or a cap is reached, the proof is unknown rather
than inferring uniqueness from a subset. Each response is capped at 1 MiB,
Tempo rows below 500, the entire Radar read at 25 seconds, TED proof subprocess bounded to 64 KiB and 30 seconds (or stricter config), no redirect/cache, and
duplicate JSON keys/malformed UTF-8 are rejected. The only POST in proof is the
documented read-only Tempo search endpoint; no worklog creation/update/delete
endpoint is called.

Only an existing typed `not_dispatched` receipt is correction-eligible.
A legacy opaque failure, uncertain, conflicting/blocked marker and rate-limit
receipt cannot be reset by correction. The replacement must preserve
backend, profile, site and actor and cannot move any other attempted row's
start. Local draft reads and atomic writes share a 16 MiB cap. Corrections are bounded at 64 per draft and save original receipt,
new payload and exact revision digest (freshness only); force-rebuild cannot remove that history.
A later actual send requires the separate normal exact send preview.

In Worklog UI, an uncertain receipt displays its local recovery action (a Jira
ID field for Jira); unknown evidence keeps submission disabled. A verified
no-dispatch receipt has a separate local correction action. Both display the full exact preview when it fits, invoke the trusted native desktop confirmation only on explicit user click, and never call the send API. Other platforms and unshowable effects remain read-only.

## Test boundary

Synthetic loopback Radar CLI proof scenarios, actual TED CLI/MCP/authenticated
HTTP lifecycle (test-process-only native-equivalent proof mint from the same shared binding)
and real Chromium UI smoke with simulated IPC cover positive, absent,
duplicate, malformed, context drift, stale preview, concurrent day lock,
retained original receipt and no redispatch. Existing auto-send/send behavior
remains gated by its own contract. No new outbound worklog MCP operation or
actual company endpoint access is enabled by this change. Windows native and
full combined integration validation remain required before merge/release.
