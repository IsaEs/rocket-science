# Operation parity (P0 audit)

Static inventory of authenticated TED HTTP routes and typed request variants at main
`04b4ac8bd5b64ada4022375e4313491d1307835e` plus local integration of #119, #138, #139 and #140 (both approval branches share frozen #146), #142, #147/#152, #149 and #158. This inventory is review evidence, not a release authorization.
A domain operation must be reachable without clicking the UI; this does **not**
mean every desktop pixel, raw credential, shell command or process handle must
be exposed to agents. All surfaces must preserve configured boundaries,
explicit user consent, immutable revisions and existing approval gates. Direct
lower-level Radar writes do not prove parity for hardened TED operations.

**Legend:** shared = same operation/domain (response wrappers may differ);
qualified = a meaningful subset or distinct daemon cache/job side effect;
gap = missing or incomplete operation, not claimed finished; native = desktop/
local-only presentation or native process/admin boundary; separate = tracked in
parallel P0 branch and not counted as implemented here; multiplexed = see action
table. Dashes mean no matching audited adapter. CLI names are sketches: pass
the documented config/cwd and other required arguments (`--help`). No live
company endpoint was contacted for this audit.

## TED HTTP

| Method / path | CLI | MCP | Status | Boundary |
| --- | --- | --- | --- | --- |
| `GET /api/status` | — | — | native | Running desktop daemon status |
| `GET /api/output` | — | — | gap | Bounded daemon operation log is not accessible independently |
| `GET /api/activity` | — | — | gap | Runtime activity aggregate; not same as recorded agent inventory |
| `GET /api/issues` | ted issues / workspace | ted_workspace_issues | qualified | Domain issue list, UI adds cached metadata |
| `GET /api/morning` | ted morning / workspace | ted_workspace_morning | qualified | Fresh collection vs cached UI presentation |
| `POST /api/workspace` | ted workspace | ted_workspace_* | multiplexed | See workspace actions below |
| `POST /api/project` | ted project | ted_project_* | multiplexed | See project actions below |
| `GET /api/issues/{key}` | ted workspace work_context | ted_workspace_work_context | qualified | Exact Jira context, not identical enriched card |
| `GET /api/issues/{key}/dev` | ted workspace work_context (include_dev=true) | ted_workspace_work_context | qualified | Domain context; not identical standalone UI response |
| `GET /api/work/{key}` | ted work show / workspace work_get | ted_workspace_work_get | shared | Same local work record |
| `POST /api/work/{key}/packages/{id}` | ted work package set | ted_workspace_package_set | shared | Local metadata only |
| `POST /api/work/{key}/notes` | ted work note | ted_workspace_note | shared | Local metadata only |
| `GET /api/worklog/{date}` | ted worklog show | — | gap | Existing local draft; new recovery inventory is metadata only |
| `PUT /api/worklog/{date}` | — | — | gap | Existing draft edit not covered by recovery adapters |
| `GET /api/worklog/{date}/logged` | — | — | gap | Read actual logged entries |
| `POST /api/worklog/{date}/prepare` | ted worklog prepare | — | gap | Draft is not publication |
| `GET /api/worklog/{date}/preview` | ted worklog preview | — | gap | Exact send preview separate from correction/reconciliation preview |
| `GET /api/worklog/{date}/inventory` | ted worklog inventory | ted_worklog_inventory | shared | Bounded safe local receipt metadata; no remote call |
| `POST /api/worklog/{date}/reconcile/preview` | ted worklog reconcile-preview | ted_worklog_reconcile_preview | shared | Fresh bounded positive proof; unknown remains blocked |
| `POST /api/worklog/{date}/reconcile/apply` | ted worklog reconcile-apply (denied) | ted_worklog_reconcile_apply (denied) | native | One-time native human proof required by HTTP; local-only persistence |
| `POST /api/worklog/{date}/correct/preview` | ted worklog correct-preview | ted_worklog_correct_preview | shared | Verified no-dispatch receipt only |
| `POST /api/worklog/{date}/correct/apply` | ted worklog correct-apply (denied) | ted_worklog_correct_apply (denied) | native | One-time native human proof required by HTTP; actual send remains separate |
| `POST /api/worklog/{date}/send` | ted worklog send --expected --yes | — | gap | Existing send remains separate; no direct Radar call as substitute |
| `GET /api/sessions/{date}` | — | — | gap | Daily tracking events, not provider sessions |
| `POST /api/sessions/{date}` | — | — | gap | Daily tracking event |
| `DELETE /api/sessions/{date}/{id}` | — | — | gap | Daily tracking removal |
| `POST /api/sessions/{date}/{id}/apply` | — | — | gap | Apply daily tracking to draft |
| `GET /api/settings` | local TOML | — | native | Desktop appearance and settings |
| `PUT /api/settings` | local TOML | — | native | Desktop appearance and settings |
| `GET /api/config` | local TOML | — | native | Raw config may contain credentials |
| `PUT /api/config` | local TOML | — | gap | Local admin edit; need sanitized typed revisioned adapter, not raw TOML MCP |
| `GET /api/doctor` | radar doctor (partial) | — | gap | TED runtime diagnostics |
| `POST /api/doctor/connections` | radar doctor (partial) | — | gap | TED configured connection test |
| `POST /api/config/validate` | ted config validate | — | gap | Local validation; no raw config to agents |
| `POST /api/config/fields` | local TOML | — | gap | Structured admin form |
| `POST /api/config/apply` | local TOML | — | gap | Revision and secret-preserving admin edits |
| `GET /api/config/claude-mcp` | ted claude-mcp preview | ted_claude_mcp_preview | shared | Fixed local registration only |
| `POST /api/config/claude-mcp` | ted claude-mcp configure | ted_claude_mcp_configure | shared | Exact preview and explicit confirmation |
| `POST /api/support/bundle` | ted support bundle | — | native | Local support file; never uploads |
| `GET /api/deploy` | ted deploy status | ted_deploy_status | qualified | Fresh read vs cached daemon state |
| `POST /api/deploy/refresh` | ted deploy status | ted_deploy_status | qualified | No cache writes or notifications in CLI/MCP |
| `POST /api/deploy/{env}/{key}/check` | ted deploy check ENV KEY | ted_deploy_check | qualified | Same exact task read; CLI/MCP do not persist observation |
| `POST /api/deploy/{env}/{key}` | ted deploy run ENV KEY --yes | — | gap | Remote mutation needs exact preview/gate; no MCP bypass added |
| `GET /api/jenkins` | ted jenkins status | ted_jenkins_status | qualified | Fresh configured status vs cached UI |
| `POST /api/jenkins/refresh` | ted jenkins status | ted_jenkins_status | qualified | No scheduler side effects |
| `GET /api/jenkins/log` | ted jenkins log | ted_jenkins_log | shared | Exact job/build allowlist, bounded masking |
| `GET /api/live` | ted live list / workspace live_versions | ted_workspace_live_versions | shared | Local baseline evidence, not actual deploy |
| `PUT /api/live/{service}` | ted live set/unset | — | gap | Local config mutation; needs explicit confirmation |
| `GET /api/releases/check` | ted releases last | — | gap | Local report read |
| `POST /api/releases/check` | ted releases check | — | gap | Read Bitbucket, persist report |
| `GET /api/triage` | ted triage status/show | — | gap | CLI local run scores, no identical MCP view |
| `GET /api/pods` | ted pods list | ted_pods_list | shared | Bounded configured Radar service |
| `GET /api/pods/logs` | ted pods logs | ted_pods_logs | shared | Exact pod/container, bounded |
| `GET /api/pods/exceptions` | ted pods exceptions | ted_pods_exceptions | shared | Bounded exception grouping |
| `GET /api/confluence/config` | — | — | gap | Sanitized configured mirror status |
| `POST /api/confluence` | radar confluence (qualified) | ted_confluence_* | multiplexed | See Confluence actions below |
| `GET /api/files` | — | — | gap | Global configured file browser differs from issue-verified Explorer |
| `GET /api/files/read` | — | — | gap | Global configured file browser; path boundary review needed |
| `POST /api/files/open` | native file manager | — | native | Desktop presentation |
| `GET /api/agent` | ted agent tasks/runs/models | — | gap | MCP inventory is a different bounded view |
| `GET /api/agent/inventory` | ted agent inventory | ted_agent_inventory | shared | Bounded recorded identity and state |
| `POST /api/agent/runs` | ted agent run | — | native | Configured executable launch; no unrestricted MCP process runner |
| `GET /api/agent/runs/{id}/log` | ted agent log | — | gap | Run log separate from metadata; needs bounded redaction |
| `POST /api/agent/runs/{id}/stop` | ted agent stop | — | native | Native process lifecycle, not generic MCP kill |
| `GET /api/trace/config` | ted log-inspect trace-config | ted_trace_config | qualified | NEW: CLI/MCP opt-in fields and stream IDs only |
| `POST /api/trace/search` | ted trace | ted_trace_search | qualified | NEW: aggregate only, explicit environment/stream opt-in and total deadline |
| `GET /api/analyzer/config` | ted log-inspect analyzer-config | ted_analyzer_config | qualified | NEW: CLI/MCP query IDs only; no labels, descriptions or query text |
| `POST /api/analyzer/queries` | — | — | gap | Local edit; need revision/confirmation contract |
| `DELETE /api/analyzer/queries/{id}` | — | — | gap | Local delete; need revision/confirmation contract |
| `POST /api/analyzer/run` | ted analyze | ted_analyzer_run | qualified | NEW: MCP aggregate only, 30s deadline; no persistent desktop job |
| `GET /api/analyzer/jobs/{id}` | — | — | native | Desktop job poll; synchronous external read |
| `POST /api/analyzer/jobs/{id}/cancel` | — | — | native | Desktop job cancellation |
| `GET /api/analyzer/reports` | ted log-inspect reports | ted_analyzer_reports | qualified | NEW: CLI/MCP opt-in report IDs/counts only; no names/notes |
| `POST /api/analyzer/reports` | — | — | gap | Local write; no saved report mutation newly exposed |
| `GET /api/analyzer/reports/{id}` | ted log-inspect report ID | ted_analyzer_report | qualified | NEW: CLI/MCP numeric report ID, opted-in count/status only |
| `PATCH /api/analyzer/reports/{id}` | — | — | gap | Local status/note revision fence needed |
| `DELETE /api/analyzer/reports/{id}` | — | — | gap | Local deletion confirmation fence needed |
| `GET /api/prs` | ted pr list | ted_pr_list | shared | Exact configured user list |
| `GET /api/prs/{project}/{repo}/{id}` | ted pr show | ted_pr_detail | shared | Exact PR |
| `GET /api/prs/{project}/{repo}/{id}/diff` | ted pr diff | ted_pr_diff | shared | Exact PR diff |
| `GET /api/prs-diff-filter` | — | — | native | UI hide/show filter only |
| `GET /api/prs/{project}/{repo}/{id}/drafts` | ted pr drafts | ted_pr_drafts | shared | Local draft read |
| `PUT /api/prs/{project}/{repo}/{id}/drafts` | ted review submit (partial) | — | gap | Local draft edit, not exact same revision contract |
| `GET /api/prs/{project}/{repo}/{id}/drafts/task` | ted review status (partial) | ted_review_session_info (partial) | qualified | Review session identity, not exact PR-key query |
| `POST /api/prs/{project}/{repo}/{id}/drafts/task` | ted review prepare | ted_review_session_prepare (partial) | gap | MCP prepares binding of an already generated task, not PR-key generation |
| `POST /api/prs/{project}/{repo}/{id}/drafts/publish-preview` | ted pr publish-preview | ted_pr_publish_preview | shared | Exact actor/head/anchor/draft preview |
| `POST /api/prs/{project}/{repo}/{id}/drafts/publish` | ted pr publish --expected --yes | ted_pr_publish | shared | Exact preview, explicit consent; no retry of uncertain send |
| `GET /api/prs/{project}/{repo}/{id}/approve-preview` | ted pr approve-preview | ted_pr_approve_preview | shared | Exact actor/source/target |
| `POST /api/prs/{project}/{repo}/{id}/approve` | ted pr approve --expected --yes | ted_pr_approve | shared | No merge |
| `GET /api/approvals` | ted approvals list | ted_approvals_list | shared | Approval queue |
| `GET /api/approvals/{id}` | ted approvals show | ted_approvals_show | shared | Exact preview |
| `POST /api/approvals/{id}/approve` | ted approvals approve --expected --yes | ted_approvals_approve | shared | Binds exact reviewed payload |
| `POST /api/approvals/{id}/reject` | ted approvals reject | ted_approvals_reject | shared | No publication |
| `POST /api/approvals/{id}/edit` | ted approvals edit | ted_approvals_edit | shared | Revision-bound local edit |
| `GET /api/workflow-runs` | ted workflow list | ted_workflow_list | shared | Stored exact run |
| `GET /api/workflow-runs/{id}` | ted workflow status | ted_workflow_status | shared | Stored exact run |
| `POST /api/workflow-runs/{id}/resume` | ted workflow resume --yes | ted_workflow_resume | shared | Configured run; existing approval steps |
| `POST /api/workflow-runs/{id}/abandon` | ted workflow abandon --yes | ted_workflow_abandon | shared | Preserve files |
| `POST /api/workflow/trigger` | ted workflow start --yes | ted_workflow_start | shared | Configured trigger only |
| `GET /api/workflow/triggers` | ted workflow triggers | ted_workflow_triggers | shared | Configured trigger list |
| `GET /api/pr-gate` | ted pr gate --dry-run (partial) | — | gap | Cached state differs from policy evaluation |
| `POST /api/pr-gate/run` | ted pr gate | — | gap | Policy-bound automatic remote approval within configured weekday/time window; no generic approval bypass |
| `POST /api/epic-pr/check` | ted pr epic-check | ted_epic_pr_check | shared | Read-only technical advisory, exact allow-list; deployment mapping unknown, allowed=false, no merge/push/deploy authorization |
| `GET /api/compare/config` | — | — | gap | Sanitized service/comparison choices |
| `GET /api/compare/index` | — | — | gap | Configured index status |
| `GET /api/compare/overview` | ted compare overview | — | gap | Read-only summary candidate |
| `GET /api/compare/gitdetail/{service}/{comparison}/{side}` | ted compare git-state (partial) | ted_compare_git_state (partial) | qualified | State, not identical commit detail |
| `GET /api/compare/diff/{service}/{comparison}` | ted compare diff | — | gap | Mask secrets regardless of local mask toggle before extension |
| `POST /api/compare/apply` | ted compare apply --dry-run | — | gap | Local write requires preview identity and delete gate |
| `POST /api/compare/save-lines` | — | — | gap | Revisioned masked line editing |
| `GET /api/compare/git/{service}/{comparison}/{side}` | ted compare git-state | ted_compare_git_state | shared | Configured side only |
| `POST /api/compare/git/{service}/{comparison}/{side}` | ted compare git | ted_compare_git_apply (subset) | qualified | Stash/conflict allowlist; UI other Git actions intentionally not widened |
| `GET /api/compare/git/{service}/{comparison}/{side}/conflict` | ted compare git conflicts | ted_compare_git_conflicts | shared | Masked conflict blocks |
| `POST /api/compare/git/{service}/{comparison}/{side}/preview` | ted compare git --dry-run | ted_compare_git_preview | shared | Existing allowlisted local Git write previews |
| `GET /api/compare/story/{key}` | ted compare story | — | gap | Read story config key evidence |
| `GET /api/compare/history` | ted compare history | — | gap | Read local history |
| `POST /api/compare/history/{id}/undo` | ted compare undo | — | gap | Local restore needs exact history and confirmation |
| `GET /api/compare/exclusions` | — | — | gap | Local rules read |
| `PUT /api/compare/exclusions` | ted compare import-exclusions (partial) | — | gap | Local rule replacement differs from import |

