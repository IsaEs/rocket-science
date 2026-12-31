//! Servis kataloğu (pist.toml, elle yazılır) ve uygulamanın kaydettiği durum (state.json).

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const LIVE_PROFILE: &str = "canli";

pub const TEMPLATE: &str = r#"# 1. workspace ve repos yollarını yaz (Windows'ta da / kullan).
# 2. "Repoları tara" düğmesine bas; servisler aşağıya eklenir.
# 3. Portları kontrol edip Kaydet.
workspace = "C:/work"          # feature worktree'leri <workspace>/.worktrees altında aranır
repos = "C:/work/repos"        # ana klonlarının durduğu klasör (Repoları tara buraya bakar)
# java = "C:/jdk-25/bin/java.exe"
# Tüm ayarların açıklaması: repodaki docs/AYARLAR.md

# [versions]                   # "Canlı sürümler" listesi (seçimler ~/.live-versions.toml'a yazılır)
# prefix = "release/*"         # yalnız bununla başlayan tag ve branch'ler
# sort = "newest"              # "newest" (yeniden eskiye) veya "oldest"

# [worktree]                   # "Worktree aç" / pist worktree
# base = "origin/develop"      # yeni branch nereden açılır (varsayılan origin/HEAD)
# branch = "feature/{profile}" # yeni branch adı; adında profil geçen branch varsa o kullanılır

# [services.shopping]
# port = 8081
# build = "mvn -q -DskipTests package"
# jar_dir = "target"
# java = "C:/jdk-25/bin/java.exe"      # build de bu JDK ile yapılır
# env = { SPRING_PROFILES_ACTIVE = "test" }

# [services.frontend]                  # jar olmayan servis
# port = 5173
# run = "npm.cmd run dev -- --port {port} --strictPort"
# build = "npm.cmd ci"                 # node_modules yoksa bir kez çalışır

# [update]                           # yeni sürüm pencere açılınca arka planda kurulur
# auto = true
# repo = "sahip/repo"                  # varsayılan: bu sürümü yayınlayan repo
# proxy = "http://proxy:8080"

# [libs.integration]                   # worktree'si olan profilde servislerden önce build edilir
# build = "mvn -q -DskipTests install"
"#;

pub fn err(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// Profil, servis ve sürüm adları klasör adı olur; yol ayracına izin verilmez.
pub fn name(value: &str) -> Result<String, String> {
    let ok = !value.is_empty()
        && !value.starts_with(['.', '-'])
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    ok.then(|| value.to_string())
        .ok_or_else(|| format!("'{value}': yalnız harf, rakam, - _ . kullanılabilir"))
}

fn check(value: &str) -> io::Result<()> {
    name(value).map(drop).map_err(err)
}

fn user_home() -> io::Result<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .ok_or_else(|| err("ev klasörü bulunamadı"))
}

pub fn home() -> io::Result<PathBuf> {
    match std::env::var_os("PIST_HOME") {
        Some(path) => Ok(PathBuf::from(path)),
        None => Ok(user_home()?.join(".pist")),
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub workspace: PathBuf,
    pub repos: Option<PathBuf>,
    // Eski sürümün ayarları: dosya açılmaya devam etsin diye okunup yok sayılır.
    #[allow(dead_code)]
    nexus: Option<IgnoredAny>,
    #[allow(dead_code)]
    nexus_insecure_http: Option<IgnoredAny>,
    pub maven_repo: Option<PathBuf>,
    pub java: Option<String>,
    #[serde(default)]
    pub services: BTreeMap<String, Service>,
    #[serde(default)]
    pub libs: BTreeMap<String, Lib>,
    #[serde(default)]
    pub versions: Versions,
    #[serde(default)]
    pub worktree: Worktree,
    #[serde(default)]
    pub update: Update,
    #[serde(default)]
    pub ted: TedLink,
}

/// Haber verilecek yerel ted (kapalı gelir).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TedLink {
    /// ted'in durum klasöründeki `daemon.url` dosyası. Ayarlıysa bir servis beklenmedik
    /// kapandığında ted'e `pist.service_crashed` tetiği gönderilir.
    pub url_file: Option<PathBuf>,
}

