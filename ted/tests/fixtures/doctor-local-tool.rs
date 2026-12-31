// Synthetic local doctor executables. No network or real configuration is read.
use std::io::Write;
fn main() {
    let stem = std::env::current_exe()
        .unwrap()
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mode = std::fs::read_to_string("scenario").unwrap_or_default();
    let mode = mode.trim();
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("doctor-{stem}-calls"))
        .unwrap();
    writeln!(calls, "{stem} {}", args.join(" ")).unwrap();
    match (stem.as_str(), args.as_slice()) {
        ("pist", [flag]) if flag == "--version" => {
            println!("pist 0.3.3 SYNTHETIC_PRIVATE_VERSION_DETAIL")
        }
        ("radar", [flag]) if flag == "--version" => {
            if mode == "bad_version" {
                println!("radar 123456 synthetic-private");
            } else if mode == "wrong_version" {
                println!("not-radar 1.2.3");
            } else if mode == "oversize_version" {
                println!("radar 1.2.3 {}", "x".repeat(2000));
            } else {
                println!("radar 0.10.0 (v2026.12.29.2)");
            }
        }
        ("radar", [a, b, c]) if a == "--json" && b == "--no-daemon" && c == "doctor" => {
            match mode {
                "invalid_json" => print!("malformed PRIVATE_RAW_ERROR"),
                "oversize" => print!("{}", "x".repeat(140 * 1024)),
                "many_rows" => {
                    let row = r#"{"service":"ignored","status":"ready"}"#;
                    println!(
                        r#"{{"status":"ok","services":[{}]}}"#,
                        vec![row; 129].join(",")
                    );
                }
                "duplicate" => println!(
                    r#"{{"status":"ok","services":[{{"service":"jira","status":"ready"}},{{"service":"jira","status":"missing_token"}}]}}"#
                ),
                "duplicate_field" => println!(
                    r#"{{"status":"ok","services":[{{"service":"jira","status":"missing_token","status":"ready"}}]}}"#
                ),
                "missing_config" => {
                    println!(r#"{{"status":"missing_config","message":"SYNTHETIC_SECRET"}}"#)
                }
                "command_error" => {
                    eprintln!("SYNTHETIC_PRIVATE_STDERR");
                    std::process::exit(9);
                }
                _ => println!(
                    r#"{{"status":"ok","active_profile":"SYNTHETIC_PRIVATE_PROFILE","services":[{{"service":"jira","status":"missing_token","url":"https://fixture.invalid/SYNTHETIC_PRIVATE_URL","token":"SYNTHETIC_SECRET"}},{{"service":"graylog","status":"ready","instance":"SYNTHETIC_PRIVATE_INSTANCE"}},{{"service":"graylog","status":"ready","instance":"SYNTHETIC_PRIVATE_INSTANCE_TWO"}},{{"service":"openshift","status":"invalid_selection","error":"SYNTHETIC_PRIVATE_ERROR"}},{{"service":"openshift","status":"not_configured"}},{{"service":"unknown","status":"ready","instance":"SYNTHETIC_PRIVATE_UNKNOWN"}}]}}"#
                ),
            }
        }
        ("radar", _) if args == ["--json", "--fresh", "--no-daemon", "jira", "search",
            "--jql", "assignee = currentUser()", "--limit", "1", "--fields", "key"] => {
            match mode {
                "jira_empty" => println!(r#"{{"startAt":0,"pages":1,"issues":[],"total":0,"returned":0,"complete":true,"error":null}}"#),
                "jira_one" => println!(r#"{{"startAt":0,"pages":1,"issues":[{{"key":"SYNTHETIC_PRIVATE_ISSUE"}}],"total":10,"returned":1,"complete":false,"error":null}}"#),
                "jira_denied" => {
                    eprintln!("Error: Jira HTTP 403 Forbidden: SYNTHETIC_PRIVATE_ERROR");
                    std::process::exit(1);
                }
                "jira_error" => {
                    eprintln!("Error: unavailable. Jira HTTP 403 Forbidden: SYNTHETIC_PRIVATE_ERROR");
                    std::process::exit(1);
                }
                _ => println!(r#"{{"issues":[]}}"#),
            }
        }
        _ => {
            std::fs::write("unexpected-doctor-operation", "yes").unwrap();
            std::process::exit(97);
        }
    }
}
