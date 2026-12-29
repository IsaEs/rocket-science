//! Test-only protocol model. No production callers, provider launch, CLI,
//! MCP, HTTP or user session data. An injected Authority is the *result* of
//! a hypothetical trusted authenticator, not a caller-provided identity.
//! Files are isolated synthetic fixtures; same-user tampering and power loss
//! are outside the demonstrated process-crash/cooperating-writer boundary.
use crate::{atomic_file, file_lock::FileLock};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
};

const SCHEMA: u8 = 1;
const LOCK: &str = "lease-model.lock";
const RECORD: &str = "lease-model.json";
const FIXTURE: &str = "lease-model-fixture";
const MAX_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Actor {
    Alice,
    Bob,
}
/// Deliberately unconstructable outside this test-only module. In production
/// this would have to come from a verified principal and a trusted executor,
/// not from a name, boolean, PID or token sent by an MCP/CLI client.
#[derive(Debug, Clone, Copy)]
enum Authority {
    Controller,
    Owner(Actor),
    Executor(Actor),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lease {
    actor: Actor,
    generation: u64,
}
/// Fake process facts. The test executor injects these; no real process
/// identity, start time, provider or operating-system exit is attested here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fingerprint {
    pid: u32,
    birth: u64,
}
impl Fingerprint {
    fn valid(self) -> bool {
        self.pid > 0 && self.birth > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Phase {
    Vacant,
    Granted(Lease),
    Starting {
        lease: Lease,
        attempt: u64,
    },
    Live {
        lease: Lease,
        attempt: u64,
        process: Fingerprint,
    },
    Unknown {
        lease: Lease,
        attempt: u64,
        process: Option<Fingerprint>,
    },
    Exited {
        lease: Lease,
        attempt: u64,
        process: Fingerprint,
    },
}
impl Phase {
    fn lease(&self) -> Option<&Lease> {
        match self {
            Self::Vacant => None,
            Self::Granted(lease)
            | Self::Starting { lease, .. }
            | Self::Live { lease, .. }
            | Self::Unknown { lease, .. }
            | Self::Exited { lease, .. } => Some(lease),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema: u8,
    scope: String,
    revision: u64,
    generation: u64,
    rollback_epoch: u64,
    phase: Phase,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Expected {
    scope: String,
    revision: u64,
    generation: u64,
    rollback_epoch: u64,
    actor: Option<Actor>,
}
#[derive(Debug, Clone, Copy)]
enum Action {
    Grant(Actor),
    Revoke,
    Begin,
    ProveLive {
        attempt: u64,
        process: Fingerprint,
    },
    MarkUnknown {
        attempt: u64,
    },
    ProveExit {
        attempt: u64,
        process: Fingerprint,
    },
    /// Simulates a separately authorized rollback intent only. It does not
    /// restore work files or revive a previous lease. Old generations never
    /// become valid again, even if the old owner is selected afterwards.
    Rollback,
}

impl State {
    fn initial(scope: String) -> Self {
        Self {
            schema: SCHEMA,
            scope,
            revision: 0,
            generation: 0,
            rollback_epoch: 0,
            phase: Phase::Vacant,
        }
    }

    fn validate(&self, scope: &str) -> Result<()> {
        ensure!(
            self.schema == SCHEMA
                && self.scope == scope
                && valid_scope(scope)
                && self.generation <= self.revision
                && self.rollback_epoch <= self.generation,
            "Invalid durable lease model identity or counters"
        );
        if let Some(lease) = self.phase.lease() {
            ensure!(
                lease.generation > 0 && lease.generation == self.generation,
                "Lease generation mismatch"
            );
        }
        let valid_attempt = |attempt: u64| attempt > 0 && attempt <= self.revision;
        match self.phase {
            Phase::Starting { attempt, .. } => ensure!(valid_attempt(attempt), "Invalid attempt"),
            Phase::Live {
                attempt, process, ..
            }
            | Phase::Exited {
                attempt, process, ..
            } => {
                ensure!(
                    valid_attempt(attempt) && process.valid(),
                    "Invalid process evidence"
                )
            }
            Phase::Unknown {
                attempt, process, ..
            } => ensure!(
                valid_attempt(attempt) && process.is_none_or(Fingerprint::valid),
                "Invalid uncertain evidence"
            ),
            _ => {}
        }
        Ok(())
    }

    fn expected(&self) -> Expected {
        Expected {
            scope: self.scope.clone(),
            revision: self.revision,
            generation: self.generation,
            rollback_epoch: self.rollback_epoch,
            actor: self.phase.lease().map(|l| l.actor),
        }
    }

    fn transition(
        &self,
        expected: &Expected,
        authority: Authority,
        action: Action,
    ) -> Result<Self> {
        self.validate(&self.scope)?;
        ensure!(*expected == self.expected(), "Stale lease CAS");
        let mut next = self.clone();
        next.revision = self.revision.checked_add(1).context("Revision exhausted")?;
        let controller = || {
            ensure!(
                matches!(authority, Authority::Controller),
                "Controller required"
            );
            Ok::<(), anyhow::Error>(())
        };
        let owner = |lease: &Lease| {
            ensure!(
                matches!(authority, Authority::Owner(actor) if actor == lease.actor),
                "Exact owner required"
            );
            Ok::<(), anyhow::Error>(())
        };
        let executor = |lease: &Lease| {
            ensure!(
                matches!(authority, Authority::Executor(actor) if actor == lease.actor),
                "Exact executor required"
            );
            Ok::<(), anyhow::Error>(())
        };
        let bump = || {
            self.generation
                .checked_add(1)
                .context("Generation exhausted")
        };
        let safe_release = matches!(self.phase, Phase::Granted(_) | Phase::Exited { .. });
        next.phase = match action {
            Action::Grant(actor) => {
                controller()?;
                ensure!(
                    matches!(self.phase, Phase::Vacant),
                    "Owner already reserved or unknown"
                );
                next.generation = bump()?;
                Phase::Granted(Lease {
                    actor,
                    generation: next.generation,
                })
            }
            Action::Revoke => {
                controller()?;
                ensure!(safe_release, "Uncertain or running owner cannot be revoked");
                next.generation = bump()?;
                Phase::Vacant
            }
            Action::Rollback => {
                controller()?;
                ensure!(
                    safe_release || matches!(self.phase, Phase::Vacant),
                    "Uncertain or running owner blocks rollback"
                );
                next.generation = bump()?;
                next.rollback_epoch = self
                    .rollback_epoch
                    .checked_add(1)
                    .context("Rollback epoch exhausted")?;
                Phase::Vacant
            }
            Action::Begin => {
                let Phase::Granted(lease) = &self.phase else {
                    anyhow::bail!("Lease does not admit a new attempt");
                };
                owner(lease)?;
                // The durable Starting record is the pre-dispatch fence.
                // A real caller would dispatch only after verified publication.
                Phase::Starting {
                    lease: lease.clone(),
                    attempt: next.revision,
                }
            }
            Action::ProveLive { attempt, process } => {
                let Phase::Starting {
                    lease,
                    attempt: actual,
                } = &self.phase
                else {
                    anyhow::bail!("No matching starting attempt");
                };
                executor(lease)?;
                ensure!(
                    attempt == *actual && process.valid(),
                    "Wrong attempt or invalid process evidence"
                );
                Phase::Live {
                    lease: lease.clone(),
                    attempt,
                    process,
                }
            }
            Action::MarkUnknown { attempt } => {
                // A controller can conservatively mark uncertainty, but cannot
                // turn it into release authority. Exact actor executor may too.
                let (lease, actual, process) = match &self.phase {
                    Phase::Starting { lease, attempt } => (lease, attempt, None),
                    Phase::Live {
                        lease,
                        attempt,
                        process,
                    } => (lease, attempt, Some(*process)),
                    _ => anyhow::bail!("No matching pending/live attempt"),
                };
                if !matches!(authority, Authority::Controller) {
                    executor(lease)?;
                }
                ensure!(attempt == *actual, "Wrong attempt");
                Phase::Unknown {
                    lease: lease.clone(),
                    attempt,
                    process,
                }
            }
            Action::ProveExit { attempt, process } => {
                let (lease, actual, recorded) = match &self.phase {
                    Phase::Live {
                        lease,
                        attempt,
                        process,
                    }
                    | Phase::Unknown {
                        lease,
                        attempt,
                        process: Some(process),
                    } => (lease, attempt, process),
                    _ => anyhow::bail!(
                        "Unknown process without exact recorded evidence cannot be cleared"
                    ),
                };
                executor(lease)?;
                ensure!(
                    attempt == *actual && process == *recorded,
                    "Wrong exact process exit evidence"
                );
                Phase::Exited {
                    lease: lease.clone(),
                    attempt,
                    process,
                }
            }
        };
        next.validate(&self.scope)?;
        Ok(next)
    }
}

fn valid_scope(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn new_scope() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn open_fixture(root: &Path) -> Result<Dir> {
    // Only a dedicated test fixture leaf; never accept an existing product
    // state root. The marker is an accident guard, not authentication.
    let name = root.file_name().context("Fixture directory missing")?;
    ensure!(
        name.to_str()
            .is_some_and(|n| n.starts_with("ted-e2-model-")),
        "Not a lease model fixture directory"
    );
    let parent = Dir::open_ambient_dir(
        root.parent().context("Fixture parent missing")?,
        ambient_authority(),
    )?;
    let before = parent.symlink_metadata(name)?;
    ensure!(
        before.is_dir() && !before.file_type().is_symlink(),
        "Fixture directory linked or invalid"
    );
    #[cfg(windows)]
    ensure!(
        cap_std::fs::MetadataExt::file_attributes(&before) & 0x400 == 0,
        "Fixture reparse point"
    );
    let dir = parent.open_dir_nofollow(name)?;
    ensure!(
        atomic_file::identity(&before) == atomic_file::identity(&dir.dir_metadata()?),
        "Fixture directory changed"
    );
    Ok(dir)
}
fn bounded_read(dir: &Dir, name: &str) -> Result<(Vec<u8>, atomic_file::Identity)> {
    let leaf = OsStr::new(name);
    let id = atomic_file::leaf_identity(dir, leaf)?.context("Fixture record missing")?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = dir.open_with(leaf, &options)?;
    let before = file.metadata()?;
    ensure!(
        atomic_file::regular_identity(&before)? == id && before.len() <= MAX_BYTES as u64,
        "Fixture record unsafe or oversized"
    );
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        bytes.len() <= MAX_BYTES
            && bytes.len() as u64 == before.len()
            && atomic_file::regular_identity(&after)? == id
            && before.modified()? == after.modified()?
            && atomic_file::leaf_identity(dir, leaf)? == Some(id),
        "Fixture record changed during read"
    );
    Ok((bytes, id))
}

struct StoreGuard {
    root: PathBuf,
    scope: String,
    dir: Dir,
    lock_id: atomic_file::Identity,
    _lock: FileLock,
}
impl StoreGuard {
    fn acquire(root: &Path, scope: &str) -> Result<Self> {
        ensure!(valid_scope(scope), "Invalid fixture scope");
        let dir = open_fixture(root)?;
        ensure!(
            bounded_read(&dir, FIXTURE)?.0 == scope.as_bytes(),
            "Fixture marker mismatch"
        );
        let name = OsStr::new(LOCK);
        // Lock is created exclusively during fixture initialization. Never
        // recreate a missing lock: that could split the lock identity domain.
        let id = atomic_file::leaf_identity(&dir, name)?.context("Fixture lock missing")?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).follow(FollowSymlinks::No);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let lock = loop {
            let file = dir.open_with(name, &options)?;
            ensure!(
                atomic_file::regular_identity(&file.metadata()?)? == id,
                "Lock identity changed"
            );
            if let Some(lock) = FileLock::try_from_file(file.into_std())? {
                break lock;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "Fixture lease lock unavailable"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let guard = Self {
            root: root.into(),
            scope: scope.into(),
            dir,
            lock_id: id,
            _lock: lock,
        };
        guard.recheck()?;
        Ok(guard)
    }
    fn recheck(&self) -> Result<()> {
        let named = open_fixture(&self.root)?;
        ensure!(
            atomic_file::identity(&named.dir_metadata()?)
                == atomic_file::identity(&self.dir.dir_metadata()?)
                && atomic_file::leaf_identity(&self.dir, OsStr::new(LOCK))? == Some(self.lock_id)
                && bounded_read(&self.dir, FIXTURE)?.0 == self.scope.as_bytes(),
            "Fixture root, lock or scope changed"
        );
        Ok(())
    }
    fn load(&self) -> Result<(State, atomic_file::Identity)> {
        self.recheck()?;
        let (bytes, id) = bounded_read(&self.dir, RECORD)?;
        ensure!(
            bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{'),
            "Invalid lease model state shape"
        );
        let state: State = serde_json::from_slice(&bytes).context("Invalid lease model state")?;
        state.validate(&self.scope)?;
        Ok((state, id))
    }
    fn stage<'a>(&'a self, state: &State) -> Result<atomic_file::Staged<'a>> {
        state.validate(&self.scope)?;
        let bytes = serde_json::to_vec(state)?;
        ensure!(bytes.len() <= MAX_BYTES, "Fixture state exceeds bound");
        atomic_file::Staged::new(&self.dir, &bytes)
    }
    fn commit(&self, expected: &Expected, authority: Authority, action: Action) -> Result<State> {
        let (old, id) = self.load()?;
        let next = old.transition(expected, authority, action)?;
        let stage = self.stage(&next)?;
        self.recheck()?;
        let (current, current_id) = self.load()?;
        ensure!(
            current == old && current_id == id,
            "Durable state changed during staging"
        );
        stage.publish(OsStr::new(RECORD), Some(id))?;
        ensure!(
            self.load()?.0 == next,
            "Lease publication could not be verified"
        );
        Ok(next)
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    scope: String,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("ted-e2-model-")
            .tempdir()
            .unwrap();
        let scope = new_scope();
        let dir = open_fixture(root.path()).unwrap();
        atomic_file::write_new(&dir, OsStr::new(FIXTURE), scope.as_bytes()).unwrap();
        atomic_file::write_new(&dir, OsStr::new(LOCK), b"").unwrap();
        atomic_file::write_new(
            &dir,
            OsStr::new(RECORD),
            &serde_json::to_vec(&State::initial(scope.clone())).unwrap(),
        )
        .unwrap();
        Self { _root: root, scope }
    }
    fn guard(&self) -> StoreGuard {
        StoreGuard::acquire(self._root.path(), &self.scope).unwrap()
    }
    fn state(&self) -> State {
        self.guard().load().unwrap().0
    }
    fn commit(&self, observed: &State, actor: Authority, action: Action) -> Result<State> {
        self.guard().commit(&observed.expected(), actor, action)
    }
}

// This adapter models the *combination* of the existing actual one-time
// proof mechanism and the durable CAS. It is never a production controller
// or executor: the trusted fixture issues proofs for exact simulated principals.
mod proof_bound {
    use super::*;
    use crate::approval_proof::{self, TestProofTable};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Effect {
        Grant(Actor),
        Revoke,
        Rollback,
        OrdinaryStart(Actor),
        Resume(Actor),
        HandoffStart(Actor),
    }

    impl Effect {
        fn authority_action(self) -> (Authority, Action) {
            match self {
                Self::Grant(actor) => (Authority::Controller, Action::Grant(actor)),
                Self::Revoke => (Authority::Controller, Action::Revoke),
                Self::Rollback => (Authority::Controller, Action::Rollback),
                Self::OrdinaryStart(actor) | Self::Resume(actor) | Self::HandoffStart(actor) => {
                    (Authority::Owner(actor), Action::Begin)
                }
            }
        }

        fn tag(self) -> &'static str {
            match self {
                Self::Grant(Actor::Alice) => "grant/alice",
                Self::Grant(Actor::Bob) => "grant/bob",
                Self::Revoke => "revoke",
                Self::Rollback => "rollback",
                Self::OrdinaryStart(Actor::Alice) => "ordinary/alice",
                Self::OrdinaryStart(Actor::Bob) => "ordinary/bob",
                Self::Resume(Actor::Alice) => "resume/alice",
                Self::Resume(Actor::Bob) => "resume/bob",
                Self::HandoffStart(Actor::Alice) => "handoff/alice",
                Self::HandoffStart(Actor::Bob) => "handoff/bob",
            }
        }
    }

    #[derive(Clone)]
    struct Request {
        expected: Expected,
        effect: Effect,
        // Deliberately fixture identities, not provider credentials or records.
        record: &'static str,
        provider: &'static str,
        session: &'static str,
    }

    impl Request {
        fn new(observed: &State, effect: Effect) -> Self {
            Self {
                expected: observed.expected(),
                effect,
                record: "synthetic-s1",
                provider: "synthetic-provider",
                session: "11111111-1111-4111-8111-111111111111",
            }
        }

        fn binding(&self) -> [u8; 32] {
            approval_proof::binding(
                "e2-fixture.admission.v1",
                &[
                    &self.expected.scope,
                    &self.expected.revision.to_string(),
                    &self.expected.generation.to_string(),
                    &self.expected.rollback_epoch.to_string(),
                    match self.expected.actor {
                        None => "vacant",
                        Some(Actor::Alice) => "alice",
                        Some(Actor::Bob) => "bob",
                    },
                    self.effect.tag(),
                    self.record,
                    self.provider,
                    self.session,
                ],
            )
        }

        fn admit(
            &self,
            f: &Fixture,
            proofs: &TestProofTable,
            proof: Option<&str>,
        ) -> Result<State> {
            // The proof is consumed on the exact approved effect before touching
            // the durable store. An obsolete proof cannot revive old generations.
            proofs.redeem(proof, self.binding())?;
            let (authority, action) = self.effect.authority_action();
            f.guard().commit(&self.expected, authority, action)
        }
    }

    fn approve_apply(f: &Fixture, proofs: &TestProofTable, request: &Request) -> State {
        let grant = proofs.mint(request.binding()).unwrap();
        request.admit(f, proofs, Some(&grant)).unwrap()
    }

    #[test]
    fn real_one_time_proof_binds_each_effect_actor_revision_and_session() {
        let f = Fixture::new();
        let proofs = TestProofTable::new();
        let initial = f.state();
        let grant = Request::new(&initial, Effect::Grant(Actor::Alice));
        assert!(grant.admit(&f, &proofs, None).is_err());
        assert_eq!(f.state(), initial);
        let granted = approve_apply(&f, &proofs, &grant);
        let approved = Request::new(&granted, Effect::OrdinaryStart(Actor::Alice));

        let mut variants = vec![];
        for effect in [
            Effect::OrdinaryStart(Actor::Bob),
            Effect::Resume(Actor::Alice),
            Effect::Resume(Actor::Bob),
            Effect::HandoffStart(Actor::Alice),
            Effect::HandoffStart(Actor::Bob),
            Effect::Revoke,
            Effect::Rollback,
            Effect::Grant(Actor::Bob),
        ] {
            let mut other = approved.clone();
            other.effect = effect;
            variants.push(other);
        }
        let mut other = approved.clone();
        other.expected.scope = new_scope();
        variants.push(other);
        let mut other = approved.clone();
        other.expected.revision += 1;
        variants.push(other);
        let mut other = approved.clone();
        other.expected.generation += 1;
        variants.push(other);
        let mut other = approved.clone();
        other.expected.rollback_epoch += 1;
        variants.push(other);
        let mut other = approved.clone();
        other.expected.actor = Some(Actor::Bob);
        variants.push(other);
        let mut other = approved.clone();
        other.session = "22222222-2222-4222-8222-222222222222";
        variants.push(other);
        let mut other = approved.clone();
        other.provider = "other-provider";
        variants.push(other);
        let mut other = approved.clone();
        other.record = "synthetic-s2";
        variants.push(other);
        for other in variants {
            let proof = proofs.mint(approved.binding()).unwrap();
            assert!(other.admit(&f, &proofs, Some(&proof)).is_err());
            assert!(
                approved.admit(&f, &proofs, Some(&proof)).is_err(),
                "mismatch burns proof"
            );
            assert_eq!(f.state(), granted);
        }

        let fresh = proofs.mint(approved.binding()).unwrap();
        // A different process/restarted proof table has no issued authority.
        assert!(
            approved
                .admit(&f, &TestProofTable::new(), Some(&fresh))
                .is_err()
        );
        assert_eq!(f.state(), granted);
        let started = approved.admit(&f, &proofs, Some(&fresh)).unwrap();
        assert!(matches!(started.phase, Phase::Starting { .. }));
        assert!(approved.admit(&f, &proofs, Some(&fresh)).is_err());
        assert_eq!(f.state(), started);
        for effect in [
            Effect::Resume(Actor::Alice),
            Effect::HandoffStart(Actor::Alice),
            Effect::Revoke,
            Effect::Rollback,
        ] {
            let request = Request::new(&started, effect);
            let proof = proofs.mint(request.binding()).unwrap();
            assert!(request.admit(&f, &proofs, Some(&proof)).is_err());
            assert_eq!(f.state(), started);
        }
    }

    #[test]
    fn proof_process_worker() {
        let Some(root) = std::env::var_os("TED_E2_PROOF_FIXTURE") else {
            return;
        };
        let scope = std::env::var("TED_E2_PROOF_SCOPE").unwrap();
        let mode = std::env::var("TED_E2_PROOF_MODE").unwrap();
        let guard = StoreGuard::acquire(Path::new(&root), &scope).unwrap();
        let (observed, _) = guard.load().unwrap();
        let request = Request::new(&observed, Effect::HandoffStart(Actor::Alice));
        let proofs = TestProofTable::new();
        match mode.as_str() {
            "foreign" => {
                let mut proof = String::new();
                std::io::stdin()
                    .take(33)
                    .read_to_string(&mut proof)
                    .unwrap();
                assert_eq!(proof.len(), 32);
                assert!(proofs.redeem(Some(&proof), request.binding()).is_err());
                assert_eq!(guard.load().unwrap().0, observed);
                println!("E2_PROOF_FOREIGN_DENIED");
            }
            "before" | "after" => {
                let proof = proofs.mint(request.binding()).unwrap();
                proofs.redeem(Some(&proof), request.binding()).unwrap();
                let (authority, action) = request.effect.authority_action();
                if mode == "before" {
                    let next = observed
                        .transition(&request.expected, authority, action)
                        .unwrap();
                    let _staged = guard.stage(&next).unwrap();
                    std::process::exit(75);
                }
                guard.commit(&request.expected, authority, action).unwrap();
                std::process::exit(76);
            }
            _ => panic!("unknown synthetic proof mode"),
        }
    }

    #[test]
    fn actual_process_boundary_and_crash_leave_no_dispatch_permission() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let f = Fixture::new();
        let proofs = TestProofTable::new();
        let granted = approve_apply(
            &f,
            &proofs,
            &Request::new(&f.state(), Effect::Grant(Actor::Alice)),
        );
        let request = Request::new(&granted, Effect::HandoffStart(Actor::Alice));
        let proof = proofs.mint(request.binding()).unwrap();
        let child = |mode: &str| {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "e2_lease_model::proof_bound::proof_process_worker",
                "--nocapture",
            ])
            .env("TED_E2_PROOF_FIXTURE", f._root.path())
            .env("TED_E2_PROOF_SCOPE", &f.scope)
            .env("TED_E2_PROOF_MODE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
            cmd
        };
        let mut foreign = child("foreign").spawn().unwrap();
        foreign
            .stdin
            .take()
            .unwrap()
            .write_all(proof.as_bytes())
            .unwrap();
        let foreign = foreign.wait_with_output().unwrap();
        assert!(foreign.status.success());
        assert!(
            String::from_utf8(foreign.stdout)
                .unwrap()
                .contains("E2_PROOF_FOREIGN_DENIED")
        );
        assert_eq!(f.state(), granted);

        let before = child("before").output().unwrap();
        assert_eq!(before.status.code(), Some(75));
        assert_eq!(f.state(), granted);
        let after = child("after").output().unwrap();
        assert_eq!(after.status.code(), Some(76));
        let started = f.state();
        assert!(matches!(started.phase, Phase::Starting { .. }));
        assert!(
            request
                .admit(&f, &proofs, Some(&proof))
                .unwrap_err()
                .to_string()
                .contains("Stale lease CAS")
        );
        assert_eq!(f.state(), started);
        // Never clear a lost dispatch simply because the approving process died.
        let revoke = Request::new(&started, Effect::Revoke);
        let proof = proofs.mint(revoke.binding()).unwrap();
        assert!(revoke.admit(&f, &proofs, Some(&proof)).is_err());
        assert_eq!(f.state(), started);
    }

    #[test]
    fn valid_pre_rollback_proof_cannot_revive_old_owner_generation() {
        let f = Fixture::new();
        let proofs = TestProofTable::new();
        let initial = f.state();
        let grant = Request::new(&initial, Effect::Grant(Actor::Alice));
        let old_owner = approve_apply(&f, &proofs, &grant);
        let stale = Request::new(&old_owner, Effect::HandoffStart(Actor::Alice));
        let proof = proofs.mint(stale.binding()).unwrap();
        let rolled = approve_apply(&f, &proofs, &Request::new(&old_owner, Effect::Rollback));
        let new_owner = approve_apply(
            &f,
            &proofs,
            &Request::new(&rolled, Effect::Grant(Actor::Alice)),
        );
        assert!(new_owner.generation > old_owner.generation);
        assert!(new_owner.rollback_epoch > old_owner.rollback_epoch);
        assert!(
            stale
                .admit(&f, &proofs, Some(&proof))
                .unwrap_err()
                .to_string()
                .contains("Stale lease CAS")
        );
        assert_eq!(f.state(), new_owner);
        let valid_resume = Request::new(&new_owner, Effect::Resume(Actor::Alice));
        assert!(matches!(
            approve_apply(&f, &proofs, &valid_resume).phase,
            Phase::Starting { .. }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const PROCESS: Fingerprint = Fingerprint {
        pid: 17,
        birth: 12345,
    };

    #[test]
    fn actor_and_generation_cas_never_restore_an_old_lease() {
        let f = Fixture::new();
        let initial = f.state();
        assert!(
            f.commit(
                &initial,
                Authority::Owner(Actor::Alice),
                Action::Grant(Actor::Alice)
            )
            .is_err()
        );
        let a = f
            .commit(&initial, Authority::Controller, Action::Grant(Actor::Alice))
            .unwrap();
        assert!(
            f.commit(&initial, Authority::Controller, Action::Grant(Actor::Bob))
                .is_err()
        );
        assert!(
            f.commit(&a, Authority::Owner(Actor::Bob), Action::Begin)
                .is_err()
        );
        assert!(f.commit(&a, Authority::Controller, Action::Begin).is_err());
        let vacant = f.commit(&a, Authority::Controller, Action::Revoke).unwrap();
        let rolled = f
            .commit(&vacant, Authority::Controller, Action::Rollback)
            .unwrap();
        let again = f
            .commit(&rolled, Authority::Controller, Action::Grant(Actor::Alice))
            .unwrap();
        assert!(again.generation > rolled.generation && rolled.generation > a.generation);
        assert_eq!(again.rollback_epoch, 1);
        let mut stale = again.expected();
        stale.generation = a.generation; // latest revision cannot revive an old owner generation
        assert!(
            f.guard()
                .commit(&stale, Authority::Owner(Actor::Alice), Action::Begin)
                .is_err()
        );
        stale = again.expected();
        stale.actor = Some(Actor::Bob);
        assert!(
            f.guard()
                .commit(&stale, Authority::Owner(Actor::Alice), Action::Begin)
                .is_err()
        );
        stale = again.expected();
        stale.rollback_epoch = 0;
        assert!(
            f.guard()
                .commit(&stale, Authority::Owner(Actor::Alice), Action::Begin)
                .is_err()
        );
        stale = again.expected();
        stale.scope = "f".repeat(32);
        assert!(
            f.guard()
                .commit(&stale, Authority::Owner(Actor::Alice), Action::Begin)
                .is_err()
        );
        assert_eq!(f.state(), again);
    }

    #[test]
    fn exact_process_exit_is_required_before_revoke_or_rollback() {
        let f = Fixture::new();
        let grant = f
            .commit(
                &f.state(),
                Authority::Controller,
                Action::Grant(Actor::Alice),
            )
            .unwrap();
        let started = f
            .commit(&grant, Authority::Owner(Actor::Alice), Action::Begin)
            .unwrap();
        let attempt = started.revision;
        assert!(
            f.commit(&started, Authority::Controller, Action::Revoke)
                .is_err()
        );
        assert!(
            f.commit(&started, Authority::Controller, Action::Rollback)
                .is_err()
        );
        assert!(
            f.commit(
                &started,
                Authority::Owner(Actor::Alice),
                Action::ProveLive {
                    attempt,
                    process: PROCESS
                }
            )
            .is_err()
        );
        assert!(
            f.commit(
                &started,
                Authority::Executor(Actor::Bob),
                Action::ProveLive {
                    attempt,
                    process: PROCESS
                }
            )
            .is_err()
        );
        assert!(
            f.commit(
                &started,
                Authority::Executor(Actor::Alice),
                Action::ProveLive {
                    attempt: attempt + 1,
                    process: PROCESS
                }
            )
            .is_err()
        );
        let live = f
            .commit(
                &started,
                Authority::Executor(Actor::Alice),
                Action::ProveLive {
                    attempt,
                    process: PROCESS,
                },
            )
            .unwrap();
        assert!(
            f.commit(&live, Authority::Controller, Action::Revoke)
                .is_err()
        );
        let unknown = f
            .commit(
                &live,
                Authority::Controller,
                Action::MarkUnknown { attempt },
            )
            .unwrap();
        assert!(
            f.commit(&unknown, Authority::Controller, Action::Grant(Actor::Bob))
                .is_err()
        );
        assert!(
            f.commit(&unknown, Authority::Controller, Action::Rollback)
                .is_err()
        );
        assert!(
            f.commit(
                &unknown,
                Authority::Executor(Actor::Alice),
                Action::ProveExit {
                    attempt,
                    process: Fingerprint {
                        pid: PROCESS.pid,
                        birth: PROCESS.birth + 1
                    }
                }
            )
            .is_err()
        );
        let exited = f
            .commit(
                &unknown,
                Authority::Executor(Actor::Alice),
                Action::ProveExit {
                    attempt,
                    process: PROCESS,
                },
            )
            .unwrap();
        let rolled = f
            .commit(&exited, Authority::Controller, Action::Rollback)
            .unwrap();
        assert!(matches!(rolled.phase, Phase::Vacant));
        assert!(rolled.generation > grant.generation);
        assert_eq!(rolled.rollback_epoch, 1);
        assert!(
            f.commit(&exited, Authority::Controller, Action::Revoke)
                .is_err()
        );
    }

    fn child(f: &Fixture, op: &str, observed: &State) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "e2_lease_model::tests::child_operation",
            "--nocapture",
        ])
        .env("TED_E2_MODEL_FIXTURE", f._root.path())
        .env("TED_E2_MODEL_SCOPE", &f.scope)
        .env("TED_E2_MODEL_ACTION", op)
        .env("TED_E2_MODEL_EXPECTED_REV", observed.revision.to_string())
        .env("TED_E2_MODEL_EXPECTED_GEN", observed.generation.to_string())
        .env(
            "TED_E2_MODEL_EXPECTED_EPOCH",
            observed.rollback_epoch.to_string(),
        )
        .env(
            "TED_E2_MODEL_EXPECTED_ACTOR",
            match observed.phase.lease().map(|l| l.actor) {
                None => "none",
                Some(Actor::Alice) => "alice",
                Some(Actor::Bob) => "bob",
            },
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        cmd
    }
    /// Spawn this test executable only, never a provider or user process.
    #[test]
    fn child_operation() {
        let Some(root) = std::env::var_os("TED_E2_MODEL_FIXTURE") else {
            return;
        };
        let scope = std::env::var("TED_E2_MODEL_SCOPE").unwrap();
        let op = std::env::var("TED_E2_MODEL_ACTION").unwrap();
        let expected = Expected {
            scope: scope.clone(),
            revision: std::env::var("TED_E2_MODEL_EXPECTED_REV")
                .unwrap()
                .parse()
                .unwrap(),
            generation: std::env::var("TED_E2_MODEL_EXPECTED_GEN")
                .unwrap()
                .parse()
                .unwrap(),
            rollback_epoch: std::env::var("TED_E2_MODEL_EXPECTED_EPOCH")
                .unwrap()
                .parse()
                .unwrap(),
            actor: match std::env::var("TED_E2_MODEL_EXPECTED_ACTOR")
                .unwrap()
                .as_str()
            {
                "none" => None,
                "alice" => Some(Actor::Alice),
                "bob" => Some(Actor::Bob),
                _ => panic!("Invalid synthetic actor"),
            },
        };
        let guard = StoreGuard::acquire(Path::new(&root), &scope).unwrap();
        let result = match op.as_str() {
            "grant-a" => guard.commit(
                &expected,
                Authority::Controller,
                Action::Grant(Actor::Alice),
            ),
            "grant-b" => guard.commit(&expected, Authority::Controller, Action::Grant(Actor::Bob)),
            "revoke" => guard.commit(&expected, Authority::Controller, Action::Revoke),
            "begin" => guard.commit(&expected, Authority::Owner(Actor::Alice), Action::Begin),
            "crash-before" => {
                let old = guard.load().unwrap().0;
                let next = old
                    .transition(&expected, Authority::Owner(Actor::Alice), Action::Begin)
                    .unwrap();
                let _staged = guard.stage(&next).unwrap();
                // Stage fully synced but never renamed. No dispatch occurred.
                std::process::exit(73)
            }
            "crash-after" => {
                guard
                    .commit(&expected, Authority::Owner(Actor::Alice), Action::Begin)
                    .unwrap();
                // Durable Starting, lock released by OS, no process fact yet.
                std::process::exit(74)
            }
            _ => panic!("Invalid synthetic test action"),
        };
        println!(
            "E2_MODEL_RESULT={}",
            if result.is_ok() {
                "committed"
            } else {
                "rejected"
            }
        );
    }

    fn committed(out: std::process::Output) -> bool {
        assert!(
            out.status.success(),
            "child fixture failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("1 passed"));
        let yes = stdout.contains("E2_MODEL_RESULT=committed");
        assert!(yes ^ stdout.contains("E2_MODEL_RESULT=rejected"));
        yes
    }

    #[test]
    fn cross_process_grant_and_revoke_begin_races_have_single_cas_winner() {
        let f = Fixture::new();
        let initial = f.state();
        let a = child(&f, "grant-a", &initial).spawn().unwrap();
        let b = child(&f, "grant-b", &initial).spawn().unwrap();
        assert_ne!(
            committed(a.wait_with_output().unwrap()),
            committed(b.wait_with_output().unwrap())
        );
        let granted = f.state();
        assert_eq!(granted.revision, 1);
        assert_eq!(granted.generation, 1);
        assert!(committed(child(&f, "revoke", &granted).output().unwrap()));
        let revoked = f.state();
        assert!(matches!(revoked.phase, Phase::Vacant));
        assert_eq!(revoked.generation, granted.generation + 1);
        assert!(committed(child(&f, "grant-a", &revoked).output().unwrap()));
        let grant = f.state();
        let begin = child(&f, "begin", &grant).spawn().unwrap();
        let revoke = child(&f, "revoke", &grant).spawn().unwrap();
        let started = committed(begin.wait_with_output().unwrap());
        let released = committed(revoke.wait_with_output().unwrap());
        assert_ne!(started, released);
        let final_state = f.state();
        assert_eq!(final_state.revision, grant.revision + 1);
        if started {
            assert!(matches!(final_state.phase, Phase::Starting { .. }));
            assert_eq!(final_state.generation, grant.generation);
            assert!(
                f.commit(&final_state, Authority::Controller, Action::Revoke)
                    .is_err()
            );
        } else {
            assert!(matches!(final_state.phase, Phase::Vacant));
            assert_eq!(final_state.generation, grant.generation + 1);
        }
    }

    #[test]
    fn process_crash_before_and_after_publication_preserves_conservative_fence() {
        let f = Fixture::new();
        let grant = f
            .commit(
                &f.state(),
                Authority::Controller,
                Action::Grant(Actor::Alice),
            )
            .unwrap();
        let before = child(&f, "crash-before", &grant).output().unwrap();
        assert_eq!(before.status.code(), Some(73));
        assert_eq!(f.state(), grant); // stale owned temp does not become authority
        let after = child(&f, "crash-after", &grant).output().unwrap();
        assert_eq!(after.status.code(), Some(74));
        let started = f.state();
        assert!(matches!(started.phase, Phase::Starting { .. }));
        assert!(
            f.commit(&started, Authority::Controller, Action::Revoke)
                .is_err()
        );
        let unknown = f
            .commit(
                &started,
                Authority::Controller,
                Action::MarkUnknown {
                    attempt: started.revision,
                },
            )
            .unwrap();
        assert!(matches!(
            unknown.phase,
            Phase::Unknown { process: None, .. }
        ));
        assert!(
            f.commit(&unknown, Authority::Controller, Action::Rollback)
                .is_err()
        );
        assert!(
            f.commit(
                &unknown,
                Authority::Executor(Actor::Alice),
                Action::ProveExit {
                    attempt: started.revision,
                    process: PROCESS
                }
            )
            .is_err()
        );
        assert!(
            f.commit(&unknown, Authority::Controller, Action::Grant(Actor::Bob))
                .is_err()
        );
        assert_eq!(f.state(), unknown);
    }

    #[test]
    fn malformed_linked_or_missing_state_is_not_reinitialized() {
        let f = Fixture::new();
        let root = f._root.path();
        let initial = f.state();
        std::fs::write(root.join(RECORD), b"{ invalid").unwrap();
        assert!(
            f.commit(&initial, Authority::Controller, Action::Grant(Actor::Alice))
                .is_err()
        );
        assert_eq!(std::fs::read(root.join(RECORD)).unwrap(), b"{ invalid");
        std::fs::remove_file(root.join(RECORD)).unwrap();
        assert!(
            f.commit(&initial, Authority::Controller, Action::Grant(Actor::Alice))
                .is_err()
        );
        assert!(!root.join(RECORD).exists());
        let other = root.join("outside-fixture-record");
        std::fs::write(&other, b"never mutate").unwrap();
        std::fs::hard_link(&other, root.join(RECORD)).unwrap();
        assert!(
            f.commit(&initial, Authority::Controller, Action::Grant(Actor::Alice))
                .is_err()
        );
        assert_eq!(std::fs::read(other).unwrap(), b"never mutate");
        std::fs::remove_file(root.join(LOCK)).unwrap();
        assert!(StoreGuard::acquire(root, &f.scope).is_err());
        assert!(!root.join(LOCK).exists());
    }

    #[test]
    fn counters_fail_closed_on_overflow() {
        let mut record = State::initial("a".repeat(32));
        record.revision = u64::MAX;
        assert!(
            record
                .transition(
                    &record.expected(),
                    Authority::Controller,
                    Action::Grant(Actor::Alice)
                )
                .is_err()
        );
    }
}
