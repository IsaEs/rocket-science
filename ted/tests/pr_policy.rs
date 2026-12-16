use serde_json::{Value, json};
use std::process::Command;
use ted::pr_policy::{PrPolicy, PrSnapshot};

const POLICY: &str = include_str!("../examples/pr-policy.toml");
const SNAPSHOT: &str = include_str!("../examples/pr-snapshot.json");

fn evaluate(snapshot: Value) -> Value {
    let policy = PrPolicy::parse(POLICY).unwrap();
    let snapshot: PrSnapshot = serde_json::from_value(snapshot).unwrap();
    serde_json::to_value(policy.evaluate(&snapshot).unwrap()).unwrap()
}

fn snapshot() -> Value {
    serde_json::from_str(SNAPSHOT).unwrap()
}

#[test]
fn evaluates_ordered_rules_and_exact_size_limits() {
    let mut pr = snapshot();
    pr["change_stats"]["files"] = json!(3);
    pr["change_stats"]["added"] = json!(70);
    pr["change_stats"]["deleted"] = json!(30);
    let decision = evaluate(pr.clone());
    assert_eq!(decision["decision"], "auto_approve");
    assert_eq!(decision["rule"], "small-fix");
    assert_eq!(decision["source_commit"], pr["source_commit"]);
    assert_eq!(decision["target_commit"], pr["target_commit"]);

    pr["change_stats"]["files"] = json!(4);
    assert_eq!(evaluate(pr.clone())["decision"], "review");
    pr["change_stats"]["files"] = json!(3);
    pr["change_stats"]["deleted"] = json!(31);
    assert_eq!(evaluate(pr)["decision"], "review");
}

#[test]
fn missing_partial_or_binary_diff_blocks_bounded_auto_approval() {
    for stats in [
        Value::Null,
        json!({"complete": false, "has_binary": false, "files": 1, "added": 1, "deleted": 0}),
        json!({"complete": true, "has_binary": true, "files": 1, "added": 1, "deleted": 0}),
    ] {
        let mut pr = snapshot();
        pr["change_stats"] = stats;
        assert_eq!(evaluate(pr)["decision"], "blocked");
    }
}

#[test]
fn skips_ineligible_or_unmatched_pull_requests() {
    for (field, value) in [
        ("state", json!("closed")),
        ("draft", json!(true)),
        ("assigned_to_me", json!(false)),
        ("is_own", json!(true)),
        ("target_branch", json!("other/example")),
    ] {
        let mut pr = snapshot();
        pr[field] = value;
        assert_eq!(evaluate(pr)["decision"], "skip", "{field}");
    }
}

#[test]
fn rejects_invalid_policies_and_snapshots() {
    assert!(
        PrPolicy::parse(&POLICY.replace("target_pattern = '^release/.+$'", "target_pattern = '['"))
            .is_err()
    );
    assert!(
        PrPolicy::parse(&POLICY.replace("id = \"release-review\"", "id = \"small-fix\"")).is_err()
    );

    let mut pr = snapshot();
    pr["source_commit"] = json!("1234");
    let invalid_pr: PrSnapshot = serde_json::from_value(pr).unwrap();
    assert!(
        PrPolicy::parse(POLICY)
            .unwrap()
            .evaluate(&invalid_pr)
            .is_err()
    );

    let mut pr = snapshot();
    pr["change_stats"]["added"] = json!(u64::MAX);
    let invalid_pr: PrSnapshot = serde_json::from_value(pr).unwrap();
    assert!(
        PrPolicy::parse(POLICY)
            .unwrap()
            .evaluate(&invalid_pr)
            .is_err()
    );
}

#[test]
fn cli_outputs_a_local_evaluation() {
    let output = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args([
            "pr",
            "evaluate",
            "--policy",
            "examples/pr-policy.toml",
            "--snapshot",
            "examples/pr-snapshot.json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["decision"], "auto_approve");
}
