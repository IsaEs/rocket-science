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

fn approved_install(
    source: &Source,
    tag: &str,
    manifest: &Manifest,
    entries: &[(&'static str, PathBuf)],
    state: &Path,
    gate: &dyn Fn() -> Result<()>,
) -> std::result::Result<Vec<bundle::Installed>, bundle::Failure> {
    let digest = bundle::target_digest(entries, manifest).unwrap_or_default();
    bundle::install_gated(
        source,
        tag,
        manifest,
        entries,
        state,
        gate,
        (&digest, &|| Ok(())),
    )
}

#[test]
fn download_only_preparation_preserves_desktop_guard_and_later_guarded_install() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let expected = crate::update::ExpectedRelease {
        tag: N1.into(),
        manifest_sha256: manifest.digest.clone(),
        source_id: source_id(&f.source),
        target_digest: bundle::target_digest(&f.targets, &manifest).unwrap(),
    };
    let desktop = crate::file_lock::FileLock::try_acquire_desktop(&f.state)
        .unwrap()
        .unwrap();
    // A real lock equivalent to a running native desktop refuses install. The
    // prep path has no gate/execute/rename call and doesn't acquire this lock.
    assert!(crate::terminal_host::UpdateGuard::acquire(&f.state).is_err());
    let receipt = bundle::prepare_downloads(
        &f.source,
        &manifest,
        &expected,
        &f.targets,
        &f.state,
        &|| Ok(()),
        false,
    )
    .unwrap();
    assert_eq!(receipt.tools, TOOLS);
    assert_eq!(
        bundle::prepared_status(&f.state, &expected).unwrap().bytes,
        receipt.bytes
    );
    assert!(bundle::intent_clear(&f.state).is_ok());
    assert!(crate::terminal_host::UpdateGuard::acquire(&f.state).is_err());
    f.assert_prior();
    f.assert_no_owned_staging();
    let denied = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        Err("fixture desktop open".into())
    })
    .unwrap_err();
    assert_eq!(denied.kind, bundle::FailureKind::Refused);
    f.assert_prior();
    // No downloads are possible now; a fresh ordinary guarded install may use
    // only the verified bytes from the same reviewed release/cache.
    for tool in TOOLS {
        fs::remove_file(f.release_dir.join(asset_names(tool).remove(0))).unwrap();
    }
    drop(desktop);
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let applied = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap();
    assert!(applied.iter().all(|r| r.outcome == Outcome::Installed));
    // The reported identity is the manifest-pinned digest, not a disk read-back.
    for (r, digest) in applied.iter().zip(&f.next) {
        assert_eq!(&r.sha256, digest);
    }
    for ((_, path), digest) in f.targets.iter().zip(&f.next) {
        assert!(installed_checksum_matches(path, digest));
    }
    assert!(bundle::intent_clear(&f.state).is_ok());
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
    let result = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap_err();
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
    let err = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Refused);
    f.assert_prior();
    f.assert_no_owned_staging();
    drop(standalone);
    let duplicated = vec![
        ("ted", f.targets[0].1.clone()),
        ("radar", f.targets[0].1.clone()),
    ];
    let err = approved_install(&f.source, N1, &manifest, &duplicated, &f.state, &|| {
        guard.check()
    })
    .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Refused);
    f.assert_prior();
    f.assert_no_owned_staging();
    let alias = f.targets[0].1.with_file_name("hardlink-alias");
    fs::hard_link(&f.targets[0].1, &alias).unwrap();
    let err = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap_err();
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
    let result = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap();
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
    let same = approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap();
    assert!(same.iter().all(|r| r.outcome == Outcome::AlreadyCurrent));
    let old = fetch_manifest(&f.source, N).unwrap();
    let result =
        approved_install(&f.source, N, &old, &f.targets, &f.state, &|| guard.check()).unwrap();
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
        &f.state,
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
        &f.state,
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

fn fixture_config(f: &Fixture) -> crate::config::TedConfig {
    let mut c: crate::config::TedConfig =
        toml::from_str(include_str!("../../ted.example.toml")).unwrap();
    c.radar.executable = f.targets[1].1.clone();
    c.update.repo = Some("fixture/repo".into());
    c.update.base = Some(local_uri(f._root.path()));
    c
}

