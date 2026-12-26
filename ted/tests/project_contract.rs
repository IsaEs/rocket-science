//! First explicit operation manifest: fail if actual CLI or MCP project
//! capabilities drift. HTTP action semantics are exercised in project_http.rs.
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn manifest_matches_actual_project_cli_mcp_capabilities() {
    let manifest: Value =
        serde_json::from_str(include_str!("../docs/contracts/project-operations.json")).unwrap();
    let ops = manifest["operations"].as_array().unwrap();
    assert_eq!(ops.len(), 11);
    let mut ids = BTreeSet::new();
    let mut actions = BTreeSet::new();
    let mut expected_cli = BTreeSet::new();
    let mut expected_mcp = BTreeSet::new();
    for op in ops {
        assert!(ids.insert(op["id"].as_str().unwrap()));
        assert!(actions.insert(op["http_action"].as_str().unwrap()));
        if op["effect"] == "native_presentation" {
            assert!(op["cli"].is_null() && op["mcp"].is_null());
            assert!(!op["exception"].as_str().unwrap().is_empty());
            continue;
        }
        assert!(expected_cli.insert(op["cli"].as_str().unwrap().to_owned()));
        assert!(expected_mcp.insert(op["mcp"].as_str().unwrap().to_owned()));
    }

    let help = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["project", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    let commands = text
        .split("Commands:\n")
        .nth(1)
        .unwrap()
        .split("\n\n")
        .next()
        .unwrap();
    let cli: BTreeSet<String> = commands
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_owned)
        .collect();
    assert_eq!(cli, expected_cli);
    let save_help = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["project", "save", "--help"])
        .output()
        .unwrap();
    assert!(save_help.status.success());
    let save_help = String::from_utf8(save_help.stdout).unwrap();
    assert!(save_help.contains("--expected-revision") && save_help.contains("--approve"));

    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("ted.toml");
    std::fs::write(&config, "version=1\n[radar]\nexecutable='unavailable-radar-fixture'\n[workflows]\ndirectory='workflows'\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["mcp", "--config"])
        .arg(&config)
        .arg("--cwd")
        .arg(tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let tools = result["result"]["tools"].as_array().unwrap();
    let actual: BTreeSet<_> = tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|name| name.starts_with("ted_project_"))
        .map(str::to_owned)
        .collect();
    assert_eq!(actual, expected_mcp);
    for tool in tools
        .iter()
        .filter(|t| t["name"].as_str().unwrap().starts_with("ted_project_"))
    {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            name != "ted_project_save"
        );
        if name == "ted_project_save" {
            let fields = tool["inputSchema"]["required"].as_array().unwrap();
            assert!(
                fields.contains(&json!("confirmed"))
                    && fields.contains(&json!("expected_revision"))
            );
        }
    }
}
