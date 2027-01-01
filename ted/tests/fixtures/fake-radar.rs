use std::{env, fs, io::Write, process, thread, time::Duration};

// A Windows detached child must not have an attached or visible console,
// even when the desktop has detached and output is redirected to pipes.
#[cfg(windows)]
fn assert_consoleless() {
    if !std::path::Path::new("assert-console-less").exists() {
        return;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleCP() -> u32;
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn GetConsoleWindow() -> *mut std::ffi::c_void;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsWindowVisible(hwnd: *mut std::ffi::c_void) -> i32;
    }
    let mut processes = [0u32; 4];
    let count = unsafe { GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32) };
    let window = unsafe { GetConsoleWindow() };
    let visible = !window.is_null() && unsafe { IsWindowVisible(window) } != 0;
    // GetConsoleCP is supplemental: the OS process list establishes attachment,
    // and IsWindowVisible directly checks the pop-up symptom.
    assert_eq!(count, 0, "background process is console-attached; code page {}", unsafe { GetConsoleCP() });
    assert!(!visible, "background process has a visible console window");
    let mut proof = fs::OpenOptions::new().create(true).append(true).open("windowless-probe").unwrap();
    writeln!(proof, "{}", env::args().skip(1).collect::<Vec<_>>().join(" ")).unwrap();
}

