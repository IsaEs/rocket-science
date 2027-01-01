//! End-to-end workflow approval parity: actual CLI, STDIO MCP and authenticated
//! HTTP daemon over a synthetic fake Radar, zero corporate network calls.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};
use ted::{
    approvals::{self, Status},
    config::TedConfig,
    daemon::{self, Options},
    workflow_agent::{Finding, Findings},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
/// The approval queue claim (`approvals::CLAIM`) is one process-wide mutex, by design: a ted
/// process serves one state directory. These tests run several daemons and stores with separate
/// state directories inside ONE test process, so they would contend on that mutex and an
/// in-process call (the HTTP daemon) can answer "Approval queue busy; retry" as HTTP 503 with Retry-After (was 502). They
/// therefore run one at a time. (Spawned CLI and MCP processes have their own mutex.)
async fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn radar(root: &Path) -> PathBuf {
    let bin = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "tests/fixtures/fake-radar.rs", "-o"])
            .arg(&bin)
            .status()
            .unwrap()
            .success()
    );
    bin
}
fn ted(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
    cmd.current_dir(root);
    cmd
}
fn cli(root: &Path, args: &[&str]) -> Output {
    ted(root)
        .args(["approvals", "--config"])
        .arg(root.join("ted.toml"))
        .arg("--cwd")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}
