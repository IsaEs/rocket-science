# Agent audit timeline (v1, read-only)

An explicitly requested local session record, not an agent activity monitor:

- CLI: `ted work --config ted.toml agent-audit-timeline DEMO-1 s1 --limit 30`
- MCP: `ted_workspace_agent_audit_timeline` with `{"key":"DEMO-1","session":"s1","limit":30}`
- Existing authenticated HTTP workspace: POST `/api/workspace` with `{"action":"agent_audit_timeline","key":"DEMO-1","session":"s1","limit":30}`.

Selection is an exact canonical Jira key and local record ID (not provider UUID). A missing, duplicate, unreadable, changed, oversized or mismatched work record never produces claimed session history. `session_events` sorts saved timestamps oldest-first with source and evidence kind. Work record creation, activity and close fields refer only to the local record. A uniquely bound native registration can add its saved registration/end fields. A legacy launcher receipt must link both ways to the selected story/session and exact recorded cwd. Launcher outcomes are recorded status, not current process exit or health. No missing event is invented and invalid chronology is explicit. All sources share one initial UTC observation cutoff; future dates suppress the corresponding source chronology (no clock-skew allowance or inferred progress).

`issue_context` is **separate**: legacy JSONL has no trustworthy typed session identifier, so no text is interpreted as a session claim. Only the bounded last physical tail (256 KiB and 1–100 complete events, default 30, sorted by recorded timestamps) is shown with file-relative byte offsets and omitted/invalid/partial indicators. Future rows within the selected bounded row set are excluded and counted as partial context. Session events are at most seven; issue context limit applies only to the separate context. Stable per-file reads reject link/reparse/hard-link sources; changed selected work bytes invalidate the assembled view. These are local observations, not an atomic transaction, tamper-proof history or proof of an exclusive writer.

Live process and owner state are unknown; transactional owner-generation receipts are not enabled in the runtime. Future authenticated ownership decisions need a separate design and approval. This first slice does not add a store or writer, and does not read provider histories, logs, output, prompts, arbitrary worktrees, Git or network. It exposes no provider UUID, cwd, process ID/token, command, raw event text or credentials. No automatic action, retention, replay or UI migration.
