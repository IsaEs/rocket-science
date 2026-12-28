// A real console binary used only by the isolated Windows desktop smoke.
use std::io::{self, Write};
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 2);
    let marker = std::fs::read_to_string("claude-fixture-root").unwrap();
    if marker == "fixture-3" || marker == "fixture-review" {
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
    loop {
        line.clear();
        assert_ne!(io::stdin().read_line(&mut line).unwrap(), 0);
        if line.trim() == "ping" { break; }
        // Only the opt-in synthetic native performance run keeps its fixture
        // child alive for multiple measured ConPTY round trips.
        assert!(std::path::Path::new("native-perf-terminal").is_file());
        let seq = line.trim().strip_prefix("perf-").unwrap();
        assert!(seq.parse::<u32>().is_ok());
        println!("TED_PERF_ECHO_{seq}");
        io::stdout().flush().unwrap();
    }
    std::fs::write("claude-fixture-proof", "exact-resume-cwd-and-input").unwrap();
    if marker == "fixture-review" && args[0] == "--session-id" {
        let cwd = std::env::current_dir().unwrap();
        let id = cwd.file_name().unwrap().to_str().unwrap();
        assert!(std::fs::read_to_string("TASK.md")
            .unwrap()
            .starts_with(&format!("# PR review run {id}")));
        assert!(std::path::Path::new("input.json").is_file());
        std::fs::write("result.json",format!(r#"{{"version":1,"run":"{id}","drafts":[{{"severity":"Not","path":"src/main/resources/application.yml","line":2,"text":"Synthetic local draft"}}]}}"#)).unwrap();
    }
    println!("TED_CLAUDE_DONE");
}
