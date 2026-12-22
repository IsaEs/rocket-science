// A real console binary used only by the isolated Windows desktop smoke.
use std::io::{self, Write};
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args, ["--resume", "12345678-1234-4abc-8def-123456789abc"]);
    assert!(std::path::Path::new("claude-fixture-root").is_file());
    println!("TED_CLAUDE_READY");
    io::stdout().flush().unwrap();
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "ping");
    std::fs::write("claude-fixture-proof", "exact-resume-cwd-and-input").unwrap();
    println!("TED_CLAUDE_DONE");
}
