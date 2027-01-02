//! Gerçek bir git reposu ve Java ile: tag'den canlı, worktree'den feature, durdurma.
//! JDK veya git yoksa atlanır.

use crate::config::{self, Config, Source, State};
use crate::git;
use crate::runner::{Phase, Runner};
use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const JAVA: &str = r#"
import com.sun.net.httpserver.HttpServer;
import java.net.InetSocketAddress;
public class Main {
  public static void main(String[] args) throws Exception {
    var port = Integer.parseInt(System.getProperty("server.port"));
    HttpServer.create(new InetSocketAddress("127.0.0.1", port), 0).start();
    System.out.println("2026-12-13T10:00:00Z  INFO 1 --- [main] a.Main : LABEL " + System.getProperty("flag"));
    System.out.println("2026-12-13T10:00:01Z ERROR 1 --- [main] a.Main : boom");
    System.out.println("com.acme.LABELException: broken");
    System.out.println("\tat com.acme.A.b(A.java:1)");
  }
}
"#;

// Same text for sh and cmd: javac creates the -d directory itself.
const BUILD: &str = "javac -d target/classes Main.java && \
    jar --create --file target/app.jar --main-class Main -C target/classes .";

// A command that outlives the test's stop request, for sh and cmd alike.
#[cfg(windows)]
const SLOW_BUILD: &str = "ping -n 31 127.0.0.1 > nul";
#[cfg(not(windows))]
const SLOW_BUILD: &str = "sleep 30";

