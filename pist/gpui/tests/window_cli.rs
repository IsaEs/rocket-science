//! Pencere (GPUI) açıkken CLI ve MCP, Tauri sürümüyle aynı çekirdekten çalışmalı. Gerçek bir pencere
//! açtığı için etkileşimli masaüstü gerekir: `cargo test --test window_cli -- --ignored`.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Window {
    child: Child,
    home: PathBuf,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn pist(home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("PIST_HOME", home)
        .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn synthetic_home(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("pist-gpui-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work/repos/shop")).unwrap();
    let ws = root.join("work").to_string_lossy().replace('\\', "/");
    std::fs::write(
        root.join("pist.toml"),
        format!(
            "workspace = '{ws}'\n[update]\nauto = false\n[services.shop]\nport = 18999\n\
             run = \"powershell -NoProfile -Command while($true){{Write-Output tick;Start-Sleep 1}}\"\n"
        ),
    )
    .unwrap();
    root
}

#[test]
fn version_matches_the_default_build() {
    let out = pist(&std::env::temp_dir(), &["--version"]);
    // CI sürüm gidiş-dönüş testi için RELEASE_TAG ile derler; o zaman "(etiket)" eklenir.
    let expected = match option_env!("RELEASE_TAG").filter(|t| !t.is_empty()) {
        Some(tag) => format!("pist {} ({tag})", env!("CARGO_PKG_VERSION")),
        None => format!("pist {}", env!("CARGO_PKG_VERSION")),
    };
    assert_eq!(text(&out).trim(), expected);
}

#[test]
fn binary_declares_its_interface() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_pist")).unwrap();
    let needle = b"PIST_UI_BACKEND=gpui";
    assert!(bytes.windows(needle.len()).any(|w| w == needle));
}

#[test]
#[cfg(not(feature = "beta"))]
fn release_uses_the_normal_home_and_leaves_update_open() {
    let user = synthetic_home("rel");
    let normal = user.join(".pist");
    std::fs::create_dir_all(&normal).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pist"))
            .env("USERPROFILE", &user)
            .env("HOME", &user)
            .env_remove("PIST_HOME")
            .env_remove("LIVE_VERSIONS_FILE")
            .args(args)
            .output()
            .unwrap()
    };
    // `update` beta engeli taşımaz (etiketsiz derlemede kaynak yoktur ama "kapalı" değildir).
    let upd = run(&["update", "--check"]);
    assert!(!text(&upd).contains("kapalı"), "{}", text(&upd));
    // Başka bir ev klasörü açılmaz; ayarlar normal .pist altında aranır.
    let _ = run(&["status"]);
    assert!(
        !user.join(".pist-gpui-beta").exists(),
        "sürüm derlemesi beta klasörü açmamalı"
    );
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_pist")).unwrap();
    let needle = b"PIST_CHANNEL=release";
    assert!(bytes.windows(needle.len()).any(|w| w == needle));
    let _ = std::fs::remove_dir_all(&user);
}

#[test]
#[cfg(feature = "beta")]
fn update_is_blocked_in_the_beta() {
    let home = synthetic_home("upd");
    let out = pist(&home, &["update", "--check"]);
    let _ = std::fs::remove_dir_all(&home);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("kapalı"), "{}", text(&out));
}

#[test]
#[cfg(feature = "beta")]
fn beta_refuses_the_normal_pist_paths() {
    let user = synthetic_home("real");
    let normal = user.join(".pist");
    std::fs::create_dir_all(&normal).unwrap();
    let run = |home: &Path, live: &Path| {
        Command::new(env!("CARGO_BIN_EXE_pist"))
            .env("USERPROFILE", &user)
            .env("HOME", &user)
            .env("PIST_HOME", home)
            .env("LIVE_VERSIONS_FILE", live)
            .arg("status")
            .output()
            .unwrap()
    };
    let beta = user.join("beta");
    let shared = user.join(".live-versions.toml");
    let a = run(&normal, &beta.join("live.toml"));
    assert!(
        !a.status.success() && text(&a).contains(".pist"),
        "{}",
        text(&a)
    );
    let b = run(&beta, &shared);
    assert!(
        !b.status.success() && text(&b).contains("canlı sürüm"),
        "{}",
        text(&b)
    );
    let _ = std::fs::remove_dir_all(&user);
}

