// Synthetic radar for the epic integration test: `bb view-pr` prints ./pr.json, and
// fails when that file is absent. No network, no company data.
use std::{fs, process};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
