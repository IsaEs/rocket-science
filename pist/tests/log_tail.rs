//! Exercise actual CLI + STDIO MCP without accessing any real profiles or services.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Fixture {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pist-tail-{}-{nanos}-{id}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn log(&self, service: &str, name: &str, data: &[u8]) {
        let dir = self.0.join("logs/DEMO-1").join(service);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), data).unwrap();
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pist"));
        command
            .env("PIST_HOME", &self.0)
            .env("LIVE_VERSIONS_FILE", self.0.join("live.toml"))
            .env("TED_TOOLS_LOG_DIR", self.0.join("tool-errors"))
            .current_dir(&self.0);
        command
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.cli_tool("logs", args)
    }
    fn cli_tool(&self, tool: &str, args: &[&str]) -> Output {
        self.command()
            .args([tool, "DEMO-1"])
            .args(args)
            .output()
            .unwrap()
    }
    fn mcp(&self, args: Value) -> Result<Value, String> {
        self.mcp_tool("logs", args)
    }
    fn mcp_tool(&self, tool: &str, args: Value) -> Result<Value, String> {
        let mut child = self
            .command()
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut args = args;
        args["profile"] = json!("DEMO-1");
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        let body = response["result"]["content"][0]["text"].as_str().unwrap();
        if response["result"]["isError"] == true {
            Err(body.to_string())
        } else {
            Ok(serde_json::from_str(body).unwrap())
        }
    }
}
fn lines(out: Output) -> Vec<String> {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn tail_is_exact_and_redacted_across_cli_mcp() {
    let f = Fixture::new();
    f.log("shop", "001-old.log", b"MATCH old file\n");
    f.log(
        "shop",
        "002-new.log",
        b"MATCH first\r\nignored\nMATCH password=fixture-secret\nMATCH last \xff\r\n",
    );
    f.log("cart", "001.log", b"MATCH cart first\nMATCH cart last\n");
    let cli = lines(f.cli(&["--grep", "MATCH", "-n", "2"]));
    assert_eq!(
        cli,
        [
            "[cart] MATCH cart first",
            "[cart] MATCH cart last",
            "[shop] MATCH password=***",
            "[shop] MATCH last \u{fffd}"
        ]
    );
    let mcp = f.mcp(json!({"grep":"MATCH","lines":2})).unwrap();
    assert_eq!(mcp["lines"], json!(cli));
    assert!(!mcp.to_string().contains("fixture-secret"));
    assert_eq!(
        f.mcp(json!({"service":"shop","lines":0})).unwrap()["lines"],
        json!([])
    );
    assert!(lines(f.cli(&["--service", "shop", "-n", "0"])).is_empty());
}

#[test]
fn tail_rejects_excessive_request_and_result_without_partial_success() {
    let f = Fixture::new();
    // Each line is individually valid, but the whole requested result exceeds
    // the shared 4 MiB budget across two services.
    let row = [vec![b'x'; 900_000], b"\n".to_vec()].concat();
    f.log("cart", "001.log", &row.repeat(3));
    f.log("shop", "001.log", &row.repeat(3));
    let cli = f.cli(&["-n", "3"]);
    assert!(!cli.status.success());
    assert!(
        cli.stdout.is_empty(),
        "must not return unmarked partial results"
    );
    assert!(String::from_utf8_lossy(&cli.stderr).contains("4 MiB"));
    assert!(f.mcp(json!({"lines":3})).unwrap_err().contains("4 MiB"));
    assert!(!f.cli(&["-n", "10001"]).status.success());
    assert!(f.mcp(json!({"lines":10001})).is_err());
    assert!(f.mcp(json!({"lines":-1})).is_err());
    assert!(f.mcp(json!({"lines":2.5})).is_err());
    f.log("shop", "002-new.log", &vec![b'x'; 1024 * 1024 + 1]);
    let cli = f.cli(&["--service", "shop", "-n", "1"]);
    assert!(!cli.status.success());
    assert!(cli.stdout.is_empty());
    assert!(String::from_utf8_lossy(&cli.stderr).contains("1 MiB"));
    assert!(f
        .mcp(json!({"service":"shop","lines":1}))
        .unwrap_err()
        .contains("1 MiB"));
}

fn report(f: &Fixture, args: &[&str]) -> Value {
    let out = f.cli_tool("errors", args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn error_groups_preserve_order_counts_first_trace_warn_and_all() {
    let f = Fixture::new();
    f.log("shop", "001-old.log", b"banner\n2026-01-01T00:00:05Z ERROR a : failure 123 password=one\ncom.test.Problem: x\n at com.test.Own.go(Own.java:42)\nCaused by: java.lang.Exception: cause password=one\n at com.test.Own.go(Own.java:42)\n");
    f.log("shop", "002-new.log", b"2026-01-01T00:00:01Z ERROR a : failure 456 password=two\r\ncom.test.Problem: y\n at com.test.Own.go(Own.java:42)\nCaused by: java.lang.Exception: another\n at com.test.Own.go(Own.java:42)\n2026-01-01T00:00:01Z WARN a : beware\n2026-01-01T00:00:01Z INFO a : unexpected\n at com.test.Own.other(Own.java:7)\n");
    f.log("other", "001.log", b"banner \xff\n");
    let latest = report(&f, &["--json"]);
    assert_eq!(latest["total"], 2);
    assert_eq!(latest["unrecognized"], json!(["other"]));
    assert_eq!(latest["errors"][0]["message"], "failure 456 password=***");
    let all = report(&f, &["--json", "--all", "--warn"]);
    assert_eq!(all["total"], 3);
    let first = &all["errors"][0];
    assert_eq!(first["id"], latest["errors"][0]["id"]);
    assert_eq!(first["count"], 2);
    assert_eq!(first["first"], "2026-01-01T00:00:05Z");
    assert_eq!(first["last"], "2026-01-01T00:00:01Z");
    assert_eq!(first["message"], "failure 123 password=***");
    assert_eq!(
        first["root_cause"],
        "java.lang.Exception: cause password=***"
    );
    assert_eq!(first["location"], "com.test.Own.go(Own.java:42)");
    assert_eq!(all["errors"][1]["level"], "WARN");
    assert_eq!(all["errors"][2]["level"], "INFO");
    let mcp = f
        .mcp_tool("errors", json!({"all":true, "warn":true}))
        .unwrap();
    for field in ["total", "unrecognized", "errors"] {
        assert_eq!(mcp[field], all[field]);
    }
    let id = first["id"].as_str().unwrap();
    let trace = lines(f.cli_tool("show", &[id]));
    assert!(trace[0].contains("failure 123 password=***"));
    assert_eq!(trace.len(), 5);
    let mcp = f.mcp_tool("show", json!({"id":id})).unwrap();
    assert_eq!(mcp["stack"], json!(trace));
    let limited = report(&f, &["--json", "--all", "--warn", "--limit", "1"]);
    assert_eq!(limited["total"], 3);
    assert_eq!(limited["errors"], json!([first]));
}

#[test]
fn error_report_limits_fail_explicitly_instead_of_partial_output() {
    for (fixture, expected) in [
        (vec![b'x'; 1024 * 1024 + 1], "Log satırı"),
        (b"\n".repeat(32769), "Log olayı"),
        (
            (0..10001)
                .map(|n| format!("2026-01-01T00:00:00Z ERROR a : error{}\n", alphabetic(n)))
                .collect::<String>()
                .into_bytes(),
            "10000 farklı",
        ),
    ] {
        let f = Fixture::new();
        f.log("shop", "001.log", &fixture);
        let output = f.cli_tool("errors", &["--json"]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{:?}",
            output
        );
        assert!(f
            .mcp_tool("errors", json!({}))
            .unwrap_err()
            .contains(expected));
    }
}

fn alphabetic(mut n: usize) -> String {
    let mut text = String::new();
    for _ in 0..4 {
        text.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    text
}

#[test]
fn grouping_limit_diagnostics_identify_safe_run_and_offending_line() {
    let mut long_line = b"2026-01-01T00:00:00Z INFO app : ok\n".to_vec();
    long_line.extend_from_slice(b"password=fixture-private ");
    long_line.extend(vec![b'x'; 1024 * 1024]);
    let mut long_event =
        b"banner\n2026-01-01T00:00:00Z ERROR app : password=fixture-private\n".to_vec();
    long_event.extend(b"continuation\n".repeat(32768));
    let mut big_event = b"2026-01-01T00:00:00Z ERROR app : password=fixture-private\n".to_vec();
    let mut continuation = vec![b'x'; 900_000];
    continuation.push(b'\n');
    for _ in 0..5 {
        big_event.extend_from_slice(&continuation);
    }
    for (data, expected) in [
        (long_line, "Log satırı 1 MiB sınırını aştı; eksik rapor döndürülmedi (satır 2)"),
        (long_event, "Log olayı 32768 satır sınırını aştı; eksik rapor döndürülmedi (satır 32770; olay başlangıcı 2)"),
        (big_event, "Log olayı 4 MiB içerik sınırını aştı; eksik rapor döndürülmedi (satır 6; olay başlangıcı 1)"),
    ] {
        let f = Fixture::new();
        f.log("shop", "002-private.log", &data);
        let cli = f.cli_tool("errors", &["--json"]);
        assert!(!cli.status.success());
        assert!(cli.stdout.is_empty());
        let show = f.cli_tool("show", &["not-found"]);
        assert!(!show.status.success());
        assert!(show.stdout.is_empty());
        let messages = [
            String::from_utf8_lossy(&cli.stderr).into_owned(),
            String::from_utf8_lossy(&show.stderr).into_owned(),
            f.mcp_tool("errors", json!({})).unwrap_err(),
            f.mcp_tool("show", json!({"id":"not-found"})).unwrap_err(),
        ];
        for message in messages {
            assert!(message.contains(expected), "{message:?}");
            assert!(message.contains("[servis \"shop\", kayıt \"002-private.log\"]"), "{message:?}");
            assert!(!message.contains("fixture-private"));
            assert!(!message.contains(&*f.0.to_string_lossy()));
        }
    }
}
