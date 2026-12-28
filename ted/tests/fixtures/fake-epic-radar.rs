// Synthetic radar for the epic PR gate test. Scenario in ./scenario; every call is
// appended to ./calls. No network, no company data.
use std::{fs, io::Write};

const SRC: &str = "0123456789abcdef0123456789abcdef01234567";
const SRC2: &str = "2222222222222222222222222222222222222222";
const TGT: &str = "1111111111111111111111111111111111111111";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = fs::read_to_string("scenario").unwrap_or_default();
    let scenario = scenario.trim();
    let op = args.iter().find(|a| matches!(a.as_str(), "view-pr" | "merge-status" | "builds" | "branches")).cloned().unwrap_or_default();
    let mut calls = fs::OpenOptions::new().create(true).append(true).open("calls").unwrap();
    writeln!(calls, "{}", args.join(" ")).unwrap();
    let prs = fs::read_to_string("calls").unwrap().lines().filter(|l| l.contains("view-pr")).count();
    match op.as_str() {
        "view-pr" => {
            let src = if scenario == "changing" && prs > 1 { SRC2 } else { SRC };
            let draft = scenario == "draft";
            let from_slug = if scenario == "fork" { "fork" } else { "svc" };
            let status = if scenario == "unreviewed" { "UNAPPROVED" } else { "APPROVED" };
            println!(r#"{{"pull_request":{{"id":7,"state":"OPEN","draft":{draft},"author":{{"user":{{"slug":"dev"}}}},"fromRef":{{"id":"refs/heads/feature/x","displayId":"feature/x","latestCommit":"{src}","repository":{{"slug":"{from_slug}","project":{{"key":"DEMO"}}}}}},"toRef":{{"id":"refs/heads/epic/example","displayId":"epic/example","latestCommit":"{TGT}","repository":{{"slug":"svc","project":{{"key":"DEMO"}}}}}},"reviewers":[{{"user":{{"slug":"rev"}},"status":"{status}","lastReviewedCommit":"{src}"}}]}},"changes":[]}}"#);
        }
        "merge-status" => {
            let can = scenario != "conflict";
            println!(r#"{{"canMerge":{can},"conflicted":{},"vetoes":[]}}"#, !can);
        }
        "branches" => {
            let filter = args.windows(2).find(|p| p[0] == "--exact").map(|p| p[1].clone()).unwrap_or_default();
            let head = if filter == "epic/example" { TGT } else if scenario == "headmismatch" { TGT } else { SRC };
            println!(r#"{{"values":[{{"id":"refs/heads/{filter}","displayId":"{filter}","latestCommit":"{head}"}}],"isLastPage":true,"size":1,"start":0}}"#);
        }
        "builds" => {
            let state = if scenario == "failed" { "FAILED" } else { "SUCCESSFUL" };
            println!(r#"{{"values":[{{"key":"ci","state":"{state}"}}],"isLastPage":true,"size":1,"start":0}}"#);
        }
        _ => { eprintln!("fixture: unsupported {args:?}"); std::process::exit(1); }
    }
}
