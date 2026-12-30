# Native local evidence annotation (held rollout)

This is a staged local evidence annotation, **not a worklog reconciliation
or replay authorization**. It deliberately accepts only an uncertain
attempted receipt, never a preflight-blocked receipt; the older blocked
observation flow has a different dispatch fence and is not interchangeable.

After the read-only exact-ID/marker preview, the bundled TED desktop may
present a separate native dialog. The dialog derives the date, issue,
minutes, backend, positive ID, exact saved revision and evidence digest
from local state and fresh Radar observation. No web-provided evidence or
confirmation Boolean is accepted. The desktop startup Radar config, cwd
and state root are pinned. Only the platform's trusted native dialog can
mint a purpose-bound in-memory proof; unsupported platforms deny it.
The proof never leaves the desktop process or appears in any interface.

After confirmation the operation acquires the existing cross-process day
claim, re-reads positive remote evidence, checks the exact saved revision,
and rejects changed/unknown/incompatible evidence, duplicate locally
associated IDs, and already-recorded annotations. The local record is
embedded atomically in the same draft (no separate sidecar transaction).
It retains the original attempted payload, token, outcome, error, remote ID,
and uncertain status. It has an original revision, context/evidence
digest, positive observed ID and timestamp. A successful rename followed
by a local persistence reporting error is recognized by exact desired
revision and retried locally only; no renewed dispatch or evidence call.
The bounded read and pinned root checks fail closed on invalid metadata.

The original uncertain status continues to block the whole day including
automatic retries. An annotated receipt is additionally refused by the
ordinary send preview. CLI, MCP and HTTP remain read-only; inventory may
show the recorded numeric observation ID as *local metadata* only, never
current remote proof. The native UI disables sending and does not overwrite
unsaved edits. Native Windows interactive proof and transport security
(including fresh/non-cached verified TLS) must be confirmed before rollout.
No corporate data, native user approval, remote write, send, replay, or
release was exercised by synthetic tests.
