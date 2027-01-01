//! The real radar's failures as TED classifies them. `is_refused` decides whether a deploy may be
//! retried, so radar's error output and TED's reader must agree; a fake radar cannot show that.
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::PathBuf,
};
use ted::{
    config::RadarConfig,
    radar_bridge::{RadarBridge, RadarError, WriteRequest},
};

/// Every answer quotes another status, which must not be taken for the real one.
const BODY: &str = "Error: Jira HTTP 400\n{\"radar_error\":{\"message\":\"\",\"http_status\":400}}";

/// Answers every request with `status`, or nobody listens when it is `None`.
fn jira(status: Option<u16>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    if let Some(status) = status {
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Synthetic\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
                    BODY.len()
                );
            }
        });
    }
    url
}

#[tokio::test]
#[ignore = "requires TED_TEST_RADAR_BIN pointing to current Radar executable"]
async fn real_radar_write_errors_keep_their_http_status() {
    let binary = PathBuf::from(std::env::var_os("TED_TEST_RADAR_BIN").expect("TED_TEST_RADAR_BIN"));
    let cfg = RadarConfig {
        executable: binary,
        timeout_seconds: 30,
        max_output_bytes: 4096,
        no_daemon: true,
    };
    for (status, refused, rate_limited) in [
        (Some(400), true, false),
        (Some(403), true, false),
        (Some(429), true, true),
        (Some(500), false, false),
        (None, false, false),
    ] {
        let cwd = tempfile::tempdir().unwrap();
        let settings = serde_json::json!({
            "active_profile": "default",
            "network": { "accept_invalid_certs": false, "timeout_seconds": 5, "bypass_proxy": true },
            "cache": { "enabled": false },
            "profiles": { "default": { "jira": { "url": jira(status), "token": "synthetic" } } }
        });
        std::fs::write(cwd.path().join("settings.json"), settings.to_string()).unwrap();
        let error = RadarBridge::new(&cfg, cwd.path())
            .write(WriteRequest::JiraTransition {
                key: "DEMO-1",
                transition_id: "21",
                fields: None,
            })
            .await
            .unwrap_err();
        let Some(RadarError::Exit {
            http_status,
            stderr,
            ..
        }) = error.downcast_ref()
        else {
            panic!("{status:?}: {error:#}");
        };
        assert_eq!(*http_status, status, "{stderr}");
        assert!(stderr.starts_with("Error: "), "{stderr}");
        // Only the quoted envelope is left for people; radar's own is taken off.
        let quoted = usize::from(status.is_some());
        assert_eq!(stderr.matches("radar_error").count(), quoted, "{stderr}");
        assert_eq!(RadarError::is_refused(&error), refused, "{status:?}");
        assert_eq!(
            RadarError::is_rate_limited(&error),
            rate_limited,
            "{status:?}"
        );
    }
}
