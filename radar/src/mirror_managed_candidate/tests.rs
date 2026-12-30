use super::*;
use std::{path::Path, process::Command};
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
        let tmp = tempfile::Builder::new()
            .prefix("radar-cas-prior-")
            .tempdir()
            .unwrap();
        std::fs::write(
            tmp.path().join("fixture-marker"),
            format!("{MARKER}:{}", random_id().unwrap()),
        )
        .unwrap();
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
    assert_eq!(dir.canonicalize().unwrap(), dir);
    assert_eq!(
        dir.parent().unwrap(),
        std::env::temp_dir().canonicalize().unwrap()
    );
    assert!(dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("radar-cas-prior-"));
    assert!(!fixture_root::test_directory_rejected(dir));
    let marker = std::env::var("ROCKET_SYNTHETIC_CAS_MARKER").unwrap();
    assert!(marker.starts_with(MARKER) && marker.len() == MARKER.len() + 1 + 64);
    let marker_path = dir.join("fixture-marker");
    assert!(std::fs::symlink_metadata(&marker_path).unwrap().is_file());
    assert_eq!(std::fs::read_to_string(marker_path).unwrap(), marker);
    assert!(std::fs::symlink_metadata(dir.join(DB_NAME))
        .unwrap()
        .is_file());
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
            .args([
                "--exact",
                "mirror_managed_candidate::tests::abrupt_exit_child",
                "--nocapture",
            ])
            .env(
                "ROCKET_SYNTHETIC_CAS_CHILD",
                _tmp.path().canonicalize().unwrap(),
            )
            .env(
                "ROCKET_SYNTHETIC_CAS_MARKER",
                std::fs::read_to_string(_tmp.path().join("fixture-marker")).unwrap(),
            )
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

fn managed_fixture() -> ManagedCandidate {
    let origin = origin("candidate-fixture");
    ManagedCandidate::new(
        &origin,
        &[bundle(&origin, "101", 1), bundle(&origin, "102", 1)],
    )
    .unwrap()
}
fn candidate_plan(f: &ManagedCandidate, operation: &str, page: &str, change: Change) -> Plan {
    let (head, catalog) = snapshot(&f.db);
    let e = &catalog.pages[page];
    Plan {
        origin: catalog.origin.clone(),
        expected: head,
        page: page.into(),
        expected_object: e.object.clone(),
        expected_overlay_revision: e.overlay_revision,
        operation: operation.into(),
        change,
    }
}
fn candidate_refresh(f: &ManagedCandidate, operation: &str, version: u64) -> Plan {
    let origin = snapshot(&f.db).1.origin;
    candidate_plan(
        f,
        operation,
        "101",
        refresh(bundle(&origin, "101", version)),
    )
}