/// Kendini güncelleme (`pist update` ve pencere açılışındaki otomatik kontrol).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Update {
    /// Pencere açılınca yeni sürümü arka planda kurar (bir sonraki açılışta geçerli).
    pub auto: bool,
    /// Yayın kaynağı, `sahip/repo`. Varsayılan: bu sürümü yayınlayan repo.
    pub repo: Option<String>,
    /// GitHub ya da aynı yol düzenini kullanan bir ayna. Varsayılan `https://github.com`.
    pub base: Option<String>,
    /// curl için proxy, ör. `http://proxy:8080`.
    pub proxy: Option<String>,
}

impl Default for Update {
    fn default() -> Self {
        Update {
            auto: true,
            repo: None,
            base: None,
            proxy: None,
        }
    }
}

/// `pist worktree` yeni branch'i nereden ve hangi adla açar.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worktree {
    /// Yeni branch'in çıkacağı yer (ör. `origin/develop`). Varsayılan `origin/HEAD`.
    pub base: Option<String>,
    /// Yeni branch'in adı; `{profile}` profil adıyla değişir. Varsayılan `feature/{profile}`.
    pub branch: Option<String>,
    /// Explicitly authorized legacy worktree per exact profile and service.
    #[serde(default)]
    pub legacy: BTreeMap<String, BTreeMap<String, LegacyWorktree>>,
}

/// A local, manually selected existing registered worktree. No discovery fallback.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyWorktree {
    pub path: PathBuf,
    pub branch: String,
}

/// "Canlı sürümler" listesinde ne görüneceği.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Versions {
    /// Yalnız adı bununla başlayan tag ve branch'ler (`release/*`).
    pub prefix: Option<String>,
    #[serde(default)]
    pub sort: Sort,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub port: u16,
    #[allow(dead_code)]
    artifact: Option<IgnoredAny>,
    #[allow(dead_code)]
    tag: Option<IgnoredAny>,
    pub repo: Option<PathBuf>,
    pub java: Option<String>,
    pub vmoptions: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub build: Option<String>,
    pub jar_dir: Option<PathBuf>,
    pub run: Option<String>,
    /// Bu reponun worktree base'i; `[worktree] base`'i ezer.
    pub base: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lib {
    pub repo: Option<PathBuf>,
    pub build: Option<String>,
    pub base: Option<String>,
}

impl Config {
    pub fn parse(text: &str) -> io::Result<Config> {
        let config: Config = toml::from_str(text).map_err(|e| err(format!("pist.toml: {e}")))?;
        let mut ports = BTreeSet::new();
        for (id, service) in &config.services {
            check(id)?;
            if service.port == 0 || !ports.insert(service.port) {
                return Err(err(format!(
                    "{id}: port {} geçersiz veya kullanılmış",
                    service.port
                )));
            }
        }
        for id in config.libs.keys() {
            check(id)?;
        }
        for (profile, services) in &config.worktree.legacy {
            check(profile)?;
            if profile == LIVE_PROFILE {
                return Err(err("legacy worktree canlı profile bağlanamaz"));
            }
            for (id, legacy) in services {
                check(id)?;
                if !config.services.contains_key(id) && !config.libs.contains_key(id) {
                    return Err(err(format!(
                        "legacy {profile}/{id}: bilinmeyen servis/kütüphane"
                    )));
                }
                if !legacy.path.is_absolute()
                    || !crate::git::is_ref(&legacy.branch)
                    || legacy.branch.starts_with("refs/")
                    || legacy.branch.ends_with('.')
                    || legacy.branch.split('/').any(|part| {
                        part.is_empty() || part.starts_with('.') || part.ends_with(".lock")
                    })
                {
                    return Err(err(format!(
                        "legacy {profile}/{id}: mutlak yol ve tam branch adı gerekli"
                    )));
                }
            }
        }
        Ok(config)
    }

