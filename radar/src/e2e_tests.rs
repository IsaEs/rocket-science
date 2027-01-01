use crate::client::RadarHttp;
use crate::config::{NetworkConfig, ProfileConfig, ServiceEndpoint};
use crate::correlation::{diagnose_issue, service_health, DiagnoseOptions, ServiceHealthOptions};
use crate::mcp::{dispatch_tool, McpContext};
use crate::tools;
use crate::tools::bitbucket::BitbucketClient;
use crate::tools::confluence::ConfluenceClient;
use crate::tools::fortify::FortifyClient;
use crate::tools::graylog::GraylogClient;
use crate::tools::jira::{AddWorklogRequest, JiraClient};
use crate::tools::openshift::OpenShiftClient;
use crate::tools::sonarqube::SonarQubeClient;
use crate::tools::tempo::{AddTempoWorklog, TempoClient, UpdateTempoWorklog};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    host: String,
    path_and_query: String,
    auth: Option<String>,
    content_type: Option<String>,
    body: String,
}

fn spawn_in_memory_mock() -> (RadarHttp, Arc<Mutex<Vec<RecordedRequest>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_bg = Arc::clone(&recorded);

    let http = RadarHttp::with_mock(Arc::new(move |req| {
        let method = req.method().as_str().to_string();
        let path = req.url().path().to_string();
        let query = req
            .url()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        let path_and_query = format!("{path}{query}");
        let auth = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let content_type = req
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = req
            .body()
            .and_then(|b| b.as_bytes())
            .map(|bytes| String::from_utf8_lossy(bytes).to_string())
            .unwrap_or_default();

        recorded_bg.lock().unwrap().push(RecordedRequest {
            method: method.clone(),
            host: req.url().host_str().unwrap().to_string(),
            path_and_query: path_and_query.clone(),
            auth,
            content_type,
            body,
        });

        route_mock_response(&method, &path)
    }));

    (http, recorded)
}

#[tokio::test]
async fn jira_view_requests_parent_and_supports_extra_field_ids() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://jira.local");
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let issue = jira.view_issue("PROJ-101").await.unwrap();
    assert_eq!(issue["fields"]["parent"]["key"], "PROJ-100");
    jira.view_issue_with_extra_fields("PROJ-101", Some("customfield_12345"))
        .await
        .unwrap();
    assert!(jira
        .view_issue_with_extra_fields("PROJ-101", Some("bad,"))
        .await
        .is_err());
    let requests = recorded.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for (index, request) in requests.iter().enumerate() {
        let url =
            reqwest::Url::parse(&format!("https://jira.local{}", request.path_and_query)).unwrap();
        let fields = url
            .query_pairs()
            .find(|(key, _)| key == "fields")
            .unwrap()
            .1;
        let expected = "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent";
        let expected = if index == 1 {
            format!("{expected},customfield_12345")
        } else {
            expected.to_string()
        };
        assert_eq!(fields, expected);
        assert_eq!(request.method, "GET");
        assert_eq!(request.auth.as_deref(), Some("Bearer jira-pat"));
        assert_eq!(url.path(), "/rest/api/2/issue/PROJ-101");
    }
}

#[tokio::test]
async fn named_instances_route_mcp_and_correlation_to_selected_hosts() {
    let (http, recorded) = spawn_in_memory_mock();
    let mut profile = mock_profile("https://legacy.local");
    profile.graylog_environments.insert(
        "test".into(),
        ServiceEndpoint {
            url: Some("https://graylog-test.local".into()),
            api_url: None,
            username: None,
            token: zeroize::Zeroizing::new("test-gl".into()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
        },
    );
    profile.openshift_clusters.insert(
        "test".into(),
        ServiceEndpoint {
            url: None,
            api_url: Some("https://oc-test.local".into()),
            username: None,
            token: zeroize::Zeroizing::new("test-oc".into()),
            default_namespace: Some("prod-core".into()),
            openshift_oauth: None,
            allow_process_environment: None,
        },
    );
    profile.graylog_environments.insert(
        "other".into(),
        ServiceEndpoint {
            url: Some("https://graylog-other.local".into()),
            api_url: None,
            username: None,
            token: zeroize::Zeroizing::new("other-gl".into()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
        },
    );
    let ctx = McpContext::new(None, Some("test".into()), Some("test".into()));
    dispatch_tool(
        &http,
        &profile,
        "graylog_search",
        &json!({"query":"error"}),
        &ctx,
    )
    .await
    .unwrap();
    dispatch_tool(
        &http,
        &profile,
        "graylog_search",
        &json!({"query":"error", "graylog_environment":"other"}),
        &ctx,
    )
    .await
    .unwrap();
    dispatch_tool(
        &http,
        &profile,
        "oc_rollout_restart",
        &json!({"deployment":"payment-service"}),
        &ctx,
    )
    .await
    .unwrap();
    let report = dispatch_tool(
        &http,
        &profile,
        "radar_service_health",
        &json!({"service":"payment-service", "cluster":"test", "graylog_environment":"test"}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(report["openshift"]["status"], "ok");
    assert_eq!(report["graylog"]["status"], "ok");
    assert!(dispatch_tool(
        &http,
        &profile,
        "oc_pods",
        &json!({"cluster":"missing"}),
        &ctx
    )
    .await
    .is_err());
    assert!(dispatch_tool(
        &http,
        &profile,
        "oc_rollout_restart",
        &json!({"deployment":"payment-service", "cluster":""}),
        &ctx
    )
    .await
    .is_err());
    let report = dispatch_tool(
        &http,
        &profile,
        "radar_diagnose",
        &json!({"issue_key":"PROJ-101", "cluster":"missing", "graylog_environment":"missing"}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(report["openshift"]["status"], "error");
    assert_eq!(report["graylog"]["status"], "error");
    let reqs = recorded.lock().unwrap();
    assert!(reqs.iter().any(|r| r.host == "graylog-test.local"
        && r.auth.as_deref() == Some("Basic dGVzdC1nbDp0b2tlbg==")));
    assert!(reqs.iter().any(|r| r.host == "graylog-other.local"
        && r.auth.as_deref() == Some("Basic b3RoZXItZ2w6dG9rZW4=")));
    assert!(reqs.iter().any(|r| r.host == "oc-test.local"
        && r.method == "PATCH"
        && r.auth.as_deref() == Some("Bearer test-oc")));
    assert!(reqs
        .iter()
        .any(|r| r.host == "oc-test.local"
            && r.path_and_query == "/api/v1/namespaces/prod-core/pods"));
}

#[tokio::test]
async fn reqwest_negotiates_and_decodes_gzip_responses() {
    async fn roundtrip(encoding: &str, compressed_body: Vec<u8>) -> (serde_json::Value, String) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (headers_tx, headers_rx) = tokio::sync::oneshot::channel();
        let encoding = encoding.to_string();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read_half, mut writer) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut request_headers = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap() == 0 {
                    return;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                request_headers.push_str(&line);
            }
            let _ = headers_tx.send(request_headers);
            let response_headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: {encoding}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                compressed_body.len()
            );
            writer.write_all(response_headers.as_bytes()).await.unwrap();
            writer.write_all(&compressed_body).await.unwrap();
            writer.flush().await.unwrap();
        });

        let http = RadarHttp::new(&NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 30,
            bypass_proxy: true,
        })
        .unwrap();
        let url = format!("http://{address}/compressed");
        let data = http
            .send_json(http.get(&url), "compression-test")
            .await
            .unwrap();
        let headers = headers_rx.await.unwrap().to_ascii_lowercase();
        server.await.unwrap();
        (data, headers)
    }

    use std::io::Read;

    let gzip_body = vec![
        31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 171, 86, 202, 207, 86, 178, 42, 41, 42, 77, 173, 5, 0,
        144, 95, 212, 167, 11, 0, 0, 0,
    ];
    let (gzip_data, gzip_headers) = roundtrip("gzip", gzip_body).await;
    assert_eq!(gzip_data["ok"], true);
    assert!(gzip_headers.contains("accept-encoding: gzip"));

    let mut brotli_body = Vec::new();
    brotli::CompressorReader::new(&b"{\"ok\":true}"[..], 4096, 5, 22)
        .read_to_end(&mut brotli_body)
        .unwrap();
    let (brotli_data, brotli_headers) = roundtrip("br", brotli_body).await;
    assert_eq!(brotli_data["ok"], true);
    assert!(brotli_headers.contains("accept-encoding:"));
    assert!(brotli_headers.contains("br"), "{brotli_headers}");
}

#[tokio::test]
async fn http_requests_are_limited_to_sixteen_concurrent_upstreams() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let mut listeners = Vec::new();
    for _ in 0..32 {
        listeners.push(TcpListener::bind("127.0.0.1:0").await.unwrap());
    }

    let http = Arc::new(
        RadarHttp::new(&NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 30,
            bypass_proxy: true,
        })
        .unwrap(),
    );
    let mut servers = Vec::new();
    let mut requests = Vec::new();
    for listener in listeners {
        let address = listener.local_addr().unwrap();
        let active = Arc::clone(&active);
        let max_active = Arc::clone(&max_active);
        servers.push(tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read_half, mut writer) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap() > 0 && line != "\r\n" && line != "\n" {
                line.clear();
            }
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            max_active.fetch_max(current, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(25)).await;
            active.fetch_sub(1, Ordering::SeqCst);
            writer
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
            writer.flush().await.unwrap();
        }));
        let http = Arc::clone(&http);
        let url = format!("http://{address}/");
        requests.push(tokio::spawn(async move {
            http.send_text(http.get(&url), "concurrency-test").await
        }));
    }
    for request in requests {
        assert_eq!(request.await.unwrap().unwrap(), "{}");
    }
    for server in servers {
        server.await.unwrap();
    }

    assert_eq!(max_active.load(Ordering::SeqCst), 16);
}

