//! Pencere arayüzlerinin (Tauri, GPUI) ortak komutları. Düz, eşzamanlı işlevlerdir; bloklayanlar
//! (git, build) arayüzce arka planda çağrılır.

use crate::config::{self, err, Config, Source, State, LIVE_PROFILE};
use crate::git;
use crate::runner::{Line, Runner};
use crate::scan;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

type Result<T> = std::result::Result<T, String>;

fn text(e: io::Error) -> String {
    e.to_string()
}

pub fn snapshot(runner: &Runner) -> Result<Value> {
    let state = State::load().map_err(text)?;
    let (config, error) = match Config::load() {
        Ok(config) => (Some(config), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let services: Vec<Value> = config
        .iter()
        .flat_map(|c| &c.services)
        .map(|(id, s)| {
            json!({
                "name": id,
                "port": s.port,
                "jar": s.run.is_none(),
            })
        })
        .collect();
    let mut profiles: BTreeMap<&String, BTreeMap<String, Source>> = state
        .profiles
        .iter()
        .map(|(name, saved)| {
            let members = config.as_ref().map(|c| state.members(c, name));
            (name, members.unwrap_or_else(|| saved.clone()))
        })
        .collect();
    if let Some(config) = &config {
        for name in config.worktree.legacy.keys() {
            profiles
                .entry(name)
                .or_insert_with(|| state.members(config, name));
        }
    }
    Ok(json!({
        "error": error,
        "services": services,
        "live": state.live,
        "profiles": profiles,
        "groups": state.groups,
        "hidden": state.hidden,
        "status": runner.statuses(),
    }))
}

pub fn source_preview(profile: String, service: String) -> Result<crate::runner::SourceIdentity> {
    blocking(move || {
        let config = Config::load()?;
        let state = State::load_readonly()?;
        Ok(crate::runner::preview_source_identity(
            &config, &state, &profile, &service,
        ))
    })
}

pub fn lines(runner: &Runner, after: u64) -> Vec<Line> {
    runner.lines_after(after)
}

pub fn start(runner: &Arc<Runner>, profile: String, service: String) -> Result<()> {
    start_selected(runner, profile, service, None)
}

/// The classic desktop can pin a branch it has already verified and shown.
/// A changed binding or source fails the existing runner preflight before
/// activation, replacement of a running service, or scheduling a build.
pub fn start_selected(
    runner: &Arc<Runner>,
    profile: String,
    service: String,
    expect: Option<String>,
) -> Result<()> {
    let runner = runner.clone();
    blocking(move || {
        runner.start_expect(Config::load()?, &State::load()?, &profile, &service, expect)
    })
}

/// Servisin portunu tutan yabancı süreçleri kapatıp servisi yeniden başlatır.
pub fn free_port_and_start(runner: &Arc<Runner>, profile: String, service: String) -> Result<()> {
    let runner = runner.clone();
    blocking(move || {
        let config = Config::load()?;
        let state = State::load()?;
        Runner::preflight_start(&config, &state, &profile, &service, None)?;
        let port = config.service(&service)?.port;
        crate::ports::free(port);
        runner.start(config, &state, &profile, &service)
    })
}

/// `free_port_and_start`'ın onaylı sürümü: yalnız `expected` (pid, ad, başlangıç zamanı) süreçleri hâlâ portu tutuyorsa
/// onları kapatır ve servisi başlatır.
pub fn free_confirmed_and_start(
    runner: &Arc<Runner>,
    profile: String,
    service: String,
    approved_port: u64,
    expected: Vec<crate::ports::Owner>,
) -> Result<()> {
    let runner = runner.clone();
    blocking(move || {
        let config = Config::load()?;
        let state = State::load()?;
        Runner::preflight_start(&config, &state, &profile, &service, None)?;
        let port = config.service(&service)?.port;
        if u64::from(port) != approved_port {
            return Err(err(format!(
                "{service} servisinin portu onaydan sonra değişti ({approved_port} → {port}); yeniden onaylayın."
            )));
        }
        crate::ports::free_exact(port, &expected).map_err(err)?;
        runner.start(config, &state, &profile, &service)
    })
}

pub fn stop(runner: &Arc<Runner>, service: String) {
    runner.stop(&service);
}

/// Çağıran arka plan iş parçacığında çalıştırır; arayüz bunu donmayacak şekilde çağırmalıdır.
fn blocking<T>(work: impl FnOnce() -> io::Result<T>) -> Result<T> {
    work().map_err(text)
}

/// Arayüzden gelen ad pist.toml'da tanımlı bir servis veya kütüphane olmalı.
fn known(config: &Config, id: &str) -> io::Result<()> {
    if config.services.contains_key(id) || config.libs.contains_key(id) {
        Ok(())
    } else {
        Err(err(format!("'{id}' pist.toml içinde yok")))
    }
}

pub fn versions(service: String) -> Result<Vec<String>> {
    blocking(move || {
        let config = Config::load()?;
        known(&config, &service)?;
        git::versions(&config.repo(&service), &config.versions)
    })
}

/// Profil adı bir Jira anahtarıysa task özeti (radar üzerinden, önbellekli).
pub fn jira_issue(key: String) -> Result<Value> {
    blocking(move || crate::jira::issue(&key))
}

/// Tüm repolarda `git fetch --tags`; başarısız olanları döner.
pub fn fetch() -> Result<Vec<String>> {
    blocking(|| {
        let config = Config::load()?;
        let repos: BTreeSet<PathBuf> = config
            .services
            .keys()
            .chain(config.libs.keys())
            .map(|id| config.repo(id))
            .collect();
        Ok(repos
            .iter()
            .filter_map(|repo| git::fetch(repo).err().map(|e| e.to_string()))
            .collect())
    })
}

/// Profildeki feature servisleri ve kütüphaneler için worktree: bulunduysa klasörü ve
/// açık branch'i, bulunamadıysa beklenen klasör.
pub fn worktrees(profile: String) -> Result<BTreeMap<String, Value>> {
    blocking(move || {
        let profile = config::name(&profile).map_err(err)?;
        let config = Config::load()?;
        let state = State::load()?;
        let members = state.members(&config, &profile);
        // İşareti kaldırılmış olsa da worktree'si olan bilinsin: yeniden işaretlenince feature olur.
        let services = config.services.keys().filter(|id| {
            members.get(*id) == Some(&Source::Feature) || config.worktree(&profile, id).is_dir()
        });
        let mut out = BTreeMap::new();
        for id in services.chain(config.libs.keys()) {
            let tree = match git::feature_dir(&config, &profile, id, &config.repo(id)) {
                Ok(Some(dir)) => json!({
                    "found": true,
                    "branch": git::current_branch(&dir),
                    "dir": dir.display().to_string(),
                }),
                Ok(None) => json!({
                    "found": false,
                    "dir": config.worktree(&profile, id).display().to_string(),
                }),
                Err(e) => json!({
                    "found": false,
                    "blocked": e.to_string(),
                    "adoption_available": git::is_unbound_error(&e),
                    "dir": config.worktree(&profile, id).display().to_string(),
                }),
            };
            out.insert(id.clone(), tree);
        }
        Ok(out)
    })
}

/// Profil için servisin worktree'sini açar (adında profil geçen branch varsa onu).
/// Seçili ve kayıtsız servis için yerel önizleme; genel tarama yapmaz.
pub fn inspect_worktree_adoption(profile: String, service: String) -> Result<Value> {
    blocking(move || {
        let config = Config::load()?;
        let profile = config::name(&profile).map_err(err)?;
        known(&config, &service)?;
        Ok(json!(git::selected_unbound(&config, &profile, &service)?))
    })
}

/// Yalnız açıkça gözden geçirilen yerel branch'i kaydeder; hiçbir süreç başlatmaz.
pub fn adopt_selected_worktree(
    profile: String,
    service: String,
    branch: String,
    path: String,
    repository: Option<String>,
) -> Result<Value> {
    blocking(move || {
        let config = Config::load()?;
        let profile = config::name(&profile).map_err(err)?;
        known(&config, &service)?;
        Ok(json!(git::adopt_unbound_checked(
            &config,
            &profile,
            &service,
            &branch,
            Some((std::path::Path::new(&path), repository.as_deref())),
        )?))
    })
}

pub fn prepare_worktree(profile: String, service: String) -> Result<Value> {
    blocking(move || {
        let profile = config::name(&profile).map_err(err)?;
        let config = Config::load()?;
        known(&config, &service)?;
        Ok(json!(git::prepare(&config, &profile, &service)?))
    })
}

/// Ayar metnine, repo klasöründe bulunan ama henüz yazılmamış servisleri ekler.
pub fn scan_repos(content: String) -> Result<String> {
    blocking(move || {
        let added = scan::scan(&Config::parse(&content)?)?;
        Ok(if added.is_empty() {
            String::new()
        } else {
            format!("{}\n{added}", content.trim_end())
        })
    })
}

pub fn set_live(service: String, version: String) -> Result<()> {
    Config::load()
        .and_then(|c| c.service(&service).map(drop))
        .map_err(text)?;
    let mut state = State::load().map_err(text)?;
    if version.is_empty() {
        state.live.remove(&service);
    } else if git::is_ref(&version) {
        state.live.insert(service, version);
    } else {
        return Err("geçersiz sürüm adı".to_string());
    }
    crate::live::save(&state.live).map_err(text)
}

pub fn save_profile(name: String, services: BTreeMap<String, Source>) -> Result<()> {
    let name = config::name(&name)?;
    let mut state = State::load().map_err(text)?;
    let services = services
        .into_iter()
        .map(|(id, source)| {
            // Canlı profilde feature kaynağı olmaz.
            let source = if name == LIVE_PROFILE {
                Source::Live
            } else {
                source
            };
            (id, source)
        })
        .collect();
    state.profiles.insert(name, services);
    state.save().map_err(text)
}

pub fn delete_profile(name: String) -> Result<()> {
    let mut state = State::load().map_err(text)?;
    state.profiles.remove(&name);
    state.save().map_err(text)
}

pub fn save_layout(
    groups: BTreeMap<String, BTreeSet<String>>,
    hidden: BTreeSet<String>,
) -> Result<()> {
    if groups.keys().any(|name| name.trim().is_empty()) {
        return Err("grup adı boş olamaz".to_string());
    }
    let mut state = State::load().map_err(text)?;
    state.groups = groups;
    state.hidden = hidden;
    state.save().map_err(text)
}

/// Arayüz yol veremez: yalnız pist.toml ("") veya bir jar servisinin vmoptions dosyası.
fn settings_path(target: &str) -> io::Result<PathBuf> {
    if target.is_empty() {
        Ok(config::home()?.join("pist.toml"))
    } else {
        let config = Config::load()?;
        if config.service(target)?.run.is_some() {
            return Err(err("Bu servis JVM ile çalışmıyor"));
        }
        config.vmoptions_path(target)
    }
}

#[derive(serde::Serialize)]
pub struct SettingsDocument {
    pub path: String,
    pub content: String,
    pub exists: bool,
    pub revision: String,
}

/// Revision includes the actual resolved path and the file's presence/content.
/// Do not accept a path from the UI or overwrite an externally changed file.
fn read_document(path: &std::path::Path, fallback: &str) -> Result<SettingsDocument> {
    use sha2::{Digest, Sha256};
    let (content, exists) = match fs::read_to_string(path) {
        Ok(content) => (content, true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (fallback.to_owned(), false),
        Err(e) => return Err(format!("{} okunamadı: {e}", path.display())),
    };
    let mut hash = Sha256::new();
    let display = path.to_string_lossy().into_owned();
    hash.update(display.as_bytes());
    hash.update([0, u8::from(exists)]);
    hash.update(content.as_bytes());
    Ok(SettingsDocument {
        path: display,
        content,
        exists,
        revision: format!("{:x}", hash.finalize()),
    })
}

fn settings_fallback(target: &str) -> &'static str {
    if target.is_empty() {
        config::TEMPLATE
    } else {
        ""
    }
}

pub fn read_settings(target: String) -> Result<SettingsDocument> {
    let path = settings_path(&target).map_err(text)?;
    read_document(&path, settings_fallback(&target))
}

/// Form görünümü için dosyadaki değerler.
pub fn settings_values(content: String) -> Result<Value> {
    crate::form::values(&content).map_err(text)
}

/// Formdaki değerleri dosya metnine işler (yorumlar korunur).
pub fn settings_apply(content: String, values: Value) -> Result<String> {
    crate::form::apply(&content, &values).map_err(text)
}

// Keep the temporary settings copy private and never overwrite another file
// just because its extension happens to be .tmp. The UI can only save a
// resolved, configured settings path; no caller-provided destination.
fn write_settings(path: &std::path::Path, content: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or_else(|| err("Ayar klasörü bulunamadı"))?;
    fs::create_dir_all(parent)?;
    let (temp, mut file) = loop {
        let temp = parent.join(format!(
            ".pist-settings-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let prepared = file.write_all(content).and_then(|()| file.sync_all());
    drop(file);
    let result = prepared.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn save_document(
    path: &std::path::Path,
    fallback: &str,
    revision: &str,
    content: &str,
) -> Result<SettingsDocument> {
    let before = read_document(path, fallback)?;
    if before.revision != revision {
        return Err("Dosya veya yolu dışarıda değişti. Yeniden yükleyip düzenleyin; değişiklikler yazılmadı.".into());
    }
    if !before.exists || before.content != content {
        write_settings(path, content.as_bytes())
            .map_err(|e| format!("{} yazılamadı: {e}", path.display()))?;
    }
    read_document(path, fallback)
}

pub fn save_settings(
    target: String,
    content: String,
    revision: String,
) -> Result<SettingsDocument> {
    if target.is_empty() {
        Config::parse(&content).map_err(text)?;
    }
    let path = settings_path(&target).map_err(text)?;
    save_document(&path, settings_fallback(&target), &revision, &content)
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn vmoptions_document_preserves_text_and_guards_external_changes() {
        let root = std::env::temp_dir().join(format!("pist-settings-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("app.vmoptions");
        let neighbor = root.join("app.tmp");
        fs::write(&neighbor, "do not overwrite").unwrap();
        let _ = fs::remove_file(&path);
        let missing = read_document(&path, "").unwrap();
        assert!(!missing.exists);
        assert_eq!(missing.path, path.to_string_lossy());
        let contents = "# JVM\r\n-Xmx1g\r\n-Dp=\"a b\"\r\n@unknown";
        let saved = save_document(&path, "", &missing.revision, contents).unwrap();
        assert!(saved.exists);
        assert_eq!(saved.content, contents);
        assert_eq!(fs::read(&path).unwrap(), contents.as_bytes());
        assert_eq!(fs::read_to_string(neighbor).unwrap(), "do not overwrite");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let other_path = root.join("other.vmoptions");
        assert!(save_document(&other_path, "", &saved.revision, "anything").is_err());
        fs::write(&path, "# external edit").unwrap();
        assert!(save_document(&path, "", &saved.revision, contents).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "# external edit");
        fs::remove_dir_all(root).unwrap();
    }
}
