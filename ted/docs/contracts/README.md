# Operation contract registry (first P0 slice)

The JSON files in this directory are the existing domain manifests and the
single operation-contract registry for the **covered slice**, not a separate
hardcoded inventory, runtime permission table or tool execution adapter. An
operation that has not been classified here is outside this contract. It is
**never** read-only by default, nor authorized to run. Additions must be
deliberate and reviewed.

- Stable `id` identifies a business operation independently of a CLI spelling.
- `effect` is an explicit known class: `read`, `local_write`,
  `external_write`, `external_disclosure`, `configured_run`, `pre_action_recovery` or
  `native_presentation`. `remote_read` indicates whether a read can contact
  an external system; it is checked against the registered MCP hint. Ordinary
  read caches and scratch space may exist. On deploy/Jenkins refresh, the
  existing HTTP watcher additionally records local observations
  (`http_effect: local_observation_write`); CLI/MCP remain ephemeral.
- `availability`: `available` (covered read), `gated` (explicit per-entry
  confirmation), `cli_only` (explicit local CLI preview or gated data disclosure),
  `held` (no exposed execution surface) or `native_only`
  (native presentation or deliberately denied compatibility entry points).
  A native-only analysis approval rejects even `confirmed=true` over CLI,
  MCP and HTTP. A held observation never authorizes applying a mutation.
- `cli_only` requires no HTTP/MCP route, explicit `refused_surfaces` for both,
  an exception and `http_auth: none` for its CLI-only group. Local previews
  have `remote_read: false`; an external disclosure requires `cli_confirmation:
  --send`, distinct from native human consent. Reserved held MCP/HTTP prefixes
  are checked against current registration, not asserted to detect arbitrary
  new names. The actual explicit-send, opt-in, destination and digest checks
  remain in the existing domain fixtures. The native dashboard prompt review
  UI reuses the local prepare/compare/target implementation via exact-dashboard
  IPC. It adds no HTTP/MCP route or disclosure authority; actual sends still
  require explicit CLI input and `--send`.
- `http_auth: daemon_token` identifies the existing authenticated loopback
  boundary. CLI and MCP use their existing local process/stdio and configured
  credentials; neither authenticates a human or authorizes a new action by
  itself. Configuration, review revision, explicit consent and native human
  proofs remain enforced by the domain handlers, not by the manifest.
- `http_route` + `http_action`, or `http` with an `{action:...}` suffix,
  identifies multiplexed HTTP actions; `cli_action` disambiguates the
  typed generic `workspace --request` CLI. `mcp_required` records exact
  fields where part of the published contract. `mcp_prefixes` marks covered
  complete MCP prefixes; extra names under one of these must be classified.
- `fixture_tests` points at existing synthetic Rust integration targets, and
  `ui_tests` at applicable registered Chromium smoke scripts. These are evidence
  for the bounded domain, not an assertion every operation has identical
  behavior in every possible scenario. Doctor summary deliberately does not
  claim equality with the existing settings UI's legacy doctor endpoint.
  All application/user data and real corporate actions are out of scope.

## Regression gate

`cargo test --locked --test operation_contract` validates every JSON manifest,
rejects unknown/duplicate fields, operation IDs and surface identities, checks
known effect/availability and gates, verifies actual CLI help and MCP stdio
`tools/list`, unknown tool rejection, required fields, read/remote hints, HTTP
route/method and typed action recognition, and fixture registration. The
normal TED Windows CI already runs it via `cargo test --locked`, along with
the actual HTTP/CLI/MCP behavioral fixtures and UI smoke scripts. The new test
is metadata drift detection, not a substitute for those actual fixtures or a
new authority source. Local WorkReadModel, Today queue and Agent Audit Timeline are explicit read
contracts; their advisory observations never authorize a mutation. It starts
no corporate client; only local subprocesses
using a disposable, credential-free profile.

Radar's existing `capabilities` remains its registry, with mandatory typed
MCP effects at each registration site rather than an implicit not-write →
read fallback. Its compatibility `access` field keeps the v1 vocabulary;
the new explicit `effect` distinguishes local reads, remote reads, reads
that persist a local payload handle, and external writes. The explicit payload
store effect uses compatibility `access: write` (not a pure read); the
`bitbucket_review_status` setter also uses `write`. CLI `bb review-status`
is a write and `confluence pull/sync`, `confluence graph build`, and
`payload store` are local operations, not generic reads. An exact negative
compatibility guard also refuses these known misclassifications (including
the `bitbucket` alias) in TED even with stale Radar capability metadata and
again at resolved raw argv admission. Direct user-facing typed domain
operations remain unchanged. Default and separately
opted-in local/remote mirror MCP inventories are tested against actual stdio
listing; nothing additional is enabled.
