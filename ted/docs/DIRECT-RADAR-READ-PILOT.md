# Direct Radar read: one-shot experimental CLI pilot

The non-default Cargo feature `direct-radar-read` privately links the
same-workspace Radar configured read library, with Radar's default binary
allocator feature disabled for a TED-only build. A multi-package
build can unify Cargo features, but the Radar global allocator is
declared only in Radar's binary main, not its library or TED. The existing
TED `RadarBridge::read`,
subprocess default, other CLI commands, MCP, HTTP, desktop/daemon and
every writing operation are unchanged. No new TOML opt-in is consumed.
Enabling the compile feature alone does not start a worker or change
dispatch. One existing CLI command has explicit invocation-only flags
in feature-enabled development builds:

```
ted radar --config <ted.toml> --cwd <absolute-cwd> jira-issue DEMO-1 --direct --direct-settings <absolute-settings.json> --direct-profile <active-profile> --direct-input-bytes 65536
```

This is an experimental **read-only** operation, not a new default or
release-package feature. The existing TED config must have
`[radar].no_daemon = true`. All direct flags are required together.
There is no implicit fallback on failure. Default builds do not expose
these flags; release binaries remain feature-off.

## Child parity and pinning

Today TED starts the Radar executable with `--json --fresh`, optionally
`--no-daemon`, explicit bridge cwd and inherited process environment
plus the one-shot error nonce. It does not pass `--profile`. The
daemon-forwarded child may use scoped per-request ENV rules; direct
execution does not substitute for that authority. The typed worker
mapping therefore requires `RadarConfig.no_daemon = true`, absolute
cwd/settings path, explicit nonempty active profile, bounded input and
existing valid timeout/output limits. Only existing validated typed
JiraIssue, JiraIssueFields, JiraSearch may map internally; the CLI owner
exposes only JiraIssue. Raw argv and other reads remain ineligible. The library rechecks exact settings path and
active profile before credential lookup; it resolves the existing
credential, proxy and cache policy, not another provider.
The owned session deliberately refuses `accept_invalid_certs = true`
before credentials or cache handling. The standalone facade and
legacy process retain their existing TLS policy. There is
no synthetic/merged profile and no credential transfer. Missing encrypted
cache key is an explicit error; no mint, disable-encryption or fallback.

The actual CLI route uses the same typed Jira issue response validator
and pretty JSON plus newline as the default child route. The CLI fixture
compares stdout against a synthetic subprocess stub, not a real Radar
process/transport. Independently, the actual Radar legacy and bounded
issue adapters are compared with a mock transport for identical method,
path, encoded query and default/extra fields, and the CLI loopback fixture
checks the exact query from their shared descriptor. These checks do not
imply real institutional latency, authentication or transport parity. Direct errors
are sanitized; trusted HTTP status remains distinct from a transport
attempt. An observed preflight error does not mark an HTTP request sent.
A communication-attempt marker is not proof a request reached the
service. Do not infer live environment parity from synthetic fixtures;
effective proxy/certificate/no-daemon baseline still needs VDI evidence.

## Single owned lifetime

One explicit worker owns a persistent OS thread and single-thread Tokio
runtime with Tokio time and I/O enabled. That thread creates its own
opaque configured session and HTTP client pool, dropping the session
before the runtime. Admission is fail-fast, one slot including preflight,
execution and a pending handoff; no request waits behind another job. It owns the
one-shot typed facade, rather than moving blocking local OS work onto UI
or request workers. No fire-and-forget async or blocking task is used by
the worker. One exact absolute admitted deadline and sticky cancellation
fence are shared with the configured facade. Drop or timeout cancels the
fence and closes the response channel; owner close cancels the same fence.
The physical job retains admission until completion; a late result is
discarded and cannot become a successful waiter response. Before and
after synchronous preparation it checks
cancellation, shutdown, and deadline, and while executing it selects
cancellation/shutdown or the bounded facade result at async suspension
points. Closing admission is separate from joining the worker. The owner
must start and drain on an ownership thread (not UI or Tokio request
threads); Drop also joins rather than silently detaching.

