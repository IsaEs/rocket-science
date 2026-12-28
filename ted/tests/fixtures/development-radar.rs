// Synthetic adapter. All state local to test's temporary working directory.
use std::{fs,io::Write,time::Duration};
fn main(){
    let a:Vec<_>=std::env::args().skip(1).collect();
    let has=|s:&str|a.iter().any(|v|v==s);
    let val=|s:&str|a.iter().position(|v|v==s).map(|i|a[i+1].as_str()).or_else(||a.iter().find_map(|v|v.strip_prefix(&format!("{s}=")))).unwrap();
    if has("worklog-context"){println!(r#"{{"profile":"fixture","actor":"me","site":"http://127.0.0.1:1/rest/api/2"}}"#);}
    else if has("view")&&has("DEMO-1"){println!(r#"{{"key":"DEMO-1","id":"1","fields":{{"issuetype":{{"name":"Story","subtask":false}},"subtasks":{}}}}}"#,if fs::metadata("created").is_ok(){r#"[{"key":"DEMO-2"}]"#}else{"[]"});}
    else if has("view")&&has("DEMO-2"){println!(r#"{{"key":"DEMO-2","id":"2","fields":{{"parent":{{"key":"DEMO-1"}},"issuetype":{{"name":"Development Task","subtask":true}},"customfield_1":{{"id":"10"}},"customfield_2":{{"id":"20"}}}}}}"#);}
    else if has("search"){println!(r#"{{"complete":true,"startAt":0,"total":1,"issues":[{{"key":"DEMO-9","fields":{{"summary":"Alpha [TEST]"}}}}]}}"#);}
    else if has("live"){println!(r#"{{"services":{{"alpha-test":"release/live"}}}}"#);}
    else if has("branches"){let (branch,sha)=if val("--filter")=="DEMO-9"{("epic/DEMO-9_test","b".repeat(40))}else{("release/live","a".repeat(40))};println!(r#"{{"start":0,"isLastPage":true,"values":[{{"displayId":"{branch}","id":"refs/heads/{branch}","latestCommit":"{sha}"}}]}}"#);}
    else if has("create")&&has("--development-preview"){println!(r#"{{"dry_run":true,"body":{{"fields":{{"project":{{"key":"DEMO"}},"parent":{{"key":"DEMO-1"}},"summary":"Development Task: alpha","description":"Development task of DEMO-1; configured service: alpha.","issuetype":{{"name":"Development Task"}},"customfield_1":{{"id":"10"}},"customfield_2":{{"id":"20"}}}}}},"check":{{"checked":true,"ok":true,"metadata_complete":true,"subtask":true,"missing_required":[],"unknown_fields":[],"field_names":{{"customfield_2":"Content Type"}}}}}}"#);}
    else if has("create")&&a.iter().any(|s|s.starts_with("--development-guard=")){
        let mut f=fs::OpenOptions::new().create(true).append(true).open("attempted").unwrap(); writeln!(f,"attempt").unwrap();f.sync_all().unwrap();
        if fs::metadata("delay").is_ok(){let start=std::time::Instant::now();while fs::metadata("release").is_err(){if start.elapsed()>Duration::from_secs(20){std::process::exit(1);}std::thread::sleep(Duration::from_millis(20));}}
        if fs::metadata("lost").is_ok(){std::process::exit(1);}
        fs::write("created","").unwrap();
        println!(r#"{{"key":"DEMO-2","id":"2"}}"#);
    } else {eprintln!("Unexpected synthetic invocation: {a:?}");std::process::exit(1);}
}