    pub fn load() -> io::Result<Config> {
        let path = home()?.join("pist.toml");
        let text = fs::read_to_string(&path).map_err(|e| {
            err(if e.kind() == io::ErrorKind::NotFound {
                "Henüz ayar yok: Ayarlar'ı açıp doldur ve Kaydet'e bas.".to_string()
            } else {
                format!("{} okunamadı: {e}", path.display())
            })
        })?;
        Config::parse(&text)
    }

    pub fn service(&self, id: &str) -> io::Result<&Service> {
        self.services
            .get(id)
            .ok_or_else(|| err(format!("'{id}' pist.toml içinde yok")))
    }

    pub fn repos_dir(&self) -> PathBuf {
        match &self.repos {
            Some(path) => self.workspace.join(path),
            None => self.workspace.join("repos"),
        }
    }

    /// Servisin veya kütüphanenin ana klonu.
    pub fn repo(&self, id: &str) -> PathBuf {
        let own = self.services.get(id).and_then(|s| s.repo.as_ref());
        let own = own.or_else(|| self.libs.get(id).and_then(|l| l.repo.as_ref()));
        match own {
            Some(path) => self.workspace.join(path),
            None => self.repos_dir().join(id),
        }
    }

    /// Servisin veya kütüphanenin worktree base'i (ayarda yoksa None).
    pub fn base(&self, id: &str) -> Option<&str> {
        let own = self.services.get(id).and_then(|s| s.base.as_deref());
        let own = own.or_else(|| self.libs.get(id).and_then(|l| l.base.as_deref()));
        own.or(self.worktree.base.as_deref())
    }

    /// Profil için açılacak branch adı.
    pub fn branch(&self, profile: &str) -> String {
        self.worktree
            .branch
            .as_deref()
            .unwrap_or("feature/{profile}")
            .replace("{profile}", profile)
    }

    pub fn legacy_tree(&self, profile: &str, id: &str) -> Option<&LegacyWorktree> {
        self.worktree.legacy.get(profile)?.get(id)
    }

    pub fn worktree(&self, profile: &str, id: &str) -> PathBuf {
        self.workspace.join(".worktrees").join(profile).join(id)
    }

    pub fn maven_repo(&self) -> io::Result<PathBuf> {
        match &self.maven_repo {
            Some(path) => Ok(path.clone()),
            None => Ok(user_home()?.join(".m2").join("repository")),
        }
    }

