# Recorded deployment evidence summary (v1)

This is a **read-only local historical advisory** for one explicitly selected
deployment task, service, environment and expected full commit. It never
triggers a deployment, contacts Jira/Bitbucket/Jenkins, reads a raw console,
writes a task, merges a PR, performs a health probe or starts tests.

```text
ted deploy --config ted.toml evidence-summary test DEMO-10 Alpha aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
```

The optional `--max-age-seconds` chooses a local observation freshness window
(default 3600, range 60–86400 seconds). The exact same projection is available
as the MCP tool `ted_deploy_evidence_summary` and authenticated
`POST /api/deploy/evidence-summary` with:

```json
{
  "env": "test",
  "key": "DEMO-10",
  "service": "Alpha",
  "expected_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "max_age_seconds": 3600
}
```

The service value is the exact service in the existing deploy record, not a
guess from another Jira task or an arbitrary URL. The selected environment
and repository must still be explicitly configured; duplicate task or
repository identities, ambiguous configuration, unknown scope or invalid
branch relation fail closed. The request may read historical records when
watching is disabled, without enabling it.

## Evidence levels

- `deployment.evidence.state = verified` means only the expected full SHA
  matches the **recorded** exact numbered successful Jenkins build's task,
  repository, target, tag and resolved commit evidence from the existing
  deploy verifier. It is not an independent live deployment verification.
- `mismatch` means exact recorded deployment proof points to a different
  full SHA. The branch head is separate evidence and may have advanced
  since the expected deployment.
- `partial` means the selected record was available but cannot prove the
  deployment (e.g. Jira reports success without exact JenkinsTag binding,
  a build is running, or a deployment attempt is pending).
- `unknown` means missing, stale, future-dated, invalid, contradictory,
  incomplete, capped or ambiguous evidence. In particular a legacy Jira
  version suffix, a short SHA, build success alone, or a successful Jira
  phase never establishes a matching deployment.

Even a matched recorded deployment leaves the **overall summary partial**.
There is no existing local test-run or runtime-health record bound to this
exact commit, environment and deploy evidence. Test counts and run ID are
null, never invented zeros; test and health observations remain unknown.
Release readiness is not assessed. Jenkins build success is not test
coverage or service-health proof.

The report includes per-task checked_at, captured numbered-tag evidence
time, optional exact linked build observation and exact watcher build
outcome/timestamp from `jenkins.json`. The general watcher can corroborate
only its exact configured job/number/URL with valid local recorded timing;
unrelated or stale jobs are unknown. A contradictory exact build outcome
blocks positive verification. In a dynamically configured Jenkins setup
where TED has a recorded resolved Radar base, the binding is explicitly
historical; the current gateway is not independently resolved.

The existing per-task checked_at is independent of the full-cache polling
timestamp; the latter is never substituted for task freshness. Pending
commit counts are emitted only for a consistent recorded complete history
comparison (including an explicitly observed empty list); missing or
truncated evidence is null. These cache reads are separate, bounded
observations, not an atomic snapshot of the remote environment.

## Storage and disclosure

No new store is created. The projection reads only existing
`deploy.json` and, if a valid numbered build link is observed,
`jenkins.json` (8 MiB each). It uses the same guarded local metadata
reader as WorkReadModel: no-follow regular, single-link files; configured
root and file identity/length/time checked around reading; bounded retry
on replacement. The deploy record digest is checked again after optional
watcher evidence. File paths, raw state rows, raw URLs, job/branch/tag
names, credentials, error text, commit authors/messages and console logs
are not emitted. Only source digests, hashes, typed state, exact requested
scope and full commit IDs, build numbers, counts and timestamps are
returned. The local editable cache is evidence, **not cryptographic
attestation or authorization**.

## Tests

`cargo test --locked --test deploy_evidence_summary_parity` exercises the
actual CLI, MCP and authenticated local HTTP route against synthetic
records written with the existing deployment and Jenkins Store types.
It verifies exact scope and commit match/mismatch, stale/invalid/
contradictory sources, legacy and missing evidence, absent test data,
bounded and linked-file denials, and no record mutation. No real corporate
endpoint, configuration or provider is used.
