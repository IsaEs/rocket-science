# Internal AI: opt-in text chat (slice 1)

The configured `[agent.ai]` gateway and model/environment references are shared with the
existing launcher, but this command does not launch an agent, run a prompt-improvement
workflow, inspect a workspace, invoke tools, modify application state, or persist chat history.

## Operation contract

| Surface | State |
|---|---|
| Rust `internal_ai::chat` | Explicit caller-approved text only |
| CLI `ted agent chat --config PATH [--model NAME] --send` | Gated, default off; UTF-8 stdin, JSON stdout |
| MCP/daemon HTTP | Held: no network dispatch surface |
| Windows native UI (prompt improvement only) | Explicit compact original and target OS confirmation; shared digest-bound guarded text comparison |
| Agent/terminal dispatch | Not available |

This is **external data disclosure (POST)**, not a read-only operation. The CLI flag is the
caller's explicit instruction to transmit, not proof of a native human approval. Enabling
the config flag alone does not authorize a call or automated dispatch. Applications should
show the exact text and destination, collect a distinct user confirmation, and discard a
stale response if the selected draft/terminal changes. No MCP tool or HTTP route is added.

## Boundaries

- Existing gateway base, exact listed model, and token environment reference; no default
  public endpoint, discovery, URL override from text, arbitrary tool, or request history.
  `text_chat_enabled` is false by default and independent of agent launcher config.
- Canonical HTTPS base (no userinfo, query, fragments, escaped paths or traversal).
  System curl, OS TLS verification, explicit no proxy/redirect/retry, no curlrc,
  scrubbed environment, trusted executable directory. Request via stdin config; no
  credential or prompt in curl argv; no stderr or request/response dump. TED error
  logs record only a fixed text-chat failure label (no argv or diagnostic). No custom
  CA/proxy or insecure TLS bypass. Configured endpoint is the only recipient.
- UTF-8 prompt 64 KiB, bounded encoded request (512 KiB), model output budget 1024 tokens,
  transport 1 MiB response cap with streamed byte bound even on old curl; 10s connect,
  30s curl max, 35s outer deadline. No stream/SSE or decoding of compressed replies.
- Exactly one assistant choice, index 0, finish_reason=stop, text content, no tools
  or function request; duplicate decision fields fail typed decoding. Control characters
  other than newline/tab/CR and literal configured credential echo denied. Never display
  a partial result. Other sensitive content or encoded echoes cannot be recognized
  reliably; users must review what they send and any returned data before sharing.
- Drop/cancel/deadline kills the curl child. Errors are fixed diagnostics (HTTP status
  code only for refused HTTP response). Cancellation is not a server-side rollback;
  a request may already have arrived, so ambiguous outcomes are not retried.

The CLI reads one accepted configuration snapshot; changing its file during the
request cannot redirect the in-flight call. A cancelled caller receives no reply;
a later UI integration must additionally fence results against current draft identity.

The local tests exercise system curl against literal loopback HTTP **only inside the test
build**, including success, wire payload, redirect refusal, 401/429/500, body cap,
truncation, tool/credential refusal, and cancellation. The actual compiled CLI rejects
plaintext even for loopback. They are not tests of the company's gateway or an approved
TLS certificate, and no existing user token or network endpoint is required.
