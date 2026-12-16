use std::{path::Path, process::Command};
use ted::{
    config::RadarConfig,
    git_diff::{committed_diff, worktree_diff},
    radar_bridge::RadarBridge,
    release_inventory::Inventory,
    workflow::Workflow,
};
use tempfile::TempDir;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repo.join("missing-gitconfig"))
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn release_inventory_reports_local_refs_missing_and_errors() {
    let (dir, _, _, head) = fixture();
    let repo = toml::Value::String(dir.path().to_string_lossy().into_owned());
    let missing_repo =
        toml::Value::String(dir.path().join("missing").to_string_lossy().into_owned());
    let text = format!(
        r#"
version = 1
[[services]]
id = "available"
repo = {repo}
source_ref = "refs/heads/feature"
target_ref = "refs/heads/feature"
expected_source_commit = "{head}"
release = "example"
test_evidence = "reported only"
[[services]]
id = "missing-ref"
repo = {repo}
source_ref = "refs/heads/feature"
target_ref = "refs/heads/not-present"
[[services]]
id = "missing-repo"
repo = {missing_repo}
source_ref = "refs/heads/feature"
target_ref = "refs/heads/feature"
"#
    );
    let inventory = Inventory::parse(&text).unwrap();
    let result = serde_json::to_value(inventory.inspect(dir.path()).await.unwrap()).unwrap();
    assert_eq!(result["refs_complete"], false);
    assert_eq!(result["readiness"], "not_assessed");
    assert_eq!(result["source"], "local_git_refs");
    assert_eq!(result["services"][0]["source"]["status"], "ok");
    assert_eq!(result["services"][0]["source"]["commit"], head);
    assert_eq!(
        result["services"][0]["provided"]["test_evidence"],
        "reported only"
    );
    assert_eq!(result["services"][1]["target"]["status"], "missing");
    assert_eq!(result["services"][2]["source"]["status"], "error");
    assert_eq!(result["services"][2]["worktree"]["status"], "error");
    assert!(result["services"][2]["source"]["error"].is_string());

    let input = dir.path().join("inventory.toml");
    std::fs::write(&input, text).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["release", "inventory", "--input"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["services"][1]["target"]["status"], "missing");
}

#[tokio::test]
async fn release_inventory_reports_stale_commit_and_rejects_nested_worktree_path() {
    let (dir, _, _, head) = fixture();
    let repo = toml::Value::String(dir.path().to_string_lossy().into_owned());
    std::fs::create_dir(dir.path().join("nested")).unwrap();
    let nested = toml::Value::String(dir.path().join("nested").to_string_lossy().into_owned());
    let text = format!(
        r#"
version = 1
[[services]]
id = "stale"
repo = {repo}
source_ref = "refs/heads/feature"
target_ref = "refs/heads/feature"
expected_source_commit = "{}"
[[services]]
id = "nested"
repo = {nested}
source_ref = "refs/heads/feature"
target_ref = "refs/heads/feature"
"#,
        "0".repeat(40)
    );
    let inventory = Inventory::parse(&text).unwrap();
    let result = serde_json::to_value(inventory.inspect(dir.path()).await.unwrap()).unwrap();
    assert_eq!(result["services"][0]["source"]["status"], "error");
    assert_eq!(result["services"][0]["source"]["commit"], head);
    assert_eq!(result["services"][1]["source"]["status"], "error");
}