    /// Servisin VM options dosyası; ayarda yoksa ~/.pist/vm/<servis>.vmoptions.
    pub fn vmoptions_path(&self, id: &str) -> io::Result<PathBuf> {
        Ok(match &self.service(id)?.vmoptions {
            Some(path) => home()?.join(path),
            None => home()?.join("vm").join(format!("{id}.vmoptions")),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Live,
    Feature,
    /// Feature profilinde işareti kaldırılmış: worktree'si olsa da otomatik seçilmez.
    Off,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct State {
    /// Canlı kabul edilen sürümler. Ortak dosyada (`live.rs`) durur; state.json'daki
    /// eski kayıtlar yalnız ilk açılışta oraya taşınmak için okunur.
    #[serde(default, skip_serializing)]
    pub live: BTreeMap<String, String>,
    /// Profil -> içindeki servisler ve kaynakları.
    #[serde(default)]
    pub profiles: BTreeMap<String, BTreeMap<String, Source>>,
    /// Grup adı -> servisler: Canlı listesinde birlikte gösterilir ve başlatılır.
    #[serde(default)]
    pub groups: BTreeMap<String, BTreeSet<String>>,
    /// Listede gösterilmeyen (kullanılmayan) servisler.
    #[serde(default)]
    pub hidden: BTreeSet<String>,
}

impl State {
    pub fn load() -> io::Result<State> {
        Self::load_inner(true)
    }

    /// Source previews never migrate or write settings, even when legacy live
    /// entries exist and the shared file has not been initialized.
    pub(crate) fn load_readonly() -> io::Result<State> {
        Self::load_inner(false)
    }

    fn load_inner(migrate: bool) -> io::Result<State> {
        match fs::read(home()?.join("state.json")) {
            // Bozuk dosyanın üzerine yazmamak için hata döner.
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| err(format!("state.json: {e}")))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(e),
        }
        .and_then(|state| state.with_shared_live(migrate))
    }

    /// Canlı sürümleri ortak dosyadan alır; dosya yoksa eski kayıtları oraya taşır.
    fn with_shared_live(mut self, migrate: bool) -> io::Result<State> {
        match crate::live::load()? {
            Some(shared) => self.live = shared,
            None if migrate && !self.live.is_empty() => crate::live::save(&self.live)?,
            None => {}
        }
        Ok(self)
    }

    /// Profilin servisleri: kaydedilenler ve `.worktrees/<profil>/<servis>` klasörü
    /// olanlar (kayıt yoksa feature sayılır).
    pub fn members(&self, config: &Config, profile: &str) -> BTreeMap<String, Source> {
        let mut members = self.profiles.get(profile).cloned().unwrap_or_default();
        if profile != LIVE_PROFILE {
            for id in config.services.keys() {
                if config.worktree(profile, id).is_dir()
                    || config.legacy_tree(profile, id).is_some()
                {
                    members.entry(id.clone()).or_insert(Source::Feature);
                }
            }
        }
        members
    }

    pub fn save(&self) -> io::Result<()> {
        write_atomic(
            &home()?.join("state.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
}

pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, content)?;
    fs::rename(temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_folders_join_the_profile_unless_unchecked() {
        let root = std::env::temp_dir().join(format!("pist-members-{}", std::process::id()));
        for id in ["a", "b"] {
            fs::create_dir_all(root.join(".worktrees/P-1").join(id)).unwrap();
        }
        let config = Config::parse(&format!(
            "workspace='{}'\n[services.a]\nport=1\n[services.b]\nport=2\n[services.c]\nport=3",
            root.display()
        ))
        .unwrap();
        let mut state = State::default();
        state
            .profiles
            .insert("P-1".into(), [("b".to_string(), Source::Off)].into());
        let members = state.members(&config, "P-1");
        assert_eq!(members.get("a"), Some(&Source::Feature));
        assert_eq!(members.get("b"), Some(&Source::Off));
        assert_eq!(members.get("c"), None);
        assert!(state.members(&config, LIVE_PROFILE).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn old_state_without_groups_still_loads() {
        let state: State = serde_json::from_str(r#"{"live":{"a":"v1"}}"#).unwrap();
        assert!(state.groups.is_empty() && state.hidden.is_empty());
    }

    #[test]
    fn template_parses_and_bad_values_are_rejected() {
        Config::parse(TEMPLATE).unwrap();
        // Belgedeki örnek gerçekten okunabilmeli.
        let docs = include_str!("../docs/AYARLAR.md").replace("\r\n", "\n");
        let example = docs.split("```toml\n").nth(1).unwrap();
        Config::parse(example.split("```").next().unwrap()).unwrap();
        // Eski ayar dosyaları açılmaya devam eder.
        Config::parse("workspace='w'\nnexus='x'\n[services.a]\nport=1\nartifact='g:a'").unwrap();
        for bad in [
            "workspace='w'\n[services.a]\nport=1\n[services.b]\nport=1",
            "workspace='w'\n[services.\"../x\"]\nport=1",
            "workspace='w'\n[services.a]\nport=1\nprot=2",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }
}
