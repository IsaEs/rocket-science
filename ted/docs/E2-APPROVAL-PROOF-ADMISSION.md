# E2 local approval proof / owner CAS composition (test-only; HOLD)

The daemon's existing X-Ted-Token authenticates a local dashboard session, not
an individual actor or executor. Its constant-time check does not bind actor,
worktree, owner generation, operation, or OS process. Existing session
UUIDs and handoff claim tokens are identifiers/capabilities, not authenticated
principal identities. Neither is a valid replacement for E2 actor authority.

This slice is compiled only inside tests and uses the **existing** approval
proof implementation's random, hashed, expiring and one-use binding machinery
on an isolated private table. The fixture, standing in for the trusted
approval issuer, binds scope/revision/owner generation/rollback epoch/owner,
distinct operation (ordinary start/resume/handoff start/grant/revoke/rollback)
and exact synthetic provider/session/record. The operation selects the typed
model authority; no caller token string alone is transformed into authority.
Redeeming a mismatched proof burns it; replay is denied. An exact valid proof
still needs the durable CAS. This is effect authorization, not authentication
of the actual actor or OS caller. A test-only issuer is not a native dialog,
and a capability is not proof of identity.

Tests assert no mutation on mismatched binding, missing proof, replay,
cross-process foreign proof, stale same-owner generation after rollback,
and a trusted fixture process exiting before vs after durable publication.
After publication Starting remains fenced; there is no child dispatch in these
tests and no auto-clear of the lost attempt. Existing production launch guards
and native claim, resume, and process-evidence tests remain independent:
the fixture lease does not wrap them, and it cannot confer their permissions.

No runtime code, daemon endpoint, provider, launcher, or CLI/MCP route uses
this adapter. No provider binary, user credential, corporate workspace or
actual user process is touched. Full E2 is HOLD until actual per-principal
authenticated trusted executor integration, all ordinary/current/legacy
dispatch routes and a single durable lock domain are demonstrated, plus
native Windows process/ACL/crash/rollback proof. Production integration must
not use the synthetic authority constructor or a self-asserted actor.
