# Native analysis approval — scoped #157 rebuild

Base: 7e17b34dcc2842030208a725fd21181fdbc9be68.
This rebuild keeps current #163 package binding generation/digest/review and #174
separate `same_session_approval` slot/fingerprint. It does not overwrite
the terminal host and updater (#181), inventory (#170), log summaries (#178), or
Jira create-preview metadata (#171).

Only the bundled desktop dashboard at the exact localhost daemon origin can
invoke `analysis_approve_native`. The native OS confirmation has default No;
only Windows is supported, other platforms deny. The proof is minted after
Yes, kept in-process and redeemed in the story lock against a new read of the
complete reviewed state, exact raw/canonical source and development target,
draft SHA256, package digest, selected provider/mode, fingerprint and question
reason. Epoch cancellation on dashboard navigation load and main window close,
short TTL, one-use and purpose separation apply. It is never returned to the
webview, sent over HTTP, CLI or MCP, nor serialized to disk. There is no API
approval override. The request only creates a local approval/instruction; it
never launches a provider, transitions Jira, or approves package identity.

The approval scope is not an OS sandbox or proof of a live session. Same-user
direct modification of local state is outside this boundary, as previously.
Windows human Yes/No/default, close/reload, replay, and exact visual display
need independent native acceptance; synthetic in-process tests do not
constitute that evidence.

## Rebuild inventory

- #146 native analysis-only proof: integrated against current exact binding.
- #116 typed `work analysis get/start/save/retry` CLI; legacy approve fails
  closed. Existing source/root checks and same-session storage retained.
- #138 typed workspace CLI restricted to reads and explicit local session prepare,
  existing aggregate-only Trace/Analyzer parity already main #178. The old
  saved-report metadata path is still held: it selected records by environment
  and report ID without immutable source/query provenance. The separate
  [saved report evidence contract](SAVED-REPORT-EVIDENCE.md) adds only local
  aggregate metadata for newly run, verified scope-bound records; legacy/raw
  reports and report mutations remain excluded.
- #139 bounded local receipt inventory already main #170. The old recovery/
  correction preview and apply are **not included**: separate positive remote
  evidence, immutable receipt identity, consent and legacy compatibility review
  required. No replay, send or worklog mutation added.
- #140 exact Jira create-preview metadata already main #171. Old development
  dispatch **held**: approval_snapshot hashed only legacy state.approval, and
  apply directly updated child/package metadata via save_work rather than
  incrementing the current package identity generation/guard. Old development
  instructions also bypassed strict Pist worktree and digest guard. These need
  a new design on the current state contract and user's full Jira workflow.
- #161 combined candidate native/full release validation is separate; this
  rebuild does not claim release readiness or actual human/provider acceptance.
