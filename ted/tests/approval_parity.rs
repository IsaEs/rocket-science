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
    let card = store
        .enqueue_pr_review(
            "opaque",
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
    let held = store
        .enqueue_pr_review(
            "run7",
            "DEMO",
            "coupon-svc",
            42,
            HEAD,
            &findings(),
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
