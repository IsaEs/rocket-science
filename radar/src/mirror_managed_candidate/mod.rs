//! Disabled managed mirror candidate core. Compiled only in Radar fixture tests.
//! No production writer, CLI/MCP/HTTP, network, migration or real authorization.
use anyhow::{bail, ensure, Context, Result};
use redb::{Database, Durability, ReadableTable, Table, TableDefinition};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
mod fixture_root;
mod tests;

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
        let managed = table.get("managed-identity")?.is_some();
        ensure!(
            managed == receipt.consent.is_some(),
            "managed receipt lacks exact consent"
        );
        if let Some(consent) = &receipt.consent {
            let stored: ConsentRecord = get(table, &consent_key(&consent.nonce))?;
            let identity: StoreIdentity = get(table, "managed-identity")?;
            ensure!(
                stored.audit == *consent
                    && hex_digest(&consent.nonce)
                    && hex_digest(&consent.preview_digest)
                    && consent.expires_unix > 0
                    && consent.operation == operation
                    && consent.plan_digest == plan_digest
                    && identity == consent.identity
                    && stored.preview.digest()? == consent.preview_digest
                    && stored.preview.identity == identity
                    && stored.preview.origin == *origin
                    && stored.preview.operation == operation
                    && stored.preview.plan_digest == plan_digest
                    && stored.preview.expected == receipt.before
                    && stored.preview.page == receipt.page
                    && stored.preview.target_object == receipt.object
                    && stored.preview.overlay_revision == receipt.overlay_revision
                    && !stored.preview.production_apply_available,
                "consent receipt invalid"
            );
            // Reconstruct the consent's displayed evidence from the retained
            // exact before/after objects, not merely a self-consistent digest.
            let before: Catalog = get(table, &key_for_catalog(receipt.before.generation))?;
            let old = before
                .pages
                .get(&receipt.page)
                .context("consent previous page missing")?;
            ensure!(
                before.head()? == receipt.before
                    && before.origin == *origin
                    && old.object == stored.preview.current_object
                    && old.overlay_revision == stored.preview.overlay_revision
                    && old.overlay.is_none()
                    && entry.overlay.is_none(),
                "consent previous record mismatch"
            );
            let old_bundle = load_bundle(table, &old.object)?;
            let new_bundle = load_bundle(table, &entry.object)?;
            ensure!(
                old_bundle.page == receipt.page
                    && new_bundle.page == receipt.page
                    && old_bundle.origin == *origin
                    && new_bundle.origin == *origin
                    && old_bundle.version == stored.preview.current_version
                    && old_bundle.storage_sha256 == stored.preview.current_raw_hash
                    && new_bundle.version == stored.preview.target_version
                    && new_bundle.storage_sha256 == stored.preview.target_raw_hash
                    && old_bundle.location_digest == new_bundle.location_digest
                    && old_bundle.render == new_bundle.render,
                "consent displayed object mismatch"
            );
            match (stored.preview.kind.as_str(), &stored.preview.historical) {
                ("refresh", None) => ensure!(
                    new_bundle.version > old_bundle.version,
                    "consent refresh version mismatch"
                ),
                ("rollback", Some(historical)) => {
                    let prior: Catalog = get(table, &key_for_catalog(historical.generation))?;
                    let historical_entry = prior
                        .pages
                        .get(&receipt.page)
                        .context("consent historical page missing")?;
                    ensure!(
                        historical.generation < receipt.before.generation
                            && prior.head()? == *historical
                            && prior.origin == *origin
                            && historical_entry.overlay.is_none()
                            && historical_entry.object == entry.object,
                        "consent rollback historical mismatch"
                    );
                }
                _ => bail!("consent operation kind invalid"),
            }
        }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consent: Option<ConsentAudit>,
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
    initialize_inner(db, origin, bundles, None)
}
fn initialize_inner(
    db: &Database,
    origin: &Origin,
    bundles: &[Bundle],
    identity: Option<&StoreIdentity>,
) -> Result<()> {
    origin.validate()?;
    let mut tx = db.begin_write()?;
    tx.set_durability(Durability::Immediate);
    {
        let mut table = tx.open_table(STORE)?;
        put_new(&mut table, "origin", origin)?;
        if let Some(identity) = identity {
            put_new(&mut table, "managed-identity", identity)?;
        }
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
    consent: Option<&ConsentAudit>,
) -> Result<()> {
    ensure!(
        receipt.consent.as_ref() == consent
            && receipt.operation == plan.operation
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
    apply_inner(db, plan, fault, None, None)
}
fn apply_inner(
    db: &Database,
    plan: &Plan,
    fault: Fault,
    authorized: Option<&FixtureConsent>,
    root: Option<&fixture_root::FixtureRoot>,
) -> Result<Outcome> {
    let consent = authorized.map(|c| &c.audit);
    ensure!(
        authorized.is_some() == root.is_some(),
        "fixture root and consent required together"
    );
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
    if let (Some(c), Some(root)) = (authorized, root) {
        root.verify()?;
        ensure!(c.unexpired()?, "fixture consent expired");
    }
    let receipt;
    {
        let mut table = tx.open_table(STORE)?;
        let (head, mut catalog) = active(&table)?;
        ensure!(catalog.origin == plan.origin, "wrong origin/instance/root");
        match consent {
            Some(c) => {
                let identity: StoreIdentity = get(&table, "managed-identity")?;
                ensure!(
                    identity == c.identity
                        && c.operation == plan.operation
                        && c.plan_digest == plan_digest,
                    "exact consent store/plan required"
                );
            }
            None => ensure!(
                table.get("managed-identity")?.is_none(),
                "managed store requires consent"
            ),
        }
        let receipt_key = key_for_receipt(&plan.operation);
        if table.get(receipt_key.as_str())?.is_some() {
            let prior: Receipt = get(&table, &receipt_key)?;
            validate_receipt(&table, &prior, plan, &plan_digest, &head, consent)?;
            return Ok(Outcome::AlreadyCommitted(prior));
        }
        if let Some(c) = consent {
            ensure!(
                table.get(consent_key(&c.nonce).as_str())?.is_none(),
                "consent already consumed"
            );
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
            consent: consent.cloned(),
        };
        put_new(&mut table, &receipt_key, &receipt)?;
        if let Some(c) = authorized {
            let record = ConsentRecord {
                audit: c.audit.clone(),
                preview: c.reviewed.clone(),
            };
            put_new(&mut table, &consent_key(&c.audit.nonce), &record)?;
        }
        checkpoint(fault, Stage::Receipt)?;
        put(&mut table, "active", &next)?;
        checkpoint(fault, Stage::Pointer)?;
    }
    if let (Some(c), Some(root)) = (authorized, root) {
        root.verify()?;
        ensure!(c.unexpired()?, "fixture consent expired");
    }
    tx.commit()
        .context("commit outcome unknown; reconcile exact fixture receipt before retry")?;
    checkpoint(fault, Stage::Committed)?;
    Ok(Outcome::Committed(receipt))
}

/// Exact fixture root/file identity. No caller filesystem path is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreIdentity {
    fixture: String,
    root: String,
    database: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    identity: StoreIdentity,
    origin: Origin,
    operation: String,
    kind: String,
    plan_digest: String,
    expected: Head,
    page: String,
    current_object: String,
    current_version: u64,
    current_raw_hash: String,
    overlay_revision: u64,
    target_object: String,
    target_version: u64,
    target_raw_hash: String,
    historical: Option<Head>,
    // Never advertise production authorization from this fixture preview.
    production_apply_available: bool,
}
impl Preview {
    fn digest(&self) -> Result<String> {
        digest("candidate/preview/v1", self)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentAudit {
    identity: StoreIdentity,
    operation: String,
    plan_digest: String,
    preview_digest: String,
    nonce: String,
    expires_unix: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentRecord {
    audit: ConsentAudit,
    preview: Preview,
}
fn consent_key(nonce: &str) -> String {
    format!("consent/{nonce}")
}
/// Private test authority marker. Not a real human consent, trust boundary,
/// signature, user ID, agent token, or proof of native user presence.
struct FixtureConsent {
    audit: ConsentAudit,
    reviewed: Preview,
    expires: std::time::Instant,
    authority: String,
}
impl FixtureConsent {
    fn unexpired(&self) -> Result<bool> {
        Ok(std::time::Instant::now() < self.expires && unix_now()? < self.audit.expires_unix)
    }
}
fn unix_now() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}
struct FixtureAuthority(String);
impl FixtureAuthority {
    fn new() -> Result<Self> {
        Ok(Self(random_id()?))
    }
    fn approve(&self, preview: &Preview) -> Result<FixtureConsent> {
        ensure!(!preview.production_apply_available, "fixture only");
        Ok(FixtureConsent {
            audit: ConsentAudit {
                identity: preview.identity.clone(),
                operation: preview.operation.clone(),
                plan_digest: preview.plan_digest.clone(),
                preview_digest: preview.digest()?,
                nonce: random_id()?,
                expires_unix: unix_now()?.checked_add(60).context("expiry overflow")?,
            },
            reviewed: preview.clone(),
            expires: std::time::Instant::now() + std::time::Duration::from_secs(60),
            authority: self.0.clone(),
        })
    }
}
fn random_id() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("fixture identity unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn prepare_preview(db: &Database, identity: &StoreIdentity, plan: &Plan) -> Result<Preview> {
    plan.origin.validate()?;
    ensure!(
        legal_operation(&plan.operation) && positive_id(&plan.page),
        "invalid plan identity"
    );
    let tx = db.begin_read()?;
    let table = tx.open_table(STORE)?;
    let stored: StoreIdentity = get(&table, "managed-identity")?;
    let (head, catalog) = active(&table)?;
    ensure!(
        stored == *identity
            && catalog.origin == plan.origin
            && head == plan.expected
            && head.generation < MAX_GENERATION,
        "stale store/source/catalog"
    );
    let entry = catalog.pages.get(&plan.page).context("missing page")?;
    ensure!(
        entry.object == plan.expected_object
            && entry.overlay_revision == plan.expected_overlay_revision
            && entry.overlay.is_none(),
        "dirty, checked-out or stale page"
    );
    let current = load_bundle(&table, &entry.object)?;
    let (kind, target, historical) = match &plan.change {
        Change::Refresh { target } => {
            target.validate()?;
            ensure!(
                target.origin == current.origin
                    && target.page == current.page
                    && target.location_digest == current.location_digest
                    && target.render == current.render
                    && target.version > current.version,
                "source/version/location differs"
            );
            ("refresh", target.as_ref().clone(), None)
        }
        Change::Rollback { historical } => {
            ensure!(
                historical.generation < head.generation,
                "invalid rollback generation"
            );
            let previous = load_catalog(&table, historical, &plan.origin)?;
            let prior = previous
                .pages
                .get(&plan.page)
                .context("historical page missing")?;
            let target = load_bundle(&table, &prior.object)?;
            ensure!(
                prior.overlay.is_none()
                    && prior.object != entry.object
                    && target.location_digest == current.location_digest
                    && target.render == current.render,
                "invalid historical object"
            );
            ("rollback", target, Some(historical.clone()))
        }
        Change::Edit { .. } => bail!("managed edit admission not implemented; fixture only"),
    };
    Ok(Preview {
        identity: identity.clone(),
        origin: plan.origin.clone(),
        operation: plan.operation.clone(),
        kind: kind.into(),
        plan_digest: digest("synthetic/plan/v1", plan)?,
        expected: head,
        page: plan.page.clone(),
        current_object: entry.object.clone(),
        current_version: current.version,
        current_raw_hash: current.storage_sha256,
        overlay_revision: entry.overlay_revision,
        target_object: target.id()?,
        target_version: target.version,
        target_raw_hash: target.storage_sha256,
        historical,
        production_apply_available: false,
    })
}

/// Reusable local candidate admission; construction only from a newly
/// exclusive-created fixture DB with held identity, never a supplied path.
/// redb owns a clone of the verified OS handle, not another pathname open.
struct ManagedCandidate {
    db: Database,
    root: fixture_root::FixtureRoot,
    authority: FixtureAuthority,
}
impl ManagedCandidate {
    fn new(origin: &Origin, bundles: &[Bundle]) -> Result<Self> {
        let root = fixture_root::FixtureRoot::new()?;
        let db = Database::builder().create_file(root.database_handle()?)?;
        root.verify()?;
        initialize_inner(&db, origin, bundles, Some(&root.identity))?;
        root.verify()?;
        Ok(Self {
            db,
            root,
            authority: FixtureAuthority::new()?,
        })
    }
    fn preview(&self, plan: &Plan) -> Result<Preview> {
        self.root.verify()?;
        let p = prepare_preview(&self.db, &self.root.identity, plan)?;
        self.root.verify()?;
        Ok(p)
    }
    fn apply(
        &self,
        plan: &Plan,
        preview: &Preview,
        consent: &FixtureConsent,
        fault: Fault,
    ) -> Result<Outcome> {
        self.root.verify()?;
        ensure!(
            consent.authority == self.authority.0
                && consent.unexpired()?
                && consent.audit.identity == self.root.identity
                && consent.audit.nonce.len() == 64
                && hex_digest(&consent.audit.nonce)
                && consent.reviewed == *preview
                && consent.audit.preview_digest == preview.digest()?
                && consent.audit.plan_digest == digest("synthetic/plan/v1", plan)?
                && consent.audit.operation == plan.operation
                && !preview.production_apply_available,
            "fixture consent stale, unknown or mismatched"
        );
        // Replay after a lost reply must prove the exact stored consent, not
        // recompute a new preview against a now-changed active generation.
        let prior = {
            let tx = self.db.begin_read()?;
            let table = tx.open_table(STORE)?;
            let (head, _) = active(&table)?;
            if table
                .get(key_for_receipt(&plan.operation).as_str())?
                .is_some()
            {
                let receipt: Receipt = get(&table, &key_for_receipt(&plan.operation))?;
                validate_receipt(
                    &table,
                    &receipt,
                    plan,
                    &consent.audit.plan_digest,
                    &head,
                    Some(&consent.audit),
                )?;
                Some(receipt)
            } else {
                None
            }
        };
        if let Some(receipt) = prior {
            self.root.verify()?;
            return Ok(Outcome::AlreadyCommitted(receipt));
        }
        ensure!(
            self.preview(plan)? == *preview,
            "stale preview; review again"
        );
        self.root.verify()?;
        let result = apply_inner(&self.db, plan, fault, Some(consent), Some(&self.root))?;
        // A post-commit root/path mismatch is an unknown outcome, not a retry
        // instruction. The already committed exact receipt stays in the held DB.
        self.root
            .verify()
            .context("commit outcome requires reconciliation")?;
        Ok(result)
    }
}
