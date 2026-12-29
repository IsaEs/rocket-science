//! Synthetic actual version-probe executables, never user-installed tools.
use super::*;
use std::{fs, path::Path};

const TOOLS: [&str; 3] = ["ted", "radar", "pist"];
const N: &str = "vfixture-n";
const N1: &str = "vfixture-n1";

fn local_uri(path: &Path) -> String {
    let path = fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let mut uri = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'.' | b'-' | b'_' | b'~') {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

struct Fixture {
    _root: tempfile::TempDir,
    source: Source,
    state: PathBuf,
    targets: Vec<(&'static str, PathBuf)>,
    prior: Vec<String>,
    next: Vec<String>,
    release_dir: PathBuf,
}
impl Fixture {
    fn build() -> Self {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let bin = root.path().join("installed");
        let release_dir = root.path().join("fixture/repo/releases/download").join(N1);
        let old_release = root.path().join("fixture/repo/releases/download").join(N);
        fs::create_dir(&state).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::create_dir_all(&release_dir).unwrap();
        fs::create_dir_all(&old_release).unwrap();
        let mut targets = vec![];
        let mut prior = vec![];
        let mut sums = String::new();
        let mut old_sums = String::new();
        let mut next = vec![];
        for tool in TOOLS {
            for tag in [N, N1] {
                let name = if tag == N {
                    format!("{tool}{}", std::env::consts::EXE_SUFFIX)
                } else {
                    asset_names(tool).remove(0)
                };
                let exe = if tag == N {
                    bin.join(&name)
                } else {
                    release_dir.join(&name)
                };
                let src = root.path().join(format!("{tool}-{tag}.rs"));
                fs::write(
                    &src,
                    format!("fn main() {{ if std::env::args().any(|a| a == \"--hold\") {{ std::thread::sleep(std::time::Duration::from_secs(120)); }} else {{ println!(\"{tool} 0.1.0 ({tag})\"); }} }}"),
                )
                .unwrap();
                let mut cmd = crate::background_process::command("rustc");
                cmd.args(["--edition=2021", "--crate-name", "bundle_fixture", "-O"])
                    .arg(&src)
                    .arg("-o")
                    .arg(&exe);
                let (ok, _, stderr) =
                    run_limited(cmd, 64 * 1024, std::time::Duration::from_secs(90)).unwrap();
                assert!(
                    ok,
                    "fixture rustc failed: {}",
                    String::from_utf8_lossy(&stderr)
                );
                let sha = sha256_hex(&fs::read(&exe).unwrap());
                assert!(has_tag(&exe, tag));
                if tag == N {
                    let old_name = asset_names(tool).remove(0);
                    fs::copy(&exe, old_release.join(&old_name)).unwrap();
                    old_sums.push_str(&format!("{sha}  {old_name}\n"));
                    targets.push((tool, exe));
                    prior.push(sha);
                } else {
                    sums.push_str(&format!("{sha}  {name}\n"));
                    next.push(sha);
                }
            }
        }
        fs::write(release_dir.join("SHA256SUMS"), sums).unwrap();
        fs::write(old_release.join("SHA256SUMS"), old_sums).unwrap();
        let source =
            Source::resolve(Some("fixture/repo"), Some(&local_uri(root.path())), None).unwrap();
        Self {
            _root: root,
            source,
            state,
            targets,
            prior,
            next,
            release_dir,
        }
    }
    fn assert_no_owned_staging(&self) {
        let parent = self.targets[0].1.parent().unwrap();
        assert!(!fs::read_dir(parent).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".bundle-")
        }));
    }
    fn assert_prior(&self) {
        for ((_, p), sha) in self.targets.iter().zip(&self.prior) {
            assert!(
                installed_checksum_matches(p, sha),
                "fixture bundle ended in mixed versions"
            );
            assert!(has_tag(p, N));
        }
    }
}

#[test]
fn corrupt_late_asset_never_partially_installs_bundle() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    fs::write(
        f.release_dir.join(asset_names("pist").remove(0)),
        b"corrupt",
    )
    .unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let result =
        bundle::install_gated(&f.source, N1, &manifest, &f.targets, &|| guard.check()).unwrap_err();
    assert_eq!(result.kind, bundle::FailureKind::Refused);
    f.assert_prior();
    f.assert_no_owned_staging();
}