## Workspace actions

CLI adapter: `ted workspace --config CONFIG --cwd CWD --request REQUEST.json [--yes]`. Standard input is `--request -`; exact UTF-8 JSON, max 64 KiB. Use `action` and the typed variant fields. Only nondestructive SessionPrepare is permitted with `--yes`; all other mutations are withheld pending a shared human-approval contract. No self-asserted flag is treated as human proof.

| Action | CLI | MCP | Status | Boundary |
| --- | --- | --- | --- | --- |
| `workspace:overview` | workspace | ted_workspace_overview | shared | Existing domain |
| `workspace:live_versions` | workspace | ted_workspace_live_versions | shared | Existing domain |
| `workspace:issues` | workspace | ted_workspace_issues | shared | Existing domain |
| `workspace:morning` | workspace | ted_workspace_morning | shared | Existing domain |
| `workspace:focus_add` | — (interim) | ted_workspace_focus_add | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:focus_remove` | — (interim) | ted_workspace_focus_remove | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:work_get` | workspace | ted_workspace_work_get | shared | Existing domain |
| `workspace:project_memory` | workspace / work memory | ted_workspace_project_memory | shared | Bounded redacted metadata |
| `workspace:work_context` | workspace | ted_workspace_work_context | shared | Existing domain |
| `workspace:development_preflight` | ted work development-preflight | ted_workspace_development_preflight | shared | Exact approved-analysis/service/Jira child/live SHA/deploy target read-only evidence |
| `workspace:development_apply` | ted work development-apply (denied) | ted_workspace_development_apply (denied) | native | Exact native human proof, fresh scope/local dispatch lock/single-writer invariant; no Git, deploy or merge |
| `workspace:session_attach` | — (interim) | ted_workspace_session_attach | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:session_prepare` | workspace | ted_workspace_session_prepare | shared | Local bookkeeping only; no native launch |
| `workspace:session_retry` | — (interim) | ted_workspace_session_retry | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:copilot_attach` | — (interim) | ted_workspace_copilot_attach | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:handoff_preview` | workspace | ted_workspace_handoff_preview | shared | Existing domain |
| `workspace:handoff_create` | — (interim) | ted_workspace_handoff_create | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:handoff_retry` | — (interim) | ted_workspace_handoff_retry | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:analysis_get` | ted work analysis get | ted_workspace_analysis_get | shared | Exact existing local analysis and approval read |
| `workspace:analysis_start` | ted work analysis start | ted_workspace_analysis_start | shared | Prepare analysis metadata; no native launch |
| `workspace:analysis_save` | ted work analysis save | ted_workspace_analysis_save | shared | Exact draft revision; no implicit approval |
| `workspace:analysis_approve` | ted work analysis approve (denied) | ted_workspace_analysis_approve (denied) | native | Actual approval requires one-time desktop human proof; no self-approval flag |
| `workspace:analysis_retry` | ted work analysis retry | ted_workspace_analysis_retry | shared | Existing explicitly confirmed local retry metadata; no native launch |
| `workspace:session_checkpoint` | — (interim) | ted_workspace_session_checkpoint | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:session_end` | — (interim) | ted_workspace_session_end | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:resume_info` | workspace | ted_workspace_resume_info | shared | Existing domain |
| `workspace:resume` | resume_info (instructions only) | ted_workspace_resume | native | Existing explicitly confirmed native Windows terminal; no new launch adapter |
| `workspace:note` | — (interim) | ted_workspace_note | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:package_add` | — (interim) | ted_workspace_package_add | gap | Await shared human approval contract; existing MCP/HTTP unchanged |
| `workspace:package_set` | — (interim) | ted_workspace_package_set | gap | Await shared human approval contract; existing MCP/HTTP unchanged |

