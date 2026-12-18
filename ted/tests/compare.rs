use ted::compare::{
    Cache, CompareConfig, Comparison, Environment, FileKind, RepoKind, Service, api,
    store::{Exclusion, Ignore, PatternKind, Store},
};

fn setup() -> (tempfile::TempDir, CompareConfig) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for env in ["dev", "prod"] {
        std::fs::create_dir_all(root.join(env).join("svc")).unwrap();
    }
    std::fs::write(
        root.join("dev/svc/application.yml"),
        "# dev\na:\n  url: dev-url   # note\n  token: abc\nimage:\n  tag: 2\nonly-dev: 1\n",
    )
    .unwrap();
    std::fs::write(
        root.join("prod/svc/application.yml"),
        "a:\n  url: prod-url\n  token: xyz\nimage:\n  tag: 1\n",
    )
    .unwrap();
    let env = |id: &str, live| Environment {
        id: id.into(),
        label: id.to_uppercase(),
        color: String::new(),
        kind: RepoKind::Config,
        live,
        git_ref: String::new(),
        application: format!("{{base}}/{id}/{{service}}/application.{{ext}}"),
        values: String::new(),
    };
    let cfg = CompareConfig {
        roots: [("base".to_string(), root.to_path_buf())].into(),
        environments: vec![env("dev", false), env("prod", true)],
        comparisons: vec![Comparison {
            left: "dev".into(),
            right: "prod".into(),
            file: FileKind::Application,
        }],
        services: vec![Service {
            id: "svc".into(),
            label: String::new(),
            vars: Default::default(),
            enabled: true,
            repository: String::new(),
            paths: Default::default(),
        }],
        ..CompareConfig::default()
    };
    cfg.validate().unwrap();
    (dir, cfg)
}

#[test]
fn overview_diff_apply_and_undo() {
    let (dir, cfg) = setup();
    let cache = Cache::default();
    let store = Store::new(&dir.path().join("state"));
    let exclusions = store
        .save_exclusions(vec![Exclusion {
            id: String::new(),
            pattern: "image.*".into(),
            kind: PatternKind::Glob,
            service: "*".into(),
            comparison: "*".into(),
            ignore: Ignore::All,
            note: String::new(),
            enabled: true,
        }])
        .unwrap();

    let o = api::overview(&cfg, &cache, &exclusions).unwrap();
    let cell = &o.cells["svc"]["dev-prod"];
    assert_eq!(
        (
            cell.summary.changed,
            cell.summary.removed,
            cell.summary.excluded
        ),
        (2, 1, 1)
    );
    assert!(o.comparisons[0].live);

    let d = api::diff_view(&cfg, &cache, &exclusions, "svc", "dev-prod").unwrap();
    let token = d.rows.iter().find(|r| r.key == "a.token").unwrap();
    assert!(token.secret);
    assert_eq!(token.left.as_ref().unwrap().value, ted::compare::MASK);
    assert!(d.right.lines.iter().any(|l| l.contains(ted::compare::MASK)));
    assert!(
        !d.right.lines.iter().any(|l| l.contains("xyz")),
        "secret never in lines"
    );

    let prod = dir.path().join("prod/svc/application.yml");
    let entry = api::apply(
        &cfg,
        &cache,
        &store,
        &api::ApplyRequest {
            service: "svc".into(),
            comparison: "dev-prod".into(),
            to: "right".into(),
            keys: vec!["a.token".into(), "only-dev".into(), "a.url".into()],
            overrides: [("a.url".to_string(), "edited-url".to_string())].into(),
            allow_delete: false,
        },
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&prod).unwrap(),
        "a:\n  url: edited-url\n  token: abc\nimage:\n  tag: 1\nonly-dev: 1\n"
    );
    assert!(entry.keys.iter().any(|k| k.key == "a.url" && k.edited));

    let masked = api::apply(
        &cfg,
        &cache,
        &store,
        &api::ApplyRequest {
            service: "svc".into(),
            comparison: "dev-prod".into(),
            to: "right".into(),
            keys: vec!["a.token".into()],
            overrides: [("a.token".to_string(), ted::compare::MASK.to_string())].into(),
            allow_delete: false,
        },
    );
    assert!(masked.is_err(), "masked placeholder is never written");

    store.undo(&entry.id).unwrap();
    assert_eq!(
        std::fs::read_to_string(&prod).unwrap(),
        "a:\n  url: prod-url\n  token: xyz\nimage:\n  tag: 1\n"
    );
    let unknown = api::ApplyRequest {
        service: "svc".into(),
        comparison: "dev-prod".into(),
        to: "right".into(),
        keys: vec!["nope".into()],
        overrides: Default::default(),
        allow_delete: false,
    };
    assert!(api::apply(&cfg, &cache, &store, &unknown).is_err());
}