#[test]
fn release_inventory_cli_succeeds_without_changing_repo() {
    let (dir, _, _, head) = fixture();
    let input = dir.path().join("inventory.toml");
    std::fs::write(
        &input,
        format!(
            r#"
version = 1
[[services]]
id = "example"
repo = "."
source_ref = "refs/heads/feature"
target_ref = "refs/heads/feature"
expected_source_commit = "{head}"
"#
        ),
    )
    .unwrap();
    let before_head = git(dir.path(), &["rev-parse", "HEAD"]);
    let before_refs = git(dir.path(), &["show-ref"]);
    let before_status = git(dir.path(), &["status", "--porcelain"]);
    let before_index = std::fs::read(dir.path().join(".git/index")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["release", "inventory", "--input"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["refs_complete"], true);
    assert_eq!(json["worktrees_complete"], true);
    assert_eq!(json["services"][0]["worktree"]["status"], "ok");
    assert_eq!(json["services"][0]["worktree"]["head_commit"], before_head);
    assert_eq!(json["services"][0]["worktree"]["dirty"], true);
    assert_eq!(
        json["services"][0]["provided"]["source"],
        "user_input_unverified"
    );
    assert_eq!(json["services"][0]["source"]["commit"], head);
    assert_eq!(git(dir.path(), &["rev-parse", "HEAD"]), before_head);
    assert_eq!(git(dir.path(), &["show-ref"]), before_refs);
    assert_eq!(git(dir.path(), &["status", "--porcelain"]), before_status);
    assert_eq!(
        std::fs::read(dir.path().join(".git/index")).unwrap(),
        before_index
    );
}

#[tokio::test]
async fn release_inventory_reports_clean_and_dirty_worktrees() {
    let (dir, _, _, _) = fixture();
    let repo = toml::Value::String(dir.path().to_string_lossy().into_owned());
    let inventory = Inventory::parse(&format!(
        r#"
version = 1
[[services]]
id = "example"
repo = {repo}
source_ref = "refs/heads/feature"
target_ref = "refs/heads/feature"
"#
    ))
    .unwrap();
    let clean = serde_json::to_value(inventory.inspect(dir.path()).await.unwrap()).unwrap();
    assert_eq!(clean["services"][0]["worktree"]["dirty"], false);
    std::fs::write(dir.path().join("file.txt"), "modified\n").unwrap();
    let dirty = serde_json::to_value(inventory.inspect(dir.path()).await.unwrap()).unwrap();
    assert_eq!(dirty["services"][0]["worktree"]["dirty"], true);
}

#[tokio::test]
async fn release_inventory_does_not_confuse_ref_prefixes() {
    let (dir, _, _, _) = fixture();
    let repo = toml::Value::String(dir.path().to_string_lossy().into_owned());
    git(dir.path(), &["branch", "prefix/child"]);
    let text = format!(
        r#"
version = 1
[[services]]
id = "example"
repo = {repo}
source_ref = "refs/heads/prefix"
target_ref = "refs/heads/feature"
"#
    );
    let inventory = Inventory::parse(&text).unwrap();
    let result = serde_json::to_value(inventory.inspect(dir.path()).await.unwrap()).unwrap();
    assert_eq!(result["services"][0]["source"]["status"], "missing");
    assert_eq!(result["services"][0]["target"]["status"], "ok");
}

#[test]
fn release_inventory_rejects_ambiguous_refs_and_duplicate_ids() {
    let text = r#"
version = 1
[[services]]
id = "example"
repo = "."
source_ref = "refs/heads/source"
target_ref = "refs/heads/target"
"#;
    assert!(Inventory::parse(&text.replace("refs/heads/source", "HEAD")).is_err());
    assert!(Inventory::parse(&text.replace("refs/heads/source", "--help")).is_err());
    assert!(Inventory::parse(&format!("{text}\n[[services]]\nid = \"example\"\nrepo = \".\"\nsource_ref = \"refs/heads/a\"\ntarget_ref = \"refs/heads/b\"\n")).is_err());
}

fn fixture() -> (TempDir, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]);
    std::fs::write(repo.join("file.txt"), "common\n").unwrap();
    git(repo, &["add", "file.txt"]);
    git(repo, &["commit", "-qm", "common", "--no-gpg-sign"]);
    let common = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-qb", "feature"]);
    std::fs::write(repo.join("file.txt"), "common\nfeature\n").unwrap();
    std::fs::write(repo.join("binary.dat"), [0_u8, 1, 2, 3]).unwrap();
    git(repo, &["add", "file.txt", "binary.dat"]);
    git(repo, &["commit", "-qm", "feature", "--no-gpg-sign"]);
    let head = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "--detach", &common]);
    std::fs::write(repo.join("base.txt"), "base only\n").unwrap();
    git(repo, &["add", "base.txt"]);
    git(repo, &["commit", "-qm", "base", "--no-gpg-sign"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    (dir, common, base, head)
}

#[tokio::test]
async fn committed_diff_uses_merge_base_and_excludes_worktree_changes() {
    let (dir, common, base, head) = fixture();
    std::fs::write(dir.path().join("file.txt"), "uncommitted content\n").unwrap();
    std::fs::write(dir.path().join("untracked.txt"), "untracked\n").unwrap();
    let result = committed_diff(dir.path(), &base, &head).await.unwrap();
    assert_eq!(result.merge_base, common);
    assert!(result.patch.contains("+feature"));
    assert!(result.patch.contains("GIT binary patch"));
    assert!(!result.patch.contains("base.txt"));
    assert!(!result.patch.contains("uncommitted"));
    assert!(!result.patch.contains("untracked"));
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["diff", "--repo"])
        .arg(dir.path())
        .args(["--base", &base, "--head", &head])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["merge_base"], common);
    assert_eq!(result["head"], head);
}