fn git_in(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(["-c", "core.hooksPath=pist-no-hooks"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn commit(dir: &Path, label: &str) {
    fs::write(dir.join("Main.java"), JAVA.replace("LABEL", label)).unwrap();
    git_in(dir, &["add", "Main.java"]);
    git_in(dir, &["commit", "-qm", label]);
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn output(runner: &Arc<Runner>) -> String {
    runner
        .lines_after(0)
        .into_iter()
        .map(|l| format!("{} {} {}\n", l.service, l.level, l.text))
        .collect()
}

fn wait_for(runner: &Arc<Runner>, wanted: Phase) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = runner.statuses()["app"].clone();
        if status.state == wanted {
            return;
        }
        assert!(
            (wanted == Phase::Failed || status.state != Phase::Failed) && Instant::now() < deadline,
            "{wanted:?} beklenirken {:?}: {}\n{}",
            status.state,
            status.detail,
            output(runner)
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn wait_output(runner: &Arc<Runner>, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !output(runner).contains(text) {
        assert!(
            Instant::now() < deadline,
            "'{text}' yok:\n{}",
            output(runner)
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn wait_closed(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(Instant::now() < deadline, "süreç kapanmadı");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn tag_is_live_and_worktree_is_feature() {
    let _env_lock = ENV_LOCK.lock().unwrap();
    let missing = |program: &str| Command::new(program).arg("--version").output().is_err();
    if missing("javac") || missing("git") {
        // CI images ship both; a silent skip there would hide a broken setup.
        assert!(
            std::env::var_os("CI").is_none(),
            "CI'da JDK ve git bulunmalı"
        );
        eprintln!("JDK veya git yok, atlandı");
        return;
    }
    let root = std::env::temp_dir().join(format!("pist-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repo = root.join("work/repos/app");
    fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join(".gitignore"), "target/\n").unwrap();
    git_in(&repo, &["add", ".gitignore"]);
    commit(&repo, "Live");
    git_in(&repo, &["tag", "v1"]);
    commit(&repo, "Unreleased");

    // Bu test dosyasında PIST_HOME'a dokunan tek test budur.
    std::env::set_var("PIST_HOME", root.join("home"));
    std::env::set_var("LIVE_VERSIONS_FILE", root.join("home/live.toml"));
    let port = free_port();
    let shopping_port = free_port();
    assert_ne!(port, shopping_port);
    let shopping_repo = root.join("work/repos/shopping");
    fs::create_dir_all(&shopping_repo).unwrap();
    git_in(&shopping_repo, &["init", "-q", "-b", "main"]);
    fs::write(shopping_repo.join(".gitignore"), "target/\n").unwrap();
    git_in(&shopping_repo, &["add", ".gitignore"]);
    commit(&shopping_repo, "ShoppingLive");
    git_in(&shopping_repo, &["tag", "v1"]);
    let config_text = format!(
        "workspace = '{}'\n[services.app]\nport = {port}\nbuild = '{BUILD}'\n[services.shopping]\nport = {shopping_port}\nbuild = '{BUILD}'\n",
        root.join("work").display(),
    );
    let config = Config::parse(&config_text).unwrap();
    config::write_atomic(
        &config::home().unwrap().join("vm/app.vmoptions"),
        b"# yorum\n-Dflag=from-vmoptions\n",
    )
    .unwrap();
    let mut listed = git::versions(&repo, &config.versions).unwrap();
    listed.sort();
    assert_eq!(listed, ["main", "v1"]);

    let mut state = State::default();
    state.live.insert("app".into(), "v1".into());
    state.live.insert("shopping".into(), "v1".into());
    state
        .profiles
        .entry("PROJ-1".into())
        .or_default()
        .insert("app".into(), Source::Feature);
    let runner = Arc::new(Runner::default());
    let live = |runner: &Arc<Runner>| {
        runner
            .start(config.clone(), &state, config::LIVE_PROFILE, "app")
            .unwrap()
    };

    // Canlı, repodaki son commit'i değil tag'i çalıştırır.
    live(&runner);
    wait_for(&runner, Phase::Running);
    wait_output(&runner, "Live from-vmoptions");
    let selected_identity = runner.statuses()["app"].identity.clone();
    assert_eq!(selected_identity.kind, "selected");
    assert_eq!(selected_identity.reference.as_deref(), Some("v1"));
    assert_eq!(
        selected_identity.commit.as_deref(),
        Some(git::commit(&repo, "v1").unwrap().as_str())
    );
    assert_eq!(selected_identity.dirty, Some(false));
    // An invalid feature start must leave the exact existing live PID and
    // generation untouched. No log relabel, restart, kill or live fallback.
    let active = runner.process_identity("app").unwrap();
    let invalid = runner
        .start(config.clone(), &state, "PROJ-1", "app")
        .unwrap_err();
    assert!(invalid.to_string().contains("worktree yok"));
    let mut off = State::default();
    off.profiles
        .entry("PROJ-1".into())
        .or_default()
        .insert("app".into(), Source::Off);
    let rejected = runner
        .start(config.clone(), &off, "PROJ-1", "app")
        .unwrap_err();
    assert!(rejected.to_string().contains("kapalı"));
    assert_eq!(runner.process_identity("app"), Some(active));
    assert_eq!(runner.statuses()["app"].profile, config::LIVE_PROFILE);
    assert_eq!(runner.statuses()["app"].log_profile, config::LIVE_PROFILE);
    assert_eq!(runner.statuses()["app"].identity, selected_identity);
    assert!(crate::runner::port_open(port));
    // The shared CLI/MCP control entry point must preflight a whole batch
    // before its first existing service can be replaced.
    fs::write(config::home().unwrap().join("pist.toml"), &config_text).unwrap();
    let mut batch = State::default();
    batch.profiles.entry("BATCH-1".into()).or_default().extend([
        ("app".into(), Source::Live),
        ("shopping".into(), Source::Feature),
    ]);
    batch.save().unwrap();
    let result = crate::control::apply(
        &runner,
        &serde_json::json!({"op":"start","profile":"BATCH-1","services":["app","shopping"]}),
    );
    assert!(result.unwrap_err().to_string().contains("worktree yok"));
    assert_eq!(runner.process_identity("app"), Some(active));
    assert!(crate::runner::port_open(port));
    runner.stop("app");
    wait_closed(port);

    // İkinci kez build edilmez.
    live(&runner);
    wait_for(&runner, Phase::Running);
    wait_output(&runner, "v1: hazır jar");
    assert_eq!(runner.statuses()["app"].identity.kind, "unknown");
    assert_eq!(runner.statuses()["app"].identity.commit, None);
    assert_eq!(output(&runner).matches("> javac").count(), 1);

    // Sürüm seçilmemişse ana klon diskte nasılsa öyle çalışır.
    runner.stop("app");
    wait_closed(port);
    fs::write(repo.join("Main.java"), JAVA.replace("LABEL", "Uncommitted")).unwrap();
    runner
        .start(
            config.clone(),
            &State::default(),
            config::LIVE_PROFILE,
            "app",
        )
        .unwrap();
    wait_output(&runner, "Uncommitted from-vmoptions");
    wait_for(&runner, Phase::Running);
    let local_identity = runner.statuses()["app"].identity.clone();
    assert_eq!(local_identity.kind, "local");
    assert_eq!(local_identity.dirty, Some(true));
    assert_eq!(
        local_identity.commit.as_deref(),
        Some(git::commit(&repo, "main").unwrap().as_str())
    );
    runner.stop("app");
    wait_closed(port);

    assert!(runner
        .start(config.clone(), &state, "PROJ-1", "app")
        .unwrap_err()
        .to_string()
        .contains("worktree yok"));

    // Canlı build kullanıcının reposuna worktree eklemez.
    let trees = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["worktree", "list"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&trees.stdout).lines().count(), 1);

    // Alışılmış yerin dışında açılmış worktree branch adından bulunur.
    let tree = root.join("elsewhere");
    let path = tree.to_str().unwrap();
    git_in(
        &repo,
        &["worktree", "add", "-b", "feature/PROJ-1-cart", path, "main"],
    );
    fs::write(tree.join("Main.java"), JAVA.replace("LABEL", "Feature")).unwrap();
    // An unbound manual worktree is not inferred from its branch name.
    assert!(git::feature_dir(&config, "PROJ-1", "app", &repo).is_err());
    let mut legacy_config = config.clone();
    legacy_config
        .worktree
        .legacy
        .entry("PROJ-1".into())
        .or_default()
        .insert(
            "app".into(),
            config::LegacyWorktree {
                path: tree.clone(),
                branch: "feature/PROJ-1-cart".into(),
            },
        );
    let found = git::feature_dir(&legacy_config, "PROJ-1", "app", &repo)
        .unwrap()
        .unwrap();
    assert_eq!(
        git::current_branch(&found).as_deref(),
        Some("feature/PROJ-1-cart")
    );

    let preview = crate::runner::preview_source_identity(&legacy_config, &state, "PROJ-1", "app");
    assert_eq!(preview.kind, "feature");
    assert_eq!(preview.branch.as_deref(), Some("feature/PROJ-1-cart"));
    assert_eq!(preview.dirty, Some(true));
    runner
        .start(legacy_config.clone(), &state, "PROJ-1", "app")
        .unwrap();
    wait_output(&runner, "Feature from-vmoptions");
    wait_for(&runner, Phase::Running);
    wait_output(&runner, "com.acme.FeatureException: broken");
    let feature_identity = runner.statuses()["app"].identity.clone();
    assert_eq!(feature_identity.kind, "feature");
    assert_eq!(
        feature_identity.branch.as_deref(),
        Some("feature/PROJ-1-cart")
    );
    assert_eq!(feature_identity.dirty, Some(true));
    assert_eq!(feature_identity.commit, local_identity.commit);
    assert_eq!(
        feature_identity.git_common_path_sha256,
        local_identity.git_common_path_sha256
    );
    assert_ne!(
        feature_identity.checkout_path_sha256,
        local_identity.checkout_path_sha256
    );
    // Local HEAD/worktree identity is frozen at launch; editing now does not rewrite it.
    commit(&tree, "EditedAfterLaunch");
    assert_ne!(
        feature_identity.commit.as_deref(),
        Some(git::commit(&tree, "feature/PROJ-1-cart").unwrap().as_str())
    );
    // Actual reproduction: leave the feature process running while starting a
    // second service from Canlı. Redirect its logs without relabeling/restarting it.
    runner
        .start(config.clone(), &state, config::LIVE_PROFILE, "shopping")
        .unwrap();
    wait_output(&runner, "ShoppingLive");
    let deadline = Instant::now() + Duration::from_secs(60);
    while runner.statuses()["shopping"].state != Phase::Running {
        assert!(runner.statuses()["shopping"].state != Phase::Failed && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(50));
    }
    let mixed = runner.statuses();
    assert_eq!(mixed["app"].state, Phase::Running);
    assert_eq!(mixed["app"].source, Source::Feature);
    assert_eq!(mixed["app"].profile, "PROJ-1");
    assert_eq!(mixed["app"].branch.as_deref(), Some("feature/PROJ-1-cart"));
    assert_eq!(mixed["app"].log_profile, config::LIVE_PROFILE);
    assert_eq!(mixed["app"].identity, feature_identity);
    assert_eq!(mixed["shopping"].source, Source::Live);
    assert_eq!(mixed["shopping"].version.as_deref(), Some("v1"));
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    runner.stop("shopping");
    wait_closed(shopping_port);
    runner.stop("app");
    wait_closed(port);
    assert_eq!(runner.statuses()["app"].state, Phase::Stopped);

    let logs = config::home().unwrap().join("logs/PROJ-1/app");
    let written: String = fs::read_dir(logs)
        .unwrap()
        .map(|f| fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    assert!(written.contains("FeatureException"));

    // Build sürerken durdurulursa servis sonradan açılmaz.
    let mut slow = legacy_config.clone();
    slow.services.get_mut("app").unwrap().build = Some(SLOW_BUILD.into());
    runner.start(slow, &state, "PROJ-1", "app").unwrap();
    wait_output(&runner, &format!("> {SLOW_BUILD}"));
    let started = Instant::now();
    runner.stop("app");
    runner.shutdown();
    assert!(started.elapsed() < Duration::from_secs(15));

    // Açık pencereye yerelden ulaşma (pist start/stop/status, pist mcp).
    crate::control::serve(runner.clone()).unwrap();
    let status = crate::control::send(&serde_json::json!({ "op": "status" }))
        .unwrap()
        .unwrap();
    assert_eq!(status["app"]["state"], "stopped");
    assert!(crate::control::send(&serde_json::json!({ "op": "nope" })).is_err());
    crate::control::forget();
    assert!(crate::control::send(&serde_json::json!({ "op": "status" }))
        .unwrap()
        .is_none());
    assert_eq!(runner.statuses()["app"].state, Phase::Stopped);

    // Portu başkası tutuyorsa anlaşılır hata.
    let _busy = TcpListener::bind(("127.0.0.1", port)).unwrap();
    live(&runner);
    wait_for(&runner, Phase::Failed);
    assert!(runner.statuses()["app"].detail.contains("portu dolu"));

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn managed_loss_and_explicit_legacy_actual_feature_runner() {
    let _env_lock = ENV_LOCK.lock().unwrap();
    let root = std::env::temp_dir().join(format!("pist-managed-guard-{}", std::process::id()));
    let origin = root.join("origin");
    let repos = root.join("work/repos");
    let repo = repos.join("app");
    fs::create_dir_all(&origin).unwrap();
    fs::create_dir_all(&repos).unwrap();
    git_in(&origin, &["init", "-q", "-b", "main"]);
    git_in(&origin, &["commit", "-qm", "base", "--allow-empty"]);
    let sha = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&origin)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    git_in(&repos, &["clone", "-q", origin.to_str().unwrap(), "app"]);
    std::env::set_var("PIST_HOME", root.join("home"));
    std::env::set_var("LIVE_VERSIONS_FILE", root.join("home/live.toml"));
    let text=format!("workspace = '{}'\n[services.app]\nport = {}\nbuild = 'git branch --show-current > build-proof'\nrun = 'git branch --show-current > run-proof; sleep 30'\n",root.join("work").display(),free_port());
    let config = Config::parse(&text).unwrap();
    let mut state = State::default();
    state
        .profiles
        .entry("STORY-1".into())
        .or_default()
        .insert("app".into(), Source::Feature);
    let spec = git::Strict {
        from: &sha,
        origin_url: origin.to_str().unwrap(),
        branch: Some("feature/CHILD-1"),
    };
    // The classic UI adapter must use precisely the same saved fixture
    // configuration/profile when checking the branch selected in the window.
    fs::create_dir_all(root.join("home")).unwrap();
    fs::write(root.join("home/pist.toml"), &text).unwrap();
    state.save().unwrap();
    let made = git::prepare_strict(&config, "STORY-1", "app", &spec).unwrap();
    let binding = made.dir.with_file_name(".branch-app");
    let common = repo.join(".git/pist-bindings/STORY-1--app");
    let runner = Arc::new(Runner::default());
    let run_and_assert = |config: &Config, dir: &Path, branch: &str, expect: Option<&str>| {
        if let Some(branch) = expect {
            crate::ui_api::start_selected(
                &runner,
                "STORY-1".into(),
                "app".into(),
                Some(branch.into()),
            )
            .unwrap();
        } else {
            runner
                .start(config.clone(), &state, "STORY-1", "app")
                .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while fs::read_to_string(dir.join("run-proof"))
            .unwrap_or_default()
            .trim()
            .is_empty()
        {
            assert!(
                Instant::now() < deadline,
                "run proof missing: {}",
                output(&runner)
            );
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(
            fs::read_to_string(dir.join("build-proof")).unwrap().trim(),
            branch
        );
        assert_eq!(
            fs::read_to_string(dir.join("run-proof")).unwrap().trim(),
            branch
        );
        if expect.is_some() {
            let deadline = Instant::now() + Duration::from_secs(5);
            let identity = loop {
                if let Some(identity) = runner.process_identity("app") {
                    break identity;
                }
                assert!(Instant::now() < deadline, "launched process not registered");
                thread::sleep(Duration::from_millis(20));
            };
            let failure = crate::ui_api::start_selected(
                &runner,
                "STORY-1".into(),
                "app".into(),
                Some("feature/STALE-CHILD".into()),
            )
            .unwrap_err();
            assert!(failure.contains("istenen"), "{failure}");
            assert_eq!(runner.process_identity("app"), Some(identity));
            assert_eq!(runner.statuses()["app"].branch.as_deref(), Some(branch));
        }
        runner.stop("app");
        thread::sleep(Duration::from_millis(500));
        fs::remove_file(dir.join("build-proof")).unwrap();
        fs::remove_file(dir.join("run-proof")).unwrap();
    };
    let blocked = |config: &Config, expect: Option<&str>| {
        assert!(runner
            .start_expect(
                config.clone(),
                &state,
                "STORY-1",
                "app",
                expect.map(str::to_string),
            )
            .is_err());
        assert!(!made.dir.join("build-proof").exists());
    };
    run_and_assert(
        &config,
        &made.dir,
        "feature/CHILD-1",
        Some("feature/CHILD-1"),
    );
    git_in(&made.dir, &["checkout", "-qb", "feature/OTHER"]);
    blocked(&config, None);
    fs::remove_file(&binding).unwrap();
    blocked(&config, None);
    fs::remove_file(&common).unwrap();
    for expect in [None, Some("feature/CHILD-1"), Some("feature/OTHER")] {
        blocked(&config, expect);
    }
    assert!(git::feature_dir(&config, "STORY-1", "app", &repo).is_err());
    assert!(git::prepare(&config, "STORY-1", "app").is_err());
    // Without modifying the working tree, the owner may adopt the exact correct branch.
    git_in(&made.dir, &["checkout", "-q", "feature/CHILD-1"]);
    fs::write(made.dir.join("dirty.txt"), "keep").unwrap();
    let adopted = git::prepare_strict(&config, "STORY-1", "app", &spec).unwrap();
    assert!(adopted.dirty);
    assert_eq!(adopted.commit, made.commit);
    assert_eq!(
        fs::read_to_string(made.dir.join("dirty.txt")).unwrap(),
        "keep"
    );
    run_and_assert(&config, &made.dir, "feature/CHILD-1", None);
    // Replace the registered path with an unrelated clone, then remove both records.
    let displaced = root.join("displaced");
    fs::rename(&made.dir, &displaced).unwrap();
    git_in(
        &root,
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            made.dir.to_str().unwrap(),
        ],
    );
    git_in(&made.dir, &["checkout", "-qb", "feature/UNRELATED"]);
    blocked(&config, None);
    fs::remove_file(&binding).unwrap();
    fs::remove_file(&common).unwrap();
    for expect in [None, Some("feature/UNRELATED")] {
        blocked(&config, expect);
    }
    // Explicit legacy opt-in still requires registered same-repo actual branch;
    // an unrelated clone cannot be authorized by declaring only its branch.
    let unrelated = Config::parse(&format!(
        "{text}\n[worktree.legacy.STORY-1.app]\npath = '{}'\nbranch = 'feature/UNRELATED'\n",
        made.dir.display()
    ))
    .unwrap();
    blocked(&unrelated, None);
    let legacy_dir = root.join("legacy");
    git_in(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feature/LEGACY",
            legacy_dir.to_str().unwrap(),
            "main",
        ],
    );
    // Existing conventional candidate means an explicit different path cannot shadow it.
    let legacy = Config::parse(&format!(
        "{text}\n[worktree.legacy.STORY-1.app]\npath = '{}'\nbranch = 'feature/LEGACY'\n",
        legacy_dir.display()
    ))
    .unwrap();
    blocked(&legacy, None);
    fs::rename(&made.dir, root.join("unrelated")).unwrap();
    let found = git::feature_dir(&legacy, "STORY-1", "app", &repo)
        .unwrap()
        .unwrap();
    assert_eq!(found, legacy_dir);
    run_and_assert(&legacy, &legacy_dir, "feature/LEGACY", None);
    assert!(
        git::feature_dir_expect(&legacy, "STORY-1", "app", &repo, Some("feature/OTHER")).is_err()
    );
    assert!(git::prepare_strict(&legacy, "STORY-1", "app", &spec).is_err());
    // Even an explicitly named main checkout isn't a separate feature worktree.
    let main_as_legacy = Config::parse(&format!(
        "{text}\n[worktree.legacy.STORY-1.app]\npath = '{}'\nbranch = 'main'\n",
        repo.display()
    ))
    .unwrap();
    assert!(git::feature_dir(&main_as_legacy, "STORY-1", "app", &repo).is_err());
    // JVM feature build resolves libraries through the same guard before
    // executing either library or service build. A missing library binding
    // must not permit a wrong dependency to modify the local Maven repository.
    git_in(&repos, &["clone", "-q", origin.to_str().unwrap(), "shared"]);
    let mut library_config = legacy.clone();
    library_config.services.get_mut("app").unwrap().run = None;
    library_config.services.get_mut("app").unwrap().build = Some("touch service-proof".into());
    library_config.libs.insert(
        "shared".into(),
        config::Lib {
            repo: None,
            build: Some("touch lib-proof".into()),
            base: None,
        },
    );
    let lib = library_config.worktree("STORY-1", "shared");
    fs::create_dir_all(lib.parent().unwrap()).unwrap();
    git_in(
        &repos.join("shared"),
        &[
            "worktree",
            "add",
            "-qb",
            "feature/OTHER-LIB",
            lib.to_str().unwrap(),
            "main",
        ],
    );
    assert!(git::feature_dir(&library_config, "STORY-1", "shared", &repos.join("shared")).is_err());
    let rejected = runner
        .start(library_config, &state, "STORY-1", "app")
        .unwrap_err();
    assert!(rejected.to_string().contains("branch kaydı yok"));
    assert!(!lib.join("lib-proof").exists());
    assert!(!legacy_dir.join("service-proof").exists());
    let _ = fs::remove_dir_all(&root);
}