## Project actions

Use `ted project --config CONFIG --key JIRA <subcommand>` for verified issue-linked worktrees. Save requires exact file revision and confirmation; history/diff must bind exact base/head.

| Action | CLI | MCP | Status | Boundary |
| --- | --- | --- | --- | --- |
| `project:list` | project list | ted_project_list | shared | Existing verified issue/worktree domain |
| `project:inspect` | project inspect | ted_project_inspect | shared | Existing verified issue/worktree domain |
| `project:read` | project read | ted_project_read | shared | Existing verified issue/worktree domain |
| `project:diff` | project diff | ted_project_diff | shared | Existing verified issue/worktree domain |
| `project:search_text` | project search-text | ted_project_search_text | shared | Existing verified issue/worktree domain |
| `project:search_symbols` | project search-symbols | ted_project_search_symbols | shared | Existing verified issue/worktree domain |
| `project:impact` | project impact | ted_project_impact | shared | Existing verified issue/worktree domain |
| `project:save` | project save | ted_project_save | shared | Existing verified issue/worktree domain |
| `project:open_editor` | native editor | — | native | Desktop presentation only |
| `project:baselines` | project baselines | ted_project_baselines | shared | Existing verified issue/worktree domain |
| `project:history` | project history | ted_project_history | shared | Existing verified issue/worktree domain |
| `project:history_commit` | project history-commit | ted_project_history_commit | shared | Existing verified issue/worktree domain |
| `project:history_diff` | project history-diff | ted_project_history_diff | shared | Existing verified issue/worktree domain |
| `project:commit_diff` | project commit-diff | ted_project_commit_diff | shared | Existing verified issue/worktree domain |
| `project:structural_diff` | project structural-diff | ted_project_structural_diff | shared | Existing verified issue/worktree domain |
| `project:structural_commit_diff` | project structural-commit-diff | ted_project_structural_commit_diff | shared | Existing verified issue/worktree domain |
| `project:review_summary` | project review-summary | ted_project_review_summary | shared | Existing verified issue/worktree domain |
| `project:review_commit_summary` | project review-commit-summary | ted_project_review_commit_summary | shared | Existing verified issue/worktree domain |

