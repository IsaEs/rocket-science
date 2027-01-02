# Private configured Jira read facade

The same Radar package provides a library target `radar_read` with the
explicit, non-default Cargo feature `configured-read`. No new Radar
executable command, production default, or public registry is added.
The only exposed operations are typed Jira issue detail and bounded search
(start 0, limit 1–100; no all mode). The binary still uses its existing
CLI/MCP/daemon entry points. TED can link the facade only under its
non-default direct-read feature and explicitly select the one-shot
Jira issue CLI pilot; wider dispatch and release binaries remain unchanged.

## Authority and lifecycle

- `prepare_jira_read(cwd, settings_path, profile, operation, limits)` checks
  request syntax and positive, bounded input/output/timeout limits. It
  requires an absolute pinned path matching Radar's existing settings-path
  resolution for the given cwd, and an exact active profile match. There is
  no alternate settings/profile fallback. The same existing config parser,
  endpoint ENV binding and token resolver run only for the selected Jira
  endpoint. No actual token/base/transport getters are exposed.
- Before any credential or cache-key lookup this opt-in facade requires an
  unambiguous HTTPS configured Jira base with an explicit authority and
  without userinfo, query or fragment. Cleartext HTTP is admitted only for
  numeric loopback literals with configured proxy bypass. This policy applies
  in all builds, not only to synthetic fixtures; no DNS lookup is used to
  infer loopback. This is stricter than legacy
  executable endpoint validation. The opt-in typed lane also does not follow
  redirects; an HTTP 3xx is a sanitized status error, and its pooled clients
  cannot reuse a legacy redirect-enabled client. Legacy TLS, proxy and
  redirect behavior remains unchanged.
- The facade reuses the physical Radar config, cache, HTTP and typed Jira
  adapter sources, not a copied resolver. It uses the same package version,
  TLS/proxy/timeout, HTTP pool (separate redirect-policy key) and
  generation-guarded cache write rules. In particular, the selected network
  settings inherit `accept_invalid_certs` and `bypass_proxy` from Radar;
  an HTTPS scheme by itself is not a guarantee of verified TLS. Real TED
  activation must validate the exact effective certificate and proxy policy.
  A configured read is always fresh: it never reads stale cache or schedules
  background refresh. Cache-disabled configuration does not access a cache
  key. For encrypted cache, the pre-existing Radar key is required; the
  direct facade refuses a missing key before cache file writes rather than
  creating it. Legacy CLI cache initialization is unchanged.
- Preparation is local synchronous OS/config/keyring/cache work. The
  absolute read deadline starts before it and no request is dispatched if
  it has expired. Time between returning a prepared read and consuming
  execute also uses the same absolute deadline; it is not reset at execute.
  A synchronous OS setup call cannot be interrupted safely;
  the future embedding caller must own that blocking preflight explicitly.
  The opaque prepared read is consumed by `execute().await`, which uses
  the same absolute deadline across typed GET requests, retries, paging,
  parse/output checks (including post-completion deadline check), and does
  not spawn detached work. The deadline is rechecked after cache generation,
  before each dispatch/retry, and before publication/success. Synchronous
  local cache locks/writes and parsing/serialization are not forcibly
  preemptible, so blocking local work may delay return; no late successful
  read is reported. TED needs an explicit blocking-work lifecycle before
  promising strict wall-clock cancellation. There is no implicit fallback.
- Raw decoded input is bounded (including cumulative search pages), and
  successful pretty JSON + newline must fit the output limit. Strict
  issue identity/shape and search page guards reject invalid responses.
  First-page failures, output-limit failure and errored partial results
  never become successful JSON. The facade emits sanitized error categories
  and trusted HTTP status only; partial failure exposes counts, not partial
  bodies, and does not forward legacy error/diagnostic text. As in the legacy
  transport, successful complete JSON can be generation-guarded into the
  cache before Jira-specific identity/shape and output-budget validation;
  publication is not proof that the facade admitted the typed result.

