# Legacy bridge capability parity

## Scope and method

This document maps the supplied legacy bridge CLI reference to the Radar
implementation. The parity work is implemented in shared Rust service clients
and exposed through CLI and MCP. Verification is source-level and uses local
HTTP mocks only; no legacy service, live account permissions or server-version
behavior were tested.

The bridge reference exposes Jira, Confluence, Bitbucket and Graylog calls. Radar
also has OpenShift, SonarQube, Fortify, cross-service correlation, a local cache
and Linux/macOS IPC. The goal is to add the missing four-service operations
without replacing those integrations or making the CLI depend on Node.js.

## Existing Radar coverage

| Service | Already available |
| --- | --- |
| Jira | JQL search, issue details, comments, transitions |
| Confluence | CQL search, page read with storage content, version and Markdown |
| Bitbucket | PR list, PR diff, commit build status |
| Graylog | Relative-time log search in the selected configured environment |

These are CLI commands and MCP tools backed by shared Rust service clients.
Profile/instance selection, shared HTTP pooling, bounded requests, safe-read
caching and successful-write invalidation are existing cross-cutting behavior.

## Implemented CLI/MCP surface

### Jira

Issue create/update, assignee changes, subtask listing, transitions, edit
metadata, priorities and user lookup are available. JQL search accepts an
optional field list. Jira Server/Data Center username semantics are preserved;
Cloud `accountId` is not assumed.

| Operation | Suggested CLI | MCP tool | REST shape |
| --- | --- | --- | --- |
| Create issue | `jira create` | `jira_create` | `POST /issue` |
| Update fields | `jira update` | `jira_update` | `PUT /issue/{key}` |
| Assign | `jira assign` | `jira_assign` | `PUT /issue/{key}/assignee` |
| List subtasks | `jira subtasks` | `jira_subtasks` | `GET /issue/{key}?fields=subtasks` |
| List transitions | `jira transitions` | `jira_transitions` | `GET /issue/{key}/transitions` |
| Status history | `jira status-history` | `jira_status_history` | `GET /issue/{key}?expand=changelog` |
| Inspect editable fields | `jira editmeta` | `jira_editmeta` | `GET /issue/{key}/editmeta` |
| List priorities | `jira priorities` | `jira_priorities` | `GET /priority` |
| Look up a user | `jira user` | `jira_user` | `GET /user?username=…` |
| Select search fields | `jira search --fields …` | `jira_search.fields` | JQL search `fields` query |

### Confluence

Page create/update and space list/detail operations are available. Read can
return raw storage alongside the existing Markdown conversion. Update first
reads the current page and increments its version; the server remains the final
concurrency guard. Writes use storage format, not view/HTML output.

| Operation | Suggested CLI | MCP tool | REST shape |
| --- | --- | --- | --- |
| Create page | `confluence create-page` | `confluence_create_page` | `POST /content` |
| Update page | `confluence update-page` | `confluence_update_page` | `PUT /content/{id}` |
| List spaces | `confluence spaces` | `confluence_spaces` | `GET /space` |
| Get space | `confluence space` | `confluence_space` | `GET /space/{key}` |
| Read raw storage | `confluence read --storage` | `confluence_read.storage` | `GET /content/{id}?expand=body.storage,…` |

The legacy bridge release-notes helper is not included in the supplied snapshot, so
its input/output contract and project-specific formatting cannot be reproduced
safely. It remains a separate follow-up rather than an invented generic API.

### Bitbucket

PR detail/change listing, configurable/path-scoped diff, comment/review
activity, PR creation, comment creation/deletion, and participant status updates
are available. Diff output supports text, compact anchor-ready lines, and raw
JSON through the CLI; MCP supports the same formats while preserving raw JSON
as its default. Comment writes support general, file, line, blocker and reply
forms. The Bitbucket Server/Data Center REST payload and user-slug semantics
are retained. New PR review mutations support a dry-run preview; inspection
commands do not change review state.

| Operation | Suggested CLI | MCP tool | REST shape |
| --- | --- | --- | --- |
| Create PR | `bb create-pr` | `bitbucket_create_pr` | `POST /pull-requests` |
| Get PR and changes | `bb view-pr` | `bitbucket_view_pr` | `GET /pull-requests/{id}` + changes |
| Inspect merge status only | `bb merge-status` | `bitbucket_merge_status` | `GET /pull-requests/{id}/merge` |
| Select diff path/context/format | `bb diff --path … --context-lines … --format …` | `bitbucket_diff` options | `GET /diff[/{path}]` |
| List comments and review activity | `bb pr-comments` | `bitbucket_pr_comments` | paged PR activities |
| Require complete fresh activities | `bb pr-comments --complete` | `bitbucket_pr_comments` with `complete: true` | bounded GET pages; fails instead of truncating |
| Add comment/reply | `bb comment-pr` | `bitbucket_comment_pr` | `POST /comments` |
| Delete comment | `bb delete-pr-comment` | `bitbucket_delete_pr_comment` | versioned `DELETE /comments/{id}` |
| Set reviewer status | `bb review-status` | `bitbucket_review_status` | `PUT /participants/{userSlug}` |