fn available_report(f: &Fixture, manifest: &Manifest) -> crate::update::Report {
    crate::update::Report {
        current: Some(N.into()),
        latest: N1.into(),
        manifest_sha256: manifest.digest.clone(),
        source_id: source_id(&f.source),
        target_digest: Some(bundle::target_digest(&f.targets, manifest).unwrap()),
        tools: f
            .targets
            .iter()
            .map(|(tool, path)| crate::update::ToolReport {
                tool,
                path: path.clone(),
                result: "available".into(),
                installed_version: None,
                installed_tag: None,
                running_tag: None,
                installed_sha256: None,
                original_sha256: None,
            })
            .collect(),
    }
}

#[test]
fn partial_missing_radar_cannot_be_hidden_by_recheck_or_new_install() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let config = fixture_config(&f);
    let available = available_report(&f, &manifest);
    crate::update::record(&config, &f.state, &available).unwrap();
    let prior = crate::update::status(&f.state).expected_release().unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let error = bundle::install_with_hook(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &f.state,
        &|| guard.check(),
        &mut |phase, tool, _| {
            if tool == "radar"
                && matches!(
                    phase,
                    bundle::Phase::AfterBackup | bundle::Phase::BeforeRollback
                )
            {
                return Err("fixture interruption".into());
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(error.kind, bundle::FailureKind::Partial);
    drop(guard);
    assert!(!f.targets[1].1.exists());
    assert!(
        crate::update::targets(&config)
            .unwrap()
            .iter()
            .any(|(tool, path)| *tool == "radar" && path == &f.targets[1].1)
    );
    let marker = f.state.join("update-bundle-intent.json");
    let bytes = fs::read(&marker).unwrap();
    let intent: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(intent["tag"], N1);
    assert_eq!(intent["manifest_sha256"], manifest.digest);
    assert_eq!(intent["targets"].as_array().unwrap().len(), 3);
    let radar = &intent["targets"][1];
    assert_eq!(radar["tool"], "radar");
    assert_eq!(radar["original"]["sha256"], f.prior[1]);
    let previous = f.targets[1]
        .1
        .parent()
        .unwrap()
        .join(radar["stage"]["directory"].as_str().unwrap())
        .join(radar["stage"]["previous_name"].as_str().unwrap());
    assert!(installed_checksum_matches(&previous, &f.prior[1]));
    let mut partial = available.clone();
    for row in &mut partial.tools {
        row.result = format!("failed: bundle_partial: {}", error.detail);
    }
    crate::update::record(&config, &f.state, &partial).unwrap();
    assert!(crate::update::status(&f.state).expected_release().is_none());
    // Even a report that was started before the intent cannot authorize a retry.
    assert!(crate::update::record(&config, &f.state, &available).is_err());
    assert!(crate::update::run_tag(&config, &f.state, true, false, None).is_err());
    assert!(crate::update::run_tag(&config, &f.state, false, true, Some(&prior)).is_err());
    let status = crate::update::status(&f.state);
    assert_eq!(status.state, "partial");
    assert!(status.expected_release().is_none());
    assert_eq!(fs::read(marker).unwrap(), bytes);
    assert!(installed_checksum_matches(&previous, &f.prior[1]));
    assert!(!f.targets[1].1.exists());
}

#[test]
fn abrupt_bundle_intent_child() {
    let Some(root) = std::env::var_os("TED_BUNDLE_CRASH_FIXTURE") else {
        return;
    };
    let root = PathBuf::from(root);
    let phase = std::env::var("TED_BUNDLE_CRASH_PHASE").unwrap();
    let state = root.join("state");
    let targets: Vec<_> = TOOLS
        .iter()
        .map(|&tool| {
            (
                tool,
                root.join("installed")
                    .join(format!("{tool}{}", std::env::consts::EXE_SUFFIX)),
            )
        })
        .collect();
    let source = Source::resolve(Some("fixture/repo"), Some(&local_uri(&root)), None).unwrap();
    let manifest = fetch_manifest(&source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&state).unwrap();
    let result = bundle::install_with_hook(
        &source,
        N1,
        &manifest,
        &targets,
        &state,
        &|| guard.check(),
        &mut |observed, tool, _| {
            if (phase == "before" && observed == bundle::Phase::BeforeFirstRename)
                || (phase == "after" && observed == bundle::Phase::AfterBackup && tool == "radar")
            {
                std::process::exit(73);
            }
            Ok(())
        },
    );
    panic!("crash point not reached: {result:?}");
}

#[test]
fn abrupt_process_before_and_after_backup_leave_exact_blocking_intent() {
    for phase in ["before", "after"] {
        let f = Fixture::build();
        let manifest = fetch_manifest(&f.source, N1).unwrap();
        let config = fixture_config(&f);
        let report = available_report(&f, &manifest);
        crate::update::record(&config, &f.state, &report).unwrap();
        let mut cmd = crate::background_process::command(std::env::current_exe().unwrap());
        let exit = cmd
            .args([
                "--exact",
                "selfupdate::bundle_regression::abrupt_bundle_intent_child",
            ])
            .env("TED_BUNDLE_CRASH_FIXTURE", f._root.path())
            .env("TED_BUNDLE_CRASH_PHASE", phase)
            .status()
            .unwrap();
        assert_eq!(exit.code(), Some(73));
        let bytes = fs::read(f.state.join("update-bundle-intent.json")).unwrap();
        let marker: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(marker["targets"].as_array().unwrap().len(), 3);
        if phase == "before" {
            f.assert_prior();
        } else {
            assert!(installed_checksum_matches(&f.targets[0].1, &f.next[0]));
            assert!(!f.targets[1].1.exists());
            let stage = &marker["targets"][1]["stage"];
            let previous = f.targets[1]
                .1
                .parent()
                .unwrap()
                .join(stage["directory"].as_str().unwrap())
                .join(stage["previous_name"].as_str().unwrap());
            assert!(installed_checksum_matches(&previous, &f.prior[1]));
        }
        assert!(crate::update::record(&config, &f.state, &report).is_err());
        assert!(crate::update::run_tag(&config, &f.state, true, false, None).is_err());
        assert_eq!(crate::update::status(&f.state).state, "partial");
        assert_eq!(
            fs::read(f.state.join("update-bundle-intent.json")).unwrap(),
            bytes
        );
    }
}

#[test]
fn malformed_or_stale_intent_is_never_removed() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let config = fixture_config(&f);
    let report = available_report(&f, &manifest);
    crate::update::record(&config, &f.state, &report).unwrap();
    let marker = f.state.join("update-bundle-intent.json");
    for bytes in [b"{".as_slice(), b"{\"schema\":0,\"tag\":\"old\"}", b""] {
        fs::write(&marker, bytes).unwrap();
        let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
        assert!(
            approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| guard
                .check())
            .is_err()
        );
        drop(guard);
        assert!(crate::update::record(&config, &f.state, &report).is_err());
        assert!(crate::update::run_tag(&config, &f.state, true, false, None).is_err());
        assert_eq!(crate::update::status(&f.state).state, "partial");
        assert_eq!(fs::read(&marker).unwrap(), bytes);
        f.assert_prior();
    }
}