#[tokio::test]
#[ignore = "explicit local-fixture performance baseline; run with --release -- --ignored --nocapture"]
async fn performance_baseline_response_processing() {
    use std::hint::black_box;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    fn percentile_ns(samples: &[Duration], percentile: usize) -> u128 {
        let mut values: Vec<_> = samples.iter().map(Duration::as_nanos).collect();
        values.sort_unstable();
        values[((values.len() * percentile).div_ceil(100)).saturating_sub(1)]
    }

    fn report(name: &str, fixture_bytes: usize, samples: &[Duration]) {
        println!(
            "benchmark={name} fixture_bytes={fixture_bytes} samples={} p50_ns={} p95_ns={}",
            samples.len(),
            percentile_ns(samples, 50),
            percentile_ns(samples, 95)
        );
    }

    #[cfg(target_os = "linux")]
    fn report_peak_rss() {
        let status = std::fs::read_to_string("/proc/self/status")
            .expect("Linux process status should be readable");
        let high_water_mark = status
            .lines()
            .find(|line| line.starts_with("VmHWM:"))
            .expect("Linux process status should contain VmHWM");
        println!("benchmark_process_{high_water_mark}");
    }

    #[cfg(not(target_os = "linux"))]
    fn report_peak_rss() {
        println!("benchmark_process_peak_rss=unavailable_on_this_platform");
    }

    let graylog_fixture = serde_json::json!({
        "messages": (0..500).map(|i| serde_json::json!({
            "message": {
                "timestamp": format!("2026-12-07T18:{:02}:00.000Z", i % 60),
                "source": format!("service-{}", i % 20),
                "message": format!("request {i} completed with status {}", if i % 10 == 0 { 500 } else { 200 }),
                "level": if i % 10 == 0 { 3 } else { 6 }
            }
        })).collect::<Vec<_>>()
    }).to_string();
    let openshift_fixture = serde_json::json!({
        "items": (0..500).map(|i| serde_json::json!({
            "metadata": { "name": format!("payment-service-{i}") },
            "spec": { "nodeName": format!("worker-{}", i % 12) },
            "status": {
                "phase": "Running",
                "containerStatuses": [{ "ready": i % 25 != 0, "restartCount": i % 4 }]
            }
        })).collect::<Vec<_>>()
    })
    .to_string();
    let xhtml_fixture = (0..500)
        .map(|i| format!(
            "<h2>Section {i}</h2><p>Payment service <strong>status</strong> is healthy; <a href=\"https://docs.local/{i}\">runbook</a>.</p><ul><li>Check pod {i}</li><li>Review <code>request_id</code></li></ul>"
        ))
        .collect::<String>();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let response_body = graylog_fixture.clone();
    let accepted_connections = Arc::new(AtomicUsize::new(0));
    let accepted_connections_bg = Arc::clone(&accepted_connections);
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            accepted_connections_bg.fetch_add(1, Ordering::Relaxed);
            let body = response_body.clone();
            tokio::spawn(async move {
                let (read_half, mut writer) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    while line != "\r\n" && line != "\n" {
                        line.clear();
                        if reader.read_line(&mut line).await.unwrap() == 0 {
                            return;
                        }
                    }
                    let headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                        body.len()
                    );
                    if writer.write_all(headers.as_bytes()).await.is_err()
                        || writer.write_all(body.as_bytes()).await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break;
                    }
                }
            });
        }
    });

    let http = RadarHttp::new(&NetworkConfig {
        accept_invalid_certs: false,
        timeout_seconds: 30,
        bypass_proxy: true,
    })
    .unwrap();
    let url = format!("http://{address}/graylog-fixture");
    for _ in 0..10 {
        black_box(http.send_text(http.get(&url), "benchmark").await.unwrap());
    }
    let mut body_read_samples = Vec::with_capacity(200);
    for _ in 0..200 {
        let started = Instant::now();
        black_box(http.send_text(http.get(&url), "benchmark").await.unwrap());
        body_read_samples.push(started.elapsed());
    }
    report(
        "local_http_body_read",
        graylog_fixture.len(),
        &body_read_samples,
    );
    let connection_count = accepted_connections.load(Ordering::Relaxed);
    println!(
        "benchmark=local_http_connection_reuse requests=210 accepted_connections={connection_count}"
    );
    assert_eq!(
        connection_count, 1,
        "persistent loopback requests should reuse one HTTP connection"
    );

    for (name, fixture) in [
        ("graylog_json_parse_500_messages", &graylog_fixture),
        ("openshift_json_parse_500_pods", &openshift_fixture),
    ] {
        let mut samples = Vec::with_capacity(1000);
        for _ in 0..100 {
            black_box(serde_json::from_str::<serde_json::Value>(fixture).unwrap());
        }
        for _ in 0..1000 {
            let started = Instant::now();
            black_box(serde_json::from_str::<serde_json::Value>(fixture).unwrap());
            samples.push(started.elapsed());
        }
        report(name, fixture.len(), &samples);
    }

    let mut xhtml_samples = Vec::with_capacity(1000);
    for _ in 0..100 {
        black_box(crate::tools::confluence::xhtml_to_markdown(&xhtml_fixture));
    }
    for _ in 0..1000 {
        let started = Instant::now();
        black_box(crate::tools::confluence::xhtml_to_markdown(&xhtml_fixture));
        xhtml_samples.push(started.elapsed());
    }
    report(
        "confluence_xhtml_to_markdown_500_sections",
        xhtml_fixture.len(),
        &xhtml_samples,
    );
    report_peak_rss();

    server.abort();
}

fn route_mock_response(method: &str, path: &str) -> (u16, String) {
    match (method, path) {
        ("GET", "/rest/api/2/issue/PROJ-101/worklog") => (
            200,
            json!({
                "worklogs": [
                    { "id": "1", "started": "2026-12-14T09:00:00.000+0300", "timeSpentSeconds": 3600, "comment": "dun" },
                    { "id": "2", "started": "2026-12-15T09:00:00.000+0300", "timeSpentSeconds": 5400, "comment": "bugun" }
                ]
            })
            .to_string(),
        ),
        ("POST", "/rest/api/2/issue/PROJ-101/worklog") => {
            (201, json!({ "id": "501" }).to_string())
        }
        ("GET", "/rest/api/2/myself") => (
            200,
            json!({ "key": "JIRAUSER1", "name": "ada" }).to_string(),
        ),
        ("GET", "/rest/tempo-core/1/work-attribute") => (
            200,
            json!([
                { "id": 21, "key": "_Account_", "name": "Account", "type": { "value": "ACCOUNT" }, "required": true }
            ])
            .to_string(),
        ),
        ("POST", "/rest/tempo-timesheets/4/worklogs/search") => (
            200,
            json!([
                { "tempoWorklogId": 1, "issue": { "key": "PROJ-101" }, "timeSpentSeconds": 1800,
                  "started": "2026-12-15 09:00:00.000", "comment": "Eski\n\n[TED:2026-12-15:a]" }
            ])
            .to_string(),
        ),
        ("GET", "/rest/tempo-timesheets/4/worklogs/77") => (
            200,
            json!({
                "tempoWorklogId": 77, "worker": "JIRAUSER1",
                "issue": { "key": "PROJ-101", "id": 10101 },
                "timeSpentSeconds": 1800, "started": "2026-12-15 09:00:00.000",
                "comment": "Eski",
                "attributes": { "_Account_": { "key": "_Account_", "value": "ACC-1", "workAttributeId": 21 } }
            })
            .to_string(),
        ),
        ("PUT", "/rest/tempo-timesheets/4/worklogs/77") => {
            (200, json!({ "tempoWorklogId": 77 }).to_string())
        }
        ("DELETE", "/rest/tempo-timesheets/4/worklogs/77") => (204, String::new()),
        ("POST", "/rest/tempo-timesheets/4/worklogs") => {
            (200, json!([{ "tempoWorklogId": 2 }]).to_string())
        }
        ("GET", "/rest/api/2/search") => (
            200,
            json!({
                "issues": [
                    { "key": "PROJ-101", "fields": { "summary": "Fix timeout", "status": { "name": "Open" } } }
                ]
            })
            .to_string(),
        ),
        ("GET", "/rest/api/2/issue/PROJ-101/transitions") => (
            200,
            json!({
                "transitions": [
                    { "id": "21", "name": "Start Progress", "to": { "name": "In Progress" } }
                ]
            })
            .to_string(),
        ),
        ("POST", "/rest/api/2/issue/PROJ-101/transitions") => (204, String::new()),
        ("POST", "/rest/api/2/issue/PROJ-101/comment") => (
            201,
            json!({ "id": "9001", "body": "Checked logs" }).to_string(),
        ),
        ("GET", "/rest/api/2/issue/PROJ-101") => (
            200,
            json!({
                "id": "10101",
                "key": "PROJ-101",
                "fields": {
                    "summary": "Payment gateway timeout",
                    "status": { "name": "In Progress" },
                    "priority": { "name": "High" },
                    "description": "Timeout on 3DS callback",
                    "parent": { "key": "PROJ-100" },
                    "comment": { "comments": [] },
                    "subtasks": [{ "key": "PROJ-102" }]
                }
            })
            .to_string(),
        ),
        ("POST", "/rest/api/2/issue") => (
            201,
            json!({ "id": "20201", "key": "PROJ-202" }).to_string(),
        ),
        ("PUT", "/rest/api/2/issue/PROJ-101") => (204, String::new()),
        ("PUT", "/rest/api/2/issue/PROJ-101/assignee") => (204, String::new()),
        ("GET", "/rest/api/2/issue/PROJ-101/editmeta") => (
            200,
            json!({ "fields": { "summary": { "required": true, "name": "Summary" }, "customfield_10": { "name": "Team" } } }).to_string(),
        ),
        ("GET", "/rest/api/2/priority") => (
            200,
            json!([{ "id": "2", "name": "High" }]).to_string(),
        ),
        ("GET", "/rest/api/2/user") => (
            200,
            json!({ "name": "ada", "displayName": "Ada" }).to_string(),
        ),
        ("GET", "/rest/api/content/search") => (
            200,
            json!({
                "results": [{ "id": "4242", "title": "Payment Runbook", "space": { "key": "OPS" } }]
            })
            .to_string(),
        ),
        ("GET", "/rest/api/content/4242") => (
            200,
            json!({
                "id": "4242",
                "title": "Payment Runbook",
                "space": { "key": "OPS" },
                "version": { "number": 3 },
                "body": { "storage": { "value": "<h2>Runbook</h2><p>Restart <strong>payment</strong> pod.</p>" } }
            })
            .to_string(),
        ),
        ("GET", "/rest/api/space") => (
            200,
            json!({ "results": [{ "key": "OPS", "name": "Operations" }] }).to_string(),
        ),
        ("GET", "/rest/api/space/OPS") => (
            200,
            json!({ "key": "OPS", "name": "Operations" }).to_string(),
        ),
        ("POST", "/rest/api/content") => (
            200,
            json!({ "id": "4243", "title": "New page" }).to_string(),
        ),
        ("PUT", "/rest/api/content/4242") => (
            200,
            json!({ "id": "4242", "version": { "number": 4 } }).to_string(),
        ),
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/diff") => {
            (200, json!({ "diffs": [] }).to_string())
        }
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/commits") => (
            200, json!({"values":[{"id":"abc","message":"PROJ-101 fix"}],"isLastPage":true}).to_string()
        ),
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/branches") => (
            200, json!({"values":[{"displayId":"feature/PROJ-101"}],"isLastPage":true}).to_string()
        ),
        ("GET", path)
            if path.starts_with("/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/diff/") =>
        {
            (200, json!({ "diffs": [] }).to_string())
        }
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests") => (
            200,
            json!({
                "values": [{
                    "id": 7,
                    "state": "OPEN",
                    "title": "PROJ-101 fix retry backoff",
                    "description": "Resolves PROJ-101",
                    "fromRef": { "displayId": "feature/PROJ-101", "latestCommit": "abc123def" },
                    "author": { "user": { "displayName": "Ada" } }
                }]
            })
            .to_string(),
        ),
        ("POST", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests") => (
            201,
            json!({ "id": 8, "title": "Add feature" }).to_string(),
        ),
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7") => (
            200,
            json!({ "id": 7, "title": "Fix timeout" }).to_string(),
        ),
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/changes") => (
            200,
            json!({ "values": [{ "path": { "toString": "src/main.rs" } }], "isLastPage": true }).to_string(),
        ),
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/activities") => (
            200,
            json!({ "values": [{ "action": "COMMENTED" }], "isLastPage": true }).to_string(),
        ),
        ("POST", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/comments") => (
            201,
            json!({ "id": 99, "text": "Looks good" }).to_string(),
        ),
        ("GET", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/comments/99") => (
            200,
            json!({ "id": 99, "version": 2 }).to_string(),
        ),
        ("DELETE", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/comments/99") => {
            (204, String::new())
        }
        ("PUT", "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/participants/ada") => (
            200,
            json!({ "status": "APPROVED" }).to_string(),
        ),
        ("GET", "/rest/build-status/1.0/commits/abc123def") => (
            200,
            json!({
                "values": [{ "state": "SUCCESSFUL", "name": "Jenkins CI", "url": "https://ci.local/1" }]
            })
            .to_string(),
        ),
        ("GET", "/api/v1/namespaces/prod-core/pods/pay-pod-1/log") => {
            (200, "INFO started\nERROR timeout".to_string())
        }
        ("GET", "/api/v1/namespaces/prod-core/pods") => (
            200,
            json!({
                "items": [{
                    "metadata": { "name": "payment-service-7b9d" },
                    "spec": { "nodeName": "worker-1" },
                    "status": {
                        "phase": "Running",
                        "containerStatuses": [{ "ready": true, "restartCount": 1 }]
                    }
                }]
            })
            .to_string(),
        ),
        ("PATCH", "/apis/apps/v1/namespaces/prod-core/deployments/payment-service") => (
            200,
            json!({ "metadata": { "name": "payment-service" } }).to_string(),
        ),
        ("GET", "/api/search/universal/relative") => (
            200,
            json!({
                "messages": [{
                    "message": {
                        "timestamp": "2026-12-07T15:00:00.000Z",
                        "source": "payment-service",
                        "message": "Read timed out"
                    }
                }]
            })
            .to_string(),
        ),
        ("GET", "/api/search/universal/absolute") => (
            200,
            json!({ "messages": [{ "message": { "source": "payment-service" } }] }).to_string(),
        ),
        ("GET", "/api/streams") => (
            200,
            json!({ "streams": [{ "id": "stream-1", "title": "Payments" }] }).to_string(),
        ),
        ("GET", "/api/qualitygates/project_status") => {
            (200, json!({ "projectStatus": { "status": "OK" } }).to_string())
        }
        ("GET", "/api/measures/component") => (
            200,
            json!({
                "component": {
                    "measures": [{ "metric": "bugs", "value": "0" }]
                }
            })
            .to_string(),
        ),
        ("GET", "/api/v1/projectVersions/88/issues") => (
            200,
            json!({
                "data": [{ "friority": "Critical", "issueName": "SQL Injection", "fullFileName": "Pay.java", "lineNumber": 42 }]
            })
            .to_string(),
        ),
        _ => (404, json!({ "error": format!("{method} {path}") }).to_string()),
    }
}

