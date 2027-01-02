//! Tauri penceresi: arayüzün çağırdığı komutlar `pist::ui_api` işlevlerine yönlenir.

use pist::config::Source;
use pist::control;
use pist::runner::{Line, Runner};
use pist::ui_api as api;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

type Result<T> = std::result::Result<T, String>;
type Shared<'a> = tauri::State<'a, Arc<Runner>>;

/// git çağrıları pencereyi dondurmasın diye arka planda çalışır.
async fn bg<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn snapshot(runner: Shared) -> Result<Value> {
    api::snapshot(&runner)
}
#[tauri::command]
async fn source_preview(profile: String, service: String) -> Result<pist::runner::SourceIdentity> {
    bg(move || api::source_preview(profile, service)).await
}
#[tauri::command]
fn lines(runner: Shared, after: u64) -> Vec<Line> {
    api::lines(&runner, after)
}
#[tauri::command]
async fn start(
    runner: Shared<'_>,
    profile: String,
    service: String,
    expect: Option<String>,
) -> Result<()> {
    let runner = runner.inner().clone();
    bg(move || api::start_selected(&runner, profile, service, expect)).await
}
#[tauri::command]
async fn free_port_and_start(runner: Shared<'_>, profile: String, service: String) -> Result<()> {
    let runner = runner.inner().clone();
    bg(move || api::free_port_and_start(&runner, profile, service)).await
}
#[tauri::command(async)]
fn stop(runner: Shared, service: String) {
    api::stop(runner.inner(), service)
}
#[tauri::command]
async fn versions(service: String) -> Result<Vec<String>> {
    bg(move || api::versions(service)).await
}
#[tauri::command]
async fn jira_issue(key: String) -> Result<Value> {
    bg(move || api::jira_issue(key)).await
}
#[tauri::command]
async fn fetch() -> Result<Vec<String>> {
    bg(api::fetch).await
}
#[tauri::command]
async fn worktrees(profile: String) -> Result<BTreeMap<String, Value>> {
    bg(move || api::worktrees(profile)).await
}
#[tauri::command]
async fn inspect_worktree_adoption(profile: String, service: String) -> Result<Value> {
    bg(move || api::inspect_worktree_adoption(profile, service)).await
}
#[tauri::command]
async fn adopt_selected_worktree(
    profile: String,
    service: String,
    branch: String,
    path: String,
    repository: Option<String>,
) -> Result<Value> {
    bg(move || api::adopt_selected_worktree(profile, service, branch, path, repository)).await
}
#[tauri::command]
async fn prepare_worktree(profile: String, service: String) -> Result<Value> {
    bg(move || api::prepare_worktree(profile, service)).await
}
#[tauri::command]
async fn scan_repos(content: String) -> Result<String> {
    bg(move || api::scan_repos(content)).await
}
#[tauri::command]
fn set_live(service: String, version: String) -> Result<()> {
    api::set_live(service, version)
}
#[tauri::command]
fn save_profile(name: String, services: BTreeMap<String, Source>) -> Result<()> {
    api::save_profile(name, services)
}
#[tauri::command]
fn delete_profile(name: String) -> Result<()> {
    api::delete_profile(name)
}
#[tauri::command]
fn save_layout(groups: BTreeMap<String, BTreeSet<String>>, hidden: BTreeSet<String>) -> Result<()> {
    api::save_layout(groups, hidden)
}
#[tauri::command]
fn read_settings(target: String) -> Result<api::SettingsDocument> {
    api::read_settings(target)
}
#[tauri::command]
fn settings_values(content: String) -> Result<Value> {
    api::settings_values(content)
}
#[tauri::command]
fn settings_apply(content: String, values: Value) -> Result<String> {
    api::settings_apply(content, values)
}
#[tauri::command]
fn save_settings(
    target: String,
    content: String,
    revision: String,
) -> Result<api::SettingsDocument> {
    api::save_settings(target, content, revision)
}

pub fn run() -> io::Result<()> {
    let runner = Arc::new(Runner::default());
    let app = tauri::Builder::default()
        .manage(runner.clone())
        .invoke_handler(tauri::generate_handler![
            snapshot,
            source_preview,
            lines,
            start,
            stop,
            free_port_and_start,
            versions,
            fetch,
            jira_issue,
            worktrees,
            inspect_worktree_adoption,
            adopt_selected_worktree,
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
    pist::background_update();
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