fn request(keys: &[&str], allow_delete: bool) -> api::ApplyRequest {
    api::ApplyRequest {
        service: "svc".into(),
        comparison: "dev-prod".into(),
        to: "left".into(),
        keys: keys.iter().map(|k| k.to_string()).collect(),
        overrides: Default::default(),
        allow_delete,
    }
}

#[test]
fn deletes_need_consent_and_restore_works() {
    let (dir, cfg) = setup();
    let cache = Cache::default();
    let store = Store::new(&dir.path().join("state"));
    let dev = dir.path().join("dev/svc/application.yml");
    let before = std::fs::read_to_string(&dev).unwrap();

    // `only-dev` is missing on the right, so copying right -> left deletes it.
    let preview = api::preview(&cfg, &cache, &request(&["only-dev", "a.url"], false)).unwrap();
    assert_eq!(preview.deletes, vec!["only-dev".to_string()]);
    assert!(preview.backup && !preview.created);
    assert_eq!(
        std::fs::read_to_string(&dev).unwrap(),
        before,
        "preview writes nothing"
    );

    let refused = api::apply(
        &cfg,
        &cache,
        &store,
        &request(&["only-dev", "a.url"], false),
    );
    assert!(refused.unwrap_err().to_string().contains("only-dev"));
    assert_eq!(std::fs::read_to_string(&dev).unwrap(), before);
    assert!(store.history().unwrap().is_empty());

    // Backup is taken even when the config turns it off.
    let mut no_backup = cfg.clone();
    no_backup.backup = false;
    let entry = api::apply(&no_backup, &cache, &store, &request(&["only-dev"], true)).unwrap();
    let backup = entry.backup.clone().expect("always backed up");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), before);
    assert!(!std::fs::read_to_string(&dev).unwrap().contains("only-dev"));

    store.undo(&entry.id).unwrap();
    assert_eq!(
        std::fs::read_to_string(&dev).unwrap(),
        before,
        "restored byte for byte"
    );
}

#[test]
fn missing_files_are_never_equal() {
    let (dir, mut cfg) = setup();
    cfg.services.push(Service {
        id: "ghost".into(),
        label: String::new(),
        vars: Default::default(),
        enabled: true,
        repository: String::new(),
        paths: Default::default(),
    });
    std::fs::create_dir_all(dir.path().join("dev/half")).unwrap();
    std::fs::write(dir.path().join("dev/half/application.yml"), "").unwrap();
    cfg.services.push(Service {
        id: "half".into(),
        label: String::new(),
        vars: Default::default(),
        enabled: true,
        repository: String::new(),
        paths: Default::default(),
    });
    let cache = Cache::default();
    let o = api::overview(&cfg, &cache, &[]).unwrap();
    let ghost = &o.cells["ghost"]["dev-prod"];
    assert_eq!(ghost.state, api::CellState::MissingBoth);
    assert!(!ghost.complete);
    let half = &o.cells["half"]["dev-prod"];
    assert_eq!(half.summary.total, 0, "empty file vs missing file: no rows");
    assert_eq!(half.state, api::CellState::MissingRight);
    assert!(!half.complete);
    let svc = &o.cells["svc"]["dev-prod"];
    assert_eq!(svc.state, api::CellState::Different);
    assert!(svc.complete);
    let d = api::diff_view(&cfg, &cache, &[], "half", "dev-prod").unwrap();
    assert_eq!(d.state, api::CellState::MissingRight);
}

