# Radar daemon: secure IPC, user isolation, and CLI equivalence

**Status:** Linux lifecycle and forwarding are implemented and locally
validated. The macOS native peer-credential code path is included but could
not be cross-compiled in this Linux environment. The Windows named-pipe
transport is implemented (protocol, framing and request handling are shared
with Unix); it is cross-compiled and clippy-checked from Linux and exercised by
`tests/daemon_ipc.rs` in Windows CI. Manual validation on a real Windows host
(different-user rejection, elevated vs. normal sessions) is still outstanding.

## 1. Goals and invariants

The daemon will own reusable HTTP clients and connection pools between CLI
invocations without opening a TCP listener. A daemon is scoped to the effective
OS user and privilege boundary. If IPC is unavailable, commands continue in
standalone mode; IPC must never be required to use Radar.

Required behavior:

- Never accept remote IPC clients or trust a client-supplied user identity.
- Verify peer identity using kernel credentials on every accepted connection.
- Keep cache, lock, and socket paths in a private, user-owned directory.
- Bound every frame before allocation/deserialization; maximum payload is 16 MiB.
- Bind a daemon handshake to both a protocol version and the running executable
  SHA-256. A stale daemon rejects the client and shuts down before replacement.
- Do not retain tokens in daemon state. Resolve secrets in the request's user
  context; temporary token values must be zeroized.
- Preserve stdout, stderr, output order, exit code, cancellation, cwd, profile,
  active configuration, and environment-variable semantics. If any of these
  cannot be preserved, run standalone instead.

## 2. Transport and filesystem boundary

### Linux and macOS (implemented)

Use `$XDG_RUNTIME_DIR/radar/daemon.sock` only when the runtime directory is
owned by the effective user and has private permissions. Otherwise use
`/tmp/radar-<euid>/daemon.sock`. Create the Radar directory with mode `0700`,
the socket with mode `0600`, and reject symlinks, non-socket stale paths, or
paths owned by another user. On Linux, verify
`SO_PEERCRED.uid == geteuid()`; on macOS, use `LOCAL_PEERCRED` and verify the
effective UID.

The process lock and socket are in the same private directory. The kernel lock
is authoritative; a PID file is informational only. Elevated and
non-elevated processes have different effective UIDs and therefore different
directories and sockets.

### Windows

Use a named pipe scoped to the user's SID and elevation/integrity boundary.
Implemented: the pipe is `\\.\pipe\radar-daemon-<sid>-<e|u>` (`e` elevated,
`u` normal, so the two integrity levels never share a daemon). The server is
created with a protected DACL `D:P(A;;GA;;;<sid>)`, `PIPE_REJECT_REMOTE_CLIENTS`
and `FILE_FLAG_FIRST_PIPE_INSTANCE` (no pre-created pipe squatting). Each side
resolves the peer process (`GetNamedPipeClientProcessId` /
`GetNamedPipeServerProcessId`) and requires the same token user SID and
elevation. The client opens the pipe with `SECURITY_IDENTIFICATION` so the
server cannot impersonate it. The single-instance lock is a file lock in
`%LOCALAPPDATA%\radar\daemon-<sid>-<e|u>.lock`. The daemon is started detached
(`DETACHED_PROCESS | CREATE_NO_WINDOW`).

## 3. Framing and handshake

Messages use a four-byte little-endian payload length followed by a bincode
payload. Lengths of zero or greater than 16 MiB are rejected before allocating
the payload buffer. The first client frame is a handshake containing the
protocol version and SHA-256 of the current executable. The daemon responds
with its protocol version, binary hash, PID, and compatibility status.

Protocol mismatch or binary-hash mismatch is a hard rejection. The old daemon
stops accepting connections, completes its current bounded operation, removes
its socket, and exits. The client waits for the process lock to become
available before starting the replacement.

## 4. Request context and execution equivalence

An execution envelope carries raw UTF-8 argv, cwd, and only the environment
variables referenced by the selected profile's `ENV:` token entries. The
command-line arguments carry profile, Graylog environment, and OpenShift
cluster selectors. Settings are reloaded for every request, so the daemon
cannot reuse a stale settings snapshot. Secret values are never written to
logs or persistent daemon state.

The shared command executor is the only command implementation: standalone
mode invokes it directly, daemon mode invokes it with a per-request context.
The daemon does not reuse settings, profile, cwd, or token values from the
request that originally spawned it.

Stdout and stderr are separate ordered byte-stream frames, followed by one
deterministic exit frame. Long-running commands stream rather than buffer.
Ctrl+C sends a cancellation frame, aborts the request future, and returns exit
code 130. General command errors return exit code 1.

## 5. Lifecycle and fallback

The lifecycle is: first normal Linux CLI invocation starts a detached daemon
while executing the command standalone; subsequent invocations use IPC when
available. IPC connection and handshake each have a 50 ms timeout; failure
before a request is sent falls back to standalone. Once a request is sent, the
client never replays it after a connection failure, preventing duplicate
mutations. The daemon exits after 15 minutes with no active requests.
`radar daemon status|stop` provide manual inspection and shutdown;
`--no-daemon` bypasses IPC.

The Linux daemon forwards supported service commands through the shared
executor and retains its HTTP client pool between requests. MCP, init, doctor,
cache-management, and daemon-management commands remain standalone. Non-UTF-8
arguments also force standalone execution.

## 6. Remaining validation gates

Before declaring the IPC vision complete:

1. Unit-test frame bounds, malformed payloads, protocol/hash mismatch, and
   stale-socket recovery.
2. Verify same-user acceptance and different-UID rejection with OS credentials;
   verify private directory/socket permissions and lock exclusivity.
3. Compare standalone and daemon stdout, stderr, exit codes, JSON/text output,
   cwd-local settings, profile/env overrides, `--fresh`, mutation invalidation,
   Ctrl+C, and streaming logs byte-for-byte.
4. Run Linux, macOS, and Windows CI. Windows daemon support stays disabled until
   the named-pipe DACL and remote-client rejection tests pass.
5. Measure cold and warm p50/p95/p99, RSS, idle wakeups, and TLS connection reuse
   against standalone. Do not promise zero-millisecond startup or latency.
