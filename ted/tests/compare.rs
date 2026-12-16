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
    };
    assert!(api::apply(&cfg, &cache, &store, &unknown).is_err());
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
