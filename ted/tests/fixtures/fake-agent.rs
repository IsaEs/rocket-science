use std::{env, fs, process};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    fs::write("agent-args.json", format!("{args:?}")).unwrap();
    fs::write("allow-all", env::var_os("COPILOT_ALLOW_ALL").is_some().to_string()).unwrap();
    if args.iter().any(|arg| arg == "fail") {
        process::exit(5);
    }
}
