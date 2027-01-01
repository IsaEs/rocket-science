//! Test-only, fixed synthetic Radar subprocess. No networking, config, auth,
//! arbitrary operations or real provider. The parent owns the temp fixture.
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let prefix = ["--json", "--fresh", "--no-daemon"];
    assert!(args.starts_with(&prefix.map(str::to_owned)));
    let tail = &args[prefix.len()..];
    assert!(
        tail == ["jira","view","DEMO-7"].map(str::to_owned)
        || tail == ["jira","search","--jql","project = DEMO AND text ~ \"x&y\"","--limit","100","--fields","summary,status"].map(str::to_owned),
        "unsupported synthetic request"
    );
    print!("{}", std::fs::read_to_string("fixture-result.json").expect("synthetic result"));
    if std::path::Path::new("fixture-error").exists() {
        eprintln!("Error: synthetic page failed");
        std::process::exit(3);
    }
}