## Confluence actions

Radar CLI offers mirror operations, but direct CLI profile/mirror selection is not the same as the TED configured mirror and shared operation lock. Do not use direct writes to sidestep TED's exact preview/allow_push/confirmation gate.

| Action | CLI | MCP | Status | Boundary |
| --- | --- | --- | --- | --- |
| `confluence:search` | radar confluence (mirror/profile) | ted_confluence_search | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:spaces` | radar confluence (mirror/profile) | ted_confluence_spaces | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:space` | radar confluence (mirror/profile) | ted_confluence_space | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:read` | radar confluence (mirror/profile) | ted_confluence_read | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:pull` | radar confluence (mirror/profile) | ted_confluence_pull | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:status` | radar confluence (mirror/profile) | ted_confluence_status | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:find` | radar confluence (mirror/profile) | ted_confluence_find | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:show` | radar confluence (mirror/profile) | — | gap | Mirror view missing in TED MCP |
| `confluence:diff` | radar confluence (mirror/profile) | — | gap | Mirror view missing in TED MCP |
| `confluence:graph_build` | radar confluence (mirror/profile) | ted_confluence_graph_build | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:graph_neighbors` | radar confluence (mirror/profile) | ted_confluence_graph_neighbors | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:graph_path` | radar confluence (mirror/profile) | ted_confluence_graph_path | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:graph_orphans` | radar confluence (mirror/profile) | ted_confluence_graph_orphans | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:graph_broken_links` | radar confluence (mirror/profile) | ted_confluence_graph_broken_links | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:wiki_init` | radar confluence (mirror/profile) | ted_confluence_wiki_init | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:wiki_lint` | radar confluence (mirror/profile) | ted_confluence_wiki_lint | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:wiki_stale` | radar confluence (mirror/profile) | ted_confluence_wiki_stale | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:migrate_preview` | radar confluence (mirror/profile) | ted_confluence_migrate_preview | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:migrate_apply` | radar confluence (mirror/profile) | ted_confluence_migrate_apply | qualified | Do not substitute direct write for TED approval, exact preview and policy |
| `confluence:push_preview` | radar confluence (mirror/profile) | ted_confluence_push_preview | qualified | TED config and shared operation lock differ from direct Radar CLI |
| `confluence:push` | radar confluence (mirror/profile) | ted_confluence_push | qualified | Do not substitute direct write for TED approval, exact preview and policy |


