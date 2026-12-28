// Synthetic radar for the epic integration test: `bb view-pr` prints ./pr.json, and
// fails when that file is absent. No network, no company data.
use std::{fs, process};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "view-pr") {
        match fs::read_to_string("pr.json") {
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