#[tokio::test]
async fn bitbucket_draft_pr_validates_version_and_confirms_creation() {
    let profile = mock_profile("https://dc.company.local");
    let ctx = McpContext::new(None, None, None);
    let mut args = json!({
        "project":"CORE", "repo":"pay", "from_ref":"feature",
        "to_ref":"main", "title":"Draft", "reviewers":["ada"],
        "draft":true, "dry_run":true
    });
    let (http, recorded) = spawn_in_memory_mock();
    let preview = dispatch_tool(&http, &profile, "bitbucket_create_pr", &args, &ctx)
        .await
        .unwrap();
    assert_eq!(preview["body"]["draft"], true);
    assert!(recorded.lock().unwrap().is_empty());
    args["draft"] = json!(false);
    let preview = dispatch_tool(&http, &profile, "bitbucket_create_pr", &args, &ctx)
        .await
        .unwrap();
    assert!(preview["body"].get("draft").is_none());
    args["draft"] = json!("true");
    assert!(
        dispatch_tool(&http, &profile, "bitbucket_create_pr", &args, &ctx)
            .await
            .is_err()
    );
    args["draft"] = json!(true);
    args["dry_run"] = json!(false);

    for (version, response_draft, expected_requests, success) in [
        ("8.17.9", Some(true), 1, false),
        ("8.18.0", Some(true), 2, true),
        ("9.0.0", Some(false), 2, false),
        ("unknown", Some(true), 1, false),
    ] {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        let version = version.to_owned();
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            recorded.lock().unwrap().push((
                req.url().path().to_string(),
                req.body()
                    .and_then(|body| body.as_bytes())
                    .map(<[u8]>::to_vec),
            ));
            if req.method() == reqwest::Method::GET {
                (200, json!({"version":version}).to_string())
            } else {
                (201, json!({"id":8, "draft":response_draft}).to_string())
            }
        }));
        let result = dispatch_tool(&http, &profile, "bitbucket_create_pr", &args, &ctx).await;
        assert_eq!(result.is_ok(), success);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), expected_requests);
        assert_eq!(requests[0].0, "/rest/api/1.0/application-properties");
        if expected_requests == 2 {
            let body = requests[1].1.as_ref().unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(body).unwrap()["draft"],
                true
            );
            if !success {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("Tekrar denemeden önce"));
            }
        }
    }
}

