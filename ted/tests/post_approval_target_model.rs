//! Synthetic contract only. No production caller, native dialog, process,
//! worktree or approval file. The fake authority/fence evidence here is not
//! an authenticator or a current process fact. There is no persistence proof.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Mode {
    Same,
    New,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    provider: String,
    record: String,
    uuid: String,
    cwd: String,
    canonical: String,
    repo: String,
    branch: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ContentApproval {
    revision: u64,
    draft_digest: String,
    package_digest: String,
    question_decision: String,
}
fn digest<T: Serialize>(value: &T) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(value).unwrap()))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Grant {
    generation: u64,
    approval_digest: String,
    mode: Mode,
    identity: Identity,
    receipt: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Model {
    current_approval: ContentApproval,
    original: Identity,
    active: Option<Grant>,
    history: Vec<Grant>,
    generation: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    expected_revision: u64,
    expected_draft: String,
    expected_package: String,
    expected_approval: String,
    expected_generation: u64,
    expected_prior: Option<Grant>,
    target: Identity,
    mode: Mode,
    operation: String,
}
// Only private synthetic constructors stand for hypothetical native proof,
// bound to the exact request by a trusted actor and process-fence service.
struct NativeProof(String);
#[derive(Clone, Copy)]
enum Occupancy {
    Vacant,
    ExactOwnedAnalysis,
    Pending,
    LiveOther,
    Unknown,
}
struct Fence {
    request_digest: String,
    occupancy: Occupancy,
}
impl Model {
    fn request(&self, mode: Mode, target: Identity, operation: &str) -> Request {
        Request {
            expected_revision: self.current_approval.revision,
            expected_draft: self.current_approval.draft_digest.clone(),
            expected_package: self.current_approval.package_digest.clone(),
            expected_approval: digest(&self.current_approval),
            expected_generation: self.generation,
            expected_prior: self.active.clone(),
            mode,
            target,
            operation: operation.into(),
        }
    }
    fn can_select(&self, r: &Request) -> bool {
        // Awaiting target is an intended first phase: content approval alone
        // has not allocated any separate session, grant or launch authority.
        r.expected_revision == self.current_approval.revision
            && r.expected_draft == self.current_approval.draft_digest
            && r.expected_package == self.current_approval.package_digest
            && r.expected_approval == digest(&self.current_approval)
            && r.expected_generation == self.generation
            && r.expected_prior == self.active
            && !r.operation.is_empty()
            && !self.history.iter().any(|g| g.receipt == r.operation)
            && match r.mode {
                Mode::Same => r.target == self.original,
                Mode::New => {
                    matches!(r.target.provider.as_str(), "claude" | "copilot")
                        && r.target.uuid != self.original.uuid
                        && r.target.record != self.original.record
                        && r.target.cwd == self.original.cwd
                        && r.target.canonical == self.original.canonical
                        && r.target.repo == self.original.repo
                        && r.target.branch == self.original.branch
                        && !self
                            .history
                            .iter()
                            .any(|g| g.identity.uuid == r.target.uuid)
                }
            }
    }
    fn select(&self, r: &Request, proof: NativeProof, fence: Fence) -> Option<Self> {
        let bound = digest(r);
        if !self.can_select(r)
            || proof.0 != bound
            || fence.request_digest != bound
            || !match fence.occupancy {
                Occupancy::Vacant => true,
                // Native lease transformation is a distinct modeled proof:
                // only the original exact analysis identity; never spawn a
                // new writer when original is already owned.
                Occupancy::ExactOwnedAnalysis => r.mode == Mode::Same && self.active.is_none(),
                Occupancy::Pending | Occupancy::LiveOther | Occupancy::Unknown => false,
            }
        {
            return None;
        }
        let generation = self.generation.checked_add(1)?;
        let grant = Grant {
            generation,
            approval_digest: digest(&self.current_approval),
            mode: r.mode,
            identity: r.target.clone(),
            receipt: r.operation.clone(),
        };
        let mut next = self.clone();
        next.generation = generation;
        next.active = Some(grant.clone());
        next.history.push(grant);
        Some(next)
    }
    // Illustrative old-reader projection: production must additionally
    // prevent old writers from overwriting the protected authoritative store.
    fn legacy_approval_present(&self) -> bool {
        #[derive(Deserialize)]
        struct LegacyProjection {
            #[serde(default)]
            approval: Option<ContentApproval>,
        }
        serde_json::from_slice::<LegacyProjection>(&serde_json::to_vec(self).unwrap())
            .unwrap()
            .approval
            .is_some()
    }
}
fn fixture() -> Model {
    Model {
        current_approval: ContentApproval {
            revision: 7,
            draft_digest: "a".repeat(64),
            package_digest: "b".repeat(64),
            question_decision: "Reviewed fixture decision".into(),
        },
        original: Identity {
            provider: "copilot".into(),
            record: "s1".into(),
            uuid: "8bafb3ab-7ab1-4cd6-b0f4-ff10ff231111".into(),
            cwd: "fixture-root".into(),
            canonical: "fixture-canonical".into(),
            repo: "fixture-repo".into(),
            branch: "fixture-branch".into(),
        },
        active: None,
        history: vec![],
        generation: 0,
    }
}
fn separate(m: &Model) -> Identity {
    Identity {
        provider: "claude".into(),
        record: "s2".into(),
        uuid: "8bafb3ab-7ab1-4cd6-b0f4-ff10ff231222".into(),
        ..m.original.clone()
    }
}
fn proof(r: &Request) -> NativeProof {
    NativeProof(digest(r))
}
fn fence(r: &Request, occupancy: Occupancy) -> Fence {
    Fence {
        request_digest: digest(r),
        occupancy,
    }
}
#[test]
fn content_approval_stays_immutable_and_target_is_chosen_later() {
    let m = fixture();
    let approval = m.current_approval.clone();
    assert!(m.active.is_none());
    assert!(m.history.is_empty());
    assert!(!m.legacy_approval_present());
    let same = m.request(Mode::Same, m.original.clone(), "native-1");
    let continued = m
        .select(
            &same,
            proof(&same),
            fence(&same, Occupancy::ExactOwnedAnalysis),
        )
        .unwrap();
    assert_eq!(continued.current_approval, approval);
    assert_eq!(continued.active.as_ref().unwrap().identity, m.original);
    assert_eq!(continued.generation, 1);
    let other = continued.request(Mode::New, separate(&m), "native-switch");
    assert!(
        continued
            .select(&other, proof(&other), fence(&other, Occupancy::Unknown))
            .is_none()
    );
    let changed = continued
        .select(&other, proof(&other), fence(&other, Occupancy::Vacant))
        .unwrap();
    assert_eq!(changed.current_approval, approval);
    assert_eq!(changed.history[0], continued.active.unwrap());
    assert_eq!(changed.generation, 2);
    let separate_target = separate(&m);
    let new = m.request(Mode::New, separate_target.clone(), "native-2");
    assert!(
        m.select(
            &new,
            proof(&new),
            fence(&new, Occupancy::ExactOwnedAnalysis)
        )
        .is_none()
    );
    let prepared = m
        .select(&new, proof(&new), fence(&new, Occupancy::Vacant))
        .unwrap();
    assert_eq!(prepared.current_approval, approval);
    assert_eq!(prepared.active.as_ref().unwrap().identity, separate_target);
    assert!(!prepared.legacy_approval_present());
    // No actual process/session exists anywhere; only a new target grant.
}
#[test]
fn known_or_uncertain_old_dispatch_never_permits_switch() {
    let m = fixture();
    let new = m.request(Mode::New, separate(&m), "native-1");
    let m = m
        .select(&new, proof(&new), fence(&new, Occupancy::Vacant))
        .unwrap();
    let before = m.clone();
    let same = m.request(Mode::Same, m.original.clone(), "native-2");
    for occupancy in [
        Occupancy::Pending,
        Occupancy::LiveOther,
        Occupancy::Unknown,
        Occupancy::ExactOwnedAnalysis,
    ] {
        assert!(
            m.select(&same, proof(&same), fence(&same, occupancy))
                .is_none()
        );
        assert_eq!(m, before);
    }
    let switched = m
        .select(&same, proof(&same), fence(&same, Occupancy::Vacant))
        .unwrap();
    assert_eq!(switched.current_approval, before.current_approval);
    assert_eq!(switched.history[0], before.active.unwrap());
    assert_eq!(switched.active.as_ref().unwrap().identity, m.original);
    assert_eq!(switched.generation, 2);
    assert!(
        switched
            .select(&same, proof(&same), fence(&same, Occupancy::Vacant))
            .is_none()
    );
}
#[test]
fn exact_review_target_fence_and_native_proof_are_independent() {
    let m = fixture();
    let r = m.request(Mode::Same, m.original.clone(), "native-1");
    let variants = [
        Request {
            expected_revision: 8,
            ..r.clone()
        },
        Request {
            expected_draft: "c".repeat(64),
            ..r.clone()
        },
        Request {
            expected_package: "d".repeat(64),
            ..r.clone()
        },
        Request {
            expected_approval: "e".repeat(64),
            ..r.clone()
        },
        Request {
            expected_generation: 1,
            ..r.clone()
        },
        Request {
            target: Identity {
                provider: "claude".into(),
                ..r.target.clone()
            },
            ..r.clone()
        },
        Request {
            target: Identity {
                canonical: "other".into(),
                ..r.target.clone()
            },
            ..r.clone()
        },
        Request {
            target: Identity {
                uuid: "other".into(),
                ..r.target.clone()
            },
            ..r.clone()
        },
    ];
    for wrong in &variants {
        assert!(
            m.select(wrong, proof(wrong), fence(wrong, Occupancy::Vacant))
                .is_none()
        );
        assert!(
            m.select(&r, proof(wrong), fence(&r, Occupancy::Vacant))
                .is_none()
        );
        assert!(
            m.select(&r, proof(&r), fence(wrong, Occupancy::Vacant))
                .is_none()
        );
    }
    assert!(m.active.is_none());
    assert!(m.history.is_empty());
}