#[test]
fn candidate_preview_consent_and_rollback_bind_complete_exact_fixture() {
    let f = managed_fixture();
    let original = snapshot(&f.db);
    let original_state = logical_state(&f.db);
    let plan = candidate_refresh(&f, "refresh-a", 2);
    let preview = f.preview(&plan).unwrap();
    assert!(!preview.production_apply_available);
    assert_eq!(preview.identity, f.root.identity);
    assert_eq!(preview.current_version, 1);
    assert_eq!(preview.target_version, 2);
    assert_eq!(preview.kind, "refresh");
    assert_ne!(preview.current_raw_hash, preview.target_raw_hash);
    let consent = f.authority.approve(&preview).unwrap();
    for alternate in [
        Origin {
            binding: hash("binding", b"other"),
            ..preview.origin.clone()
        },
        Origin {
            instance: hash("instance", b"other"),
            ..preview.origin.clone()
        },
        Origin {
            endpoint_digest: hash("endpoint", b"other"),
            ..preview.origin.clone()
        },
        Origin {
            source_root: "999".into(),
            ..preview.origin.clone()
        },
    ] {
        alternate.validate().unwrap();
        for wrong in [
            Plan {
                origin: alternate.clone(),
                ..plan.clone()
            },
            Plan {
                change: refresh(bundle(&alternate, "101", 2)),
                ..plan.clone()
            },
        ] {
            assert!(f.preview(&wrong).is_err());
            assert!(f.apply(&wrong, &preview, &consent, Fault::None).is_err());
            assert_eq!(logical_state(&f.db), original_state);
        }
    }
    for wrong in [
        Plan {
            change: refresh(bundle(&preview.origin, "102", 2)),
            ..plan.clone()
        },
        Plan {
            change: refresh(bundle(&preview.origin, "101", 1)),
            ..plan.clone()
        },
    ] {
        assert!(f.preview(&wrong).is_err());
        assert!(f.apply(&wrong, &preview, &consent, Fault::None).is_err());
        assert_eq!(logical_state(&f.db), original_state);
    }
    assert_eq!(
        logical_state(&f.db),
        original_state,
        "preview and consent issue are not storage writes"
    );
    assert!(
        apply(&f.db, &plan, Fault::None).is_err(),
        "old unconsented core cannot write managed store"
    );
    assert_eq!(logical_state(&f.db), original_state);
    for changed in [
        Preview {
            target_raw_hash: "f".repeat(64),
            ..preview.clone()
        },
        Preview {
            identity: StoreIdentity {
                fixture: "f".repeat(64),
                ..preview.identity.clone()
            },
            ..preview.clone()
        },
        Preview {
            overlay_revision: 1,
            ..preview.clone()
        },
        Preview {
            production_apply_available: true,
            ..preview.clone()
        },
    ] {
        assert!(f.apply(&plan, &changed, &consent, Fault::None).is_err());
        assert_eq!(logical_state(&f.db), original_state);
    }
    let wrong_plan = Plan {
        operation: "other-op".into(),
        ..plan.clone()
    };
    assert!(f
        .apply(&wrong_plan, &preview, &consent, Fault::None)
        .is_err());
    let other_authority = FixtureAuthority::new().unwrap().approve(&preview).unwrap();
    assert!(f
        .apply(&plan, &preview, &other_authority, Fault::None)
        .is_err());
    let mut expired = f.authority.approve(&preview).unwrap();
    expired.expires = std::time::Instant::now();
    assert!(f.apply(&plan, &preview, &expired, Fault::None).is_err());
    let mut expired_wall = f.authority.approve(&preview).unwrap();
    expired_wall.audit.expires_unix = unix_now().unwrap();
    assert!(f
        .apply(&plan, &preview, &expired_wall, Fault::None)
        .is_err());
    let other = managed_fixture();
    assert!(other.apply(&plan, &preview, &consent, Fault::None).is_err());
    assert_eq!(logical_state(&f.db), original_state);
    // Every interrupted stage before commit preserves full key/value state
    // and does not consume the exact consent.
    for stage in [
        Stage::Object,
        Stage::Catalog,
        Stage::Receipt,
        Stage::Pointer,
    ] {
        assert!(f
            .apply(&plan, &preview, &consent, Fault::Abort(stage))
            .is_err());
        assert_eq!(logical_state(&f.db), original_state);
    }
    let receipt = committed(f.apply(&plan, &preview, &consent, Fault::None).unwrap());
    assert_eq!(receipt.after.generation, 1);
    assert_eq!(receipt.consent.as_ref(), Some(&consent.audit));
    let changed = logical_state(&f.db);
    assert!(changed.contains_key(&consent_key(&consent.audit.nonce)));
    let tx = f.db.begin_read().unwrap();
    let table = tx.open_table(STORE).unwrap();
    let consumed: ConsentRecord = get(&table, &consent_key(&consent.audit.nonce)).unwrap();
    assert_eq!(consumed.audit, consent.audit);
    assert_eq!(consumed.preview, preview);
    drop(table);
    drop(tx);
    assert_eq!(snapshot(&f.db).1.pages["102"], original.1.pages["102"]);
    assert_eq!(
        f.apply(&plan, &preview, &consent, Fault::None).unwrap(),
        Outcome::AlreadyCommitted(receipt.clone())
    );
    assert_eq!(logical_state(&f.db), changed);
    let other_consent = f.authority.approve(&preview).unwrap();
    assert!(
        f.apply(&plan, &preview, &other_consent, Fault::None)
            .is_err(),
        "different grant cannot replay historical receipt"
    );
    let rollback = candidate_plan(
        &f,
        "rollback-a",
        "101",
        Change::Rollback {
            historical: original.0.clone(),
        },
    );
    let rollback_preview = f.preview(&rollback).unwrap();
    assert_eq!(rollback_preview.kind, "rollback");
    assert_eq!(
        rollback_preview.target_object,
        original.1.pages["101"].object
    );
    assert_eq!(rollback_preview.target_version, 1);
    assert!(f
        .apply(&rollback, &rollback_preview, &consent, Fault::None)
        .is_err());
    let rollback_consent = f.authority.approve(&rollback_preview).unwrap();
    let second = committed(
        f.apply(&rollback, &rollback_preview, &rollback_consent, Fault::None)
            .unwrap(),
    );
    assert_eq!(second.after.generation, 2);
    assert_eq!(snapshot(&f.db).1.pages["101"], original.1.pages["101"]);
    let after = logical_state(&f.db);
    assert_eq!(
        f.apply(&plan, &preview, &consent, Fault::None).unwrap(),
        Outcome::AlreadyCommitted(receipt)
    );
    assert_eq!(
        logical_state(&f.db),
        after,
        "old consent replay never reverses rollback"
    );
}