fn ok_json(o: Output) -> Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}
fn rpc(root: &Path, name: &str, args: Value) -> Value {
    let mut child = ted(root)
        .args(["mcp", "--config"])
        .arg(root.join("ted.toml"))
        .arg("--cwd")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut pipe = child.stdin.take().unwrap();
        writeln!(
            pipe,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})
        )
        .unwrap();
        writeln!(
            pipe,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        let call = if name == "tools/list" {
            json!({"jsonrpc":"2.0","id":2,"method":name})
        } else {
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}})
        };
        writeln!(pipe, "{call}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str::<Value>(lines.lines().last().unwrap()).unwrap()["result"].clone()
}
fn tool_ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn writes(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("approval-writes"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}
fn findings() -> Findings {
    Findings {
        summary: "synthetic review".into(),
        risk_level: "low".into(),
        suggested_action: "comment_only".into(),
        jira_reply_draft: Some("separate Jira reply".into()),
        findings: vec![Finding {
            file: "src/main/resources/application.yml".into(),
            line: 2,
            severity: "warn".into(),
            comment: "preview A".into(),
        }],
    }
}
async fn http(port: u16, token: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(format!("{method} /api{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split_once("\r\n\r\n").unwrap().1;
    (
        status,
        serde_json::from_str(body).unwrap_or_else(|_| json!(body)),
    )
}
fn expected(v: &Value) -> String {
    v["expected"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exact_preview_crosses_all_surfaces_without_duplicate_or_uncertain_replay() {
    let _serial = serial().await;
    use chrono::Datelike;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    // No scheduler due on the test date; all integrations use the fake Radar.
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[jenkins]\nenabled=false\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, &cfg).unwrap();
    let state = root.join("state");
    let store = approvals::Store::new(&state);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_owned(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let manifest: Value =
        serde_json::from_str(include_str!("../docs/approval-queue-contract.json")).unwrap();
    let tools = rpc(root, "tools/list", json!({}));
    for op in manifest["operations"].as_array().unwrap() {
        let spec = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == op["mcp"])
            .unwrap();
        assert_eq!(spec["inputSchema"]["required"], op["mcp_required"]);
        assert_eq!(spec["annotations"]["openWorldHint"], op["external_write"]);
    }
    let a = store
        .enqueue_pr_review(
            "run",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &findings(),
            "draft",
            None,
        )
        .await
        .unwrap();
    let id = a.id.as_str();
    let path = format!("/approvals/{id}");
    let cli_list = ok_json(cli(root, &["list"]));
    assert_eq!(cli_list["pending"], 1);
    assert_eq!(
        tool_ok(rpc(root, "ted_approvals_list", json!({}))),
        cli_list
    );
    assert_eq!(http(port, token, "/approvals", None).await.1, cli_list);
    let a_cli = ok_json(cli(root, &["show", id]));
    let a_http = http(port, token, &path, None).await;
    assert_eq!(a_http.0, 200);
    assert_eq!(a_http.1, a_cli);
    assert_eq!(
        tool_ok(rpc(root, "ted_approvals_show", json!({"id":id}))),
        a_cli
    );
    let old = expected(&a_cli);
    assert_eq!(old.len(), 64);
    assert_eq!(a_cli["approval"]["head"], HEAD);
    // UI adapter edits exact A -> B; the old instruction cannot send or edit B.
    let edited = http(
        port,
        token,
        &format!("{path}/edit"),
        Some(json!({"expected":old,"drafts":[{"index":0,"text":"preview B"}]})),
    )
    .await;
    assert_eq!(edited.0, 200, "{:?}", edited.1);
    let b = tool_ok(rpc(root, "ted_approvals_show", json!({"id":id})));
    let fresh = expected(&b);
    assert_ne!(fresh, old);
    assert_eq!(b["drafts"]["drafts"][0]["text"], "preview B");
    assert!(!cli(root, &["approve", id, "--yes"]).status.success());
    assert!(
        !cli(root, &["approve", id, "--expected", &old, "--yes"])
            .status
            .success()
    );
    assert!(
        !cli(root, &["approve", id, "--expected", &fresh])
            .status
            .success()
    );
    let approve_path = format!("{path}/approve");
    for body in [
        json!({}),
        json!({"expected":fresh,"confirmed":false}),
        json!({"expected":old,"confirmed":true}),
    ] {
        assert!(http(port, token, &approve_path, Some(body)).await.0 >= 400);
    }
    for body in [
        json!({"id":id,"confirmed":true}),
        json!({"id":id,"expected":fresh,"confirmed":false}),
        json!({"id":id,"expected":old,"confirmed":true}),
    ] {
        assert_eq!(rpc(root, "ted_approvals_approve", body)["isError"], true);
    }
    assert_eq!(
        rpc(
            root,
            "ted_approvals_edit",
            json!({"id":id,"expected":old,"drafts":[{"index":0,"text":"stale edit"}]})
        )["isError"],
        true
    );
    assert!(writes(root).is_empty());
    // Correct B sends only the PR comment, not the separate suggested Jira reply.
    let sent = tool_ok(rpc(
        root,
        "ted_approvals_approve",
        json!({"id":id,"expected":fresh,"confirmed":true}),
    ));
    assert_eq!(sent["status"], "sent");
    assert_eq!(writes(root).len(), 1);
    assert!(writes(root)[0].contains("preview B"));
    assert!(!writes(root)[0].contains("separate Jira reply"));
    assert!(
        !cli(root, &["approve", id, "--expected", &fresh, "--yes"])
            .status
            .success()
    );
    assert!(
        http(
            port,
            token,
            &approve_path,
            Some(json!({"expected":fresh,"confirmed":true}))
        )
        .await
        .0 >= 400
    );
    assert_eq!(writes(root).len(), 1);

    // Exact typed CLI and MCP edit of a separate Jira draft; race real CLI vs
    // HTTP against the shared on-disk claim, exactly one distinct live write.
    let jira = store
        .enqueue_jira_comment("run2", "DEMO-1", "Jira A", &findings(), "draft")
        .unwrap();
    let jid = jira.id.as_str();
    let jpath = format!("/approvals/{jid}/approve");
    let jold = expected(&ok_json(cli(root, &["show", jid])));
    let patch = root.join("patch.json");
    std::fs::write(&patch, r#"{"text":"Jira B"}"#).unwrap();
    assert_eq!(
        ok_json(cli(
            root,
            &[
                "edit",
                jid,
                "--expected",
                &jold,
                "--patch-file",
                patch.to_str().unwrap()
            ]
        ))["text"],
        "Jira B"
    );
    let mid = expected(&tool_ok(rpc(root, "ted_approvals_show", json!({"id":jid}))));
    let local = tool_ok(rpc(
        root,
        "ted_approvals_edit",
        json!({"id":jid,"expected":mid,"text":"Jira C"}),
    ));
    assert_eq!(local["text"], "Jira C");
    let jfresh = expected(
        &http(port, token, &format!("/approvals/{jid}"), None)
            .await
            .1,
    );
    assert!(
        !cli(root, &["approve", jid, "--expected", &jold, "--yes"])
            .status
            .success()
    );
    assert_eq!(writes(root).len(), 1);
    let (one, two) = tokio::join!(
        async {
            tokio::task::spawn_blocking({
                let root = root.to_owned();
                let id = jid.to_owned();
                let exp = jfresh.clone();
                move || cli(&root, &["approve", &id, "--expected", &exp, "--yes"])
            })
            .await
            .unwrap()
            .status
            .success()
        },
        async {
            http(
                port,
                token,
                &jpath,
                Some(json!({"expected":jfresh,"confirmed":true})),
            )
            .await
            .0 == 200
        }
    );
    assert_ne!(one, two);
    assert_eq!(writes(root).len(), 2);
    assert!(writes(root)[1].contains("Jira C"));
    assert_eq!(store.load(jid).unwrap().status, Status::Sent);

    // A successful HTTP send, and successful CLI send, have equal contract.
    for method in ["http", "cli"] {
        let card = store
            .enqueue_jira_comment("run3", "DEMO-1", method, &findings(), "draft")
            .unwrap();
        let seen = store.show(&card.id).unwrap().expected.unwrap();
        let sent = if method == "http" {
            http(
                port,
                token,
                &format!("/approvals/{}/approve", card.id),
                Some(json!({"expected":seen,"confirmed":true})),
            )
            .await
            .1
        } else {
            ok_json(cli(
                root,
                &["approve", &card.id, "--expected", &seen, "--yes"],
            ))
        };
        assert_eq!(sent["status"], "sent");
    }
    assert_eq!(writes(root).len(), 4);

    // Synthetic upstream accepted the comment, then response was lost. The
    // recorded uncertain card is blocked on every surface, even with old token.
    let failed = store
        .enqueue_jira_comment("run4", "DEMO-1", "maybe sent", &findings(), "draft")
        .unwrap();
    let f_id = failed.id.as_str();
    let f_token = store.show(f_id).unwrap().expected.unwrap();
    std::fs::write(root.join("approval-write-fail"), "fixture").unwrap();
    let failed = tool_ok(rpc(
        root,
        "ted_approvals_approve",
        json!({"id":f_id,"expected":f_token,"confirmed":true}),
    ));
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["uncertain"], true);
    assert_eq!(writes(root).len(), 5);
    std::fs::remove_file(root.join("approval-write-fail")).unwrap();
    let preview = tool_ok(rpc(root, "ted_approvals_show", json!({"id":f_id})));
    assert!(preview["expected"].is_null());
    assert!(
        !cli(root, &["approve", f_id, "--expected", &f_token, "--yes"])
            .status
            .success()
    );
    assert!(
        http(
            port,
            token,
            &format!("/approvals/{f_id}/approve"),
            Some(json!({"expected":f_token,"confirmed":true}))
        )
        .await
        .0 >= 400
    );
    assert_eq!(
        rpc(
            root,
            "ted_approvals_approve",
            json!({"id":f_id,"expected":f_token,"confirmed":true})
        )["isError"],
        true
    );
    assert_eq!(
        tool_ok(rpc(root, "ted_approvals_reject", json!({"id":f_id})))["status"],
        "rejected"
    );
    assert_eq!(writes(root).len(), 5);

    // A lost response on the first PR comment stops the send; later comments
    // are not published and no surface ever replays that uncertain card.
    let mut two_findings = findings();
    two_findings.findings[0].comment = "maybe sent PR first".into();
    two_findings.findings.push(Finding {
        file: "src/main/resources/application.yml".into(),
        line: 2,
        severity: "warn".into(),
        comment: "must never be attempted".into(),
    });
    let card = store
        .enqueue_pr_review(
            "run5",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &two_findings,
            "draft",
            None,
        )
        .await
        .unwrap();
    let before = writes(root).len();
    let exp = store.show(&card.id).unwrap().expected.unwrap();
    std::fs::write(root.join("approval-write-fail"), "fixture").unwrap();
    let out = http(
        port,
        token,
        &format!("/approvals/{}/approve", card.id),
        Some(json!({"expected":exp,"confirmed":true})),
    )
    .await
    .1;
    assert_eq!(out["status"], "failed");
    assert_eq!(out["uncertain"], true);
    let audit = writes(root);
    assert_eq!(audit.len(), before + 1);
    assert!(audit.last().unwrap().contains("maybe sent PR first"));
    assert!(!audit.iter().any(|s| s.contains("must never be attempted")));
    std::fs::remove_file(root.join("approval-write-fail")).unwrap();
    assert!(
        !cli(root, &["approve", &card.id, "--expected", &exp, "--yes"])
            .status
            .success()
    );
    assert!(store.show(&card.id).unwrap().expected.is_none());
    assert_eq!(writes(root).len(), before + 1);

    store.reject(&card.id).unwrap();
    // Exact head changes during the first diff read: the second check under
    // the shared draft lock catches it before posting any comment.
    let moved = store
        .enqueue_pr_review(
            "run6",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &findings(),
            "draft",
            None,
        )
        .await
        .unwrap();
    let exp = store.show(&moved.id).unwrap().expected.unwrap();
    let before = writes(root).len();
    std::fs::write(root.join("approval-head-after-first"), "fixture").unwrap();
    let out = ok_json(cli(
        root,
        &["approve", &moved.id, "--expected", &exp, "--yes"],
    ));
    assert_eq!(out["status"], "failed");
    assert_eq!(out["uncertain"], false);
    assert!(out["error"].as_str().unwrap().contains("new commit"));
    assert_eq!(writes(root).len(), before);
    std::fs::remove_file(root.join("approval-head-after-first")).unwrap();
    store.reject(&moved.id).unwrap();

    // Two confirmed writes, followed by a third comment's preflight failure.
    // The last attempted marker must be clear and the durable published flags
    // must survive. Neither the old token nor a freshly loaded preview can
    // replay the card. Test both a moved head and a failed head read.
    for mode in ["head", "read"] {
        let mut f = findings();
        f.findings[0].comment = format!("distinct {mode} first comment");
        for i in 0..2 {
            f.findings.push(Finding {
                file: format!("fixture-{mode}-{i}.rs"),
                line: 2 + i,
                severity: "warn".into(),
                comment: format!("{mode} third comment {i}"),
            });
        }
        let card = store
            .enqueue_pr_review("partial", "DEMO", "coupon-svc", 42, HEAD, &f, "draft", None)
            .await
            .unwrap();
        let exp = store.show(&card.id).unwrap().expected.unwrap();
        let before = writes(root).len();
        std::fs::write(
            root.join("approval-preflight-after-writes"),
            format!("{}:{mode}", before + 2),
        )
        .unwrap();
        let out = ok_json(cli(
            root,
            &["approve", &card.id, "--expected", &exp, "--yes"],
        ));
        assert_eq!(out["status"], "failed");
        assert_eq!(out["uncertain"], false);
        assert_eq!(out["confirmed_writes"], 2);
        assert_eq!(out["drafts"], 1);
        assert!(out["in_flight"].is_null());
        assert!(
            out["error"]
                .as_str()
                .unwrap()
                .contains("2 yorumun gönderimi doğrulandı")
        );
        assert_eq!(writes(root).len(), before + 2);
        assert!(
            !writes(root)
                .iter()
                .any(|s| s.contains(&format!("{mode} third comment 1")))
        );
        let saved = store.drafts_for(&store.load(&card.id).unwrap()).unwrap();
        assert_eq!(saved.drafts.iter().filter(|d| !d.published).count(), 1);
        assert!(
            saved
                .drafts
                .iter()
                .any(|d| d.published && d.text == format!("{mode} third comment 0"))
        );
        std::fs::remove_file(root.join("approval-preflight-after-writes")).unwrap();
        assert!(store.show(&card.id).unwrap().expected.is_none());
        assert!(
            !cli(root, &["approve", &card.id, "--expected", &exp, "--yes"])
                .status
                .success()
        );
        assert_eq!(writes(root).len(), before + 2);
        store.reject(&card.id).unwrap();
    }

    // Radar's text-only 403 failure is not reliable proof that a write never
    // happened, so the exact sealed card is still blocked from retry.
    let mut opaque = findings();
    opaque.findings[0].comment = "opaque distinct refusal".into();
    let card = store
        .enqueue_pr_review(
            "opaque",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &opaque,
            "draft",
            None,
        )
        .await
        .unwrap();
    let exp = store.show(&card.id).unwrap().expected.unwrap();
    let before = writes(root).len();
    std::fs::write(root.join("approval-write-reject"), "fixture").unwrap();
    let out = ok_json(cli(
        root,
        &["approve", &card.id, "--expected", &exp, "--yes"],
    ));
    assert_eq!(out["status"], "failed");
    assert_eq!(out["uncertain"], true);
    assert_eq!(out["confirmed_writes"], 0);
    assert!(out["error"].as_str().unwrap().contains("HTTP 403"));
    std::fs::remove_file(root.join("approval-write-reject")).unwrap();
    assert!(store.show(&card.id).unwrap().expected.is_none());
    assert!(
        !cli(root, &["approve", &card.id, "--expected", &exp, "--yes"])
            .status
            .success()
    );
    assert_eq!(writes(root).len(), before + 1);
    store.reject(&card.id).unwrap();

    let before = writes(root).len();
    // Actual configured hold sends only that exact nonempty snapshot, once.
    let mut held_finding = findings();
    held_finding.findings[0].comment = "held distinct comment".into();
    let held = store
        .enqueue_pr_review(
            "run7",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &held_finding,
            "auto_with_undo",
            Some(30),
        )
        .await
        .unwrap();
    let later = chrono::Local::now() + chrono::Duration::seconds(31);
    assert!(store.due(chrono::Local::now()).is_empty());
    let due = store.due(later).pop().unwrap();
    assert_eq!(due.id, held.id);
    let parsed = TedConfig::parse(&cfg).unwrap();
    let bridge = ted::radar_bridge::RadarBridge::new(&parsed.radar, root);
    assert_eq!(
        store
            .approve_due(&bridge, &due, later)
            .await
            .unwrap()
            .status,
        Status::Sent
    );
    assert!(store.approve_due(&bridge, &due, later).await.is_err());
    assert_eq!(writes(root).len(), before + 1);

    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

fn pr_cli(root: &Path, args: &[&str]) -> Output {
    ted(root)
        .args(["pr", args[0], "--config"])
        .arg(root.join("ted.toml"))
        .arg("--cwd")
        .arg(root)
        .args(&args[1..])
        .output()
        .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn direct_selected_publication_exact_preview_and_shared_receipt_across_all_surfaces() {
    let _serial = serial().await;
    use chrono::Datelike;
    use ted::prs::{Draft, DraftStore, Drafts};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[jenkins]\nenabled=false\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, &cfg).unwrap();
    let state = root.join("state");
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_owned(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let store = DraftStore::new(&state);
    let approvals = approvals::Store::new(&state);
    let manifest: Value =
        serde_json::from_str(include_str!("../docs/contracts/pr-publication.json")).unwrap();
    let tools = rpc(root, "tools/list", json!({}));
    for op in manifest["operations"].as_array().unwrap() {
        let tool = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == op["mcp"])
            .unwrap();
        assert_eq!(tool["inputSchema"]["required"], op["mcp_required"]);
    }
    let help = ted(root)
        .args(["pr", "publish", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success() && String::from_utf8_lossy(&help.stdout).contains("--expected"));
    let base = "/prs/DEMO/coupon-svc/42/drafts";
    let preview_path = format!("{base}/publish-preview");
    let publish_path = format!("{base}/publish");
    let draft = |text: &str| Draft {
        severity: "Öneri".into(),
        path: "src/main/resources/application.yml".into(),
        line: 2,
        text: text.into(),
        published: false,
    };
    let original = Drafts {
        head: HEAD.into(),
        drafts: vec![
            draft("direct first"),
            draft("direct second"),
            draft("direct untouched"),
        ],
    };
    store.save("DEMO", "coupon-svc", 42, &original).unwrap();
    let cli_preview = || {
        ok_json(pr_cli(
            root,
            &[
                "publish-preview",
                "DEMO",
                "coupon-svc",
                "42",
                "--indexes",
                "1,0",
            ],
        ))
    };
    let mcp_preview = |indexes: Value| {
        rpc(
            root,
            "ted_pr_publish_preview",
            json!({"project":"DEMO","repo":"coupon-svc","pr":42,"indexes":indexes}),
        )
    };
    let preview = cli_preview();
    assert_eq!(preview, tool_ok(mcp_preview(json!([0, 1]))));
    let (status, http_preview) =
        http(port, token, &preview_path, Some(json!({"indexes":[1,0]}))).await;
    assert_eq!(status, 200, "{http_preview}");
    assert_eq!(preview, http_preview);
    assert_eq!(preview["head"], HEAD);
    assert_eq!(
        preview["target"],
        "1111111111111111111111111111111111111111"
    );
    assert_eq!(preview["indexes"], json!([0, 1]));
    assert_eq!(preview["comments"][0]["text"], "**Öneri**: direct first");
    assert_eq!(preview["comments"][0]["line_type"], "ADDED");
    let expected = preview["expected"].as_str().unwrap();
    assert!(writes(root).is_empty());
    // All old bypasses or missing explicit approved token are rejected.
    assert!(
        !pr_cli(
            root,
            &[
                "publish",
                "DEMO",
                "coupon-svc",
                "42",
                "--indexes",
                "0,1",
                "--yes"
            ]
        )
        .status
        .success()
    );
    assert!(
        !pr_cli(
            root,
            &[
                "publish",
                "DEMO",
                "coupon-svc",
                "42",
                "--indexes",
                "0,1",
                "--expected",
                expected
            ]
        )
        .status
        .success()
    );
    assert_eq!(
        rpc(
            root,
            "ted_pr_publish",
            json!({"project":"DEMO","repo":"coupon-svc","pr":42,"indexes":[0,1],"confirmed":true})
        )["isError"],
        true
    );
    assert_eq!(
        rpc(
            root,
            "ted_pr_publish",
            json!({"project":"DEMO","repo":"coupon-svc","pr":42,"indexes":[0,1],"expected":expected,"confirmed":false})
        )["isError"],
        true
    );
    assert_ne!(
        http(port, token, &publish_path, Some(json!({"indexes":[0,1]})))
            .await
            .0,
        200
    );
    let request = || json!({"indexes":[0,1],"expected":expected,"confirmed":true});
    // Out-of-band edit and reordered draft list cannot legitimize a stale preview.
    let mut changed = original.clone();
    changed.drafts[0].text = "edited behind preview".into();
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &changed)
        .unwrap();
    assert_ne!(
        http(port, token, &publish_path, Some(request())).await.0,
        200
    );
    changed = original.clone();
    changed.drafts.swap(0, 1);
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &changed)
        .unwrap();
    assert!(
        !pr_cli(
            root,
            &[
                "publish",
                "DEMO",
                "coupon-svc",
                "42",
                "--indexes",
                "0,1",
                "--expected",
                expected,
                "--yes"
            ]
        )
        .status
        .success()
    );
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &original)
        .unwrap();
    assert_ne!(
        http(
            port,
            token,
            &publish_path,
            Some(json!({"indexes":[0],"expected":expected,"confirmed":true}))
        )
        .await
        .0,
        200
    );
    assert_eq!(mcp_preview(json!([0, 0]))["isError"], true);
    // Source and target drift both fail before any POST.
    std::fs::write(root.join("approval-head-after-first"), "yes").unwrap();
    std::fs::write(root.join("approval-head-probed"), "yes").unwrap();
    assert_ne!(
        http(port, token, &publish_path, Some(request())).await.0,
        200
    );
    std::fs::remove_file(root.join("approval-head-after-first")).unwrap();
    std::fs::write(root.join("approval-target-moved"), "yes").unwrap();
    assert_ne!(
        http(port, token, &publish_path, Some(request())).await.0,
        200
    );
    std::fs::remove_file(root.join("approval-target-moved")).unwrap();
    let lock = store.try_lock("demo", "COUPON-SVC", 42).unwrap().unwrap();
    assert_ne!(
        http(port, token, &publish_path, Some(request())).await.0,
        200
    );
    assert!(
        !pr_cli(
            root,
            &[
                "publish",
                "DEMO",
                "coupon-svc",
                "42",
                "--indexes",
                "0,1",
                "--expected",
                expected,
                "--yes"
            ]
        )
        .status
        .success()
    );
    assert_eq!(mcp_preview(json!([0]))["isError"], true);
    assert!(
        store
            .save_from_screen("DEMO", "coupon-svc", 42, &original)
            .is_err()
    );
    drop(lock);
    assert!(writes(root).is_empty());

    // Exact preview can cross CLI -> MCP apply, selected only; queue can't
    // resend confirmed exact content by preparing another duplicate draft.
    let sent = tool_ok(rpc(
        root,
        "ted_pr_publish",
        json!({"project":"DEMO","repo":"coupon-svc","pr":42,"indexes":[1,0],"expected":expected,"confirmed":true}),
    ));
    assert_eq!(sent["errors"], json!([]));
    assert_eq!(writes(root).len(), 2);
    assert!(writes(root)[0].contains("direct first") && writes(root)[1].contains("direct second"));
    assert_eq!(sent["drafts"]["drafts"][2]["published"], false);
    assert_ne!(
        http(port, token, &publish_path, Some(request())).await.0,
        200
    );
    let mut f = findings();
    f.findings[0].comment = "direct first".into();
    f.findings[0].severity = "warn".into();
    let q = approvals
        .enqueue_pr_review(
            "direct-confirmed-replay",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let seen = approvals.show(&q.id).unwrap().expected.unwrap();
    let before = writes(root).len();
    let out = ok_json(cli(root, &["approve", &q.id, "--expected", &seen, "--yes"]));
    assert_eq!(out["status"], "failed");
    assert_eq!(writes(root).len(), before);
    approvals.reject(&q.id).unwrap();

    // A direct batch stops at the first uncertain write. Previous confirmed
    // comments remain published. New preview and #88 queue cannot replay it.
    let partial = Drafts {
        head: HEAD.into(),
        drafts: vec![
            draft("direct partial first"),
            draft("direct uncertain second"),
            draft("direct never third"),
        ],
    };
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &partial)
        .unwrap();
    let preview = tool_ok(mcp_preview(json!([0, 1, 2])));
    let expected = preview["expected"].as_str().unwrap();
    std::fs::write(
        root.join("approval-write-fail-after"),
        (before + 2).to_string(),
    )
    .unwrap();
    let out = ok_json(pr_cli(
        root,
        &[
            "publish",
            "DEMO",
            "coupon-svc",
            "42",
            "--indexes",
            "0,1,2",
            "--expected",
            expected,
            "--yes",
        ],
    ));
    assert!(!out["errors"].as_array().unwrap().is_empty());
    assert_eq!(out["drafts"]["drafts"][0]["published"], true);
    assert_eq!(out["drafts"]["drafts"][1]["published"], false);
    assert_eq!(out["drafts"]["drafts"][2]["published"], false);
    assert_eq!(writes(root).len(), before + 2);
    std::fs::remove_file(root.join("approval-write-fail-after")).unwrap();
    assert_eq!(mcp_preview(json!([1]))["isError"], true);
    f.findings[0].comment = "direct uncertain second".into();
    let q = approvals
        .enqueue_pr_review(
            "direct-uncertain-replay",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let seen = approvals.show(&q.id).unwrap().expected.unwrap();
    let failed = ok_json(cli(root, &["approve", &q.id, "--expected", &seen, "--yes"]));
    assert_eq!(failed["status"], "failed");
    assert_eq!(writes(root).len(), before + 2);
    approvals.reject(&q.id).unwrap();

    // Distinct raw drafts on absent files downgrade to the same general
    // PR payload. Both a duplicated selection and cross-path replay fail.
    let mut general = draft("general identical text");
    general.path = "absent/a".into();
    let mut other = general.clone();
    other.path = "absent/b".into();
    let general_drafts = Drafts {
        head: HEAD.into(),
        drafts: vec![general, other],
    };
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &general_drafts)
        .unwrap();
    assert_eq!(mcp_preview(json!([0, 1]))["isError"], true);
    let pv = tool_ok(mcp_preview(json!([0])));
    assert_eq!(pv["comments"][0]["path"], "");
    assert_eq!(pv["comments"][0]["line"], 0);
    std::fs::write(root.join("approval-write-fail"), "yes").unwrap();
    let result = tool_ok(rpc(
        root,
        "ted_pr_publish",
        json!({"project":"DEMO","repo":"coupon-svc","pr":42,"indexes":[0],"expected":pv["expected"],"confirmed":true}),
    ));
    assert!(!result["errors"].as_array().unwrap().is_empty());
    std::fs::remove_file(root.join("approval-write-fail")).unwrap();
    assert_eq!(writes(root).len(), before + 3);
    // Another CLI/MCP process and #88 queue cannot repeat actual payload.
    assert_eq!(mcp_preview(json!([1]))["isError"], true);
    f.findings[0].file = "absent/b".into();
    f.findings[0].comment = "general identical text".into();
    let q = approvals
        .enqueue_pr_review(
            "general-uncertain-replay",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let seen = approvals.show(&q.id).unwrap().expected.unwrap();
    let failed = ok_json(cli(root, &["approve", &q.id, "--expected", &seen, "--yes"]));
    assert_eq!(failed["status"], "failed");
    assert_eq!(writes(root).len(), before + 3);
    approvals.reject(&q.id).unwrap();

    // Genuine queue uncertainty must also block direct publication and
    // survive a fresh process (including legacy cards with no exact ledger).
    f.findings[0].comment = "queue uncertain fresh".into();
    f.findings[0].file = "src/main/resources/application.yml".into();
    let q = approvals
        .enqueue_pr_review(
            "queue-uncertain",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let seen = approvals.show(&q.id).unwrap().expected.unwrap();
    std::fs::write(root.join("approval-write-fail"), "yes").unwrap();
    let failed = ok_json(cli(root, &["approve", &q.id, "--expected", &seen, "--yes"]));
    assert_eq!(failed["uncertain"], true);
    std::fs::remove_file(root.join("approval-write-fail")).unwrap();
    let pending = store
        .load("DEMO", "coupon-svc", 42)
        .unwrap()
        .drafts
        .iter()
        .position(|d| !d.published)
        .unwrap();
    assert_eq!(mcp_preview(json!([pending]))["isError"], true);
    // Explicit reconciliation/rejection of a ledger-backed card allows a
    // different review. It never unblocks the exact attempted payload.
    approvals.reject(&q.id).unwrap();
    assert_eq!(mcp_preview(json!([pending]))["isError"], true);
    let distinct = Drafts {
        head: HEAD.into(),
        drafts: vec![draft("new distinct after reconciliation")],
    };
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &distinct)
        .unwrap();
    assert_eq!(mcp_preview(json!([0]))["isError"], false);

    // Simulate pre-ledger legacy uncertainty. No receipt can identify its
    // remote payload, so even a rejected card remains direct fail-closed.
    f.findings[0].comment = "legacy uncertain unknown".into();
    let mut legacy = approvals
        .enqueue_pr_review(
            "legacy-uncertain",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    legacy.status = Status::Failed;
    legacy.uncertain = true;
    std::fs::write(
        state.join(format!("approvals/{}.json", legacy.id)),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    approvals.reject(&legacy.id).unwrap();
    store
        .save_from_screen("DEMO", "coupon-svc", 42, &distinct)
        .unwrap();
    assert_eq!(mcp_preview(json!([0]))["isError"], true);
    assert_eq!(writes(root).len(), before + 4);
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_ledger_failure_before_dispatch_does_not_mislabel_queue_write() {
    let _serial = serial().await;
    use chrono::Datelike;
    use ted::prs::DraftStore;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[pr_gate]\nenabled=false\n[jenkins]\nenabled=false\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, &cfg).unwrap();
    let state = root.join("state");
    let store = approvals::Store::new(&state);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_owned(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let ledger_tmp = state.join("reviews/demo__coupon-svc__42.publication.tmp");
    let mut f = findings();
    f.findings[0].comment = "first local receipt failure".into();
    let card = store
        .enqueue_pr_review(
            "first-local-failure",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let expected = store.show(&card.id).unwrap().expected.unwrap();
    std::fs::create_dir(&ledger_tmp).unwrap();
    let failed = ok_json(cli(
        root,
        &["approve", &card.id, "--expected", &expected, "--yes"],
    ));
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["uncertain"], false);
    assert_eq!(failed["confirmed_writes"], 0);
    assert!(failed["in_flight"].is_null());
    assert_eq!(failed["snapshot"], expected);
    assert!(failed["error"].as_str().unwrap().contains("not dispatched"));
    assert!(writes(root).is_empty());
    // Fresh read + explicit new authorization may retry in this fixture:
    // no attempt ledger was persisted, not because failure was called safe.
    std::fs::remove_dir(&ledger_tmp).unwrap();
    let reviewed = store.show(&card.id).unwrap().expected.unwrap();
    assert_eq!(reviewed, expected);
    let sent = tool_ok(rpc(
        root,
        "ted_approvals_approve",
        json!({"id":card.id,"expected":reviewed,"confirmed":true}),
    ));
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["confirmed_writes"], 1);
    assert_eq!(writes(root).len(), 1);

    // Fail writing second local intent only after the first confirmed
    // comment already has a shared ledger and #88 card receipt.
    f.findings[0].comment = "partial confirmed before disk failure".into();
    f.findings.push(Finding {
        file: "src/main/resources/application.yml".into(),
        line: 2,
        severity: "warn".into(),
        comment: "second must not dispatch".into(),
    });
    let partial = store
        .enqueue_pr_review(
            "second-local-failure",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let expected = store.show(&partial.id).unwrap().expected.unwrap();
    std::fs::write(root.join("approval-ledger-obstruct-after"), "2").unwrap();
    let (status, failed) = http(
        port,
        token,
        &format!("/approvals/{}/approve", partial.id),
        Some(json!({"expected":expected,"confirmed":true})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["uncertain"], false);
    assert_eq!(failed["confirmed_writes"], 1);
    assert_eq!(failed["drafts"], 1);
    assert_eq!(failed["snapshot"], expected);
    assert!(failed["in_flight"].is_null());
    assert!(failed["error"].as_str().unwrap().contains("not dispatched"));
    assert_eq!(writes(root).len(), 2);
    assert!(writes(root)[1].contains("partial confirmed"));
    assert!(
        !writes(root)
            .iter()
            .any(|x| x.contains("second must not dispatch"))
    );
    let stored = DraftStore::new(&state)
        .load("DEMO", "coupon-svc", 42)
        .unwrap();
    assert!(
        stored
            .drafts
            .iter()
            .any(|d| d.published && d.text == "partial confirmed before disk failure")
    );
    assert!(
        stored
            .drafts
            .iter()
            .any(|d| !d.published && d.text == "second must not dispatch")
    );
    std::fs::remove_file(root.join("approval-ledger-obstruct-after")).unwrap();
    std::fs::remove_dir(&ledger_tmp).unwrap();
    assert!(
        store.show(&partial.id).unwrap().expected.is_none(),
        "partly confirmed original seal cannot be replayed"
    );
    assert!(
        !cli(
            root,
            &["approve", &partial.id, "--expected", &expected, "--yes"]
        )
        .status
        .success()
    );
    assert_eq!(writes(root).len(), 2);
    store.reject(&partial.id).unwrap();

    // A real post whose response is lost is still uncertain; never clear it.
    f.findings.truncate(1);
    f.findings[0].comment = "real lost response after local receipt".into();
    let lost = store
        .enqueue_pr_review(
            "actual-response-lost",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &f,
            "draft",
            None,
        )
        .await
        .unwrap();
    let expected = store.show(&lost.id).unwrap().expected.unwrap();
    std::fs::write(root.join("approval-write-fail"), "yes").unwrap();
    let failed = ok_json(cli(
        root,
        &["approve", &lost.id, "--expected", &expected, "--yes"],
    ));
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["uncertain"], true);
    assert_eq!(writes(root).len(), 3);
    std::fs::remove_file(root.join("approval-write-fail")).unwrap();
    assert!(store.show(&lost.id).unwrap().expected.is_none());
    assert!(
        !cli(
            root,
            &["approve", &lost.id, "--expected", &expected, "--yes"]
        )
        .status
        .success()
    );
    assert_eq!(writes(root).len(), 3);
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn direct_pr_approval_preview_lock_and_replay_across_surfaces() {
    let _serial = serial().await;
    use chrono::Datelike;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[prs]\nuser_slug='me'\n[pr_gate]\nenabled=false\nworkdays=[1,2,3,4,5,6,7]\npoll_window_start='00:00'\npoll_window_end='24:00'\n[[pr_gate.rules]]\nid='fixture'\ntarget_pattern='^release/'\ndecision='auto_approve'\nlimits={{max_files=100,max_changed_lines=100}}\n[jenkins]\nenabled=false\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let cfg_path = root.join("ted.toml");
    std::fs::write(&cfg_path, &cfg).unwrap();
    let state = root.join("state");
    let (tx, rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path: cfg_path.clone(),
            radar_cwd: root.to_owned(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let target = json!({"project":"DEMO","repo":"coupon-svc","pr":42});
    let path = "/prs/DEMO/coupon-svc/42";
    let preview_path = format!("{path}/approve-preview");
    let apply_path = format!("{path}/approve");
    let preview = || {
        ok_json(pr_cli(
            root,
            &["approve-preview", "DEMO", "coupon-svc", "42"],
        ))
    };
    let writes = || {
        std::fs::read_to_string(root.join("pr-approve-writes"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let set = |s: &str| std::fs::write(root.join(s), "yes").unwrap();
    let remove = |s: &str| std::fs::remove_file(root.join(s)).unwrap();
    let contract: Value =
        serde_json::from_str(include_str!("../docs/contracts/pr-approval.json")).unwrap();
    let tools = rpc(root, "tools/list", json!({}));
    for operation in contract["operations"].as_array().unwrap() {
        let tool = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == operation["mcp"])
            .unwrap();
        assert_eq!(tool["inputSchema"]["required"], operation["mcp_required"]);
    }
    assert!(
        String::from_utf8_lossy(
            &ted(root)
                .args(["pr", "approve", "--help"])
                .output()
                .unwrap()
                .stdout
        )
        .contains("--expected")
    );
    let first = preview();
    let exp = expected(&first);
    assert_eq!(
        first,
        tool_ok(rpc(root, "ted_pr_approve_preview", target.clone()))
    );
    assert_eq!(
        (200, first.clone()),
        http(port, token, &preview_path, None).await
    );
    assert_eq!(first["identity"]["source"], HEAD);
    assert_eq!(first["identity"]["actor"], "me");
    assert_eq!(first["eligible"], true);
    assert_eq!(writes(), 0);
    assert!(
        !pr_cli(root, &["approve", "DEMO", "coupon-svc", "42", "--yes"])
            .status
            .success()
    );
    assert!(
        !pr_cli(
            root,
            &["approve", "DEMO", "coupon-svc", "42", "--expected", &exp]
        )
        .status
        .success()
    );
    assert!(http(port, token, &apply_path, Some(json!({}))).await.0 >= 400);
    for args in [
        json!({"project":"DEMO","repo":"coupon-svc","pr":42,"confirmed":true}),
        json!({"project":"DEMO","repo":"coupon-svc","pr":42,"confirmed":false,"expected":exp}),
    ] {
        assert_eq!(rpc(root, "ted_pr_approve", args)["isError"], true);
    }
    for marker in [
        "pr-approve-source-moved",
        "approval-target-moved",
        "pr-approve-wrong-actor",
        "pr-approve-old-radar",
        "pr-approve-blocked",
    ] {
        set(marker);
        assert!(
            !pr_cli(
                root,
                &[
                    "approve",
                    "DEMO",
                    "coupon-svc",
                    "42",
                    "--expected",
                    &exp,
                    "--yes"
                ]
            )
            .status
            .success(),
            "{marker}"
        );
        remove(marker);
    }
    assert_eq!(writes(), 0);
    // A legitimate denial is explained identically through all three
    // entry points, not collapsed to a generic "identity or conditions".
    set("pr-approve-blocked");
    let denied = preview();
    assert_eq!(denied["eligible"], false);
    assert!(denied["message"].as_str().unwrap().contains("token owner"));
    assert_eq!(
        denied,
        tool_ok(rpc(root, "ted_pr_approve_preview", target.clone()))
    );
    assert_eq!(
        (200, denied.clone()),
        http(port, token, &preview_path, None).await
    );
    let blocked_apply = pr_cli(
        root,
        &[
            "approve",
            "DEMO",
            "coupon-svc",
            "42",
            "--expected",
            &expected(&denied),
            "--yes",
        ],
    );
    assert!(!blocked_apply.status.success());
    assert!(String::from_utf8_lossy(&blocked_apply.stderr).contains("token owner"));
    assert_eq!(writes(), 0);
    remove("pr-approve-blocked");
    // Already approved, without reviewed-commit evidence, is observation, not TED provenance.
    set("review-approved");
    let seen = preview();
    assert_eq!(seen["already_approved"], true);
    let observed = ok_json(pr_cli(
        root,
        &[
            "approve",
            "DEMO",
            "coupon-svc",
            "42",
            "--expected",
            &expected(&seen),
            "--yes",
        ],
    ));
    assert_eq!(observed["observed"], true);
    assert_eq!(observed["revision_verified"], false);
    remove("review-approved");
    assert_eq!(writes(), 0);
    // No force or build bypass in automatic mode, but manual human review is allowed.
    set("pr-approve-build-failed");
    let built = preview();
    assert_eq!(built["eligible"], true);
    assert_eq!(built["validation"]["checks"][0]["status"], "fail");
    let gate = ted(root)
        .args(["pr", "gate", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .output()
        .unwrap();
    assert!(
        gate.status.success(),
        "{}",
        String::from_utf8_lossy(&gate.stderr)
    );
    assert_eq!(writes(), 0);
    // Final pre-dispatch rejection is typed; no receipt uncertainty or write.
    set("pr-approve-final-moved");
    let denied = ok_json(pr_cli(
        root,
        &[
            "approve",
            "DEMO",
            "coupon-svc",
            "42",
            "--expected",
            &expected(&built),
            "--yes",
        ],
    ));
    assert_eq!(denied["dispatched"], false);
    assert_eq!(writes(), 0);
    remove("pr-approve-final-moved");
    // Radar knows a final read 503 occurred before any PUT: typed exact
    // no-dispatch does not poison the ledger. A new explicit preview can retry.
    set("pr-approve-final-read-5xx");
    let denied = ok_json(pr_cli(
        root,
        &[
            "approve",
            "DEMO",
            "coupon-svc",
            "42",
            "--expected",
            &expected(&built),
            "--yes",
        ],
    ));
    assert_eq!(denied["eligible"], false);
    assert_eq!(denied["dispatched"], false);
    assert!(denied["message"].as_str().unwrap().contains("503"));
    assert_eq!(writes(), 0);
    remove("pr-approve-final-read-5xx");
    let built = preview();
    assert_eq!(built["eligible"], true);
    // Hold the shared lock as a different CLI process would while the daemon and MCP refuse.
    let claim = ted::pr_approval::claim(&state).unwrap();
    assert!(
        http(
            port,
            token,
            &apply_path,
            Some(json!({"expected":expected(&built),"confirmed":true}))
        )
        .await
        .0 >= 400
    );
    assert_eq!(
        rpc(
            root,
            "ted_pr_approve",
            json!({"project":"DEMO","repo":"coupon-svc","pr":42,"expected":expected(&built),"confirmed":true})
        )["isError"],
        true
    );
    let gate = ted(root)
        .args(["pr", "gate", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .output()
        .unwrap();
    assert!(!gate.status.success());
    assert_eq!(writes(), 0);
    drop(claim);
    // Explicit HTTP apply, manual before build succeeds. While the actual
    // fake upstream dispatch is in progress, a separate CLI gate must refuse.
    set("pr-approve-slow");
    let token2 = token.to_owned();
    let apply_path2 = apply_path.clone();
    let body = json!({"expected":expected(&built),"confirmed":true});
    let running = tokio::spawn(async move { http(port, &token2, &apply_path2, Some(body)).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while writes() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let gate = ted(root)
        .args(["pr", "gate", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .output()
        .unwrap();
    assert!(!gate.status.success());
    assert_eq!(writes(), 1);
    let (code, sent) = running.await.unwrap();
    remove("pr-approve-slow");
    assert_eq!(code, 200);
    assert_eq!(sent["dispatched"], true);
    assert_eq!(sent["revision_verified"], true);
    assert_eq!(writes(), 1);
    let history = ted::pr_gate::Store::new(&state).load().history;
    assert_eq!(history[0].source.as_deref(), Some("manual"));
    assert_eq!(history[0].commit.as_deref(), Some(HEAD));
    // Unapproving out of band does not reopen the same source via auto, CLI or case alias.
    remove("review-approved");
    remove("pr-approve-build-failed");
    assert_eq!(
        rpc(
            root,
            "ted_pr_approve_preview",
            json!({"project":"demo","repo":"coupon-svc","pr":42})
        )["isError"],
        true
    );
    assert!(
        !pr_cli(
            root,
            &[
                "approve",
                "DEMO",
                "coupon-svc",
                "42",
                "--expected",
                &exp,
                "--yes"
            ]
        )
        .status
        .success()
    );
    let gate = ted(root)
        .args(["pr", "gate", "--config"])
        .arg(&cfg_path)
        .arg("--cwd")
        .arg(root)
        .output()
        .unwrap();
    assert!(gate.status.success());
    assert_eq!(writes(), 1);
    // A fresh changed source may be explicitly reviewed, but a lost response blocks all future heads.
    set("pr-approve-source-moved");
    let new = preview();
    set("pr-approve-lost");
    assert_eq!(
        rpc(
            root,
            "ted_pr_approve",
            json!({"project":"DEMO","repo":"coupon-svc","pr":42,"expected":expected(&new),"confirmed":true})
        )["isError"],
        true
    );
    assert_eq!(writes(), 2);
    remove("pr-approve-lost");
    remove("review-approved");
    remove("pr-approve-source-moved");
    assert_eq!(rpc(root, "ted_pr_approve_preview", target)["isError"], true);
    assert!(
        !pr_cli(
            root,
            &[
                "approve",
                "DEMO",
                "coupon-svc",
                "42",
                "--expected",
                &exp,
                "--yes"
            ]
        )
        .status
        .success()
    );
    assert_eq!(writes(), 2);
    let _ = stop_tx.send(());
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn automatic_exact_gate_receipt_blocks_manual_retry_and_lost_auto() {
    let _serial = serial().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let config = root.join("ted.toml");
    let text = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nstate_dir='state'\n[workflows]\ndirectory='workflows'\n[prs]\nuser_slug='me'\n[pr_gate]\nenabled=false\nworkdays=[1,2,3,4,5,6,7]\npoll_window_start='00:00'\npoll_window_end='24:00'\n[[pr_gate.rules]]\nid='fixture'\ntarget_pattern='^release/'\ndecision='auto_approve'\nlimits={{max_files=100,max_changed_lines=100}}\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    std::fs::write(&config, text).unwrap();
    let gate = || {
        ted(root)
            .args(["pr", "gate", "--config"])
            .arg(&config)
            .arg("--cwd")
            .arg(root)
            .output()
            .unwrap()
    };
    let writes = || {
        std::fs::read_to_string(root.join("pr-approve-writes"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let out = gate();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let state = root.join("state");
    let g = ted::pr_gate::Store::new(&state).load();
    assert_eq!(
        writes(),
        1,
        "gate output: {} state: {:?}",
        String::from_utf8_lossy(&out.stdout),
        g
    );
    assert_eq!(g.history[0].source.as_deref(), Some("automatic"));
    assert_eq!(g.history[0].commit.as_deref(), Some(HEAD));
    std::fs::remove_file(root.join("review-approved")).unwrap();
    assert!(
        !pr_cli(root, &["approve-preview", "demo", "coupon-svc", "42"])
            .status
            .success()
    );
    assert!(gate().status.success());
    assert_eq!(writes(), 1);
    std::fs::write(root.join("pr-approve-source-moved"), "yes").unwrap();
    std::fs::write(root.join("pr-approve-lost"), "yes").unwrap();
    assert!(gate().status.success());
    assert_eq!(writes(), 2);
    std::fs::remove_file(root.join("review-approved")).unwrap();
    std::fs::remove_file(root.join("pr-approve-lost")).unwrap();
    assert!(gate().status.success());
    assert!(
        !pr_cli(root, &["approve-preview", "DEMO", "coupon-svc", "42"])
            .status
            .success()
    );
    assert_eq!(writes(), 2);
}

#[tokio::test]
async fn automatic_gate_rechecks_complete_policy_evidence_after_preview() {
    let _serial = serial().await;
    for (scenario, expected_writes) in [
        ("unchanged", 1),
        ("removed", 0),
        ("replaced", 0),
        ("edited", 0),
        ("incomplete", 0),
        ("wrong_diff_head", 0),
        ("diff_changed", 0),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let fake = radar(root);
        let config = root.join("ted.toml");
        std::fs::write(root.join("pr-policy-comment"), scenario).unwrap();
        let text = format!(
            "version=1\n[radar]\nexecutable={}\n[daemon]\nstate_dir='state'\n[workflows]\ndirectory='workflows'\n[prs]\nuser_slug='me'\n[pr_gate]\nenabled=false\nworkdays=[1,2,3,4,5,6,7]\npoll_window_start='00:00'\npoll_window_end='24:00'\n[[pr_gate.rules]]\nid='fixture'\ntarget_pattern='^release/'\ndecision='auto_approve'\ncomment={{author_pattern='^ai-reviewer$',text_pattern='^approve$'}}\nlimits={{max_files=100,max_changed_lines=100}}\n",
            toml::Value::String(fake.to_string_lossy().into_owned())
        );
        std::fs::write(&config, text).unwrap();
        let out = ted(root)
            .args(["pr", "gate", "--config"])
            .arg(&config)
            .arg("--cwd")
            .arg(root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{scenario}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let writes = std::fs::read_to_string(root.join("pr-approve-writes"))
            .unwrap_or_default()
            .lines()
            .count();
        assert_eq!(
            writes,
            expected_writes,
            "{scenario}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let checked = std::fs::read_to_string(root.join("pr-approve-checks")).unwrap_or_default();
        if scenario != "incomplete" {
            assert!(
                checked.contains("automatic true"),
                "{scenario} did not reach preflight"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn automatic_gate_closed_window_denies_cli_and_http_but_manual_and_dry_run_work() {
    let _serial = serial().await;
    use chrono::Datelike;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let other_day = (chrono::Local::now().weekday().num_days_from_monday() + 3) % 7 + 1;
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nworkdays=[{other_day}]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[deploy]\nenabled=false\n[prs]\nuser_slug='me'\n[pr_gate]\nenabled=true\nworkdays=[{other_day}]\npoll_window_start='00:00'\npoll_window_end='24:00'\n[[pr_gate.rules]]\nid='fixture'\ntarget_pattern='^release/'\ndecision='auto_approve'\nlimits={{max_files=100,max_changed_lines=100}}\n[jenkins]\nenabled=false\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let config_path = root.join("ted.toml");
    std::fs::write(&config_path, &cfg).unwrap();
    let state_dir = root.join("state");
    let (tx, rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path,
            radar_cwd: root.to_owned(),
            state_dir: state_dir.clone(),
            open_browser: false,
            keep_session: false,
        },
        tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let count = || {
        std::fs::read_to_string(root.join("pr-approve-writes"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let (status, view) = http(port, token, "/pr-gate", None).await;
    assert_eq!(status, 200);
    assert_eq!(view["on"], true);
    assert_eq!(view["schedule"]["allowed_now"], false);
    assert_eq!(view["schedule"]["workdays"], json!([other_day]));
    assert_eq!(view["schedule"]["end"], "24:00");
    let (status, denied) = http(port, token, "/pr-gate/run", Some(json!({}))).await;
    assert_eq!(status, 400, "{denied}");
    let closed = pr_cli(root, &["gate"]);
    assert!(!closed.status.success());
    assert!(String::from_utf8_lossy(&closed.stderr).contains("zaman aralığı dışında"));
    assert_eq!(count(), 0);
    assert!(
        ted::pr_gate::Store::new(&state_dir)
            .load()
            .checked_at
            .is_none()
    );
    let dry = ok_json(pr_cli(root, &["gate", "--dry-run"]));
    assert_eq!(dry[0]["status"], "would_approve");
    assert_eq!(count(), 0);
    let preview = ok_json(pr_cli(
        root,
        &["approve-preview", "DEMO", "coupon-svc", "42"],
    ));
    assert_eq!(preview["eligible"], true);
    let result = ok_json(pr_cli(
        root,
        &[
            "approve",
            "DEMO",
            "coupon-svc",
            "42",
            "--expected",
            &expected(&preview),
            "--yes",
        ],
    ));
    assert_eq!(result["approved"], true);
    assert_eq!(count(), 1);
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn exact_malformed_write_receipts_block_retry_and_provenance() {
    let _serial = serial().await;
    for scenario in [
        "pr-approve-conflicting-flag",
        "pr-approve-malformed-flag",
        "pr-approve-malformed-commit",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let fake = radar(root);
        let cfg = format!(
            "version=1\n[radar]\nexecutable={}\n[daemon]\nstate_dir='state'\n[workflows]\ndirectory='workflows'\n[prs]\nuser_slug='me'\n",
            toml::Value::String(fake.to_string_lossy().into_owned())
        );
        std::fs::write(root.join("ted.toml"), cfg).unwrap();
        let preview = ok_json(pr_cli(
            root,
            &["approve-preview", "DEMO", "coupon-svc", "42"],
        ));
        let exp = expected(&preview);
        std::fs::write(root.join(scenario), "yes").unwrap();
        let apply = || {
            pr_cli(
                root,
                &[
                    "approve",
                    "DEMO",
                    "coupon-svc",
                    "42",
                    "--expected",
                    &exp,
                    "--yes",
                ],
            )
        };
        let out = apply();
        assert!(
            !out.status.success(),
            "{scenario}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let writes = || {
            std::fs::read_to_string(root.join("pr-approve-writes"))
                .unwrap()
                .lines()
                .count()
        };
        assert_eq!(writes(), 1);
        let ledger: Value = serde_json::from_slice(
            &std::fs::read(root.join("state/pr-approval-receipts.json")).unwrap(),
        )
        .unwrap();
        let entries = ledger["receipts"].as_object().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.values().next().unwrap()["status"], "attempted");
        assert!(
            ted::pr_gate::Store::new(&root.join("state"))
                .load()
                .history
                .is_empty()
        );
        std::fs::remove_file(root.join(scenario)).unwrap();
        std::fs::remove_file(root.join("review-approved")).unwrap();
        assert!(!apply().status.success());
        assert_eq!(writes(), 1);
        std::fs::write(root.join("pr-approve-source-moved"), "yes").unwrap();
        assert_eq!(
            rpc(
                root,
                "ted_pr_approve_preview",
                json!({"project":"DEMO","repo":"coupon-svc","pr":42})
            )["isError"],
            true
        );
        assert_eq!(writes(), 1);
    }
}

/// A pass that waited for the one before it must not start once the daemon is stopping.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_gate_pass_does_not_start_while_stopping() {
    let _serial = serial().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fake = radar(root);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg = format!(
        "version=1\n[radar]\nexecutable={}\n[daemon]\nport={port}\nstate_dir='state'\n[workflows]\ndirectory='workflows'\nrunner=false\n[worklog]\nauto_send=false\nnotify=false\n[update]\nenabled=false\n[prs]\nuser_slug='me'\n[pr_gate]\nenabled=false\nnotify=false\nworkdays=[1,2,3,4,5,6,7]\npoll_window_start='00:00'\npoll_window_end='24:00'\n[[pr_gate.rules]]\nid='fixture'\ntarget_pattern='^release/'\ndecision='auto_approve'\nlimits={{max_files=100,max_changed_lines=100}}\n",
        toml::Value::String(fake.to_string_lossy().into_owned())
    );
    let config_path = root.join("ted.toml");
    std::fs::write(&config_path, &cfg).unwrap();
    std::fs::write(root.join("pr-approve-slow"), "3000").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&cfg).unwrap(),
            config_path,
            radar_cwd: root.to_owned(),
            state_dir: root.join("state"),
            open_browser: false,
            keep_session: false,
        },
        tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1.to_string();
    let pass = || {
        let token = token.clone();
        tokio::spawn(async move { http(port, &token, "/pr-gate/run", Some(json!({}))).await })
    };
    let first = pass();
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !root.join("pr-approve-writes").exists() {
        assert!(
            std::time::Instant::now() < until,
            "the first pass never approved"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let reads = || std::fs::read_to_string(root.join("dashboard-reads")).unwrap();
    let before = reads();
    let second = pass();
    tokio::time::sleep(Duration::from_millis(500)).await;
    stop_tx.send(()).unwrap();
    assert_eq!(first.await.unwrap().0, 200, "a running pass finishes");
    let (status, body) = second.await.unwrap();
    assert_eq!(status, 502, "{body}");
    assert!(body.to_string().contains("kapanıyor"), "{body}");
    assert_eq!(reads(), before);
    tokio::time::timeout(Duration::from_secs(20), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
