# Radar (`radar` / `radar.exe`)

[Türkçe](README.md) · [English](README.en.md)

[![CI](https://github.com/IsaEs/radar/actions/workflows/ci.yml/badge.svg)](https://github.com/IsaEs/radar/actions/workflows/ci.yml)
[![Release](https://github.com/IsaEs/radar/actions/workflows/release.yml/badge.svg)](https://github.com/IsaEs/radar/actions/workflows/release.yml)

A **Rust CLI and MCP (Model Context Protocol) server** distributed as a single binary for enterprise data center environments (**Jira, Tempo, Confluence, Bitbucket, OpenShift, Graylog, SonarQube, Fortify, Jenkins, Postgres, and Couchbase**).

**Sections:** [Quick start](#quick-start) · [CLI examples](#cli-usage-examples) · [Databases](#databases-radar-db) · [Worklogs and Tempo](#worklogs-and-tempo) · [Release gate](#release-gate-radar-release-check) · [Local cache](#local-cache) · [Graylog and OpenShift connections](#graylog-environments-and-openshift-clusters) · [MCP server](#mcp-server-mode-radar-mcp) · [Tests and validation](#tests-and-validation)

## Quick Start

### Windows release: first Jira issue

Download `radar.exe` and `SHA256SUMS` from the
[Rocket Science release](https://github.com/IsaEs/rocket-science/releases)
and compare `Get-FileHash .\radar.exe -Algorithm SHA256` with the manifest.
Rust and credentials for other services are not required.

In a new directory (do not overwrite existing configuration), use the minimal
[Jira-only settings example](README.md#windows-paketiyle-ilk-jira-işi).
Replace its placeholder Jira URL with your authorized server and define the
`RADAR_JIRA_TOKEN` user environment variable with the actual token (a new
process must inherit it); do not put the token itself into configuration files,
Git or command-line parameters.

```powershell
radar --version
radar --json doctor
# Optional explicit read-only fresh connection check, requesting at most one result:
radar --json --fresh --no-daemon jira search --jql "assignee = currentUser()" --fields key --limit 1
```

If Radar is not on PATH, stay in the directory containing `settings.json`
and use the full binary path (e.g. PowerShell `& 'C:\tools\radar.exe' --json doctor`).
The local doctor does not verify network access or server acceptance of the token.
Before the optional query, connection is **not tried**. A successful JSON result with
`total=0`, `complete=true`, and empty `issues` means the query returned no assigned issues.
HTTP 401/403 means access denied; other errors or incomplete results are unverified,
not an empty issue list. Continue with [TED setup](../ted/docs/KULLANIM.md#2-yalnız-jira-ile-başlayın).
Configure other services only when needed.

### Source development

```bash
git clone https://github.com/IsaEs/rocket-science.git
cd rocket-science/radar
cargo build --release --locked
../target/release/radar --version
../target/release/radar doctor
```

On Windows, the output is `..\target\release\radar.exe`. For a full template
when needed, run the built or installed `radar init` (or `radar init --global`).
Use the service-specific environment variable or keyring reference for each token
or password (e.g. `ENV:` or `KEYRING:`; see [Databases](#databases-radar-db)).

Linux and Windows builds use `mimalloc` by default. To use the system allocator,
run `cargo build --release --no-default-features`. For a binary optimized only
for the machine it is built on, use `cargo build-native`. Such a binary may not
run on other processors; use the standard `cargo build --release` for
distributable builds.

On Linux, regular service commands run through a secure local daemon; the first
call starts the daemon and runs the command in the current process. The macOS
Unix-socket code path has been added and is awaiting CI validation. Use
`--no-daemon` to bypass IPC for a single call. MCP and Windows commands run
standalone. Manage the daemon with `radar daemon status|stop`.

## CLI Usage Examples

On first run, the `radar setup` wizard asks for service URLs, Graylog
environments, OpenShift clusters, and the default reviewer list. Token input is
hidden and stored in the operating system keyring. `--global` writes settings
to `~/.radar/settings.json`; by default, `settings.json` in the current
directory is used. `--force` replaces the entire existing file, including
other profiles. Verify the result with `radar doctor`.

All commands support the global `--json` (deterministic JSON output),
`--profile <NAME>`, and `--fresh` (skip cache reads and fetch a current network
response) flags. When a `--json` command fails while running (not for invalid
arguments), the last line of stderr is
`{"radar_error":{"message":"...","http_status":404}}`; `http_status` is `null` when
no server answered with an HTTP error. A tool that acts on this line should set
`RADAR_ERROR_NONCE` to a random value for each call and trust only a line whose
`nonce` field repeats it. Examples:

```bash
# Jira Data Center
radar jira search --jql "project = PROJ AND status != Done" --limit 10
radar jira view PROJ-123
radar jira view PROJ-123 --extra-fields customfield_12345,customfield_67890
radar jira comment PROJ-123 --text "Logs reviewed"
radar jira transition PROJ-123 --to "In Progress"
radar jira transition PROJ-123 --transition-id 21 --fields '{"resolution":{"name":"Done"}}'
radar jira create -p PROJ -s "New task" --issue-type Task --priority High
radar jira update PROJ-123 --priority High --labels triage,ready
radar jira assign PROJ-123 --username ada
radar jira transitions PROJ-123
radar jira status-history PROJ-123    # did a transition happen?
radar jira subtasks PROJ-123
radar jira editmeta PROJ-123
radar jira editmeta PROJ-123 --search customfield
radar jira create -p PROJ -s "New task" --description-file description.txt
radar jira priorities
radar jira user ada
radar jira search --jql "project = PROJ" --fields key,summary,status
radar jira search --jql "project = PROJ" --start 100 --limit 100        # paging (startAt)
radar jira search --jql "project = PROJ" --all                           # every result (at most 5000)
radar jira create -p PROJ -s "New task" --issue-type Story --fields '{"customfield_10010": {"value": "Team A"}}' --dry-run
radar jira update PROJ-123 --fields-file fields.json --dry-run
radar jira worklogs PROJ-123 --from 2026-12-15 --to 2026-12-15
radar jira commits PROJ-123 --from 2026-12-15 --to 2026-12-15   # Bitbucket commits from Jira's development panel
radar jira prs PROJ-123   # PRs from Jira's development panel (open, merged, declined)
radar jira worklog-add PROJ-123 --date 2026-12-15 --start 09:30 --utc-offset +03:00 --time 1h30m --comment "Analysis" --dry-run

# Tempo Timesheets (uses the Jira connection and token)
radar tempo worklogs --from 2026-12-15
radar tempo worklog-add PROJ-123 --date 2026-12-15 --time 90m --comment "Code review" --attr _Account_=ACC-1 --idempotency-key "[auto:2026-12-15:1]" --dry-run
# Fix or delete an existing entry (id from `jira worklogs` / `tempo worklogs`)
radar jira worklog-update PROJ-123 10042 --time 2h --comment "Fixed" --dry-run
radar jira worklog-delete PROJ-123 10042 --dry-run
radar tempo worklog-update 55123 --time 2h --comment "Fixed" --dry-run
radar tempo worklog-delete 55123 --dry-run
radar tempo attributes

# Confluence Data Center (XHTML-to-Markdown conversion)
radar confluence search --cql 'text ~ "payment" AND space = "ARCH"'
radar confluence read 4242
radar confluence read 4242 --storage --json
radar confluence spaces --limit 50
radar confluence space OPS
radar confluence create-page --space OPS --title "Runbook" --content '<p>Content</p>'
radar confluence update-page 4242 --content '<p>Updated content</p>'
radar confluence update-page 4242 --storage-file page.xml

# Confluence local mirror (markdown; agents work on files)
radar confluence pull 4242 --mirror ~/confluence-mirror      # page + subtree
radar confluence sync --mirror ~/confluence-mirror           # refresh every source; follows moves, retires deleted pages to _stale/
radar confluence status --mirror ~/confluence-mirror --remote
radar confluence find "timeout" --mirror ~/confluence-mirror
radar confluence push 4242 --mirror ~/confluence-mirror --dry-run
radar confluence push 4242 --mirror ~/confluence-mirror      # version-checked push
radar confluence migrate --mirror ~/confluence-mirror        # migrate a legacy-format mirror (--apply to run)
radar confluence graph build --mirror ~/confluence-mirror
radar confluence graph neighbors 4242 --depth 2 --mirror ~/confluence-mirror
radar confluence wiki init --mirror ~/confluence-mirror      # _wiki scaffold + agent rules
radar confluence wiki lint --mirror ~/confluence-mirror      # source/version/link checks

# Bitbucket Data Center
radar bb prs --project CORE --repo payment-service --state OPEN
radar bb dashboard-prs --role reviewer
radar bb commits --project CORE --repo payment-service --ref main --limit 25
radar bb branches --project CORE --repo payment-service --filter feature
radar bb branches --project CORE --repo payment-service --filter release --order-by modification   # most recently changed first
radar bb diff --project CORE --repo payment-service --pr 7 --path src/main.rs --context-lines 15 --format compact
radar bb view-pr --project CORE --repo payment-service --pr 7
radar bb pr-comments --project CORE --repo payment-service --pr 7
radar bb pr-comments --project CORE --repo payment-service --pr 7 --complete
radar bb create-pr --project CORE --repo payment-service --from-ref feature/PROJ-123 --to-ref main --title "PROJ-123: update" --dry-run
radar bb create-pr --project CORE --repo payment-service --from-ref feature/PROJ-123 --to-ref main --title "PROJ-123: update" --draft
radar bb comment-pr --project CORE --repo payment-service --pr 7 --text "Please review this" --path src/main.rs --line 42 --line-type ADDED --dry-run
radar bb comment-pr --project CORE --repo payment-service --pr 7 --text-file comment.txt --path src/main.rs --line 42 --line-type CONTEXT --file-type FROM --diff-type RANGE --from-hash abc --to-hash def --dry-run
radar bb review-status --project CORE --repo payment-service --pr 7 --user-slug ada --status APPROVED --dry-run
radar bb approve --project CORE --repo payment-service --pr 7 --dry-run
radar bb decline --project CORE --repo payment-service --pr 7 --comment "Out of scope" --dry-run
radar bb builds abc123def
radar bb builds abc123def --all

# OpenShift / Kubernetes REST API
radar oc pods -n prod-core
radar oc logs payment-service-7b9d -n prod-core --tail 100
radar oc rollout-restart payment-service -n prod-core
radar oc pods --cluster test

# Graylog, SonarQube, and Fortify SSC
radar graylog search --query "level:ERROR AND service:payment" --range 900
radar graylog search --query "level:ERROR" --from 2026-12-08T00:00:00.000Z --to 2026-12-08T01:00:00.000Z --fields timestamp,message
radar graylog search --query "level:ERROR" --stream-id stream-id
radar graylog search --graylog-environment test --query "level:ERROR"
radar graylog streams
radar bb browse -p PROJ -r repo src/main --ref release/1.0
radar bb raw -p PROJ -r repo pom.xml --ref release/1.0
radar bb search "FooService" -p PROJ
radar graylog exceptions --since 1h --min-level error --top 20 --grep timeout
radar oc exceptions orders-api billing-api -n my-ns --tail 500 --top 10
radar sonar status --project payment-service
radar sonar status --project payment-service --branch release/2027-01
radar fortify issues --project 88 --severity critical_high

# Jenkins (settings.json: url, username, API token)
radar jenkins job --job team/payment-service
radar jenkins build --job team/payment-service/main
radar jenkins log --job team/payment-service/main --build lastFailedBuild --lines 200

# Databases (settings.json: databases; read-only by default)
radar db list
radar db query "select id, name from users limit 10"
radar db --db sessions query "SELECT * FROM `app` LIMIT 5"

# Cross-system correlation (parallel via tokio::join!)
radar diagnose PROJ-123 --project CORE --repo payment-service --sonar-project payment-service --json
radar service-health payment-service -n prod-core --fortify-version 88
radar service-health payment-service --cluster test --graylog-environment test
radar trace 7f3c9e2a-41b8 -n prod-core --pod-filter order --range 1800

# Release gate (GO: exit 0, NO-GO: exit 2)
radar release-check --project CORE --repo payment-service --pr 7 --sonar-project payment-service --fortify-version 88
radar release-check --project CORE --repo payment-service --pr 7 --issue PROJ-123 --min-approvals 1 --strict --json

# Cache management
radar cache status
radar cache clear
```

`jira search` returns `total`, `returned`, `complete`, `next_start` and `error`.
`complete: true` only when nothing after the returned issues remains and no page
failed. When a page after the first fails, the issues read so far are printed
with `error` set and the command exits with code 3; in text mode an incomplete
result is reported on stderr.

`jira create` / `jira update` accept `--fields` (or `--fields-file`): extra
entries for Jira's `fields` object, custom fields included; a field also set by
another option is an error. `--dry-run` writes nothing and returns the request
body plus a `check`: for create, required fields missing for the project and
issue type (`missing_required`) and fields not on its create screen
(`unknown_fields`); for update, fields not in the issue's editmeta. Empty
description and labels are no longer sent.

## Trace (`radar trace`)

`radar trace <ID>` searches a correlation/trace id in Graylog (exact `"<ID>"`
match over `--range` seconds) and in the last `--tail` lines of the running
pods in the OpenShift namespace at the same time. Results are merged into one
time-ordered stream; the same line repeated back-to-back from one source is
collapsed as `[xN]`. `--pod-filter` narrows pods by name (at most 40 pods are
scanned; the report says when more exist), and `--skip-pods` searches Graylog
only. If one source fails, the other's results are still shown. The MCP tool
`radar_trace` takes the same parameters.

## Databases (`radar db`)

Read-only-by-default queries for Postgres and Couchbase. Define named connections in a profile of `settings.json`:

```json
"databases": {
  "orders": { "kind": "postgres", "host": "db.company.local", "port": 5432, "database": "orders",
              "username": "readonly_user", "token": "ENV:RADAR_DB_ORDERS", "tls": "prefer" },
  "sessions": { "kind": "couchbase", "url": "https://cb.company.local:18093",
                "username": "readonly_user", "token": "ENV:RADAR_CB_PASSWORD" }
},
"default_database": "orders"
```

```bash
radar db list                                   # no network, no password
radar db query "select id, name from users limit 10"
radar --profile test db --db sessions query "SELECT * FROM `app` LIMIT 5"
```

- Postgres: one SQL statement; in a `BEGIN READ ONLY` transaction only SELECT/WITH/VALUES/TABLE/EXPLAIN/SHOW run. The row limit is enforced with a real cursor. Values come back as text (strings). `tls`: `prefer` (default), `require`, `disable`; `network.accept_invalid_certs` also disables TLS verification.
- Couchbase: talks to the Query service (8093/18093) over HTTP, no client library. Reads use `GET /query/service`, which Couchbase enforces as read-only.
- `max_rows` (default 1000) and `timeout_seconds` (default 30) are per connection; `--limit` cannot exceed them.
- **Writes are off.** To enable, add `"allow_write": true` to the connection and use `radar db exec "..."` (MCP: `db_execute`). The flag can only be set in `settings.json`, never by an agent through MCP.
- The real guarantee is a **database user with read-only grants**; radar's checks are the second layer. Query results contain live data and may reach an AI through MCP.

## Worklogs and Tempo

`radar jira worklog-add` writes through Jira's own worklog API and leaves the
remaining estimate unchanged (`adjustEstimate=leave`). `--start` and
`--utc-offset` together build the `started` field; the offset defaults to
`+00:00`. `radar jira worklogs` returns all entries and filters by day with
`--from`/`--to`.

When Tempo Timesheets is installed, `radar tempo` needs no extra settings: it
uses the profile's `jira` URL and token. Endpoints:
`POST /rest/tempo-timesheets/4/worklogs`,
`POST /rest/tempo-timesheets/4/worklogs/search`, and
`GET /rest/tempo-core/1/work-attribute`.

- Without `worker`, the token owner (the `/rest/api/2/myself` key) is used.
- `--start` is local time in the Jira server's time zone (default `09:00`).
- `--attr key=value` is repeatable; a key missing from `radar tempo attributes`
  fails before anything is sent. Organization-specific attribute keys and
  values are never hard-coded; the calling tool supplies them.
- `--idempotency-key` is appended to the comment. If an entry with that marker
  already exists for the same day, issue, and worker, nothing is written and
  `"skipped": true` is returned, so automated flows can retry safely.
- `--dry-run` performs only read requests (user, issue, attributes, and the
  idempotency check) and prints the payload it would send.

## Release Gate (`radar release-check`)

`radar release-check` decides whether a Bitbucket PR is ready for production
and can be used directly as a CI/CD step: it exits `0` for `GO` and `2` for
`NO-GO` (other errors exit `1`). The checks run in parallel and always read
live data (the cache is skipped):

| Check | Passes when |
| --- | --- |
| Jira | The issue is in one of `jira_statuses`. The key comes from `--issue`, otherwise from the PR title, then the source branch name. |
| Bitbucket | The PR is open and not a draft, has at least `min_pr_approvals` approvals, no reviewer marked it `NEEDS_WORK`, and it has no merge conflict. |
| SonarQube | The Quality Gate of `--sonar-project` is `OK`. |
| Fortify | Critical issues of `--fortify-version` are at most `max_fortify_critical`; High issues are checked only when `max_fortify_high` is set. |

The gate fails closed: a service error is `NO-GO`. A check whose service is
not configured, or whose `--sonar-project` / `--fortify-version` is not given,
is reported as skipped and does not block unless `--strict` is used. Rules are
read from the active profile's `release_gate` (see `settings.example.json`)
and can be overridden per call with `--min-approvals`, `--jira-status`,
`--max-fortify-critical` and `--max-fortify-high`. The MCP tool
`radar_release_check` takes the same parameters and returns `verdict`,
`blocking`, `skipped` and the per-check details.

## Log payload slicing (`radar payload`)

Instead of feeding a whole XML/JSON log message to an AI, give it the outline first and the requested field afterwards. The parser finds the payload inside the message itself (prefixes like "response: <...>" are fine; XML/JSON embedded as a string inside JSON is expanded too).

```bash
radar --json graylog search "correlationId:abc" | radar payload join - --index 0 > message.txt   # join a chunked message
radar payload outline message.txt            # structure map: Offer x48 (all same shape), warning-flagged error fields
radar payload get message.txt 'Error/Code'  # fetch a field; Offer[3]/Price, **/Code, Offer/@id, a.b[0].c
radar payload get message.txt 'Offer' --offset 20 --limit 20   # page by page
```

- Over MCP the same flow: `graylog_payloads` searches, joins, keeps the message under `~/.radar/payloads` for 24h and returns only a handle plus the outline; content comes from `payload_get {handle, path}` (CLI: `payload store` / `@handle`).
- Paths are 0-indexed; a missing name suggests the closest names.
- Masking can be turned off in settings: `graylog_chunks.mask` (default on) and per Graylog environment via `mask_environments` (e.g. `{"test": false}`). When off, values reach the AI unmasked; it can only be changed in settings.json, not over MCP. `--no-mask` disables it once on the CLI.
- Card numbers (Luhn) and field names such as `passport`, `surname`, `email` are masked by default (`--no-mask`, `--mask-keys`, `mask_keys` in settings).
- Chunk joining is configured per profile under `graylog_chunks` (`chunk_field`, `chunk_key`, `message_fields`) and can be overridden by flags. Missing chunk numbers are reported as warnings.
- No schema or service names live in the code; everything is driven by paths and settings. No AI call is made.

## Live Versions (`radar live`)

Records which tag or branch each service runs in production. The file is shared
with pist and ted: `~/.live-versions.toml` (override with `LIVE_VERSIONS_FILE`).
A version picked in pist's **Live versions** dialog is written there, and radar and
ted read the same list. No settings.json is needed.

```bash
radar live                                        # show the list
radar live set order origin/release/PROJ-1_2027   # set
radar live unset order                            # remove
radar live path                                   # where the file is
```

```toml
version = 1

[services]
order = "origin/release/PROJ-1_2027"
shopping = "v1.4.2"
```

In MCP mode, `radar_live_versions` returns the same list.

## Capabilities (`radar capabilities`)

```bash
radar capabilities
```

Prints every CLI command and MCP tool of this radar build as JSON:
`schema: "radar.capabilities"`, `schema_version` (bumped on incompatible shape
changes), `radar_version`, exit codes, and per command its `access` (`read`,
`write`, `local`), `dry_run` support and option names. Needs no settings.json.
Callers such as ted use it to check that a command exists and only reads before
running it. Every new command must be classified in `src/capabilities.rs` (a test
enforces it).

## Local Cache

Caching is enabled by default, including for older `settings.json` files. Set
`cache.enabled` in `settings.json` to disable it. Enable
`cache.encrypt_at_rest` to protect sensitive content on disk (requires the OS
keyring). Only allowlisted read-only API responses are stored; profiles and
URLs are isolated, and Graylog searches and OpenShift pod logs are not cached.
Topology and Confluence content use stale-while-revalidate; stale responses are
marked with `_radar_cache.status = "stale"` in JSON output. See
[ADR-0004](docs/adr/0004-local-cache-and-freshness.md) for details.

## Graylog Environments and OpenShift Clusters

Named connections can be configured per profile under `graylog_environments`
and `openshift_clusters`; see `settings.example.json` for an example. Each
connection has its own URL and token, and each cluster also has its own
`default_namespace`. The example test connections also require
`RADAR_GRAYLOG_TEST_TOKEN` and `RADAR_OCP_TEST_TOKEN`.

`graylog_default_environment` and `openshift_default_cluster` select the
defaults. Legacy single `graylog` and `openshift` configurations remain
supported: if no default name is set, the legacy connection is used first,
then the only named connection if there is exactly one. Multiple connections
require a default or an explicit selection; unknown names return an error.
`--graylog-environment` and `--cluster` override the defaults. `doctor` checks
each connection separately.

For MCP, `graylog_environment` can be used with `graylog_search` /
`graylog_streams`, and `cluster` with `oc_*` tools. Both fields can be used
with `radar_diagnose` and `radar_service_health`. If the MCP server is started
with these selections (`radar mcp --cluster test --graylog-environment test`),
they become defaults; tool parameters can override them.

## Updates (`radar update`)

A radar built with a release tag (`radar --version` shows `(v...)`) finds the latest
GitHub release, downloads the binary, checks it against the release's `SHA256SUMS` when
present and replaces the running `radar.exe`. Running processes finish on the old
version; the background daemon is stopped and starts on the new version with the next
command.

```bash
radar update --check    # only report whether a new release exists
radar update            # download and install
radar update --force    # also replace a local (untagged) build
radar update --repo owner/repo --base https://github.example.com --proxy http://proxy:8080
```

The default source is the repository that built the binary (`UPDATE_REPO` at build
time, tag in `RELEASE_TAG`). `RADAR_UPDATE_REPO` / `RADAR_UPDATE_BASE` environment
variables work too. Downloads use `curl` (bundled with Windows 10 and later). ted also
updates the radar next to it.

## MCP Server Mode (`radar mcp`)

`radar mcp` starts a JSON-RPC 2.0 Model Context Protocol server over STDIO and
exposes 65 tools (`jira_*`, `tempo_*`, `confluence_*`, `bitbucket_*`, `oc_*`,
`graylog_search`, `graylog_streams`, `graylog_payloads`, `payload_outline`, `payload_get`, `sonar_status`, `fortify_issues`, `jenkins_job`, `jenkins_build`, `jenkins_log`,
`radar_diagnose`, `radar_service_health`, `radar_release_check`, `radar_trace`, `radar_live_versions`, `db_list`, `db_query`, and `db_execute`).

Commit and branch listings are paginated; use `--start` and `--limit` to fetch
subsequent pages. Bitbucket `values` and pagination fields are preserved in the
response; Jira keys found for each commit or branch are included in `jira_keys`.
Paths passed to `--description-file`, `--storage-file`/`--content-file`, and
`--text-file` are resolved relative to the working directory of the client
running the command.

The default Bitbucket PR reviewers are configured as an array in the active
profile's `bitbucket_default_reviewers` field (e.g. `["ada", "reviewer2"]`).
Precedence is `--reviewers` > `settings.json` > the legacy
`BITBUCKET_DEFAULT_REVIEWERS` environment variable. If none are set, the
interactive CLI prompts for reviewer names; when stdin is not a terminal,
`--reviewers` or a setting is required. MCP calls must also provide the
`reviewers` parameter if no setting is configured. New Bitbucket PR, comment,
and review write operations support `--dry-run` to preview the payload without
writing to the API. Select the user explicitly with `--user-slug` to change a
review status.

`radar bb approve` (MCP: `bitbucket_approve_pr`) runs pre-approval checks
before approving: the PR is `OPEN` and not a draft, you are not its author,
there is no merge conflict, and no build on the latest commit is `FAILED` or
`INPROGRESS`. Missing build status, open tasks, or not being a reviewer are
only warnings. If a check fails, nothing is approved, the report lists the
reasons, and the CLI exits with code `2`; `--force` approves anyway. Without
`--user-slug`, the token owner is used. `radar bb decline` (MCP:
`bitbucket_decline_pr`) declines an open PR using its current version; with
`--comment` it first adds the reason as a PR comment.

For draft PRs, use `--draft` in the CLI or `"draft": true` with the
`bitbucket_create_pr` MCP tool. Bitbucket Data Center 8.18 or later is
required; the server version is checked before creation. If the server
response does not confirm the draft status, check whether the PR was created
before retrying.

```json
{
  "profiles": {
    "default": {
      "bitbucket_default_reviewers": ["ada", "reviewer2"]
    }
  }
}
```

If the list is empty, the CLI prompts for reviewer names. Override the defaults
for a single command with `--reviewers ada,reviewer2`.

See the [legacy bridge capability parity analysis](docs/LEGACY_BRIDGE_PARITY.md)
for the scope of legacy bridge capabilities, current Radar differences, and helper
operations whose contracts are not yet available.

Example MCP client configuration:

```json
{
  "mcpServers": {
    "radar": {
      "command": "/path/to/radar",
      "args": ["mcp"]
    }
  }
}
```

## Tests and Validation

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```
