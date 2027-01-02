# Direct Radar read: lifecycle preparation (inactive)

The non-default Cargo feature `direct-radar-read` privately links the
same-workspace Radar configured read library, with Radar's default binary
allocator feature disabled for a TED-only build. A multi-package
build can unify Cargo features, but the Radar global allocator is
declared only in Radar's binary main, not its library or TED. The existing TED `RadarBridge::read`,
subprocess default, CLI, MCP, HTTP and every writing operation are unchanged.
No TOML opt-in is consumed yet; enabling the compile feature alone does
not start a worker or change dispatch. This avoids a misleading
configuration switch before the embedding lifecycle is complete.

## Child parity and pinning

Today TED starts the Radar executable with `--json --fresh`, optionally
`--no-daemon`, explicit bridge cwd and inherited process environment
plus the one-shot error nonce. It does not pass `--profile`. The
daemon-forwarded child may use scoped per-request ENV rules; direct
execution does not substitute for that authority. The typed worker
mapping therefore requires `RadarConfig.no_daemon = true`, absolute
cwd/settings path, explicit nonempty active profile, bounded input and
existing valid timeout/output limits. Only existing validated typed
JiraIssue, JiraIssueFields, JiraSearch may map; raw argv and other
reads remain ineligible. The library rechecks exact settings path and
active profile before credential lookup; it resolves the existing
credential, TLS/proxy and cache policy, not another provider. There is
no synthetic/merged profile and no credential transfer. Missing encrypted
cache key is an explicit error; no mint, disable-encryption or fallback.

The eventual integration must verify actual effective certificate/proxy
settings (accept_invalid_certs and bypass_proxy are inherited), the
no-daemon child baseline, identity and environment semantics. It must
map library sanitized status and errors to TED's existing Output and
typed error contract, validate responses as before, and retain refusal
evidence; no direct error may cause implicit subprocess retry.

## Single owned lifetime

One explicit worker owns a persistent OS thread and single-thread Tokio
runtime with Tokio time and I/O enabled. That thread creates its own
opaque configured session and HTTP client pool, dropping the session
before the runtime. Admission is fail-fast, one slot including preflight, execution,
and a pending handoff; no request waits behind another job. It owns the
one-shot typed facade, rather than moving blocking local OS work onto UI
or request workers. No fire-and-forget async or blocking task is used by
the worker. One exact absolute admitted deadline and sticky cancellation
fence are shared with the configured facade. Drop or timeout cancels the
fence and closes the response channel; owner close cancels the same fence.
The physical job retains admission until completion; a late result is
discarded and cannot become a successful waiter response. Before and after synchronous preparation it checks
cancellation, shutdown, and deadline, and while executing it selects
cancellation/shutdown or the bounded facade result at async suspension
points. Closing admission is separate from joining the worker. The owner
must start and drain on an ownership thread (not UI or Tokio request
threads); Drop also joins rather than silently detaching.

This is a real owned worker boundary but not a claimed kill watchdog.
In-process OS config/keyring/cache setup, cache locks and writes, and
parse/serialization cannot be preempted. A cancelled or timed-out caller
can return earlier than physical completion, while admission remains
held. Drain can wait for such work. The facade checks the same admitted
deadline/cancellation before and after local preflight, after cache lock
acquisition, before HTTP dispatch/retry and before cache transaction
commit, and after local work before reporting success. Checks are
cooperative, not atomic with the network send or transaction commit;
a request/commit already started cannot be undone. No write to the
institutional service is admitted. Do not claim equivalence to
terminating a child subprocess. The worker-owned pool avoids sharing its
clients across runtime owners; the actual process/reload lifecycle
still needs integrated verification.

## Remaining activation gates

1. Integrate explicit worker ownership into CLI, desktop daemon, Tauri
   and reload/shutdown paths. Close admission first, cancel, drain and
   join outside UI/request threads; never hang a UI or silently detach.
   Define truthful timeout/shutdown behavior for unavoidable OS stalls.
2. Verify the exact admitted deadline/cancel fence and owned pool on
   actual owner reload/restart, with the new synthetic tests.
3. Add explicit configuration pin/selection only after gates above; feature
   off, default subprocess, raw and all writes remain unchanged. Preserve
   TED typed response and Output/status classification; add feature-on
   Windows tests and synthetic CLI/MCP/HTTP comparison, then measure
   latency before any live opt-in. No real credentials or service calls
   are part of local source fixtures.

Authored tests cover eligible mapping, pin/no-daemon rejection,
admission retained after waiter abandonment, closed worker drain,
expired waiter, invalid/empty extra fields matching legacy validation,
an actual pinned synthetic loopback read with explicit profile mismatch,
and the actual worker cancelling/timing out a stalling loopback body.
Radar fixtures cover exact deadline/pool separation, cancellation before
publication/retry, and rollback of a tentative cache transaction. Local
fixture settings use an inline synthetic token, explicit temp settings
path, disabled cache with encryption flag on, and proxy bypass. No
environment secrets or real keyring are read by these fixtures. The
consolidated test gate must execute them.
