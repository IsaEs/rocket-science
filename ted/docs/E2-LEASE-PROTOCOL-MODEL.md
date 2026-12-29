# E2 durable actor/lease protocol foundation (test-only, HOLD)

This is an isolated executable **protocol model**, not a shipped agent manager.
The module is compiled only with `cfg(test)`; it adds no command, MCP/HTTP
route, process dispatch, provider invocation, migration, or product-state
writer. It uses synthetic test identities and disposable fixture state, not
real users, Git checkouts or provider sessions. Existing E2 admission and
handoff fences are unchanged. **Do not merge/release E2 on this evidence.**

## Record and transition contract

One bounded durable record per *modeled canonical checkout scope* contains a
schema, scope identity, revision, owner generation, rollback epoch, and a
closed typed phase. Every mutation requires the complete previously observed
scope/revision/generation/epoch/owner CAS **and** an authority supplied by a
hypothetical trusted authenticator/executor. The record is strictly validated
before and after mutation. Counters are monotonic and cannot wrap.

| Current state | Authorized action | Next state |
| --- | --- | --- |
| Vacant | Controller grants actor | Granted (new generation) |
| Granted | Exact owner begins attempt | Starting (durable pre-dispatch fence, attempt = committed revision) |
| Granted | Controller revokes/rolls back | Vacant (new generation) |
| Starting | Exact executor proves bound attempt and process fingerprint | Live |
| Starting / Live | Controller or exact executor marks uncertainty | Unknown, preserving any recorded exact process fingerprint |
| Live / Unknown with recorded fingerprint | Exact executor proves matching attempt **and** exact process absence | Exited |
| Exited | Controller revokes/rolls back | Vacant (new generation) |
| Vacant | Controller models rollback | Vacant (new generation + epoch) |

Rollback also advances the epoch; it never restores an old lease or rewinds
generation even if the same actor is granted again. Actual work restore,
archive replay/reconciliation and baseline review are separate. No timeout,
process ID alone, missing record, stale generation, self-asserted actor name
or unknown dispatch permits another writer. An uncertain dispatch lacking an
exact recorded process identity cannot be cleared by the model. Loss of an
executor leaves it fenced, not silently expired. No second begin can occur
until exact exit and an authorized release/grant.

A trusted production authenticator must bind the controller/owner/executor
principal and capability to the OS process, checkout scope, operation,
generation and approved effect. The model's private `Authority` and fake
`Fingerprint` are deliberately injected test stand-ins, **not** real
authentication or verified OS evidence. Local same-user code able to modify
the store or execute providers externally is not contained by the model.
The copied caller's actor string, a boolean or UUID is not sufficient.

## Synthetic persistence and process-boundary tests

Fixture-only state is stored in a dedicated temporary directory with a scope
marker. Independently opened, single-link, nofollow, already-created lock
leaf is acquired with a bounded five-second wait and held by the OS across
bounded state reads, authorization/CAS,
same-directory exclusive staging, atomic single-file publish and exact
readback. Missing/linked/corrupt record or lock fails closed; no auto-init or
cleanup on an observation. Competing cooperating processes cannot both commit
the same expected revision. Random staging leaves never replace the lock.

Crash injection uses the Rust **test executable** exiting before rename
(after exclusive staging) or after verified publication, never an agent.
Before rename, the old record survives and an orphan stage is not authority;
after rename, the durable Starting record survives process exit, leaving
unknown ownership fenced. The tests exercise actual cross-process grant and
begin-versus-revoke races, stale actor/generation/scope, PID fingerprint
mismatch, uncertainty, monotonic rollback and overflow. This demonstrates
process-crash recovery of the isolated fixture only. The underlying atomic
file helper verifies identity/length and file sync, not hostile same-user
rename/write races or directory power-loss durability.

## Production integration remains HOLD

1. Bind a single verified canonical checkout identity (repository/worktree
   OS identity, aliases and allowed roots) to a durable authority domain;
   authenticate actor/effect via native user approval and trusted process
   channel. Reject old/unrecognized state, other process roots, symlink/
   junction/hardlink or unsupported identity; prove installation/ACL boundary.
2. Integrate *all* entrypoints (ordinary/local/host/external start and resume,
   attach, create, transfer, rollback, terminate, migration, CLI/MCP/HTTP and
   legacy deployments) under one coherent lock order. Existing admission
   lock ordering must be preserved; no direct spawn or raw registration
   outside the common durable reservation. Never select another authority
   root for the same checkout. Treat missing claim evidence as unknown.
3. Persist pre-spawn reservation before any provider dispatch; bind exact
   attempt to an authenticated executor and post-spawn native PID plus
   birth/identity and verified exit. A crash after spawn but before receipt
   remains unknown until independently proven; do not auto-clear/retry.
4. Journal the actual work/rollback/epoch/archive transaction with immutable
   reviewed payload and recoverable intent; establish fsync/rename and
   native Windows directory/ACL/handle semantics. Inject faults at initialization,
   staging, publication, process spawn, receipt, exit and rollback archive/
   epoch/work/cleanup boundaries, reopen from independent process, verify
   no second writer or old approval can revive. No rollback restores the
   prior generation; monotonic authority journal never rewinds.
5. Test native Windows/ConPTY/terminal host (including crash, junction,
   alternate aliases, OS PID reuse/permissions and real executor identities)
   and complete cross-process integration tests before any rollout. No user
   Windows/VDI actions were performed by this model.

No current E2 live release or board completion follows from these synthetic
tests. This is a useful falsifiable protocol baseline for subsequent work.