The explicit CLI call starts and drains its worker on the CLI ownership
thread outside Tokio/Tauri. It waits for physical drain before printing
stdout or returning an error even if its waiting deadline expires.
This physical drain may wait **without a finite upper bound** if local
OS work never returns, unlike the existing child-process kill watchdog.
There is no internal forced process exit or crash workaround; the pilot
must remain feature-off in shipped binaries, with no rollout.
Configured cache lock contention polls with a 20 ms cancellation/deadline
check instead of an indefinite blocking lock; legacy lock policy remains
unchanged. Process termination by the OS can still terminate the entire
one-shot CLI, including its worker.

This is a real owned worker boundary but not a claimed kill watchdog.
In-process OS config/keyring/cache setup, cache locks and writes, and
parse/serialization cannot be preempted. A cancelled or timed-out internal
waiter can finish earlier than physical completion, while admission
remains held; the CLI owner waits for drain before returning. The facade checks the same admitted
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

1. The one-shot CLI owner is wired; integrate explicit worker ownership
   into desktop daemon, Tauri and reload/shutdown paths only after acceptance. Close admission first, cancel, drain and
   join outside UI/request threads; never hang a UI or silently detach.
   Define truthful timeout/shutdown behavior for unavoidable OS stalls.
2. Verify the exact admitted deadline/cancel fence and owned pool on
   actual owner reload/restart, with the new synthetic tests.
3. Keep the current explicit CLI pilot separate from any future TOML,
   daemon, Tauri or MCP route. Feature-off/default, raw and all writes
   remain unchanged. Require the feature-on Windows lint, worker and
   actual CLI fixture steps in reusable proof, then measure latency and
   verify real VDI before broader opt-in. No real credentials or service calls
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
consolidated test gate must execute them, plus the actual CLI fixture
that compares stub-process vs direct stdout, verifies absent fallback,
trusted HTTP 403, bounded input, invalid response identity, and refused
profile/no-daemon/TLS/non-loopback HTTP cases. The actual Radar adapter
mock comparison and CLI exact-query fixture cover request shape
separately from the stub's formatting parity. Radar source changes now invalidate TED full CI
proof due to the optional dependency.

## Persistent process fixture (no live route)

The feature-enabled TED binary has an internal synthetic-only stdio host.
It accepts a fixed bounded typed issue fixture, not real Jira data,
configuration, credentials, arbitrary commands, TCP listeners or writes.
No daemon/desktop/MCP/CLI issue-route selection has changed. The parent
launches the explicitly supplied test binary, checks protocol and a fresh
nonce, then checks every reply nonce, sequence and key. Four-byte length
prefixes are bounded before allocation; malformed/oversized/wrong replies
invalidate the stream. Stderr is discarded for the fixture, never buffered.

One mutable owner admits a single request. A timeout or error poisons and
kills/reaps the exact child with bounded reap observation, and a dropped
waiter synchronously requests kill; the owner must explicitly close/reap.
The Windows parent assigns a noninherited kill-on-close job to the exact
child handle before the handshake, failing closed if assignment fails.
Windows native nested-job behavior, parent crash cleanup and termination
timing remain unverified until the consolidated Windows gate. Other
platforms have no claimed parent-death guarantee. Exact build identity
beyond protocol/nonce and the real configured-read service are intentionally
not implemented in this fixture. The feature remains off in release builds;
no live routing or rollout follows from synthetic fixture success.


The fixture launches with a cleared environment, retaining only
SystemRoot/WINDIR on Windows for native startup. Normal TED/Radar
environment inheritance remains unchanged. Errors and timeout poison the
stream; failed job assignment and unavailable pipes request termination
and require observed child exit. New fixture owner tests explicitly close
and reap the previous child before replacement. Dropping during an async
startup/read requests termination but cannot itself await reaping; this
is a fixture-only boundary, not a production supervisor.

The Windows-only parent-crash test uses a separate synthetic test-harness
process, never a real TED/terminal/daemon. It requires an acknowledged synthetic hold state that never reads
stdin again, avoiding a false pass when an idle child exits on pipe EOF.
It obtains PID and creation time from that parent's exact child handle, verifies a retained native
handle refers to that live child, terminates only the fixture parent it
spawned, then observes the exact child handle signaled. The hosted
Windows full CI requires named persistent fixture library and process
steps; old or skipped evidence cannot authorize reuse. This authored test
does not prove native VDI nested-job support or crash behavior until
executed on the target environment. Unix parent-death is not claimed.
