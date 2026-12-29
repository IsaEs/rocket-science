//! Dedicated positive worklog proof CLI. Loopback only; writing endpoints
//! are forbidden and audited even when recovery evidence is ambiguous.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

#[derive(serde::Serialize)]
struct Context<'a> {
    profile: &'a str,
    site: &'a str,
    actor: &'a str,
}
#[derive(serde::Serialize)]
struct Payload<'a> {
    backend: &'a str,
    context: Context<'a>,
    issue: &'a str,
    date: &'a str,
    start: &'a str,
    utc_offset: &'a str,
    minutes: u64,
    comment: &'a str,
    attributes: Vec<(&'a str, &'a str)>,
    marker: &'a str,
}
async fn run(backend: &'static str, scenario: &'static str) -> (Option<Value>, usize) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let temp = tempfile::tempdir().unwrap();
    let settings = temp.path().join("settings.json");
    // Even with normal caching enabled, proof must not open or initialize
    // a cache DB (its open path itself commits a write transaction).
    let cache_root = temp.path().join("cache-root");
    let cache_for_child = cache_root.clone();
    std::fs::write(&settings,json!({"active_profile":"fixture","profiles":{"fixture":{"jira":{"url":url,"token":"synthetic"}}},"network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},"cache":{"enabled":true}}).to_string()).unwrap();
    let site = format!("{url}/rest/api/2");
    let payload = Payload {
        backend,
        context: Context {
            profile: if scenario == "wrong_profile" {
                "other"
            } else {
                "fixture"
            },
            site: if scenario == "wrong_site" {
                "https://wrong.example.invalid/rest/api/2"
            } else {
                &site
            },
            actor: "me",
        },
        issue: "DEMO-1",
        date: "2026-12-15",
        start: "09:00",
        utc_offset: if backend == "jira" { "+00:00" } else { "" },
        minutes: 60,
        comment: "fixture",
        attributes: if scenario == "duplicate_attribute" {
            vec![("_Account_", "a"), ("_Account_", "a")]
        } else {
            vec![]
        },
        marker: if backend == "tempo" {
            "[ted:2026-12-15:DEMO-1]"
        } else {
            ""
        },
    };
    let payload = serde_json::to_string(&payload).unwrap();
    let token = if scenario == "wrong_token" {
        "0".repeat(64)
    } else {
        format!("{:x}", Sha256::digest(payload.as_bytes()))
    };
    let seen = Arc::new(AtomicUsize::new(0));
    let requests = seen.clone();
    let writes = Arc::new(AtomicUsize::new(0));
    let violations = writes.clone();
    let server = tokio::spawn(async move {
        let mut issue_reads = 0;
        let mut auth_reads = 0;
        let mut tempo_searches = 0;
        let mut jira_reads = 0;
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, mut w) = stream.into_split();
            let mut r = BufReader::new(r);
            let mut line = String::new();
            r.read_line(&mut line).await.unwrap();
            let Some(method) = line.split_whitespace().next() else {
                continue;
            };
            let path = line.split_whitespace().nth(1).unwrap();
            let mut len = 0;
            let mut freshness = false;
            loop {
                let mut header = String::new();
                r.read_line(&mut header).await.unwrap();
                if header == "\r\n" || header.is_empty() {
                    break;
                }
                if header.to_ascii_lowercase().trim() == "cache-control: no-cache, no-store" {
                    freshness = true;
                }
                if let Some(n) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
            }
            assert!(freshness, "Missing proof freshness request header");
            let mut body = vec![0; len];
            r.read_exact(&mut body).await.unwrap();
            requests.fetch_add(1, Ordering::SeqCst);
            if method != "GET"
                && !(method == "POST" && path == "/rest/tempo-timesheets/4/worklogs/search")
            {
                violations.fetch_add(1, Ordering::SeqCst);
            }
            let mut status = "200 OK";
            let mut extra = "";
            let mut tempo_row = json!({"tempoWorklogId":42,"worker":"me","issue":{"key":"DEMO-1","id":"10"},"started":"2026-12-15T09:00:00.000","timeSpentSeconds":3600,"comment":"fixture\n\n[ted:2026-12-15:DEMO-1]","attributes":{}});
            let result = match path {
                "/rest/api/2/myself" => {
                    auth_reads += 1;
                    if scenario == "redirect" {
                        status = "307 Temporary Redirect";
                        extra = "Location: /unauthorized\r\n";
                    }
                    json!({"key":if scenario=="wrong_actor" || (scenario=="changed_actor"&&auth_reads>1) {"other"}else{"me"}})
                }
                "/rest/api/2/issue/DEMO-1?fields=summary" => {
                    issue_reads += 1;
                    json!({"key":"DEMO-1","id":if scenario=="changed_issue"&&issue_reads>1 {"11"}else{"10"}})
                }
                "/rest/api/2/issue/10/worklog/42" => {
                    jira_reads += 1;
                    let mut row = json!({"id":"42","author":{"key":"me"},"issueId":"10","started":"2026-12-15T09:00:00.000+0000","timeSpentSeconds":3600,"comment":"fixture"});
                    match scenario {
                        "wrong_id" => row["id"] = json!("43"),
                        "changed_jira_detail" if jira_reads > 1 => {
                            row["comment"] = json!("changed")
                        }
                        "partial_http" => status = "206 Partial Content",
                        "range_header" => extra = "Content-Range: bytes 0-20/500\r\n",
                        "page_header" => extra = "Link: </next>; rel=next\r\n",
                        "wrong_row_actor" => row["author"]["key"] = json!("other"),
                        "wrong_row_issue" => row["issueId"] = json!("999"),
                        "missing_fact" => {
                            row.as_object_mut().unwrap().remove("comment");
                        }
                        "wrong_duration" => row["timeSpentSeconds"] = json!(3601),
                        "wrong_start" => row["started"] = json!("2026-12-15T09:00:01.000+0000"),
                        "absent" => {
                            status = "404 Not Found";
                            row = Value::Null;
                        }
                        _ => {}
                    }
                    row
                }
                "/rest/tempo-timesheets/4/worklogs/search" => {
                    tempo_searches += 1;
                    assert_eq!(method, "POST");
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"from":"2026-12-15","to":"2026-12-15","worker":["me"],"taskKey":["DEMO-1"]})
                    );
                    match scenario {
                        "absent" => json!([]),
                        "partial_http" => {
                            status = "206 Partial Content";
                            json!([tempo_row])
                        }
                        "range_header" => {
                            extra = "Content-Range: bytes 0-20/500\r\n";
                            json!([tempo_row])
                        }
                        "page_header" => {
                            extra = "Link: </next>; rel=next\r\n";
                            json!([tempo_row])
                        }
                        "marker_changed" if tempo_searches > 1 => {
                            let mut other = tempo_row.clone();
                            other["tempoWorklogId"] = json!(43);
                            json!([tempo_row, other])
                        }
                        "duplicate" => {
                            let mut other = tempo_row.clone();
                            other["tempoWorklogId"] = json!(43);
                            json!([tempo_row, other])
                        }
                        "duplicate_id" => json!([tempo_row.clone(), tempo_row]),
                        "partial" => json!({"values":[tempo_row],"next":"/more"}),
                        "oversize" => json!("x".repeat(1024 * 1024 + 1)),
                        "row_limit" => json!(vec![tempo_row; 500]),
                        "missing_fact" => {
                            tempo_row["comment"] = Value::Null;
                            json!([tempo_row])
                        }
                        "wrong_duration" => {
                            tempo_row["timeSpentSeconds"] = json!(3601);
                            json!([tempo_row])
                        }
                        "wrong_row_actor" => {
                            tempo_row["worker"] = json!("other");
                            json!([tempo_row])
                        }
                        _ => json!([tempo_row]),
                    }
                }
                "/rest/tempo-timesheets/4/worklogs/42" => {
                    if scenario == "wrong_detail" {
                        tempo_row["comment"] = json!("edited");
                    }
                    tempo_row
                }
                _ => {
                    violations.fetch_add(1, Ordering::SeqCst);
                    status = "404 Not Found";
                    Value::Null
                }
            };
            let data = if scenario == "duplicate_field"
                && (path.ends_with("/worklog/42") || path.ends_with("/worklogs/search"))
            {
                result.to_string().replace(
                    "\"timeSpentSeconds\":3600",
                    "\"timeSpentSeconds\":1,\"timeSpentSeconds\":3600",
                )
            } else {
                result.to_string()
            };
            if scenario == "stale_age" {
                extra = "Age: 120\r\n";
            } else if scenario == "stale_bad_age" {
                extra = "Age: invalid\r\n";
            } else if scenario == "stale_duplicate_age" {
                extra = "Age: 0\r\nAge: 10\r\n";
            } else if scenario == "stale_duplicate_zero" {
                extra = "Age: 0\r\nAge: 0\r\n";
            } else if scenario == "stale_signed_age" {
                extra = "Age: +0\r\n";
            } else if scenario == "positive" && extra.is_empty() {
                extra = "Age: 0\r\n";
            } else if scenario == "stale_warning" {
                extra = "Warning: 110 fixture \"Response is stale\"\r\n";
            }
            let mut data = data.into_bytes();
            if scenario == "invalid_utf8"
                && (path.ends_with("/worklog/42") || path.ends_with("/worklogs/search"))
            {
                data.push(0xff);
            }
            let response=format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",data.len());
            let _ = w.write_all(response.as_bytes()).await;
            let _ = w.write_all(&data).await;
        }
    });
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::task::spawn_blocking(move || {
            let mut c = Command::new(env!("CARGO_BIN_EXE_radar"));
            c.current_dir(temp.path())
                .env("RADAR_SETTINGS_PATH", settings)
                .env("XDG_CACHE_HOME", &cache_for_child)
                .env("LOCALAPPDATA", &cache_for_child)
                .args(["--json", "--fresh", "--no-daemon", backend, "worklog-proof"])
                .arg(format!("--token={token}"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if backend == "jira" {
                c.arg("--id=42");
            }
            let mut child = c.spawn().unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(payload.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                !cache_for_child.exists(),
                "proof must never create cache state"
            );
            output
        }),
    )
    .await
    .unwrap()
    .unwrap();
    server.abort();
    assert_eq!(
        writes.load(Ordering::SeqCst),
        0,
        "unexpected write or endpoint {backend} {scenario}"
    );
    let result = if out.status.success() {
        Some(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        assert!(
            matches!(scenario, "wrong_token" | "duplicate_attribute"),
            "{backend} {scenario}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        None
    };
    (result, seen.load(Ordering::SeqCst))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exact_positive_only_and_never_remote_write() {
    let mut tasks = Vec::new();
    // Avoid spawning dozens of Radar processes concurrently on VDI/CI hosts.
    let gate = Arc::new(tokio::sync::Semaphore::new(4));
    for backend in ["jira", "tempo"] {
        let mut scenarios = vec![
            "positive",
            "absent",
            "wrong_token",
            "wrong_actor",
            "wrong_profile",
            "wrong_site",
            "invalid_utf8",
            "changed_actor",
            "changed_issue",
            "redirect",
            "wrong_row_actor",
            "missing_fact",
            "wrong_duration",
            "duplicate_field",
            "partial_http",
            "range_header",
            "page_header",
        ];
        scenarios.extend(if backend == "jira" {
            vec![
                "wrong_id",
                "wrong_row_issue",
                "wrong_start",
                "changed_jira_detail",
            ]
        } else {
            vec![
                "duplicate",
                "duplicate_id",
                "duplicate_attribute",
                "partial",
                "oversize",
                "row_limit",
                "wrong_detail",
                "marker_changed",
            ]
        });
        for scenario in scenarios {
            let gate = gate.clone();
            tasks.push(tokio::spawn(async move {
                let _permit = gate.acquire().await.unwrap();
                let (result, n) = run(backend, scenario).await;
                match scenario {
                    "positive" => {
                        let r = result.unwrap();
                        assert_eq!(r["outcome"], "positive", "{backend}");
                        assert_eq!(r["receipt_id"], "42");
                        assert_eq!(r["worklog_proof"], 2);
                        assert_eq!(r["context_digest"].as_str().unwrap().len(), 64);
                        assert!(r.get("context").is_none());
                        assert!(n >= 5);
                    }
                    "wrong_token" | "duplicate_attribute" => {
                        assert!(result.is_none());
                        assert_eq!(n, 0);
                    }
                    "wrong_profile" | "wrong_site" => {
                        assert_eq!(result.unwrap()["outcome"], "unknown");
                        assert_eq!(n, 0);
                    }
                    _ => {
                        let r = result.unwrap();
                        assert_eq!(r["outcome"], "unknown", "{backend} {scenario}: {r}");
                        assert!(r["receipt_id"].is_null());
                    }
                }
            }));
        }
    }
    for t in tasks {
        t.await.unwrap();
    }
}

#[tokio::test]
async fn stale_intermediary_never_positive() {
    for backend in ["jira", "tempo"] {
        for scenario in [
            "stale_age",
            "stale_warning",
            "stale_bad_age",
            "stale_duplicate_age",
            "stale_duplicate_zero",
            "stale_signed_age",
        ] {
            let (result, n) = run(backend, scenario).await;
            assert!(n > 0);
            let r = result.unwrap();
            assert_eq!(r["outcome"], "unknown", "{backend} {scenario}: {r}");
            assert!(r["receipt_id"].is_null());
        }
    }
}
