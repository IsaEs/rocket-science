//! Local STDIO MCP adapter. UI and MCP call the exact same typed Confluence operations.
use crate::read_cache::ReadCache;
use crate::{config::TedConfig, confluence::ConfluenceRequest, radar_bridge::RadarBridge};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn tools() -> Vec<Value> {
    let string = || json!({"type":"string"});
    let limit = || json!({"type":"integer","minimum":1,"maximum":100});
    let depth = || json!({"type":"integer","minimum":1,"maximum":3});
    let flag = || json!({"type":"boolean"});
    let mut entries = Vec::new();
    let mut tool = |name: &str, desc: &str, props: Value, required: &[&str], read_only: bool| {
        entries.push(json!({
            "name":format!("ted_confluence_{name}"),"description":desc,
            "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":read_only,"destructiveHint":!read_only,"openWorldHint":true}
        }));
    };
    tool(
        "search",
        "Confluence CQL search.",
        json!({"cql":string(),"limit":limit()}),
        &["cql", "limit"],
        true,
    );
    tool(
        "spaces",
        "List Confluence spaces.",
        json!({"limit":limit()}),
        &["limit"],
        true,
    );
    tool(
        "space",
        "Get one space.",
        json!({"key":string()}),
        &["key"],
        true,
    );
    tool(
        "read",
        "Read page Markdown and storage by ID.",
        json!({"id":string()}),
        &["id"],
        true,
    );
    tool(
        "pull",
        "Copy page to configured local mirror; preserve dirty pages. Children only with explicit choice.",
        json!({"id":string(),"depth":{"type":"integer","minimum":0,"maximum":3},"children":flag()}),
        &["id", "depth", "children"],
        false,
    );
    tool(
        "status",
        "Mirror status. Remote=true requests remote versions for all mirrored pages; use sparingly.",
        json!({"remote":flag()}),
        &["remote"],
        true,
    );
    tool(
        "find",
        "Legacy name: bounded local excerpts only with explicit TED/Radar local mirror opt-in and launch root. Prefer ted_confluence_local_search; limit 1–50.",
        json!({"term":{"type":"string","minLength":1,"maxLength":256},"limit":{"type":"integer","minimum":1,"maximum":50}}),
        &["term", "limit"],
        true,
    );
    tool(
        "graph_build",
        "Build local link graph; optional Jira project keys.",
        json!({"jira_projects":{"type":"array","items":{"type":"string"},"maxItems":25}}),
        &[],
        false,
    );
    tool(
        "graph_neighbors",
        "Graph neighbors of page ID or node ID.",
        json!({"id":string(),"depth":depth()}),
        &["id", "depth"],
        true,
    );
    tool(
        "graph_path",
        "Shortest path in local graph.",
        json!({"from":string(),"to":string()}),
        &["from", "to"],
        true,
    );
    tool("graph_orphans", "Orphan pages.", json!({}), &[], true);
    tool(
        "graph_broken_links",
        "Links absent from local mirror.",
        json!({}),
        &[],
        true,
    );
    tool(
        "wiki_init",
        "Initialize local wiki without replacing existing notes.",
        json!({}),
        &[],
        false,
    );
    tool(
        "wiki_lint",
        "Check source and link consistency.",
        json!({}),
        &[],
        true,
    );
    tool(
        "wiki_stale",
        "List stale wiki references.",
        json!({}),
        &[],
        true,
    );
    tool(
        "migrate_preview",
        "Preview legacy local mirror migration.",
        json!({}),
        &[],
        true,
    );
    tool(
        "migrate_apply",
        "Apply legacy local mirror migration after user approval; backup legacy pages.",
        json!({"confirmed":flag()}),
        &["confirmed"],
        false,
    );
    tool(
        "push_preview",
        "Preview exact version-bound mirror push. Does not write remotely.",
        json!({"id":string()}),
        &["id"],
        true,
    );
    tool(
        "push",
        "Write exact preview to Confluence only with allow_push=true and explicit user approval of the page and preview SHA. No force/removals.",
        json!({"id":string(),"preview_sha256":string(),"confirmed":flag()}),
        &["id", "preview_sha256", "confirmed"],
        false,
    );
    entries.extend(crate::mcp_approvals::tools());
    entries.extend(crate::mcp_compare::tools());
    entries.extend(crate::mcp_pr::tools());
    entries.extend(crate::mcp_monitoring::tools());
    entries.extend(crate::mcp_log_inspection::tools());
    entries.push(crate::agent_inventory::tool());
    entries.push(crate::ui_action_plan::tool());
    entries.push(json!({"name":"ted_doctor_local","description":"Read-only local TED/Radar/Pist installation summary, fixed version checks and Radar doctor (no daemon/network probe). Bounded service/status counts, instance labels and arbitrary version details redacted; no paths, config contents, credentials, writes or remote connection checks.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}));
    entries.push(json!({"name":"ted_worklog_inventory","description":"Read saved local worklog receipt classifications for an exact date; no remote calls, writes, approvals, retry permission, or raw diagnostics.",
        "inputSchema":{"type":"object","properties":{"date":string()},"required":["date"],"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}));
    entries.push(json!({"name":"ted_worklog_reconcile_preview","description":"Read fresh exact positive evidence for one uncertain/blocked saved receipt. Require its saved inventory revision and exact issue; Jira needs an explicit positive worklog ID, Tempo forbids an ID and uses the original marker. Returns a bounded diagnostic and a non-executable proposed local review only for an exact positive uncertain attempt. Never applies, sends or permits retry. No raw payload or remote diagnostics.",
        "inputSchema":{"type":"object","properties":{"date":string(),"issue":string(),"revision":string(),"jira_id":string()},"required":["date","issue","revision"],"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}));
    entries.push(json!({"name":"ted_update_status","description":"Read-only: installed TED version, the last recorded release check (latest tag, source/manifest/target digests and checked target paths, state available/up_to_date/deferred/installed_restart_needed/partial/failed, release notes link) an advisory download-only preparation receipt (not proof of installability) and the terminal host state with running terminal count and authenticated spawn-admission capability (not proof of live update support). Makes no network request, writes nothing, never installs or restarts; installing an update is the user's own action in TED's Settings or `ted update`.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}));
    entries.extend(workspace_tools());
    entries.extend(project_tools());
    entries.extend(crate::mcp_workflow::tools());
    entries.extend(review_session_tools());
    entries.push(json!({"name":"ted_claude_mcp_preview","description":"Preview only the three fixed local TED/Radar/Pist Claude Code user-scope MCP registrations. No server health checks, model calls or other config entries returned.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}));
    entries.push(json!({"name":"ted_claude_mcp_configure","description":"Only after the user reviews the exact preview and explicitly authorizes: add missing fixed TED/Radar/Pist user-scope registrations using native Claude Code CLI. Never overwrite or remove any entry; does not start MCP servers. User must reopen Claude to use them.","inputSchema":{"type":"object","properties":{"preview_id":string(),"confirmed":flag()},"required":["preview_id","confirmed"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}}));
    entries
}
fn review_session_tools() -> Vec<Value> {
    vec![
        json!({"name":"ted_review_session_info","description":"Read one exact generated PR review task and its local Claude binding. Never reads transcripts, calls Bitbucket, or starts Claude.",
            "inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}),
        json!({"name":"ted_review_session_prepare","description":"With explicit user approval, idempotently allocate the separate local Claude UUID for one exact generated review task. Does not launch Claude or publish anything; use TED desktop's explicit terminal start.",
            "inputSchema":{"type":"object","properties":{"id":{"type":"string"},"confirmed":{"type":"boolean"}},"required":["id","confirmed"],"additionalProperties":false},
            "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}}),
    ]
}

fn review_session_call(name: &str, args: Value, state_dir: &Path) -> Result<Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Info {
        id: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Prepare {
        id: String,
        confirmed: bool,
    }
    let store = crate::review_task::Store::new(state_dir);
    let info = match name {
        "ted_review_session_info" => {
            store.session_info(&serde_json::from_value::<Info>(args)?.id)?
        }
        "ted_review_session_prepare" => {
            let req: Prepare = serde_json::from_value(args)?;
            store.prepare_session(&req.id, req.confirmed)?
        }
        _ => bail!("Bilinmeyen TED inceleme oturumu aracı"),
    };
    Ok(serde_json::to_value(info)?)
}
fn workspace_tools() -> Vec<Value> {
    let strg = || json!({"type":"string"});
    let flag = || json!({"type":"boolean"});
    let mut entries = Vec::new();
    let mut tool = |name: &str, desc: &str, props: Value, required: &[&str], read_only: bool| {
        entries.push(json!({
        "name":format!("ted_workspace_{name}"),"description":desc,
        "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":read_only,"destructiveHint":false,"openWorldHint":matches!(name,"issues"|"work_context"|"morning"|"resume"|"development_preflight"|"package_live_proof"|"workflow_readiness")}
    }))
    };
    tool(
        "overview",
        "Günüm: local focus (max three), recent Jira-linked sessions and cached deploy evidence.",
        json!({}),
        &[],
        true,
    );
    tool(
        "live_versions",
        "Read the current shared TED/Radar/Pist service -> production tag/branch list locally via configured Radar. Use the matching ref as the starting baseline for new work; not evidence of an actual deploy. No changes or remote polling.",
        json!({}),
        &[],
        true,
    );
    tool(
        "package_live_proof",
        "Read-only fresh exact package baseline proof: verifies approved analysis/binding, explicit TED agent.repos and Pist clone, exact live key, local tracking ref/tag and two fresh Git ls-remote observations. Only credential-free HTTPS or configured absolute local origin; no fetch, fallback, writes, worktree creation, or deploy/authorization evidence. May contact the configured origin.",
        json!({"key":strg(),"package":strg(),"expected_revision":{"type":"integer","minimum":0},"expected_binding":strg(),"live_key":strg()}),
        &[
            "key",
            "package",
            "expected_revision",
            "expected_binding",
            "live_key",
        ],
        true,
    );
    tool(
        "pist_context",
        "Explicit local Pist running-source observation against the selected TED package binding and verified conventional worktree. Fixed control-file loopback status protocol observation only (client token, not server-process attestation); no start/stop, remote requests, cached status, write/deploy or approval proof. Unknown if unavailable, stale or unverified.",
        json!({"key":strg(),"expected_binding":strg()}),
        &["key", "expected_binding"],
        true,
    );
    tool(
        "workflow_readiness",
        "Read-only exact pre-branch evidence for one reviewed concrete package: rechecks Jira Development Task child/type/service/Content Type, configured non-production epic target and two fresh live/epic ref observations. No branch creation, worktree, PR, deploy, merge, push or provider launch authority. No caller checkout/endpoint.",
        json!({"key":strg(),"package":strg(),"expected_revision":{"type":"integer","minimum":0},"expected_draft_digest":strg(),"expected_binding":strg(),"live_key":strg(),"environment":strg(),"epic_ref":strg(),"expected_epic_sha":strg()}),
        &[
            "key",
            "package",
            "expected_revision",
            "expected_draft_digest",
            "expected_binding",
            "live_key",
            "environment",
            "epic_ref",
        ],
        true,
    );
    tool(
        "issues",
        "Read Jira issues using the default view; optional enabled named filter ID or list_filters=true to discover IDs. Named filters are bounded and fail on incomplete results.",
        json!({"filter":{"type":"string","minLength":1,"maxLength":40},"list_filters":{"type":"boolean"}}),
        &[],
        true,
    );
    tool(
        "morning",
        "Manually collect Jira/PR/Jenkins morning decisions; failures are explicit.",
        json!({}),
        &[],
        true,
    );
    tool(
        "focus_add",
        "Add one Jira key to focus; max 3, never silently replace.",
        json!({"key":strg()}),
        &["key"],
        false,
    );
    tool(
        "focus_remove",
        "Remove focus pin, not Jira work or sessions.",
        json!({"key":strg()}),
        &["key"],
        false,
    );
    tool(
        "work_get",
        "Read saved plan, packages, session IDs and timeline without Jira/network.",
        json!({"key":strg()}),
        &["key"],
        true,
    );
    tool(
        "read_model",
        "WorkReadModelV1: bounded exact local story/package binding, recorded analysis, configured service/repository and PR address only, redacted session facts. External Jira/Git/build/deploy/health/test/ownership unknown; no network, process, write or authorization.",
        json!({"key":{"type":"string","minLength":1,"maxLength":80,"pattern":"^[A-Z][A-Z0-9]*-[1-9][0-9]*$"}}),
        &["key"],
        true,
    );
    tool(
        "agent_audit_timeline",
        "Historical local metadata for exactly one story and local sN session. Recorded session timestamps and matching native/legacy registration receipts only, with a separate bounded issue-only event tail; no live process/owner proof, raw text, write or replay.",
        json!({"key":{"type":"string","minLength":1,"maxLength":80,"pattern":"^[A-Z][A-Z0-9]*-[1-9][0-9]*$"},"session":{"type":"string","pattern":"^s[1-9][0-9]{0,9}$"},"limit":{"type":"integer","minimum":1,"maximum":crate::agent_audit_timeline::MAX_LIMIT}}),
        &["key", "session"],
        true,
    );
    tool(
        "today_queue",
        "Advisory top-five deterministic local Today queue for explicit story keys only. Source SHA/draft and binding digests from WorkReadModelV1; no remote, writes, authority or dispatch.",
        json!({"keys":{"type":"array","items":{"type":"string","minLength":1,"maxLength":80,"pattern":"^[A-Z][A-Z0-9]*-[1-9][0-9]*$"},"minItems":1,"maxItems":crate::work_read_model::today::MAX_STORIES}}),
        &["keys"],
        true,
    );
    let overlap_selection = json!({"type":"object","properties":{"key":{"type":"string","pattern":"^[A-Z][A-Z0-9]*-[1-9][0-9]*$","maxLength":80},"session":{"type":"string","pattern":"^s[1-9][0-9]{0,9}$"}},"required":["key","session"],"additionalProperties":false});
    tool(
        "agent_overlap",
        "Read-only advisory of two explicit recorded story/session bindings to exact configured linked worktrees. Compares only Git staged names versus HEAD, not unstaged, untracked, committed history, process state or exclusive ownership; incomplete evidence unknown. No paths, contents, credentials, network, writes, or takeover.",
        json!({"left":overlap_selection.clone(),"right":overlap_selection}),
        &["left", "right"],
        true,
    );
    tool(
        "development_preflight",
        "Read-only exact Jira development child plan for explicitly configured affected services; requires approved analysis revision and exact draft/package digests from work_get. Read Jira child inventory and create-screen metadata, validate required fields and exact option IDs. Optional require_complete_scope rejects omitted local services and unresolved planning-only rows before remote reads. Never write/create, bind packages, launch or authorize apply.",
        json!({"key":strg(),"services":{"type":"array","items":strg(),"minItems":1,"maxItems":crate::development_preflight::MAX_SERVICES,"uniqueItems":true},"require_complete_scope":flag(),"expected_revision":{"type":"integer","minimum":0},"expected_draft_digest":strg(),"expected_binding":strg()}),
        &[
            "key",
            "services",
            "expected_revision",
            "expected_draft_digest",
            "expected_binding",
        ],
        true,
    );
    tool(
        "project_memory",
        "Bounded local metadata index for exactly one Jira issue: recorded analysis decision revision, packages, sessions and recent event timestamps/kinds; free-form text and provider IDs omitted. No remote, Git, process, or authorization evidence.",
        json!({"key":strg(),"limit":{"type":"integer","minimum":1,"maximum":crate::project_memory::MAX_LIMIT,"default":crate::project_memory::DEFAULT_LIMIT}}),
        &["key"],
        true,
    );
    tool(
        "work_context",
        "Read Jira and local work; optionally fetch linked PRs. Local records available even if Jira is offline.",
        json!({"key":strg(),"include_dev":flag()}),
        &["key"],
        true,
    );
    tool(
        "session_attach",
        "Link current Claude Code UUID (explicit ID preferred after /clear or --continue; otherwise env fallback) and exact local cwd to Jira key, idempotent. Does not read transcripts.",
        json!({"key":strg(),"external_id":strg(),"cwd":strg(),"package":strg(),"repo":strg(),"branch":strg()}),
        &["key", "cwd"],
        false,
    );
    tool(
        "session_prepare",
        "Reserve a distinct Claude or Copilot CLI UUID and local issue workspace. No process, permissions, policy or Jira changes. Start explicitly from TED desktop or resume after user approval.",
        json!({"key":strg(),"provider":{"type":"string","enum":["claude","copilot"]},"cwd":strg()}),
        &["key", "provider"],
        false,
    );
    tool(
        "session_retry",
        "Only after the user confirms startup failed, no conversation was created and old terminal is closed: prepare the exact original CLI UUID again.",
        json!({"key":strg(),"id":strg(),"external_id":strg(),"confirmed":flag()}),
        &["key", "id", "external_id", "confirmed"],
        false,
    );
    tool(
        "copilot_attach",
        "Link an existing Copilot conversation's own opaque ID and exact local cwd to a Jira issue. Optional explicit record_id fills a missing ID/cwd on that legacy Copilot record without changing a known ID or cwd. Never convert that ID to a Claude UUID or read provider transcripts.",
        json!({"key":strg(),"external_id":strg(),"cwd":strg(),"record_id":strg()}),
        &["key", "external_id", "cwd"],
        false,
    );
    tool(
        "handoff_preview",
        "Preview suggested handoff context from local work metadata only; review/edit before copying to Claude. Pass expected_preview to handoff_create for a stale-source/directory guard; it is not proof of human identity or ownership. Never fetch provider transcripts or start Claude.",
        json!({"key":strg(),"source_id":strg()}),
        &["key", "source_id"],
        true,
    );
    tool(
        "handoff_create",
        "After explicit user review and approval, save handoff context and a separate fresh Claude UUID in the Copilot working directory. Supply expected_preview from the reviewed preview to reject changed record, package, analysis or directory identity; omitted legacy callers have no snapshot guarantee. Does not launch an agent or transmit context. Keep secrets out of summary.",
        json!({"key":strg(),"source_id":strg(),"context":strg(),"confirmed":flag(),"expected_preview":strg()}),
        &["key", "source_id", "context", "confirmed"],
        false,
    );
    tool(
        "handoff_retry",
        "Only if the user confirms first startup failed, no Claude conversation was created, and old terminal is closed: prepare first startup again with the same distinct Claude UUID. Does not launch or delete anything.",
        json!({"key":strg(),"id":strg(),"external_id":strg(),"confirmed":flag()}),
        &["key", "id", "external_id", "confirmed"],
        false,
    );
    tool(
        "analysis_get",
        "Read current structured Jira work analysis, exact revision, prepared Claude/Copilot sessions and manually copyable prompts. Check ready and development_mode, not the presence of the historical approval field alone: same-session approvals use analysis.same_session_approval and a matching exact source. same_session_candidate is local target evidence only, not approval or a live session claim. Local only; no Jira/network.",
        json!({"key":strg()}),
        &["key"],
        true,
    );
    tool(
        "analysis_start",
        "Prepare a new Claude or Copilot analysis UUID for any Jira issue, even without a separate analysis task. Optional cwd overrides the default; otherwise reuse a unique existing session directory or the configured standard Jira work/request directory. No process or Jira change; original analysis record is reused.",
        json!({"key":strg(),"cwd":strg(),"provider":{"type":"string","enum":["claude","copilot"]}}),
        &["key"],
        false,
    );
    tool(
        "analysis_save",
        "Save a full, structured analysis draft after collaborating with the user. Read analysis_get first and provide exact expected_revision. No code or Jira changes; edits invalidate older approval. Keep secrets out; optional fields may be empty strings.",
        json!({"key":strg(),"expected_revision":{"type":"integer","minimum":0},"draft":{"type":"object","additionalProperties":false,"properties":{"problem":strg(),"requirements":strg(),"assumptions":strg(),"acceptance_criteria":strg(),"open_questions":strg(),"decisions_risks":strg()},"required":["problem","requirements","assumptions","acceptance_criteria","open_questions","decisions_risks"]}}),
        &["key", "expected_revision", "draft"],
        false,
    );
    tool(
        "analysis_approve",
        "Always fails closed: analysis approval requires the person in the TED native desktop confirmation. A confirmed flag or same-session fingerprint is not authorization. Use analysis_get to read the current draft and instructions; agent cannot approve.",
        json!({"key":strg(),"expected_revision":{"type":"integer","minimum":0},"confirmed":flag(),"accept_questions":flag(),"question_reason":strg(),"provider":{"type":"string","enum":["claude","copilot"]},"mode":{"type":"string","enum":["same_session","new_session"]},"expected_same_session":strg()}),
        &["key", "expected_revision", "confirmed"],
        false,
    );
    tool(
        "analysis_retry",
        "Only if the user confirms first startup failed, no conversation was created and the terminal is closed: prepare the same analysis/development UUID for first startup again. No launch or deletion.",
        json!({"key":strg(),"id":strg(),"external_id":strg(),"confirmed":flag()}),
        &["key", "id", "external_id", "confirmed"],
        false,
    );
    tool(
        "session_checkpoint",
        "Store short progress and next action for linked Claude or Copilot session; Copilot requires explicit provider and external ID. Never save full transcript or secrets.",
        json!({"key":strg(),"external_id":strg(),"summary":strg(),"next_action":strg(),"provider":{"type":"string","enum":["claude","copilot"]}}),
        &["key", "summary", "next_action"],
        false,
    );
    tool(
        "session_end",
        "Mark TED bookkeeping ended, preserve session and transcript; does not stop the provider CLI.",
        json!({"key":strg(),"id":strg()}),
        &["key", "id"],
        false,
    );
    tool(
        "resume_info",
        "Show exact provider resume command (or --session-id for prepared first startup) and original local working directory; no execution.",
        json!({"key":strg(),"id":strg()}),
        &["key", "id"],
        true,
    );
    tool(
        "resume",
        "Open the exact local Claude or Copilot session in a visible Windows terminal only after explicit user approval; prepared handoff or analysis/development session uses its own fresh UUID. Other platforms return instructions. Only fixed startup guidance is sent for a new session; approved development/handoff text stays manual.",
        json!({"key":strg(),"id":strg(),"confirmed":flag()}),
        &["key", "id", "confirmed"],
        false,
    );
    tool(
        "note",
        "Append local note to Jira work timeline.",
        json!({"key":strg(),"text":strg()}),
        &["key", "text"],
        false,
    );
    tool(
        "package_add",
        "Add local work package, not Jira task.",
        json!({"key":strg(),"title":strg(),"repo":strg(),"branch":strg()}),
        &["key", "title"],
        false,
    );
    tool(
        "package_set",
        "Update local status/note/PR URL only; branch binding must be separate after explicit user confirmation, with exact expected_binding from work_get and exact recorded expected_subtask and expected_repo; never guess or self-approve. No Git/Jira writes.",
        json!({"key":strg(),"id":strg(),"status":strg(),"note":strg(),"pr_url":strg(),"branch":strg(),"expected_binding":strg(),"expected_subtask":strg(),"expected_repo":strg(),"confirm_binding":flag()}),
        &["key", "id"],
        false,
    );
    tool(
        "package_review",
        "Only after the user reviews the exact current package list and explicitly confirms. Uses expected_binding from work_get; clears pending package-review state without changing approved analysis or launching anything.",
        json!({"key":strg(),"expected_binding":strg(),"confirm_binding":flag()}),
        &["key", "expected_binding", "confirm_binding"],
        false,
    );
    entries
}
fn project_tools() -> Vec<Value> {
    let mut tools = Vec::new();
    for (action, desc, fields, read_only) in [
        (
            "list",
            "List exact local Jira-linked PIST worktrees using configured Jira parent detail when needed; no scan outside configured project roots or remote writes.",
            vec!["key"],
            true,
        ),
        (
            "inspect",
            "List Git-visible file paths and status of an exact verified worktree; no fetch or Git writes.",
            vec!["key", "tree"],
            true,
        ),
        (
            "read",
            "Read a small UTF-8 regular file in a verified worktree; return revision for conflict-safe save.",
            vec!["key", "tree", "path"],
            true,
        ),
        (
            "diff",
            "Read local Git diff for one changed file in a verified worktree.",
            vec!["key", "tree", "path"],
            true,
        ),
        (
            "baselines",
            "List configured live refs matched to the exact worktree repository; no fetch.",
            vec!["key", "tree"],
            true,
        ),
        (
            "history",
            "Compare selected configured live reference with branch HEAD; list branch-only commits and committed file changes.",
            vec!["key", "tree", "baseline"],
            true,
        ),
        (
            "history_commit",
            "List regular file changes for a commit proven in the selected live-to-HEAD history; merge commits compared to first parent.",
            vec!["key", "tree", "baseline", "base_sha", "head_sha", "commit"],
            true,
        ),
        (
            "history_diff",
            "Read exact committed live-to-HEAD file diff, with unchanged baseline and HEAD.",
            vec!["key", "tree", "baseline", "base_sha", "head_sha", "path"],
            true,
        ),
        (
            "commit_diff",
            "Read one verified commit's regular file diff.",
            vec![
                "key", "tree", "baseline", "base_sha", "head_sha", "commit", "path",
            ],
            true,
        ),
        (
            "structural_diff",
            "Read-only Java/TypeScript syntax symbol comparison of exact configured live→HEAD Git blobs. Does not include uncommitted changes or prove behavioral equivalence; check unsupported/partial/unknown and use normal history_diff.",
            vec!["key", "tree", "baseline", "base_sha", "head_sha", "path"],
            true,
        ),
        (
            "structural_commit_diff",
            "Read-only Java/TypeScript syntax symbol comparison of an exact verified commit and first parent. Immutable Git objects only; unsupported or partial syntax is explicit.",
            vec![
                "key", "tree", "baseline", "base_sha", "head_sha", "commit", "path",
            ],
            true,
        ),
        (
            "review_summary",
            "Read-only PR review summary for the exact configured live→HEAD committed changes: changed Java/TypeScript symbols per file and name-convention test candidates, from immutable Git blobs. Uncommitted changes excluded. Test candidates are path-name matches, never coverage; no impact or call-graph claim. Check status partial/unknown/not_analyzed and use normal history_diff for details.",
            vec!["key", "tree", "baseline", "base_sha", "head_sha"],
            true,
        ),
        (
            "review_commit_summary",
            "Read-only review summary of one exact verified commit against its first parent; same evidence rules and limits as review_summary.",
            vec!["key", "tree", "baseline", "base_sha", "head_sha", "commit"],
            true,
        ),
        (
            "save",
            "Only with explicit user approval of the specific file and edit; recheck exact Jira child evidence and save exact expected revision. Never commit, push, create, delete or modify a different worktree.",
            vec![
                "key",
                "tree",
                "path",
                "expected_revision",
                "content",
                "confirmed",
            ],
            false,
        ),
    ] {
        let props = fields
            .iter()
            .map(|&field| {
                (
                    field.to_owned(),
                    json!({"type":if field=="confirmed"{"boolean"}else{"string"}}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        tools.push(json!({"name":format!("ted_project_{action}"),"description":desc,
          "inputSchema":{"type":"object","properties":props,"required":fields,"additionalProperties":false},
          "annotations":{"readOnlyHint":read_only,"destructiveHint":!read_only,"openWorldHint":true}}));
    }
    // Separate entry: `limit` is optional, unlike the all-required table above.
    tools.push(json!({"name":"ted_project_search_text",
      "description":"Read-only, case-sensitive literal text search (one line, at most 256 bytes) in the allowlisted Java/Rust/TypeScript files of an exact verified worktree. Dirty, untracked and ignored state follow Git; no index, no regex, no symbol claims. Each hit carries path, line and the revision `read` also returns; secret-looking values are masked. Check partial, stale and skipped.",
      "inputSchema":{"type":"object","properties":{
          "key":{"type":"string"},
          "tree":{"type":"string"},
          "query":{"type":"string","minLength":1,"maxLength":256},
          "limit":{"type":"integer","minimum":1,"maximum":200}},
        "required":["key","tree","query"],"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}));
    tools.push(json!({"name":"ted_project_search_symbols",
      "description":"Read-only symbol search (class, interface, enum, record, method, constructor, function, type, namespace) by name in the Java/TypeScript/TSX files of an exact verified worktree. Case-insensitive substring, exact matches first; declarations only (no references, no type resolution, function bodies not entered). Each hit carries path, line, end_line, kind, container, language, dirty and the revision `read` also returns; no source text. Unparsable files and unsupported languages are counted, not guessed: check complete, partial, skipped and unsupported_language_files before concluding a symbol does not exist.",
      "inputSchema":{"type":"object","properties":{
          "key":{"type":"string"},
          "tree":{"type":"string"},
          "query":{"type":"string","minLength":1,"maxLength":128},
          "kind":{"type":"string","enum":["class","interface","enum","record","annotation","type","namespace","method","constructor","function"]},
          "limit":{"type":"integer","minimum":1,"maximum":200}},
        "required":["key","tree","query"],"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}));
    tools.push(json!({"name":"ted_project_impact",
      "description":"Read-only impact and test candidates for one symbol name in the Java/TypeScript/TSX files of an exact verified worktree. Finds the declaration(s) with Tree-sitter, then lists other files that contain the name as a whole word, split into role definition/test/reference, each with evidence (import, word, name_convention), a coarse confidence (medium or low, never high) and lines; no source text. This is name evidence only: not a call graph, not type resolution, not test coverage; a hit can be another symbol, a comment or a string, and callers in other languages, multi-line imports or generated code can be missing. status is unknown when no declaration was found and ambiguous is true when several declarations share the name (all confidence is then low). Check complete, partial and skipped before concluding something is not affected.",
      "inputSchema":{"type":"object","properties":{
          "key":{"type":"string"},
          "tree":{"type":"string"},
          "symbol":{"type":"string","minLength":1,"maxLength":128},
          "limit":{"type":"integer","minimum":1,"maximum":200}},
        "required":["key","tree","symbol"],"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true}}));
    tools
}
async fn call_project(
    name: &str,
    mut args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
    cache: &ReadCache,
) -> Result<Value> {
    if !project_tools().iter().any(|v| v["name"] == name) {
        bail!("Bilinmeyen proje aracı")
    }
    let object = args.as_object_mut().context("arguments bir nesne olmalı")?;
    if object.contains_key("action") {
        bail!("action araç adından belirlenir")
    }
    object.insert(
        "action".into(),
        json!(name.trim_start_matches("ted_project_")),
    );
    let req: crate::project_workspace::Request = serde_json::from_value(args)?;
    crate::project_workspace::execute_request(
        config,
        &RadarBridge::new(&config.radar, cwd),
        cache,
        state_dir,
        req,
        None,
    )
    .await
}

fn decode_workspace(name: &str, mut args: Value) -> Result<crate::workspace::Request> {
    if !workspace_tools().iter().any(|v| v["name"] == name) {
        bail!("Bilinmeyen TED workspace aracı");
    }
    let Some(a) = args.as_object_mut() else {
        bail!("arguments bir nesne olmalı");
    };
    if a.contains_key("action") {
        bail!("action araç adından belirlenir");
    }
    a.insert(
        "action".into(),
        json!(name.trim_start_matches("ted_workspace_")),
    );
    Ok(serde_json::from_value(args)?)
}
fn local_agent_tools() -> [Value; 2] {
    [
        json!({"name":"ted_confluence_local_search","description":"Bounded local mirror excerpts and citations, launch-pinned Radar scope. Never remote.","inputSchema":{"type":"object","properties":{"term":{"type":"string","minLength":1,"maxLength":256},"limit":{"type":"integer","minimum":1,"maximum":50}},"required":["term","limit"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}),
        json!({"name":"ted_confluence_local_page","description":"Bounded line excerpts from an exact local page ID; mirrored version and current content SHA. Never remote.","inputSchema":{"type":"object","properties":{"page_id":{"type":"string","pattern":"^[0-9]{1,30}$"},"start_line":{"type":"integer","minimum":1,"maximum":1000000},"line_count":{"type":"integer","minimum":1,"maximum":100}},"required":["page_id","start_line","line_count"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}),
    ]
}
fn decode(name: &str, mut args: Value) -> Result<ConfluenceRequest> {
    if !name.starts_with("ted_confluence_")
        || !tools()
            .iter()
            .chain(local_agent_tools().iter())
            .any(|v| v["name"] == name)
    {
        bail!("Bilinmeyen TED MCP aracı");
    }
    let Some(a) = args.as_object_mut() else {
        bail!("arguments bir nesne olmalı");
    };
    if a.contains_key("action") {
        bail!("action parametresi araç adından belirlenir");
    }
    a.insert(
        "action".into(),
        json!(name.trim_start_matches("ted_confluence_")),
    );
    Ok(serde_json::from_value(args)?)
}
async fn handle_with_cache(
    line: &str,
    config: &TedConfig,
    config_path: &Path,
    cwd: &Path,
    state_dir: &Path,
    cache: &ReadCache,
    local_scope: Option<&mut crate::confluence_agent::LocalMirrorSession>,
) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => {
            return Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}}),
            );
        }
    };
    let id = req.get("id")?.clone();
    let result = match req["method"].as_str() {
        Some("initialize") => {
            json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"ted","version":env!("CARGO_PKG_VERSION")}})
        }
        Some("ping") => json!({}),
        Some("tools/list") => {
            let mut available = tools();
            if local_scope.is_some() {
                available.extend(local_agent_tools());
            }
            json!({"tools":available})
        }
        Some("tools/call") => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let args = req["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = async {
                if name.starts_with("ted_approvals_") {
                    return crate::mcp_approvals::call(name, args, config, cwd, state_dir).await;
                }
                if name.starts_with("ted_review_session_") {
                    return review_session_call(name, args, state_dir);
                }
                if name == "ted_claude_mcp_preview" {
                    if args.as_object().is_none_or(|a| !a.is_empty()) {
                        bail!("Önizleme herhangi bir argüman kabul etmez");
                    }
                    return Ok(serde_json::to_value(crate::claude_mcp_setup::preview(
                        config,
                        config_path,
                        cwd,
                    )?)?);
                }
                if name == "ted_claude_mcp_configure" {
                    let request: crate::claude_mcp_setup::ApplyRequest =
                        serde_json::from_value(args)?;
                    return Ok(serde_json::to_value(
                        crate::claude_mcp_setup::apply(
                            config,
                            config_path,
                            cwd,
                            state_dir,
                            request,
                        )
                        .await?,
                    )?);
                }
                if crate::mcp_log_inspection::handles(name) {
                    return crate::mcp_log_inspection::call(name, args, config, cwd, state_dir)
                        .await;
                }
                if crate::mcp_monitoring::handles(name) {
                    return crate::mcp_monitoring::call(name, args, config, cwd, state_dir).await;
                }
                if name == "ted_worklog_inventory" {
                    if !args.is_object() {
                        bail!("arguments must be an object");
                    }
                    let request: crate::worklog::InventoryRequest = serde_json::from_value(args)
                        .map_err(|_| {
                            anyhow::anyhow!("Invalid worklog inventory arguments (date required)")
                        })?;
                    let store = crate::worklog::Store::new(state_dir);
                    return Ok(serde_json::to_value(crate::worklog::inventory(
                        &store,
                        &request.date,
                    )?)?);
                }
                if name == "ted_worklog_reconcile_preview" {
                    let request: crate::worklog::RecoveryRequest = serde_json::from_value(args)
                        .map_err(|_| anyhow::anyhow!("Invalid worklog recovery arguments"))?;
                    let store = crate::worklog::Store::new(state_dir);
                    let bridge = RadarBridge::new(&config.radar, cwd);
                    return Ok(serde_json::to_value(
                        crate::worklog::recovery_preview(&bridge, &store, &request).await?,
                    )?);
                }
                if name == "ted_update_status" {
                    if args.as_object().is_none_or(|a| !a.is_empty()) {
                        bail!("ted_update_status accepts no arguments");
                    }
                    return Ok(serde_json::to_value(crate::update::status(state_dir))?);
                }
                if name == "ted_doctor_local" {
                    if args.as_object().is_none_or(|a| !a.is_empty()) {
                        bail!("ted_doctor_local accepts no arguments");
                    }
                    return Ok(serde_json::to_value(crate::doctor::summary(config, config_path, cwd).await)?);
                }
                if name == "ted_ai_ui_preview" {
                    let request: crate::ui_action_plan::PreviewRequest = serde_json::from_value(args)
                        .map_err(|_| anyhow::anyhow!("Invalid AI UI preview arguments"))?;
                    return Ok(serde_json::to_value(crate::ui_action_plan::preview(
                        request.proposal.as_bytes(),
                    )?)?);
                }
                if name == "ted_agent_inventory" {
                    if !args.is_object() {
                        bail!("arguments must be an object");
                    }
                    let request: crate::agent_inventory::Request = serde_json::from_value(args)?;
                    return Ok(serde_json::to_value(crate::agent_inventory::inventory(
                        state_dir, &request,
                    )?)?);
                }
                if crate::mcp_pr::handles(name) {
                    return crate::mcp_pr::call(name, args, config, cwd, state_dir).await;
                }
                if crate::mcp_compare::handles(name) {
                    return crate::mcp_compare::call(name, args, &config.compare).await;
                }
                if name.starts_with("ted_workflow_") {
                    return crate::mcp_workflow::call(name, args, config, cwd, state_dir).await;
                }
                if name.starts_with("ted_project_") {
                    return call_project(name, args, config, cwd, state_dir, cache).await;
                }
                if name.starts_with("ted_workspace_") {
                    return crate::workspace::execute(
                        decode_workspace(name, args)?,
                        config,
                        cwd,
                        state_dir,
                    )
                    .await;
                }
                let request = decode(name, args)?;
                // The legacy find tool must not bypass the new bounded local
                // authority by calling the unredacted desktop Find route.
                let request = match request {
                    ConfluenceRequest::Find { term, limit } => ConfluenceRequest::LocalSearch { term, limit },
                    request => request,
                };
                let _lock = crate::confluence::operation_lock(state_dir)?;
                if request.agent_call()?.is_some() {
                    let scope = local_scope.context("Yerel ajan alıntıları için açık TED/Radar opt-in ve --allow-local-mirror başlangıç onayı gerekli")?;
                    return scope.call(&request).await;
                }
                RadarBridge::new(&config.radar, cwd).confluence(&request, &config.confluence).await
            }
            .await;
            match result {
                Ok(v) => {
                    json!({"content":[{"type":"text","text":serde_json::to_string_pretty(&v).unwrap_or_default()}],"isError":name.starts_with("ted_confluence_") && v["source"] == "local_mirror" && (v["issue_count"].as_u64().unwrap_or(0) > 0 || v["too_large"] == true)})
                }
                Err(e) => {
                    json!({"content":[{"type":"text","text":format!("{e:#}")}],"isError":true})
                }
            }
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
pub async fn run(
    config: &TedConfig,
    config_path: &Path,
    cwd: &Path,
    state_dir: &Path,
    allow_local_mirror: Option<&Path>,
) -> Result<()> {
    let mut scope = match allow_local_mirror {
        Some(root) => {
            Some(crate::confluence_agent::LocalMirrorSession::start(config, cwd, root).await?)
        }
        None => None,
    };
    let cache = ReadCache::new(Duration::from_secs(config.daemon.cache_seconds));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if let Some(response) = handle_with_cache(
            &line,
            config,
            config_path,
            cwd,
            state_dir,
            &cache,
            scope.as_mut(),
        )
        .await
        {
            let mut bytes = serde_json::to_vec(&response)?;
            bytes.push(b'\n');
            out.write_all(&bytes).await?;
            out.flush().await?;
        }
    }
    Ok(())
}
#[cfg(test)]
async fn handle(
    line: &str,
    config: &TedConfig,
    config_path: &Path,
    cwd: &Path,
    state_dir: &Path,
) -> Option<Value> {
    let cache = ReadCache::new(Duration::from_secs(config.daemon.cache_seconds));
    handle_with_cache(line, config, config_path, cwd, state_dir, &cache, None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_session_tools_are_local_exact_and_confirmed() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "20261223-082100-svc-7";
        let dir = tmp.path().join("review-tasks").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"),serde_json::to_vec(&json!({"id":id,"project":"DEMO","repo":"svc","pr":7,"head":"abc","status":"waiting","created_at":"now","dir":dir})).unwrap()).unwrap();
        std::fs::write(dir.join("TASK.md"), format!("# PR review run {id}\n")).unwrap();
        std::fs::write(
            dir.join("input.json"),
            r#"{"project":"DEMO","repo":"svc","pr":7,"head":"abc","files":[]}"#,
        )
        .unwrap();
        assert!(review_session_call("ted_review_session_info",json!({"id":id}),tmp.path()).unwrap()["session"].is_null());
        assert!(
            review_session_call(
                "ted_review_session_prepare",
                json!({"id":id,"confirmed":false}),
                tmp.path()
            )
            .is_err()
        );
        assert!(
            review_session_call(
                "ted_review_session_prepare",
                json!({"id":id,"confirmed":true,"cwd":"other"}),
                tmp.path()
            )
            .is_err()
        );
        let first = review_session_call(
            "ted_review_session_prepare",
            json!({"id":id,"confirmed":true}),
            tmp.path(),
        )
        .unwrap();
        let reopened =
            review_session_call("ted_review_session_info", json!({"id":id}), tmp.path()).unwrap();
        assert_eq!(first["session"], reopened["session"]);
        assert_eq!(first["session"]["launched"], false);
        assert!(
            review_session_call("ted_review_session_launch", json!({"id":id}), tmp.path()).is_err()
        );
    }

    #[tokio::test]
    async fn setup_rpc_rejects_unreviewed_mutation_and_unexpected_arguments_before_config_access() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        let config: TedConfig = toml::from_str(include_str!("../ted.example.toml")).unwrap();
        for (name, args) in [
            ("ted_claude_mcp_preview", json!({"command":"arbitrary"})),
            (
                "ted_claude_mcp_configure",
                json!({"preview_id":"fake","confirmed":false}),
            ),
            (
                "ted_claude_mcp_configure",
                json!({"preview_id":"fake","confirmed":true,"program":"arbitrary"}),
            ),
        ] {
            let request=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
            let r = Box::pin(handle(&request, &config, dir, dir, dir))
                .await
                .unwrap();
            assert_eq!(r["result"]["isError"], true);
        }
        // No setup lock or real profile should be accessed under invalid/denied requests.
        assert!(!dir.join("claude-mcp-setup.lock").exists());
    }

    #[tokio::test]
    async fn copilot_mcp_reserves_and_reads_exact_session_without_launch() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path();
        let mut config: TedConfig = toml::from_str(include_str!("../ted.example.toml")).unwrap();
        let root = dir.join("projects");
        std::fs::create_dir_all(root.join(".worktrees")).unwrap();
        config.agent.session_root = root.clone();
        let call = |name: &str, args: Value| {
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string()
        };
        let key = "DEMO-42";
        for args in [
            json!({"key":key,"provider":"powershell"}),
            json!({"key":key,"provider":"copilot","command":"evil"}),
        ] {
            let request = call("ted_workspace_session_prepare", args);
            let r = Box::pin(handle(&request, &config, dir, dir, dir))
                .await
                .unwrap();
            assert_eq!(r["result"]["isError"], true);
        }
        let request = call(
            "ted_workspace_session_prepare",
            json!({"key":key,"provider":"copilot"}),
        );
        let r = Box::pin(handle(&request, &config, dir, dir, dir))
            .await
            .unwrap();
        assert_eq!(r["result"]["isError"], false);
        let data: Value =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(data["work"]["sessions"][0]["cwd"], json!(root));
        let id = data["id"].as_str().unwrap();
        let uuid = data["work"]["sessions"][0]["external_id"].as_str().unwrap();
        let request = call("ted_workspace_resume_info", json!({"key":key,"id":id}));
        let r = Box::pin(handle(&request, &config, dir, dir, dir))
            .await
            .unwrap();
        let info: Value =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(info["program"], "copilot");
        assert_eq!(info["args"], json!(["--session-id", uuid]));
        assert!(
            info["initial_prompt"]
                .as_str()
                .unwrap()
                .contains("ted_workspace_live_versions")
        );
        let request = call(
            "ted_workspace_resume",
            json!({"key":key,"id":id,"confirmed":false}),
        );
        let r = Box::pin(handle(&request, &config, dir, dir, dir))
            .await
            .unwrap();
        assert_eq!(r["result"]["isError"], true);
    }

    #[tokio::test]
    async fn analysis_json_rpc_stages_current_revision_without_jira() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path();
        let config: TedConfig = toml::from_str(include_str!("../ted.example.toml")).unwrap();
        let call = |name: &str, args: Value| {
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string()
        };
        let invoke = |name: &str, args: Value| {
            let request = call(name, args);
            let config = &config;
            async move {
                Box::pin(handle(&request, config, dir, dir, dir))
                    .await
                    .unwrap()["result"]
                    .clone()
            }
        };
        let data = |v: &Value| {
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let key = "DEMO-14";
        let initial = invoke("ted_workspace_analysis_get", json!({"key":key})).await;
        assert_eq!(initial["isError"], false);
        assert_eq!(data(&initial)["analysis"]["revision"], 0);
        let started = invoke("ted_workspace_analysis_start", json!({"key":key})).await;
        assert_eq!(started["isError"], false);
        let start_id = data(&started)["id"].clone();
        assert_eq!(
            data(&started)["work"]["sessions"][0]["cwd"],
            json!(
                crate::work::Store::new(dir)
                    .dir(key)
                    .unwrap()
                    .join("request")
            )
        );
        let draft = json!({"problem":"Goal","requirements":"Business rule","assumptions":"","acceptance_criteria":"Check observable result","open_questions":"Pending choice","decisions_risks":""});
        assert!(
            decode_workspace(
                "ted_workspace_analysis_save",
                json!({"key":key,"expected_revision":0,"draft":{"problem":"incomplete"}})
            )
            .is_err()
        );
        let saved = invoke(
            "ted_workspace_analysis_save",
            json!({"key":key,"expected_revision":0,"draft":draft}),
        )
        .await;
        assert_eq!(saved["isError"], false);
        let denied=invoke("ted_workspace_analysis_approve",json!({"key":key,"expected_revision":1,"confirmed":false,"accept_questions":true,"question_reason":"risk"})).await;
        assert_eq!(denied["isError"], true);
        let denied = invoke(
            "ted_workspace_analysis_approve",
            json!({"key":key,"expected_revision":1,"confirmed":true}),
        )
        .await;
        assert_eq!(denied["isError"], true);
        let before = std::fs::read(dir.join("work").join(key).join("work.json")).unwrap();
        let denied=invoke("ted_workspace_analysis_approve",json!({"key":key,"expected_revision":1,"confirmed":true,"accept_questions":true,"question_reason":"fixture accepted"})).await;
        assert_eq!(denied["isError"], true);
        assert_eq!(
            std::fs::read(dir.join("work").join(key).join("work.json")).unwrap(),
            before
        );
        // Exercise subsequent MCP reads using the real native proof path in a
        // unit fixture; no proof is obtainable through an MCP command.
        let store = crate::work::Store::new(dir);
        let w = store.load(key).unwrap();
        let review = crate::analysis_work::NativeApproval {
            expected_content_digest: None,
            expected_revision: 1,
            expected_draft_digest: crate::analysis_work::draft_digest(w.analysis.as_ref().unwrap()),
            expected_package_digest: w.package_binding_digest(),
            expected_same_session: None,
            provider: crate::workspace::CliProvider::Claude,
            mode: crate::analysis_work::DevelopmentMode::NewSession,
            accept_questions: true,
            question_reason: "fixture accepted".into(),
        };
        let (binding, _) = store.native_approval_prepare(key, &review).unwrap();
        let proof = crate::approval_proof::mint(binding).unwrap();
        let (_, dev_id) = store.native_approval_apply(key, &review, &proof).unwrap();
        let dev_id = json!(dev_id);
        assert_ne!(start_id, dev_id);
        let spec = invoke("ted_workspace_resume_info", json!({"key":key,"id":dev_id})).await;
        assert_eq!(data(&spec)["args"][0], "--session-id");
        assert_eq!(data(&spec)["args"].as_array().unwrap().len(), 2);
        let info = invoke("ted_workspace_analysis_get", json!({"key":key})).await;
        assert_eq!(data(&info)["ready"], true);
        assert!(
            data(&info)["development_prompt"]
                .as_str()
                .unwrap()
                .contains("fixture accepted")
        );
        let mut changed = draft.clone();
        changed["requirements"] = json!("revised rule");
        assert_eq!(
            invoke(
                "ted_workspace_analysis_save",
                json!({"key":key,"expected_revision":1,"draft":changed})
            )
            .await["isError"],
            false
        );
        assert_eq!(
            invoke("ted_workspace_resume_info", json!({"key":key,"id":dev_id})).await["isError"],
            true
        );
    }

    #[tokio::test]
    async fn copilot_handoff_json_rpc_uses_local_workspace_store() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path();
        let config: TedConfig = toml::from_str(include_str!("../ted.example.toml")).unwrap();
        let call = |name: &str, args: Value| {
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string()
        };
        let invoke = |name: &str, args: Value| {
            let request = call(name, args);
            let config = &config;
            async move {
                Box::pin(handle(&request, config, dir, dir, dir))
                    .await
                    .unwrap()["result"]
                    .clone()
            }
        };
        let payload = |v: &Value| {
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let key = "DEMO-9";
        let linked = invoke(
            "ted_workspace_copilot_attach",
            json!({"key":key,"cwd":dir,"external_id":"opaque-id"}),
        )
        .await;
        assert_eq!(linked["isError"], false);
        let source = payload(&linked)["id"].as_str().unwrap().to_string();
        let preview = invoke(
            "ted_workspace_handoff_preview",
            json!({"key":key,"source_id":source}),
        )
        .await;
        assert_eq!(preview["isError"], false);
        assert_eq!(payload(&preview)["source_external_id"], "opaque-id");
        let token = payload(&preview)["expected_preview"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(token.len(), 64);
        let stale = invoke(
            "ted_workspace_handoff_create",
            json!({"key":key,"source_id":source,"context":"fixture summary","confirmed":true,"expected_preview":"stale"}),
        ).await;
        assert_eq!(stale["isError"], true);
        let denied = invoke(
            "ted_workspace_handoff_create",
            json!({"key":key,"source_id":source,"context":"fixture summary","confirmed":false}),
        )
        .await;
        assert_eq!(denied["isError"], true);
        let created = invoke(
            "ted_workspace_handoff_create",
            json!({"key":key,"source_id":source,"context":"fixture summary","confirmed":true,"expected_preview":token}),
        )
        .await;
        assert_eq!(created["isError"], false);
        let created = payload(&created);
        let target = &created["id"];
        let resume = invoke("ted_workspace_resume_info", json!({"key":key,"id":target})).await;
        assert_eq!(resume["isError"], false);
        let spec = payload(&resume);
        assert_eq!(spec["args"][0], "--session-id");
        assert_eq!(spec["args"].as_array().unwrap().len(), 2);
        assert_ne!(spec["args"][1], "opaque-id");
        let context = invoke("ted_workspace_work_get", json!({"key":key})).await;
        let context = payload(&context);
        assert_eq!(context["work"]["sessions"].as_array().unwrap().len(), 2);
        assert_eq!(
            context["work"]["sessions"][1]["handoff"]["context"],
            "fixture summary"
        );
    }
    #[test]
    fn tools_are_typed_and_not_overridable() {
        let names: Vec<String> = tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "tool names are unique");
        assert!(names.iter().any(|n| n == "ted_epic_pr_check"));
        assert!(names.iter().any(|n| n == "ted_epic_integration_check"));
        assert_eq!(names.len(), 122);
        let doctor = tools()
            .into_iter()
            .find(|t| t["name"] == "ted_doctor_local")
            .unwrap();
        assert_eq!(
            doctor["annotations"],
            json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false})
        );
        assert_eq!(doctor["inputSchema"]["additionalProperties"], false);
        assert_eq!(doctor["inputSchema"]["properties"], json!({}));

        let live_proof = tools()
            .into_iter()
            .find(|t| t["name"] == "ted_workspace_package_live_proof")
            .unwrap();
        assert_eq!(live_proof["annotations"]["readOnlyHint"], true);
        assert_eq!(live_proof["annotations"]["openWorldHint"], true);
        assert_eq!(live_proof["inputSchema"]["additionalProperties"], false);
        let readiness = tools()
            .into_iter()
            .find(|t| t["name"] == "ted_workspace_workflow_readiness")
            .unwrap();
        assert_eq!(readiness["annotations"]["readOnlyHint"], true);
        assert_eq!(readiness["annotations"]["openWorldHint"], true);
        assert_eq!(readiness["annotations"]["destructiveHint"], false);
        assert_eq!(readiness["inputSchema"]["additionalProperties"], false);

        assert!(names.iter().any(|n| n == "ted_workspace_package_set"));
        assert!(names.iter().any(|n| n == "ted_workspace_package_review"));
        assert!(decode_workspace("ted_workspace_focus_add", json!({"key":"DEMO-1"})).is_ok());
        assert!(
            decode_workspace(
                "ted_workspace_focus_add",
                json!({"key":"DEMO-1","action":"resume"})
            )
            .is_err()
        );
        assert!(
            decode(
                "ted_confluence_search",
                json!({"cql":"type=page","limit":10})
            )
            .is_ok()
        );
        assert!(
            decode(
                "ted_confluence_pull",
                json!({"id":"1","children":false,"depth":0,"overwrite_dirty":true})
            )
            .is_err()
        );
        assert!(
            decode(
                "ted_confluence_search",
                json!({"action":"push","cql":"type=page","limit":10})
            )
            .is_err()
        );
        assert!(
            decode_workspace(
                "ted_workspace_copilot_attach",
                json!({"key":"DEMO-1","cwd":"/fixture","external_id":"copilot-opaque"})
            )
            .is_ok()
        );
        assert!(
            decode_workspace(
                "ted_workspace_handoff_preview",
                json!({"key":"DEMO-1","source_id":"s1","command":"shell"})
            )
            .is_err()
        );
        assert!(
            decode_workspace(
                "ted_workspace_handoff_create",
                json!({"key":"DEMO-1","source_id":"s1","context":"summary"})
            )
            .is_err()
        );
        assert!(
            decode_workspace(
                "ted_workspace_handoff_create",
                json!({"key":"DEMO-1","source_id":"s1","context":"summary","confirmed":true})
            )
            .is_ok()
        );
        assert!(decode("ted_confluence_shell", json!({})).is_err());
    }

    #[test]
    fn update_status_tool_is_read_only_and_makes_no_requests() {
        let tool = tools()
            .into_iter()
            .find(|t| t["name"] == "ted_update_status")
            .expect("tool is listed");
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        let dir = tempfile::tempdir().unwrap();
        let status = serde_json::to_value(crate::update::status(dir.path())).unwrap();
        assert_eq!(status["state"], "unknown");
        assert!(!dir.path().join("update-status.json").exists());
    }
}
