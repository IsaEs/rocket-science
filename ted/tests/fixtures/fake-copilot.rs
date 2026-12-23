// Isolated native Windows ConPTY smoke only; no model, network or token.
use std::io::{self, Write};
fn main() {
    let args=std::env::args().skip(1).collect::<Vec<_>>();
    let expected=std::fs::read_to_string("expected-uuid").unwrap();
    let mode=std::fs::read_to_string("expected-mode").unwrap();
    assert_eq!(std::fs::read_to_string("copilot-fixture-root").unwrap(),"guided");
    if mode=="new" {
        assert_eq!(args.len(),4);
        assert_eq!(&args[..3],["--session-id",&expected,"--interactive"]);
        assert!(args[3].contains("DEMO-5")&&args[3].contains("ted_workspace_analysis_save")&&args[3].contains("cevabımı bekle"));
    } else {
        assert_eq!(args,vec![format!("--resume={expected}")]);
    }
    println!("TED_COPILOT_READY"); io::stdout().flush().unwrap();
    let mut line=String::new();io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(),"ping");
    std::fs::write("copilot-fixture-proof",mode).unwrap();
}