## Radar and Pist

Radar's `radar --json capabilities` is the authoritative CLI/MCP capability
manifest; source is `radar/src/capabilities.rs` (and the command enum in
`radar/src/main.rs`). Compare manifest leaves and MCP registrations on the
same binary, rather than inferring a tool from a name. The MCP write list
requires the configured write policy; raw Jira/Tempo worklog, PR and Confluence
writes are not equivalents of TED preview/approval workflows. No direct Radar
remote action was used in the tests for this audit. Radar has no separate
desktop UI; TED wrappers are audited above.

Pist uses native Tauri invokes, not TED HTTP. The following is the business
operation audit for the current Pist command enum, MCP registry and
`pist/src/app.rs`:

| Domain | CLI | MCP | State |
| --- | --- | --- | --- |
| Local project/service inventory | list, status | list | Shared; MCP list includes status |
| Configuration/ports check | check --json | check | Shared |
| Error groups and stack trace | errors / show | errors / show | Shared |
| Local logs | logs | logs | Shared; bounded log-tail tests |
| Configured worktree preparation | worktree | worktree | Shared; configured scope only |
| Configured service lifecycle | start / stop | start / stop | Shared; runs against existing Pist control |
| Arbitrary executable run | run -- COMMAND | — | Deliberately local-only; don't expose arbitrary execution |
| Force free an unrelated occupied port | — | — | Native and potentially destructive; don't expose unrestricted kill |
| Repo scan/fetch/profile/service config editing | local config, worktree (subset) | — | Gap; dedicated typed scope/preview/revision contract needed |
| Live baseline mutation | local config | — | Gap; shared config mutation needs exact confirmation |
| Settings document / UI layout | local config | — | Native admin/presentation; raw settings may contain secrets |
| Update/install | update | — | Native release/install action |

