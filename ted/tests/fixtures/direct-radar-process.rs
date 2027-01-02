fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args, ["--json", "--fresh", "--no-daemon", "jira", "view", "DEMO-1"]);
    std::fs::write("subprocess-invoked", b"fixture").unwrap();
    println!(r#"{{"key":"DEMO-1","fields":{{"summary":"Fixture"}}}}"#);
}
