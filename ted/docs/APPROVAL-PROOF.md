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
- **Only the dashboard mints.** The Tauri command `analysis_approval_proof` is allowed only
  for the `ted-main-ui` webview on `http://127.0.0.1:*/` (`capabilities/dashboard.json`) and
  re-checks the webview label and URL. CLI, stdio MCP and HTTP clients cannot call it.
- **Bound.** `binding(purpose, parts)` hashes the action name plus every value the person saw.
  For analysis approval: key, revision, SHA-256 of the canonical draft JSON, provider, mode
  and the analysis session id. A different value, another feature's purpose, replay or expiry
  all fail and burn the proof.
- **Fail closed.** `ted work analysis approve`, MCP `analysis_approve` and HTTP without a valid
  proof write nothing. Other processes have an empty table, so they can never succeed. Without
  the desktop window (browser or headless) there is no approval.

## Attaching another action (#111, #138, #139, #140)

1. Choose a `purpose` string (`worklog.send`, `jira.apply`, ...) and the exact values the
   person approves; build `approval_proof::binding(purpose, &[...])` in one function used by
   both sides, from the stored state, not from client input.
2. Add a Tauri command next to `analysis_approval_proof` (copy its window check), list it in
   `build.rs`, and add its `allow-...` permission to `capabilities/dashboard.json`. The UI calls
   `window.__TAURI__.core.invoke(...)` on the user's click and sends the returned proof in the
   HTTP request body (`proof`).
3. In the daemon handler, call `approval_proof::redeem(proof, binding)` after all validation and
   before the first write or outbound call. Re-check state under the existing lock after
   redeem if the action can race (approval vs dispatch): the binding covers the content, the
   lock covers the order.
4. Remove the agent-reachable `confirmed`/`--yes` shortcut for that action (keep the field
   for compatibility, but ignore it) and make MCP strip `proof` from tool input.
5. Tests: no proof, forged proof, another purpose/provider/mode/revision/content, replay,
   expiry, and CLI/MCP/HTTP each failing without writes (see `tests/analysis_mode_parity.rs`
   and `approval_proof::tests`). `Proof::AutoMint` in `analysis_work.rs` is a test-only shortcut.

Not covered: malicious code running inside the dashboard page itself, or an agent that drives
the desktop UI with computer use.
