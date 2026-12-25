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
    commit(&shopping_repo, "ShoppingLive");
    git_in(&shopping_repo, &["tag", "v1"]);
    let config = Config::parse(&format!(
        "workspace = '{}'\n[services.app]\nport = {port}\nbuild = '{BUILD}'\n[services.shopping]\nport = {shopping_port}\nbuild = '{BUILD}'\n",
        root.join("work").display(),
    ))
    .unwrap();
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
    runner.stop("app");
    wait_closed(port);

    // İkinci kez build edilmez.
    live(&runner);
    wait_for(&runner, Phase::Running);
    wait_output(&runner, "v1: hazır jar");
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
    runner.stop("app");
    wait_closed(port);

    runner
        .start(config.clone(), &state, "PROJ-1", "app")
        .unwrap();
    wait_for(&runner, Phase::Failed);
    assert!(runner.statuses()["app"].detail.contains("worktree yok"));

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
    let found = git::feature_dir(&config, "PROJ-1", "app", &repo)
        .unwrap()
        .unwrap();
    assert_eq!(
        git::current_branch(&found).as_deref(),
        Some("feature/PROJ-1-cart")
    );

    runner
        .start(config.clone(), &state, "PROJ-1", "app")
        .unwrap();
    wait_output(&runner, "Feature from-vmoptions");
    wait_for(&runner, Phase::Running);
    wait_output(&runner, "com.acme.FeatureException: broken");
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
    let mut slow = config.clone();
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