## Owned session and cooperative fence

An embedding caller can own a `ConfiguredReadSession` for one runtime,
with a separately owned HTTP pool, and pass a `ReadControl` containing
the exact already-admitted Tokio monotonic deadline. The standalone
prepare API and default executable retain their endpoint/TLS policy.
The owned session intentionally refuses insecure certificate settings
before any credential/cache handling. The session operation
borrows its owner; execute requires Tokio time and I/O on that owner's
runtime. Dropping the session before the runtime avoids sharing its
clients across runtime owners.

The shared sticky cancellation fence is checked before/after synchronous
config/secret/cache work, after cache file-lock acquisition, before
dispatch/retry and transaction commit, after response parsing/output
validation, and at the final result. Cancellation wakes the async execute
future. This is cooperative, not atomic with a request send or DB commit;
a request/commit already started cannot be undone, and blocking OS work
can delay observation. Configured cache file lock contention uses
cooperative 20 ms retry checks, while the legacy lock path is unchanged.
The owner must retain and drain physical work even
if its waiter has returned; late output cannot be reported as success.

## Before wider TED activation

The current TED child inherits its parent's environment, sets the explicit
RadarRunner cwd, passes
`--json --fresh` and optionally `--no-daemon`, and supplies the error nonce
for its child protocol. Verify exact child-vs-direct cwd/settings path,
inherited secret ENV semantics and daemon selection, active profile and
explicit profile flags (if any), including daemon-side request environment
restrictions, before
selecting a direct route. Do not infer parity from just the active profile
name; unsupported configurations must retain the legacy route by explicit
policy or fail closed, never silently fall back after a direct failure.
Cache-key absence is a deliberate typed error; surface it rather than minting
a key or disabling encryption.

The child watchdog can terminate its subprocess, unlike nonpreemptible
in-process local setup/cache/parse work. TED must explicitly own and supervise
that work (including cancellation and drain), avoid orphaned blocking tasks,
and demonstrate equivalent timeout and user-visible error evidence before a
real opt-in. The opt-in one-shot CLI owner does not establish such a watchdog;
it joins physical work before returning, and the drain can be unbounded
if OS work does not return. Unlike legacy child termination, this
pilot has no forced termination or crash workaround. Keep it feature-off
in shipped binaries and do not roll it out as a default. Daemon/Tauri/MCP routing
remains disabled.

## Evidence and limitations

Synthetic local/test-only fixtures cover path/profile mismatch before
credential resolution, malformed requests and responses, decoded/wire
bounds, sanitized HTTP errors, partial failures, expired deadline, existing
key-only policy, fresh generation-guarded cache publication, an exact
two-page search wire budget, a pinned loopback GET, a stalled response
deadline, and a refused redirect with no target connection. No real corporate endpoint or keyring is required for these
fixtures. This is not a speed comparison or a default switch.

The narrow library target deliberately keeps existing transport/config/cache
modules private and shares their source with the legacy binary. Some
CLI-only dependencies in the same package may be built even though the
facade does not import CLI/MCP/write-tool modules. Link size/build cost must
be measured before a separate dependency split or a Windows TED opt-in.

## Windows CI gate

The Windows Radar workflow keeps the default binary/integration test suite
and default lint. It additionally compiles/lints all targets with the
non-default feature (including draft PRs) and runs the feature-enabled
library tests on full ready-PR/main/manual gates, or on a tagged rebuild
when verified full-test evidence cannot be reused. Feature-enabled binary
and integration tests are not repeated. The disabled Mac job remains
unchanged. Release proof requires successful named steps for both added
checks; older or skipped feature checks cannot stand in for this gate.
Radar source and workflow/policy changes invalidate matching evidence.
These synthetic checks do not measure actual service latency or establish
real VDI acceptance, and do not enable the feature in shipped binaries.