#[test]
fn credentials_in_values_are_masked() {
    let (dir, cfg) = setup();
    std::fs::write(
        dir.path().join("dev/svc/application.yml"),
        "db:\n  url: jdbc:postgresql://app:s3cret@db/x\n  opts: ssl=true;password=hunter2\n  plain: https://example.org/x\n",
    )
    .unwrap();
    let cache = Cache::default();
    let d = api::diff_view(&cfg, &cache, &[], "svc", "dev-prod").unwrap();
    for key in ["db.url", "db.opts"] {
        let row = d.rows.iter().find(|r| r.key == key).unwrap();
        assert!(row.secret, "{key}");
        assert_eq!(row.left.as_ref().unwrap().value, ted::compare::MASK);
    }
    let plain = d.rows.iter().find(|r| r.key == "db.plain").unwrap();
    assert!(!plain.secret);
    let text = d.left.lines.join("\n");
    assert!(
        !text.contains("s3cret") && !text.contains("hunter2"),
        "{text}"
    );
}

#[test]
fn imports_legacy_exclusions() {
    let (dir, mut cfg) = setup();
    cfg.environments.push(Environment {
        id: "repo".into(),
        label: String::new(),
        color: String::new(),
        kind: RepoKind::Code,
        live: false,
        git_ref: String::new(),
        application: "{base}/repo/{service}/application.{ext}".into(),
        values: String::new(),
    });
    cfg.comparisons.push(Comparison {
        left: "repo".into(),
        right: "dev".into(),
        file: FileKind::Application,
    });
    let legacy = r#"{
      "comparisons": [
        {"id": "repo-dev", "left": "repo", "right": "dev", "enabled": true, "fileType": "application"},
        {"id": "custom-name", "left": "dev", "right": "prod", "enabled": true},
        {"id": "gone", "left": "dev", "right": "uat", "enabled": true}
      ],
      "exclusions": [
        {"id": "ex-1", "pattern": "image.tag", "type": "key", "ignore": "value", "service": "svc", "comparison": "custom-name", "note": "n", "enabled": true},
        {"id": "ex-2", "pattern": "**.version", "type": "key", "ignore": "all", "service": "*", "comparison": "*", "note": "", "enabled": false},
        {"id": "ex-3", "pattern": "a", "type": "key", "ignore": "all", "service": "svc", "comparison": "gone", "note": "", "enabled": true},
        {"id": "ex-4", "pattern": "(?<=x)y", "type": "regex", "ignore": "all", "service": "*", "comparison": "repo-dev", "note": "", "enabled": true},
        {"id": "ex-5", "pattern": "url: .*local", "type": "regex", "ignore": "all", "service": "other", "comparison": "repo-dev", "note": "", "enabled": true}
      ]
    }"#;
    let store = Store::new(&dir.path().join("state"));
    let (list, report) =
        ted::compare::import::legacy_exclusions(&cfg, &store.exclusions().unwrap(), legacy)
            .unwrap();
    assert_eq!((report.found, report.enabled), (5, 4));
    assert_eq!(report.imported, 3);
    assert_eq!(report.skipped.len(), 2, "{:?}", report.skipped);
    assert_eq!(report.comparison_map["custom-name"], "dev-prod");
    assert_eq!(report.unknown_services, vec!["other".to_string()]);
    assert_eq!(report.regex_rules, 1);
    let ex1 = list.iter().find(|e| e.id == "ex-1").unwrap();
    assert_eq!(
        (ex1.comparison.as_str(), ex1.ignore),
        ("dev-prod", Ignore::Value)
    );
    assert!(!list.iter().find(|e| e.id == "ex-2").unwrap().enabled);

    let saved = store.save_exclusions(list).unwrap();
    let (again, report) = ted::compare::import::legacy_exclusions(&cfg, &saved, legacy).unwrap();
    assert_eq!((report.imported, report.duplicates), (0, 3));
    assert_eq!(again.len(), saved.len());

    // The imported value-only rule hides the image.tag change.
    let cache = Cache::default();
    let o = api::overview(&cfg, &cache, &saved).unwrap();
    assert_eq!(o.cells["svc"]["dev-prod"].summary.excluded, 1);
}

