// A real console binary used only by the isolated Windows desktop smoke.
use std::io::{self, Write};
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 2);
    let marker = std::fs::read_to_string("claude-fixture-root").unwrap();
    if marker == "fixture-3" {
        let expected = std::fs::read_to_string("expected-uuid").unwrap();
        let mode = std::fs::read_to_string("expected-mode").unwrap();
        assert_eq!(
            args,
            [mode, expected],
            "new or resumed handoff uses only the expected UUID"
        );
    } else {
        assert_eq!(args[0], "--resume");
        match args[1].as_str() {
            "12345678-1234-4abc-8def-123456789abc" => {
                assert_eq!(
                    std::fs::read_to_string("claude-fixture-root").unwrap(),
                    "fixture"
                );
            }
            "12345678-1234-4abc-8def-123456789abd" => {
                assert_eq!(
                    std::fs::read_to_string("claude-fixture-root").unwrap(),
                    "fixture-2"
                );
            }
            _ => panic!("not an exact fixture resume UUID"),
        }
    }
    assert!(std::path::Path::new("claude-fixture-root").is_file());
    println!("TED_CLAUDE_READY");
    io::stdout().flush().unwrap();
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "ping");
    std::fs::write("claude-fixture-proof", "exact-resume-cwd-and-input").unwrap();
    println!("TED_CLAUDE_DONE");
}