#[tokio::test]
async fn legacy_bridge_followup_routes_options_and_validates_mutations() {
    let (http, recorded) = spawn_in_memory_mock();
    let mut profile = mock_profile("https://dc.company.local");
    profile.bitbucket_default_reviewers = vec!["team-reviewer".into(), "security".into()];
    let ctx = McpContext::new(None, None, None);
    dispatch_tool(
        &http,
        &profile,
        "jira_transition",
        &json!({
            "key":"PROJ-101","transition_id":"21",
            "fields":{"resolution":{"name":"Done"}},
            "update":{"comment":[{"add":{"body":"done"}}]}
        }),
        &ctx,
    )
    .await
    .unwrap();
    dispatch_tool(
        &http,
        &profile,
        "jira_transition",
        &json!({
            "key":"PROJ-101","to":"In Progress",
            "fields":{"customfield_10":"team"}
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert!(dispatch_tool(
        &http,
        &profile,
        "jira_transition",
        &json!({
            "key":"PROJ-101","transition_id":"21","fields":[]
        }),
        &ctx
    )
    .await
    .is_err());
    assert!(dispatch_tool(
        &http,
        &profile,
        "jira_transition",
        &json!({
            "key":"PROJ-101","transition_id":"21","to":"Done"
        }),
        &ctx
    )
    .await
    .is_err());
    let editmeta = dispatch_tool(
        &http,
        &profile,
        "jira_editmeta",
        &json!({
            "key":"PROJ-101","search":"TEAM"
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert!(editmeta["fields"].get("summary").is_none());
    assert_eq!(editmeta["fields"]["customfield_10"]["name"], "Team");

    let configured_pr = dispatch_tool(
        &http,
        &profile,
        "bitbucket_create_pr",
        &json!({
            "project":"CORE","repo":"pay","from_ref":"feature","to_ref":"main",
            "title":"Configured reviewers","dry_run":true
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(
        configured_pr["body"]["reviewers"][0]["user"]["name"],
        "team-reviewer"
    );
    assert_eq!(
        configured_pr["body"]["reviewers"][1]["user"]["name"],
        "security"
    );

    for (tool, args) in [
        (
            "bitbucket_commits",
            json!({"project":"CORE","repo":"pay","ref":"feature/a","start":2,"limit":5}),
        ),
        (
            "bitbucket_branches",
            json!({"project":"CORE","repo":"pay","filter":"feature","start":3,"limit":7}),
        ),
    ] {
        let response = dispatch_tool(&http, &profile, tool, &args, &ctx)
            .await
            .unwrap();
        assert_eq!(response["values"].as_array().unwrap().len(), 1);
        assert_eq!(response["values"][0]["jira_keys"][0], "PROJ-101");
    }
    let preview = dispatch_tool(
        &http,
        &profile,
        "bitbucket_comment_pr",
        &json!({
            "project":"CORE","repo":"pay","pr":7,"text":"Review","path":"src/main.rs",
            "line":12,"line_type":"CONTEXT","file_type":"FROM","diff_type":"RANGE",
            "from_hash":"abc","to_hash":"def","dry_run":true
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(preview["body"]["anchor"]["fileType"], "FROM");
    assert_eq!(preview["body"]["anchor"]["diffType"], "RANGE");
    assert_eq!(preview["body"]["anchor"]["fromHash"], "abc");
    assert!(dispatch_tool(
        &http,
        &profile,
        "bitbucket_comment_pr",
        &json!({
            "project":"CORE","repo":"pay","pr":7,"text":"Review","path":"x",
            "line":1,"line_type":"ADDED","file_type":"FROM","dry_run":true
        }),
        &ctx
    )
    .await
    .is_err());
    for args in [
        json!({"query":"error","stream_id":"stream-1"}),
        json!({"query":"error","from":"a","to":"b","stream_id":"stream-1"}),
    ] {
        dispatch_tool(&http, &profile, "graylog_search", &args, &ctx)
            .await
            .unwrap();
    }
    assert!(dispatch_tool(
        &http,
        &profile,
        "graylog_search",
        &json!({
            "query":"error","stream_id":"bad,id"
        }),
        &ctx
    )
    .await
    .is_err());
    let requests = recorded.lock().unwrap();
    let transition = requests
        .iter()
        .find(|r| r.method == "POST" && r.path_and_query.ends_with("/transitions"))
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&transition.body).unwrap();
    assert_eq!(body["transition"]["id"], "21");
    assert_eq!(body["fields"]["resolution"]["name"], "Done");
    assert_eq!(body["update"]["comment"][0]["add"]["body"], "done");
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.method == "GET" && r.path_and_query.ends_with("/transitions"))
            .count(),
        1
    );
    assert!(requests.iter().any(|r| r.method == "POST"
        && r.path_and_query.ends_with("/transitions")
        && r.body.contains("\"customfield_10\":\"team\"")));
    assert!(requests
        .iter()
        .any(|r| r.path_and_query.contains("/commits?")
            && r.path_and_query.contains("until=feature%2Fa")
            && r.path_and_query.contains("start=2")));
    assert!(requests
        .iter()
        .any(|r| r.path_and_query.contains("/branches?")
            && r.path_and_query.contains("filterText=feature")
            && r.path_and_query.contains("start=3")));
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path_and_query.contains("/search/universal/")
                && r.path_and_query.contains("filter=streams%3Astream-1"))
            .count(),
        2
    );
}

#[tokio::test]
async fn jira_worklogs_filter_by_day_and_add_leaves_estimate() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://jira.local");
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let logs = jira
        .worklogs("PROJ-101", Some("2026-12-15"), Some("2026-12-15"))
        .await
        .unwrap();
    assert_eq!(logs["count"], 1);
    assert_eq!(logs["total_seconds"], 5400);

    let preview = jira
        .add_worklog(&AddWorklogRequest {
            key: "PROJ-101",
            started: "2026-12-15T09:00:00.000+0300",
            time_spent_seconds: 5400,
            comment: Some("Analiz"),
            dry_run: true,
        })
        .await
        .unwrap();
    assert_eq!(preview["dry_run"], true);
    assert_eq!(recorded.lock().unwrap().len(), 1, "dry-run yazmamalı");

    let created = jira
        .add_worklog(&AddWorklogRequest {
            key: "PROJ-101",
            started: "2026-12-15T09:00:00.000+0300",
            time_spent_seconds: 5400,
            comment: Some("Analiz"),
            dry_run: false,
        })
        .await
        .unwrap();
    assert_eq!(created["id"], "501");
    let requests = recorded.lock().unwrap();
    let post = requests.last().unwrap();
    assert_eq!(
        post.path_and_query,
        "/rest/api/2/issue/PROJ-101/worklog?adjustEstimate=leave"
    );
    let body: serde_json::Value = serde_json::from_str(&post.body).unwrap();
    assert_eq!(body["timeSpentSeconds"], 5400);
    assert_eq!(body["started"], "2026-12-15T09:00:00.000+0300");
}

#[tokio::test]
async fn tempo_worklog_add_resolves_issue_worker_attributes_and_dedupes() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://jira.local/rest/api/2");
    let tempo = TempoClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();

    let skipped = tempo
        .add_worklog(&AddTempoWorklog {
            issue: "PROJ-101",
            date: "2026-12-15",
            start: "09:00",
            time_spent_seconds: 1800,
            comment: Some("Tekrar"),
            attributes: Vec::new(),
            worker: None,
            idempotency_key: Some("[TED:2026-12-15:a]"),
            dry_run: false,
        })
        .await
        .unwrap();
    assert_eq!(skipped["skipped"], true);

    let created = tempo
        .add_worklog(&AddTempoWorklog {
            issue: "PROJ-101",
            date: "2026-12-15",
            start: "10:30",
            time_spent_seconds: 3600,
            comment: Some("Kod inceleme"),
            attributes: vec![("_Account_".into(), "ACC-1".into())],
            worker: None,
            idempotency_key: Some("[TED:2026-12-15:b]"),
            dry_run: false,
        })
        .await
        .unwrap();
    assert_eq!(created["created"][0]["tempoWorklogId"], 2);

    let unknown = tempo
        .add_worklog(&AddTempoWorklog {
            issue: "PROJ-101",
            date: "2026-12-15",
            start: "09:00",
            time_spent_seconds: 60,
            comment: None,
            attributes: vec![("_Nope_".into(), "x".into())],
            worker: Some("JIRAUSER1"),
            idempotency_key: None,
            dry_run: true,
        })
        .await
        .unwrap_err();
    assert!(unknown.to_string().contains("_Account_"));

    let requests = recorded.lock().unwrap();
    assert!(requests.iter().all(|r| r.host == "jira.local"));
    let search = requests
        .iter()
        .find(|r| r.path_and_query == "/rest/tempo-timesheets/4/worklogs/search")
        .unwrap();
    let search_body: serde_json::Value = serde_json::from_str(&search.body).unwrap();
    assert_eq!(search_body["worker"], json!(["JIRAUSER1"]));
    assert_eq!(search_body["taskKey"], json!(["PROJ-101"]));
    let posts: Vec<_> = requests
        .iter()
        .filter(|r| r.method == "POST" && r.path_and_query == "/rest/tempo-timesheets/4/worklogs")
        .collect();
    assert_eq!(posts.len(), 1, "yalnızca yeni kayıt yazılmalı");
    let body: serde_json::Value = serde_json::from_str(&posts[0].body).unwrap();
    assert_eq!(body["worker"], "JIRAUSER1");
    assert_eq!(body["originTaskId"], "10101");
    assert_eq!(body["started"], "2026-12-15T10:30:00.000");
    assert_eq!(body["timeSpentSeconds"], 3600);
    assert_eq!(body["comment"], "Kod inceleme\n\n[TED:2026-12-15:b]");
    assert_eq!(body["attributes"]["_Account_"]["value"], "ACC-1");
    assert_eq!(body["attributes"]["_Account_"]["workAttributeId"], 21);
}

#[tokio::test]
async fn tempo_worklog_update_keeps_unchanged_fields_and_delete_works() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://jira.local/rest/api/2");
    let tempo = TempoClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let update = |dry_run| UpdateTempoWorklog {
        id: "77",
        date: None,
        start: "09:00",
        time_spent_seconds: Some(7200),
        comment: None,
        attributes: Vec::new(),
        dry_run,
    };
    let preview = tempo.update_worklog(&update(true)).await.unwrap();
    assert_eq!(preview["dry_run"], true);
    assert!(recorded.lock().unwrap().iter().all(|r| r.method != "PUT"));
    tempo.update_worklog(&update(false)).await.unwrap();
    tempo.delete_worklog("77", false).await.unwrap();
    assert!(tempo
        .update_worklog(&UpdateTempoWorklog {
            time_spent_seconds: None,
            ..update(false)
        })
        .await
        .is_err());
    let requests = recorded.lock().unwrap();
    let put = requests.iter().find(|r| r.method == "PUT").unwrap();
    let body: serde_json::Value = serde_json::from_str(&put.body).unwrap();
    assert_eq!(body["worker"], "JIRAUSER1");
    assert_eq!(body["originTaskId"], "10101");
    assert_eq!(body["started"], "2026-12-15T09:00:00.000");
    assert_eq!(body["timeSpentSeconds"], 7200);
    assert_eq!(body["comment"], "Eski");
    assert_eq!(body["attributes"]["_Account_"]["value"], "ACC-1");
    assert!(requests
        .iter()
        .any(|r| r.method == "DELETE" && r.path_and_query.ends_with("/worklogs/77")));
}

#[tokio::test]
async fn tempo_mcp_tools_route_through_jira_connection() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://jira.local");
    let ctx = McpContext::new(None, None, None);
    let result = dispatch_tool(
        &http,
        &profile,
        "tempo_worklogs",
        &json!({ "from": "2026-12-15", "to": "2026-12-15", "workers": ["ada"] }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(result["count"], 1);
    assert_eq!(result["total_seconds"], 1800);
    let preview = dispatch_tool(
        &http,
        &profile,
        "jira_worklog_add",
        &json!({ "key": "PROJ-101", "date": "2026-12-15", "start": "08:15",
                 "utc_offset": "+03:00", "time": "1h", "dry_run": true }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(preview["body"]["started"], "2026-12-15T08:15:00.000+0300");
    assert!(recorded
        .lock()
        .unwrap()
        .iter()
        .all(|r| r.auth.as_deref() == Some("Bearer jira-pat")));
}

fn mock_profile(base_url: &str) -> ProfileConfig {
    let ep = |token: &str| ServiceEndpoint {
        url: Some(base_url.to_string()),
        api_url: None,
        username: None,
        token: zeroize::Zeroizing::new(token.to_string()),
        default_namespace: None,
        openshift_oauth: None,
        allow_process_environment: None,
    };
    ProfileConfig {
        jira: Some(ep("jira-pat")),
        confluence: Some(ep("confl-pat")),
        confluence_local: None,
        bitbucket: Some(ep("bb-pat")),
        bitbucket_default_reviewers: Vec::new(),
        sonarqube: Some(ep("sonar-pat")),
        fortify: Some(ep("fortify-tok")),
        graylog: Some(ep("graylog-tok")),
        openshift: Some(ServiceEndpoint {
            url: None,
            api_url: Some(base_url.to_string()),
            username: None,
            token: zeroize::Zeroizing::new("ocp-tok".to_string()),
            default_namespace: Some("prod-core".to_string()),
            openshift_oauth: None,
            allow_process_environment: None,
        }),
        jenkins: None,
        graylog_environments: Default::default(),
        graylog_default_environment: None,
        openshift_clusters: Default::default(),
        openshift_default_cluster: None,
        release_gate: Default::default(),
        graylog_chunks: Default::default(),
        databases: Default::default(),
        default_database: None,
    }
}

#[tokio::test]
async fn all_seven_clients_send_expected_auth_headers_and_paths() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://dc.company.local");

    // Jira
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let res = jira
        .search_paged("project = PROJ", None, 0, 5, false)
        .await
        .unwrap();
    assert_eq!(res["issues"][0]["key"], "PROJ-101");
    let trans = jira
        .transition_issue("PROJ-101", "In Progress")
        .await
        .unwrap();
    assert_eq!(trans["transition_id"], "21");

    // Confluence
    let confl = ConfluenceClient::new(&http, profile.confluence.as_ref().unwrap()).unwrap();
    let page = confl.read_page("4242").await.unwrap();
    assert!(page["body_markdown"]
        .as_str()
        .unwrap()
        .contains("## Runbook"));
    assert!(page["body_markdown"]
        .as_str()
        .unwrap()
        .contains("**payment**"));

    // Bitbucket
    let bb = BitbucketClient::new(&http, profile.bitbucket.as_ref().unwrap()).unwrap();
    let builds = bb.build_status("abc123def").await.unwrap();
    assert_eq!(builds["values"][0]["state"], "SUCCESSFUL");

    // OpenShift
    let oc = OpenShiftClient::new(&http, profile.openshift.as_ref().unwrap()).unwrap();
    let logs = oc.pod_logs("pay-pod-1", None, 50, None).await.unwrap();
    assert!(logs.contains("ERROR timeout"));
    let _ = oc.rollout_restart("payment-service", None).await.unwrap();

    // Graylog (Basic Auth <token>:token)
    let gl = GraylogClient::new(&http, profile.graylog.as_ref().unwrap()).unwrap();
    let gl_res = gl.search_relative("level:ERROR", 900, 10).await.unwrap();
    assert_eq!(
        gl_res["messages"][0]["message"]["source"],
        "payment-service"
    );

    // SonarQube
    let sonar = SonarQubeClient::new(&http, profile.sonarqube.as_ref().unwrap()).unwrap();
    let sonar_res = sonar.project_status("payment-service", None).await.unwrap();
    assert_eq!(sonar_res["quality_gate"]["status"], "OK");

    // Fortify (Authorization: FortifyToken fortify-tok)
    let fortify = FortifyClient::new(&http, profile.fortify.as_ref().unwrap()).unwrap();
    let fort_res = fortify
        .list_issues("88", Some("critical"), 10)
        .await
        .unwrap();
    assert_eq!(fort_res["data"][0]["issueName"], "SQL Injection");

    let reqs = recorded.lock().unwrap().clone();
    assert!(reqs.iter().any(|r| {
        r.path_and_query.starts_with("/rest/api/2/search?")
            && r.auth.as_deref() == Some("Bearer jira-pat")
    }));
    assert!(reqs.iter().any(|r| {
        r.path_and_query
            .starts_with("/api/search/universal/relative?")
            && r.auth
                .as_deref()
                .map(|a| a.starts_with("Basic "))
                .unwrap_or(false)
    }));
    assert!(reqs.iter().any(|r| {
        r.path_and_query
            .starts_with("/api/v1/projectVersions/88/issues?")
            && r.auth.as_deref() == Some("FortifyToken fortify-tok")
    }));
    assert!(reqs.iter().any(|r| {
        r.method == "PATCH"
            && r.path_and_query == "/apis/apps/v1/namespaces/prod-core/deployments/payment-service"
            && r.content_type.as_deref() == Some("application/strategic-merge-patch+json")
            && r.body.contains("kubectl.kubernetes.io/restartedAt")
    }));
}

#[tokio::test]
async fn legacy_bridge_parity_operations_route_through_service_clients() {
    let (http, recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://dc.company.local");
    let ctx = McpContext::new(None, None, None);

    let created_issue = dispatch_tool(
        &http,
        &profile,
        "jira_create",
        &json!({
            "project": "PROJ",
            "summary": "New issue",
            "issue_type": "Task",
            "priority": "High",
            "labels": ["triage"],
            "assignee": "ada"
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(created_issue["key"], "PROJ-202");
    dispatch_tool(
        &http,
        &profile,
        "jira_update",
        &json!({"key":"PROJ-101","summary":"Updated summary","labels":["ready"]}),
        &ctx,
    )
    .await
    .unwrap();
    dispatch_tool(
        &http,
        &profile,
        "jira_assign",
        &json!({"key":"PROJ-101","username":"ada"}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "jira_subtasks",
            &json!({"key":"PROJ-101"}),
            &ctx
        )
        .await
        .unwrap()["subtasks"][0]["key"],
        "PROJ-102"
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "jira_editmeta",
            &json!({"key":"PROJ-101"}),
            &ctx
        )
        .await
        .unwrap()["fields"]["summary"]["required"],
        true
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "jira_transitions",
            &json!({"key":"PROJ-101"}),
            &ctx
        )
        .await
        .unwrap()["transitions"][0]["id"],
        "21"
    );
    assert_eq!(
        dispatch_tool(&http, &profile, "jira_priorities", &json!({}), &ctx)
            .await
            .unwrap()[0]["name"],
        "High"
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "jira_user",
            &json!({"username":"ada"}),
            &ctx
        )
        .await
        .unwrap()["name"],
        "ada"
    );

    assert_eq!(
        dispatch_tool(&http, &profile, "confluence_spaces", &json!({}), &ctx)
            .await
            .unwrap()["results"][0]["key"],
        "OPS"
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "confluence_space",
            &json!({"key":"OPS"}),
            &ctx
        )
        .await
        .unwrap()["name"],
        "Operations"
    );
    let without_storage = dispatch_tool(
        &http,
        &profile,
        "confluence_read",
        &json!({"page_id":"4242","include_storage":false}),
        &ctx,
    )
    .await
    .unwrap();
    assert!(without_storage["body"]["storage"].get("value").is_none());
    assert!(without_storage["body_markdown"].is_string());
    dispatch_tool(
        &http,
        &profile,
        "confluence_create_page",
        &json!({"space_key":"OPS","title":"New page","storage":"<p>Text</p>"}),
        &ctx,
    )
    .await
    .unwrap();
    let updated = dispatch_tool(
        &http,
        &profile,
        "confluence_update_page",
        &json!({"page_id":"4242","title":"Updated runbook","storage":"<p>Updated</p>"}),
        &ctx,
    )
    .await
    .unwrap();
    assert!(updated["body_markdown"]
        .as_str()
        .unwrap()
        .contains("Updated"));

    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_create_pr",
            &json!({
                "project":"CORE","repo":"pay","from_ref":"feature/new",
                "to_ref":"main","title":"Add feature","reviewers":["ada"],"dry_run":true
            }),
            &ctx
        )
        .await
        .unwrap()["dry_run"],
        true
    );
    let pr = dispatch_tool(
        &http,
        &profile,
        "bitbucket_create_pr",
        &json!({
            "project":"CORE","repo":"pay","from_ref":"feature/new",
            "to_ref":"main","title":"Add feature","reviewers":["ada"]
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(pr["id"], 8);
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_view_pr",
            &json!({"project":"CORE","repo":"pay","pr":7}),
            &ctx
        )
        .await
        .unwrap()["changes"][0]["path"]["toString"],
        "src/main.rs"
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_pr_comments",
            &json!({"project":"CORE","repo":"pay","pr":7}),
            &ctx
        )
        .await
        .unwrap()["activities"][0]["action"],
        "COMMENTED"
    );
    let preview = dispatch_tool(
        &http,
        &profile,
        "bitbucket_comment_pr",
        &json!({
            "project":"CORE","repo":"pay","pr":7,"text":"Review",
            "path":"src/main.rs","line":12,"line_type":"ADDED","dry_run":true
        }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["body"]["anchor"]["line"], 12);
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_comment_pr",
            &json!({
                "project":"CORE","repo":"pay","pr":7,"text":"Review",
                "path":"src/main.rs","line":12,"line_type":"ADDED"
            }),
            &ctx
        )
        .await
        .unwrap()["id"],
        99
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_delete_pr_comment",
            &json!({"project":"CORE","repo":"pay","pr":7,"comment_id":99,"dry_run":true}),
            &ctx
        )
        .await
        .unwrap()["dry_run"],
        true
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_delete_pr_comment",
            &json!({"project":"CORE","repo":"pay","pr":7,"comment_id":99}),
            &ctx
        )
        .await
        .unwrap()["deleted_comment_id"],
        99
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_review_status",
            &json!({
                "project":"CORE","repo":"pay","pr":7,
                "user_slug":"ada","status":"APPROVED","dry_run":true
            }),
            &ctx
        )
        .await
        .unwrap()["body"]["status"],
        "APPROVED"
    );
    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "bitbucket_review_status",
            &json!({
                "project":"CORE","repo":"pay","pr":7,
                "user_slug":"ada","status":"APPROVED"
            }),
            &ctx
        )
        .await
        .unwrap()["status"],
        "APPROVED"
    );
    assert!(dispatch_tool(
        &http,
        &profile,
        "bitbucket_comment_pr",
        &json!({
            "project":"CORE","repo":"pay","pr":7,"text":"Bad anchor",
            "path":"src/main.rs","line_type":"ADDED"
        }),
        &ctx,
    )
    .await
    .is_err());

    assert_eq!(
        dispatch_tool(
            &http,
            &profile,
            "graylog_search",
            &json!({
                "query":"level:ERROR",
                "from":"2026-12-08T00:00:00.000Z",
                "to":"2026-12-08T01:00:00.000Z",
                "fields":"timestamp,message"
            }),
            &ctx
        )
        .await
        .unwrap()["messages"][0]["message"]["source"],
        "payment-service"
    );
    assert_eq!(
        dispatch_tool(&http, &profile, "graylog_streams", &json!({}), &ctx)
            .await
            .unwrap()["streams"][0]["id"],
        "stream-1"
    );

    let requests = recorded.lock().unwrap();
    let created_issue = requests
        .iter()
        .find(|request| request.method == "POST" && request.path_and_query == "/rest/api/2/issue")
        .unwrap();
    assert_eq!(created_issue.auth.as_deref(), Some("Bearer jira-pat"));
    let issue_body: serde_json::Value = serde_json::from_str(&created_issue.body).unwrap();
    assert_eq!(issue_body["fields"]["assignee"]["name"], "ada");
    let created_pr = requests
        .iter()
        .find(|request| {
            request.method == "POST"
                && request.path_and_query == "/rest/api/1.0/projects/CORE/repos/pay/pull-requests"
        })
        .unwrap();
    let pr_body: serde_json::Value = serde_json::from_str(&created_pr.body).unwrap();
    assert_eq!(pr_body["fromRef"]["id"], "refs/heads/feature/new");
    assert_eq!(pr_body["reviewers"][0]["user"]["name"], "ada");
    let anchored_comment = requests
        .iter()
        .find(|request| {
            request.method == "POST"
                && request.path_and_query
                    == "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/comments"
                && request.body.contains("\"anchor\"")
        })
        .unwrap();
    let comment_body: serde_json::Value = serde_json::from_str(&anchored_comment.body).unwrap();
    assert_eq!(comment_body["anchor"]["fileType"], "TO");
    assert_eq!(comment_body["anchor"]["lineType"], "ADDED");
    assert!(requests.iter().any(|request| {
        request.method == "GET"
            && request
                .path_and_query
                .starts_with("/api/search/universal/absolute?")
            && request
                .path_and_query
                .contains("fields=timestamp%2Cmessage")
    }));
    assert!(!requests.iter().any(|request| {
        request.path_and_query.contains("/pull-requests/7/comments")
            && request.method == "POST"
            && request.body.contains("dry_run")
    }));
}

