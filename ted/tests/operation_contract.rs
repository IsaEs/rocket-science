//! First bounded contract-drift gate. The existing domain JSON manifests are
//! the registry; this test consumes them, not a second table of operations.
//! Unknown/undeclared operations are outside the contract, never granted access.
//! Behavioral proof is in the named existing CLI/MCP/HTTP/UI fixtures.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contract {
    schema: String,
    schema_version: u32,
    group: String,
    http_auth: String,
    http_route: Option<String>,
    cli_family: Option<String>,
    fixture_tests: Vec<String>,
    #[serde(default)]
    ui_tests: Vec<String>,
    #[serde(default)]
    mcp_prefixes: Vec<String>,
    #[serde(default)]
    held_mcp_prefixes: Vec<String>,
    #[serde(default)]
    held_http_prefixes: Vec<String>,
    #[serde(rename = "boundary")]
    _boundary: Option<String>,
    operations: Vec<Operation>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Effect {
    Read,
    LocalWrite,
    ExternalWrite,
    ExternalDisclosure,
    ConfiguredRun,
    PreActionRecovery,
    NativePresentation,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Availability {
    Available,
    Gated,
    CliOnly,
    Held,
    NativeOnly,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    http: String,
    cli: String,
    mcp: String,
    revision: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    id: String,
    http: Option<String>,
    http_action: Option<String>,
    cli: Option<String>,
    cli_action: Option<String>,
    mcp: Option<String>,
    mcp_required: Option<Vec<String>>,
    effect: Effect,
    availability: Availability,
    confirmation: Option<Confirmation>,
    cli_confirmation: Option<String>,
    exception: Option<String>,
    #[serde(default)]
    refused_surfaces: Vec<String>,
    remote_read: Option<bool>,
    http_effect: Option<String>,
    runner_enabled: Option<bool>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Http {
    method: String,
    route: String,
    action: Option<String>,
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_.".contains(&c))
}

fn http_identity(c: &Contract, o: &Operation) -> Result<Option<Http>, String> {
    let (raw, mut action) = match (&o.http, &o.http_action) {
        (None, None) => return Ok(None),
        (Some(raw), None) => (raw.as_str(), None),
        (None, Some(action)) => (
            c.http_route
                .as_deref()
                .ok_or("http_action requires a group route")?,
            Some(action.clone()),
        ),
        _ => return Err("ambiguous http/http_action".into()),
    };
    let (method, tail) = raw.split_once(' ').ok_or("HTTP method missing")?;
    let route = tail
        .split_whitespace()
        .next()
        .ok_or("HTTP route missing")?
        .split('?')
        .next()
        .unwrap();
    if let Some((_, suffix)) = tail.split_once("{action:") {
        if action.is_some() {
            return Err("duplicate HTTP action".into());
        }
        let a = suffix.split([',', '}']).next().unwrap();
        action = Some(a.to_owned());
    }
    if !matches!(method, "GET" | "POST" | "PUT")
        || !route.starts_with("/api/")
        || !action.as_deref().is_none_or(identifier)
        || (matches!(route, "/api/project" | "/api/workspace") && action.is_none())
    {
        return Err("invalid HTTP route/action".into());
    }
    Ok(Some(Http {
        method: method.to_owned(),
        route: route.to_owned(),
        action,
    }))
}

fn cli_path(c: &Contract, o: &Operation) -> Result<Option<Vec<String>>, String> {
    let Some(cli) = o.cli.as_deref() else {
        return Ok(None);
    };
    let mut path = c.cli_family.iter().cloned().collect::<Vec<_>>();
    let mut words = cli.strip_prefix("ted ").unwrap_or(cli).split_whitespace();
    while let Some(word) = words.next() {
        if word == "--config" {
            if words.next() != Some("ted.toml") {
                return Err("unknown config example".into());
            }
        } else if word.starts_with('-') || !identifier(word) {
            break;
        } else {
            path.push(word.to_owned());
        }
    }
    if path.is_empty() {
        return Err("empty CLI path".into());
    }
    Ok(Some(path))
}

fn nonempty(s: Option<&str>) -> bool {
    s.is_some_and(|s| !s.trim().is_empty())
}

fn validate(contracts: &[Contract]) -> Result<(), String> {
    let mut groups = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut cli = BTreeSet::new();
    let mut mcp = BTreeSet::new();
    let mut http = BTreeSet::new();
    for c in contracts {
        if c.schema != "ted.operation-contract"
            || c.schema_version != 1
            || !matches!(c.http_auth.as_str(), "daemon_token" | "none")
            || (c.http_auth == "none")
                != c.operations
                    .iter()
                    .all(|o| o.availability == Availability::CliOnly)
            || c.held_mcp_prefixes
                .iter()
                .any(|p| !identifier(p) || !p.starts_with("ted_"))
            || c.held_http_prefixes
                .iter()
                .any(|p| !p.starts_with("/api/") || p.ends_with('/'))
            || !identifier(&c.group)
            || !groups.insert(&c.group)
            || c.operations.is_empty()
            || c.fixture_tests.is_empty()
            || c.fixture_tests.iter().any(|f| !identifier(f))
            || c.mcp_prefixes
                .iter()
                .any(|p| !identifier(p) || !p.starts_with("ted_") || !p.ends_with('_'))
        {
            return Err(format!("invalid contract {}", c.group));
        }
        for o in &c.operations {
            if !identifier(&o.id) || !o.id.contains('.') || !ids.insert(&o.id) {
                return Err(format!("invalid/duplicate operation {}", o.id));
            }
            let cli_path = cli_path(c, o)?;
            let h = http_identity(c, o)?;
            if cli_path
                .as_ref()
                .is_some_and(|p| !cli.insert((p.clone(), o.cli_action.clone())))
                || h.as_ref().is_some_and(|h| !http.insert(h.clone_identity()))
                || o.mcp
                    .as_ref()
                    .is_some_and(|n| !identifier(n) || !n.starts_with("ted_") || !mcp.insert(n))
            {
                return Err(format!("duplicate/invalid surface on {}", o.id));
            }
            let all_surfaces = cli_path.is_some() && h.is_some() && o.mcp.is_some();
            let read = matches!(o.effect, Effect::Read);
            match o.availability {
                Availability::Available
                    if read
                        && all_surfaces
                        && o.confirmation.is_none()
                        && o.remote_read.is_some() => {}
                Availability::Gated
                    if !read
                        && !matches!(o.effect, Effect::NativePresentation)
                        && all_surfaces
                        && o.confirmation.as_ref().is_some_and(|x| {
                            nonempty(Some(&x.http))
                                && nonempty(Some(&x.cli))
                                && nonempty(Some(&x.mcp))
                                && x.revision.as_deref().is_none_or(identifier)
                        }) => {}
                Availability::CliOnly
                    if cli_path.is_some()
                        && h.is_none()
                        && o.mcp.is_none()
                        && o.confirmation.is_none()
                        && nonempty(o.exception.as_deref())
                        && o.refused_surfaces
                            .iter()
                            .map(String::as_str)
                            .collect::<BTreeSet<_>>()
                            == BTreeSet::from(["mcp", "http"])
                        && o.refused_surfaces.len() == 2
                        && ((read
                            && o.remote_read == Some(false)
                            && o.cli_confirmation.is_none())
                            || (matches!(o.effect, Effect::ExternalDisclosure)
                                && o.cli_confirmation.as_deref() == Some("--send"))) => {}
                Availability::Held
                    if !read
                        && cli_path.is_none()
                        && h.is_none()
                        && o.mcp.is_none()
                        && nonempty(o.exception.as_deref())
                        && o.confirmation.is_none() => {}
                Availability::NativeOnly
                    if !read
                        && matches!(o.effect, Effect::NativePresentation)
                        && h.is_some()
                        && cli_path.is_none()
                        && o.mcp.is_none()
                        && nonempty(o.exception.as_deref())
                        && o.refused_surfaces.is_empty() => {}
                Availability::NativeOnly
                    if !read
                        && matches!(o.effect, Effect::LocalWrite)
                        && all_surfaces
                        && nonempty(o.exception.as_deref())
                        && o.refused_surfaces
                            .iter()
                            .map(String::as_str)
                            .collect::<BTreeSet<_>>()
                            == BTreeSet::from(["cli", "http", "mcp"])
                        && o.refused_surfaces.len() == 3 => {}
                _ => return Err(format!("unsafe effect/availability on {}", o.id)),
            }
            if let Some(action) = &o.cli_action
                && (!identifier(action)
                    || !cli_path
                        .as_deref()
                        .is_some_and(|p| p.len() == 1 && p[0] == "workspace")
                    || h.as_ref().and_then(|h| h.action.as_ref()) != Some(action))
            {
                return Err(format!("wrong CLI multiplexed action on {}", o.id));
            }
            if o.http_effect
                .as_deref()
                .is_some_and(|e| e != "local_observation_write" || !read || h.is_none())
            {
                return Err(format!("invalid HTTP-specific effect on {}", o.id));
            }
            if !matches!(
                o.availability,
                Availability::NativeOnly | Availability::CliOnly
            ) && !o.refused_surfaces.is_empty()
                || o.availability != Availability::CliOnly && o.cli_confirmation.is_some()
                || o.remote_read.is_some() && !read
                || o.runner_enabled.is_some() && !matches!(o.effect, Effect::ConfiguredRun)
            {
                return Err(format!("inconsistent gate on {}", o.id));
            }
            if let Some(req) = &o.mcp_required
                && (o.mcp.is_none() || req.iter().collect::<BTreeSet<_>>().len() != req.len())
            {
                return Err(format!("invalid MCP required fields on {}", o.id));
            }
        }
    }
    Ok(())
}

impl Http {
    fn clone_identity(&self) -> (String, String, Option<String>) {
        (self.method.clone(), self.route.clone(), self.action.clone())
    }
}

fn contracts(root: &Path) -> Vec<Contract> {
    let mut files: Vec<_> = fs::read_dir(root.join("docs/contracts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "contract registry missing");
    files
        .iter()
        .map(|path| {
            // Typed deserialization rejects unknown/duplicate fields and unknown effects.
            serde_json::from_slice(&fs::read(path).unwrap())
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        })
        .collect()
}

fn command(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
    c.current_dir(root).env_clear();
    for key in ["SystemRoot", "WINDIR", "COMSPEC"] {
        if let Some(v) = std::env::var_os(key) {
            c.env(key, v);
        }
    }
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TMP",
        "TEMP",
        "TMPDIR",
        "XDG_CONFIG_HOME",
    ] {
        c.env(key, root);
    }
    c.env("PATH", root);
    c
}

fn mcp_list(root: &Path) -> Vec<Value> {
    let config = root.join("ted.toml");
    fs::write(
        &config,
        "version=1\n[radar]\nexecutable='unavailable-radar-fixture'\n[workflows]\ndirectory='workflows'\n[daemon]\nstate_dir='state'\n",
    )
    .unwrap();
    let mut child = command(root)
        .args(["mcp", "--config"])
        .arg(&config)
        .arg("--cwd")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
    )
    .unwrap();
    writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ted_nonexistent_fixture_operation","arguments":{}}})).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let replies: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[1]["id"], 2);
    assert!(
        replies[1]["result"]["isError"] == true || replies[1]["error"].is_object(),
        "unknown MCP operation must be rejected: {}",
        replies[1]
    );
    replies[0]["result"]["tools"].as_array().unwrap().clone()
}

#[test]
fn manifest_registry_matches_real_cli_mcp_and_routes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let registry = contracts(&root);
    validate(&registry).unwrap();
    // The coverage boundary is a set of domain groups (not another list of
    // operation names). Deleting a complete manifest must not silently
    // remove a previously covered family from the contract gate.
    let groups: BTreeSet<_> = registry.iter().map(|c| c.group.as_str()).collect();
    for required in [
        "project",
        "installation_doctor",
        "refinement",
        "epic_evidence",
        "agent_inventory",
        "deploy_jenkins_read",
        "direct_pr_approval",
        "direct_pr_publication",
        "project_memory",
        "configured_workflow",
        "worklog_inventory",
        "worklog_recovery_evidence",
        "work_read_model",
        "agent_audit_timeline",
        "today_local_queue",
        "agent_overlap",
        "deploy_evidence_summary",
        "internal_ai_cli",
        "ai_ui_plan",
    ] {
        assert!(
            groups.contains(required),
            "missing P0 contract group {required}"
        );
    }
    let fixture = tempfile::tempdir().unwrap();
    let tools = mcp_list(fixture.path());
    let actual: BTreeMap<_, _> = tools
        .iter()
        .map(|t| (t["name"].as_str().unwrap(), t))
        .collect();
    assert_eq!(
        actual.len(),
        tools.len(),
        "duplicate actual tool registration"
    );
    let declared: BTreeSet<_> = registry
        .iter()
        .flat_map(|c| &c.operations)
        .filter_map(|o| o.mcp.as_deref())
        .collect();
    let routes = regex::Regex::new(r#"\.route\(\s*"([^"]+)"\s*,\s*(get|post|put)\("#).unwrap();
    let daemon = fs::read_to_string(root.join("src/daemon.rs")).unwrap();
    let route_set: BTreeSet<_> = routes
        .captures_iter(&daemon)
        .map(|r| (r[2].to_ascii_uppercase(), format!("/api{}", &r[1])))
        .collect();
    let ui_package: Value =
        serde_json::from_slice(&fs::read(root.join("ui/tests/package.json")).unwrap()).unwrap();
    let ui_command = ui_package["scripts"]["test"].as_str().unwrap();
    for c in &registry {
        for f in &c.fixture_tests {
            assert!(
                root.join(format!("tests/{f}.rs")).is_file(),
                "missing fixture {f}"
            );
        }
        for script in &c.ui_tests {
            assert!(
                root.join("ui/tests").join(script).is_file()
                    && ui_command.split_whitespace().any(|s| s == script),
                "missing/unregistered UI fixture {script}"
            );
        }
        for prefix in &c.mcp_prefixes {
            let registered: BTreeSet<_> = actual
                .keys()
                .copied()
                .filter(|n| n.starts_with(prefix))
                .collect();
            let expected: BTreeSet<_> = declared
                .iter()
                .copied()
                .filter(|n| n.starts_with(prefix))
                .collect();
            assert_eq!(
                registered, expected,
                "unclassified MCP operation under {prefix}"
            );
        }
        for prefix in &c.held_mcp_prefixes {
            assert!(
                !actual.keys().any(|name| name.starts_with(prefix)),
                "held MCP prefix exposed: {prefix}"
            );
        }
        for prefix in &c.held_http_prefixes {
            assert!(
                !route_set.iter().any(|(_, path)| path.starts_with(prefix)),
                "held HTTP prefix exposed: {prefix}"
            );
        }
        for o in &c.operations {
            if let Some(http) = http_identity(c, o).unwrap() {
                assert!(
                    route_set.contains(&(http.method.clone(), http.route.clone())),
                    "HTTP route/method drift: {}",
                    o.id
                );
                // A typed multiplexed action must exist in the real domain enum.
                if let Some(action) = http.action {
                    let v = json!({"action":action});
                    let err = match http.route.as_str() {
                        "/api/project" => {
                            serde_json::from_value::<ted::project_workspace::Action>(v).err()
                        }
                        "/api/workspace" => {
                            serde_json::from_value::<ted::workspace::Request>(v).err()
                        }
                        _ => panic!("unknown multiplexed route {}", http.route),
                    };
                    if let Some(err) = err {
                        assert!(
                            !err.to_string().contains("unknown variant"),
                            "{}: {err}",
                            o.id
                        );
                    }
                }
            }
            if let Some(path) = cli_path(c, o).unwrap() {
                let out = command(fixture.path())
                    .args(&path)
                    .arg("--help")
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "CLI drift {}: {}",
                    o.id,
                    String::from_utf8_lossy(&out.stderr)
                );
                let output = String::from_utf8(out.stdout).unwrap();
                if o.cli_action.is_some() {
                    assert!(
                        output.contains("--request"),
                        "CLI multiplexed adapter drift {}",
                        o.id
                    );
                }
                let usage = output
                    .lines()
                    .find(|l| l.starts_with("Usage: "))
                    .unwrap_or_else(|| panic!("missing usage {}", o.id));
                let mut tokens = usage.split_whitespace();
                for segment in &path {
                    assert!(
                        tokens.any(|s| s == segment),
                        "CLI usage drift {}: {usage}",
                        o.id
                    );
                }
                if let Some(flag) = &o.cli_confirmation {
                    assert!(
                        output.contains(flag),
                        "missing CLI-only consent flag {flag}: {}",
                        o.id
                    );
                }
                if let Some(confirmation) = &o.confirmation {
                    for flag in confirmation
                        .cli
                        .split_whitespace()
                        .filter(|s| s.starts_with("--"))
                    {
                        assert!(output.contains(flag), "missing CLI gate {flag}: {}", o.id);
                    }
                }
            }
            if let Some(name) = &o.mcp {
                let tool = actual
                    .get(name.as_str())
                    .unwrap_or_else(|| panic!("missing MCP {name}"));
                let ro = matches!(o.effect, Effect::Read);
                assert_eq!(
                    tool["annotations"]["readOnlyHint"], ro,
                    "effect drift {name}"
                );
                assert_eq!(
                    tool["inputSchema"]["additionalProperties"], false,
                    "open schema {name}"
                );
                let req: BTreeSet<_> = tool["inputSchema"]["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| v.as_str().unwrap())
                    .collect();
                if let Some(expected) = &o.mcp_required {
                    assert_eq!(
                        req,
                        expected.iter().map(String::as_str).collect(),
                        "required fields drift {name}"
                    );
                }
                if o.availability == Availability::Gated
                    && o.confirmation
                        .as_ref()
                        .is_some_and(|c| c.mcp.contains("confirmed"))
                {
                    assert!(req.contains("confirmed"), "MCP confirmation drift {name}");
                }
                if let Some(remote) = o.remote_read {
                    assert_eq!(
                        tool["annotations"]["openWorldHint"], remote,
                        "remote-read hint drift {name}"
                    );
                }
            }
        }
    }
}

#[test]
fn rejects_unknown_effect_duplicate_identity_and_held_exposure() {
    let raw = include_str!("../docs/contracts/doctor-local.json");
    assert!(
        serde_json::from_str::<Contract>(
            &raw.replace("\"effect\":\"read\"", "\"effect\":\"new_unclassified\"")
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<Contract>(&raw.replace(
            "\"effect\":\"read\"",
            "\"effect\":\"external_write\",\"effect\":\"read\""
        ))
        .is_err()
    );
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    let d: Contract = serde_json::from_str(raw).unwrap();
    c.operations.extend(d.operations);
    assert!(validate(&[c]).is_err(), "duplicate stable op id");
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    let mut d: Contract = serde_json::from_str(raw).unwrap();
    d.operations[0].id = "doctor.duplicate_surface".into();
    c.operations.extend(d.operations);
    assert!(
        validate(&[c]).is_err(),
        "duplicate surface under another id"
    );
    assert!(
        serde_json::from_str::<Contract>(&raw.replace(
            "\"availability\":\"available\"",
            "\"availability\":\"unclassified\""
        ))
        .is_err()
    );
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].availability = Availability::Held;
    c.operations[0].effect = Effect::ExternalWrite;
    c.operations[0].exception = Some("not authorized".into());
    assert!(
        validate(&[c]).is_err(),
        "held operation cannot expose a surface"
    );
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].effect = Effect::ExternalWrite;
    assert!(
        validate(&[c]).is_err(),
        "write cannot default to available read"
    );
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].remote_read = None;
    assert!(validate(&[c]).is_err(), "no implicit remote-read hint");
}

#[test]
fn cli_only_disclosure_cannot_lose_send_gate_or_gain_mcp_http() {
    let raw = include_str!("../docs/contracts/internal-ai-cli.json");
    let c: Contract = serde_json::from_str(raw).unwrap();
    validate(&[c]).unwrap();
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].cli_confirmation = None;
    assert!(validate(&[c]).is_err());
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].mcp = Some("ted_agent_chat".into());
    assert!(validate(&[c]).is_err());
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].http = Some("POST /api/agent/chat".into());
    assert!(validate(&[c]).is_err());
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[0].effect = Effect::Read;
    assert!(validate(&[c]).is_err());
    let mut c: Contract = serde_json::from_str(raw).unwrap();
    c.operations[1].remote_read = None;
    assert!(validate(&[c]).is_err());
}
