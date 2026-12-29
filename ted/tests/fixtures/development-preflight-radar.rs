//! Standalone cross-platform executable: synthetic data and exact calls only.
use std::io::Write;
fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    assert!(all.iter().any(|s| s == "--json") && all.iter().any(|s| s == "--fresh"));
    let Some(j) = all.iter().position(|s| s == "jira") else {
        std::process::exit(1)
    };
    let args = &all[j + 1..];
    let mode = std::fs::read_to_string("scenario").unwrap_or_default();
    let mode = mode.trim();
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("development-calls")
        .unwrap();
    if args.first().is_some_and(|s| s == "create") {
        if !args.iter().any(|s| s == "--dry-run") {
            std::fs::write("unexpected-jira-write", "yes").unwrap();
            std::process::exit(98);
        }
        writeln!(calls, "create --dry-run").unwrap();
        let eq = |name: &str| args.iter().find_map(|s| s.strip_prefix(name)).unwrap();
        assert_eq!(eq("--project="), "DEMO");
        assert_eq!(eq("--parent="), "DEMO-1");
        assert_eq!(eq("--issue-type="), "Development Task");
        assert_eq!(eq("--summary="), "Alpha task");
        assert_eq!(
            eq("--description="),
            "Development task of DEMO-1; configured service: alpha-app."
        );
        assert_eq!(
            eq("--fields="),
            r#"{"customfield_1":{"id":"10"},"customfield_2":{"id":"20"},"customfield_3":false}"#
        );
        let option = match mode {
            "bad_option" => "invalid",
            "old_radar" => "unverified",
            _ => "verified",
        };
        let version = if mode == "old_radar" { 0 } else { 1 };
        let ok = mode != "required";
        let body = r#"{"fields":{"project":{"key":"DEMO"},"parent":{"key":"DEMO-1"},"summary":"Alpha task","description":"Development task of DEMO-1; configured service: alpha-app.","issuetype":{"name":"Development Task"},"customfield_1":{"id":"10"},"customfield_2":{"id":"20"},"customfield_3":false}}"#;
        println!(
            r#"{{"dry_run":true,"method":"POST","path":"http://127.0.0.1:1/rest/api/2/issue","body":{body},"check":{{"checked":true,"ok":{ok},"metadata_complete":true,"scope":"field_presence_only","issue_type_id":"101","issue_type_name":"Development Task","subtask":true,"missing_required":[],"unknown_fields":[],"field_names":{{"customfield_2":"Content Type"}},"value_check_version":{version},"value_checks":{{"customfield_1":{{"kind":"option","status":"verified"}},"customfield_2":{{"kind":"option","status":"{option}"}},"customfield_3":{{"kind":"boolean","status":"verified"}}}}}}}}"#
        );
        return;
    }
    if args == ["worklog-context"] {
        writeln!(calls, "worklog-context").unwrap();
        let site = if mode == "site" {
            "http://127.0.0.1:2/rest/api/2"
        } else {
            "http://127.0.0.1:1/rest/api/2"
        };
        let actor = if mode == "context_changed" && std::fs::metadata("context-seen").is_ok() {
            "changed"
        } else {
            "synthetic"
        };
        if mode == "context_changed" {
            std::fs::write("context-seen", "yes").unwrap();
        }
        if mode == "local_changed" && !std::path::Path::new("local-seen").exists() {
            // Simulate another writer while the planner is performing remote reads.
            std::fs::write("local-seen", "yes").unwrap();
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open("state/work/DEMO-1/work.json")
                .unwrap();
            f.write_all(b" ").unwrap();
        }
        println!(r#"{{"profile":"fixture","actor":"{actor}","site":"{site}"}}"#);
        return;
    }
    if args.first().is_some_and(|s| s == "view") && args.len() == 4 && args[1] == "--extra-fields" {
        let key = &args[3];
        writeln!(calls, "view {key}").unwrap();
        if key == "DEMO-1" {
            let extra = match mode {
                "duplicate_child" => r#",{"id":"102","key":"DEMO-3"}"#.to_string(),
                "duplicate_service" | "remote_unrepresented" => r#",{"id":"103","key":"DEMO-3"}"#.to_string(),
                "large_scope" => (3..=16).map(|i|format!(r#",{{"id":"{}","key":"DEMO-{i}"}}"#,100+i)).collect(),
                _ => String::new(),
            };
            let stale = if mode == "stale" {
                r#","_radar_cache":{"status":"stale"}"#
            } else {
                ""
            };
            let type_id = if mode == "wrong_parent_type_id" || mode == "parent_changed" && std::fs::metadata("parent-seen").is_ok() {
                "2"
            } else {
                "1"
            };
            if mode == "parent_changed" {
                std::fs::write("parent-seen", "yes").unwrap();
            }
            let site = if mode == "wrong_self" {
                "http://127.0.0.1:2"
            } else {
                "http://127.0.0.1:1"
            };
            println!(
                r#"{{"id":"100","key":"DEMO-1","self":"{site}/rest/api/2/issue/100","fields":{{"issuetype":{{"id":"{type_id}","name":"Story","subtask":false}},"project":{{"key":"DEMO"}},"subtasks":[{{"id":"102","key":"DEMO-2"}}{extra}]}}{stale}}}"#
            );
            return;
        }
        if let Some(i) = key.strip_prefix("DEMO-").and_then(|s| s.parse::<u32>().ok()).filter(|i| mode == "large_scope" && (3..=16).contains(i)) {
            let child_id=100+i;
            let content=200+i;
            println!(r#"{{"id":"{child_id}","key":"{key}","self":"http://127.0.0.1:1/rest/api/2/issue/{child_id}","fields":{{"issuetype":{{"id":"101","name":"Development Task","subtask":true}},"parent":{{"id":"100","key":"DEMO-1"}},"project":{{"key":"DEMO"}},"customfield_1":{{"id":"{child_id}","value":"Fixture"}},"customfield_2":{{"id":"{content}","value":"Fixture"}}}}}}"#);
            return;
        }
        if key == "DEMO-2" || key == "DEMO-3" {
            let child_id = if key == "DEMO-2" { "102" } else { "103" };
            let service = if mode == "unknown_service" {
                "999"
            } else if mode == "remote_unrepresented" && key=="DEMO-3" {
                "12"
            } else {
                "11"
            };
            let content = if mode == "wrong_content" { "999" } else if mode=="remote_unrepresented" && key=="DEMO-3" {"22"} else { "21" };
            let parent = if mode == "wrong_parent" { "999" } else { "100" };
            println!(
                r#"{{"id":"{child_id}","key":"{key}","self":"http://127.0.0.1:1/rest/api/2/issue/{child_id}","fields":{{"issuetype":{{"id":"101","name":"Development Task","subtask":true}},"parent":{{"id":"{parent}","key":"DEMO-1"}},"project":{{"key":"DEMO"}},"customfield_1":{{"id":"{service}","value":"Beta"}},"customfield_2":{{"id":"{content}","value":"Example"}}}}}}"#
            );
            return;
        }
    }
    std::process::exit(1);
}