#[test]
fn candidate_reopen_after_lost_reply_checks_exact_receipt_and_consumption() {
    let f = managed_fixture();
    let plan = candidate_refresh(&f, "lost-reply", 2);
    let preview = f.preview(&plan).unwrap();
    let consent = f.authority.approve(&preview).unwrap();
    assert!(f
        .apply(&plan, &preview, &consent, Fault::Abort(Stage::Committed))
        .is_err());
    let after = logical_state(&f.db);
    let ManagedCandidate {
        db,
        root,
        authority,
    } = f;
    drop(db);
    // Same disposable owned handle; no caller path, no automatic migration.
    let db = Database::builder()
        .create_file(root.database_handle().unwrap())
        .unwrap();
    let f = ManagedCandidate {
        db,
        root,
        authority,
    };
    assert_eq!(logical_state(&f.db), after);
    let replay = f.apply(&plan, &preview, &consent, Fault::None).unwrap();
    assert!(matches!(replay, Outcome::AlreadyCommitted(_)));
    assert_eq!(logical_state(&f.db), after);
    // Contradict displayed version while making the stored preview/audit
    // digest self-consistent. It must still disagree with the immutable object.
    let tx = f.db.begin_write().unwrap();
    {
        let mut table = tx.open_table(STORE).unwrap();
        let key = consent_key(&consent.audit.nonce);
        let mut record: ConsentRecord = get(&table, &key).unwrap();
        record.preview.target_version = 99;
        record.audit.preview_digest = record.preview.digest().unwrap();
        let mut receipt: Receipt = get(&table, &key_for_receipt(&plan.operation)).unwrap();
        receipt.consent = Some(record.audit.clone());
        put(&mut table, &key, &record).unwrap();
        put(&mut table, &key_for_receipt(&plan.operation), &receipt).unwrap();
    }
    tx.commit().unwrap();
    let corrupt = logical_state(&f.db);
    let tx = f.db.begin_read().unwrap();
    let table = tx.open_table(STORE).unwrap();
    assert!(active(&table).is_err());
    drop(table);
    drop(tx);
    assert!(f.apply(&plan, &preview, &consent, Fault::None).is_err());
    assert_eq!(logical_state(&f.db), corrupt);
    // Removing consumed consent is also not implicit repair/retry.
    let tx = f.db.begin_write().unwrap();
    {
        let mut table = tx.open_table(STORE).unwrap();
        table
            .remove(consent_key(&consent.audit.nonce).as_str())
            .unwrap();
    }
    tx.commit().unwrap();
    let corrupt = logical_state(&f.db);
    assert!(f.apply(&plan, &preview, &consent, Fault::None).is_err());
    assert_eq!(logical_state(&f.db), corrupt);
}

