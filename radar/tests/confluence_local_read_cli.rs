//! Local mirror CLI against synthetic fixtures only (no profile or network).
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BASELINE: &str = "<p>fixture body</p>";
const FIXTURE: &str =
    "---\nid: 1\ntitle: \"Fixture\"\nversion: 3\nspace: DEMO\n---\n\nfixture body\n";

fn hash(data: &str) -> String {
    Sha256::digest(data.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn root(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join(".radar-mirror"), r#"{"schema":2,"sources":[]}"#).unwrap();
    path.to_path_buf()
}

fn page(path: &Path, id: &str, body: &str, raw: &str) {
    fs::create_dir_all(path).unwrap();
    fs::write(
        path.join("meta.json"),
        json!({
            "id":id, "title":"Fixture", "space":"DEMO", "version":3,
            "parent_id":null, "ancestors":[], "pulled_at":0,
            "contentHash":hash(body), "baselineHash":hash(raw),
            "renderVersion":1, "raw_blocks":0
        })
        .to_string(),
    )
    .unwrap();
    fs::write(path.join("page.md"), body).unwrap();
    fs::write(path.join("raw.xhtml"), raw).unwrap();
}

fn invoke(cwd: &Path, mirror: &Path, args: &[&str], json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_radar"));
    command.current_dir(cwd).env_clear();
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "TMP",
        "TEMP",
    ] {
        command.env(name, cwd);
    }
    for name in ["SystemRoot", "WINDIR", "COMSPEC"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    // If these local commands accidentally load settings, the test fails.
    let invalid = cwd.join("invalid-settings.json");
    fs::write(&invalid, "invalid JSON; intentionally no profile").unwrap();
    command.env("RADAR_SETTINGS_PATH", invalid);
    if json {
        command.arg("--json");
    }
    command
        .args(["--no-daemon", "confluence"])
        .args(args)
        .arg("--mirror")
        .arg(mirror);
    command.output().unwrap()
}

fn value(out: Output, code: i32) -> Value {
    assert_eq!(
        out.status.code(),
        Some(code),
        "stderr: {}, stdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(base: &Path, path: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
        for e in fs::read_dir(path).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                walk(base, &e.path(), files);
            } else {
                files.push((
                    e.path().strip_prefix(base).unwrap().to_path_buf(),
                    fs::read(e.path()).unwrap(),
                ));
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

#[test]
fn explicit_local_reads_do_not_load_settings_or_write_mirror() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    page(&mirror.join("fixture"), "1", FIXTURE, BASELINE);
    let before = snapshot(&mirror);
    let s = value(invoke(tmp.path(), &mirror, &["status"], true), 0);
    assert_eq!(s["source"], "local_mirror");
    assert_eq!(s["remote_checked"], false);
    assert_eq!(s["complete"], true);
    assert_eq!(s["pages"][0]["dirty"], false);
    assert_eq!(s["dirty_unknown"], 0);
    let f = value(
        invoke(tmp.path(), &mirror, &["find", "fixture body"], true),
        0,
    );
    assert_eq!(f["complete"], true);
    assert_eq!(f["count"], 1);
    assert_eq!(f["hits"][0]["text"], "fixture body");
    let view = value(invoke(tmp.path(), &mirror, &["show", "1"], true), 0);
    assert_eq!(view["markdown"], FIXTURE);
    assert_eq!(view["dirty"], false);
    assert_eq!(view["complete"], true);
    let diff = value(
        invoke(tmp.path(), &mirror, &["diff", "./fixture/page.md"], true),
        0,
    );
    assert_eq!(diff["changed"], false);
    assert_eq!(diff["complete"], true);
    assert_eq!(snapshot(&mirror), before);

    fs::write(
        mirror.join("fixture/page.md"),
        FIXTURE.replace("fixture body", "edited"),
    )
    .unwrap();
    let diff = value(invoke(tmp.path(), &mirror, &["diff", "1"], true), 0);
    assert_eq!(diff["changed"], true);
    assert_eq!(diff["added"], 1);
    assert_eq!(diff["removed"], 1);
}

#[test]
fn outside_cwd_reserved_and_duplicate_page_ids_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    page(&mirror.join("fixture"), "1", FIXTURE, BASELINE);
    let outside = tmp.path().join("fixture");
    page(&outside, "1", "OUTSIDE_DO_NOT_READ", "OUTSIDE_DO_NOT_READ");
    page(&mirror.join("_wiki/doc"), "7", "WIKI_DO_NOT_READ", BASELINE);
    for target in [outside.to_str().unwrap(), "../fixture", "_wiki/doc"] {
        let out = invoke(tmp.path(), &mirror, &["show", target], true);
        assert!(
            !out.status.success(),
            "outside or reserved path accepted: {target}"
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("DO_NOT_READ"));
        let out = invoke(tmp.path(), &mirror, &["diff", target], true);
        assert!(!out.status.success());
        assert!(!String::from_utf8_lossy(&out.stdout).contains("DO_NOT_READ"));
    }
    let view = value(invoke(tmp.path(), &mirror, &["show", "fixture"], true), 0);
    assert_eq!(view["markdown"], FIXTURE);
    page(
        &mirror.join("duplicate"),
        "1",
        "duplicate fixture",
        BASELINE,
    );
    let out = invoke(tmp.path(), &mirror, &["show", "1"], true);
    assert!(!out.status.success(), "ambiguous ID should fail");
    let s = value(invoke(tmp.path(), &mirror, &["status"], true), 3);
    assert_eq!(s["complete"], false);
    assert!(s["issue_count"].as_u64().unwrap() >= 1);
}

#[test]
fn unreadable_oversize_and_corrupt_pages_are_partial_not_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    page(&mirror.join("good"), "1", FIXTURE, BASELINE);
    page(&mirror.join("missing"), "2", "missing fixture", BASELINE);
    fs::remove_file(mirror.join("missing/page.md")).unwrap();
    page(&mirror.join("large"), "3", "large fixture", BASELINE);
    fs::write(mirror.join("large/page.md"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    page(
        &mirror.join("malformed"),
        "4",
        "malformed fixture",
        BASELINE,
    );
    fs::write(mirror.join("malformed/meta.json"), "invalid JSON").unwrap();
    let s = value(invoke(tmp.path(), &mirror, &["status"], true), 3);
    assert_eq!(s["total"], 3);
    assert_eq!(s["dirty_unknown"], 2);
    assert_eq!(s["complete"], false);
    assert_eq!(
        s["pages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["dirty"].is_null())
            .count(),
        2
    );
    assert_eq!(s["dirty"], 0);
    let f = value(
        invoke(tmp.path(), &mirror, &["find", "fixture body"], true),
        3,
    );
    assert_eq!(f["count"], 1);
    assert_eq!(f["complete"], false);
    let text = invoke(tmp.path(), &mirror, &["status"], false);
    assert_eq!(text.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&text.stdout).contains("KISMİ SONUÇ"));
    for target in ["missing", "large", "malformed"] {
        assert!(!invoke(tmp.path(), &mirror, &["show", target], true)
            .status
            .success());
    }
}

#[cfg(unix)]
fn linked_directory(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn linked_directory(target: &Path, link: &Path) {
    // Directory junction uses no developer-mode symlink privilege. Paths are
    // generated under tempfile, not sourced from a real user mirror.
    let out = Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "junction fixture: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[cfg(any(unix, windows))]
fn links_junctions_and_cycles_never_expose_outside_content() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    let outside = root(&tmp.path().join("outside"));
    page(&mirror.join("good"), "1", FIXTURE, BASELINE);
    page(
        &outside.join("private"),
        "8",
        "OUTSIDE_DO_NOT_READ",
        BASELINE,
    );
    linked_directory(&outside, &mirror.join("escape"));
    linked_directory(&mirror, &mirror.join("cycle"));
    linked_directory(&outside, &mirror.join("_stale"));
    let f = value(
        invoke(tmp.path(), &mirror, &["find", "OUTSIDE_DO_NOT_READ"], true),
        3,
    );
    assert_eq!(f["count"], 0);
    assert_eq!(f["complete"], false);
    let s = value(invoke(tmp.path(), &mirror, &["status"], true), 3);
    assert_eq!(s["total"], 1);
    assert_eq!(s["stale_complete"], false);
    assert!(
        !invoke(tmp.path(), &mirror, &["show", "escape/private"], true)
            .status
            .success()
    );
    assert!(
        !invoke(tmp.path(), &mirror, &["diff", "escape/private"], true)
            .status
            .success()
    );
    let alias = tmp.path().join("alias");
    linked_directory(&outside, &alias);
    assert!(!invoke(tmp.path(), &alias, &["status"], true)
        .status
        .success());
    // Unlink the synthetic links explicitly rather than depending on recursive
    // deletion semantics for junctions.
    #[cfg(windows)]
    for p in [
        mirror.join("escape"),
        mirror.join("cycle"),
        mirror.join("_stale"),
        alias,
    ] {
        fs::remove_dir(p).unwrap();
    }
    #[cfg(unix)]
    for p in [
        mirror.join("escape"),
        mirror.join("cycle"),
        mirror.join("_stale"),
        alias,
    ] {
        fs::remove_file(p).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn linked_page_and_marker_files_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    let p = mirror.join("page");
    page(&p, "1", FIXTURE, BASELINE);
    let outside = tmp.path().join("private.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    fs::remove_file(p.join("page.md")).unwrap();
    std::os::unix::fs::symlink(&outside, p.join("page.md")).unwrap();
    let s = value(invoke(tmp.path(), &mirror, &["status"], true), 3);
    assert_eq!(s["pages"][0]["dirty"], Value::Null);
    let f = value(
        invoke(tmp.path(), &mirror, &["find", "PRIVATE_OUTSIDE"], true),
        3,
    );
    assert_eq!(f["count"], 0);
    assert!(!invoke(tmp.path(), &mirror, &["show", "page"], true)
        .status
        .success());
    fs::remove_file(mirror.join(".radar-mirror")).unwrap();
    std::os::unix::fs::symlink(&outside, mirror.join(".radar-mirror")).unwrap();
    assert!(!invoke(tmp.path(), &mirror, &["status"], true)
        .status
        .success());
}

#[test]
fn search_limit_and_diff_bounds_are_explicit() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    let p = mirror.join("page");
    let body = format!("fixture {}\nfixture again\n", "ç".repeat(4000));
    page(&p, "1", &body, BASELINE);
    let f = value(
        invoke(
            tmp.path(),
            &mirror,
            &["find", "fixture", "--limit", "1"],
            true,
        ),
        0,
    );
    assert_eq!(f["complete"], false);
    assert_eq!(f["limit_reached"], true);
    assert_eq!(f["hits"][0]["text_truncated"], true);
    assert!(f["hits"][0]["text"].as_str().unwrap().len() <= 4096);
    assert!(!invoke(
        tmp.path(),
        &mirror,
        &["find", "fixture", "--limit", "0"],
        true
    )
    .status
    .success());

    fs::write(p.join("page.md"), "x\n".repeat(51_000)).unwrap();
    let d = value(invoke(tmp.path(), &mirror, &["diff", "page"], true), 3);
    assert_eq!(d["complete"], false);
    assert_eq!(d["too_large"], true);
    assert!(d["added"].is_null());
    fs::write(p.join("raw.xhtml"), "tampered").unwrap();
    assert!(!invoke(tmp.path(), &mirror, &["diff", "page"], true)
        .status
        .success());
    let nested = format!("{}fixture{}", "<div>".repeat(65), "</div>".repeat(65));
    page(&p, "1", FIXTURE, &nested);
    assert!(!invoke(tmp.path(), &mirror, &["diff", "page"], true)
        .status
        .success());
}

#[cfg(any(unix, windows))]
#[test]
fn hardlinked_marker_meta_markdown_and_raw_never_expose_outside_content() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror = root(&tmp.path().join("mirror"));
    let p = mirror.join("page");
    page(&p, "1", FIXTURE, BASELINE);
    let outside = tmp.path().join("private.txt");
    fs::write(&outside, "HARDLINK_PRIVATE_OUTSIDE").unwrap();

    // Even the same-volume inode cannot be adopted into the local read scope
    // via a second name under the mirror.
    for filename in ["page.md", "meta.json", "raw.xhtml"] {
        page(&p, "1", FIXTURE, BASELINE);
        fs::remove_file(p.join(filename)).unwrap();
        fs::hard_link(&outside, p.join(filename)).unwrap();
        let command = if filename == "raw.xhtml" {
            "diff"
        } else {
            "show"
        };
        let out = invoke(tmp.path(), &mirror, &[command, "page"], true);
        assert!(!out.status.success(), "{filename} hardlink was accepted");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Hardlink"),
            "wrong refusal: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("HARDLINK_PRIVATE_OUTSIDE"));
        if filename == "page.md" {
            let s = value(invoke(tmp.path(), &mirror, &["status"], true), 3);
            assert_eq!(s["pages"][0]["dirty"], Value::Null);
            let f = value(
                invoke(
                    tmp.path(),
                    &mirror,
                    &["find", "HARDLINK_PRIVATE_OUTSIDE"],
                    true,
                ),
                3,
            );
            assert_eq!(f["count"], 0);
        }
        fs::remove_file(p.join(filename)).unwrap();
        assert_eq!(
            fs::read_to_string(&outside).unwrap(),
            "HARDLINK_PRIVATE_OUTSIDE"
        );
    }
    // A valid-looking marker must still be single-linked.
    fs::write(&outside, r#"{"schema":2,"sources":[]}"#).unwrap();
    fs::remove_file(mirror.join(".radar-mirror")).unwrap();
    fs::hard_link(&outside, mirror.join(".radar-mirror")).unwrap();
    assert!(!invoke(tmp.path(), &mirror, &["status"], true)
        .status
        .success());
}
