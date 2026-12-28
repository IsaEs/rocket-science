# Human approval proof (shared contract)

Problem: an agent in a session can run `ted ... --confirmed`, send an MCP call, or call the
authenticated HTTP API (the token sits in `daemon.url`), so a flag or token is not proof that
a person approved. `src/approval_proof.rs` is the one shared answer.

## Contract

- **Opaque, one-time, expiring.** 128-bit random hex, valid 120 s, consumed by the first
  redeem attempt (right or wrong). At most 8 pending.
- **Memory only.** The table lives in the desktop process (the daemon runs in the same
  process). Only SHA-256 of the proof and of the binding are kept; nothing is written to disk
  or returned by any read API, so an agent cannot read or forge one.
- **Only the dashboard mints, and only after a native confirmation.** The Tauri command
  `analysis_approval_proof` is allowed only for the `ted-main-ui` webview on this daemon's exact
  origin (capability added at run time with the real port; `capabilities/dashboard.json` is only
  a template and is not enabled in `tauri.conf.json`), re-checks label, URL and port, then shows
  a modal OS dialog (Windows `MessageBoxW`, default answer No) built from one read of stored
  state: revision + short draft digest (the TED screen shows the same digest), provider, mode,
  the accepted-question reason, the full original session/development target (UUID, cwd, repo,
  branch) and each draft field (in full up to 600 characters, otherwise marked KISALTILDI with
  its real length). The person reads the whole draft on the TED screen; the dialog identifies
  it. Only a target that cannot be shown in full fails closed. Page script alone cannot mint; "Yes" is needed. Where
  there is no native dialog (non-Windows) approval fails closed. CLI, stdio MCP and HTTP
  clients cannot call the command.
- **Bound.** `binding(purpose, parts)` hashes the action name plus every value the person saw.
  For analysis approval: key, revision, canonical draft JSON, provider, mode, the accepted-
  question flag and reason, the original analysis session identity (record id, provider,
  UUID, cwd, repo, branch) and any existing development record. Both sides recompute it from
  stored state. A different value, another feature's purpose, replay or expiry fails. A proof
  that reaches `redeem` is burned even on mismatch; a request rejected earlier (stale revision,
  bad input, missing questions) does not reach `redeem` and burns nothing.
- **Reviewed draft.** The page compares all six live draft fields with what it rendered for review and passes the digest to the command, which refuses a different draft.
- **Epoch.** The command captures `approval_proof::epoch()` before reading config or state and mints with
  `mint_in_epoch`, so a dialog that outlives `cancel_all` mints nothing.
- **Cancel / restart.** `approval_proof::cancel_all()` drops all pending proofs; the daemon
  calls it on a settings reload and a process restart empties the table (memory only).
- **Fail closed.** `ted work analysis approve`, MCP `analysis_approve` and HTTP without a valid
  proof write nothing. Other processes have an empty table, so they can never succeed. Without
  the desktop window (browser or headless) there is no approval.

## Attaching another action (#111, #138, #139, #140)

1. Choose a `purpose` string (`worklog.send`, `jira.apply`, ...) and the exact values the
   person approves; build `approval_proof::binding(purpose, &[...])` in one function used by
   both sides, from the stored state, not from client input.
2. Add a Tauri command next to `analysis_approval_proof` that rebuilds the binding from stored
   state, builds a short summary from stored state (never page text) and ends with
   `desktop_terminal::confirm_and_mint(&window, title, summary, binding)`. That helper does the
   dashboard/port check, allows one dialog at a time, pauses 5 s after a "No", shows the native
   dialog and mints. Register the command in `build.rs`, in `generate_handler!` (desktop.rs)
   and in `DASHBOARD_PERMISSIONS` (desktop_terminal.rs; the run-time capability uses it). The
   UI calls `window.__TAURI__.core.invoke(...)` on the click, using the same values for the
   invoke and the HTTP request, and sends the returned proof in the body (`proof`).
3. In the daemon handler, call `approval_proof::redeem(proof, binding)` after all validation and
   before the first write or outbound call. Re-check state under the existing lock after
   redeem if the action can race (approval vs dispatch): the binding covers the content, the
   lock covers the order.
4. Remove the agent-reachable `confirmed`/`--yes` shortcut for that action (keep the field
   for compatibility, but ignore it) and make MCP strip `proof` from tool input.
5. Tests: no proof, forged proof, another purpose/provider/mode/revision/content, replay,
   expiry, and CLI/MCP/HTTP each failing without writes (see `tests/analysis_mode_parity.rs`
   and `approval_proof::tests`). `Proof::AutoMint` in `analysis_work.rs` is a test-only shortcut.

## Jira development task (`jira.development.apply`)

The dashboard's Development tasks panel requests a read-only preflight for explicit
environment/service keys and displays its full canonical evidence. The trusted
`development_approval_proof` command captures the shared epoch before any read, reproduces
that exact revision from persisted Work and fresh Radar evidence, refuses an unshowable
action, and confirms one service with the native dialog. Binding includes the selected
service and entire canonical preflight snapshot. At apply, TED rechecks local installation
authority, exact fresh Jira context, approved analysis and local package under the
per-parent dispatch lock and shared Work lock before redeeming; only then can it create
the immutable dispatch fence and send the guarded POST. Reuse has no remote write but
its local binding still requires a proof. CLI and MCP cannot mint or forward a proof.
The local single-writer invariant is operational, not global uniqueness; see README.
No Git/push/merge/deploy is authorized.

## Limits (plainly)

The trust model covers agents that use TED's own surfaces (CLI, MCP, HTTP, page script). It is not a
defence against a hostile process running as the same OS user: that process can edit
`work.json` directly, read memory, or drive the desktop (computer use) and answer the dialog.
No MAC or key stored where that user can read it would change this, so none is claimed.
`work.json` has no authenticated approval receipt. Already-approved revisions return their
existing result without proof (no write); that is a read of existing state, not an approval.
The proof is returned to the trusted dashboard page only (not to HTTP clients, CLI or MCP) and sent in the HTTP body; it is short-lived, one-time and
bound, but a future step could run the approved action inside the desktop process instead.
