# Managed mirror apply/rollback candidate — disabled fixture / HOLD

This is the next step after the #228 disposable redb CAS prototype
(`c2343c35bde1f57fe8dba7d98ba838cb3acce697`). It is on current main
`57728470f0662d67b03f006f6cdd13f62ef8f352`. The reusable private core,
admission wrapper and tests are compiled **only under `cfg(test)`**. There
is no new Radar production CLI, MCP, HTTP, config, migration, sync, remote
request, existing mirror operation, or additional binary/dependency. Existing
legacy reader/writer behavior is untouched. The only constructor creates an
exclusive new database inside an owned disposable TempDir; no arbitrary
caller path or existing mirror can be passed to it.

## Candidate contract

- Five immutable bounded page parts, per-part byte length/SHA-256, raw storage
  hash, renderer contract, canonical numeric page ID, source instance/root/
  endpoint/binding and location digest. Current limits remain intentionally
  small fixtures (16KiB/part, 80KiB/bundle, 4 pages, 16 generations, 512KiB
  serialized record); no production tuning or actual renderer/remote provenance.
- Store identity comprises a random fixture ID, pinned native directory ID and
  pinned single-link database file ID. The DB is created exclusively with
  no-follow flags; redb `Builder::create_file` takes a clone of the verified
  handle rather than opening a pathname. Its OS file lock and serializable
  write transaction arbitrate cooperating writers. Root, named file, held
  handles, type, links, ACL and identity are rechecked before preview, at
  admission under the write transaction, before commit, and after commit.
  Changed path/identity after commit is reconciliation-required, not retry
  authority; held handle never redirects to a replacement pathname.
- Unix fixture root/DB require current UID, 0700/0600, regular/single-link
  DB. Windows fixture creates a fresh protected DACL with only current
  owner and LocalSystem full-access ACEs; actual file handles verify owner SID,
  nonnull protected DACL, allowed ACE type/identity, full owner grant, native
  FILE_ID_INFO (including 128-bit ID), FILE_STANDARD_INFO and reparse flags.
  The test does not alter any system/user-existing ACL, needs no elevation,
  and deliberately rejects an Everyone-granted *synthetic* leaf. No
  production Windows/VDI assurance follows before hosted Windows tests pass;
  even then this is fixture only, not an adversarial ACL sandbox. A privileged
  administrator or same-user process is not contained by this prototype.
- Read-only typed Preview binds store/origin, exact current catalog generation
  and object, overlay revision, one page/operation, local/target versions and raw
  hashes, manifest/object digest, historical generation if rollback, and plan
  digest. No raw content is returned. Preview explicitly says production
  apply unavailable. Same-version/regressed or location/source changed refresh
  is refused, as is dirty/checked-out (even same-byte) or stale/unknown evidence.
  No add, delete, move, retire, merge, edit route, or cleanup.
- FixtureAuthority is a **private synthetic stand-in**, not a real actor,
  native interaction, token signer, or trusted authenticator. It produces an
  in-process opaque authority identity and exact preview/plan/store-bound
  consent with unique random nonce and both monotonic/wall expiration. Unknown
  authority, expired/stale consent, changed preview/plan, other root and
  different replay grant all refuse. An old unconsented test primitive cannot
  write a managed candidate store. An already approved stale plan cannot be
  converted to a new one by changing fields.
- Atomic `Durability::Immediate` transaction checks exact current state,
  publishes immutable object, catalog, receipt, full exact consent preview /
  consumed nonce record and active pointer together. Expired consent also
  checked after writer acquisition and before commit. No separate file
  replacement or unjournaled index. New readback/lineage verifies every
  retained source object, receipt, and matching consumed consent preview.
  A deterministic refusal or injected precommit abort leaves full logical
  DB key/value state unchanged and does not consume consent. A postcommit
  lost response recovers only the same exact receipt; no republish. Rollback
  uses separately authorized current-generation plan and restores retained
  historical object as **new generation**, preserving unrelated pages and
  never reactivating old approval. Older committed receipt replay is
  historical observation only, not current target or write authority.

## Verification and limitations

Existing #228 tests are retained in the disabled module, including actual
abrupt child exit before/after redb commit and complete old/new logical
snapshot/replay. Those child tests are the earlier unconsented synthetic
CAS primitive, **not** a claimed native consent subprocess crash proof.
New candidate tests cover exact root/source/endpoint/instance/binding, version,
manifest/hash and preview/consent/authority/expiry mismatches, one-winner
concurrent CAS, dirty/active overlays, full immutable consent preview/receipt,
four abort boundaries, lost-reply close/reopen via original pinned fixture
file handle, exact historical replay/rollback, corrupted consent ledger,
single-link/alias/mode/path replacement, and Windows junction/ACL-negative
fixture. No actual Confluence renderer, remote data, old mirror file, or
native human consent was accessed.

Run:
```
cd radar
cargo test --locked --bin radar mirror_managed_candidate
cargo clippy --locked --bin radar --tests -- -D warnings
cargo fmt --all -- --check
```

Actual rollout remains **HOLD** until verified real source instance and owner
attestation, protected native consent issuance (not a caller-supplied
boolean/digest), all-process ACL / alias / old-binary isolation, bounded real
rendered bundle with retained source facts, native Windows/VDI process crash +
power-loss/backup/recovery proof, and explicit managed reader/editor adoption.
No inference from a matching legacy page/hash or endpoint; no automatic
migration, production apply or remote POST/PUT. The present core is an
executable falsifiable foundation only, not a shipped local writer.