fn main() {
    #[cfg(windows)]
    assert_consoleless();
    let args: Vec<_> = env::args().skip(1).collect();
    assert_eq!(&args[..2], &["--json", "--fresh"]);
    // Metadata only: not counted as executing a command.
    if args.last().map(String::as_str) == Some("capabilities") {
        println!(
            r#"{{"schema":"radar.capabilities","schema_version":1,"commands":[
            {{"path":"jira view","access":"read","options":["extra-fields"]}},
            {{"path":"jira search","access":"read","options":["jql","limit","start","all","fields"]}},
            {{"path":"jira create","access":"write","options":["project","summary","fields","dry-run"]}},
            {{"path":"bb review-status","access":"read","options":["project","repo","pr","user-slug","status"]}},
            {{"path":"bitbucket review-status","access":"read","options":["project","repo","pr","user-slug","status"]}},
            {{"path":"confluence pull","access":"read","options":["mirror","overwrite-dirty"]}},
            {{"path":"confluence sync","access":"read","options":["mirror","overwrite-dirty"]}},
            {{"path":"confluence graph build","access":"read","options":["mirror"]}},
            {{"path":"payload store","access":"read","options":[]}}]}}"#
        );
        return;
    }
    fs::write("executed", "yes").unwrap();
    // The explicit native performance fixture deliberately exceeds the Jira
    // configured request limit: stress the real TED transformation/rendering
    // of oversized lists, never change the production limit or fetch real data.
    if args.windows(2).any(|a| a == ["jira", "search"]) {
        if let Ok(count) = fs::read_to_string("native-perf-issues") {
            let count: u32 = count.trim().parse().unwrap();
            assert!(matches!(count, 500 | 2000));
            print!(r#"{{"issues":["#);
            for i in 1..=count {
                if i > 1 { print!(","); }
                print!(r#"{{"key":"DEMO-{i}","fields":{{"summary":"Synthetic issue {i}","status":{{"name":"Open","statusCategory":{{"key":"new"}}}},"issuetype":{{"name":"Task","subtask":false}}}}}}"#);
            }
            println!(r#"],"total":{count}}}"#);
            return;
        }
    }

    if std::path::Path::new("deploy-task-requests").exists() {
        let mut out = fs::OpenOptions::new().append(true).open("deploy-task-requests").unwrap();
        writeln!(out,"{}",args.join(" ")).unwrap();
    }
    if args.ends_with(&["jenkins".into(),"endpoint".into()]) {
        if std::path::Path::new("jenkins-endpoint-unavailable").exists() { process::exit(1); }
        let base=fs::read_to_string("jenkins-endpoint").unwrap_or_else(|_|"https://ci.example".into());
        let mut out=fs::OpenOptions::new().create(true).append(true).open("jenkins-endpoint-reads").unwrap();
        writeln!(out,"local").unwrap();
        println!(r#"{{"url":"{}"}}"#,base.trim());
        return;
    }
    if args.iter().any(|a| a == "jenkins") {
        let mut out = fs::OpenOptions::new().create(true).append(true).open("jenkins-requests").unwrap();
        writeln!(out, "{}", args.join(" ")).unwrap();
    }
    if deploy(&args) {
        return;
    }
    if args.iter().any(|arg| arg == "jenkins") {
        if std::path::Path::new("jenkins-offline").exists() {
            eprintln!("fixture: Jenkins unreachable");
            std::process::exit(1);
        }
        let read = |name: &str, default: &str| {
            fs::read_to_string(name).map(|t| t.trim().to_string()).unwrap_or_else(|_| default.to_string())
        };
        let requested_job = args.windows(2).find(|p| p[0] == "--job").unwrap()[1].as_str();
        let mode = read("jenkins-folder-mode", "");
        if args.iter().any(|arg| arg == "log") {
            if std::path::Path::new("jenkins-console-error").exists() {
                eprintln!("fixture: password=fixture-secret");
                process::exit(1);
            }
            let build = args.windows(2).find(|p| p[0] == "--build").unwrap()[1].as_str();
            let wrong = fs::read_to_string("jenkins-wrong-log-identity").ok();
            let job = if wrong.as_deref().is_some_and(|mode| mode != "build") { "other" } else { requested_job };
            let build = if wrong.as_deref() == Some("build") { "99999999" } else { build };
            let log = fs::read_to_string("jenkins-console-fixture").unwrap_or_else(|_| "compile error line\nBUILD FAILED".into());
            println!(r#"{{"job":{job:?},"build":{build:?},"log":{log:?}}}"#);
        } else if requested_job == "team" {
            let name = if mode == "wrong-root" { "other" } else { requested_job };
            if mode == "malformed" {
                println!(r#"{{"fullName":{name:?},"jobs":[{{"name":"api","color":"blue"}},{{"name":"old","color":"disabled"}},{{"name":"nested/escape","color":"blue"}},{{"name":"nested\\escape","color":"blue"}},{{"name":"..","color":"blue"}},{{"name":"%2e%2e","color":"blue"}},{{"name":"bad\nname","color":"blue"}},{{"name":" api ","color":"blue"}},{{"name":"subfolder","color":"blue"}}]}}"#);
            } else if mode == "ambiguous-colors" {
                println!(r#"{{"fullName":{name:?},"jobs":[{{"name":"api","color":"blue"}},{{"name":"api","color":"disabled"}},{{"name":"dup","color":"red"}},{{"name":"dup","color":"blue"}},{{"name":"nocolor"}},{{"name":"empty","color":""}},{{"name":"odd","color":"plugin-unknown"}},{{"name":"grey","color":"grey"}},{{"name":"good","color":"yellow_anime"}}]}}"#);
            } else {
                println!(r#"{{"fullName":{name:?},"jobs":[{{"name":"api","color":"blue"}},{{"name":"old","color":"disabled"}}]}}"#);
            }
        } else if requested_job == "team/subfolder" {
            println!(r#"{{"fullName":"team/subfolder","jobs":[{{"name":"escape","color":"blue"}}]}}"#);
        } else {
            let name = if mode == "wrong-child" && requested_job == "team/api" { "other/app" } else { requested_job };
            let number: u64 = read("jenkins-number", "5").parse().unwrap();
            let result = read("jenkins-result", "SUCCESS");
            let (res, building) = if result == "BUILDING" { ("null".to_string(), true) } else { (format!("\"{result}\""), false) };
            let color = match mode.as_str() {
                "leaf-missing-color" if requested_job == "team/api" => "",
                "leaf-disabled-color" if requested_job == "team/api" => r#""color":"disabled","#,
                "leaf-unknown-color" if requested_job == "team/api" => r#""color":"plugin-unknown","#,
                "leaf-grey-color" if requested_job == "team/api" => r#""color":"grey","#,
                _ => r#""color":"blue","#,
            };
            println!(
                r#"{{"fullName":{name:?},{color}"url":"https://ci.local/job/x/","lastBuild":{{"number":{number},"result":{res},"building":{building},"timestamp":1000000,"duration":61000,"url":"https://ci.local/job/x/{number}/"}}}}"#
            );
        }
        return;
    }
    let key = args.last().unwrap().as_str();
    if args.iter().any(|arg| arg == "live") {
        let rest: Vec<_> = args.iter().skip_while(|arg| *arg != "live").skip(1).cloned().collect();
        if !rest.is_empty() {
            fs::write("live-write", rest.join(" ")).unwrap();
        }
        println!(r#"{{"path":"live.toml","services":{{"order":"origin/release/DEMO-1","order-dev":"origin/release/dev","order-test":"origin/release/test"}}}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "graylog") {
        if args.iter().any(|arg| arg == "source-id") {
            std::process::exit(1);
        }
        assert!(args.iter().any(|arg| arg.starts_with("--query=")));
        fs::write("graylog-args", args.join(" ")).unwrap();
        if std::path::Path::new("capture-graylog-audit").exists() {
            use std::io::Write;
            // One short write to an append-only fixture file per invocation.
            let line = format!("{}\n", args.join(" "));
            fs::OpenOptions::new().create(true).append(true).open("graylog-audit").unwrap().write_all(line.as_bytes()).unwrap();
        }
        if std::path::Path::new("graylog-slow-read").exists() {
            std::thread::sleep(std::time::Duration::from_secs(3));
            fs::write("graylog-completed-after-deadline", "").unwrap();
        }
        if std::path::Path::new("graylog-overfull").exists() {
            // Deliberately violate the requested page bound: distinct messages only.
            print!(r#"{{"messages":["#);
            for i in 0..30 {
                if i > 0 { print!(","); }
                print!(r#"{{"message":{{"_id":"budget-{i}","timestamp":"2026-12-15T10:00:00Z","full_message":"java.lang.IllegalStateException: fixture","message":"fixture"}}}}"#);
            }
            println!("]}}");
            return;
        }
        if let Some(from) = args.windows(2).find(|p| p[0] == "--from").map(|p| p[1].clone()) {
            // Absolute search: one Java exception per window, id derived from the window start.
            println!(r#"{{"messages":[{{"message":{{"_id":"{from}","timestamp":"{from}","source":"pod-1","fullUrl":"/orders/12","full_message":"java.lang.IllegalStateException: Duplicate key 7\n\tat org.example.Helper.run(Helper.java:3)"}}}}]}}"#);
            return;
        }
        if args.windows(2).any(|p| p == ["--stream-id", "bad"]) {
            if std::path::Path::new("sensitive-graylog-fixture").exists() {
                eprintln!("stream failed Bearer FIXTURE_SECRET_WARNING");
            } else { eprintln!("stream not found"); }
            process::exit(1);
        }
        let second = args.windows(2).any(|p| p == ["--stream-id", "s2"]);
        if std::path::Path::new("sensitive-graylog-fixture").exists() && second {
            println!(r#"{{"messages":[{{"message":{{"_id":"m2","timestamp":"2026-12-15T10:00:01.000Z","trxId":"T1","logType":"feResponse","methodName":"/order","message":"Bearer FIXTURE_SECRET_BODY","password":"FIXTURE_SECRET_PASSWORD"}}}},{{"message":{{"_id":"m1","timestamp":"2026-12-15T10:00:00.000Z","trxId":"T1","logType":"feRequest","methodName":"/order"}}}}]}}"#);
            return;
        }
        if second {
            println!(r#"{{"messages":[{{"message":{{"_id":"m2","timestamp":"2026-12-15T10:00:01.000Z","trxId":"T1","logType":"feResponse","methodName":"/order"}}}},{{"message":{{"_id":"m1","timestamp":"2026-12-15T10:00:00.000Z","trxId":"T1","logType":"feRequest","methodName":"/order"}}}}]}}"#);
        } else {
            println!(r#"{{"messages":[{{"message":{{"_id":"m1","timestamp":"2026-12-15T10:00:00.000Z","trxId":"T1","logType":"feRequest","methodName":"/order"}}}}]}}"#);
        }
        return;
    }
    if args.iter().any(|arg| arg == "dashboard-prs") {
        let role = args.windows(2).find(|p| p[0] == "--role").map(|p| p[1].clone()).unwrap();
        use std::io::Write;
        writeln!(fs::OpenOptions::new().create(true).append(true).open("dashboard-reads").unwrap(), "{role}").unwrap();
        let (id, title) = if role == "reviewer" { (42, "DEMO-1 add coupon") } else { (43, "DEMO-7 timeout") };
        let reviewers = fixture_reviewers(id);
        let source=if std::path::Path::new("pr-approve-source-moved").exists(){"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}else{"0123456789abcdef0123456789abcdef01234567"};
        println!(r#"{{"values":[{{"id":{id},"title":"{title}","updatedDate":1765800000000,"fromRef":{{"displayId":"feature/DEMO-1-coupon","latestCommit":"{source}"}},"toRef":{{"displayId":"release/r1","latestCommit":"1111111111111111111111111111111111111111","repository":{{"slug":"coupon-svc","project":{{"key":"DEMO"}}}}}},"author":{{"user":{{"displayName":"Dev"}}}},"reviewers":{reviewers},"links":{{"self":[{{"href":"https://bitbucket.example/pr/42"}}]}}}}]}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "sonar") {
        fs::write("sonar-args", args.join(" ")).unwrap();
        println!(r#"{{"project":"sample","quality_gate":{{"status":"OK"}},"measures":[]}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "comment-pr")
        || (args.iter().any(|arg| arg == "jira") && args.iter().any(|arg| arg == "comment")) {
        use std::io::Write;
        let mut audit = fs::OpenOptions::new().create(true).append(true).open("approval-writes").unwrap();
        writeln!(audit, "{}", args.join(" ")).unwrap();
        if let Ok(limit) = fs::read_to_string("approval-write-fail-after") {
            let count = fs::read_to_string("approval-writes").unwrap_or_default().lines().count();
            if count >= limit.trim().parse::<usize>().unwrap() {
                eprintln!("synthetic remote may have accepted comment before response was lost");
                process::exit(1);
            }
        }
        if std::path::Path::new("approval-write-fail").exists() {
            eprintln!("synthetic remote may have accepted comment before response was lost");
            process::exit(1);
        }
        if std::path::Path::new("approval-write-reject").exists() {
            // Radar exposes only stderr/exit status, not authenticated typed
            // evidence of no side effect. A caller must not infer certainty.
            eprintln!("Bitbucket HTTP 403 Forbidden");
            process::exit(1);
        }
        if args.iter().any(|arg| arg == "jira") {
            println!(r#"{{"id":"fixture-jira-comment"}}"#);
            return;
        }
    }
    if args.iter().any(|a|a=="approve") && args.iter().any(|a|a=="--exact-mode") {
        let get=|key:&str|->String {
            args.windows(2).find(|p|p[0]==key).map(|p|p[1].clone()).or_else(||args.iter().find_map(|a|a.strip_prefix(&format!("{key}=")).map(str::to_owned))).unwrap()
        };
        let source=get("--expected-source"); let target=get("--expected-target"); let from=get("--expected-from");let to=get("--expected-to");
        let mode=get("--exact-mode");let actor=get("--user-slug");let project=get("--project");let repo=get("--repo");let pr=get("--pr");
        let dry=args.iter().any(|a|a=="--dry-run");
        let mut checks=fs::OpenOptions::new().create(true).append(true).open("pr-approve-checks").unwrap();
        writeln!(checks,"{mode} {dry}").unwrap();
        if std::path::Path::new("pr-approve-old-radar").exists() { println!(r#"{{"approved":true}}"#);return; }
        if std::path::Path::new("pr-approve-wrong-actor").exists() { process::exit(1); }
        let already=std::path::Path::new("review-approved").exists();
        let current_source=if std::path::Path::new("pr-approve-source-moved").exists(){"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}else{"0123456789abcdef0123456789abcdef01234567"};
        let current_target=if std::path::Path::new("approval-target-moved").exists(){"2222222222222222222222222222222222222222"}else{"1111111111111111111111111111111111111111"};
        let final_read_failed=!dry && std::path::Path::new("pr-approve-final-read-5xx").exists();
        let eligible=!final_read_failed && source==current_source && target==current_target && actor=="me" && !std::path::Path::new("pr-approve-blocked").exists() && (mode=="manual" || !std::path::Path::new("pr-approve-build-failed").exists());
        let dispatched=!dry && eligible && !already && !std::path::Path::new("pr-approve-final-moved").exists();
        let malformed_commit=std::path::Path::new("pr-approve-malformed-commit").exists();
        let verified=dispatched && !malformed_commit && !std::path::Path::new("pr-approve-no-evidence").exists();
        if dispatched {
            let mut log=fs::OpenOptions::new().create(true).append(true).open("pr-approve-writes").unwrap();
            writeln!(log,"{mode} {source} {target} {actor}").unwrap();
            fs::write("review-approved","yes").unwrap();
            if let Ok(ms)=fs::read_to_string("pr-approve-slow"){thread::sleep(Duration::from_millis(ms.trim().parse().unwrap_or(750)));}
            if std::path::Path::new("pr-approve-lost").exists(){process::exit(1);}
        }
        let reviewed=if malformed_commit {r#","lastReviewedCommit":42"#.to_owned()}else if verified {format!(r#","lastReviewedCommit":"{source}""#)}else{String::new()};
        let approval_flag=if std::path::Path::new("pr-approve-conflicting-flag").exists(){r#","approved":false"#}else if std::path::Path::new("pr-approve-malformed-flag").exists(){r#","approved":"true""#}else{""};
        let result=if dispatched {format!(r#","result":{{"user":{{"slug":"{actor}"}},"status":"APPROVED"{reviewed}{approval_flag}}}"#)} else { String::new() };
        let build=if std::path::Path::new("pr-approve-build-failed").exists(){"fail"}else{"pass"};
        let message=if final_read_failed {"Final PR read failed: HTTP 503; no approval sent"}else if std::path::Path::new("pr-approve-blocked").exists() {"Configured reviewer is not authenticated Bitbucket token owner; no approval sent"}else{"fixture"};
        println!(r#"{{"exact_contract":1,"project":"{project}","repo":"{repo}","pr":{pr},"user_slug":"{actor}","source_commit":"{source}","target_commit":"{target}","from":"{from}","to":"{to}","mode":"{mode}","validation":{{"already_approved":{already},"checks":[{{"name":"builds","status":"{build}","detail":"fixture"}}]}},"eligible":{eligible},"approved":{},"dispatched":{dispatched},"dry_run":{dry},"revision_verified":{verified},"message":"{message}"{result}}}"#,already||dispatched);
        return;
    }
    if args.iter().any(|arg| arg == "comment-pr" || arg == "review-status") {
        if args.iter().any(|arg| arg == "review-status") && args.windows(2).any(|p| p == ["--status","APPROVED"]) {
            fs::write("review-approved", "yes").unwrap();
        }
        fs::write("bb-write", args.join(" ")).unwrap();
        println!(r#"{{"id":1}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "view-pr") && args.windows(2).any(|p| p == ["--repo", "coupon-svc"]) {
        let reviewers = fixture_reviewers(42);
        let mut head = "0123456789abcdef0123456789abcdef01234567";
        // Local ledger failure injected after a prior comment's successful
        // receipt and before a following comment's remote dispatch.
        if let Ok(limit) = fs::read_to_string("approval-ledger-obstruct-after") {
            let count=fs::read_to_string("approval-writes").unwrap_or_default().lines().count();
            if count >= limit.trim().parse::<usize>().unwrap() {
                fs::create_dir_all("state/reviews/demo__coupon-svc__42.publication.tmp").unwrap();
            }
        }
        if let Ok(limit) = fs::read_to_string("approval-preflight-after-writes") {
            let count = fs::read_to_string("approval-writes").unwrap_or_default().lines().count();
            let (limit, mode) = limit.trim().split_once(':').unwrap();
            if count >= limit.parse::<usize>().unwrap() {
                if mode == "read" {
                    eprintln!("synthetic head read failed");
                    process::exit(1);
                }
                head = "cccccccccccccccccccccccccccccccccccccccc";
            }
        }
        if std::path::Path::new("approval-head-after-first").exists() {
            if std::path::Path::new("approval-head-probed").exists() {
                head = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
            } else { fs::write("approval-head-probed", "yes").unwrap(); }
        }
        if std::path::Path::new("pr-approve-source-moved").exists(){head="bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";}
        let target = if std::path::Path::new("approval-target-moved").exists() { "2222222222222222222222222222222222222222" } else { "1111111111111111111111111111111111111111" };
        println!(r#"{{"pull_request":{{"id":42,"state":"OPEN","title":"DEMO-1 add coupon","description":"Adds coupon limit","fromRef":{{"displayId":"feature/DEMO-1-coupon","latestCommit":"{head}"}},"toRef":{{"displayId":"release/r1","latestCommit":"{target}","repository":{{"slug":"coupon-svc","project":{{"key":"DEMO"}}}}}},"reviewers":{reviewers}}},"changes":[{{"type":"MODIFY","path":{{"toString":"src/main/resources/application.yml"}}}}]}}"#);
        return;
    }
    if args.iter().any(|arg|arg=="pr-comments") && args.windows(2).any(|p|p==["--repo","coupon-svc"]) && args.iter().any(|a|a=="--complete"){
        let checked=fs::read_to_string("pr-approve-checks").unwrap_or_default().contains("automatic true");
        let scenario=fs::read_to_string("pr-policy-comment").unwrap_or_default();
        let text=if checked && scenario.trim()=="replaced" {"needs changes"}else{"approve"};
        let action=if checked && scenario.trim()=="edited" {"UPDATED"}else{"ADDED"};
        let activity=if checked && scenario.trim()=="removed"{String::new()}else{format!(r#"{{"id":1,"action":"COMMENTED","commentAction":"{action}","createdDate":2,"comment":{{"id":1,"createdDate":2,"text":"{text}","author":{{"slug":"ai-reviewer"}},"comments":[]}}}}"#)};
        let complete=scenario.trim()!="incomplete";
        println!(r#"{{"exact_complete":{complete},"activities":[{activity}]}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "diff") && args.windows(2).any(|p| p == ["--repo", "coupon-svc"]) {
        let checked=fs::read_to_string("pr-approve-checks").unwrap_or_default().contains("automatic true");
        let scenario=fs::read_to_string("pr-policy-comment").unwrap_or_default();
        let source=if std::path::Path::new("pr-approve-source-moved").exists()||checked&&scenario.trim()=="wrong_diff_head"{"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}else{"0123456789abcdef0123456789abcdef01234567"};
        let changed=if checked&&scenario.trim()=="diff_changed"{"251"}else{"250"};
        println!(r#"{{"toHash":"{source}","truncated":false,"diffs":[{{"destination":{{"toString":"src/main/resources/application.yml"}},"hunks":[{{"segments":[{{"type":"CONTEXT","lines":[{{"source":1,"destination":1,"line":"coupon:"}}]}},{{"type":"ADDED","lines":[{{"source":2,"destination":2,"line":"  max: {changed}"}}]}}]}}]}}]}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "confluence") {
        fs::write("confluence-args", args.join("\n")).unwrap();
        if args.iter().any(|arg| arg == "search") {
            println!(r#"{{"results":[{{"id":"42","title":"Example Doc","space":{{"key":"DOC"}},"version":{{"number":7}}}}]}}"#);
        } else if args.iter().any(|arg| arg == "build") {
            println!(r#"{{"nodes":3,"edges":2,"broken_links":1}}"#);
        } else if args.iter().any(|arg| arg == "neighbors") {
            println!(r#"{{"nodes":[{{"id":"page:42","title":"Example Doc","type":"page"}}],"edges":[{{"from":"page:42","to":"jira:DEMO-1","type":"mentions"}}]}}"#);
        } else if args.iter().any(|arg| arg == "push") && args.iter().any(|arg| arg == "--dry-run") {
            println!(r##"{{"id":"42","status":"dry-run","title":"Example Doc","base_version":7,"preview_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","preview_markdown":"# Draft","preview_storage":"<h1>Draft</h1>","raw_kept":1,"blocks":2}}"##);
        } else if args.iter().any(|arg| arg == "lint") {
            println!(r#"{{"issues":[{{"severity":"error","note":"Example","message":"Missing source"}}],"errors":1}}"#);
            process::exit(1);
        } else if args.iter().any(|arg| arg == "status") {
            println!(r#"{{"pages":[{{"id":"42","title":"Example Doc","dirty":true,"version":7,"path":"example"}}],"total":1,"dirty":1,"remote_ahead":0}}"#);
        } else if key == "999" {
            println!(r#"{{"id":"999","body":{{}}}}"#);
        } else {
            println!(r##"{{"id":"{key}","title":"Example Doc","body_markdown":"# Example","body":{{"storage":{{"value":"Example"}}}}}}"##);
        }
        return;
    }
    if args.iter().any(|arg| arg == "jira") && args.iter().any(|arg| arg == "commits") {
        let commits = match key {
            "DEMO-3" => r#"[{"id":"c1","author":"Dev","message":"DEMO-3 add endpoint","timestamp":"2026-12-15T10:00:00.000+0300"}]"#,
            "DEMO-1" => r#"[{"repository":"order","id":"c2","author":"Dev","message":"DEMO-1 refactor","timestamp":"2026-12-15T11:00:00.000+0300"},{"id":"c3","author":"Other","message":"DEMO-1 other","timestamp":"2026-12-15T12:00:00.000+0300"}]"#,
            _ => "[]",
        };
        println!(r#"{{"issue":"{key}","commits":{commits}}}"#);
        return;
    }
    if args.windows(2).any(|a| a == ["jira", "search"]) && std::path::Path::new("named-filter-fixture").exists() {
        let jql = &args[args.iter().position(|a| a == "--jql").unwrap()+1];
        let mut audit=fs::OpenOptions::new().create(true).append(true).open("named-filter-queries").unwrap();
        writeln!(audit,"{jql}").unwrap();
        match jql.as_str() {
            "project = FILTERDEMO" => {
                println!(r#"{{"complete":true,"total":3,"issues":[{{"key":"DEMO-3","fields":{{"summary":"Child A","status":{{"name":"Development"}},"issuetype":{{"name":"Development Task","subtask":true}},"parent":{{"key":"DEMO-1"}}}}}},{{"key":"DEMO-4","fields":{{"summary":"Child B","status":{{"name":"Development"}},"issuetype":{{"name":"Development Task","subtask":true}},"parent":{{"key":"DEMO-8"}}}}}},{{"key":"DEMO-6","fields":{{"summary":"Not a subtask","issuetype":{{"name":"Story","subtask":false}},"parent":{{"key":"DEMO-9"}}}}}}]}}"#);
                return;
            }
            "key in (DEMO-1,DEMO-8) AND (status = Test)" => {
                println!(r#"{{"complete":true,"total":1,"issues":[{{"key":"DEMO-1","fields":{{"summary":"Parent in Test","status":{{"name":"Test"}},"issuetype":{{"name":"Story","subtask":false}}}}}}]}}"#);
                return;
            }
            "project = PARTIALDEMO" => {
                println!(r#"{{"complete":false,"total":300,"issues":[]}}"#);
                return;
            }
            _ if jql.starts_with("key in (") => panic!("Unexpected parent scope"),
            _ => {}
        }
    }
    if args.first().map(String::as_str) == Some("--json") && args.iter().any(|arg| arg == "search") {
        assert!(args.windows(2).any(|p| p[0] == "--jql"));
        let parent = r#"{"key":"DEMO-1","fields":{"summary":"Parent","status":{"name":"In Progress"}}}"#;
        println!(
            r#"{{"issues":[{{"key":"DEMO-1","fields":{{"summary":"Parent","status":{{"name":"In Progress"}},"issuetype":{{"name":"Story","subtask":false}}}}}},{{"key":"DEMO-3","fields":{{"summary":"Child","updated":"2026-12-14T09:00:00.000+0300","status":{{"name":"Open"}},"issuetype":{{"name":"Dev Task","subtask":true}},"parent":{parent}}}}},{{"key":"DEMO-5","fields":{{"summary":"Child 2","updated":"2026-12-10T09:00:00.000+0300","status":{{"name":"Open"}},"issuetype":{{"name":"Dev Task","subtask":true}},"parent":{parent}}}}},{{"key":"DEMO-9","fields":{{"summary":"Meetings","updated":"2026-12-01T09:00:00.000+0300","status":{{"name":"Open"}},"issuetype":{{"name":"Ops Task","subtask":true}},"parent":{{"key":"DEMO-8","fields":{{"summary":"Operations","status":{{"name":"Open"}}}}}}}}}}]}}"#
        );
        return;
    }
    if args.iter().any(|arg| arg == "worklog-proof") {
        let get=|name:&str|args.iter().find_map(|a|a.strip_prefix(&format!("{name}="))).unwrap();
        use std::io::Read;
        assert!(!args.iter().any(|a|a.contains("SECRET") || a.starts_with("--payload")));
        let mut payload=String::new();
        std::io::stdin().read_to_string(&mut payload).unwrap();
        assert!(payload.contains("SECRET_COMMENT") && payload.contains("\"issue\""));
        assert!(args.iter().any(|a|a=="--no-daemon"));
        let token=get("--token");
        let backend=if args.iter().any(|a|a=="tempo"){"tempo"}else{"jira"};
        let issue=if payload.contains("\"issue\":\"DEMO-2\""){"DEMO-2"}else{"DEMO-1"};
        let mut audit=fs::OpenOptions::new().create(true).append(true).open("worklog-proof-reads").unwrap();
        writeln!(audit,"{backend} {issue}").unwrap();
        if std::path::Path::new("worklog-proof-delay").exists() {thread::sleep(Duration::from_secs(2));}
        // Exact fixture identity digest (Radar hashes identity and never echoes it).
        let context_digest = "65ad0d050236dae7f24a3fa98bc2a1e2547bb2e325f340472701954a949b98a6";
        let mode=fs::read_to_string("worklog-proof-mode").unwrap_or_default();
        if mode=="exit-secret" { eprintln!("SECRET_REMOTE_ERROR"); process::exit(2); }
        if mode == "oversized" { println!("{}", "x".repeat(65537)); return; }
        if mode == "duplicate-proof" || mode == "duplicate-identity" {
            let prefix = if mode == "duplicate-proof" { "\"outcome\":\"unknown\"," } else { "\"context_digest\":\"bad\"," };
            println!(r#"{{{prefix}"worklog_proof":2,"context_digest":"{context_digest}","token":"{token}","backend":"{backend}","issue":"{issue}","outcome":"positive","receipt_id":"42"}}"#);
            return;
        }
        let possible=matches!(mode.as_str(),"positive"|"wrong-id"|"wrong-token"|"wrong-identity"|"old-version");
        let token=if mode=="wrong-token" {"bad"} else {token};
        let id=if mode=="wrong-id" {"99"} else {"42"};
        let outcome=if possible {"positive"} else {"unknown"};
        let id=if possible {format!("{id:?}")} else {"null".into()};
        let version=if mode=="old-version" {1} else {2};
        let context_digest=if mode=="wrong-identity" {"bad"} else {context_digest};
        println!(r#"{{"worklog_proof":{version},"context_digest":"{context_digest}","token":"{token}","backend":"{backend}","issue":"{issue}","outcome":"{outcome}","receipt_id":{id}}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "worklog-context") {
        if std::path::Path::new("worklog-context-delay").exists() {
            fs::write("worklog-context-waiting","").unwrap();
            thread::sleep(Duration::from_secs(2));
        }
        let actor = fs::read_to_string("worklog-actor").unwrap_or_else(|_|"fixture".into());
        println!(r#"{{"profile":"fixture","site":"https://jira.example/rest/api/2","actor":"{}"}}"#,actor.trim());
        return;
    }
    if args.iter().any(|arg| arg == "tempo" || arg == "jira") && args.iter().any(|arg| arg == "worklog-add") {
        let backend = if args.iter().any(|arg|arg=="tempo") {"tempo"} else {"jira"};
        let option = |name: &str| args.windows(2).find(|p|p[0]==name).unwrap()[1].as_str();
        if backend == "tempo" { assert!(option("--idempotency-key").starts_with("[ted:")); }
        if fs::read_to_string("worklog-no-dispatch").ok().as_deref() == Some(key) {
            println!(r#"{{"exact_worklog":1,"context":{},"token":"{}","backend":"{backend}","issue":"{key}","outcome":"not_dispatched"}}"#,option("--exact-context"),option("--exact-token"));
            return;
        }
        if let Ok(reason)=fs::read_to_string("worklog-blocked") {
            println!(r#"{{"exact_worklog":1,"context":{},"token":"{}","backend":"{backend}","issue":"{key}","outcome":"blocked","blocked_reason":"{}"}}"#,option("--exact-context"),option("--exact-token"),reason.trim());
            return;
        }
        if args.iter().any(|a|a=="--exact-observe-only"){
            assert_eq!(backend,"tempo");
            let mut file=fs::OpenOptions::new().create(true).append(true).open("worklog-observe-checks").unwrap();
            writeln!(file,"{}",args.join(" ")).unwrap();
            if std::path::Path::new("worklog-observed-marker").exists(){
                println!(r#"{{"exact_worklog":1,"context":{},"token":"{}","backend":"tempo","issue":"{key}","outcome":"observed","receipt_id":"42"}}"#,option("--exact-context"),option("--exact-token"));
            }else{
                println!(r#"{{"exact_worklog":1,"context":{},"token":"{}","backend":"tempo","issue":"{key}","outcome":"blocked","blocked_reason":"existing_marker_conflict"}}"#,option("--exact-context"),option("--exact-token"));
            }
            return;
        }
        fs::write("worklog-add",args.join(" ")).unwrap();
        let mut out=fs::OpenOptions::new().create(true).append(true).open("worklog-attempts").unwrap();
        writeln!(out,"{}",args.join(" ")).unwrap();
        if std::path::Path::new("worklog-lost-reply").exists() || fs::read_to_string("worklog-lost-key").ok().as_deref()==Some(key) {
            eprintln!("opaque HTTP 429 text is NOT verified transport evidence");
            process::exit(1);
        }
        if std::path::Path::new("worklog-malformed").exists() { println!("{{}}"); return; }
        if std::path::Path::new("worklog-delay").exists() { thread::sleep(Duration::from_secs(2)); }
        if std::path::Path::new("worklog-response-gate").exists() {
            fs::write("worklog-response-ready","").unwrap();
            for _ in 0..500 {
                if std::path::Path::new("worklog-response-release").exists(){break}
                thread::sleep(Duration::from_millis(10));
            }
        }
        let (outcome, extra) = if fs::read_to_string("worklog-429-once").ok().as_deref()==Some(key) {
            fs::remove_file("worklog-429-once").unwrap(); ("rate_limited",r#","retry_after":"1""#)
        } else if fs::read_to_string("worklog-429-long").ok().as_deref()==Some(key) {
            ("rate_limited",r#","retry_after":"120""#)
        } else { ("confirmed",r#","receipt_id":"1""#) };
        println!(r#"{{"exact_worklog":1,"context":{},"token":"{}","backend":"{backend}","issue":"{key}","outcome":"{outcome}"{extra}}}"#,option("--exact-context"),option("--exact-token"));
        return;
    }
    if args.iter().any(|arg|arg=="tempo") && args.iter().any(|arg|arg=="worklogs") {
        println!(r#"{{"total_seconds":3600,"worklogs":[{{"issue":{{"key":"DEMO-1"}},"timeSpentSeconds":3600}}]}}"#);
        return;
    }
    if args.iter().any(|arg| arg == "bb") {
        if args.iter().any(|arg| arg == "builds") {
            let scenario = fs::read_to_string("build-scenario").unwrap_or_default();
            if scenario == "partial" {
                println!(r#"{{"values":[{{"key":"example-build","state":"SUCCESSFUL"}}],"isLastPage":false}}"#);
            } else if scenario == "failed" {
                println!(r#"{{"values":[{{"key":"example-build","state":"FAILED"}}],"isLastPage":true}}"#);
            } else {
                println!(r#"{{"values":[{{"key":"example-build","state":"SUCCESSFUL","updatedDate":123}}],"isLastPage":true}}"#);
            }
            return;
        }
        assert!(args.windows(2).any(|p| p == ["--project", "EXAMPLE"] || p == ["--project", "DEMO"]));
        assert!(args.windows(2).any(|p| p == ["--pr", "42"]));
        let invalid = args.windows(2).any(|p| p == ["--repo", "bad"]);
        if args.iter().any(|arg| arg == "view-pr") {
            if invalid {
                println!(r#"{{"pull_request":{{"id":43}},"changes":[]}}"#);
            } else {
                let changed = args.windows(2).any(|p| p == ["--repo", "changing"]);
                let second = fs::read_to_string("pr-count").is_ok();
                if changed { fs::write("pr-count", "1").unwrap(); }
                let commit = if changed && second { "1111111111111111111111111111111111111111" } else { "0123456789abcdef0123456789abcdef01234567" };
                println!(r#"{{"pull_request":{{"id":42,"state":"OPEN","fromRef":{{"latestCommit":"{commit}"}},"toRef":{{"latestCommit":"1111111111111111111111111111111111111111"}}}},"changes":[]}}"#);
            }
        } else if args.iter().any(|arg| arg == "pr-comments") {
            if invalid {
                println!(r#"{{"activities":{{}}}}"#);
            } else {
                println!(r#"{{"activities":[]}}"#);
            }
        } else {
            println!(r#"{{"diffs":[]}}"#);
        }
        return;
    }
    if key == "DEMO-12" && std::path::Path::new("project-parent").exists() {
        let mut reads = fs::OpenOptions::new().create(true).append(true).open("project-parent-reads").unwrap();
        writeln!(reads, "{key}").unwrap();
        match fs::read_to_string("project-parent").unwrap_or_default().as_str() {
            "offline" => { eprintln!("fixture: Jira unavailable"); process::exit(1); }
            "hold" => {
                for _ in 0..500 {
                    if std::path::Path::new("project-parent-release").exists() { break; }
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(std::path::Path::new("project-parent-release").exists(), "fixture release missing");
                println!(r#"{{"key":"DEMO-12","fields":{{"subtasks":[{{"key":"DEMO-22"}}]}}}}"#);
            }

            "mismatch" => println!(r#"{{"key":"OTHER-12","fields":{{"subtasks":[{{"key":"DEMO-22"}}]}}}}"#),
            "invalid" => println!(r#"{{"key":"DEMO-12","fields":{{"subtasks":[{{"key":"../DEMO-22"}}]}}}}"#),
            "removed" => println!(r#"{{"key":"DEMO-12","fields":{{"subtasks":[]}}}}"#),
            "too-many" => {
                let children = (1000..1130).map(|n|format!(r#"{{"key":"DEMO-{n}"}}"#)).collect::<Vec<_>>().join(",");
                println!(r#"{{"key":"DEMO-12","fields":{{"subtasks":[{children}]}}}}"#);
            }
            _ => println!(r#"{{"key":"DEMO-12","fields":{{"subtasks":[{{"key":"DEMO-22","fields":{{"summary":"Development"}}}}]}}}}"#),
        }
        return;
    }
    match key {
        "ERROR-1" => { eprintln!("simulated radar error"); process::exit(7); }
        "INVALID-1" => println!("invalid JSON"),
        "MISMATCH-1" => println!(r#"{{"key":"OTHER-1","fields":{{}}}}"#),
        "LONG-1" => println!("{}", "x".repeat(4096)),
        "STDERR-1" => eprintln!("{}", "x".repeat(70 * 1024)),
        "SLOW-1" => thread::sleep(Duration::from_secs(3)),
        "MISSING-1" => println!(r#"{{"key":"MISSING-1","fields":{{}}}}"#),
        _ => println!(r#"{{"key":"{key}","fields":{{"summary":"Example","parent":{{"key":"DEMO-2"}},"customfield_12345":"0123456789abcdef0123456789abcdef01234567"}}}}"#),
    }
}

/// Deploy tracking scenario; files in the working directory drive it.
fn deploy(args: &[String]) -> bool {
    let has = |w: &str| args.iter().any(|a| a == w);
    let read = |f: &str, d: &str| fs::read_to_string(f).unwrap_or_else(|_| d.to_string());
    let base = "aaaaaaa000000000000000000000000000000000";
    let targeted = args.windows(2).any(|p| p == ["--jql", r#"(type = Deployment OR summary ~ "ORDER BY") AND key = "DEMO-5""#] || p == ["--jql", r#"(type = Deployment) AND key = "DEMO-5""#]);
    if targeted {
        assert!(args.windows(2).any(|p| p == ["--limit","2"]));
        match read("deploy-task-mode", "").as_str() {
            "missing" => { println!(r#"{{"issues":[],"total":0}}"#); return true; }
            "wrong-key" => { println!(r#"{{"issues":[{{"key":"DEMO-9","fields":{{}}}}]}}"#); return true; }
            "duplicate" => { println!(r#"{{"issues":[{{"key":"DEMO-5","fields":{{}}}},{{"key":"DEMO-5","fields":{{}}}}]}}"#); return true; }
            "bad-fields" => { println!(r#"{{"issues":[{{"key":"DEMO-5","fields":null}}]}}"#); return true; }
            "failure" => { eprintln!("fixture Jira unavailable"); process::exit(1); }
            "slow" => thread::sleep(Duration::from_secs(4)),
            "deadline" => thread::sleep(Duration::from_secs(35)),
            _ => {}
        }
    }
    let test_deploy = args.windows(2).any(|p| p == ["--jql", "type = Deployment AND project = DEMO"]);
    let listed = args.windows(2).any(|p| p == ["--jql", "type = Deployment"]);
    if listed && std::path::Path::new("deploy-unlisted").exists() {
        println!(r#"{{"issues":[],"total":{}}}"#, read("deploy-unlisted", "0"));
        return true;
    }
    if targeted || test_deploy || listed || args.windows(2).any(|p| p == ["--jql", r#"key = "DEMO-5""#]) {
        let version = read("deploy-version", "app-1.0-aaaaaaa");
        let build = read("deploy-build", "SUCCESS");
        let build_url = if test_deploy { read("deploy-test-build-url", "") } else { read("deploy-build-url", "") };
        println!(
            r#"{{"issues":[{{"key":"DEMO-5","fields":{{"summary":"Payments - [APP_DEV]","status":{{"name":"Open"}},"customfield_1":"{version}","customfield_2":{{"value":"{build}"}},"customfield_3":"{build_url}"}}}}]}}"#
        );
        return true;
    }
    if has("bb") && has("branches") {
        let head = read("deploy-head", base);
        println!(r#"{{"values":[{{"displayId":"epic/DEMO-5_dev","latestCommit":"{head}"}}],"isLastPage":true}}"#);
        return true;
    }
    if has("jenkins") && (has("build") || has("log")) && args.windows(2).any(|p| p == ["--job", "deploy"]) && std::path::Path::new("deploy-build-url").exists() {
        let number = args.windows(2).find(|p| p[0] == "--build").unwrap()[1].parse::<u64>().unwrap();
        let test_url = read("deploy-test-build-url", "");
        let is_test_build = !test_url.is_empty() && test_url.trim_end_matches('/').rsplit('/').next() == Some(number.to_string().as_str());
        let url = if is_test_build { test_url } else { read("deploy-build-url", "") };
        if has("log") {
            let tag = read("deploy-tag", "deployto-demo-5-run1_app-dev");
            let target = read("deploy-target", "app-dev");
            let repo = read("deploy-repo-url", "https://git.example/scm/DEMO/payments.git");
            let second_target = read("deploy-second-target", "");
            let second = if second_target.is_empty() { String::new() } else { format!(r#"\nDeployMethods.deploy --> <branch>: deployto-demo-5-run2_{second_target}, <repourl>: {repo}, <target>: {second_target}"#) };
            println!(r#"{{"job":"deploy","build":"{number}","log":"DeployMethods.deploy --> <branch>: {tag}, <repourl>: {repo}, <commitId>: unrelated, <target>: {target}, <deployIndex>: 0{second}"}}"#);
        } else {
            let result = if is_test_build { read("jenkins-test-build-result", "SUCCESS") } else { read("jenkins-build-result", "SUCCESS") };
            let building = if is_test_build { read("jenkins-test-build-running", "false") } else { read("jenkins-build-running", "false") };
            let response_url = read("jenkins-response-url", &url);
            println!(r#"{{"number":{number},"result":"{result}","building":{building},"url":"{response_url}"}}"#);
        }
        return true;
    }
    if has("bb") && has("commits") {
        if args.windows(2).any(|p| p[0] == "--ref" && p[1].starts_with("refs/tags/")) {
            fs::write("deploy-tag-read", args.join(" ")).unwrap();
            let actual_ref = read("deploy-tag-actual-ref", "");
            let requested_ref = &args.windows(2).find(|p| p[0] == "--ref").unwrap()[1];
            if !actual_ref.is_empty() && *requested_ref != actual_ref {
                eprintln!("Error: Exact Bitbucket tag not found in repository: {requested_ref}");
                std::process::exit(1);
            }
            if std::path::Path::new("deploy-tag-missing").exists() { println!(r#"{{"values":[]}}"#); }
            else {
                let commit = read("deploy-tag-commit", base);
                println!(r#"{{"values":[{{"id":"{commit}"}}]}}"#);
            }
            return true;
        }
        let head = read("deploy-head", base);
        println!(
            r#"{{"values":[{{"id":"{head}","message":"fix payment\nbody","author":{{"name":"dev"}},"authorTimestamp":1}},{{"id":"{base}","message":"old","author":{{"name":"dev"}},"authorTimestamp":0}}],"isLastPage":false}}"#
        );
        return true;
    }
    if has("status-history") {
        // Without the file: a radar that does not know the command.
        let Ok(mode) = fs::read_to_string("deploy-history") else {
            eprintln!("error: unrecognized subcommand 'status-history'");
            process::exit(2);
        };
        let applied = read("deploy-applied", "");
        let to: Vec<_> = applied.lines().collect();
        let changes: Vec<_> = to.iter().enumerate().map(|(i, to)| format!(r#"{{"id":{},"to":"{to}"}}"#, 101 + i)).collect();
        println!(
            r#"{{"key":"DEMO-5","status":{{"id":"{}"}},"last_id":{},"complete":{},"changes":[{}]}}"#,
            to.last().unwrap_or(&"9"), 100 + to.len(), mode != "cut", changes.join(",")
        );
        return true;
    }
    if has("transitions") {
        if fs::metadata("deploy-reset-needed").is_ok() {
            println!(r#"{{"transitions":[{{"id":"31","name":"Back","to":{{"id":"1"}}}}]}}"#);
        } else {
            println!(r#"{{"transitions":[{{"id":"21","name":"Deploy","to":{{"id":"3"}}}}]}}"#);
        }
        return true;
    }
    if has("transition") {
        let mut log = read("deploy-writes", "");
        let rest: Vec<_> = args.iter().skip_while(|a| *a != "transition").skip(1).cloned().collect();
        log.push_str(&rest.join(" "));
        log.push('\n');
        fs::write("deploy-writes", log).unwrap();
        let reset = args.windows(2).any(|p| p == ["--transition-id", "31"]);
        let mode = read("deploy-transition-mode", "");
        if mode == "lost" {
            // The request never reached Jira.
            eprintln!("error sending request");
            process::exit(1);
        }
        if reset {
            fs::remove_file("deploy-reset-needed").unwrap();
        }
        if !mode.starts_with("refused") {
            fs::write("deploy-applied", read("deploy-applied", "") + if reset { "1\n" } else { "3\n" }).unwrap();
        }
        match read("deploy-transition-mode", "").as_str() {
            // Jira took the transition, but the answer never arrives.
            "hang" => std::thread::sleep(std::time::Duration::from_secs(30)),
            "slow" => std::thread::sleep(std::time::Duration::from_secs(7)),
            "refused" => {
                let nonce = env::var("RADAR_ERROR_NONCE").unwrap();
                eprintln!("Error: Jira HTTP 400 Bad Request: field is required");
                eprintln!(r#"{{"radar_error":{{"message":"field is required","http_status":400,"nonce":"{nonce}"}}}}"#);
                std::process::exit(1);
            }
            // A radar without the envelope, quoting an upstream that imitates one.
            "refused-old-radar" => {
                eprintln!("Error: Jira HTTP 400 Bad Request: field is required");
                eprintln!(r#"{{"radar_error":{{"message":"","http_status":400}}}}"#);
                std::process::exit(1);
            }
            _ => {}
        }
        println!(r#"{{"key":"DEMO-5","transition_id":"21"}}"#);
        return true;
    }
    false
}

fn fixture_reviewers(id: u64) -> String {
    let status = if id == 42 && std::path::Path::new("review-approved").exists() { "APPROVED" } else { "UNAPPROVED" };
    format!(r#"[{{"user":{{"slug":"other","displayName":"Reviewer Other"}},"status":"APPROVED"}},{{"user":{{"name":"me","displayName":"Reviewer Me"}},"status":"{status}"}}]"#)
}
