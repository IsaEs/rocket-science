//! Windows gives a console child of a console-less desktop its own visible
//! console unless it is created detached. Production code must therefore start
//! children through `background_process`; the few deliberate exceptions are
//! listed here with the reason, so a new raw `Command::new` fails this test.

use std::path::Path;

/// (file, line must contain, why it may stay raw)
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "update_apply.rs",
        "Command::new(\"/usr/bin/open\")",
        "macOS open, not Windows",
    ),
    (
        "update_apply.rs",
        "Command::new(\"xdg-open\")",
        "Linux open, not Windows",
    ),
    (
        "selfupdate.rs",
        "hidden(Command::new",
        "wrapped by its own hidden()",
    ),
    (
        "agent_run.rs",
        "cmd = Command::new(",
        "interactive agent launcher, visible on purpose",
    ),
    (
        "workspace.rs",
        "Command::new(cli.program)",
        "visible terminal (CREATE_NEW_CONSOLE) on purpose",
    ),
    (
        "daemon.rs",
        "Command::new(\"open\")",
        "macOS open, not Windows",
    ),
    (
        "daemon.rs",
        "Command::new(\"xdg-open\")",
        "Linux open, not Windows",
    ),
    (
        "files.rs",
        "Command::new(\"open\")",
        "macOS open, not Windows",
    ),
    (
        "files.rs",
        "Command::new(\"xdg-open\")",
        "Linux open, not Windows",
    ),
    (
        "desktop.rs",
        "Command::new(\"/usr/bin/open\")",
        "macOS open, not Windows",
    ),
    (
        "desktop.rs",
        "Command::new(\"xdg-open\")",
        "Linux open, not Windows",
    ),
    (
        "project_workspace.rs",
        "Command::new(exe)",
        "opens the VS Code GUI",
    ),
    (
        "project_workspace.rs",
        "Command::new(\"/usr/bin/open\")",
        "macOS open, not Windows",
    ),
    (
        "project_workspace.rs",
        "Command::new(\"code\")",
        "opens the VS Code GUI",
    ),
    (
        "file_lock.rs",
        "Command::new(std::env::current_exe",
        "test helper",
    ),
    ("agent_live.rs", "Command::new(\"ping\")", "test helper"),
    ("agent_live.rs", "Command::new(\"sleep\")", "test helper"),
];

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn production_code_starts_children_through_background_process() {
    let mut files = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut offenders = Vec::new();
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        if name == "background_process.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        // Everything after the first test module is test code.
        let production = text
            .split("\n#[cfg(test)]")
            .next()
            .unwrap()
            .split("\nmod tests")
            .next()
            .unwrap();
        for (number, line) in production.lines().enumerate() {
            if !line.contains("Command::new(") || line.trim_start().starts_with("//") {
                continue;
            }
            let allowed = ALLOWED
                .iter()
                .any(|(f, needle, _)| *f == name && line.contains(needle));
            if !allowed {
                offenders.push(format!(
                    "{}:{}: {}",
                    file.display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "start children with crate::background_process::command/async_command (or add a reasoned entry to ALLOWED):\n{}",
        offenders.join("\n")
    );
}