#[test]
fn candidate_stale_dirty_overlay_and_competing_consent_never_clobber() {
    let f = managed_fixture();
    let p1 = candidate_refresh(&f, "contender-a", 2);
    let p2 = candidate_refresh(&f, "contender-b", 3);
    let v1 = f.preview(&p1).unwrap();
    let v2 = f.preview(&p2).unwrap();
    let c1 = f.authority.approve(&v1).unwrap();
    let c2 = f.authority.approve(&v2).unwrap();
    let (r1, r2) = std::thread::scope(|s| {
        let a = s.spawn(|| f.apply(&p1, &v1, &c1, Fault::None));
        let b = s.spawn(|| f.apply(&p2, &v2, &c2, Fault::None));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(r1.is_ok(), r2.is_ok());
    assert_eq!(snapshot(&f.db).0.generation, 1);
    let after = logical_state(&f.db);
    let (loser, preview, consent) = if r1.is_ok() {
        (&p2, &v2, &c2)
    } else {
        (&p1, &v1, &c1)
    };
    assert!(f.apply(loser, preview, consent, Fault::None).is_err());
    assert_eq!(logical_state(&f.db), after);

    // Fixture setup only: model an existing dirty or active identical-byte
    // overlay before opening any real writer. Candidate has no Edit route.
    for active_checkout in [false, true] {
        let f = managed_fixture();
        let plan = candidate_refresh(&f, "blocked", 2);
        let tx = f.db.begin_write().unwrap();
        {
            let mut table = tx.open_table(STORE).unwrap();
            let (_, mut catalog) = active(&table).unwrap();
            let e = catalog.pages.get_mut("101").unwrap();
            let current = load_bundle(&table, &e.object).unwrap();
            let bytes = if active_checkout {
                current.files["page.md"].clone()
            } else {
                b"local edit".to_vec()
            };
            e.overlay_revision = 1;
            e.overlay = Some(Overlay {
                base: e.object.clone(),
                revision: 1,
                hash: sha(&bytes),
                bytes,
                checkout_active: active_checkout,
            });
            put(&mut table, &key_for_catalog(0), &catalog).unwrap();
            put(&mut table, "active", &catalog.head().unwrap()).unwrap();
        }
        tx.commit().unwrap();
        let stable = logical_state(&f.db);
        assert!(f.preview(&plan).is_err());
        let current_plan = candidate_refresh(&f, "blocked-current", 2);
        assert!(
            f.preview(&current_plan).is_err(),
            "dirty or active same-byte checkout must block"
        );
        assert_eq!(logical_state(&f.db), stable);
    }
}

#[test]
fn candidate_rejects_hardlinked_db_and_root_alias_before_any_write() {
    let f = managed_fixture();
    let plan = candidate_refresh(&f, "blocked-path", 2);
    let p = f.preview(&plan).unwrap();
    let c = f.authority.approve(&p).unwrap();
    let before = logical_state(&f.db);
    // New link is inside the dedicated synthetic directory.
    let db = f.root.path().join("candidate.redb");
    let alias = f.root.path().join("alias.redb");
    std::fs::hard_link(&db, &alias).unwrap();
    assert!(f.preview(&plan).is_err());
    assert!(f.apply(&plan, &p, &c, Fault::None).is_err());
    assert_eq!(logical_state(&f.db), before);
    std::fs::remove_file(alias).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let alias = f.root.path().join("alias-root");
        symlink(f.root.path(), &alias).unwrap();
        assert!(fixture_root::test_directory_rejected(&alias));
        std::fs::remove_file(alias).unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(f.apply(&plan, &p, &c, Fault::None).is_err());
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
        // File path replacement cannot redirect redb to another object:
        // held handle still contains original logical state, named identity differs.
        let displaced = f.root.path().join("displaced-fixture.redb");
        std::fs::rename(&db, &displaced).unwrap();
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&db)
            .unwrap();
        assert!(f.preview(&plan).is_err());
        assert!(f.apply(&plan, &p, &c, Fault::None).is_err());
        assert_eq!(logical_state(&f.db), before);
        assert_eq!(std::fs::metadata(&db).unwrap().len(), 0);
        std::fs::remove_file(&db).unwrap();
        std::fs::rename(displaced, &db).unwrap();
        std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(f.apply(&plan, &p, &c, Fault::None).is_err());
        std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        // Root name replacement (even same private mode) does not match
        // the held directory identity and cannot redirect the database.
        let displaced_root = f
            .root
            .path()
            .parent()
            .unwrap()
            .join("displaced-fixture-root");
        std::fs::rename(f.root.path(), &displaced_root).unwrap();
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(f.root.path())
            .unwrap();
        assert!(f.preview(&plan).is_err());
        assert!(f.apply(&plan, &p, &c, Fault::None).is_err());
        assert_eq!(logical_state(&f.db), before);
        assert!(!f.root.path().join("candidate.redb").exists());
        std::fs::remove_dir(f.root.path()).unwrap();
        std::fs::rename(displaced_root, f.root.path()).unwrap();
    }
    #[cfg(windows)]
    {
        let alias = f.root.path().join("alias-root");
        let ordinary = |path: &Path| {
            path.to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_owned()
        };
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(ordinary(&alias))
            .arg(ordinary(f.root.path()))
            .output()
            .unwrap();
        assert!(output.status.success(), "fixture junction setup failed");
        assert!(fixture_root::test_directory_rejected(&alias));
        std::fs::remove_dir(alias).unwrap();
        fixture_root::test_permissive_acl_rejected(f.root.path()).unwrap();
    }
    assert_eq!(logical_state(&f.db), before);
    assert!(f.preview(&plan).is_ok());
}
