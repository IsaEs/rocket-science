# Synthetic managed Confluence page bundle CAS — D1/D2 evidence, HOLD

This is a **test-only storage model** in `radar/tests/managed_mirror_cas.rs`,
not production mirror code. It is based on [the proposed local refresh
design](confluence_sync_apply_design.md). No existing mirror, raw Confluence
body, credentials, source endpoint, legacy pull/sync/write/migration,
graph/wiki or UI/CLI/MCP route is used or added. No dependency or executable
was added: the disposable database uses the repo's existing redb **2.6.4**
lockfile version. All data and instance/root fingerprints are synthetic.

## Model and actual test contract

One test DB has one synthetic immutable origin (binding, instance and endpoint
fingerprints, positive source root). Canonical framed domain-separated digests
bind the page ID, version, source storage SHA-256, logical location, synthetic
render label and exact five-file manifest (length and raw-byte SHA-256 for
page.md, raw.xhtml, raw-blocks.json, outline.md and meta.json). The model
verifies the stored bundle, not the semantics of real Confluence metadata or
an actual deterministic renderer. Files are bounded opaque fixture byte arrays;
no pages are materialized or edited outside the DB.

The catalog is immutable per generation with parent digest, operation/plan
digest, matching retained receipt and an active pointer; each entry points at an immutable baseline and a versioned managed
overlay (base object, revision, bytes/hash and checkout-active state).
One redb write transaction changes one page, records the immutable next
catalog and operation receipt and advances the active pointer. Before
publication it verifies source, exact expected catalog generation/digest,
selected object, overlay revision, source/version/manifest and clean/no
checkout predicates. Every committed mutation has a checked next generation.
A rollback references a retained historical object but creates a **new**
generation, preserving other pages' current entries. Exact committed replay
returns a historical receipt and cannot publish a second generation;
reusing a key with changed plan fails. Operation keys are test idempotency
keys, **not authenticated approval**.

This intentionally small test model caps four pages, 16 generations, each
part/overlay at 16 KiB, and each encoded value at 512 KiB. It validates bounded
retained lineage and all referenced bundles rather than claiming a production
scalable catalog. There is no cleanup, source registration workflow, migration,
instance discovery, network, actor/lease authority or UI.

## Run

```sh
cd radar
CARGO_BUILD_JOBS=1 cargo test --locked --test managed_mirror_cas
CARGO_BUILD_JOBS=1 cargo clippy --locked --test managed_mirror_cas -- -D warnings
```

The tests use temporary synthetic DB files only. Redb Immediate durability is
requested; precommit abort injected after object/catalog/receipt/active-pointer
staging must leave **all logical records** unchanged. The abrupt process tests
launch the same test-only executable, exit without unwinding immediately
before commit or after commit but before replying, then reopen the disposed
fixture's DB from the parent; they require old complete state or new complete
catalog+object+receipt respectively. This is a real process-exit/reopen
observation, not electrical power-loss, full-disk or filesystem damage proof.
An already open pinned reader remains on the old complete generation while two
contenders attempt the same generation; only one CAS succeeds.

Other cases cover exact source/instance/root and page mismatches, invalid
storage/manifest, missing/oversize parts, same/non-increasing version,
location change, stale generation/object/overlay, dirty or same-byte active
checkout, corrupt immutable stored object or missing committed receipt, generation bound, historical rollback
and replay after rollback. Failure assertions compare the full logical key/value
snapshot, not internal on-disk allocator bytes. No user file is involved.

## Remaining gates

**HOLD; no apply or rollback capability is enabled.** Before a managed storage
adapter or real trial: independent source instance attestation and owner consent;
pinned filesystem/ACL/reparse/hardlink and native process-lock validation;
single-use authenticated human grant bound to origin, actor, revision and plan,
consumed atomically (not the synthetic operation key); trusted renderer and
remote fresh GET contract; authoritative managed edit/checkout leases; protection
against all legacy writers and old binaries; native Windows/VDI crash/IO/full
disk and backup/restore acceptance; bounded interoperable readers and complete
CLI/MCP/TED parity. Physical DB allocation, same-account hostile filesystem
replacement and power loss are not certified by this prototype. Retain prior
generations until explicit backup/retention policy. The user's current mirror
must not be migrated or modified.