#[tokio::test]
async fn rejects_abbreviated_missing_and_non_commit_objects() {
    let (dir, _, base, head) = fixture();
    assert!(committed_diff(dir.path(), "HEAD", &head).await.is_err());
    assert!(
        committed_diff(dir.path(), &"a".repeat(40), &head)
            .await
            .is_err()
    );
    let tree = git(dir.path(), &["rev-parse", "HEAD^{tree}"]);
    assert!(committed_diff(dir.path(), &base, &tree).await.is_err());
}

#[tokio::test]
async fn workflow_executes_local_git_diff_without_radar() {
    let (dir, common, base, head) = fixture();
    let config = RadarConfig {
        executable: "missing-radar".into(),
        timeout_seconds: 5,
        max_output_bytes: 1024,
        no_daemon: true,
    };
    let workflow = Workflow::parse(include_str!("../workflows/commit-diff.example.toml")).unwrap();
    let result = workflow
        .run(
            "diff",
            &serde_json::json!({"repo":dir.path(), "base":base, "head":head}),
            &RadarBridge::new(&config, dir.path()),
        )
        .await
        .unwrap();
    assert_eq!(result.steps[0].output["merge_base"], common);
    assert!(
        result.steps[0].output["patch"]
            .as_str()
            .unwrap()
            .contains("+feature")
    );
}

#[tokio::test]
async fn worktree_diff_includes_staged_and_unstaged_changes_and_lists_untracked() {
    let (dir, _, _, _) = fixture();
    let repo = dir.path();
    std::fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    git(repo, &["add", "staged.txt"]);
    std::fs::write(repo.join("file.txt"), "common\nunstaged\n").unwrap();
    std::fs::write(repo.join("z-untracked.txt"), "not included\n").unwrap();
    std::fs::create_dir(repo.join("nested")).unwrap();
    std::fs::write(repo.join("nested/a.txt"), "not included\n").unwrap();
    std::fs::create_dir(repo.join(".ted")).unwrap();
    std::fs::write(repo.join(".ted/state"), "private\n").unwrap();
    git(repo, &["add", "-f", ".ted/state"]);
    std::fs::write(repo.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(repo.join("ignored.txt"), "ignored\n").unwrap();
    let result = worktree_diff(&repo.join("nested")).await.unwrap();
    assert_eq!(result.head, git(repo, &["rev-parse", "HEAD"]));
    assert!(result.patch.contains("+staged"));
    assert!(result.patch.contains("+unstaged"));
    assert!(!result.patch.contains("not included"));
    assert_eq!(
        result.untracked,
        [".gitignore", "nested/a.txt", "z-untracked.txt"]
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["worktree-diff", "--repo"])
        .arg(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["untracked"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn worktree_diff_rejects_unmerged_index() {
    let (dir, common, _, head) = fixture();
    let repo = dir.path();
    git(repo, &["checkout", "-q", "--detach", &common]);
    std::fs::write(repo.join("file.txt"), "conflict\n").unwrap();
    git(repo, &["add", "file.txt"]);
    git(repo, &["commit", "-qm", "conflict", "--no-gpg-sign"]);
    let merge = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repo.join("missing-gitconfig"))
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["merge", "--no-edit", &head])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    assert!(
        !git(repo, &["ls-files", "--unmerged"]).is_empty(),
        "Merge did not produce conflicts: {}",
        String::from_utf8_lossy(&merge.stderr)
    );
    std::fs::create_dir(repo.join("nested")).unwrap();
    let error = worktree_diff(&repo.join("nested")).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("unmerged index entries"),
        "{error:#}"
    );
}
