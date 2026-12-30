# AI-assisted UI presentation: manual proposal, not an agent loop

This first slice accepts **manually pasted** JSON from any source. It does not
call a model (corporate or public), infer intent from text, read the current
editor, or give instructions from model output any authority. It cannot run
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

No action accepts any parameter, target, selector, reason, confirmation or
other field. Unknown/duplicate JSON fields, repeated actions, unknown versions,
invalid UTF-8, trailing documents, empty plans and oversize inputs fail closed.
The raw proposal is at most 4096 UTF-8 bytes, with 1–3 distinct actions.
No user/model strings are echoed in errors/step descriptions. SHA256 binds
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

Future bounded model/tool routing (e.g., max two rounds/four calls) is separate
roadmap work, not implemented or authorized here. A real corporate model
connection and native disclosure are separate from this manually entered local
preview. Test fixtures use synthetic JSON/state and no company endpoint.