## Local regression evidence and remaining work

```sh
python3 ted/docs/check-operation-parity.py
cargo test --locked --manifest-path ted/Cargo.toml --test log_inspection_parity
```

The new executable integration test crosses actual CLI, STDIO MCP and
authenticated loopback HTTP. Synthetic Radar fixtures, temporary isolated
state, no company endpoints. Legacy trace/analyze CLI/HTTP read results match. New log-inspect CLI and MCP metadata views match exactly, use a strict aggregate allowlist and preserve counts/partial flags without warning strings, arbitrary labels or raw evidence; malformed/foreign inputs are refused, wrong token and Origin are
rejected, default-denied or out-of-scope MCP requests never dispatch Radar; local CLI only prepares new session metadata with --yes and never launches native processes or approves work. The inventory checker guarantees route/variant *coverage*, not
semantic equivalence for every existing row. See existing domain tests for
other shared rows; a static shared label alone is not a new runtime test.

### Agent log-summary policy

New log-inspect CLI and MCP log summaries are disabled by default, including the default Radar
Graylog profile, and enabled only by an administrator on one explicitly named
environment with nonempty allowed stream IDs. Example (illustrative only):

```toml
[[trace.environments]]
name = "Synthetic Test"
graylog_environment = "test"
mcp_summary = true
streams = [{id = "test-stream"}]
```

