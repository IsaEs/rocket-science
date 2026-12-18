use ted::compare::git::{self, Choice, GitAction, Side};

fn sh(dir: &std::path::Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

#[tokio::test]
async fn stash_apply_conflict_and_resolve() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    sh(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("application.yml"), "a: 1\nb: 2\n").unwrap();
    sh(root, &["add", "."]);
    sh(root, &["commit", "-q", "-m", "base"]);

    // Local edit -> stash -> the same line changes upstream -> pop conflicts.
    std::fs::write(root.join("application.yml"), "a: 1\nb: mine\n").unwrap();
    std::fs::write(root.join("extra.yml"), "x: 1\n").unwrap();
    let preview = git::preview(
        root,
        &GitAction::Stash {
            message: "wip".into(),
            files: vec![],
        },
    )
    .await
    .unwrap();
    assert_eq!(preview["files"].as_array().unwrap().len(), 2);
    git::run(
        root,
        &GitAction::Stash {
            message: "wip".into(),
            files: vec![],
        },
    )
    .await
    .unwrap();
    let st = git::state(root).await.unwrap();
    assert!(st.changes.is_empty());
    assert_eq!(st.stashes.len(), 1);
    assert!(st.stashes[0].message.contains("wip"));

    std::fs::write(root.join("application.yml"), "a: 1\nb: theirs\n").unwrap();
    sh(root, &["commit", "-qam", "upstream"]);
    let p = git::preview(
        root,
        &GitAction::StashApply {
            index: 0,
            pop: true,
        },
    )
    .await
    .unwrap();
    assert!(
        p["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "application.yml")
    );

    let msg = git::run(
        root,
        &GitAction::StashApply {
            index: 0,
            pop: true,
        },
    )
    .await
    .unwrap();
    assert!(msg.contains("conflict"), "{msg}");
    let st = git::state(root).await.unwrap();
    assert_eq!(st.conflict_files, vec!["application.yml"]);
    assert_eq!(st.stashes.len(), 1, "a conflicting pop keeps the stash");
    // Stashing is refused while conflicts are open.
    assert!(
        git::run(
            root,
            &GitAction::Stash {
                message: String::new(),
                files: vec![]
            }
        )
        .await
        .is_err()
    );

    let text = git::conflict_text(root, "application.yml").await.unwrap();
    let segments = git::parse_conflicts(&text).unwrap();
    assert!(
        segments
            .iter()
            .any(|s| matches!(s, git::Segment::Conflict { .. }))
    );
    // Wrong number of choices is refused, nothing is written.
    assert!(
        git::run(
            root,
            &GitAction::ResolveBlocks {
                file: "application.yml".into(),
                choices: vec![]
            }
        )
        .await
        .is_err()
    );
    git::run(
        root,
        &GitAction::ResolveBlocks {
            file: "application.yml".into(),
            choices: vec![Choice::Both],
        },
    )
    .await
    .unwrap();
    assert!(!git::state(root).await.unwrap().conflicts);
    let text = std::fs::read_to_string(root.join("application.yml")).unwrap();
    assert!(
        text.contains("b: theirs") && text.contains("b: mine"),
        "{text}"
    );

    git::run(root, &GitAction::StashDrop { index: 0 })
        .await
        .unwrap();
    assert!(git::state(root).await.unwrap().stashes.is_empty());
    // Paths outside the conflict list are refused.
    assert!(
        git::run(
            root,
            &GitAction::ResolveFile {
                file: "../x".into(),
                take: Side::Ours
            }
        )
        .await
        .is_err()
    );
}
