// Only a synthetic receipt; never opens a network connection.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.windows(2).any(|v| v == ["jira", "create"])
        && args.windows(2).any(|v| v == ["--parent", "DEMO-2"])
        && args.windows(2).any(|v| v == ["--summary", "CLI fixture"])
    {
        println!(r#"{{"key":"DEMO-21"}}"#);
    } else {
        eprintln!("unavailable synthetic command");
        std::process::exit(1);
    }
}
