//! Synthetic CLI / STDIO MCP / authenticated HTTP parity for package bindings.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
fn ted(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ted"));
    cmd.current_dir(root);
    cmd
}
fn cli(root: &Path, args: &[&str]) -> Output {
    ted(root)
        .args(["work", "--config"])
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binding_is_exact_replay_safe_and_preserves_analysis() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg_path = root.join("ted.toml");
    let state = root.join("state");
    let fake = root.join(format!("fake-radar{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .args([
                "--edition=2021",
                "tests/fixtures/fake-package-radar.rs",
                "-o"
            ])
            .arg(&fake)
            .status()
            .unwrap()
            .success()
    );
    let config = format!(
        "version=1\n[radar]\nexecutable='{}'\n[workflows]\ndirectory='workflows'\n[daemon]\nport={port}\nstate_dir='state'\n[worklog]\nauto_send=false\nnotify=false\nrun_at='23:59'\n[update]\nenabled=false\n",
        fake.display()
    );
    std::fs::write(&cfg_path, &config).unwrap();
    let store = ted::work::Store::new(&state);
    let key = "DEMO-1";
    let analysis = json!({"revision":5,"draft":{"problem":"P","requirements":"R","assumptions":"","acceptance_criteria":"A","open_questions":"","decisions_risks":""},"updated_at":"fixture","approval":{"revision":5,"reviewed_at":"fixture","draft":{"problem":"P","requirements":"R","assumptions":"","acceptance_criteria":"A","open_questions":"","decisions_risks":""},"accepted_questions":false,"question_reason":""}});
    let dir = store.dir(key).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let original = json!({"key":key,"packages":[{"id":"p1","title":"Fixture","repo":"svc","branch":"feature/DEMO-11-old","status":"doing","note":"keep","pr_url":"","subtask":"DEMO-11"}],"sessions":[{"id":"s2","agent":"Claude","external_id":"12345678-1234-4234-8234-123456789abc","started_at":"fixture","cwd":root,"analysis_session":{"stage":"development","launched":false}}],"analysis":analysis});
    std::fs::write(
        dir.join("work.json"),
        serde_json::to_vec(&original).unwrap(),
    )
    .unwrap();
    let get = || ok_json(cli(root, &["show", key]));
    let digest = get()["package_binding_digest"].as_str().unwrap().to_owned();
    let read = tool_ok(rpc(root, "ted_workspace_work_get", json!({"key":key})));
    assert_eq!(read["package_binding_digest"], digest);
    assert_eq!(
        tool_ok(rpc(root, "ted_workspace_analysis_get", json!({"key":key})))["ready"],
        true
    );
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&config).unwrap(),
            config_path: cfg_path,
            radar_cwd: root.to_owned(),
            state_dir: state,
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
    let path = "/work/DEMO-1/packages/p1";
    let initial = std::fs::read(dir.join("work.json")).unwrap();
    let body = json!({"branch":"feature/DEMO-11-new","expected_binding":digest,"expected_subtask":"DEMO-11","expected_repo":"svc","confirm_binding":true});
    assert!(
        !cli(
            root,
            &[
                "package",
                "set",
                key,
                "p1",
                "--branch",
                "feature/DEMO-11-new"
            ]
        )
        .status
        .success()
    );
    for bad in [
        "feature/DEMO-112",
        "feature/unrelated",
        "feature/XDEMO-11",
        "feature/DEMO-11x",
    ] {
        let mut invalid = body.clone();
        invalid["branch"] = bad.into();
        assert_ne!(http(port, token, path, Some(invalid)).await.0, 200);
    }
    let mut invalid = body.clone();
    invalid["expected_subtask"] = "DEMO-99".into();
    assert_ne!(http(port, token, path, Some(invalid)).await.0, 200);
    assert_ne!(http(port, "wrong", path, Some(body.clone())).await.0, 200);
    assert_eq!(std::fs::read(dir.join("work.json")).unwrap(), initial);
    assert_eq!(http(port, token, path, Some(body.clone())).await.0, 200);
    let after = get();
    assert_eq!(after["packages"][0]["branch"], "feature/DEMO-11-new");
    assert_eq!(after["packages"][0]["note"], "keep");
    assert_eq!(after["packages"][0]["status"], "doing");
    assert_eq!(after["analysis"], analysis);
    assert_eq!(after["package_bindings_need_review"], true);
    let blocked = tool_ok(rpc(root, "ted_workspace_analysis_get", json!({"key":key})));
    assert_eq!(blocked["ready"], false);
    assert!(blocked["development_prompt"].is_null());
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":key,"id":"s2"})
        )["isError"],
        true
    );
    let mut replay = body.clone();
    replay["key"] = key.into();
    replay["id"] = "p1".into();
    replay["branch"] = "feature/DEMO-11-stale".into();
    assert_eq!(
        rpc(root, "ted_workspace_package_set", replay)["isError"],
        true
    );
    assert!(
        !cli(
            root,
            &[
                "package",
                "review",
                key,
                "--expected-binding",
                &digest,
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    let current = after["package_binding_digest"].as_str().unwrap();
    assert!(
        cli(
            root,
            &[
                "package", "set", key, "p1", "--status", "done", "--note", "updated"
            ]
        )
        .status
        .success()
    );
    assert_eq!(get()["package_binding_digest"], current);
    let review = json!({"action":"package_review","key":key,"expected_binding":current,"confirm_binding":true});
    assert_eq!(http(port, token, "/workspace", Some(review)).await.0, 200);
    let final_record = get();
    assert_eq!(final_record["analysis"], analysis);
    assert_eq!(final_record["packages"][0]["status"], "done");
    assert_eq!(final_record["packages"][0]["note"], "updated");
    assert_eq!(final_record["package_bindings_need_review"], false);
    assert_eq!(
        tool_ok(rpc(root, "ted_workspace_analysis_get", json!({"key":key})))["ready"],
        true
    );
    // A successful CLI rebind then MCP review; a successful MCP rebind then CLI review.
    assert!(
        cli(
            root,
            &[
                "package",
                "set",
                key,
                "p1",
                "--branch",
                "feature/DEMO-11-cli",
                "--expected-binding",
                current,
                "--expected-subtask",
                "DEMO-11",
                "--expected-repo",
                "svc",
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    let state = get();
    let token2 = state["package_binding_digest"].as_str().unwrap();
    assert_eq!(state["package_binding_revision"], 2);
    assert_eq!(
        tool_ok(rpc(
            root,
            "ted_workspace_package_review",
            json!({"key":key,"expected_binding":token2,"confirm_binding":true})
        ))["package_binding_pending"],
        false
    );
    let changed = tool_ok(rpc(
        root,
        "ted_workspace_package_set",
        json!({"key":key,"id":"p1","branch":"feature/DEMO-11-mcp","expected_binding":token2,"expected_subtask":"DEMO-11","expected_repo":"svc","confirm_binding":true}),
    ));
    assert_eq!(changed["package_binding_revision"], 3);
    let state = get();
    let token3 = state["package_binding_digest"].as_str().unwrap();
    assert!(
        cli(
            root,
            &[
                "package",
                "review",
                key,
                "--expected-binding",
                token3,
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert_eq!(get()["analysis"], analysis);
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":key,"id":"s2"})
        )["isError"],
        false
    );
    // Legacy approved package state without reviewed identity: any new package
    // or exact child receipt must advance the same story generation and re-fence.
    let seed = |story: &str| {
        let target = store.dir(story).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let mut v = original.clone();
        v["key"] = story.into();
        // A provider UUID belongs to one story (resume refuses cross-story duplicates).
        let n: u32 = story
            .rsplit('-')
            .next()
            .and_then(|d| d.parse().ok())
            .unwrap_or(0);
        v["sessions"][0]["external_id"] =
            format!("12345678-1234-4234-8234-{:012x}", 0x1000 + n).into();
        std::fs::write(target.join("work.json"), serde_json::to_vec(&v).unwrap()).unwrap();
        target
    };
    let read_story = |story| ok_json(cli(root, &["show", story]));
    let _ = seed("DEMO-2");
    let legacy = read_story("DEMO-2");
    assert_eq!(legacy["package_bindings_need_review"], false);
    assert!(
        !cli(
            root,
            &[
                "package",
                "add",
                "DEMO-2",
                "invalid",
                "--repo",
                "svc2",
                "--branch=-bad"
            ]
        )
        .status
        .success()
    );
    assert!(
        cli(
            root,
            &[
                "package",
                "add",
                "DEMO-2",
                "CLI fixture",
                "--repo",
                "svc2",
                "--branch",
                "feature/DEMO-21"
            ]
        )
        .status
        .success()
    );
    let append = read_story("DEMO-2");
    assert_eq!(append["package_binding_revision"], 1);
    assert_eq!(append["package_binding_pending"], true);
    assert_eq!(append["analysis"], analysis);
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":"DEMO-2","id":"s2"})
        )["isError"],
        true
    );
    assert!(
        !cli(
            root,
            &[
                "package",
                "review",
                "DEMO-2",
                "--expected-binding",
                append["package_binding_digest"].as_str().unwrap(),
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert!(
        cli(
            root,
            &["subtasks", "DEMO-2", "--package", "p2", "--approve"]
        )
        .status
        .success()
    );
    let child = read_story("DEMO-2");
    assert_eq!(child["packages"][1]["subtask"], "DEMO-21");
    assert_eq!(child["package_binding_revision"], 2);
    assert_eq!(child["package_binding_pending"], true);
    assert!(
        !cli(
            root,
            &[
                "package",
                "review",
                "DEMO-2",
                "--expected-binding",
                append["package_binding_digest"].as_str().unwrap(),
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert!(
        cli(
            root,
            &[
                "package",
                "review",
                "DEMO-2",
                "--expected-binding",
                child["package_binding_digest"].as_str().unwrap(),
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":"DEMO-2","id":"s2"})
        )["isError"],
        false
    );
    let rereviewed = read_story("DEMO-2");
    let result = tool_ok(rpc(
        root,
        "ted_workspace_package_add",
        json!({"key":"DEMO-2","title":"Planning only"}),
    ));
    assert_eq!(result["package_binding_revision"], 3);
    assert_eq!(result["package_binding_pending"], true);
    let after_add = read_story("DEMO-2");
    // Explicit planning-only package does not need a child, cannot acquire
    // one from the generic proposal, and cannot be a development target.
    assert!(
        !cli(
            root,
            &["subtasks", "DEMO-2", "--package", "p3", "--approve"]
        )
        .status
        .success()
    );
    assert!(
        !cli(
            root,
            &[
                "session",
                "start",
                "DEMO-2",
                "--agent",
                "Claude",
                "--package",
                "p3"
            ]
        )
        .status
        .success()
    );
    assert!(
        !cli(
            root,
            &[
                "package",
                "set",
                "DEMO-2",
                "p3",
                "--branch",
                "feature/DEMO-99",
                "--expected-binding",
                after_add["package_binding_digest"].as_str().unwrap(),
                "--expected-subtask",
                "DEMO-99",
                "--expected-repo",
                "",
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert!(
        !cli(
            root,
            &[
                "package",
                "review",
                "DEMO-2",
                "--expected-binding",
                rereviewed["package_binding_digest"].as_str().unwrap(),
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert!(
        cli(
            root,
            &[
                "package",
                "review",
                "DEMO-2",
                "--expected-binding",
                after_add["package_binding_digest"].as_str().unwrap(),
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    let planning_reviewed = read_story("DEMO-2");
    assert_eq!(planning_reviewed["package_bindings_need_review"], false);
    assert_eq!(planning_reviewed["planning_only_packages"], json!(["p3"]));
    assert_eq!(
        tool_ok(rpc(root, "ted_workspace_work_get", json!({"key":"DEMO-2"})))["planning_only_packages"],
        json!(["p3"])
    );
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":"DEMO-2","id":"s2"})
        )["isError"],
        false
    );
    // A synthetic legacy session pointing at the planning item cannot resume.
    let mut legacy_planning = planning_reviewed.clone();
    legacy_planning["sessions"][0]["package"] = "p3".into();
    let path2 = store.dir("DEMO-2").unwrap().join("work.json");
    std::fs::write(&path2, serde_json::to_vec(&legacy_planning).unwrap()).unwrap();
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":"DEMO-2","id":"s2"})
        )["isError"],
        true
    );
    std::fs::write(&path2, serde_json::to_vec(&planning_reviewed).unwrap()).unwrap();
    // Mixed concrete fields are not planning-only: review stays blocked.
    tool_ok(rpc(
        root,
        "ted_workspace_package_add",
        json!({"key":"DEMO-2","title":"Missing repo","branch":"feature/DEMO-99"}),
    ));
    let incomplete = read_story("DEMO-2");
    assert!(
        incomplete["package_bindings_need_review"]
            .as_bool()
            .unwrap()
    );
    assert!(
        !cli(
            root,
            &[
                "package",
                "review",
                "DEMO-2",
                "--expected-binding",
                incomplete["package_binding_digest"].as_str().unwrap(),
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert_eq!(
        rpc(
            root,
            "ted_workspace_resume_info",
            json!({"key":"DEMO-2","id":"s2"})
        )["isError"],
        true
    );
    let _ = seed("DEMO-3");
    assert_eq!(http(port,token,"/workspace",Some(json!({"action":"package_add","key":"DEMO-3","title":"HTTP fixture","repo":"svc2","branch":"feature/DEMO-31"}))).await.0,200);
    assert_eq!(read_story("DEMO-3")["package_binding_pending"], true);
    let submit = seed("DEMO-4");
    std::fs::create_dir_all(submit.join("request")).unwrap();
    std::fs::write(submit.join("request/result.json"),serde_json::to_vec(&json!({"version":1,"key":"DEMO-4","plan_md":"# plan","packages":[{"title":"Plan fixture","repo":"svc2","branch":"feature/DEMO-41"}]})).unwrap()).unwrap();
    assert!(cli(root, &["submit", "DEMO-4"]).status.success());
    let plan = read_story("DEMO-4");
    assert_eq!(plan["package_binding_revision"], 1);
    assert_eq!(plan["package_binding_pending"], true);
    assert_eq!(plan["analysis"], analysis);
    assert!(cli(root, &["submit", "DEMO-4"]).status.success());
    assert_eq!(
        read_story("DEMO-4")["package_binding_digest"],
        plan["package_binding_digest"]
    );
    // Another service record for the same service must refuse branch changes, not guess.
    let mut duplicate = get();
    let mut p = duplicate["packages"][0].clone();
    p["id"] = "p2".into();
    p["subtask"] = "DEMO-12".into();
    duplicate["packages"].as_array_mut().unwrap().push(p);
    std::fs::write(
        dir.join("work.json"),
        serde_json::to_vec(&duplicate).unwrap(),
    )
    .unwrap();
    let latest = get()["package_binding_digest"].as_str().unwrap().to_owned();
    assert!(
        !cli(
            root,
            &[
                "package",
                "set",
                key,
                "p1",
                "--branch",
                "feature/DEMO-11-bad",
                "--expected-binding",
                &latest,
                "--expected-subtask",
                "DEMO-11",
                "--expected-repo",
                "svc",
                "--confirm-binding"
            ]
        )
        .status
        .success()
    );
    assert_eq!(get()["package_bindings_need_review"], true);
    let _ = stop_tx.send(());
    server.await.unwrap().unwrap();
}
