//! Real configured HTTP/CLI/MCP entrypoints, synthetic Jira/Bitbucket only.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
    file_lock::FileLock,
    workflow_run::{RunStatus, RunStore},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
    state: PathBuf,
    port: u16,
    token: String,
    stop: tokio::sync::oneshot::Sender<()>,
    server: tokio::task::JoinHandle<anyhow::Result<daemon::Exit>>,
}
fn simple(id: &str, name: &str, kind: &str) -> String {
    let field = if kind == "event" { "source" } else { "name" };
    format!(
        r#"version = 1
id = "{id}"
[[triggers]]
type = "{kind}"
{field} = "{name}"
[[steps]]
id = "extract"
action = {{ type = "extract", from = "${{event.service}}", pattern = "[a-z-]+" }}
"#
    )
}
impl Fixture {
    async fn new(enabled: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_owned();
        let workflows = root.join("workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        for id in ["alpha", "beta", "dupe"] {
            std::fs::write(
                workflows.join(format!("{id}.toml")),
                simple(id, "ui.go", "manual"),
            )
            .unwrap();
        }
        std::fs::write(
            workflows.join("duplicate.toml"),
            simple("dupe", "ui.go", "manual"),
        )
        .unwrap();
        std::fs::write(
            workflows.join("crash.toml"),
            simple("crash", "pist.service_crashed", "event"),
        )
        .unwrap();
        std::fs::write(workflows.join("prompt.md"), "Review synthetic change.").unwrap();
        std::fs::write(workflows.join("reviewer.toml"), r#"
version = 1
id = "reviewer"
[idempotency]
entity = "${event.project}/${event.repo}/${event.pr}"
version = "${event.head}"
[[triggers]]
type = "manual"
name = "ui.review"
[[steps]]
id = "agent"
action = { type = "agent", prompt_template = "prompt.md", output_schema = "pr_findings" }
[[steps]]
id = "review"
needs = ["agent"]
action = { type = "review-draft", project = "${event.project}", repo = "${event.repo}", pr = "${event.pr}" }
[[steps]]
id = "queue"
needs = ["agent", "review"]
action = { type = "enqueue_approval", kind = "bitbucket_review", mode = "draft", payload = "${steps.agent}", project = "${event.project}", repo = "${event.repo}", pr = "${event.pr}", head = "${event.head}" }
"#).unwrap();
        let radar = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
                .arg(&radar)
                .status()
                .unwrap()
                .success()
        );
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let config = root.join("ted.toml");
        let state = root.join("state");
        let raw = format!(
            "version=1\n[radar]\nexecutable={}\n[workflows]\ndirectory='workflows'\nrunner={enabled}\nstart_agent=false\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n",
            serde_json::to_string(&radar.to_string_lossy()).unwrap()
        );
        std::fs::write(&config, &raw).unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (stop, stop_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(daemon::run_desktop(
            Options {
                config: TedConfig::parse(&raw).unwrap(),
                config_path: config.clone(),
                radar_cwd: root.clone(),
                state_dir: state.clone(),
                open_browser: false,
                keep_session: false,
            },
            ready_tx,
            stop_rx,
        ));
        let url =
            tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
                .await
                .unwrap()
                .unwrap();
        let token = url.split_once("#token=").unwrap().1.to_owned();
        // The first automatic tick may run at startup. An empty catalog of
        // event/schedule jobs is done quickly; synchronize with its shared claim.
        tokio::time::sleep(Duration::from_millis(100)).await;
        Self {
            _temp: temp,
            root,
            config,
            state,
            port,
            token,
            stop,
            server,
        }
    }
    async fn http(&self, url: &str, body: Option<Value>) -> Result<Value, String> {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .unwrap();
        let method = if body.is_some() { "POST" } else { "GET" };
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let request = format!(
            "{method} {url} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nX-Ted-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            self.port,
            self.token,
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let (status, body) = text.split_once("\r\n\r\n").unwrap();
        if status.starts_with("HTTP/1.1 200 ") {
            Ok(serde_json::from_str(body).unwrap())
        } else {
            Err(body.into())
        }
    }
    fn cli(&self, args: &[&str]) -> Result<Value, String> {
        let p = Command::new(env!("CARGO_BIN_EXE_ted"))
            .arg("workflow")
            .args(args)
            .arg("--config")
            .arg(&self.config)
            .arg("--cwd")
            .arg(&self.root)
            .output()
            .unwrap();
        if p.status.success() {
            Ok(serde_json::from_slice(&p.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&p.stderr).into_owned())
        }
    }
    fn mcp(&self, name: &str, args: Value) -> Result<Value, String> {
        let mut p = Command::new(env!("CARGO_BIN_EXE_ted"))
            .args(["mcp", "--config"])
            .arg(&self.config)
            .arg("--cwd")
            .arg(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(p.stdin.take().unwrap(),"{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
        let out = p.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let text = v["result"]["content"][0]["text"].as_str().unwrap();
        if v["result"]["isError"] == true {
            Err(text.into())
        } else {
            Ok(serde_json::from_str(text).unwrap())
        }
    }
    fn inputs(&self, value: Value) -> PathBuf {
        let file = self.root.join("inputs.json");
        std::fs::write(&file, value.to_string()).unwrap();
        file
    }
    fn store(&self) -> RunStore {
        RunStore::new(&self.state)
    }
    fn no_external_writes(&self) {
        for f in [
            "bb-write",
            "jira-write",
            "jira-create",
            "worklog-add",
            "live-write",
        ] {
            assert!(!self.root.join(f).exists(), "unexpected write: {f}");
        }
    }
    async fn close(self) {
        self.stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), self.server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}

fn start_args<'a>(id: &'a str, trigger: &'a str, file: &'a Path) -> [&'a str; 8] {
    [
        "start",
        "--workflow",
        id,
        "--trigger",
        trigger,
        "--inputs",
        file.to_str().unwrap(),
        "--yes",
    ]
}
fn first_run(v: &Value) -> &str {
    v["runs"][0]["run"].as_str().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_manual_identity_dedup_resume_and_lock_match_all_entrypoints() {
    let f = Fixture::new(true).await;
    let triggers = f.http("/api/workflow/triggers", None).await.unwrap();
    assert_eq!(triggers, f.cli(&["triggers"]).unwrap());
    assert_eq!(triggers, f.mcp("ted_workflow_triggers", json!({})).unwrap());
    assert_eq!(triggers["triggers"].as_array().unwrap().len(), 3);
    assert!(
        triggers["errors"][0]
            .as_str()
            .unwrap()
            .contains("Duplicate configured workflow id dupe")
    );
    let input = json!({"service":"fixture-service"});
    let input_file = f.inputs(input.clone());
    let manual = |id| json!({"workflow":id,"trigger":"ui.go","inputs":input,"confirmed":true});
    let claim = FileLock::try_acquire(&f.state.join("workflow-runner.lock"))
        .unwrap()
        .unwrap();
    assert!(
        f.cli(&start_args("alpha", "ui.go", &input_file))
            .unwrap_err()
            .contains("busy")
    );
    assert!(
        f.mcp("ted_workflow_start", manual("alpha"))
            .unwrap_err()
            .contains("busy")
    );
    assert!(
        f.http(
            "/api/workflow/trigger",
            Some(json!({"workflow":"alpha","trigger":"ui.go","inputs":input}))
        )
        .await
        .unwrap_err()
        .contains("busy")
    );
    assert!(f.store().list().unwrap().is_empty());
    drop(claim);
    assert!(
        f.cli(&start_args("alpha", "ui.go", &input_file)[..7])
            .is_err()
    );
    assert!(
        f.mcp(
            "ted_workflow_start",
            json!({"workflow":"alpha","trigger":"ui.go","inputs":input,"confirmed":false})
        )
        .is_err()
    );
    assert!(f.mcp("ted_workflow_start",json!({"workflow":"alpha","trigger":"ui.go","inputs":input,"confirmed":true,"path":"../x"})).is_err());
    assert!(
        f.http(
            "/api/workflow/trigger",
            Some(json!({"trigger":"ui.go","inputs":input}))
        )
        .await
        .is_err()
    );
    for id in ["dupe", "missing", "crash"] {
        assert!(f.cli(&start_args(id, "ui.go", &input_file)).is_err());
        assert!(f.mcp("ted_workflow_start", manual(id)).is_err());
        assert!(
            f.http(
                "/api/workflow/trigger",
                Some(json!({"workflow":id,"trigger":"ui.go","inputs":input}))
            )
            .await
            .is_err()
        );
    }
    assert!(f.store().list().unwrap().is_empty());
    let cli = f.cli(&start_args("alpha", "ui.go", &input_file)).unwrap();
    let id = first_run(&cli);
    let duplicate = f.mcp("ted_workflow_start", manual("alpha")).unwrap();
    assert_eq!(first_run(&duplicate), id);
    assert_eq!(duplicate["runs"][0]["already_ran"], true);
    assert_eq!(
        duplicate,
        f.http(
            "/api/workflow/trigger",
            Some(json!({"workflow":"alpha","trigger":"ui.go","inputs":input}))
        )
        .await
        .unwrap()
    );
    assert_eq!(f.store().list().unwrap().len(), 1);
    let beta = f
        .http(
            "/api/workflow/trigger",
            Some(json!({"workflow":"beta","trigger":"ui.go","inputs":input})),
        )
        .await
        .unwrap();
    assert_ne!(first_run(&beta), id);
    let runs = f.http("/api/workflow-runs", None).await.unwrap();
    assert_eq!(runs["runs"].as_array().unwrap().len(), 2);
    assert_eq!(runs, f.cli(&["list"]).unwrap());
    assert_eq!(runs, f.mcp("ted_workflow_list", json!({})).unwrap());
    let status = f
        .http(&format!("/api/workflow-runs/{id}"), None)
        .await
        .unwrap();
    assert_eq!(status, f.cli(&["status", id]).unwrap());
    assert_eq!(
        status,
        f.mcp("ted_workflow_status", json!({"run":id})).unwrap()
    );

    let review_input = json!({"project":"DEMO","repo":"svc","pr":42,"head":"0123456789abcdef0123456789abcdef01234567"});
    let input_file = f.inputs(review_input.clone());
    let waiting=f.mcp("ted_workflow_start",json!({"workflow":"reviewer","trigger":"ui.review","inputs":review_input,"confirmed":true})).unwrap();
    let run = first_run(&waiting);
    assert_eq!(waiting["runs"][0]["waiting_on"], "agent");
    assert_eq!(f.store().load(run).unwrap().status, RunStatus::Deciding);
    assert_eq!(
        first_run(
            &f.cli(&start_args("reviewer", "ui.review", &input_file))
                .unwrap()
        ),
        run
    );
    let step = f.store().step_dir(run, "agent").unwrap();
    std::fs::write(step.join("result.json"),r#"{"summary":"ok","risk_level":"low","findings":[{"file":"fixture.rs","line":1,"severity":"warn","comment":"reviewed"}],"suggested_action":"comment_only"}"#).unwrap();
    let resume_url = format!("/api/workflow-runs/{run}/resume");
    assert!(f.cli(&["resume", run]).is_err());
    assert!(
        f.mcp("ted_workflow_resume", json!({"run":run,"confirmed":false}))
            .is_err()
    );
    assert!(
        f.http(&resume_url, Some(json!({"confirmed":false})))
            .await
            .is_err()
    );
    std::fs::write(f.root.join("workflows/prompt.md"), "Changed prompt.").unwrap();
    assert!(
        f.cli(&["resume", run, "--yes"])
            .unwrap_err()
            .contains("changed")
    );
    assert!(
        f.mcp("ted_workflow_resume", json!({"run":run,"confirmed":true}))
            .unwrap_err()
            .contains("changed")
    );
    assert!(
        f.http(&resume_url, Some(json!({"confirmed":true})))
            .await
            .unwrap_err()
            .contains("changed")
    );
    assert!(
        !f.root.join("executed").exists(),
        "negative paths called Radar"
    );
    assert_eq!(f.store().load(run).unwrap().status, RunStatus::Deciding);
    std::fs::write(
        f.root.join("workflows/prompt.md"),
        "Review synthetic change.",
    )
    .unwrap();
    // The dedupe entity/version is unchanged, but editing another stored
    // input cannot silently alter the already-approved run.
    let mut edited = review_input.clone();
    edited["extra"] = json!("tampered");
    f.store().save_inputs(run, &edited).unwrap();
    assert!(
        f.cli(&["resume", run, "--yes"])
            .unwrap_err()
            .contains("Stored run definition, trigger or inputs differ")
    );
    assert!(!f.root.join("executed").exists());
    f.store().save_inputs(run, &review_input).unwrap();
    let wrong = f.root.join("workflows/alpha.toml");
    assert!(
        f.cli(&["resume", run, wrong.to_str().unwrap(), "--yes"])
            .unwrap_err()
            .contains("not the exact configured")
    );
    let resumed = f.cli(&["resume", run, "--yes"]).unwrap();
    assert_eq!(resumed["status"], "awaiting_approval");
    assert_eq!(resumed["run"], run);
    let approval = ted::approvals::Store::new(&f.state).list().unwrap();
    assert_eq!(approval.len(), 1);
    assert_eq!(approval[0].status, ted::approvals::Status::Pending);
    let repeated = f
        .mcp("ted_workflow_resume", json!({"run":run,"confirmed":true}))
        .unwrap();
    assert_eq!(
        repeated,
        f.http(&resume_url, Some(json!({"confirmed":true})))
            .await
            .unwrap()
    );
    assert_eq!(repeated["already_ran"], true);
    assert_eq!(
        ted::approvals::Store::new(&f.state).list().unwrap().len(),
        1
    );
    assert_eq!(f.store().list().unwrap().len(), 3);
    assert!(
        f.root.join("executed").exists(),
        "positive review-draft did not call fake Radar"
    );
    // An old pending run has no recorded definition; never silently resume it
    // against the current rules, and preserve its original state for inspection.
    let store = f.store();
    let (legacy, _) = store.start("reviewer", "ui.review", "legacy-key").unwrap();
    store
        .advance_through(&legacy.id, RunStatus::Deciding, "legacy")
        .unwrap();
    store.save_inputs(&legacy.id, &review_input).unwrap();
    assert!(
        f.cli(&["resume", &legacy.id, "--yes"])
            .unwrap_err()
            .contains("legacy run is unbound")
    );
    assert!(
        f.mcp(
            "ted_workflow_resume",
            json!({"run":legacy.id,"confirmed":true})
        )
        .unwrap_err()
        .contains("legacy run is unbound")
    );
    assert!(
        f.http(
            &format!("/api/workflow-runs/{}/resume", legacy.id),
            Some(json!({"confirmed":true}))
        )
        .await
        .unwrap_err()
        .contains("legacy run is unbound")
    );
    assert_eq!(store.load(&legacy.id).unwrap().status, RunStatus::Deciding);

    f.no_external_writes();
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabled_runner_and_standalone_stateful_path_fail_before_writes() {
    let f = Fixture::new(false).await;
    let input = json!({"service":"fixture-service"});
    let input_file = f.inputs(input.clone());
    let triggers = f.http("/api/workflow/triggers", None).await.unwrap();
    assert_eq!(triggers["runner"], false);
    assert_eq!(triggers, f.cli(&["triggers"]).unwrap());
    assert_eq!(triggers, f.mcp("ted_workflow_triggers", json!({})).unwrap());
    assert!(
        f.cli(&start_args("alpha", "ui.go", &input_file))
            .unwrap_err()
            .contains("runner is off")
    );
    assert!(
        f.mcp(
            "ted_workflow_start",
            json!({"workflow":"alpha","trigger":"ui.go","inputs":input,"confirmed":true})
        )
        .unwrap_err()
        .contains("runner is off")
    );
    assert!(
        f.http(
            "/api/workflow/trigger",
            Some(json!({"workflow":"alpha","trigger":"ui.go","inputs":input}))
        )
        .await
        .unwrap_err()
        .contains("runner is off")
    );
    assert!(
        f.cli(&["resume", "missing", "--yes"])
            .unwrap_err()
            .contains("runner is off")
    );
    assert!(
        f.mcp(
            "ted_workflow_resume",
            json!({"run":"missing","confirmed":true})
        )
        .unwrap_err()
        .contains("runner is off")
    );
    assert!(
        f.http(
            "/api/workflow-runs/missing/resume",
            Some(json!({"confirmed":true}))
        )
        .await
        .unwrap_err()
        .contains("runner is off")
    );
    let manual = f.root.join("workflows/alpha.toml");
    assert!(
        f.cli(&[
            "run",
            manual.to_str().unwrap(),
            "--inputs",
            input_file.to_str().unwrap(),
            "--trigger",
            "ui.go"
        ])
        .is_err()
    );
    let standalone = f.root.join("outside.toml");
    std::fs::write(
        &standalone,
        r#"version=1
id="outside"
[[triggers]]
type="cli"
command="run"
[[steps]]
id="agent"
action={type="agent",prompt="x",output_schema="pr_findings"}
"#,
    )
    .unwrap();
    assert!(
        f.cli(&[
            "run",
            standalone.to_str().unwrap(),
            "--inputs",
            input_file.to_str().unwrap(),
            "--trigger",
            "run"
        ])
        .is_err()
    );
    assert!(f.store().list().unwrap().is_empty());
    assert!(!f.root.join("executed").exists());
    f.no_external_writes();
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn obsolete_pre_action_run_can_be_abandoned_but_linked_or_uncertain_approval_blocks() {
    let f = Fixture::new(true).await;
    let input = json!({"project":"DEMO","repo":"coupon-svc","pr":42,"head":"0123456789abcdef0123456789abcdef01234567"});
    let input_file = f.inputs(input.clone());
    let start_args = start_args("reviewer", "ui.review", &input_file);
    let old = f.cli(&start_args).unwrap();
    let id = first_run(&old).to_owned();
    let store = f.store();
    let old_state = store.load(&id).unwrap();
    assert_eq!(old_state.status, RunStatus::Deciding);

    // Current definitions must use resume, not recovery.
    assert!(
        f.cli(&["abandon", &id, "--yes"])
            .unwrap_err()
            .contains("resume it")
    );
    std::fs::write(
        f.root.join("workflows/prompt.md"),
        "Changed workflow prompt.",
    )
    .unwrap();
    assert!(f.cli(&["resume", &id, "--yes"]).is_err());
    assert!(f.cli(&["abandon", &id]).is_err());
    assert!(
        f.mcp("ted_workflow_abandon", json!({"run":id,"confirmed":false}))
            .is_err()
    );
    let url = format!("/api/workflow-runs/{id}/abandon");
    assert!(
        f.http(&url, Some(json!({"confirmed":false})))
            .await
            .is_err()
    );
    assert_eq!(store.load(&id).unwrap().status, RunStatus::Deciding);

    let out = f
        .mcp("ted_workflow_abandon", json!({"run":id,"confirmed":true}))
        .unwrap();
    assert_eq!(out["status"], "abandoned");
    assert!(old_state.dir.join("steps/agent.d/TASK.md").exists());
    assert_eq!(store.load_inputs(&id).unwrap(), input);
    // A late result remains evidence only; cannot be replayed by the old run.
    std::fs::write(
        old_state.dir.join("steps/agent.d/result.json"),
        r#"{"summary":"late","risk_level":"low","findings":[],"suggested_action":"skip"}"#,
    )
    .unwrap();
    assert_eq!(
        f.cli(&["resume", &id, "--yes"]).unwrap()["status"],
        "abandoned"
    );
    let replacement = f
        .http(
            "/api/workflow/trigger",
            Some(json!({"workflow":"reviewer","trigger":"ui.review","inputs":input})),
        )
        .await
        .unwrap();
    let replacement_id = first_run(&replacement);
    assert_ne!(replacement_id, id);
    assert_eq!(
        store.load(replacement_id).unwrap().dedupe_key,
        old_state.dedupe_key
    );
    assert_eq!(first_run(&f.cli(&start_args).unwrap()), replacement_id);
    assert_eq!(store.list().unwrap().len(), 2);

    // Legacy pending run with exact key and no linked card: same recovery.
    let mut legacy_input = input.clone();
    legacy_input["pr"] = json!(43);
    let workflow = ted::workflow::Workflow::parse(
        &std::fs::read_to_string(f.root.join("workflows/reviewer.toml")).unwrap(),
    )
    .unwrap();
    let (legacy, _) = store
        .start(
            "reviewer",
            "ui.review",
            &workflow.idempotency_key(&legacy_input).unwrap(),
        )
        .unwrap();
    store.save_inputs(&legacy.id, &legacy_input).unwrap();
    store
        .advance_through(&legacy.id, RunStatus::Deciding, "legacy")
        .unwrap();
    let abandoned = f
        .http(
            &format!("/api/workflow-runs/{}/abandon", legacy.id),
            Some(json!({"confirmed":true})),
        )
        .await
        .unwrap();
    assert_eq!(abandoned["status"], "abandoned");
    let started=f.mcp("ted_workflow_start",json!({"workflow":"reviewer","trigger":"ui.review","inputs":legacy_input,"confirmed":true})).unwrap();
    assert_ne!(first_run(&started), legacy.id);

    // A linked approval blocks even a legacy Deciding state. A persisted
    // uncertain failure is still a linked card; no replay on any surface.
    let mut blocked_input = input.clone();
    blocked_input["pr"] = json!(44);
    let (blocked, _) = store
        .start(
            "reviewer",
            "ui.review",
            &workflow.idempotency_key(&blocked_input).unwrap(),
        )
        .unwrap();
    store.save_inputs(&blocked.id, &blocked_input).unwrap();
    store
        .advance_through(&blocked.id, RunStatus::Deciding, "legacy")
        .unwrap();
    let findings = ted::workflow_agent::Findings {
        summary: "s".into(),
        risk_level: "low".into(),
        findings: vec![],
        suggested_action: "comment_only".into(),
        jira_reply_draft: None,
    };
    let approvals = ted::approvals::Store::new(&f.state);
    let card = approvals
        .enqueue_jira_comment(&blocked.id, "DEMO-44", "needs review", &findings, "draft")
        .unwrap();
    assert!(
        f.cli(&["abandon", &blocked.id, "--yes"])
            .unwrap_err()
            .contains("linked approval")
    );
    let mut card = card;
    card.status = ted::approvals::Status::Failed;
    card.uncertain = true;
    std::fs::write(
        f.state.join(format!("approvals/{}.json", card.id)),
        serde_json::to_vec(&card).unwrap(),
    )
    .unwrap();
    assert!(
        f.mcp(
            "ted_workflow_abandon",
            json!({"run":blocked.id,"confirmed":true})
        )
        .unwrap_err()
        .contains("linked approval")
    );
    assert!(
        f.http(
            &format!("/api/workflow-runs/{}/abandon", blocked.id),
            Some(json!({"confirmed":true}))
        )
        .await
        .unwrap_err()
        .contains("linked approval")
    );
    assert_eq!(store.load(&blocked.id).unwrap().status, RunStatus::Deciding);
    let reused=f.mcp("ted_workflow_start",json!({"workflow":"reviewer","trigger":"ui.review","inputs":blocked_input,"confirmed":true})).unwrap();
    assert_eq!(first_run(&reused), blocked.id);
    assert_eq!(approvals.list().unwrap().len(), 1);
    f.no_external_writes();
    f.close().await;
}

#[tokio::test]
async fn queued_event_with_failed_historical_run_is_not_replayed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("workflows")).unwrap();
    let raw = simple("crash", "pist.service_crashed", "event");
    std::fs::write(root.join("workflows/crash.toml"), &raw).unwrap();
    let cfg=TedConfig::parse("version=1\n[radar]\nexecutable='must-not-run'\n[workflows]\ndirectory='workflows'\nrunner=true\n").unwrap();
    let state = root.join("state");
    let runner = ted::workflow_runner::Runner {
        config: &cfg,
        state_dir: &state,
        radar_cwd: root,
        launcher: None,
    };
    let input = json!({"service":"test","at":"1"});
    let queued = runner
        .enqueue_event("pist.service_crashed", &input)
        .await
        .unwrap()
        .unwrap();
    let store = RunStore::new(&state);
    let w = ted::workflow::Workflow::parse(&raw).unwrap();
    // Crash after the run was durably allocated, before inbox receipt.
    let (old, _) = store
        .start(
            "crash",
            "pist.service_crashed",
            &w.idempotency_key(&input).unwrap(),
        )
        .unwrap();
    store
        .fail(&old.id, "uncertain outcome; do not retry")
        .unwrap();
    let report = runner.tick(chrono::Local::now()).await;
    assert_eq!(report.started, 0);
    assert_eq!(store.list().unwrap().len(), 1);
    assert_eq!(store.load(&old.id).unwrap().status, RunStatus::Failed);
    let reopened = ted::workflow_runner::Runner {
        config: &cfg,
        state_dir: &state,
        radar_cwd: root,
        launcher: None,
    };
    let duplicate = reopened
        .enqueue_event("pist.service_crashed", &input)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(duplicate["event"], queued["event"]);
    assert_eq!(duplicate["status"], "blocked");
    assert_eq!(duplicate["duplicate"], true);
    assert_eq!(duplicate["results"][0]["run"], old.id);
    assert_eq!(reopened.tick(chrono::Local::now()).await.started, 0);
    assert_eq!(store.list().unwrap().len(), 1);

    // Simulate a receipt disk failure AFTER the next successful run. The
    // pending record survives; the run history prevents a second execution.
    let input2 = json!({"service":"other","at":"2"});
    let second = reopened
        .enqueue_event("pist.service_crashed", &input2)
        .await
        .unwrap()
        .unwrap();
    let second_id = second["event"].as_str().unwrap();
    let receipt_dir = state.join("workflow-events/receipts");
    let obstruction = receipt_dir.join(format!("{second_id}.tmp"));
    std::fs::create_dir(&obstruction).unwrap();
    let report = reopened.tick(chrono::Local::now()).await;
    assert_eq!(report.started, 1);
    assert!(!report.errors.is_empty());
    assert_eq!(store.list().unwrap().len(), 2);
    assert!(
        state
            .join(format!("workflow-events/pending/{second_id}.json"))
            .exists()
    );
    std::fs::remove_dir(obstruction).unwrap();
    assert_eq!(reopened.tick(chrono::Local::now()).await.started, 0);
    assert_eq!(store.list().unwrap().len(), 2);
    assert_eq!(
        reopened
            .enqueue_event("pist.service_crashed", &input2)
            .await
            .unwrap()
            .unwrap()["status"],
        "delivered"
    );
}

#[test]
fn workflow_contract_matches_cli_help_and_mcp_tools_list() {
    use std::collections::BTreeSet;
    let manifest: Value =
        serde_json::from_str(include_str!("../docs/contracts/workflow-lifecycle.json")).unwrap();
    let operations = manifest["operations"].as_array().unwrap();
    let expected_cli: BTreeSet<_> = operations
        .iter()
        .map(|op| {
            op["cli"]
                .as_str()
                .unwrap()
                .strip_prefix("workflow ")
                .unwrap()
        })
        .collect();
    let expected_mcp: BTreeSet<_> = operations
        .iter()
        .map(|op| op["mcp"].as_str().unwrap())
        .collect();
    let help = Command::new(env!("CARGO_BIN_EXE_ted"))
        .args(["workflow", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    let names: BTreeSet<_> = help
        .split("Commands:\n")
        .nth(1)
        .unwrap()
        .split("\n\n")
        .next()
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|n| !matches!(*n, "validate" | "run" | "help"))
        .collect();
    assert_eq!(expected_cli, names);
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("ted.toml");
    std::fs::write(&config,"version=1\n[radar]\nexecutable='no-radar-for-tools-list'\n[workflows]\ndirectory='workflows'\n").unwrap();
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
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
    )
    .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let tools: Value = serde_json::from_slice(&result.stdout).unwrap();
    let tools = tools["result"]["tools"].as_array().unwrap();
    let actual: BTreeSet<_> = tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with("ted_workflow_"))
        .collect();
    assert_eq!(actual, expected_mcp);
    for name in [
        "ted_workflow_start",
        "ted_workflow_resume",
        "ted_workflow_abandon",
    ] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("confirmed"))
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
    }
}
