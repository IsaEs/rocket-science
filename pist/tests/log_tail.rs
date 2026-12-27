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
        self.command()
            .args(["logs", "DEMO-1"])
            .args(args)
            .output()
            .unwrap()
    }
    fn mcp(&self, args: Value) -> Result<Value, String> {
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
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"logs","arguments":args}});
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
