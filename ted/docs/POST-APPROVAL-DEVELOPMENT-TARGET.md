# Post-approval development target — preview and integration HOLD

The approved draft is a business decision, not a durable exclusive writer
lease. Users may want to preserve a short analysis session after approval or
choose a new development context later. The UI can show both choices after
approval; the alternative is explicitly a **read-only preview**, not an
effective target change. The existing approved target and its controls remain
unchanged. No new terminal/instruction/record is created by the preview.

## Current reason for HOLD

- `AnalysisState.approval` is the legacy separate-session approval slot;
  `same_session_approval` holds the original analysis binding. Existing
  `SameSessionBinding::verify`, `same_session_candidate` and `approve_with`
  reject a competing separate record or target conversion. They must not be
  bypassed by a browser-only flag, copied prompt or ordinary resume.
- `analysis_session.launched=false` is not a durable never-dispatched receipt.
  Launch can precede the persisted marker; process loss, external dispatch,
  retry, downgrade or missing provider evidence can leave ownership unknown.
  Closing a TED record is not proof that a writer exited.
- Older clients read the legacy slot: retaining that slot as active while
  using a new target override can permit old target execution. Copying a
  previous approval into the alternate slot would also rewrite its original
  intent and potentially discard on downgrade. Current behavior is therefore
  deliberately unchanged, including CLI/MCP/HTTP.

## New jobs: two-phase first target (implemented; actual Windows acceptance pending)

Separate immutable analysis content approval from first target selection.
For new jobs, first approve only the business content using exact native
revision/digest evidence and persist it in a versioned, protected content-only
receipt list in the existing story-locked work record (both legacy active approval slots absent). No development session,
target grant or prompt is prepared yet. The UI then shows **two actual choices**
at development stage; after the person selects one, use the existing separate exact
native target approval (now also bound to the current receipt digest). If the user selects same-session, preserve the original
analysis UUID/context; if separate, reserve a new UUID. This design avoids
the unsafe need to revoke an existing target before the first choice.
Do not import old approvals automatically; a previously prepared separate
target is still fenced until independent ownership evidence exists.

The new content receipt list is bounded at sixteen and prior receipts are retained by this version. Changes of draft/revision/package digest invalidate pending content; repeat native review is required. Older readers see no active approval pending target selection; an older writer can drop new metadata, so downgrade can require re-review. A currently approved target is never overridden by the new operation. The existing target creation/approval protocol is reused; no exclusive writer lease, new protected journal, old-binary writer exclusion or actual native crash guarantee is established here.

## Future existing-target reassignment (not implemented)

The synthetic `post_approval_target_model` test demonstrates content-only
first phase, exact later target CAS, immutable history and modeled vacancy/
owned-analysis versus unknown refusal, without a production storage or native
authority claim. Its old-reader JSON projection is illustrative, not a
downgrade test against shipped binaries.

1. Preserve the exact previous approval payload, revision, draft digest,
   question decision, review timestamp and original target as immutable history;
   never clear, modify or reinterpret that historical content. A target grant
   cites the immutable approval digest, exact package binding digest/revision,
   canonical worktree authority domain, old/new full identities (record,
   provider, UUID, original and canonical cwd, repo/branch), prior generation,
   rollback epoch, actor/operation and expected receipt. A new separate session
   must be reserved with its generated identity before the person sees the
   native preview; changing provider can never mean same-session.
2. Before issuing or redeeming native one-time target authorization, obtain the
   exact durable writer fence for both old/new scope, with independently
   authenticated identity and no pending, starting, live or unknown writer.
   Merely prepared, closed or elapsed is insufficient. Acquire the global
   admission lock then scoped story/checkout locks in the established order;
   under the lock recheck current immutable analysis/package digests, actor,
   generation, identities, scope, legacy state and reservation. Deny unresolved
   aliases, duplicate identities or incomplete process evidence. For a live
   analysis process that would continue as development, the E2 protocol must
   bind its exact already-owned process/lease without a second dispatch.
3. Show a bounded native Windows default-No confirmation of the precise effect,
   including old target retired and new target selected, retained history,
   provider, full UUID/cwd and generation. No HTTP/MCP/CLI confirmation flag
   redeems this approval; those surfaces can read only the exact target state
   and allowed actions. No provider process or input begins by switching.
4. Atomically commit append-only receipt, next grant generation and active
   target pointer with the preserved approval and all session records. Every
   entrypoint (prompt preview/copy, open/resume/attach/start, package/terminal
   operations and old binaries) must resolve that single grant and block
   retired targets. Older clients must see **no active legacy approval**
   after transition, while immutable approval/target history remains in a
   durable versioned store they cannot overwrite. Prevent unsupported old
   writer/rollback or downgrade; never automatically migrate live sessions.
5. Crash before commit retains previous grant; crash after commit returns the
   same operation receipt only, never creates a second target. Revocation or
   rollback creates a new monotonic generation; no restore of old authority.
   No stale/copy/approval/unknown dispatch can resurrect an old target.

Required tests: same→new and new→same before/after durable dispatch+exact
exit, same live native lease transformation, cross-provider rejection,
identical UUID across targets, cwd/reparse/repository changes, all analysis
and package digest/revision drifts, actor mismatch/expired or replayed
native proof, crash and lost-reply at each journal boundary, concurrent
competing choice+launch/retry/close, post-switch inactive target denial in
all entrypoints, downgrade/old executable, actual Windows ACL/handle/ConPTY
proof, CLI/MCP/HTTP read parity and no mutation outside native authority.
No production target reassignment, real session/provider, or user worktree was
accessed or tested by this feature. The new first-target workflow is not a replacement for the held E2 lease/fence.
