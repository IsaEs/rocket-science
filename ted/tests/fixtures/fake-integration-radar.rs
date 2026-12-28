// Synthetic radar for the epic integration test: `bb view-pr` prints ./pr.json, and
// fails when that file is absent. No network, no company data.
use std::{fs, process};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Jira reads: issue.json for `jira view`, prs.json for `jira prs`; absent = failure.
    if let Some(at) = args.iter().position(|a| a == "jira") {
        let file = if args.get(at + 1).is_some_and(|a| a == "view") {
            "issue.json"
        } else if args.get(at + 1).is_some_and(|a| a == "prs") {
            "prs.json"
        } else {
            ""
        };
        // After the first `jira view`, issue.gone makes it fail and issue2.json replaces it.
        let again = file == "issue.json" && fs::metadata("jseen").is_ok();
        if file == "issue.json" {
            let _ = fs::write("jseen", "1");
        }
        let file = if again && fs::metadata("issue.gone").is_ok() {
            ""
        } else if again && fs::metadata("issue2.json").is_ok() {
            "issue2.json"
        } else {
            file
        };
        match fs::read_to_string(file) {
            Ok(text) if !file.is_empty() => print!("{text}"),
            _ => {
                eprintln!("fixture: Jira unavailable");
                process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "view-pr") {
        // With pr2.json present, the second and later reads answer with it (the PR changed
        // while the conflict check ran).
        let second = fs::metadata("seen").is_ok() && fs::metadata("pr2.json").is_ok();
        let _ = fs::write("seen", "1");
        match fs::read_to_string(if second { "pr2.json" } else { "pr.json" }) {
            Ok(text) => print!("{text}"),
            Err(_) => {
                eprintln!("fixture: Bitbucket unavailable");
                process::exit(1);
            }
        }
        return;
    }
    eprintln!("fixture: unsupported {args:?}");
    process::exit(1);
}