#[test]
fn held_later_target_and_duplicate_alias_refuse_before_staging() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    // Actual standalone updater lock, same OS advisory lock name.
    let standalone = UpdateLock::acquire(&f.targets[2].1).unwrap();
    let err =
        bundle::install_gated(&f.source, N1, &manifest, &f.targets, &|| guard.check()).unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Refused);
    f.assert_prior();
    f.assert_no_owned_staging();
    drop(standalone);
    let duplicated = vec![
        ("ted", f.targets[0].1.clone()),
        ("radar", f.targets[0].1.clone()),
    ];
    let err = bundle::install_gated(&f.source, N1, &manifest, &duplicated, &|| guard.check())
        .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Refused);
    f.assert_prior();
    f.assert_no_owned_staging();
    let alias = f.targets[0].1.with_file_name("hardlink-alias");
    fs::hard_link(&f.targets[0].1, &alias).unwrap();
    let err =
        bundle::install_gated(&f.source, N1, &manifest, &f.targets, &|| guard.check()).unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Refused);
    assert_eq!(sha256_hex(&fs::read(&alias).unwrap()), f.prior[0]);
    fs::remove_file(alias).unwrap();
    f.assert_prior();
    f.assert_no_owned_staging();
}

struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn guarded_bundle_install_and_rollback_keep_running_fixture_and_exact_backups() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    // Running synthetic executable, not a real desktop/terminal or provider.
    // Windows must be able to rename a running installed TED image, as the
    // actual closed-desktop CLI updater executes from that image.
    let mut cmd = crate::background_process::command(&f.targets[0].1);
    cmd.arg("--hold")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = Child(cmd.spawn().unwrap());
    let pid = child.0.id();
    let token = crate::agent_live::probe(pid);
    assert!(matches!(token, crate::agent_live::Probe::Present(_)));
    let result =
        bundle::install_gated(&f.source, N1, &manifest, &f.targets, &|| guard.check()).unwrap();
    assert!(
        result
            .iter()
            .all(|r| r.outcome == Outcome::Installed && r.version.ends_with("(vfixture-n1)"))
    );
    for ((_, p), sha) in f.targets.iter().zip(&f.next) {
        assert!(installed_checksum_matches(p, sha));
    }
    assert_eq!(crate::agent_live::probe(pid), token);
    assert!(child.0.try_wait().unwrap().is_none());
    // Already-current retains exact installed versions and never swaps.
    let same =
        bundle::install_gated(&f.source, N1, &manifest, &f.targets, &|| guard.check()).unwrap();
    assert!(same.iter().all(|r| r.outcome == Outcome::AlreadyCurrent));
    let old = fetch_manifest(&f.source, N).unwrap();
    let result = bundle::install_gated(&f.source, N, &old, &f.targets, &|| guard.check()).unwrap();
    assert!(result.iter().all(|r| r.outcome == Outcome::Installed));
    f.assert_prior();
    assert_eq!(crate::agent_live::probe(pid), token);
    assert!(child.0.try_wait().unwrap().is_none());
    guard.check().unwrap();
    // Each successful tool swap preserves one exact previous binary in
    // the owned directory, including the original running file.
    let parent = f.targets[0].1.parent().unwrap();
    let backups: Vec<_> = fs::read_dir(parent)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".bundle-"))
        .map(|e| {
            sha256_hex(
                &fs::read(
                    e.path()
                        .join(format!("previous{}", std::env::consts::EXE_SUFFIX)),
                )
                .unwrap(),
            )
        })
        .collect();
    assert_eq!(backups.len(), 6);
    for h in f.prior.iter().chain(f.next.iter()) {
        assert!(backups.contains(h));
    }
}

#[test]
fn synchronous_failure_restores_all_owned_targets_and_partial_does_not_overwrite_unknown() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let mut fail = |phase, tool, _: &Path| {
        if phase == bundle::Phase::AfterBackup && tool == "radar" {
            Err("synthetic stage publication failure".into())
        } else {
            Ok(())
        }
    };
    let err = bundle::install_with_hook(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &|| guard.check(),
        &mut fail,
    )
    .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::RolledBack);
    f.assert_prior();
    // Second controlled run: after TED committed, another fixture writer
    // replaces its bytes. Rollback must not overwrite unknown data even
    // though the original backed-up TED remains verified.
    let ted_path = f.targets[0].1.clone();
    let mut fail = |phase, tool, _: &Path| {
        if phase == bundle::Phase::AfterBackup && tool == "radar" {
            fs::write(&ted_path, b"foreign fixture bytes").unwrap();
            Err("synthetic later failure".into())
        } else {
            Ok(())
        }
    };
    let err = bundle::install_with_hook(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &|| guard.check(),
        &mut fail,
    )
    .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Partial);
    assert!(err.detail.contains("kurtarma:"));
    assert_eq!(fs::read(&ted_path).unwrap(), b"foreign fixture bytes");
    for ((_, p), sha) in f.targets[1..].iter().zip(&f.prior[1..]) {
        assert!(installed_checksum_matches(p, sha));
    }
    let parent = ted_path.parent().unwrap();
    assert!(
        fs::read_dir(parent)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".bundle-"))
            .any(|e| {
                let p = e
                    .path()
                    .join(format!("previous{}", std::env::consts::EXE_SUFFIX));
                installed_checksum_matches(&p, &f.prior[0])
            })
    );
}
