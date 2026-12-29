//! Test-only redb transaction prototype. No production CLI/MCP/HTTP, mirror
//! path, network, renderer, credentials or approval authority. All stores
//! belong to synthetic TempDir fixtures; operation IDs are NOT human grants.
use anyhow::{bail, ensure, Context, Result};
use redb::{Database, Durability, ReadableTable, Table, TableDefinition};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, process::Command};

const STORE: TableDefinition<&str, &[u8]> = TableDefinition::new("synthetic_managed_mirror_v1");
const FILES: [&str; 5] = [
    "page.md",
    "raw.xhtml",
    "raw-blocks.json",
    "outline.md",
    "meta.json",
];
const MAX_FILE: usize = 16 * 1024; // intentionally small prototype bounds
const MAX_BUNDLE: usize = 5 * MAX_FILE;
const MAX_RECORD: usize = 512 * 1024;
const MAX_PAGES: usize = 4;
const MAX_GENERATION: u64 = 16;

fn hash(domain: &str, bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    for part in [domain.as_bytes(), bytes] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    format!("{:x}", h.finalize())
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest<T: Serialize>(domain: &str, value: &T) -> Result<String> {
    Ok(hash(domain, &encode(value)?))
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= MAX_RECORD, "record exceeds prototype bound");
    Ok(bytes)
}
fn get<T: DeserializeOwned>(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<T> {
    let bytes = table.get(key)?.context("missing retained record")?;
    ensure!(bytes.value().len() <= MAX_RECORD, "oversize stored record");
    Ok(serde_json::from_slice(bytes.value())?)
}
fn put<T: Serialize>(
    table: &mut Table<'_, &'static str, &'static [u8]>,
    key: &str,
    value: &T,
) -> Result<()> {
    table.insert(key, encode(value)?.as_slice())?;
    Ok(())
}
fn put_new<T: Serialize>(
    table: &mut Table<'_, &'static str, &'static [u8]>,
    key: &str,
    value: &T,
) -> Result<()> {
    ensure!(table.get(key)?.is_none(), "immutable record exists");
    put(table, key, value)
}
fn positive_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}
fn hex_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    binding: String,
    instance: String,
    endpoint_digest: String,
    source_root: String,
}
impl Origin {
    fn validate(&self) -> Result<()> {
        // Synthetic identity, never an assertion about a real tenant.
        ensure!(
            hex_digest(&self.binding)
                && hex_digest(&self.instance)
                && hex_digest(&self.endpoint_digest)
                && positive_id(&self.source_root),
            "invalid source identity"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    len: usize,
    sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    origin: Origin,
    page: String,
    version: u64,
    storage_sha256: String,
    location_digest: String,
    render: String,
    manifest: BTreeMap<String, Part>,
    files: BTreeMap<String, Vec<u8>>,
}
impl Bundle {
    fn validate(&self) -> Result<()> {
        self.origin.validate()?;
        ensure!(
            positive_id(&self.page)
                && self.version > 0
                && hex_digest(&self.location_digest)
                && self.render == "synthetic-render-v1",
            "invalid page/source facts"
        );
        ensure!(
            self.files.len() == FILES.len() && self.manifest.len() == FILES.len(),
            "incomplete bundle"
        );
        let mut total = 0usize;
        for name in FILES {
            let bytes = self.files.get(name).context("missing bundle part")?;
            let part = self.manifest.get(name).context("missing manifest part")?;
            ensure!(
                bytes.len() <= MAX_FILE && part.len == bytes.len() && part.sha256 == sha(bytes),
                "invalid part manifest"
            );
            total = total
                .checked_add(bytes.len())
                .context("bundle length overflow")?;
        }
        ensure!(
            total <= MAX_BUNDLE && self.storage_sha256 == sha(&self.files["raw.xhtml"]),
            "invalid source storage hash or bound"
        );
        Ok(())
    }
    fn id(&self) -> Result<String> {
        self.validate()?;
        digest("synthetic/page-object/v1", self)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Overlay {
    base: String,
    revision: u64,
    bytes: Vec<u8>,
    hash: String,
    checkout_active: bool,
}
impl Overlay {
    fn validate(&self, entry: &Entry) -> Result<()> {
        ensure!(
            self.base == entry.object
                && self.revision == entry.overlay_revision
                && self.bytes.len() <= MAX_FILE
                && self.hash == sha(&self.bytes),
            "overlay identity mismatch"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    object: String,
    overlay_revision: u64,
    overlay: Option<Overlay>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    origin: Origin,
    generation: u64,
    previous: Option<String>,
    operation: Option<String>,
    plan_digest: Option<String>,
    pages: BTreeMap<String, Entry>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    generation: u64,
    digest: String,
}
impl Catalog {
    fn head(&self) -> Result<Head> {
        Ok(Head {
            generation: self.generation,
            digest: digest("synthetic/catalog/v1", self)?,
        })
    }
}
fn key_for_catalog(generation: u64) -> String {
    format!("catalog/{generation}")
}
fn key_for_bundle(id: &str) -> String {
    format!("bundle/{id}")
}
fn key_for_receipt(id: &str) -> String {
    format!("receipt/{id}")
}
fn load_bundle(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    id: &str,
) -> Result<Bundle> {
    ensure!(hex_digest(id), "invalid object ID");
    let b: Bundle = get(table, &key_for_bundle(id))?;
    ensure!(b.id()? == id, "stored bundle digest mismatch");
    Ok(b)
}
fn load_catalog(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    expected: &Head,
    origin: &Origin,
) -> Result<Catalog> {
    ensure!(
        expected.generation <= MAX_GENERATION && hex_digest(&expected.digest),
        "invalid catalog reference"
    );
    let c: Catalog = get(table, &key_for_catalog(expected.generation))?;
    ensure!(
        c.head()? == *expected
            && c.origin == *origin
            && !c.pages.is_empty()
            && c.pages.len() <= MAX_PAGES,
        "catalog identity mismatch"
    );
    if c.generation == 0 {
        ensure!(
            c.previous.is_none() && c.operation.is_none() && c.plan_digest.is_none(),
            "invalid initial lineage"
        );
    } else {
        let operation = c
            .operation
            .as_deref()
            .filter(|s| legal_operation(s))
            .context("invalid catalog operation")?;
        let plan_digest = c
            .plan_digest
            .as_deref()
            .filter(|s| hex_digest(s))
            .context("invalid catalog plan digest")?;
        let receipt: Receipt = get(table, &key_for_receipt(operation))?;
        let entry = c
            .pages
            .get(&receipt.page)
            .context("committed receipt page missing")?;
        ensure!(
            receipt.operation == operation
                && receipt.plan_digest == plan_digest
                && receipt.after == *expected
                && receipt.before.generation.checked_add(1) == Some(c.generation)
                && c.previous.as_deref() == Some(&receipt.before.digest)
                && entry.object == receipt.object
                && entry.overlay_revision == receipt.overlay_revision,
            "catalog lineage or committed receipt mismatch"
        );
    }
    for (page, e) in &c.pages {
        let b = load_bundle(table, &e.object)?;
        ensure!(
            b.origin == *origin && b.page == *page,
            "catalog object source/page mismatch"
        );
        if let Some(overlay) = &e.overlay {
            overlay.validate(e)?;
        }
    }
    Ok(c)
}
fn active(table: &impl ReadableTable<&'static str, &'static [u8]>) -> Result<(Head, Catalog)> {
    let origin: Origin = get(table, "origin")?;
    origin.validate()?;
    let head: Head = get(table, "active")?;
    let catalog = load_catalog(table, &head, &origin)?;
    // Bounded lineage recheck, not a full native DB integrity proof.
    let mut previous = catalog.previous.clone();
    for generation in (0..head.generation).rev() {
        let digest = previous.take().context("missing catalog parent")?;
        let ancestor = load_catalog(table, &Head { generation, digest }, &origin)?;
        previous = ancestor.previous;
    }
    ensure!(previous.is_none(), "invalid catalog lineage");
    Ok((head, catalog))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Refresh {
        target: Box<Bundle>,
    },
    Edit {
        bytes: Vec<u8>,
        checkout_active: bool,
    }, // synthetic managed editor only
    Rollback {
        historical: Head,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    origin: Origin,
    expected: Head,
    page: String,
    expected_object: String,
    expected_overlay_revision: u64,
    operation: String,
    change: Change,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    operation: String,
    plan_digest: String,
    before: Head,
    after: Head,
    page: String,
    object: String,
    overlay_revision: u64,
}
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Committed(Receipt),
    AlreadyCommitted(Receipt),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Object,
    Catalog,
    Receipt,
    Pointer,
    Committed,
}
#[derive(Clone, Copy)]
enum Fault {
    None,
    Abort(Stage),
    Exit(Stage),
}
fn checkpoint(fault: Fault, stage: Stage) -> Result<()> {
    match fault {
        Fault::Abort(at) if at == stage => bail!("synthetic interruption at {stage:?}"),
        Fault::Exit(at) if at == stage => std::process::exit(73), // child fixture only
        _ => Ok(()),
    }
}

fn initialize(db: &Database, origin: &Origin, bundles: &[Bundle]) -> Result<()> {
    origin.validate()?;
    let mut tx = db.begin_write()?;
    tx.set_durability(Durability::Immediate);
    {
        let mut table = tx.open_table(STORE)?;
        put_new(&mut table, "origin", origin)?;
        let mut pages = BTreeMap::new();
        for b in bundles {
            ensure!(b.origin == *origin, "wrong initial source");
            let id = b.id()?;
            put_new(&mut table, &key_for_bundle(&id), b)?;
            ensure!(
                pages
                    .insert(
                        b.page.clone(),
                        Entry {
                            object: id,
                            overlay_revision: 0,
                            overlay: None
                        }
                    )
                    .is_none(),
                "duplicate page"
            );
        }
        ensure!(
            !pages.is_empty() && pages.len() <= MAX_PAGES,
            "initial page count"
        );
        let catalog = Catalog {
            origin: origin.clone(),
            generation: 0,
            previous: None,
            operation: None,
            plan_digest: None,
            pages,
        };
        put_new(&mut table, &key_for_catalog(0), &catalog)?;
        put_new(&mut table, "active", &catalog.head()?)?;
    }
    tx.commit()?;
    Ok(())
}
fn validate_receipt(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    receipt: &Receipt,
    plan: &Plan,
    plan_digest: &str,
    active_head: &Head,
) -> Result<()> {
    ensure!(
        receipt.operation == plan.operation
            && receipt.plan_digest == plan_digest
            && receipt.before == plan.expected
            && receipt.page == plan.page
            && receipt.after.generation
                == receipt
                    .before
                    .generation
                    .checked_add(1)
                    .context("overflow")?
            && receipt.after.generation <= active_head.generation,
        "receipt mismatch; do not replay"
    );
    let after = load_catalog(table, &receipt.after, &plan.origin)?;
    let e = after
        .pages
        .get(&receipt.page)
        .context("receipt page missing")?;
    ensure!(
        e.object == receipt.object
            && e.overlay_revision == receipt.overlay_revision
            && after.previous.as_deref() == Some(&receipt.before.digest),
        "receipt catalog mismatch"
    );
    Ok(())
}
fn legal_operation(operation: &str) -> bool {
    !operation.is_empty()
        && operation.len() <= 64
        && operation
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Pure synthetic CAS; operation is a fixture replay key, never an approval.
fn apply(db: &Database, plan: &Plan, fault: Fault) -> Result<Outcome> {
    plan.origin.validate()?;
    ensure!(
        positive_id(&plan.page)
            && hex_digest(&plan.expected_object)
            && legal_operation(&plan.operation),
        "invalid exact plan"
    );
    let plan_digest = digest("synthetic/plan/v1", plan)?;
    let mut tx = db.begin_write()?;
    tx.set_durability(Durability::Immediate);
    let receipt;
    {
        let mut table = tx.open_table(STORE)?;
        let (head, mut catalog) = active(&table)?;
        ensure!(catalog.origin == plan.origin, "wrong origin/instance/root");
        let receipt_key = key_for_receipt(&plan.operation);
        if table.get(receipt_key.as_str())?.is_some() {
            let prior: Receipt = get(&table, &receipt_key)?;
            validate_receipt(&table, &prior, plan, &plan_digest, &head)?;
            return Ok(Outcome::AlreadyCommitted(prior));
        }
        ensure!(
            head == plan.expected && head.generation < MAX_GENERATION,
            "stale/exhausted generation"
        );
        let entry = catalog
            .pages
            .get_mut(&plan.page)
            .context("page not registered")?;
        ensure!(
            entry.object == plan.expected_object
                && entry.overlay_revision == plan.expected_overlay_revision,
            "stale object/overlay"
        );
        let current = load_bundle(&table, &entry.object)?;
        match &plan.change {
            Change::Refresh { target } => {
                ensure!(entry.overlay.is_none(), "dirty/checked-out page");
                let target_id = target.id()?;
                ensure!(
                    target.origin == current.origin
                        && target.page == current.page
                        && target.location_digest == current.location_digest
                        && target.render == current.render
                        && target.version > current.version,
                    "not exact same source/location or remote version not ahead"
                );
                let key = key_for_bundle(&target_id);
                if table.get(key.as_str())?.is_some() {
                    ensure!(
                        load_bundle(&table, &target_id)? == **target,
                        "immutable object collision"
                    );
                } else {
                    put_new(&mut table, &key, target.as_ref())?;
                }
                entry.object = target_id;
            }
            Change::Rollback { historical } => {
                ensure!(
                    entry.overlay.is_none() && historical.generation < head.generation,
                    "dirty/invalid historical generation"
                );
                let old = load_catalog(&table, historical, &plan.origin)?;
                let prior = old
                    .pages
                    .get(&plan.page)
                    .context("historical page missing")?;
                let b = load_bundle(&table, &prior.object)?;
                ensure!(
                    prior.overlay.is_none()
                        && prior.object != entry.object
                        && b.location_digest == current.location_digest,
                    "invalid historical object"
                );
                entry.object = prior.object.clone(); // retain current overlay revision, never rewind
            }
            Change::Edit {
                bytes,
                checkout_active,
            } => {
                ensure!(bytes.len() <= MAX_FILE, "overlay too large");
                entry.overlay_revision = entry
                    .overlay_revision
                    .checked_add(1)
                    .context("overlay generation exhausted")?;
                // Even identical bytes under an active checkout are not clean.
                entry.overlay = if !checkout_active && bytes == &current.files["page.md"] {
                    None
                } else {
                    Some(Overlay {
                        base: entry.object.clone(),
                        revision: entry.overlay_revision,
                        bytes: bytes.clone(),
                        hash: sha(bytes),
                        checkout_active: *checkout_active,
                    })
                };
            }
        }
        checkpoint(fault, Stage::Object)?;
        let object = entry.object.clone();
        let overlay_revision = entry.overlay_revision;
        catalog.generation = head
            .generation
            .checked_add(1)
            .context("generation overflow")?;
        catalog.previous = Some(head.digest.clone());
        catalog.operation = Some(plan.operation.clone());
        catalog.plan_digest = Some(plan_digest.clone());
        let next = catalog.head()?;
        put_new(&mut table, &key_for_catalog(next.generation), &catalog)?;
        checkpoint(fault, Stage::Catalog)?;
        receipt = Receipt {
            operation: plan.operation.clone(),
            plan_digest,
            before: head,
            after: next.clone(),
            page: plan.page.clone(),
            object,
            overlay_revision,
        };
        put_new(&mut table, &receipt_key, &receipt)?;
        checkpoint(fault, Stage::Receipt)?;
        put(&mut table, "active", &next)?;
        checkpoint(fault, Stage::Pointer)?;
    }
    tx.commit()?;
    checkpoint(fault, Stage::Committed)?;
    Ok(Outcome::Committed(receipt))
}

fn origin(label: &str) -> Origin {
    Origin {
        binding: hash("binding", label.as_bytes()),
        instance: hash("instance", label.as_bytes()),
        endpoint_digest: hash("endpoint", b"synthetic.invalid"),
        source_root: "100".into(),
    }
}
fn bundle(origin: &Origin, page: &str, version: u64) -> Bundle {
    let files: BTreeMap<String, Vec<u8>> = FILES
        .into_iter()
        .map(|name| {
            (
                name.into(),
                format!("synthetic {name} {page} v{version}").into_bytes(),
            )
        })
        .collect();
    let manifest = files
        .iter()
        .map(|(name, bytes)| {
            (
                name.clone(),
                Part {
                    len: bytes.len(),
                    sha256: sha(bytes),
                },
            )
        })
        .collect();
    Bundle {
        origin: origin.clone(),
        page: page.into(),
        version,
        storage_sha256: sha(&files["raw.xhtml"]),
        location_digest: hash("logical-location", page.as_bytes()),
        render: "synthetic-render-v1".into(),
        manifest,
        files,
    }
}
struct Fixture {
    _tmp: tempfile::TempDir,
    db: Database,
    origin: Origin,
}
const DB_NAME: &str = "managed-synthetic.redb";
const MARKER: &str = "TEST-ONLY-SYNTHETIC-CAS-V1";
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("fixture-marker"), MARKER).unwrap();
        let db = Database::create(tmp.path().join(DB_NAME)).unwrap();
        let origin = origin("fixture-origin");
        initialize(
            &db,
            &origin,
            &[bundle(&origin, "101", 1), bundle(&origin, "102", 1)],
        )
        .unwrap();
        Self {
            _tmp: tmp,
            db,
            origin,
        }
    }
    fn plan(&self, op: &str, page: &str, change: Change) -> Plan {
        let (expected, catalog) = snapshot(&self.db);
        let entry = &catalog.pages[page];
        Plan {
            origin: self.origin.clone(),
            expected,
            page: page.into(),
            expected_object: entry.object.clone(),
            expected_overlay_revision: entry.overlay_revision,
            operation: op.into(),
            change,
        }
    }
}
fn snapshot(db: &Database) -> (Head, Catalog) {
    let tx = db.begin_read().unwrap();
    active(&tx.open_table(STORE).unwrap()).unwrap()
}
fn logical_state(db: &Database) -> BTreeMap<String, Vec<u8>> {
    let tx = db.begin_read().unwrap();
    let table = tx.open_table(STORE).unwrap();
    table
        .iter()
        .unwrap()
        .map(|entry| {
            let (k, v) = entry.unwrap();
            (k.value().into(), v.value().to_vec())
        })
        .collect()
}
fn refresh(b: Bundle) -> Change {
    Change::Refresh {
        target: Box::new(b),
    }
}
fn committed(out: Outcome) -> Receipt {
    match out {
        Outcome::Committed(receipt) => receipt,
        _ => panic!("expected new commit"),
    }
}
fn reject_unchanged(db: &Database, plan: &Plan) {
    let before = logical_state(db);
    assert!(apply(db, plan, Fault::None).is_err());
    assert_eq!(logical_state(db), before);
}

#[test]
fn exact_origin_version_manifest_and_generation_are_required() {
    let f = Fixture::new();
    let mut invalid = f.plan(
        "wrong-origin",
        "101",
        refresh(bundle(&origin("other-instance"), "101", 2)),
    );
    reject_unchanged(&f.db, &invalid);
    // Each source identity component must matter independently, both on the
    // caller's plan and on the target bundle; all alternate identities are
    // structurally valid, so a malformed-input check cannot satisfy these tests.
    for (name, alternate) in [
        (
            "binding",
            Origin {
                binding: hash("binding", b"other"),
                ..f.origin.clone()
            },
        ),
        (
            "instance",
            Origin {
                instance: hash("instance", b"other"),
                ..f.origin.clone()
            },
        ),
        (
            "endpoint",
            Origin {
                endpoint_digest: hash("endpoint", b"other.invalid"),
                ..f.origin.clone()
            },
        ),
        (
            "root",
            Origin {
                source_root: "999".into(),
                ..f.origin.clone()
            },
        ),
    ] {
        alternate.validate().unwrap();
        let mut wrong_plan = f.plan(
            &format!("wrong-plan-{name}"),
            "101",
            refresh(bundle(&f.origin, "101", 2)),
        );
        wrong_plan.origin = alternate.clone();
        reject_unchanged(&f.db, &wrong_plan);
        let wrong_bundle = bundle(&alternate, "101", 2);
        wrong_bundle.validate().unwrap();
        reject_unchanged(
            &f.db,
            &f.plan(
                &format!("wrong-target-{name}"),
                "101",
                refresh(wrong_bundle),
            ),
        );
    }
    invalid = f.plan("wrong-page", "101", refresh(bundle(&f.origin, "102", 2)));
    reject_unchanged(&f.db, &invalid);
    invalid = f.plan("same-version", "101", refresh(bundle(&f.origin, "101", 1)));
    reject_unchanged(&f.db, &invalid);
    let mut b = bundle(&f.origin, "101", 2);
    b.files.get_mut("page.md").unwrap().push(0);
    invalid = f.plan("tampered", "101", refresh(b));
    reject_unchanged(&f.db, &invalid);
    let mut b = bundle(&f.origin, "101", 2);
    b.files.remove("outline.md");
    invalid = f.plan("missing-part", "101", refresh(b));
    reject_unchanged(&f.db, &invalid);
    let mut b = bundle(&f.origin, "101", 2);
    b.location_digest = hash("location", b"changed");
    invalid = f.plan("wrong-location", "101", refresh(b));
    reject_unchanged(&f.db, &invalid);
    let mut b = bundle(&f.origin, "101", 2);
    b.storage_sha256 = sha(b"mismatch");
    invalid = f.plan("wrong-source-hash", "101", refresh(b));
    reject_unchanged(&f.db, &invalid);
    let plan = f.plan("valid", "101", refresh(bundle(&f.origin, "101", 2)));
    let stale = f.plan("stale", "102", refresh(bundle(&f.origin, "102", 2)));
    let old = snapshot(&f.db).1;
    let receipt = committed(apply(&f.db, &plan, Fault::None).unwrap());
    assert_eq!(receipt.after.generation, 1);
    assert_eq!(snapshot(&f.db).1.pages["102"], old.pages["102"]);
    reject_unchanged(&f.db, &stale);
    // New CAS observes the current generation/object and therefore rejects
    // the lower source version, not merely an old request digest.
    reject_unchanged(
        &f.db,
        &f.plan("lower-version", "101", refresh(bundle(&f.origin, "101", 1))),
    );
}

#[test]
fn immutable_overlay_and_checked_out_identical_bytes_block_refresh_and_rollback() {
    let f = Fixture::new();
    let original = snapshot(&f.db).0;
    let refresh_plan = f.plan("refresh", "101", refresh(bundle(&f.origin, "101", 2)));
    committed(apply(&f.db, &refresh_plan, Fault::None).unwrap());
    let rollback_plan = f.plan(
        "rollback-stale",
        "101",
        Change::Rollback {
            historical: original.clone(),
        },
    );
    let selected = bundle(&f.origin, "101", 2).files["page.md"].clone();
    let edit = f.plan(
        "checkout",
        "101",
        Change::Edit {
            bytes: selected,
            checkout_active: true,
        },
    );
    committed(apply(&f.db, &edit, Fault::None).unwrap());
    reject_unchanged(&f.db, &rollback_plan);
    let latest = f.plan("dirty-refresh", "101", refresh(bundle(&f.origin, "101", 3)));
    reject_unchanged(&f.db, &latest);
    let latest = f.plan(
        "dirty-rollback",
        "101",
        Change::Rollback {
            historical: original,
        },
    );
    reject_unchanged(&f.db, &latest);
    let entry = &snapshot(&f.db).1.pages["101"];
    assert_eq!(entry.overlay_revision, 1);
    assert!(entry.overlay.as_ref().unwrap().checkout_active);
    let dirty = f.plan(
        "dirty-edit",
        "101",
        Change::Edit {
            bytes: b"synthetic edit".to_vec(),
            checkout_active: false,
        },
    );
    committed(apply(&f.db, &dirty, Fault::None).unwrap());
    assert_eq!(
        snapshot(&f.db).1.pages["101"]
            .overlay
            .as_ref()
            .unwrap()
            .bytes,
        b"synthetic edit"
    );
    let latest = f.plan(
        "dirty-content-refresh",
        "101",
        refresh(bundle(&f.origin, "101", 3)),
    );
    reject_unchanged(&f.db, &latest);
}

#[test]
fn transaction_abort_and_lost_reply_are_atomic_under_logical_snapshot() {
    let f = Fixture::new();
    let plan = f.plan("atomic", "101", refresh(bundle(&f.origin, "101", 2)));
    let before = logical_state(&f.db);
    for stage in [
        Stage::Object,
        Stage::Catalog,
        Stage::Receipt,
        Stage::Pointer,
    ] {
        assert!(apply(&f.db, &plan, Fault::Abort(stage)).is_err());
        assert_eq!(logical_state(&f.db), before);
    }
    assert!(apply(&f.db, &plan, Fault::Abort(Stage::Committed)).is_err());
    let after = logical_state(&f.db);
    let Outcome::AlreadyCommitted(receipt) = apply(&f.db, &plan, Fault::None).unwrap() else {
        panic!("lost reply replay")
    };
    assert_eq!(receipt.after.generation, 1);
    assert_eq!(logical_state(&f.db), after);
    let mut collision = plan.clone();
    collision.change = refresh(bundle(&f.origin, "101", 3));
    reject_unchanged(&f.db, &collision);
}

#[test]
fn rollback_is_new_generation_and_same_approval_key_never_republishes() {
    let f = Fixture::new();
    let initial = snapshot(&f.db);
    let first = f.plan("first", "101", refresh(bundle(&f.origin, "101", 2)));
    committed(apply(&f.db, &first, Fault::None).unwrap());
    let unrelated = f.plan("unrelated", "102", refresh(bundle(&f.origin, "102", 2)));
    committed(apply(&f.db, &unrelated, Fault::None).unwrap());
    let rollback = f.plan(
        "rollback",
        "101",
        Change::Rollback {
            historical: initial.0.clone(),
        },
    );
    let old = snapshot(&f.db);
    let receipt = committed(apply(&f.db, &rollback, Fault::None).unwrap());
    assert_eq!(receipt.after.generation, 3);
    let after = snapshot(&f.db);
    assert_eq!(after.1.pages["101"].object, initial.1.pages["101"].object);
    assert_eq!(after.1.pages["102"], old.1.pages["102"]);
    let state = logical_state(&f.db);
    assert!(matches!(
        apply(&f.db, &first, Fault::None).unwrap(),
        Outcome::AlreadyCommitted(_)
    ));
    assert!(matches!(
        apply(&f.db, &rollback, Fault::None).unwrap(),
        Outcome::AlreadyCommitted(_)
    ));
    assert_eq!(logical_state(&f.db), state);
    let mut stale = first.clone();
    stale.operation = "new-stale".into();
    reject_unchanged(&f.db, &stale);
}

#[test]
fn concurrent_exact_cas_has_one_winner_and_pinned_reader_sees_old_bundle() {
    let f = Fixture::new();
    let first = f.plan("first", "101", refresh(bundle(&f.origin, "101", 2)));
    let second = f.plan("second", "101", refresh(bundle(&f.origin, "101", 3)));
    let read = f.db.begin_read().unwrap();
    let table = read.open_table(STORE).unwrap();
    let old = active(&table).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            apply(&f.db, &first, Fault::None)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            apply(&f.db, &second, Fault::None)
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(active(&table).unwrap(), old);
    assert_eq!(
        load_bundle(&table, &old.1.pages["101"].object)
            .unwrap()
            .version,
        1
    );
    assert_eq!(snapshot(&f.db).0.generation, 1);
}

// Child test body is inert unless launched by the disposable fixture test.
#[test]
fn abrupt_exit_child() {
    let Some(path) = std::env::var_os("ROCKET_SYNTHETIC_CAS_CHILD") else {
        return;
    };
    let dir = Path::new(&path);
    assert_eq!(
        std::fs::read_to_string(dir.join("fixture-marker")).unwrap(),
        MARKER
    );
    let db = Database::open(dir.join(DB_NAME)).unwrap();
    let (head, catalog) = snapshot(&db);
    assert_eq!(catalog.origin, origin("fixture-origin"));
    let plan = Plan {
        origin: catalog.origin.clone(),
        expected: head,
        page: "101".into(),
        expected_object: catalog.pages["101"].object.clone(),
        expected_overlay_revision: 0,
        operation: "child".into(),
        change: refresh(bundle(&catalog.origin, "101", 2)),
    };
    let stage = if std::env::var_os("ROCKET_SYNTHETIC_CAS_COMMIT").is_some() {
        Stage::Committed
    } else {
        Stage::Pointer
    };
    apply(&db, &plan, Fault::Exit(stage)).unwrap();
    panic!("child should exit before reply");
}

#[test]
fn abrupt_process_exit_then_reopen_observes_old_or_complete_new_generation() {
    // Independent normal commit oracle: identical synthetic input, complete
    // logical table, including every immutable object, catalog and receipt.
    let normal = Fixture::new();
    let plan = normal.plan("child", "101", refresh(bundle(&normal.origin, "101", 2)));
    let initial = logical_state(&normal.db);
    let expected_receipt = committed(apply(&normal.db, &plan, Fault::None).unwrap());
    let expected_committed = logical_state(&normal.db);
    for committed_exit in [false, true] {
        let Fixture { _tmp, db, origin } = Fixture::new();
        let before = logical_state(&db);
        assert_eq!(before, initial);
        drop(db);
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "abrupt_exit_child", "--nocapture"])
            .env("ROCKET_SYNTHETIC_CAS_CHILD", _tmp.path())
            .env_remove("ROCKET_SYNTHETIC_CAS_COMMIT");
        if committed_exit {
            child.env("ROCKET_SYNTHETIC_CAS_COMMIT", "1");
        }
        let result = child.output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(73),
            "child: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let db = Database::open(_tmp.path().join(DB_NAME)).unwrap();
        let (head, catalog) = snapshot(&db);
        if committed_exit {
            assert_eq!(head.generation, 1);
            assert_eq!(catalog.origin, origin);
            let tx = db.begin_read().unwrap();
            let table = tx.open_table(STORE).unwrap();
            let receipt: Receipt = get(&table, &key_for_receipt("child")).unwrap();
            assert_eq!(receipt.after, head);
            assert_eq!(receipt, expected_receipt);
            assert_eq!(
                load_bundle(&table, &catalog.pages["101"].object)
                    .unwrap()
                    .version,
                2
            );
            drop(table);
            drop(tx);
            assert_eq!(logical_state(&db), expected_committed);
            // Exact lost-reply replay on the independently reopened database
            // must return the same receipt, without adding or replacing keys.
            match apply(&db, &plan, Fault::None).unwrap() {
                Outcome::AlreadyCommitted(replayed) => assert_eq!(replayed, expected_receipt),
                _ => panic!("reopened exact replay republished"),
            }
            assert_eq!(logical_state(&db), expected_committed);
        } else {
            assert_eq!(logical_state(&db), before);
        }
    }
}

#[test]
fn stored_corruption_and_generation_bound_fail_closed_without_implicit_repair() {
    // Direct tampering is a synthetic negative fixture, never a recovery path.
    let f = Fixture::new();
    let plan = f.plan("corrupt", "101", refresh(bundle(&f.origin, "101", 2)));
    let object = plan.expected_object.clone();
    let mut bad = bundle(&f.origin, "101", 1);
    bad.files.get_mut("raw.xhtml").unwrap().push(0);
    let tx = f.db.begin_write().unwrap();
    {
        let mut table = tx.open_table(STORE).unwrap();
        put(&mut table, &key_for_bundle(&object), &bad).unwrap();
    }
    tx.commit().unwrap();
    reject_unchanged(&f.db, &plan);

    let f = Fixture::new();
    let first = f.plan(
        "missing-receipt",
        "101",
        refresh(bundle(&f.origin, "101", 2)),
    );
    committed(apply(&f.db, &first, Fault::None).unwrap());
    let next = f.plan(
        "after-corruption",
        "101",
        refresh(bundle(&f.origin, "101", 3)),
    );
    let tx = f.db.begin_write().unwrap();
    {
        let mut table = tx.open_table(STORE).unwrap();
        table
            .remove(key_for_receipt("missing-receipt").as_str())
            .unwrap();
    }
    tx.commit().unwrap();
    reject_unchanged(&f.db, &next);

    let f = Fixture::new();
    let mut too_big = bundle(&f.origin, "101", 2);
    let bytes = vec![b'x'; MAX_FILE + 1];
    too_big.manifest.insert(
        "page.md".into(),
        Part {
            len: bytes.len(),
            sha256: sha(&bytes),
        },
    );
    too_big.files.insert("page.md".into(), bytes);
    reject_unchanged(&f.db, &f.plan("oversize", "101", refresh(too_big)));
    let mut wrong_overlay = f.plan("overlay-rev", "101", refresh(bundle(&f.origin, "101", 2)));
    wrong_overlay.expected_overlay_revision = 9;
    reject_unchanged(&f.db, &wrong_overlay);
    for generation in 1..=MAX_GENERATION {
        let plan = f.plan(
            &format!("generation-{generation}"),
            "101",
            refresh(bundle(&f.origin, "101", generation + 1)),
        );
        assert_eq!(
            committed(apply(&f.db, &plan, Fault::None).unwrap())
                .after
                .generation,
            generation
        );
    }
    reject_unchanged(
        &f.db,
        &f.plan(
            "exhausted",
            "101",
            refresh(bundle(&f.origin, "101", MAX_GENERATION + 2)),
        ),
    );
}
