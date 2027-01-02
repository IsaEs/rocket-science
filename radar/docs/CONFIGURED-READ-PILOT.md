# Private configured Jira read facade

The same Radar package provides a library target `radar_read` with the
explicit, non-default Cargo feature `configured-read`. No executable
command, TED runtime route, production default, or public registry is added.
The only exposed operations are typed Jira issue detail and bounded search
(start 0, limit 1–100; no all mode). The binary still uses its existing
CLI/MCP/daemon entry points. TED is not yet linked to this facade.

## Authority and lifecycle

- `prepare_jira_read(cwd, settings_path, profile, operation, limits)` checks
  request syntax and positive, bounded input/output/timeout limits. It
  requires an absolute pinned path matching Radar's existing settings-path
  resolution for the given cwd, and an exact active profile match. There is
  no alternate settings/profile fallback. The same existing config parser,
  endpoint ENV binding and token resolver run only for the selected Jira
  endpoint. No actual token/base/transport getters are exposed.
- The facade reuses the physical Radar config, cache, HTTP and typed Jira
  adapter sources, not a copied resolver. It uses the same package version,
  TLS/proxy/timeout, HTTP pool and generation-guarded cache write rules.
  A configured read is always fresh: it never reads stale cache or schedules
  background refresh. Cache-disabled configuration does not access a cache
  key. For encrypted cache, the pre-existing Radar key is required; the
  direct facade refuses a missing key before cache file writes rather than
  creating it. Legacy CLI cache initialization is unchanged.
- Preparation is local synchronous OS/config/keyring/cache work. The
  absolute read deadline starts before it and no request is dispatched if
  it has expired. A synchronous OS setup call cannot be interrupted safely;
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
  bodies, and does not forward legacy error/diagnostic text.

## Evidence and limitations

Synthetic local/test-only fixtures cover path/profile mismatch before
credential resolution, malformed requests and responses, decoded/wire
bounds, sanitized HTTP errors, partial failures, expired deadline, existing
key-only policy, fresh generation-guarded cache publication, and a pinned
loopback GET. No real corporate endpoint or keyring is required for these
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