#[test]
fn stale_review_cannot_authorize_rechecked_different_target_even_same_release() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let config_a = fixture_config(&f);
    let mut config_b = config_a.clone();
    let radar_b = f.targets[1]
        .1
        .with_file_name(format!("radar-b{}", std::env::consts::EXE_SUFFIX));
    fs::copy(&config_a.radar.executable, &radar_b).unwrap();
    config_b.radar.executable = radar_b.clone();
    let report = |config: &crate::config::TedConfig| {
        let entries = crate::update::targets(config).unwrap();
        let mut report = available_report(&f, &manifest);
        report.target_digest = Some(bundle::target_digest(&entries, &manifest).unwrap());
        report.tools = entries
            .iter()
            .map(|(tool, path)| crate::update::ToolReport {
                tool,
                path: path.clone(),
                result: "available".into(),
                installed_version: None,
                installed_tag: None,
                running_tag: None,
                installed_sha256: None,
                original_sha256: None,
            })
            .collect();
        report
    };
    crate::update::record(&config_a, &f.state, &report(&config_a)).unwrap();
    let a = crate::update::status(&f.state).expected_release().unwrap();
    // Hold the actual synthetic-state update guard; even a tagged test build
    // cannot replace the currently executing test binary.
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let status_path = f.state.join("update-status.json");
    assert!(crate::update::run_tag(&config_b, &f.state, false, false, Some(&a)).is_err());
    crate::update::record(&config_b, &f.state, &report(&config_b)).unwrap();
    let b = crate::update::status(&f.state).expected_release().unwrap();
    assert_eq!(a.tag, b.tag);
    assert_eq!(a.manifest_sha256, b.manifest_sha256);
    assert_eq!(a.source_id, b.source_id);
    assert_ne!(a.target_digest, b.target_digest);
    let before = fs::read(&status_path).unwrap();
    assert!(crate::update::run_tag(&config_b, &f.state, false, false, Some(&a)).is_err());
    assert_eq!(fs::read(&status_path).unwrap(), before);
    assert!(crate::update::run_tag(&config_b, &f.state, false, false, Some(&b)).is_ok());
    let mut malformed = b.clone();
    malformed.target_digest = "invalid".into();
    assert!(crate::update::run_tag(&config_b, &f.state, false, false, Some(&malformed)).is_err());
    // Same lexical path and bytes, distinct file identity must invalidate it.
    let old_b = radar_b.with_extension("previous-fixture");
    fs::rename(&radar_b, &old_b).unwrap();
    fs::copy(&old_b, &radar_b).unwrap();
    assert!(crate::update::run_tag(&config_b, &f.state, false, false, Some(&b)).is_err());
    drop(guard);
    f.assert_prior();
    assert!(installed_checksum_matches(&radar_b, &f.prior[1]));
}