#[tokio::test]
async fn correlation_and_mcp_dispatch_work_end_to_end() {
    let (http, _recorded) = spawn_in_memory_mock();
    let profile = mock_profile("https://dc.company.local");

    let diag = diagnose_issue(
        &http,
        &profile,
        &DiagnoseOptions {
            issue_key: "PROJ-101".to_string(),
            project: Some("CORE".to_string()),
            repo: Some("pay".to_string()),
            sonar_project: Some("payment-service".to_string()),
            namespace: None,
            graylog_query: None,
            graylog_environment: None,
            cluster: None,
            range_seconds: 3600,
        },
    )
    .await;

    assert_eq!(diag["jira"]["status"], "ok");
    assert_eq!(diag["confluence"]["status"], "ok");
    assert_eq!(diag["bitbucket"]["status"], "ok");
    assert_eq!(diag["bitbucket"]["data"]["matching_prs"][0]["id"], 7);
    assert_eq!(
        diag["bitbucket"]["data"]["builds"]["values"][0]["state"],
        "SUCCESSFUL"
    );
    assert_eq!(diag["graylog"]["status"], "ok");
    assert_eq!(diag["sonarqube"]["status"], "ok");
    assert_eq!(diag["openshift"]["status"], "ok");

    let health = service_health(
        &http,
        &profile,
        &ServiceHealthOptions {
            service_name: "payment-service".to_string(),
            namespace: None,
            sonar_project: None,
            fortify_version: Some("88".to_string()),
            graylog_environment: None,
            cluster: None,
            range_seconds: 900,
        },
    )
    .await;
    assert_eq!(health["openshift"]["data"]["pods"][0]["ready"], true);
    assert_eq!(health["fortify"]["data"]["data"][0]["friority"], "Critical");

    let mcp_out = dispatch_tool(
        &http,
        &profile,
        "radar_diagnose",
        &json!({ "issue_key": "PROJ-101", "project": "CORE", "repo": "pay" }),
        &McpContext::new(None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(mcp_out["jira"]["status"], "ok");
}

#[tokio::test]
async fn trace_merges_graylog_and_pod_logs_into_one_timeline() {
    let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded_bg = Arc::clone(&recorded);
    let http = RadarHttp::with_mock(Arc::new(move |req| {
        let path = req.url().path().to_string();
        let query = req.url().query().unwrap_or("").to_string();
        recorded_bg.lock().unwrap().push(format!("{path}?{query}"));
        match path.as_str() {
            "/api/search/universal/relative" => (
                200,
                json!({ "messages": [
                    { "message": { "timestamp": "2026-12-15T07:00:01.000Z", "source": "gateway", "message": "req abc-123 in" } }
                ]})
                .to_string(),
            ),
            "/api/v1/namespaces/prod-core/pods" => (
                200,
                json!({ "items": [
                    { "metadata": { "name": "order-1" }, "status": { "phase": "Running" } },
                    { "metadata": { "name": "order-2" }, "status": { "phase": "Running" } },
                    { "metadata": { "name": "cart-1" }, "status": { "phase": "Running" } },
                    { "metadata": { "name": "order-old" }, "status": { "phase": "Succeeded" } }
                ]})
                .to_string(),
            ),
            "/api/v1/namespaces/prod-core/pods/order-1/log" => (
                200,
                "2026-12-15T07:00:00.500000000Z abc-123 received\n2026-12-15T07:00:02.000000000Z ERROR abc-123 timeout\n2026-12-15T07:00:02.100000000Z ERROR abc-123 timeout\n2026-12-15T07:00:03.000000000Z other".to_string(),
            ),
            "/api/v1/namespaces/prod-core/pods/order-2/log" => (500, "boom".to_string()),
            _ => (404, String::new()),
        }
    }));
    let profile = mock_profile("https://dc.local");
    let opts = crate::trace::TraceOptions {
        id: "abc-123".into(),
        namespace: None,
        pod_filter: Some("ORDER".into()),
        range_seconds: 600,
        limit: 50,
        tail: 500,
        skip_pods: false,
        graylog_environment: None,
        cluster: None,
    };
    let report = crate::trace::trace(&http, &profile, &opts).await.unwrap();
    assert_eq!(report["graylog"]["status"], "ok");
    assert_eq!(report["openshift"]["status"], "ok");
    assert_eq!(report["openshift"]["pods_scanned"], 2);
    assert_eq!(report["openshift"]["matched_pods"], json!(["order-1"]));
    assert_eq!(report["openshift"]["failed_pods"][0]["pod"], "order-2");
    let timeline = report["timeline"].as_array().unwrap();
    assert_eq!(timeline.len(), 3);
    assert_eq!(timeline[0]["source"], "order-1");
    assert_eq!(timeline[1]["source"], "gateway");
    assert_eq!(timeline[2]["repeat"], 2);

    let calls = recorded.lock().unwrap().clone();
    let graylog = calls
        .iter()
        .find(|c| c.starts_with("/api/search/universal/relative"))
        .unwrap();
    assert!(graylog.contains("query=%22abc-123%22"));
    assert!(calls.iter().any(
        |c| c.starts_with("/api/v1/namespaces/prod-core/pods/order-1/log?")
            && c.contains("timestamps=true")
            && c.contains("tailLines=500")
    ));
    assert!(!calls.iter().any(|c| c.contains("cart-1")));

    let via_mcp = dispatch_tool(
        &http,
        &profile,
        "radar_trace",
        &json!({ "id": "abc-123", "skip_pods": true }),
        &McpContext::new(None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(via_mcp["openshift"]["status"], "skipped");
    assert_eq!(via_mcp["timeline"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn dashboard_prs_and_sonar_branch_send_expected_queries() {
    let profile = mock_profile("https://dc.company.local");
    let ctx = McpContext::new(None, None, None);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    let http = RadarHttp::with_mock(Arc::new(move |req| {
        recorded.lock().unwrap().push(format!(
            "{}?{}",
            req.url().path(),
            req.url().query().unwrap_or("")
        ));
        (
            200,
            json!({"values": [], "projectStatus": {}, "component": {}}).to_string(),
        )
    }));
    dispatch_tool(
        &http,
        &profile,
        "bitbucket_dashboard_prs",
        &json!({"role": "reviewer", "limit": 500}),
        &ctx,
    )
    .await
    .unwrap();
    assert!(dispatch_tool(
        &http,
        &profile,
        "bitbucket_dashboard_prs",
        &json!({"role": "boss"}),
        &ctx
    )
    .await
    .is_err());
    dispatch_tool(
        &http,
        &profile,
        "sonar_status",
        &json!({"project": "pay", "branch": "release/r1"}),
        &ctx,
    )
    .await
    .unwrap();
    let requests = requests.lock().unwrap();
    assert!(requests[0].starts_with("/rest/api/1.0/dashboard/pull-requests?"));
    assert!(requests[0].contains("role=REVIEWER") && requests[0].contains("limit=100"));
    assert!(requests
        .iter()
        .filter(|r| r.contains("project_status") || r.contains("measures"))
        .all(|r| r.contains("branch=release%2Fr1")));
    assert_eq!(
        requests.len(),
        3,
        "invalid role is rejected before a request"
    );
}

fn query_param(query: &str, name: &str) -> Option<u64> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| v.parse().ok()).flatten()
    })
}

/// Jira with 250 issues; pages after `fail_from` (startAt) fail with 500.
fn paged_jira(fail_from: Option<u64>) -> (RadarHttp, Arc<Mutex<Vec<String>>>) {
    let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded_bg = Arc::clone(&recorded);
    let http = RadarHttp::with_mock(Arc::new(move |req| {
        let query = req.url().query().unwrap_or("").to_string();
        recorded_bg.lock().unwrap().push(query.clone());
        let start = query_param(&query, "startAt").unwrap_or(0);
        let max = query_param(&query, "maxResults").unwrap_or(50).min(100);
        if fail_from.is_some_and(|f| start >= f) {
            return (500, "down".to_string());
        }
        let issues: Vec<_> = (start..(start + max).min(250))
            .map(|i| json!({ "key": format!("PROJ-{i}"), "fields": {} }))
            .collect();
        (
            200,
            json!({ "startAt": start, "maxResults": max, "total": 250, "issues": issues })
                .to_string(),
        )
    }));
    (http, recorded)
}

#[tokio::test]
async fn jira_search_pages_and_reports_completeness() {
    let (http, recorded) = paged_jira(None);
    let profile = mock_profile("https://jira.local");
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();

    let first = jira.search_paged("x", None, 0, 10, false).await.unwrap();
    assert_eq!(first["returned"], 10);
    assert_eq!(first["complete"], false);
    assert_eq!(first["next_start"], 10);
    assert_eq!(first["total"], 250);

    let page = jira.search_paged("x", None, 240, 50, false).await.unwrap();
    assert_eq!(page["returned"], 10);
    assert_eq!(page["complete"], true);
    assert!(page["next_start"].is_null());

    recorded.lock().unwrap().clear();
    let all = jira.search_paged("x", None, 0, 10, true).await.unwrap();
    assert_eq!(all["returned"], 250);
    assert_eq!(all["complete"], true);
    assert_eq!(all["pages"], 3);
    assert_eq!(all["issues"][249]["key"], "PROJ-249");
    let starts: Vec<u64> = recorded
        .lock()
        .unwrap()
        .iter()
        .filter_map(|q| query_param(q, "startAt"))
        .collect();
    assert_eq!(starts, vec![0, 100, 200]);

    let big = jira.search_paged("x", None, 0, 150, false).await.unwrap();
    assert_eq!(big["returned"], 150, "limit above one page is honoured");
}

#[tokio::test]
async fn jira_search_preserves_order_and_query_encoding() {
    let (http, recorded) = paged_jira(None);
    let profile = mock_profile("https://jira.local");
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let result = jira
        .search_paged(
            "project = PROJ AND text ~ \"x&y\"",
            Some("*all,-comment"),
            7,
            2,
            false,
        )
        .await
        .unwrap();
    assert_eq!(result["returned"], 2);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        ["jql=project+%3D+PROJ+AND+text+%7E+%22x%26y%22&startAt=7&maxResults=2&fields=*all%2C-comment"]
    );
}

#[tokio::test]
async fn jira_search_returns_partial_results_with_error() {
    let (http, _) = paged_jira(Some(100));
    let profile = mock_profile("https://jira.local");
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let partial = jira.search_paged("x", None, 0, 0, true).await.unwrap();
    assert_eq!(partial["returned"], 100);
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["next_start"], 100);
    assert!(partial["error"].is_string());

    let (http, _) = paged_jira(Some(0));
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    assert!(
        jira.search_paged("x", None, 0, 10, false).await.is_err(),
        "nothing read: plain error"
    );
}

#[tokio::test]
async fn jira_create_and_update_dry_run_with_custom_fields() {
    let recorded = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let recorded_bg = Arc::clone(&recorded);
    let http = RadarHttp::with_mock(Arc::new(move |req| {
        let method = req.method().as_str().to_string();
        let path = req.url().path().to_string();
        recorded_bg
            .lock()
            .unwrap()
            .push((method.clone(), path.clone()));
        match (method.as_str(), path.as_str()) {
            ("GET", "/rest/api/2/issue/createmeta/PROJ/issuetypes") => (
                200,
                json!({ "startAt":0, "total":1, "values": [{ "id": "10001", "name": "Story", "subtask":false }] }).to_string(),
            ),
            ("GET", "/rest/api/2/issue/createmeta/PROJ/issuetypes/10001") => (
                200,
                json!({ "startAt":0, "total":4, "values": [
                    { "fieldId": "summary", "name": "Summary", "required": true, "hasDefaultValue": false },
                    { "fieldId": "priority", "name": "Priority", "required": true, "hasDefaultValue": true },
                    { "fieldId": "customfield_1", "name": "Team", "required": true, "hasDefaultValue": false },
                    { "fieldId": "customfield_2", "name": "Points", "required": false, "hasDefaultValue": false }
                ]})
                .to_string(),
            ),
            ("GET", "/rest/api/2/issue/PROJ-1/editmeta") => (
                200,
                json!({ "fields": { "summary": { "name": "Summary" }, "customfield_2": { "name": "Points" } } })
                    .to_string(),
            ),
            _ => (404, String::new()),
        }
    }));
    let profile = mock_profile("https://jira.local");
    let jira = JiraClient::new(&http, profile.jira.as_ref().unwrap()).unwrap();
    let extra =
        tools::jira::parse_fields_object(r#"{"customfield_2": 5, "customfield_9": "x"}"#).unwrap();
    let out = jira
        .create_issue(&tools::jira::CreateIssueRequest {
            project: "PROJ",
            summary: "S",
            description: "",
            issue_type: "story",
            priority: None,
            labels: &[],
            parent: None,
            assignee: None,
            extra_fields: Some(&extra),
            dry_run: true,
        })
        .await
        .unwrap();
    assert_eq!(out["dry_run"], true);
    assert_eq!(out["body"]["fields"]["customfield_2"], 5);
    assert_eq!(out["check"]["missing_required"][0]["id"], "customfield_1");
    assert_eq!(out["check"]["unknown_fields"], json!(["customfield_9"]));
    assert_eq!(out["check"]["ok"], false);

    let dup = tools::jira::parse_fields_object(r#"{"summary": "again"}"#).unwrap();
    let err = jira
        .create_issue(&tools::jira::CreateIssueRequest {
            project: "PROJ",
            summary: "S",
            description: "",
            issue_type: "Story",
            priority: None,
            labels: &[],
            parent: None,
            assignee: None,
            extra_fields: Some(&dup),
            dry_run: true,
        })
        .await;
    assert!(err.is_err(), "a field given twice is refused");
    assert!(tools::jira::parse_fields_object("[1]").is_err());

    let upd = jira
        .update_issue_with(
            "PROJ-1",
            json!({ "customfield_2": 3, "customfield_9": 1 }),
            true,
        )
        .await
        .unwrap();
    assert_eq!(upd["method"], "PUT");
    assert_eq!(upd["check"]["unknown_fields"], json!(["customfield_9"]));
    assert!(
        recorded.lock().unwrap().iter().all(|(m, _)| m == "GET"),
        "dry runs only read"
    );
}

type Calls = Arc<Mutex<Vec<(String, String, String)>>>;

fn approval_mock(pr: serde_json::Value, builds: serde_json::Value) -> (RadarHttp, Calls) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    let http = RadarHttp::with_mock(Arc::new(move |req| {
        let path = req.url().path().to_string();
        let query = req.url().query().unwrap_or_default().to_string();
        let body = req
            .body()
            .and_then(|b| b.as_bytes())
            .map(|b| String::from_utf8_lossy(b).to_string())
            .unwrap_or_default();
        let method = req.method().as_str().to_string();
        recorded
            .lock()
            .unwrap()
            .push((method.clone(), format!("{path}?{query}"), body));
        let base = "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7";
        match (method.as_str(), path.as_str()) {
            ("GET", "/plugins/servlet/applinks/whoami") => (200, "bob\n".to_string()),
            ("GET", p) if p == base => (200, pr.to_string()),
            ("GET", p) if p == format!("{base}/merge") => (
                200,
                json!({ "canMerge": false, "conflicted": false, "vetoes": [] }).to_string(),
            ),
            ("GET", "/rest/build-status/1.0/commits/abc123") => (200, builds.to_string()),
            ("PUT", p) if p == format!("{base}/participants/bob") => {
                (200, json!({ "status": "APPROVED" }).to_string())
            }
            ("POST", p) if p == format!("{base}/comments") => {
                (201, json!({ "id": 55 }).to_string())
            }
            ("POST", p) if p == format!("{base}/decline") => (
                200,
                json!({ "id": 7, "state": "DECLINED", "version": 4 }).to_string(),
            ),
            _ => (
                404,
                json!({ "error": format!("{method} {path}") }).to_string(),
            ),
        }
    }));
    (http, requests)
}

fn open_pr() -> serde_json::Value {
    json!({
        "id": 7, "version": 3, "state": "OPEN", "title": "PROJ-1 fix",
        "author": { "user": { "name": "ada", "slug": "ada", "displayName": "Ada" } },
        "reviewers": [{ "user": { "name": "bob", "slug": "bob" }, "status": "UNAPPROVED" }],
        "fromRef": { "displayId": "feature/PROJ-1", "latestCommit": "abc123" },
        "toRef": { "displayId": "main" }
    })
}

#[tokio::test]
async fn bitbucket_approve_validates_before_approving() {
    let profile = mock_profile("https://dc.company.local");
    let ctx = McpContext::new(None, None, None);
    let args = json!({ "project": "CORE", "repo": "pay", "pr": 7 });
    let ok_builds = json!({ "values": [{ "state": "SUCCESSFUL", "name": "CI" }] });

    let (http, requests) = approval_mock(open_pr(), ok_builds.clone());
    let report = dispatch_tool(&http, &profile, "bitbucket_approve_pr", &args, &ctx)
        .await
        .unwrap();
    assert_eq!(report["approved"], true);
    assert_eq!(report["user_slug"], "bob");
    assert_eq!(report["validation"]["ok"], true);
    assert!(requests
        .lock()
        .unwrap()
        .iter()
        .any(|(m, p, _)| m == "PUT" && p.contains("/participants/bob")));

    let failed_builds = json!({ "values": [{ "state": "FAILED", "name": "CI" }] });
    let (http, requests) = approval_mock(open_pr(), failed_builds.clone());
    let report = dispatch_tool(&http, &profile, "bitbucket_approve_pr", &args, &ctx)
        .await
        .unwrap();
    assert_eq!(report["approved"], false);
    assert_eq!(report["validation"]["ok"], false);
    assert!(!requests.lock().unwrap().iter().any(|(m, _, _)| m == "PUT"));

    let mut forced = args.clone();
    forced["force"] = json!(true);
    let (http, _) = approval_mock(open_pr(), failed_builds);
    let report = dispatch_tool(&http, &profile, "bitbucket_approve_pr", &forced, &ctx)
        .await
        .unwrap();
    assert_eq!(report["approved"], true);
    assert_eq!(report["forced"], true);

    let mut own = args.clone();
    own["user_slug"] = json!("ada");
    let (http, requests) = approval_mock(open_pr(), ok_builds.clone());
    let report = dispatch_tool(&http, &profile, "bitbucket_approve_pr", &own, &ctx)
        .await
        .unwrap();
    assert_eq!(report["approved"], false);
    assert!(!requests
        .lock()
        .unwrap()
        .iter()
        .any(|(_, p, _)| p.contains("whoami")));

    let mut approved_pr = open_pr();
    approved_pr["reviewers"][0]["status"] = json!("APPROVED");
    let (http, requests) = approval_mock(approved_pr, ok_builds.clone());
    let report = dispatch_tool(&http, &profile, "bitbucket_approve_pr", &args, &ctx)
        .await
        .unwrap();
    assert_eq!(report["approved"], true);
    assert!(!requests.lock().unwrap().iter().any(|(m, _, _)| m == "PUT"));

    let mut dry = args.clone();
    dry["dry_run"] = json!(true);
    let (http, requests) = approval_mock(open_pr(), ok_builds);
    let report = dispatch_tool(&http, &profile, "bitbucket_approve_pr", &dry, &ctx)
        .await
        .unwrap();
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["request"]["body"]["status"], "APPROVED");
    assert!(!requests.lock().unwrap().iter().any(|(m, _, _)| m == "PUT"));
}

#[tokio::test]
async fn bitbucket_decline_uses_current_version_and_adds_reason() {
    let profile = mock_profile("https://dc.company.local");
    let ctx = McpContext::new(None, None, None);
    let builds = json!({ "values": [] });

    let (http, requests) = approval_mock(open_pr(), builds.clone());
    let preview = dispatch_tool(
        &http,
        &profile,
        "bitbucket_decline_pr",
        &json!({ "project": "CORE", "repo": "pay", "pr": 7, "dry_run": true }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(preview["dry_run"], true);
    assert!(preview["path"]
        .as_str()
        .unwrap()
        .ends_with("/decline?version=3"));
    assert!(requests.lock().unwrap().iter().all(|(m, _, _)| m == "GET"));

    let (http, requests) = approval_mock(open_pr(), builds.clone());
    let result = dispatch_tool(
        &http,
        &profile,
        "bitbucket_decline_pr",
        &json!({ "project": "CORE", "repo": "pay", "pr": 7, "comment": "Kapsam dışı" }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(result["declined"], true);
    assert_eq!(result["state"], "DECLINED");
    assert_eq!(result["comment_id"], 55);
    let posts: Vec<_> = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _, _)| m == "POST")
        .cloned()
        .collect();
    assert_eq!(posts.len(), 2);
    assert!(posts[0].1.contains("/comments") && posts[0].2.contains("Kapsam dışı"));
    assert!(posts[1].1.ends_with("/decline?version=3"));

    let mut merged = open_pr();
    merged["state"] = json!("MERGED");
    let (http, requests) = approval_mock(merged, builds);
    assert!(dispatch_tool(
        &http,
        &profile,
        "bitbucket_decline_pr",
        &json!({ "project": "CORE", "repo": "pay", "pr": 7 }),
        &ctx,
    )
    .await
    .is_err());
    assert!(!requests.lock().unwrap().iter().any(|(m, _, _)| m == "POST"));
}

#[tokio::test]
async fn bitbucket_tag_commit_404_uses_exact_filtered_tag_list() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NAME: &str = "deployto-demo-5_build_app-dev";
    const REF: &str = "refs/tags/deployto-demo-5_build_app-dev";
    const TAG_OBJECT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const OTHER_SHA: &str = "cccccccccccccccccccccccccccccccccccccccc";
    for (mode, expected_calls, error_contains) in [
        ("exact", 3, None),
        ("near_only", 2, Some("Exact Bitbucket tag not found")),
        ("wrong_history", 3, Some("does not start at verified SHA")),
        ("initial_denied", 1, Some("HTTP 403")),
        ("paginated", 4, None),
        ("missing_commit", 2, Some("no full commit SHA")),
        ("bad_cursor", 2, Some("cursor did not advance")),
        ("tag_list_denied", 2, Some("HTTP 403")),
        ("stale_list", 2, Some("tag list is stale")),
        ("duplicate", 2, Some("duplicate exact tag refs")),
        ("invalid_page", 2, Some("no values array")),
        ("no_pagination", 2, Some("pagination metadata missing")),
        ("history_error", 3, Some("HTTP 404")),
        ("direct", 1, None),
        ("bounded", 21, Some("page limit reached")),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            let n = seen.fetch_add(1, Ordering::SeqCst);
            let path = req.url().path();
            assert!(path.contains("/projects/CORE/repos/pay/"));
            assert_eq!(req.method().as_str(), "GET");
            let query: std::collections::HashMap<_, _> = req.url().query_pairs().collect();
            let exact = json!({"id":REF,"latestCommit":SHA,"hash":TAG_OBJECT});
            let similar = json!({"id":format!("{REF}-other"),"latestCommit":OTHER_SHA});
            if n == 0 {
                assert!(path.ends_with("/commits"));
                assert_eq!(query["until"], REF);
                return match mode {
                    "initial_denied" => (403, "forbidden".into()),
                    "direct" => (200, json!({"values":[{"id":SHA}]}).to_string()),
                    _ => (404, "not found".into()),
                };
            }
            if path.ends_with("/tags") {
                assert_eq!(query["filterText"], NAME);
                assert_eq!(query["limit"], "100");
                if mode == "bounded" {
                    assert_eq!(query["start"], ((n - 1) * 37).to_string());
                    return (
                        200,
                        json!({"values":[similar],"isLastPage":false,"nextPageStart":n*37})
                            .to_string(),
                    );
                }
                if n == 2 {
                    assert_eq!(mode, "paginated");
                    assert_eq!(query["start"], "37");
                    return (
                        200,
                        json!({"values":[similar,exact],"isLastPage":true}).to_string(),
                    );
                }
                assert_eq!(n, 1);
                assert_eq!(query["start"], "0");
                if mode == "tag_list_denied" {
                    return (403, "forbidden".into());
                }
                let page = match mode {
                    "near_only" => {
                        json!({"values":[similar, {"id":format!("refs/heads/{NAME}"),"latestCommit":SHA}],"isLastPage":true})
                    }
                    "paginated" => {
                        json!({"values":[similar],"isLastPage":false,"nextPageStart":37})
                    }
                    "missing_commit" => {
                        json!({"values":[{"id":REF,"hash":TAG_OBJECT}],"isLastPage":true})
                    }
                    "bad_cursor" => {
                        json!({"values":[similar],"isLastPage":false,"nextPageStart":0})
                    }
                    "stale_list" => {
                        json!({"values":[exact],"isLastPage":true,"_radar_cache":{"status":"stale"}})
                    }
                    "duplicate" => {
                        json!({"values":[exact,{"id":REF,"latestCommit":OTHER_SHA}],"isLastPage":true})
                    }
                    "invalid_page" => json!({"isLastPage":true}),
                    "no_pagination" => json!({"values":[similar]}),
                    _ => json!({"values":[similar,exact],"isLastPage":true}),
                };
                return (200, page.to_string());
            }
            assert!(path.ends_with("/commits"));
            assert_eq!(
                query["until"], SHA,
                "must not use tag object hash or near match"
            );
            assert_eq!(query["start"], "0");
            assert_eq!(query["limit"], "1");
            if mode == "history_error" {
                return (404, "missing commit".into());
            }
            (200,json!({"values":[{"id":if mode=="wrong_history"{OTHER_SHA}else{SHA},"message":"DEMO-5"}]}).to_string())
        }));
        let profile = mock_profile("https://dc.company.local");
        let bb = BitbucketClient::new(&http, profile.bitbucket.as_ref().unwrap()).unwrap();
        let result = bb
            .list_repository_items("CORE", "pay", "commits", Some(REF), 0, 1)
            .await;
        if let Some(expected) = error_contains {
            let error = result.unwrap_err().to_string();
            assert!(error.contains(expected), "{mode}: {error}");
        } else {
            assert_eq!(result.unwrap()["values"][0]["id"], SHA, "{mode}");
        }
        assert_eq!(calls.load(Ordering::SeqCst), expected_calls, "{mode}");
    }
}