#[cfg(feature = "beta")]
fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
#[cfg(feature = "beta")]
fn beta_writes_nothing_when_its_home_is_an_alias_of_the_real_one() {
    let user = synthetic_home("alias");
    let normal = user.join(".pist");
    std::fs::create_dir_all(&normal).unwrap();
    std::fs::write(normal.join("pist.toml"), "workspace = 'w'\n").unwrap();
    std::fs::write(user.join(".live-versions.toml"), "app = 'v1'\n").unwrap();
    // Gerçek bir takma ad: .pist-gpui-beta, normal .pist'e giden bir birleşme noktası.
    let link = user.join(".pist-gpui-beta");
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&normal)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", text(&made));
    let before = listing(&normal);
    let out = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("USERPROFILE", &user)
        .env("HOME", &user)
        .env_remove("PIST_HOME")
        .env_remove("LIVE_VERSIONS_FILE")
        .arg("status")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(listing(&normal), before, "gerçek .pist'e bir şey yazıldı");
    assert_eq!(
        std::fs::read_to_string(user.join(".live-versions.toml")).unwrap(),
        "app = 'v1'\n"
    );
    // Kaldırırken hedefi silmemek için önce bağlantının kendisi.
    let _ = std::fs::remove_dir(&link);
    let _ = std::fs::remove_dir_all(&user);
}

#[test]
#[cfg(feature = "beta")]
fn beta_stops_when_the_user_home_is_missing() {
    let out = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env_remove("USERPROFILE")
        .env_remove("HOME")
        .env_remove("PIST_HOME")
        .env_remove("LIVE_VERSIONS_FILE")
        .arg("status")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
}

#[test]
#[ignore = "needs an interactive desktop session"]
fn cli_and_mcp_work_while_the_window_is_open() {
    let home = synthetic_home("win");
    let child = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("PIST_HOME", &home)
        .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut window = Window {
        child,
        home: home.clone(),
    };

    let deadline = Instant::now() + Duration::from_secs(60);
    while !home.join("control.json").exists() {
        assert!(Instant::now() < deadline, "control.json never appeared");
        std::thread::sleep(Duration::from_millis(200));
    }

    let started = pist(&home, &["start", "canli", "shop"]);
    assert!(started.status.success(), "{}", text(&started));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = text(&pist(&home, &["status"]));
        if status.contains("shop") && !status.contains("stopped") {
            break;
        }
        assert!(Instant::now() < deadline, "service never started: {status}");
        std::thread::sleep(Duration::from_millis(300));
    }

    use std::io::Write;
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_pist"))
        .env("PIST_HOME", &home)
        .env("LIVE_VERSIONS_FILE", home.join("live.toml"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(
        mcp.stdin.as_mut().unwrap(),
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"t","version":"0"}}}}}}"#
    )
    .unwrap();
    writeln!(
        mcp.stdin.as_mut().unwrap(),
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#
    )
    .unwrap();
    // Gerçek bir araç çağrısı: `list`, açık pencereden (komut sunucusundan) çalışan servisleri getirir.
    writeln!(
        mcp.stdin.as_mut().unwrap(),
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"list","arguments":{{}}}}}}"#
    )
    .unwrap();
    drop(mcp.stdin.take());
    let out = mcp.wait_with_output().unwrap();
    let reply = String::from_utf8_lossy(&out.stdout);
    assert!(reply.contains("\"result\""));
    assert!(
        reply.contains("\"inputSchema\""),
        "tools/list gave no tools: {reply}"
    );
    let call = reply
        .lines()
        .find(|l| l.contains("\"id\":3"))
        .unwrap_or_else(|| panic!("no tools/call reply: {reply}"));
    assert!(
        call.contains("\"isError\":false"),
        "tools/call failed: {call}"
    );
    assert!(
        call.contains("shop"),
        "tools/call list did not see the running service: {call}"
    );

    let stopped = pist(&home, &["stop", "shop"]);
    assert!(stopped.status.success(), "{}", text(&stopped));

    // Temiz kapanış: pencereye kapat isteği (WM_CLOSE; /F yok) gönderilir, süreç kendi çıkmalı ve
    // komut sunucusu dosyasını silmeli.
    let closed = Command::new("taskkill")
        .args(["/PID", &window.child.id().to_string()])
        .output()
        .unwrap();
    assert!(closed.status.success(), "{}", text(&closed));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if window.child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "pencere kapat isteğinden sonra çıkmadı"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(
        !home.join("control.json").exists(),
        "kapanışta control.json silinmedi"
    );
}
