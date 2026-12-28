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
| Record positive proof | `reconcile-apply --date ... --issue DEMO-1 --expected <preview> --yes` | `ted_worklog_reconcile_apply` | POST `.../reconcile/apply` |
| Correct verified no-dispatch | `correct-preview --date ... --issue DEMO-1 --minutes 45 --comment "corrected"` | `ted_worklog_correct_preview` | POST `.../correct/preview` |
| Save correction | `correct-apply --date ... --issue DEMO-1 --minutes 45 --comment "corrected" --expected <preview> --yes` | `ted_worklog_correct_apply` | POST `.../correct/apply` |

**Integration blocker:** the new apply adapters return a fail-closed error until the common trusted human approval contract is connected. The preview digest is freshness evidence only, not human approval. Preview outputs set `apply_available:false`; UI exposes the read-only preview but no apply button. CLI/MCP/HTTP cannot self-approve by copying an expected digest or setting the confirmation boolean. The transaction core is tested directly by synthetic fixtures. Existing main send behavior is unchanged.

For Jira, reconciliation requires the explicit positive numeric remote ID
(`--jira-id 42`, `jira_id: "42"` in JSON). Tempo uses only the exact immutable
marker; providing a manual Tempo ID is refused. MCP/HTTP apply requires
`confirmed: true` and the exact preview `expected`. Once a trusted approval is wired, the transaction core holds the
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
no-dispatch receipt has a separate local correction action. Both display the exact read-only preview, with local apply unavailable pending the common trusted approval contract, and do not call the send API.

## Test boundary

Synthetic loopback Radar CLI proof scenarios, actual TED CLI/MCP/authenticated
HTTP lifecycle and real Chromium UI smoke exercises cover positive, absent,
duplicate, malformed, context drift, stale preview, concurrent day lock,
retained original receipt and no redispatch. Existing auto-send/send behavior
remains gated by its own contract. No new outbound worklog MCP operation or
actual company endpoint access is enabled by this change. Windows native and
full combined integration validation remain required before merge/release.
