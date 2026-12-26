//! Exercise TED's actual radar CLI invocation against an isolated Data Center fixture.
use serde_json::{json, Value};
use std::{collections::HashMap, process::Command, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};

#[tokio::test]
async fn cli_resolves_paged_tag_to_source_commit_after_ref_404() {
    const NAME: &str = "deployto-demo-42_app-dev";
    const REF: &str = "refs/tags/deployto-demo-42_app-dev";
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let settings = fixture.path().join("settings.json");
    std::fs::write(
        &settings,
        json!({
            "active_profile":"fixture",
            "profiles":{"fixture":{"bitbucket":{"url":base,"token":"synthetic-token"}}},
            "network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},
            "cache":{"enabled":false}
        })
        .to_string(),
    )
    .unwrap();
    let server = tokio::spawn(async move {
        for n in 0..4 {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut reader = BufReader::new(reader);
            let mut first = String::new();
            reader.read_line(&mut first).await.unwrap();
            let mut parts = first.split_whitespace();
            assert_eq!(parts.next(), Some("GET"));
            let url =
                reqwest::Url::parse(&format!("http://localhost{}", parts.next().unwrap())).unwrap();
            let query: HashMap<_, _> = url.query_pairs().collect();
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            assert!(headers.contains("authorization: bearer synthetic-token"));
            assert!(url
                .path()
                .starts_with("/rest/api/1.0/projects/CORE/repos/pay/"));
            let (status, body) = match n {
                0 => {
                    assert!(url.path().ends_with("/commits"));
                    assert_eq!(query["until"], REF);
                    (
                        "404 Not Found",
                        json!({"errors":[{"message":"Commit does not exist"}]}),
                    )
                }
                1 => {
                    assert!(url.path().ends_with("/tags"));
                    assert_eq!(query["filterText"], NAME);
                    assert_eq!(query["start"], "0");
                    (
                        "200 OK",
                        json!({"values":[{"id":format!("{REF}-other"),"latestCommit":"cccccccccccccccccccccccccccccccccccccccc"}],"isLastPage":false,"nextPageStart":51}),
                    )
                }
                2 => {
                    assert!(url.path().ends_with("/tags"));
                    assert_eq!(query["filterText"], NAME);
                    assert_eq!(query["start"], "51");
                    (
                        "200 OK",
                        json!({"values":[{"id":REF,"latestCommit":SHA,"hash":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}],"isLastPage":true}),
                    )
                }
                3 => {
                    assert!(url.path().ends_with("/commits"));
                    assert_eq!(query["until"], SHA);
                    assert_eq!(query["limit"], "1");
                    (
                        "200 OK",
                        json!({"values":[{"id":SHA,"message":"DEMO-42"}],"isLastPage":true}),
                    )
                }
                _ => unreachable!(),
            };
            let body = body.to_string();
            writer.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            writer.shutdown().await.unwrap();
        }
    });
    let out = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_radar"))
            .current_dir(fixture.path())
            .env("RADAR_SETTINGS_PATH", settings)
            .args([
                "--json",
                "--fresh",
                "--no-daemon",
                "bb",
                "commits",
                "--project",
                "CORE",
                "--repo",
                "pay",
                "--ref",
                REF,
                "--limit",
                "1",
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(data["values"][0]["id"], SHA);
    timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
}