#[test]
fn rejects_bad_config() {
    let (_dir, mut cfg) = setup();
    cfg.comparisons.push(Comparison {
        left: "dev".into(),
        right: "nope".into(),
        file: FileKind::Application,
    });
    assert!(cfg.validate().is_err());
    let (_dir, mut cfg) = setup();
    cfg.comparisons[0].file = FileKind::Values;
    assert!(cfg.validate().is_err(), "values needs values templates");
}

#[tokio::test]
async fn git_actions_refuse_unsafe_states_and_commit_only_selected_files() {
    use ted::compare::git::{GitAction, run, state};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.yml"), "a: 1\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    // Local commits need an identity; set it in the repo config.
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);

    std::fs::write(root.join("a.yml"), "a: 2\n").unwrap();
    std::fs::write(root.join("b.yml"), "b: 1\n").unwrap();
    let s = state(root).await.unwrap();
    assert_eq!(s.branch.as_deref(), Some("main"));
    assert_eq!(s.changes.len(), 2);

    assert!(
        run(
            root,
            &GitAction::Checkout {
                branch: "main".into()
            }
        )
        .await
        .is_err(),
        "dirty repo"
    );
    assert!(
        run(
            root,
            &GitAction::Branch {
                branch: "bad..name".into()
            }
        )
        .await
        .is_err()
    );
    assert!(
        run(
            root,
            &GitAction::Branch {
                branch: "main".into()
            }
        )
        .await
        .is_err(),
        "exists"
    );
    run(
        root,
        &GitAction::Branch {
            branch: "feature/x".into(),
        },
    )
    .await
    .unwrap();
    assert!(
        run(
            root,
            &GitAction::Commit {
                files: vec!["../etc".into()],
                message: "m".into()
            }
        )
        .await
        .is_err()
    );
    run(
        root,
        &GitAction::Commit {
            files: vec!["a.yml".into()],
            message: "config".into(),
        },
    )
    .await
    .unwrap();
    let s = state(root).await.unwrap();
    assert_eq!(s.branch.as_deref(), Some("feature/x"));
    assert_eq!(s.changes, vec![("??".to_string(), "b.yml".to_string())]);
}

#[test]
fn writes_to_one_file_are_undone_newest_first() {
    let (dir, cfg) = setup();
    let cache = Cache::default();
    let store = Store::new(&dir.path().join("state"));
    let dev = dir.path().join("dev/svc/application.yml");
    let before = std::fs::read_to_string(&dev).unwrap();
    let first = api::apply(&cfg, &cache, &store, &request(&["a.url"], false)).unwrap();
    let after_first = std::fs::read_to_string(&dev).unwrap();
    let second = api::apply(&cfg, &cache, &store, &request(&["image.tag"], false)).unwrap();

    let blocked = store.undo(&first.id).unwrap_err().to_string();
    assert!(blocked.contains("daha yeni bir işlem"), "{blocked}");
    store.undo(&second.id).unwrap();
    assert_eq!(std::fs::read_to_string(&dev).unwrap(), after_first);
    store.undo(&first.id).unwrap();
    assert_eq!(std::fs::read_to_string(&dev).unwrap(), before);

    // Edited outside ted: a different, accurate message.
    let third = api::apply(&cfg, &cache, &store, &request(&["a.url"], false)).unwrap();
    std::fs::write(&dev, "changed: 1\n").unwrap();
    let outside = store.undo(&third.id).unwrap_err().to_string();
    assert!(outside.contains("ted dışında"), "{outside}");
}
