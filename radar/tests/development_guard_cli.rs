//! Actual Radar binary and isolated loopback Jira. No real credentials/endpoints.
use serde_json::{json, Value};
use std::{
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

async fn fixture(scenario: &'static str) -> (bool, usize) {
    let tmp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let settings = tmp.path().join("settings.json");
    std::fs::write(&settings,json!({"active_profile":"fixture","profiles":{"fixture":{"jira":{"url":url,"token":"synthetic"}}},"network":{"accept_invalid_certs":false,"timeout_seconds":3,"bypass_proxy":true},"cache":{"enabled":false}}).to_string()).unwrap();
    let writes = Arc::new(AtomicUsize::new(0));
    let counter = writes.clone();
    let server = tokio::spawn(async move {
        let mut parent_reads = 0;
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let (r, mut w) = socket.into_split();
            let mut r = BufReader::new(r);
            let mut first = String::new();
            r.read_line(&mut first).await.unwrap();
            let mut words = first.split_whitespace();
            let method = words.next().unwrap();
            let path = words.next().unwrap();
            let mut len = 0;
            loop {
                let mut h = String::new();
                r.read_line(&mut h).await.unwrap();
                if h == "\r\n" || h.is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).await.unwrap();
            let mut status = "200 OK";
            let mut extra = "";
            let data = if path.contains("/myself") {
                json!({"key":if scenario=="actor"{"other"}else{"me"}})
            } else if path.contains("/createmeta/DEMO/issuetypes/99") {
                let ids = [
                    ("project", "Project"),
                    ("summary", "Summary"),
                    ("issuetype", "Issue Type"),
                    ("parent", "Parent"),
                    ("description", "Description"),
                    ("customfield_1", "Service"),
                    ("customfield_2", "Content Type"),
                ];
                let values=ids.iter().map(|(id,name)|json!({"fieldId":id,"name":if scenario=="wrong_metadata"&&*id=="customfield_2"{"Different"}else{*name},"required":true})).collect::<Vec<_>>();
                json!({"startAt":0,"total":if scenario=="partial_metadata"{99}else{values.len()},"values":values})
            } else if path.contains("/createmeta/DEMO/issuetypes") {
                json!({"startAt":0,"total":1,"values":[{"name":"Development Task","id":"99","subtask":true}]})
            } else if path.contains("/issue/DEMO-1") {
                parent_reads += 1;
                let child = matches!(scenario, "already_exists" | "inventory_changed")
                    || (scenario == "late_child" && parent_reads >= 2);
                json!({"key":"DEMO-1","id":"1","fields":{"issuetype":{"name":"Story","subtask":false},"subtasks":if child{json!([{"key":"DEMO-2"}])}else{json!([])}}})
            } else if path.contains("/issue/DEMO-2") {
                json!({"key":"DEMO-2","id":"2","fields":{"parent":{"key":"DEMO-1"},"issuetype":{"name":"Development Task","subtask":true},"customfield_1":{"id":"10","value":"Alpha"},"customfield_2":{"id":"20"}}})
            } else if method == "POST" && path == "/rest/api/2/issue" {
                counter.fetch_add(1, Ordering::SeqCst);
                let b: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(b["fields"]["customfield_1"]["id"], "10");
                assert_eq!(b["fields"]["customfield_2"]["id"], "20");
                match scenario {
                    "lost" => {
                        drop(w);
                        continue;
                    }
                    "retry" => {
                        status = "503 Service Unavailable";
                        json!({})
                    }
                    "redirect" => {
                        status = "307 Temporary Redirect";
                        extra = "Location: /rest/api/2/issue\r\n";
                        json!({})
                    }
                    _ => json!({"key":"DEMO-3","id":"3"}),
                }
            } else {
                panic!("unexpected synthetic request {method} {path}");
            };
            let data = data.to_string();
            w.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{data}",data.len()).as_bytes()).await.unwrap();
        }
    });
    let result=tokio::time::timeout(Duration::from_secs(20),tokio::task::spawn_blocking(move||{
        let fields=json!({"customfield_1":{"id":"10"},"customfield_2":{"id":"20"}});
        if scenario=="mcp_internal_guard" {
            use std::io::Write;
            let help=Command::new(env!("CARGO_BIN_EXE_radar")).args(["jira","create","--help"]).output().unwrap();
            assert!(help.status.success());
            assert!(!String::from_utf8_lossy(&help.stdout).contains("--development-guard"));
            let mut child=Command::new(env!("CARGO_BIN_EXE_radar"))
                .current_dir(tmp.path()).env("RADAR_SETTINGS_PATH",&settings).args(["mcp"])
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
            let mut pipe=child.stdin.take().unwrap();
            writeln!(pipe,"{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
            for (i,key) in ["development_guard","development_preview","development-guard","development-preview"].iter().enumerate() {
                let mut arguments=json!({"project":"DEMO","summary":"fixture","issue_type":"Development Task","parent":"DEMO-1","fields":fields});
                arguments[*key]=json!({});
                writeln!(pipe,"{}",json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":"jira_create","arguments":arguments}})).unwrap();
            }
            drop(pipe);
            let out=child.wait_with_output().unwrap();
            let replies=String::from_utf8(out.stdout).unwrap().lines().map(|s|serde_json::from_str::<Value>(s).unwrap()).collect::<Vec<_>>();
            let tools=replies[0]["result"]["tools"].as_array().unwrap();
            let create=tools.iter().find(|t|t["name"]=="jira_create").unwrap();
            assert!(create["inputSchema"]["properties"].get("development_guard").is_none());
            for r in &replies[1..] {
                assert!(r["result"]["isError"]==true || r.get("error").is_some(),"{r}");
            }
            assert_eq!(replies.len(),5);
            return false;
        }

        let cmd=|| {let mut c=Command::new(env!("CARGO_BIN_EXE_radar"));c.current_dir(tmp.path()).env("RADAR_SETTINGS_PATH",&settings).args(["--json","--fresh","--no-daemon","jira","create","--project","DEMO","--summary","Development Task: alpha","--description","fixture","--issue-type","Development Task","--parent","DEMO-1","--fields",&fields.to_string()]);c};
        let preview=cmd().args(["--development-preview","--dry-run"]).output().unwrap();
        assert!(preview.status.success(),"{}",String::from_utf8_lossy(&preview.stderr));
        let preview:Value=serde_json::from_slice(&preview.stdout).unwrap();
        let children=if scenario=="already_exists"{json!([{"key":"DEMO-2","id":"2","type":"Development Task","service":{"id":"10","value":"Alpha"},"content_type":{"id":"20"}}])}else{json!([])};
        let mut guard=json!({"context":{"profile":"fixture","site":format!("{url}/rest/api/2"),"actor":"me"},"inventory":{"parent_id":"1","parent_type":"Story","children":children},"service_field":"customfield_1","content_type_field":"customfield_2","check":preview["check"],"body":preview["body"]});
        if scenario=="changed_body" {guard["body"]["fields"]["summary"]=json!("changed");}
        let out=cmd().args(["--development-guard",&guard.to_string()]).output().unwrap();
        if scenario=="success" {assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr)); assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["key"],"DEMO-3");}
        out.status.success()
    })).await.unwrap().unwrap();
    server.abort();
    (result, writes.load(Ordering::SeqCst))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_development_guard_mutates_once_and_rejects_drift() {
    for s in [
        "success",
        "actor",
        "already_exists",
        "inventory_changed",
        "late_child",
        "wrong_metadata",
        "partial_metadata",
        "changed_body",
        "lost",
        "retry",
        "redirect",
        "mcp_internal_guard",
    ] {
        let (ok, n) = fixture(s).await;
        assert_eq!(ok, s == "success", "{s}");
        assert_eq!(
            n,
            usize::from(matches!(s, "success" | "lost" | "retry" | "redirect")),
            "{s}"
        );
    }
}