/// Paged mock: `total` items over pages of 100, honouring `start`.
fn paged_mock(total: usize, key: &'static str) -> RadarHttp {
    RadarHttp::with_mock(Arc::new(move |req| {
        let q: std::collections::HashMap<String, String> = req
            .url()
            .query_pairs()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let start: usize = q.get("start").and_then(|s| s.parse().ok()).unwrap_or(0);
        let end = (start + 100).min(total);
        let values: Vec<_> = (start..end)
            .map(|i| match key {
                "build" => json!({ "key": format!("b{i}"), "state": "SUCCESSFUL" }),
                _ => json!({ "id": format!("refs/heads/feature/x{i}"), "displayId": format!("feature/x{i}"), "latestCommit": format!("{i:040x}") }),
            })
            .collect();
        (
            200,
            json!({ "values": values, "start":start,"size":values.len(), "isLastPage": end >= total, "nextPageStart": end })
                .to_string(),
        )
    }))
}

#[tokio::test]
async fn build_status_all_pages_to_one_complete_list() {
    let http = paged_mock(230, "build");
    let profile = mock_profile("https://bitbucket.local");
    let bb = BitbucketClient::new(&http, profile.bitbucket.as_ref().unwrap()).unwrap();
    let all = bb.build_status_all("abc123").await.unwrap();
    assert_eq!(all["size"], 230);
    assert_eq!(all["start"], 0);
    assert_eq!(all["isLastPage"], true);
    assert_eq!(all["values"].as_array().unwrap().len(), 230);
}

