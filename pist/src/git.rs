//! Yerel repo işlemleri: sürüm (tag/branch) listesi, canlı kopyası ve mevcut worktree'ler.
//! Kullanıcının reposuna yazan tek işlem `fetch`.

use crate::config::{err, Config, Sort, Versions};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(repo: &Path, args: &[&OsStr]) -> io::Result<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        // Pencereden çalışırken şifre sorusu cevapsız kalıp asılı durmasın.
        .env("GIT_TERMINAL_PROMPT", "0");
    crate::runner::hide_window(&mut command);
    let output = command
        .output()
        .map_err(|e| err(format!("git çalıştırılamadı: {e}")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(err(format!(
            "git ({}): {}",
            repo.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

macro_rules! git {
    ($repo:expr, $($arg:expr),+) => {
        run($repo, &[$(AsRef::<OsStr>::as_ref($arg)),+])
    };
}

/// Git'e argüman olarak verilebilecek bir tag/branch adı mı?
pub fn is_ref(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['-', '/', '.'])
        && !value.contains("..")
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./".contains(c))
}

/// Çalıştırılabilecek sürümler, zamana göre. `prefix` yoksa tag'ler ve ana branch'ler.
pub fn versions(repo: &Path, rules: &Versions) -> io::Result<Vec<String>> {
    let sort = match rules.sort {
        Sort::Newest => "--sort=-creatordate",
        Sort::Oldest => "--sort=creatordate",
    };
    let refs = git!(
        repo,
        "for-each-ref",
        sort,
        "--format=%(refname)",
        "refs/tags",
        "refs/heads",
        "refs/remotes/origin"
    )?;
    let prefix = rules.prefix.as_deref().map(|p| p.trim_end_matches('*'));
    let wanted = |name: &str, branch: bool| match prefix {
        Some(prefix) => name.starts_with(prefix),
        None => {
            !branch || matches!(name, "main" | "master" | "develop") || name.starts_with("release")
        }
    };
    let remote: BTreeSet<&str> = refs
        .lines()
        .filter_map(|r| r.strip_prefix("refs/remotes/origin/"))
        .collect();
    let found = refs.lines().filter_map(|full| {
        if let Some(tag) = full.strip_prefix("refs/tags/") {
            wanted(tag, false).then(|| tag.to_string())
        } else if let Some(branch) = full.strip_prefix("refs/heads/") {
            // origin'deki karşılığı varsa o gösterilir: yerel kopya eski kalmış olabilir.
            (wanted(branch, true) && !remote.contains(branch)).then(|| branch.to_string())
        } else {
            let branch = full.strip_prefix("refs/remotes/origin/")?;
            (branch != "HEAD" && wanted(branch, true)).then(|| format!("origin/{branch}"))
        }
    });
    Ok(found.filter(|r| is_ref(r)).collect())
}

pub fn commit(repo: &Path, reference: &str) -> io::Result<String> {
    if !is_ref(reference) {
        return Err(err(format!("geçersiz sürüm adı: {reference}")));
    }
    let spec = format!("{reference}^{{commit}}");
    git!(repo, "rev-parse", "--verify", &spec)
        .map(|out| out.trim().to_string())
        .map_err(|_| err(format!("'{reference}' bu repoda yok: {}", repo.display())))
}

pub fn fetch(repo: &Path) -> io::Result<()> {
    git!(repo, "fetch", "--tags", "--quiet").map(drop)
}

/// Canlı sürümü build etmek için ayrı bir klon açar; nesneler repodan paylaşılır ve
/// kullanıcının worktree listesine bir şey eklenmez.
pub fn clone_at(repo: &Path, dir: &Path, commit: &str) -> io::Result<()> {
    // Yarıda kalan kopya hazır sayılmasın: yana klonla, bitince adını ver.
    let part = dir.with_extension("part");
    if part.exists() {
        std::fs::remove_dir_all(&part)?;
    }
    git!(
        repo,
        "clone",
        "--quiet",
        "--no-checkout",
        "--shared",
        ".",
        &part
    )?;
    git!(&part, "checkout", "--quiet", "--detach", commit)?;
    std::fs::rename(&part, dir)
}

/// (klasör, branch) listesi; branch'siz olanlar atlanır.
fn worktrees(repo: &Path) -> io::Result<Vec<(PathBuf, String)>> {
    let list = git!(repo, "worktree", "list", "--porcelain")?;
    let mut found = Vec::new();
    let mut path = None;
    for line in list.lines() {
        if let Some(value) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(value));
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            if let Some(path) = path.take() {
                found.push((path, branch.to_string()));
            }
        }
    }
    Ok(found)
}

pub fn current_branch(dir: &Path) -> Option<String> {
    let name = git!(dir, "rev-parse", "--abbrev-ref", "HEAD").ok()?;
    Some(name.trim().to_string())
}

/// "PROJ-12", "feature/PROJ-12-sepet" içinde geçer ama "feature/PROJ-123" içinde geçmez.
fn mentions(branch: &str, profile: &str) -> bool {
    let (branch, profile) = (branch.to_lowercase(), profile.to_lowercase());
    branch.match_indices(&profile).any(|(at, found)| {
        let before = branch[..at].chars().next_back();
        let after = branch[at + found.len()..].chars().next();
        ![before, after]
            .iter()
            .any(|c| c.is_some_and(char::is_alphanumeric))
    })
}

/// Profilin bu repo için worktree'si: önce `.worktrees/<profil>/<ad>`, yoksa adında
/// profil geçen tek worktree (elle başka yere açılmış olabilir).
pub fn feature_dir(
    config: &Config,
    profile: &str,
    id: &str,
    repo: &Path,
) -> io::Result<Option<PathBuf>> {
    let conventional = config.worktree(profile, id);
    if conventional.is_dir() {
        return Ok(Some(conventional));
    }
    if !repo.is_dir() {
        return Ok(None);
    }
    let mut matches: Vec<PathBuf> = worktrees(repo)?
        .into_iter()
        .filter(|(dir, branch)| mentions(branch, profile) && dir.is_dir())
        .map(|(dir, _)| dir)
        .collect();
    if matches.len() > 1 {
        return Err(err(format!(
            "'{profile}' için birden fazla worktree var: {matches:?}"
        )));
    }
    Ok(matches.pop())
}

/// `pist worktree` sonucu.
#[derive(Debug, serde::Serialize)]
pub struct Prepared {
    pub dir: PathBuf,
    pub branch: String,
    /// "found": zaten vardı, "existing": var olan branch açıldı, "new": yeni branch.
    pub how: &'static str,
    /// Worktree'nin HEAD commit'i.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Sessizce geçilen sorun (ör. fetch başarısız, yereldeki eski ref'ten açıldı).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn head(dir: &Path) -> Option<String> {
    git!(dir, "rev-parse", "HEAD")
        .ok()
        .map(|s| s.trim().to_string())
}

/// Profil için servisin (veya kütüphanenin) worktree'sini `.worktrees/<profil>/<ad>` altına
/// açar. Adında profil geçen bir branch varsa (yerelde veya origin'de) o kullanılır, yoksa
/// base'ten `[worktree] branch` adıyla yeni branch açılır. Zaten varsa dokunmaz.
pub fn prepare(config: &Config, profile: &str, id: &str) -> io::Result<Prepared> {
    let repo = config.repo(id);
    if let Some(dir) = feature_dir(config, profile, id, &repo)? {
        let branch = current_branch(&dir).unwrap_or_default();
        let commit = head(&dir);
        return Ok(Prepared {
            dir,
            branch,
            how: "found",
            commit,
            warning: None,
        });
    }
    if !repo.is_dir() {
        return Err(err(format!("repo yok: {}", repo.display())));
    }
    // Uzaktaki branch'ler ve güncel base için; ağ yoksa yereldekilerle devam edilir.
    let warning = git!(&repo, "fetch", "--quiet", "origin")
        .err()
        .map(|e| format!("fetch başarısız, yereldeki ref'lerle devam edildi (eski olabilir): {e}"));
    let dir = config.worktree(profile, id);
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let refs = git!(
        &repo,
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes/origin"
    )?;
    let mut local = BTreeSet::new();
    let mut names = BTreeSet::new();
    for full in refs.lines() {
        let (name, is_local) = match full.strip_prefix("refs/heads/") {
            Some(name) => (name, true),
            None => match full.strip_prefix("refs/remotes/origin/") {
                Some(name) => (name, false),
                None => continue,
            },
        };
        if name != "HEAD" && mentions(name, profile) && is_ref(name) {
            names.insert(name.to_string());
            if is_local {
                local.insert(name.to_string());
            }
        }
    }
    if names.len() > 1 {
        return Err(err(format!(
            "{id}: adında '{profile}' geçen birden fazla branch var: {names:?}; birini silin veya worktree'yi elle açın"
        )));
    }
    let (branch, how) = match names.pop_first() {
        Some(name) if local.contains(&name) => {
            git!(&repo, "worktree", "add", "--quiet", &dir, &name)?;
            (name, "existing")
        }
        Some(name) => {
            let remote = format!("origin/{name}");
            git!(&repo, "worktree", "add", "--quiet", "--track", "-b", &name, &dir, &remote)?;
            (name, "existing")
        }
        None => {
            let name = config.branch(profile);
            let base = match config.base(id) {
                Some(base) => base.to_string(),
                None => default_base(&repo),
            };
            for value in [&name, &base] {
                if !is_ref(value) {
                    return Err(err(format!("geçersiz branch adı: {value}")));
                }
            }
            git!(
                &repo,
                "worktree",
                "add",
                "--quiet",
                "--no-track",
                "-b",
                &name,
                &dir,
                &base
            )?;
            (name, "new")
        }
    };
    let commit = head(&dir);
    Ok(Prepared {
        dir,
        branch,
        how,
        commit,
        warning,
    })
}

/// Tam commit SHA'sı mı (40 veya 64 onaltılık hane)?
fn is_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// `prepare`'in katı hali: fallback yok. Başlangıç noktası tam SHA veya uzaktaki bir ref
/// (`origin/<ad>`, `<ad>` veya tag) olmalı; yerel branch'ler (eski olabilir), `origin/HEAD` ve
/// `HEAD` asla kullanılmaz. `fetch origin` başarısızsa, ref çözülemezse, branch zaten varsa
/// veya var olan worktree başlangıç noktasından türemiyorsa hata verir. Push yapmaz.
/// `branch` verilmezse `[worktree] branch` şablonu kullanılır.
pub fn prepare_strict(
    config: &Config,
    profile: &str,
    id: &str,
    from: &str,
    branch: Option<&str>,
) -> io::Result<Prepared> {
    let repo = config.repo(id);
    if !repo.is_dir() {
        return Err(err(format!("repo yok: {}", repo.display())));
    }
    if !is_sha(from) && !is_ref(from) {
        return Err(err(format!(
            "geçersiz başlangıç (tam SHA veya ref): {from}"
        )));
    }
    let name = branch.map_or_else(|| config.branch(profile), str::to_string);
    if !is_ref(&name) {
        return Err(err(format!("geçersiz branch adı: {name}")));
    }
    git!(&repo, "fetch", "--quiet", "--tags", "origin").map_err(|e| {
        err(format!(
            "{id}: katı mod, fetch başarısız (fallback yok): {e}"
        ))
    })?;
    let commit = resolve_start(&repo, from)
        .map_err(|e| err(format!("{id}: başlangıç '{from}' çözülemedi: {e}")))?;
    // Yalnız yerelde var olan (push edilmemiş) commit canlı sürüm sayılmaz.
    let on_origin = git!(
        &repo,
        "for-each-ref",
        "--contains",
        &commit,
        "--count=1",
        "--format=%(refname)",
        "refs/remotes/origin",
        "refs/tags"
    )?;
    if on_origin.trim().is_empty() {
        return Err(err(format!(
            "{id}: {commit} origin'den (branch/tag) erişilebilir değil; yalnız yerelde var"
        )));
    }

    let dir = config.worktree(profile, id);
    if dir.is_dir() {
        let current = head(&dir).ok_or_else(|| err(format!("{id}: mevcut worktree okunamadı")))?;
        let derived = git!(&dir, "merge-base", "--is-ancestor", &commit, &current).is_ok();
        if !derived {
            return Err(err(format!(
                "{id}: mevcut worktree ({}) '{from}' ({commit}) üzerinden türemiyor; silin veya elle düzeltin",
                dir.display()
            )));
        }
        let current_name = current_branch(&dir).unwrap_or_default();
        if branch.is_some() && current_name != name {
            return Err(err(format!(
                "{id}: mevcut worktree '{current_name}' branch'inde, istenen '{name}' değil; silin veya --branch'i kaldırın"
            )));
        }
        return Ok(Prepared {
            branch: current_name,
            dir,
            how: "found",
            commit: Some(current),
            warning: None,
        });
    }
    for existing in [
        format!("refs/heads/{name}"),
        format!("refs/remotes/origin/{name}"),
    ] {
        if git!(&repo, "rev-parse", "--verify", "--quiet", &existing).is_ok() {
            return Err(err(format!(
                "{id}: '{name}' branch'i zaten var ({existing}); katı mod yalnız yeni branch açar"
            )));
        }
    }
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    git!(
        &repo,
        "worktree",
        "add",
        "--quiet",
        "--no-track",
        "-b",
        &name,
        &dir,
        &commit
    )?;
    let opened = head(&dir);
    if opened.as_deref() != Some(commit.as_str()) {
        return Err(err(format!(
            "{id}: worktree {commit} yerine {opened:?} üzerinde açıldı"
        )));
    }
    Ok(Prepared {
        dir,
        branch: name,
        how: "new",
        commit: opened,
        warning: None,
    })
}

/// SHA ya da uzak ref'i commit'e çevirir; yerel branch'e düşmez.
fn resolve_start(repo: &Path, from: &str) -> io::Result<String> {
    let candidates: Vec<String> = if is_sha(from) {
        vec![from.to_string()]
    } else {
        let bare = from.strip_prefix("origin/").unwrap_or(from);
        vec![
            format!("refs/remotes/origin/{bare}"),
            format!("refs/tags/{from}"),
        ]
    };
    for candidate in candidates {
        let spec = format!("{candidate}^{{commit}}");
        if let Ok(out) = git!(repo, "rev-parse", "--verify", "--quiet", &spec) {
            return Ok(out.trim().to_string());
        }
    }
    Err(err("origin'de bu ada ref/tag yok (veya SHA repoda yok)"))
}

/// Base yazılmadıysa origin'in varsayılan branch'i, o da yoksa repodaki açık hal.
fn default_base(repo: &Path) -> String {
    let remote = git!(repo, "rev-parse", "--verify", "--quiet", "origin/HEAD");
    if remote.is_ok() {
        "origin/HEAD"
    } else {
        "HEAD"
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_numbers_do_not_match_longer_ones() {
        assert!(mentions("feature/PROJ-12-sepet", "proj-12"));
        assert!(mentions("PROJ-12", "PROJ-12"));
        assert!(!mentions("feature/PROJ-123", "PROJ-12"));
        assert!(!mentions("feature/XPROJ-12", "PROJ-12"));
    }

    #[test]
    fn filters_by_prefix_and_sorts_by_time() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let repo = std::env::temp_dir().join(format!("pist-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let at = |date: &str, args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .env("GIT_COMMITTER_DATE", date)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        let commit = ["commit", "-q", "--allow-empty", "-m", "x"];
        at("2026-01-01T00:00:00Z", &["init", "-q", "-b", "main"]);
        at("2026-01-01T00:00:00Z", &commit);
        // Adı büyük ama eski olan sürüm: sıralama ada göre olsaydı başa geçerdi.
        at("2026-01-01T00:00:00Z", &["branch", "release/9"]);
        at("2026-02-01T00:00:00Z", &commit);
        at("2026-02-01T00:00:00Z", &["branch", "release/10"]);
        at("2026-02-01T00:00:00Z", &["tag", "v1"]);
        at(
            "2026-02-01T00:00:00Z",
            &["update-ref", "refs/remotes/origin/release/10", "HEAD"],
        );

        let mut rules = Versions {
            prefix: Some("release/*".into()),
            sort: Sort::Newest,
        };
        assert_eq!(
            versions(&repo, &rules).unwrap(),
            ["origin/release/10", "release/9"]
        );
        rules.sort = Sort::Oldest;
        assert_eq!(
            versions(&repo, &rules).unwrap(),
            ["release/9", "origin/release/10"]
        );
        let all = versions(&repo, &Versions::default()).unwrap();
        assert!(all.contains(&"v1".to_string()) && all.contains(&"main".to_string()));
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn prepares_new_or_existing_branches() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pist-prepare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let origin = root.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&origin, &["init", "-q", "-b", "develop"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&origin, &["branch", "feature/PROJ-2-cart"]);
        let repos = root.join("work/repos");
        std::fs::create_dir_all(&repos).unwrap();
        git(&repos, &["clone", "-q", origin.to_str().unwrap(), "shop"]);
        let config = Config::parse(&format!(
            "workspace = '{}'\n[services.shop]\nport = 1\n",
            root.join("work").display()
        ))
        .unwrap();

        let made = prepare(&config, "PROJ-1", "shop").unwrap();
        assert_eq!((made.branch.as_str(), made.how), ("feature/PROJ-1", "new"));
        assert_eq!(made.dir, config.worktree("PROJ-1", "shop"));
        assert!(made.dir.join(".git").exists());
        let again = prepare(&config, "PROJ-1", "shop").unwrap();
        assert_eq!(again.how, "found");

        // Bitbucket'ta açılmış branch kullanılır, yenisi açılmaz.
        let remote = prepare(&config, "PROJ-2", "shop").unwrap();
        assert_eq!(
            (remote.branch.as_str(), remote.how),
            ("feature/PROJ-2-cart", "existing")
        );
        let upstream = Command::new("git")
            .arg("-C")
            .arg(&remote.dir)
            .args(["rev-parse", "--abbrev-ref", "@{u}"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&upstream.stdout).trim(),
            "origin/feature/PROJ-2-cart"
        );

        let named = Config::parse(&format!(
            "workspace = '{}'\n[worktree]\nbranch = 'bugfix/{{profile}}'\nbase = 'origin/develop'\n[services.shop]\nport = 1\n",
            root.join("work").display()
        ))
        .unwrap();
        assert_eq!(
            prepare(&named, "PROJ-3", "shop").unwrap().branch,
            "bugfix/PROJ-3"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn strict_mode_has_no_fallback() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("pist-strict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let origin = root.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let git = |dir: &Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&origin, &["init", "-q", "-b", "develop"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "live"]);
        git(&origin, &["branch", "release/live"]);
        let live = git(&origin, &["rev-parse", "HEAD"]);
        let repos = root.join("work/repos");
        std::fs::create_dir_all(&repos).unwrap();
        git(&repos, &["clone", "-q", origin.to_str().unwrap(), "shop"]);
        let clone = repos.join("shop");
        // Origin ilerler: clone'daki yerel develop ve origin/HEAD artık eski.
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "newer"]);
        let newer = git(&origin, &["rev-parse", "HEAD"]);
        let config = Config::parse(&format!(
            "workspace = '{}'\n[services.shop]\nport = 1\n",
            root.join("work").display()
        ))
        .unwrap();

        // Ref'ten: fetch yapılır, worktree tam o commit'te açılır; push yok.
        let made = prepare_strict(&config, "PROJ-1", "shop", "origin/release/live", None).unwrap();
        assert_eq!((made.branch.as_str(), made.how), ("feature/PROJ-1", "new"));
        assert_eq!(made.commit.as_deref(), Some(live.as_str()));
        assert!(git(
            &clone,
            &["ls-remote", "--heads", "origin", "feature/PROJ-1"]
        )
        .is_empty());
        // Aynı başlangıç: mevcut worktree korunur.
        let again = prepare_strict(&config, "PROJ-1", "shop", &live, None).unwrap();
        assert_eq!(again.how, "found");
        // İstenen branch adı mevcut worktree'ninkinden farklıysa hata.
        let other =
            prepare_strict(&config, "PROJ-1", "shop", &live, Some("hotfix/baska")).unwrap_err();
        assert!(other.to_string().contains("istenen"), "{other}");
        // Mevcut worktree başlangıçtan türemiyorsa hata.
        let wrong = prepare_strict(&config, "PROJ-1", "shop", &newer, None).unwrap_err();
        assert!(wrong.to_string().contains("türemiyor"), "{wrong}");

        // Tam SHA + özel branch adı.
        let by_sha =
            prepare_strict(&config, "PROJ-2", "shop", &newer, Some("hotfix/PROJ-2")).unwrap();
        assert_eq!(by_sha.commit.as_deref(), Some(newer.as_str()));
        assert_eq!(by_sha.branch, "hotfix/PROJ-2");

        // Yalnız yerelde olan SHA: origin'den erişilemez, reddedilir.
        git(&clone, &["commit", "-q", "--allow-empty", "-m", "local"]);
        let local_only = git(&clone, &["rev-parse", "HEAD"]);
        let rejected = prepare_strict(&config, "PROJ-5", "shop", &local_only, None).unwrap_err();
        assert!(
            rejected.to_string().contains("erişilebilir değil"),
            "{rejected}"
        );
        git(&clone, &["reset", "-q", "--hard", &live]);

        // Yerel branch / çözülemeyen ref / geçersiz ad: fallback yok, hata.
        git(&clone, &["branch", "only-local"]);
        for bad in ["only-local", "origin/yok", "develop-yok", "--x"] {
            assert!(
                prepare_strict(&config, "PROJ-3", "shop", bad, None).is_err(),
                "{bad}"
            );
        }
        assert!(prepare_strict(&config, "PROJ-3", "shop", &"0".repeat(40), None).is_err());
        // Var olan branch adı reddedilir.
        let taken =
            prepare_strict(&config, "PROJ-3", "shop", &live, Some("release/live")).unwrap_err();
        assert!(taken.to_string().contains("zaten var"), "{taken}");
        // Başarısız denemeler worktree bırakmaz.
        assert!(!config.worktree("PROJ-3", "shop").exists());

        // Fetch başarısızsa (origin kaybolur) katı mod hata verir; eski mod uyarıyla sürer.
        git(
            &clone,
            &[
                "remote",
                "set-url",
                "origin",
                root.join("yok").to_str().unwrap(),
            ],
        );
        let offline =
            prepare_strict(&config, "PROJ-4", "shop", "origin/release/live", None).unwrap_err();
        assert!(offline.to_string().contains("fetch başarısız"), "{offline}");
        let legacy = prepare(&config, "PROJ-4", "shop").unwrap();
        assert!(legacy.warning.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_option_like_refs() {
        assert!(is_ref("origin/release-1.2"));
        for bad in ["-x", "--upload-pack=x", "a..b", "a b", ""] {
            assert!(!is_ref(bad), "{bad}");
        }
    }
}
