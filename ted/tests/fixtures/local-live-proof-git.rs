//! Isolated synthetic transport for the joint Jira/Git exact-identity test.
//! A single fixed fictional HTTPS origin is routed to a local bare fixture;
//! only the expected read-only Git plumbing is allowed at all.
use std::{
    env,
    process::{self, Command},
};
fn main() {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    let real = env::var_os("FIXTURE_REAL_GIT").unwrap();
    // Locate the command after fixture-owned fixed Git options. No fallback
    // to fetch/push or helper transports, even if production regresses.
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-c" {
            i += 2;
        } else if args[i] == "--no-pager" || args[i] == "--no-optional-locks" {
            i += 1;
        } else {
            break;
        }
    }
    match args.get(i).and_then(|v| v.to_str()) {
        Some("ls-remote") => {
            if args.get(i + 1).is_none_or(|v| v != "--")
                || args
                    .get(i + 2)
                    .is_none_or(|v| v != "https://fixture.invalid/scm/BT/beta.git")
            {
                process::exit(91);
            }
            args[i + 2] = env::var_os("FIXTURE_LOCAL_REMOTE").unwrap();
            use std::io::Write;
            let mut marker = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(env::var_os("FIXTURE_OBSERVATIONS").unwrap())
                .unwrap();
            writeln!(marker, "local advertisement").unwrap();
        }
        Some("config")
            if args.get(i + 1).is_some_and(|v| v == "--local")
                && args.get(i + 2).is_some_and(|v| v == "--get-all") => {}
        Some("remote") if args.get(i + 1).is_some_and(|v| v == "get-url") => {}
        Some("rev-parse" | "for-each-ref" | "cat-file") => {}
        _ => process::exit(91),
    }
    let status = Command::new(real).args(args).status().unwrap();
    process::exit(status.code().unwrap_or(92));
}
