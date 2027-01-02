# Direct Radar read: lifecycle preparation (inactive)

The non-default Cargo feature `direct-radar-read` privately links the
same-workspace Radar configured read library, with Radar's default binary
allocator feature disabled. The existing TED `RadarBridge::read`,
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
runtime. Admission is fail-fast, one slot including preflight, execution,
and a pending handoff; no request waits behind another job. It owns the
one-shot typed facade, rather than moving blocking local OS work onto UI
or request workers. No fire-and-forget async or blocking task is used by
the worker. The waiting request uses an absolute admitted deadline. Drop
or timeout closes its response channel; the physical job retains admission
until completion. Before and after synchronous preparation it checks
cancellation, shutdown, and deadline, and while executing it selects
cancellation/shutdown or the bounded facade result at async suspension
points. Closing admission is separate from joining the worker. The owner
must start and drain on an ownership thread (not UI or Tokio request
threads); Drop also joins rather than silently detaching.

This is a real owned worker boundary but not a claimed kill watchdog.
In-process OS config/keyring/cache setup, cache locks and writes, and
parse/serialization cannot be preempted. A cancelled or timed-out caller
can return earlier than physical completion, while admission remains
held. Drain can wait for such work. The facade's existing internal
deadline starts at prepare, and the outer admitted deadline starts
earlier. Before activation the same exact deadline and cancellation
fence must be threaded into the facade before dispatch/retry after
nonpreemptible local sections. Do not claim equivalence to terminating
a child subprocess. Persistent pooled clients also need a verified
runtime owner lifespan (no unsafe cross-runtime pool reuse on restart).

## Remaining activation gates

1. Integrate explicit worker ownership into CLI, desktop daemon, Tauri
   and reload/shutdown paths. Close admission first, cancel, drain and
   join outside UI/request threads; never hang a UI or silently detach.
   Define truthful timeout/shutdown behavior for unavoidable OS stalls.
2. Thread exact admitted deadline/cancel fences into direct facade dispatch
   and cache boundaries, verify runtime/pool identity on owner restart.
3. Add explicit configuration pin/selection only after gates above; feature
   off, default subprocess, raw and all writes remain unchanged. Preserve
   TED typed response and Output/status classification; add feature-on
   Windows tests and synthetic CLI/MCP/HTTP comparison, then measure
   latency before any live opt-in. No real credentials or service calls
   are part of local source fixtures.

Authored tests cover eligible mapping, pin/no-daemon rejection,
admission retained after waiter abandonment, closed worker drain,
expired waiter, and an actual pinned synthetic loopback read with explicit
profile mismatch. These need the consolidated test gate.