#[test]
fn locked_target_digest_and_latest_review_are_rechecked_before_staging() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let approved = bundle::target_digest(&f.targets, &manifest).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    // Exact target bytes on a different inode are not the approved target.
    let radar = &f.targets[1].1;
    let old = radar.with_extension("old-fixture");
    fs::rename(radar, &old).unwrap();
    fs::copy(&old, radar).unwrap();
    let refused = bundle::install_gated(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &f.state,
        &|| guard.check(),
        (&approved, &|| Ok(())),
    )
    .unwrap_err();
    assert_eq!(refused.kind, bundle::FailureKind::Refused);
    assert!(refused.detail.contains("hedef kimliği değişti"));
    f.assert_prior();
    f.assert_no_owned_staging();
    // A still-matching exact target set with a replaced approval record must
    // also refuse before any staging or rename.
    let current = bundle::target_digest(&f.targets, &manifest).unwrap();
    let refused = bundle::install_gated(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &f.state,
        &|| guard.check(),
        (&current, &|| Err("approval replaced".into())),
    )
    .unwrap_err();
    assert_eq!(refused.detail, "approval replaced");
    f.assert_prior();
    f.assert_no_owned_staging();
    let checks = std::cell::Cell::new(0);
    let refused = bundle::install_gated(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &f.state,
        &|| guard.check(),
        (&current, &|| {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                Ok(())
            } else {
                Err("approval changed while staging".into())
            }
        }),
    )
    .unwrap_err();
    assert_eq!(checks.get(), 2);
    assert_eq!(refused.detail, "approval changed while staging");
    f.assert_prior();
    f.assert_no_owned_staging();
    let installed = bundle::install_gated(
        &f.source,
        N1,
        &manifest,
        &f.targets,
        &f.state,
        &|| guard.check(),
        (&current, &|| Ok(())),
    )
    .unwrap();
    assert!(installed.iter().all(|r| r.outcome == Outcome::Installed));
    for ((_, p), sha) in f.targets.iter().zip(&f.next) {
        assert!(installed_checksum_matches(p, sha));
    }
}

// --- ownership handed in by an in-app update (backup, swap and receipt share one lock lifetime)

fn all_paths(f: &Fixture) -> Vec<PathBuf> {
    f.targets.iter().map(|(_, p)| p.clone()).collect()
}

