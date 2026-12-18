//! Masaüstü penceresi: arayüzün çağırdığı komutlar.

use crate::config::{self, err, Config, Source, State, LIVE_PROFILE};
use crate::control;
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
type Shared<'a> = tauri::State<'a, Arc<Runner>>;

fn text(e: io::Error) -> String {
    e.to_string()
}

#[tauri::command]
fn snapshot(runner: Shared) -> Result<Value> {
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
    let profiles: BTreeMap<&String, BTreeMap<String, Source>> = state
        .profiles
        .iter()
        .map(|(name, saved)| {
            let members = config.as_ref().map(|c| state.members(c, name));
            (name, members.unwrap_or_else(|| saved.clone()))
        })
        .collect();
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

#[tauri::command]
fn lines(runner: Shared, after: u64) -> Vec<Line> {
    runner.lines_after(after)
}

#[tauri::command]
fn start(runner: Shared, profile: String, service: String) -> Result<()> {
    let config = Config::load().map_err(text)?;
    let state = State::load().map_err(text)?;
    runner
        .inner()
        .start(config, &state, &profile, &service)
        .map_err(text)
}

/// Servisin portunu tutan yabancı süreçleri kapatıp servisi yeniden başlatır.
#[tauri::command(async)]
fn free_port_and_start(runner: Shared, profile: String, service: String) -> Result<()> {
    let config = Config::load().map_err(text)?;
    let port = config.service(&service).map_err(text)?.port;
    crate::ports::free(port);
    start(runner, profile, service)
}

#[tauri::command(async)]
fn stop(runner: Shared, service: String) {
    runner.inner().stop(&service);
}

/// git çağrıları pencereyi dondurmasın diye arka planda çalışır.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(text)
}

/// Arayüzden gelen ad pist.toml'da tanımlı bir servis veya kütüphane olmalı.
fn known(config: &Config, id: &str) -> io::Result<()> {
    if config.services.contains_key(id) || config.libs.contains_key(id) {
        Ok(())
    } else {
        Err(err(format!("'{id}' pist.toml içinde yok")))
    }
}

#[tauri::command]
async fn versions(service: String) -> Result<Vec<String>> {
    blocking(move || {
        let config = Config::load()?;
        known(&config, &service)?;
        git::versions(&config.repo(&service), &config.versions)
    })
    .await
}

/// Profil adı bir Jira anahtarıysa task özeti (radar üzerinden, önbellekli).
#[tauri::command]
async fn jira_issue(key: String) -> Result<Value> {
    blocking(move || crate::jira::issue(&key)).await
}

/// Tüm repolarda `git fetch --tags`; başarısız olanları döner.
#[tauri::command]
async fn fetch() -> Result<Vec<String>> {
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
    .await
}

/// Profildeki feature servisleri ve kütüphaneler için worktree: bulunduysa klasörü ve
/// açık branch'i, bulunamadıysa beklenen klasör.
#[tauri::command]
async fn worktrees(profile: String) -> Result<BTreeMap<String, Value>> {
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
            let dir = git::feature_dir(&config, &profile, id, &config.repo(id))?;
            let tree = match dir {
                Some(dir) => json!({
                    "found": true,
                    "branch": git::current_branch(&dir),
                    "dir": dir.display().to_string(),
                }),
                None => json!({
                    "found": false,
                    "dir": config.worktree(&profile, id).display().to_string(),
                }),
            };
            out.insert(id.clone(), tree);
        }
        Ok(out)
    })
    .await
}

/// Profil için servisin worktree'sini açar (adında profil geçen branch varsa onu).
#[tauri::command]
async fn prepare_worktree(profile: String, service: String) -> Result<Value> {
    blocking(move || {
        let profile = config::name(&profile).map_err(err)?;
        let config = Config::load()?;
        known(&config, &service)?;
        Ok(json!(git::prepare(&config, &profile, &service)?))
    })
    .await
}

/// Ayar metnine, repo klasöründe bulunan ama henüz yazılmamış servisleri ekler.
#[tauri::command]
async fn scan_repos(content: String) -> Result<String> {
    blocking(move || {
        let added = scan::scan(&Config::parse(&content)?)?;
        Ok(if added.is_empty() {
            String::new()
        } else {
            format!("{}\n{added}", content.trim_end())
        })
    })
    .await
}

#[tauri::command]
fn set_live(service: String, version: String) -> Result<()> {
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

#[tauri::command]
fn save_profile(name: String, services: BTreeMap<String, Source>) -> Result<()> {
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

#[tauri::command]
fn delete_profile(name: String) -> Result<()> {
    let mut state = State::load().map_err(text)?;
    state.profiles.remove(&name);
    state.save().map_err(text)
}

#[tauri::command]
fn save_layout(groups: BTreeMap<String, BTreeSet<String>>, hidden: BTreeSet<String>) -> Result<()> {
    if groups.keys().any(|name| name.trim().is_empty()) {
        return Err("grup adı boş olamaz".to_string());
    }
    let mut state = State::load().map_err(text)?;
    state.groups = groups;
    state.hidden = hidden;
    state.save().map_err(text)
}

/// Arayüz yol veremez: yalnız pist.toml ("") veya bir servisin vmoptions dosyası.
fn settings_path(target: &str) -> io::Result<PathBuf> {
    if target.is_empty() {
        Ok(config::home()?.join("pist.toml"))
    } else {
        Config::load()?.vmoptions_path(target)
    }
}

#[tauri::command]
fn read_settings(target: String) -> Result<String> {
    let path = settings_path(&target).map_err(text)?;
    match fs::read_to_string(&path) {
        Ok(content) => Ok(content),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(if target.is_empty() {
            config::TEMPLATE.to_string()
        } else {
            String::new()
        }),
        Err(e) => Err(format!("{} okunamadı: {e}", path.display())),
    }
}

/// Form görünümü için dosyadaki değerler.
#[tauri::command]
fn settings_values(content: String) -> Result<Value> {
    crate::form::values(&content).map_err(text)
}

/// Formdaki değerleri dosya metnine işler (yorumlar korunur).
#[tauri::command]
fn settings_apply(content: String, values: Value) -> Result<String> {
    crate::form::apply(&content, &values).map_err(text)
}

#[tauri::command]
fn save_settings(target: String, content: String) -> Result<()> {
    if target.is_empty() {
        Config::parse(&content).map_err(text)?;
    }
    let path = settings_path(&target).map_err(text)?;
    config::write_atomic(&path, content.as_bytes()).map_err(text)
}

pub fn run() -> io::Result<()> {
    let runner = Arc::new(Runner::default());
    let app = tauri::Builder::default()
        .manage(runner.clone())
        .invoke_handler(tauri::generate_handler![
            snapshot,
            lines,
            start,
            stop,
            free_port_and_start,
            versions,
            fetch,
            jira_issue,
            worktrees,
            prepare_worktree,
            scan_repos,
            set_live,
            save_profile,
            delete_profile,
            save_layout,
            read_settings,
            settings_values,
            settings_apply,
            save_settings
        ])
        .build(tauri::generate_context!())
        .map_err(io::Error::other)?;
    crate::background_update();
    // `pist start/stop/status` ve `pist mcp` açık pencereye buradan ulaşır.
    if let Err(e) = control::serve(runner.clone()) {
        eprintln!("pist: yerel kontrol açılamadı: {e}");
    }
    app.run(move |_, event| {
        if let tauri::RunEvent::Exit = event {
            control::forget();
            runner.shutdown();
        }
    });
    Ok(())
}
