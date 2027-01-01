//! Actual CLI/MCP/authenticated HTTP parity using only synthetic local watcher
//! records via the existing Store writers. No server, corporate settings or
//! real Jenkins/Jira calls; the configured Radar executable cannot exist.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use ted::{
    config::TedConfig,
    daemon::{self, Options},
    deploy, jenkins,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE: &str = "https://ci.example.invalid/jenkins";
const JOB: &str = "release/deploy";
const URL: &str = "https://ci.example.invalid/jenkins/job/release/job/deploy/73/";
const TAG: &str = "deployto-demo-10-fixture_app-test";

fn record(now: i64) -> Value {
    let mut i = serde_json::to_value(deploy::Item::default()).unwrap();
    let values = json!({
       "key":"DEMO-10","env":"test","service":"Alpha","checked_at":now-20,
       "stale":false,"repo":"DEMO/alpha","branch":"epic/DEMO-10_test","head":SHA_A,"deployed":SHA_A,
       "summary":"SECRET-SUMMARY","status":"SECRET-JIRA-STATUS","version":"SECRET-VERSION",
       "build_status":"SECRET-BUILD-STATUS","build":"success","build_url":URL,
       "verification_required":true,"deploy_tag":TAG,
       "jenkins_evidence":{"base":BASE,"url":URL.trim_end_matches('/'),"repo":"DEMO/alpha","target":"app-test",
          "checked_at":now-120,"tag":TAG,"resolved_tag":TAG,"commit":SHA_A,"error":null},
       "pending":[],"pending_count":0,"pending_more":false,"phase":"up_to_date"
    });
    i.as_object_mut()
        .unwrap()
        .extend(values.as_object().unwrap().clone());
    i
}
fn watcher(now: i64) -> Value {
    json!({"checked_at":now-5,"jobs":[{"name":JOB,"url":URL.trim_end_matches('/').rsplit_once('/').unwrap().0,
      "verified_at":now-5,"builds":[{"number":73,"outcome":"success","started":now-240,"duration_seconds":30,"url":URL}],
      "reported":73,"reported_outcome":"success","failure_log":{"build":70,"lines":"SECRET-RAW-CONSOLE"},
      "error":null}],"errors":["SECRET-UNRELATED-JENKINS-ERROR"]})
}
fn deploy_save(state: &Path, now: i64, items: Vec<Value>) {
    let source: deploy::State = serde_json::from_value(
        json!({"checked_at":now-1200,"items":items,"errors":["SECRET-OTHER-ENV-ERROR"]}),
    )
    .unwrap();
    std::fs::create_dir_all(state).unwrap();
    std::fs::write(
        state.join("deploy.json"),
        serde_json::to_vec_pretty(&source).unwrap(),
    )
    .unwrap();
}
fn watch_save(state: &Path, value: &Value) {
    let source: jenkins::State = serde_json::from_value(value.clone()).unwrap();
    jenkins::Store::new(state).save(&source).unwrap();
}
fn req(expected: &str) -> Value {
    json!({"env":"test","key":"DEMO-10","service":"Alpha","expected_sha":expected,"max_age_seconds":600})
}
fn norm(mut v: Value) -> Value {
    if let Some(t) = v.as_object_mut().and_then(|o| o.remove("evaluated_at")) {
        assert!(t.as_i64().unwrap() > 0);
    }
    v
}
fn child(config: &Path) -> Command {
    let root = config.parent().unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_ted"));
    c.current_dir(root)
        .env("TED_TOOLS_LOG_DIR", root.join("logs"));
    c
}
fn cli_out(config: &Path, q: &Value) -> std::process::Output {
    child(config)
        .args([
            "deploy",
            "--config",
            config.to_str().unwrap(),
            "evidence-summary",
            q["env"].as_str().unwrap(),
            q["key"].as_str().unwrap(),
            q["service"].as_str().unwrap(),
            q["expected_sha"].as_str().unwrap(),
            "--max-age-seconds",
            &q["max_age_seconds"].as_u64().unwrap_or(3600).to_string(),
        ])
        .output()
        .unwrap()
}
fn cli(config: &Path, q: &Value) -> Value {
    let out = cli_out(config, q);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    norm(serde_json::from_slice(&out.stdout).unwrap())
}
fn rpc(config: &Path, method: &str, params: Value) -> Value {
    let mut p = child(config)
        .args(["mcp", "--config", config.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        p.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
    )
    .unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}
fn mcp(config: &Path, q: Value) -> Value {
    let v = rpc(
        config,
        "tools/call",
        json!({"name":"ted_deploy_evidence_summary","arguments":q}),
    );
    assert_ne!(v["isError"], true, "{v}");
    norm(serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap())
}
async fn http(port: u16, token: &str, q: Value) -> (u16, Value) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let data = q.to_string();
    let req = format!(
        "POST /api/deploy/evidence-summary HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Ted-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(15), s.read_to_string(&mut out))
        .await
        .unwrap()
        .unwrap();
    let (header, body) = out.split_once("\r\n\r\n").unwrap();
    (
        header.split_whitespace().nth(1).unwrap().parse().unwrap(),
        norm(serde_json::from_str(body).unwrap_or(Value::Null)),
    )
}
async fn parity(config: &Path, port: u16, token: &str, q: Value) -> Value {
    let a = cli(config, &q);
    assert_eq!(a, mcp(config, q.clone()));
    assert_eq!(http(port, token, q).await, (200, a.clone()));
    for name in ["total", "passed", "failed", "skipped", "run_id"] {
        assert!(a["tests"][name].is_null())
    }
    assert_eq!(a["tests"]["evidence"]["state"], "unknown");
    assert_eq!(a["runtime_health"]["state"], "unknown");
    assert_eq!(a["release_readiness"], "not_assessed");
    assert_ne!(a["summary"]["state"], "verified");
    let raw = a.to_string();
    for secret in ["SECRET-", BASE, URL, TAG, JOB] {
        assert!(!raw.contains(secret), "leaked {secret}: {raw}")
    }
    a
}
fn config_text(port: u16, state: &Path) -> String {
    format!(
        "version=1\n[radar]\nexecutable='nonexistent-deploy-evidence-fixture-radar'\n[workflows]\ndirectory='workflows'\nrunner=false\n[daemon]\nport={port}\nstate_dir={:?}\n[worklog]\nnotify=false\nauto_send=false\nrun_at='23:59'\n[update]\nenabled=false\n[deploy]\nenabled=false\ncommit_source='jenkins_tag'\nrepos=['DEMO/alpha']\njenkins_base_url='{BASE}'\n[[deploy.environments]]\nname='test'\njql='synthetic only'\njenkins_target='app-test'\n[jenkins]\nenabled=false\njobs=['release']\n[pr_gate]\nenabled=false\n[releases.repos]\nAlpha='DEMO/alpha'\n",
        state.to_string_lossy()
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_selected_deploy_summary_surfaces_and_denials() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let now = deploy::now();
    let item = record(now);
    let watch = watcher(now);
    deploy_save(&state, now, vec![item.clone()]);
    watch_save(&state, &watch);
    let original_deploy = std::fs::read(state.join("deploy.json")).unwrap();
    let original_jenkins = std::fs::read(state.join("jenkins.json")).unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = tmp.path().join("ted.toml");
    let text = config_text(port, &state);
    std::fs::write(&config, &text).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let daemon = tokio::spawn(daemon::run_desktop(
        Options {
            config: TedConfig::parse(&text).unwrap(),
            config_path: config.clone(),
            radar_cwd: tmp.path().into(),
            state_dir: state.clone(),
            open_browser: false,
            keep_session: false,
        },
        ready_tx,
        stop_rx,
    ));
    let url = tokio::task::spawn_blocking(move || ready_rx.recv_timeout(Duration::from_secs(15)))
        .await
        .unwrap()
        .unwrap();
    let token = url.split_once("#token=").unwrap().1;
    let q = req(SHA_A);
    assert_eq!(http(port, "bad", q.clone()).await.0, 401);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["summary"]["state"], "partial", "{v}");
    assert_eq!(v["deployment"]["evidence"]["state"], "verified", "{v}");
    assert_eq!(v["deployment"]["recorded_deployed_sha"], SHA_A);
    assert_eq!(v["recorded_scope_revision"].as_str().unwrap().len(), 64);
    assert!(
        v["recorded_expected_intent"].is_null(),
        "legacy row must not infer a target"
    );
    assert_eq!(v["recorded_tag"]["evidence"]["state"], "verified");
    assert_eq!(v["recorded_tag"]["base_binding"], "exact_configured_base");
    assert_eq!(v["recorded_tag"]["build_number"], 73);
    assert_eq!(v["task_checked_at"], now - 20); // independent task timestamp, NOT old full poll
    assert_eq!(v["deploy_source"]["checked_at"], now - 1200);
    assert_eq!(
        v["exact_jenkins_watcher_build"]["evidence"]["state"],
        "verified"
    );
    assert_eq!(v["exact_jenkins_watcher_build"]["outcome"], "success");
    assert_eq!(v["deployment"]["pending_commit_count"], 0);
    assert_eq!(v["recorded_linked_build"]["evidence"]["state"], "unknown");
    assert_eq!(
        std::fs::read(state.join("deploy.json")).unwrap(),
        original_deploy
    );
    assert_eq!(
        std::fs::read(state.join("jenkins.json")).unwrap(),
        original_jenkins
    );
    let list = rpc(&config, "tools/list", json!({}));
    let tool = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ted_deploy_evidence_summary")
        .unwrap();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint":true,"openWorldHint":false,"destructiveHint":false})
    );
    let mismatch = parity(&config, port, token, req(SHA_B)).await;
    assert_eq!(mismatch["summary"]["state"], "mismatch");
    assert_eq!(mismatch["deployment"]["evidence"]["state"], "mismatch");

    let mut ahead = item.clone();
    ahead["head"] = json!(SHA_B);
    ahead["pending"] =
        json!([{"id":SHA_B,"time":0,"author":"SECRET-AUTHOR","message":"SECRET-COMMIT-MESSAGE"}]);
    ahead["pending_count"] = json!(1);
    ahead["phase"] = json!("pending");
    deploy_save(&state, now, vec![ahead.clone()]);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["deployment"]["evidence"]["state"], "verified");
    assert_eq!(v["deployment"]["head_relation"], "differs_from_expected");
    assert_eq!(v["deployment"]["pending_commit_count"], 1);
    // Accepted target metadata is historical intent, not inferred from current
    // branch HEAD, deployed SHA, a legacy outcome or a PR address. Its opaque
    // revision is the same through all three actual entry points.
    ahead["expected_commit_binding"] = json!({
        "schema_version":1,"env":"test","key":"DEMO-10","service":"Alpha",
        "repo":"DEMO/alpha","branch":"epic/DEMO-10_test","expected_sha":SHA_A,
        "observed_at":now-40,"accepted_at":now-30
    });
    ahead["last"] = json!({"target":SHA_A,"at":now-20,"ok":true,"auto":false,"message":"SECRET-INTENT-MESSAGE"});
    deploy_save(&state, now, vec![ahead.clone()]);
    let bound = parity(&config, port, token, q.clone()).await;
    assert_eq!(bound["recorded_expected_intent"]["expected_sha"], SHA_A);
    assert_eq!(bound["recorded_expected_intent"]["accepted_at"], now - 30);
    assert_eq!(
        bound["recorded_expected_intent"]["revision"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(bound["deployment"]["recorded_head_sha"], SHA_B);
    let mut remapped = ahead.clone();
    remapped["branch"] = json!("epic/DEMO-10_other");
    deploy_save(&state, now, vec![remapped]);
    let changed = parity(&config, port, token, q.clone()).await;
    assert_ne!(
        changed["recorded_scope_revision"],
        bound["recorded_scope_revision"]
    );
    assert!(changed["recorded_expected_intent"].is_null());
    let mut malformed = ahead.clone();
    malformed["expected_commit_binding"] = json!({"schema_version":99});
    deploy_save(&state, now, vec![malformed]);
    let fallback = parity(&config, port, token, q.clone()).await;
    assert!(fallback["recorded_expected_intent"].is_null());
    assert_eq!(fallback["deployment"]["evidence"]["state"], "verified");
    deploy_save(&state, now, vec![ahead.clone(), ahead.clone()]);
    let ambiguous = parity(&config, port, token, q.clone()).await;
    assert!(ambiguous["recorded_expected_intent"].is_null());
    assert!(ambiguous["recorded_scope_revision"].is_null());
    ahead["pending_more"] = json!(true);
    deploy_save(&state, now, vec![ahead]);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["summary"]["state"], "unknown");
    assert!(v["deployment"]["pending_commit_count"].is_null());

    for (field, value) in [
        ("checked_at", json!(now - 3600)),
        ("checked_at", json!(now + 1000)),
        ("stale", json!(true)),
        ("error", json!("SECRET-STALE")),
        ("verification_error", json!("SECRET-VERIFY")),
        ("repo", json!("OTHER/repo")),
        ("branch", json!("epic/DEMO-99_test")),
        ("service", json!("other-service")),
    ] {
        let mut bad = item.clone();
        bad[field] = value;
        deploy_save(&state, now, vec![bad]);
        let v = parity(&config, port, token, q.clone()).await;
        assert_eq!(v["summary"]["state"], "unknown", "{field}: {v}");
        assert_ne!(v["deployment"]["evidence"]["state"], "verified");
        assert!(v["deployment"]["pending_commit_count"].is_null());
    }
    deploy_save(&state, now, vec![item.clone(), item.clone()]);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["summary"]["reason"], "ambiguous_deploy_task_records");
    deploy_save(&state, now, vec![item.clone()]);
    let mut wrong_scope = q.clone();
    wrong_scope["key"] = json!("DEMO-11");
    assert_eq!(
        parity(&config, port, token, wrong_scope).await["summary"]["state"],
        "unknown"
    );

    // A Jira success field or a legacy / malformed tag cannot prove deployment.
    for (field, value) in [
        ("jenkins_evidence", Value::Null),
        ("verification_required", json!(false)),
        ("build", json!("running")),
        ("deployed", json!("aaaaaaa")),
    ] {
        let mut bad = item.clone();
        bad[field] = value;
        deploy_save(&state, now, vec![bad]);
        let v = parity(&config, port, token, q.clone()).await;
        assert_ne!(
            v["deployment"]["evidence"]["state"], "verified",
            "{field}: {v}"
        );
    }
    for (field, value) in [
        ("repo", json!("DIFFERENT/repo")),
        ("target", json!("prod")),
        ("url", json!("https://other.invalid/job/deploy/73")),
        ("tag", json!("deployto-demo-99-fixture_app-test")),
        ("resolved_tag", json!("deployto-demo-10-different_app-test")),
        ("commit", json!(SHA_B)),
        ("error", json!("SECRET-CI-ERROR")),
        ("checked_at", json!(now + 500)),
    ] {
        let mut bad = item.clone();
        bad["jenkins_evidence"][field] = value;
        deploy_save(&state, now, vec![bad]);
        let v = parity(&config, port, token, q.clone()).await;
        assert_ne!(
            v["deployment"]["evidence"]["state"], "verified",
            "{field}: {v}"
        );
        assert_eq!(v["summary"]["state"], "unknown", "{field}: {v}");
    }
    let mut fallback = item.clone();
    fallback["jenkins_evidence"]["tag"] = json!("deployto-demo-10-fixture-pretest_app-test");
    fallback["jenkins_evidence"]["resolved_tag"] =
        json!("deployto-demo-10-fixture-PRETEST_app-test");
    fallback["deploy_tag"] = fallback["jenkins_evidence"]["resolved_tag"].clone();
    deploy_save(&state, now, vec![fallback]);
    assert_eq!(
        parity(&config, port, token, q.clone()).await["deployment"]["evidence"]["state"],
        "verified"
    );

    deploy_save(&state, now, vec![item.clone()]);
    let mut contradictory = watch.clone();
    contradictory["jobs"][0]["builds"][0]["outcome"] = json!("failure");
    watch_save(&state, &contradictory);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(
        v["summary"]["reason"],
        "contradictory_exact_numbered_jenkins_build_evidence"
    );
    assert_eq!(v["summary"]["state"], "unknown");
    assert_eq!(v["recorded_tag"]["evidence"]["state"], "unknown");
    let mut unrelated = contradictory.clone();
    unrelated["jobs"][0]["builds"][0]["url"] = json!("https://other.invalid/job/deploy/73/");
    watch_save(&state, &unrelated);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["deployment"]["evidence"]["state"], "verified");
    assert_eq!(
        v["exact_jenkins_watcher_build"]["evidence"]["state"],
        "unknown"
    );
    let mut stale = contradictory.clone();
    stale["jobs"][0]["verified_at"] = json!(now - 3600);
    watch_save(&state, &stale);
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(
        v["exact_jenkins_watcher_build"]["evidence"]["state"],
        "unknown"
    );
    std::fs::remove_file(state.join("jenkins.json")).unwrap();
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["jenkins_source"]["state"], "missing");
    assert_eq!(v["deployment"]["evidence"]["state"], "verified");

    // Explicit legacy configuration must never promote a version suffix to deployment proof.
    let legacy = tmp.path().join("legacy.toml");
    std::fs::write(
        &legacy,
        text.replace(
            "commit_source='jenkins_tag'",
            "commit_source='version_hash'",
        ),
    )
    .unwrap();
    let mut legacy_item = item.clone();
    legacy_item["verification_required"] = json!(false);
    legacy_item["jenkins_evidence"] = Value::Null;
    deploy_save(&state, now, vec![legacy_item]);
    let v = cli(&legacy, &q);
    assert_eq!(v, mcp(&legacy, q.clone()));
    assert_eq!(v["deployment"]["evidence"]["state"], "partial");

    // Configured recorded Radar base may prove the historical link, not the current host.
    let dynamic = tmp.path().join("dynamic.toml");
    std::fs::write(
        &dynamic,
        text.replace(&format!("jenkins_base_url='{BASE}'"), "jenkins_base_url=''"),
    )
    .unwrap();
    deploy_save(&state, now, vec![item.clone()]);
    let v = cli(&dynamic, &q);
    assert_eq!(v, mcp(&dynamic, q.clone()));
    assert_eq!(v["deployment"]["evidence"]["state"], "verified");
    assert_eq!(
        v["recorded_tag"]["base_binding"],
        "recorded_resolved_radar_base_not_currently_observed"
    );

    // Unsafe file objects, missing/invalid/oversized data cannot be interpreted as empty success.
    let file = state.join("deploy.json");
    std::fs::remove_file(&file).unwrap();
    let v = parity(&config, port, token, q.clone()).await;
    assert_eq!(v["deploy_source"]["state"], "missing");
    assert!(v["deploy_source"]["record_sha256"].is_null());
    std::fs::write(&file, b"{invalid").unwrap();
    assert_eq!(
        parity(&config, port, token, q.clone()).await["deploy_source"]["state"],
        "invalid"
    );
    std::fs::File::create(&file)
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(
        parity(&config, port, token, q.clone()).await["deploy_source"]["state"],
        "oversized"
    );
    std::fs::remove_file(&file).unwrap();
    let outside = tmp.path().join("outside.json");
    std::fs::write(&outside, &original_deploy).unwrap();
    std::fs::hard_link(&outside, &file).unwrap();
    assert_eq!(
        parity(&config, port, token, q.clone()).await["deploy_source"]["state"],
        "unavailable"
    );
    std::fs::remove_file(&file).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        assert_eq!(
            parity(&config, port, token, q.clone()).await["deploy_source"]["state"],
            "unavailable"
        );
        std::fs::remove_file(&file).unwrap();
    }
    assert_eq!(std::fs::read(&outside).unwrap(), original_deploy);

    let mut short = q.clone();
    short["expected_sha"] = json!("aaaaaaa");
    assert!(!cli_out(&config, &short).status.success());
    assert_eq!(
        rpc(
            &config,
            "tools/call",
            json!({"name":"ted_deploy_evidence_summary","arguments":short})
        )["isError"],
        true
    );
    assert_eq!(http(port, token, req("aaaaaaa")).await.0, 400);
    let mut alias = q.clone();
    alias["key"] = json!("DEMO-010");
    assert!(!cli_out(&config, &alias).status.success());
    assert_eq!(http(port, token, alias).await.0, 400);
    let mut forged = q.clone();
    forged["path"] = json!("outside.json");
    assert_eq!(
        rpc(
            &config,
            "tools/call",
            json!({"name":"ted_deploy_evidence_summary","arguments":forged})
        )["isError"],
        true
    );
    assert_eq!(http(port, token, forged).await.0, 422);
    stop_tx.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
