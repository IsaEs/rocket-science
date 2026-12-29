// Standalone synthetic Radar contract for real TED HTTP/CLI/STDIO entry points.
use std::{env, fs, io::{self, BufRead, Write}, path::Path};
const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn reply(page: bool, partial: bool) -> String {
    let evidence = format!(r#""source":"local_mirror","complete":{},"issue_count":{},"issues":[],"remote_checked":false,"scope_profile":"fixture","output_limited":false,"excerpt_truncated":false"#, !partial, if partial {1} else {0});
    let identity = format!(r#""page_id":"42","title":"Fixture","title_truncated":false,"version":3,"dirty":true,"content_sha256":"{HASH}""#);
    if page {
        format!(r#"{{{evidence},{identity},"start_line":1,"total_lines":1,"next_line":null,"lines":[{{"line":1,"excerpt":"bounded synthetic","excerpt_truncated":false}}]}}"#)
    } else {
        format!(r#"{{{evidence},"count":1,"limit_reached":false,"hits":[{{{identity},"line":1,"excerpt":"bounded synthetic","excerpt_truncated":false}}]}}"#)
    }
}
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let root = fs::read_to_string("expected-root").unwrap();
    let partial = Path::new("partial").exists();
    if args.first().is_some_and(|a| a == "mcp") {
        assert_eq!(&args, &["mcp", "--allow-local-mirror", &root]);
        fs::OpenOptions::new().append(true).create(true).open("mcp-starts").unwrap().write_all(b"start\n").unwrap();
        for line in io::stdin().lock().lines() {
            let line = line.unwrap();
            let id = line.split("\"id\":").nth(1).unwrap().split(|c: char| !c.is_ascii_digit()).next().unwrap();
            let result = if line.contains("\"method\":\"initialize\"") {
                r#"{"serverInfo":{"name":"radar"}}"#.to_owned()
            } else if line.contains("\"method\":\"tools/list\"") {
                r#"{"tools":[{"name":"confluence_local_search"},{"name":"confluence_local_page"}]}"#.to_owned()
            } else {
                assert!(line.contains("\"method\":\"tools/call\""));
                assert!(line.contains("\"name\":\"confluence_local_page\"") || line.contains("\"name\":\"confluence_local_search\""));
                let page = line.contains("\"name\":\"confluence_local_page\"");
                let text = reply(page, partial).replace('\\', "\\\\").replace('"', "\\\"");
                if Path::new("invalid-rpc").exists() {
                    println!(r#"{{"jsonrpc":"2.0","id":999,"result":{{}}}}"#);
                    continue;
                }
                format!(r#"{{"content":[{{"type":"text","text":"{text}"}}],"isError":{partial}}}"#)
            };
            println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
        }
        return;
    }
    assert_eq!(&args[..2], &["--json", "--fresh"]);
    let i = args.iter().position(|arg| arg == "confluence").expect("no remote command allowed");
    let action = args.get(i + 1).unwrap().as_str();
    if action == "local-page" || action == "local-search" {
        assert!(args.contains(&format!("--confirm-root={root}")));
        println!("{}", reply(action == "local-page", partial));
        if partial { std::process::exit(3); }
    } else {
        assert!(["status", "find", "show", "diff"].contains(&action));
        assert!(args.contains(&format!("--mirror={root}")));
        assert!(!args.contains(&"--remote".to_owned()));
        let evidence = r#""source":"local_mirror","complete":true,"issue_count":0,"remote_checked":false"#;
        match action {
            "show" => println!(r#"{{{evidence},"id":"42","markdown":"local only","dirty":false}}"#),
            "diff" => println!(r#"{{{evidence},"id":"42","lines":[]}}"#),
            "find" => println!(r#"{{{evidence},"hits":[]}}"#),
            "status" => println!(r#"{{{evidence},"pages":[]}}"#),
            _ => unreachable!(),
        }
    }
}