#[tokio::test]
async fn exact_branch_finds_one_branch_beyond_the_first_page() {
    let http = paged_mock(450, "branch");
    let profile = mock_profile("https://bitbucket.local");
    let bb = BitbucketClient::new(&http, profile.bitbucket.as_ref().unwrap()).unwrap();
    let hit = bb
        .exact_branch("CORE", "pay", "feature/x333")
        .await
        .unwrap();
    assert_eq!(hit["size"], 1);
    assert_eq!(hit["values"][0]["id"], "refs/heads/feature/x333");
    assert_eq!(hit["isLastPage"], true);
    // A prefix of other names is not a match.
    let none = bb.exact_branch("CORE", "pay", "feature/x").await.unwrap();
    assert_eq!(none["size"], 0);
}

#[tokio::test]
async fn paging_beyond_the_cap_fails_instead_of_truncating() {
    let http = paged_mock(6000, "build");
    let profile = mock_profile("https://bitbucket.local");
    let bb = BitbucketClient::new(&http, profile.bitbucket.as_ref().unwrap()).unwrap();
    assert!(bb.build_status_all("abc123").await.is_err());
}

#[tokio::test]
async fn exact_epic_paging_never_launders_partial_or_stale_upstream_pages() {
    // Exercise both all-builds and exact-branch readers with the same shared
    // pager. A malformed later page must fail the entire read, not leave a
    // plausible first-page success.
    for scenario in [
        "stale",
        "error",
        "wrong_start",
        "no_start",
        "wrong_size",
        "no_size",
        "oversized",
        "missing_last",
        "no_cursor",
        "same_cursor",
        "overlap",
        "empty_nonfinal",
    ] {
        for branch in [false, true] {
            let http = RadarHttp::with_mock(Arc::new(move |req| {
                let q: std::collections::HashMap<String, String> = req
                    .url()
                    .query_pairs()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                let start = q["start"].parse::<u64>().unwrap();
                let items = vec![
                    json!({"id":"refs/heads/feature/exact","displayId":"feature/exact","latestCommit":"a".repeat(40),"key":"ci","state":"SUCCESSFUL"}),
                ];
                let mut page = json!({"values":items,"start":start,"size":1,"isLastPage":start>0,"nextPageStart":start+1});
                // Most bad cases are on the final page, after a valid first
                // page, to catch aggregation that accidentally hides defects.
                if start > 0 {
                    match scenario {
                        "stale" => page["_radar_cache"] = json!({"status":"stale"}),
                        "error" => page["_error"] = json!("synthetic failure"),
                        "wrong_start" => page["start"] = json!(start + 10),
                        "no_start" => {
                            page.as_object_mut().unwrap().remove("start");
                        }
                        "wrong_size" => page["size"] = json!(2),
                        "no_size" => {
                            page.as_object_mut().unwrap().remove("size");
                        }
                        "oversized" => {
                            page["values"] = json!(vec![json!({"key":"ci"}); 101]);
                            page["size"] = json!(101);
                        }
                        "missing_last" => {
                            page.as_object_mut().unwrap().remove("isLastPage");
                        }
                        "no_cursor" => {
                            page["isLastPage"] = json!(false);
                            page.as_object_mut().unwrap().remove("nextPageStart");
                        }
                        "same_cursor" => {
                            page["isLastPage"] = json!(false);
                            page["nextPageStart"] = json!(start);
                        }
                        "overlap" => {
                            page["isLastPage"] = json!(false);
                            page["values"] = json!([{"key":"ci"},{"key":"ci2"}]);
                            page["size"] = json!(2);
                            page["nextPageStart"] = json!(start + 1);
                        }
                        "empty_nonfinal" => {
                            page["isLastPage"] = json!(false);
                            page["values"] = json!([]);
                            page["size"] = json!(0);
                        }
                        _ => unreachable!(),
                    }
                }
                (200, page.to_string())
            }));
            let profile = mock_profile("https://bitbucket.local");
            let bb = BitbucketClient::new(&http, profile.bitbucket.as_ref().unwrap()).unwrap();
            let value = if branch {
                bb.exact_branch("CORE", "pay", "feature/exact").await
            } else {
                bb.build_status_all("abc123").await
            };
            assert!(value.is_err(), "{scenario}, branch={branch}: {value:?}");
        }
    }
}
