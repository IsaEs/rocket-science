//! Synthetic source identity/search only; never opens a network connection.
use std::{fs, process};
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.iter().any(|s| s == "graylog") {
        process::exit(1);
    }
    if args.iter().any(|s| s == "source-id") {
        // Tests populate a local digest. No search marker on this path.
        if let Ok(edited) = fs::read("replace-report-during-source") {
            fs::write("state/analyzer-reports.json", edited).unwrap();
        }
        let file = if std::path::Path::new("source2.json").exists() {
            if std::path::Path::new("source-seen").exists() { "source2.json" }
            else { fs::write("source-seen", "").unwrap(); "source.json" }
        } else { "source.json" };
        if let Ok(text) = fs::read_to_string(file) {
            print!("{text}");
            return;
        }
        process::exit(1);
    }
    if !args.iter().any(|s| s == "search") {
        process::exit(1);
    }
    use std::io::Write;
    let mut log = fs::OpenOptions::new().create(true).append(true).open("searches").unwrap();
    writeln!(log,"{}",args.join(" ")).unwrap();
    if args.iter().any(|s| s == "--provenance") {
        print!("{}",fs::read_to_string("proved-page.json").unwrap());
    } else {
        print!("{}",fs::read_to_string("legacy-page.json").unwrap());
    }
}