/// Locks for the whole target set plus what the caller measured under them.
fn owned_for(f: &Fixture) -> (Option<bundle::TargetLocks>, Vec<(String, String)>) {
    let locks = bundle::lock_for_restore(&all_paths(f)).unwrap();
    let originals = f
        .targets
        .iter()
        .map(|(tool, path)| (tool.to_string(), locks.sha256_of(path).unwrap()))
        .collect();
    (Some(locks), originals)
}

fn standalone_refused(f: &Fixture) {
    for (tool, path) in &f.targets {
        assert!(
            UpdateLock::acquire(path).is_err(),
            "{tool}: a foreign updater took a target that the update still owns"
        );
    }
}

fn standalone_free(f: &Fixture) {
    for (tool, path) in &f.targets {
        assert!(
            UpdateLock::acquire(path).is_ok(),
            "{tool}: the update did not release its lock"
        );
    }
}

fn owned_install(
    f: &Fixture,
    manifest: &Manifest,
    gate: &dyn Fn() -> Result<()>,
    locks: &mut Option<bundle::TargetLocks>,
    originals: &[(String, String)],
    hook: &mut dyn FnMut(bundle::Phase, &'static str, &Path) -> Result<()>,
) -> std::result::Result<Vec<bundle::Installed>, bundle::Failure> {
    bundle::install_with_hook_owned(
        &f.source,
        N1,
        manifest,
        &f.targets,
        &f.state,
        gate,
        &mut bundle::Owned { locks, originals },
        hook,
    )
}

#[test]
fn owned_locks_are_held_through_the_swap_and_the_receipt_and_come_back() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let (mut locks, originals) = owned_for(&f);
    standalone_refused(&f);
    let targets = f.targets.clone();
    let mut during = |phase, _tool, _: &Path| {
        if phase == bundle::Phase::AfterBackup {
            for (tool, path) in &targets {
                assert!(
                    UpdateLock::acquire(path).is_err(),
                    "{tool}: a foreign updater got in during the swap"
                );
            }
        }
        Ok(())
    };
    let installed = owned_install(
        &f,
        &manifest,
        &|| guard.check(),
        &mut locks,
        &originals,
        &mut during,
    )
    .unwrap();
    assert!(installed.iter().all(|r| r.outcome == Outcome::Installed));
    // Handed back, still the same pinned set, still exclusive: the receipt can
    // be read from the disk under them.
    let held = locks
        .as_ref()
        .expect("the locks come back after an install");
    held.verify().unwrap();
    standalone_refused(&f);
    for (((_, path), sha), r) in f.targets.iter().zip(&f.next).zip(&installed) {
        assert_eq!(&held.sha256_of(path).unwrap(), sha);
        assert_eq!(
            &r.original_sha256,
            &f.prior[f.next.iter().position(|n| n == sha).unwrap()]
        );
    }
    drop(locks);
    standalone_free(&f);
}

#[test]
fn an_owned_set_that_is_not_exactly_the_target_set_is_refused_and_stays_with_the_caller() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    let mut noop = |_, _, _: &Path| Ok(());
    let refused = |locks: &mut Option<bundle::TargetLocks>,
                   originals: &[(String, String)],
                   noop: &mut dyn FnMut(bundle::Phase, &'static str, &Path) -> Result<()>,
                   all_held: bool| {
        let err =
            owned_install(&f, &manifest, &|| guard.check(), locks, originals, noop).unwrap_err();
        assert_eq!(err.kind, bundle::FailureKind::Refused, "{}", err.detail);
        f.assert_prior();
        f.assert_no_owned_staging();
        assert!(
            locks.is_some(),
            "a refusal leaves the locks with the caller"
        );
        // A set that misses a target still holds what it holds, no more.
        if all_held {
            standalone_refused(&f);
        }
    };
    // Missing one target.
    let (_, full) = owned_for(&f);
    let mut missing = Some(bundle::lock_for_restore(&all_paths(&f)[..2]).unwrap());
    refused(&mut missing, &full, &mut noop, false);
    drop(missing);
    standalone_free(&f);
    // One target too many.
    let extra = f.state.join("extra-tool");
    fs::write(&extra, b"not a target").unwrap();
    let mut paths = all_paths(&f);
    paths.push(extra);
    let mut surplus = Some(bundle::lock_for_restore(&paths).unwrap());
    refused(&mut surplus, &full, &mut noop, true);
    drop(surplus);
    standalone_free(&f);
    // Bytes that are not the bytes the caller backed up.
    let (mut locks, mut originals) = owned_for(&f);
    originals[1].1 = "0".repeat(64);
    refused(&mut locks, &originals, &mut noop, true);
    // A tool listed twice (and one missing) is no one-to-one list either.
    originals = full.clone();
    originals[2].0 = "ted".into();
    refused(&mut locks, &originals, &mut noop, true);
    // A list that is too short.
    refused(&mut locks, &full[..2], &mut noop, true);
    drop(locks);
    standalone_free(&f);
}