The follow-up adds paginated `bb commits` / `bitbucket_commits` and
`bb branches` / `bitbucket_branches`. Commit references use Bitbucket's `until`
parameter; branch filtering uses `filterText`. Both retain the raw server page
and add per-item `jira_keys`, so the response shape is not the Bridge's.

Merge status returns the existing raw Bitbucket response through both paths;
missing evidence stays missing. It does not perform a merge, approve a PR,
or establish permission to act on a particular commit.

PR activity inspection defaults to the existing legacy list. Opting into CLI
`--complete` or MCP `complete: true` uses the same fresh read, bounded to 20
pages / 2,000 unique activity IDs. Missing pagination evidence, repeated IDs,
or stale pages fail instead of returning a partial list. A successful read
includes `exact_complete: true`; this is pagination evidence only, not approval
or permission to modify a PR.

Build-status inspection defaults to the existing single response. CLI `bb builds
--all` and MCP `bitbucket_builds` with `all: true` use the same bounded reader
(up to 50 pages / 100 rows per page), requiring a non-empty hexadecimal commit
hash of at most 64 characters. Missing or inconsistent pagination fields,
non-advancing cursors, stale/error pages and exhausted budgets fail the entire
read, not a partial success. `isLastPage: true` denotes pagination only, not
build approval, PR approval or merge permission.

PR creation supports `--draft` / `draft: true` on Bitbucket Data Center 8.18+
and checks the server version before creating a draft PR.

Jira transitions accept `transition_id`, `fields` and `update` as alternatives
to the existing target-name workflow; editmeta can be filtered by field ID or
name. Bitbucket comment anchors now accept file/diff type and commit hashes.
Graylog search accepts a direct stream ID for both time modes. CLI file-input
options read Jira descriptions, Confluence storage and PR comments without
requiring the content on the command line.

Remaining differences include unified `text` diff output (use `compact` for
numbered lines), and existing PR activity and Jira subtasks response shapes.
The project-specific release-notes helper remains separate. Bitbucket PR creation uses an
explicit reviewer list from CLI/MCP or per-profile `bitbucket_default_reviewers`;
when neither is present, an interactive CLI prompts and non-interactive callers
must pass the reviewer list.
Graylog search's reported 403 may be permission-related and was not verified
against a live server; stream listing success does not prove search access.

### Graylog

Extend search with absolute `from`/`to` times and field selection, while keeping
relative search and selected-environment isolation. Add stream listing.
Absolute time inputs are passed as caller-provided Graylog timestamps; both
endpoints must be supplied together.

| Operation | Suggested CLI | MCP tool | REST shape |
| --- | --- | --- | --- |
| Absolute-time search | `graylog search --from … --to …` | `graylog_search.from/to` | `GET /search/universal/absolute` |
| Select message fields | `graylog search --fields …` | `graylog_search.fields` | `fields` query |
| List streams | `graylog streams` | `graylog_streams` | `GET /streams` |

## Cross-cutting requirements

1. Both CLI and MCP call the same Rust client methods; no duplicated REST logic.
2. Service tokens stay in `Zeroizing<String>` and are sent only as the existing
   service-specific authentication scheme. Never include tokens in command
   output, errors, dry-run output, or cache keys.
3. Use reqwest query/body builders for untrusted values; encode path segments
   rather than concatenating user-controlled project, repo, issue or page IDs.
4. Bound list/search limits and reject empty required fields before requests.
5. Keep live Graylog search uncached. Successful writes must invalidate the
   affected resource, falling back to service-wide invalidation when the API
   does not provide a resource ID.
6. Preserve current CLI text/JSON output behavior and MCP object schemas.
   MCP-side write tools are explicit and use the same permission checks as the
   caller's service token; the application does not attempt to elevate access.
7. Test REST method/path/query/body, authorization scheme, errors and cache
   invalidation using local mocks. Do not use production credentials or
   endpoints in tests.

## Rollout

The parity implementation was delivered in reviewable increments:

1. Jira and Confluence read/write operations and their MCP schemas — implemented.
2. Bitbucket PR review operations and Graylog absolute search/streams — implemented.
3. Cross-service local-mock contract tests and documentation — implemented.

The version 0.2.0 release predates these additions. Release them in the next
version after review and cross-platform CI; do not silently change the already
published 0.2.0 artifacts. Cross-platform CI and live legacy service compatibility
remain unverified.