Don't opt in production by default. These tool/command arguments cannot change the flag, select unknown streams or issue a raw Graylog query. The new CLI/MCP result is a whitelist of
counts, booleans and bounded configured metadata only; it never forwards raw
logs, queries, request data, IDs from logs, group keys, unrestricted text,
warning strings, credentials, report names, or user notes. Error text is
generic. Numeric counts and report presence can still reveal sensitive existence information. Only opt in an environment/stream allowlist after the owner knowingly authorizes that disclosure.
Saved reports carry the environment but not per-stream provenance; report summaries are an environment-level opt-in, not evidence of stream identity. Unknown or opted-out environments and nonexistent report IDs are indistinguishable to these adapters. Existing trace/analyze CLI and authenticated desktop UI retain their original detail. These adapters do not sandbox a same-user process that can already read files or invoke legacy commands; OS/file access is a separate boundary.
Additional remote MCP and shared metadata limits: 16 streams, 32 analyzer requests, 1,000-message stop threshold (batch granularity), 8,192 initial windows, 1 MiB per Radar response and bounded local query/report stores (512 KiB/16 MiB). The total 30s async deadline drops outstanding Radar subprocess futures, which own
kill-on-drop children; direct/no-daemon reads avoid leaving detached Radar
requests scheduled locally. Server-side remote requests already dispatched
cannot be recalled by killing the local process. No new daemon job is spawned.

Highest-value remaining work after separate P0 branches: compare read views
with mandatory masking, release/triage/agent bounded observations, local
draft/query/report edits with explicit revision gates, and daemon Output
observability. Then design exact-preview deploy/PR gate and configuration
mutation adapters (never expose raw credentials, arbitrary HTTP or shell).
Pist administration needs a separate scoped contract and Windows native
process validation. **The complete product-wide parity goal remains open.**
