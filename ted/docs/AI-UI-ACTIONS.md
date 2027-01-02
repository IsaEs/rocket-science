# AI-assisted UI presentation: manual proposal, not an agent loop

The local preview accepts **manually pasted** JSON from any source or a typed proposal returned by the separate, explicitly confirmed voice UI intent classifier. The preview itself never calls a model, infers intent from text, reads the current editor, or gives model output any authority. It cannot run
tools, use shell/PTY, address arbitrary paths/URLs, manipulate approvals,
deploy, start/stop agents, or mutate business state.

```json
{"schema_version":1,"actions":[{"action":"open_output"},{"action":"open_agent_manager"}]}
```

The only actions are:

- `open_output`: show the existing Output panel. It reads a bounded local
  diagnostic snapshot while visible. If a different dock panel or native
  terminal is selected (or a terminal park transition is pending), refuse;
  never invoke the native terminal hide/close/execute callback.
- `close_output`: close only Output; an already closed Output is a no-op, a
  different active panel is refused.
- `open_agent_manager`: navigate the existing bounded recorded-session and
  native process **read-only** inventory screen. No session/process operation.
- `open_today`: navigate the local Today overview only; no review/build
  refresh or deploy check.
- `open_performance`: navigate the report/measurement screen without selecting
  a file, starting a measurement or benchmark.
- `open_live_agents`: navigate Agent Manager with its existing verified-live
  inventory filter, querying local records/OS read evidence only.
- `search_agent_issue`: navigate Agent Manager with its existing exact
  Jira-key filter. Requires exactly one bounded uppercase Jira key,
  e.g. `{"action":"search_agent_issue","issue":"DEMO-42"}`.
  Only locally recorded Jira-linked sessions/runs are read, not Jira.
- `open_output_errors`: open Output with its error result filter, preserving
  the user's existing channel/periodic controls. It has the same dock refusal as
  open_output; denied presentation cannot change a previous filter.

Only search_agent_issue requires the exact issue field (max 100 ASCII bytes); all other actions are parameter-free. No generic target, selector, reason, confirmation or other field is accepted. Unknown/duplicate JSON fields, repeated actions, unknown versions,
invalid UTF-8, trailing documents, empty plans and oversize inputs fail closed.
The raw proposal is at most 4096 UTF-8 bytes, with 1–3 distinct actions.
Only the validated exact issue key is reflected in its search preview; no user/model strings are echoed in errors or step descriptions. SHA256 binds
the exact bytes; changing even whitespace makes the proposal revision different.

The same Rust preview implementation is exposed at:

- `ted agent ui-plan preview < proposal.json` (strict raw UTF-8 stdin; no config).
- MCP `ted_ai_ui_preview`, arguments `{"proposal":"<raw JSON string>"}`.
- Authenticated loopback `POST /api/ai-ui/preview`, same envelope.

The raw string envelope deliberately preserves duplicate **inner** JSON keys
instead of losing them when the generic MCP JSON-RPC envelope is decoded.
All three return a preview only: no apply operation is registered. No proposal
or result is persisted.

In TED, Ayarlar → **AI · Arayüz eylemleri** (also Ctrl+K) has an example and
the complete allowed action list. Preview first; all reviewed steps appear.
Only the native desktop exposes the separate manual presentation adapter.
Check the explicit human-review box, then click **one** specific action.
The UI revalidates the exact raw proposal before presenting that action; a
changed revision/step, input edit, cancellation, late result or navigation
invalidates application. Replaying an already applied step is disabled within
the reviewed proposal. Each remaining step requires a new human confirmation;
navigating away discards it. There is no "apply all", model-controlled
confirmation, terminal action, background automation or remote request.
Ordinary browser mode supports preview only.

The separate voice intent classifier uses the existing configured internal model, and the local microphone/STT pipeline. Only an explicitly confirmed transcript plus fixed instructions is sent; search requires that one distinct whole exact issue key appears in the transcript and matches the proposal. No generic model/tool routing. Real Windows microphone and configured-model acceptance is separate. Test fixtures use synthetic JSON/state and no company endpoint.