#[test]
fn owned_locks_return_after_a_rollback_an_all_current_noop_and_an_early_refusal() {
    let f = Fixture::build();
    let manifest = fetch_manifest(&f.source, N1).unwrap();
    let guard = crate::terminal_host::UpdateGuard::acquire(&f.state).unwrap();
    // Refused by the gate before anything is adopted.
    let (mut locks, originals) = owned_for(&f);
    let mut noop = |_, _, _: &Path| Ok(());
    let err = owned_install(
        &f,
        &manifest,
        &|| Err("fixture desktop open".into()),
        &mut locks,
        &originals,
        &mut noop,
    )
    .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::Refused);
    assert!(locks.is_some());
    standalone_refused(&f);
    f.assert_prior();
    // Rolled back after the first replacement: every target is the original
    // again and the locks are still the caller's.
    let mut fail = |phase, tool, _: &Path| {
        if phase == bundle::Phase::AfterBackup && tool == "radar" {
            Err("synthetic stage publication failure".into())
        } else {
            Ok(())
        }
    };
    let err = owned_install(
        &f,
        &manifest,
        &|| guard.check(),
        &mut locks,
        &originals,
        &mut fail,
    )
    .unwrap_err();
    assert_eq!(err.kind, bundle::FailureKind::RolledBack);
    f.assert_prior();
    let held = locks
        .as_ref()
        .expect("the locks come back after a rollback");
    held.verify().unwrap();
    for ((_, path), sha) in f.targets.iter().zip(&f.prior) {
        assert_eq!(&held.sha256_of(path).unwrap(), sha);
    }
    standalone_refused(&f);
    drop(locks);
    standalone_free(&f);
    // Everything already current: nothing is swapped and the locks still come back.
    approved_install(&f.source, N1, &manifest, &f.targets, &f.state, &|| {
        guard.check()
    })
    .unwrap();
    let (mut locks, originals) = owned_for(&f);
    let same = owned_install(
        &f,
        &manifest,
        &|| guard.check(),
        &mut locks,
        &originals,
        &mut noop,
    )
    .unwrap();
    assert!(same.iter().all(|r| r.outcome == Outcome::AlreadyCurrent));
    assert!(locks.is_some());
    standalone_refused(&f);
    drop(locks);
    standalone_free(&f);
}

#[test]
fn the_lock_set_is_matched_by_resolved_identity_not_by_spelling() {
    let f = Fixture::build();
    let (locks, _) = owned_for(&f);
    let locks = locks.unwrap();
    let paths = all_paths(&f);
    locks.covers_exactly(&paths).unwrap();
    // An alias of one target (same canonical parent and leaf) must not consume
    // the same held lock twice while another stays unused.
    let parent = paths[0].parent().unwrap();
    fs::create_dir_all(parent.join("sub")).unwrap();
    let alias = parent
        .join("sub")
        .join("..")
        .join(paths[0].file_name().unwrap());
    let mut aliased = paths.clone();
    aliased[1] = alias;
    assert!(locks.covers_exactly(&aliased).is_err());
    // The same path twice, with a third missing, is refused too.
    let mut twice = paths.clone();
    twice[2] = paths[0].clone();
    assert!(locks.covers_exactly(&twice).is_err());
    // A directory in a target's place is unknown, a missing file is missing.
    assert!(matches!(
        locks.leaf_state(&paths[0]).unwrap(),
        bundle::Leaf::Regular(_)
    ));
}
