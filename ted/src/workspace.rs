//! Local work cockpit. UI and STDIO MCP share the typed operations and the Work store.
//! Claude owns conversation transcripts; TED records identifiers and small checkpoints only.
use crate::{
    agent_run::Launcher,
    config::TedConfig,
    issues,
    radar_bridge::{RadarBridge, valid_issue_key},
    work::{self, Store},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn valid_claude_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
struct Focus {
    keys: Vec<String>,
}

fn focus_file(state_dir: &Path) -> PathBuf {
    state_dir.join("workspace-focus.json")
}
fn load_focus(state_dir: &Path) -> Result<Focus> {
    match std::fs::read_to_string(focus_file(state_dir)) {
        Ok(s) => {
            let f: Focus = serde_json::from_str(&s)?;
            if f.keys.len() > 3 || f.keys.iter().any(|k| !valid_issue_key(k)) {
                bail!("Geçersiz odak kaydı");
            }
            Ok(f)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Focus::default()),
        Err(e) => Err(e.into()),
    }
}
fn focus_edit(state_dir: &Path, key: &str, add: bool) -> Result<Value> {
    if !valid_issue_key(key) {
        bail!("Geçersiz Jira anahtarı");
    }
    std::fs::create_dir_all(state_dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(state_dir.join("workspace-focus.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let mut f = load_focus(state_dir)?;
    if add && !f.keys.iter().any(|k| k == key) {
        if f.keys.len() == 3 {
            bail!("En fazla üç odak işi; önce birini kaldırın");
        }
        f.keys.push(key.into());
    } else if !add {
        f.keys.retain(|k| k != key);
    }
    work::write_atomic(&focus_file(state_dir), &serde_json::to_vec_pretty(&f)?)?;
    Ok(json!(f))
}

#[derive(Debug, Serialize)]
pub struct Resume {
    pub session_id: String,
    pub cwd: Option<PathBuf>,
    pub program: &'static str,
    pub args: Vec<String>,
    pub can_launch: bool,
}
pub fn resume_spec(state_dir: &Path, key: &str, id: &str) -> Result<Resume> {
    let w = Store::new(state_dir).load(key)?;
    let s = w
        .sessions
        .iter()
        .find(|s| s.id == id)
        .context("Oturum bulunamadı")?;
    if !s.agent.to_ascii_lowercase().contains("claude") || !valid_claude_id(&s.external_id) {
        bail!("Bu kayıt yerel Claude Code UUID'si içermiyor; özgün oturum kaydı korundu.");
    }
    let cwd = s.cwd.clone().or_else(|| {
        // Legacy TED launcher stored the original working directory and exact command.
        // Infer only on an exact UUID and issue match, never from another story.
        Launcher::new(state_dir)
            .list()
            .ok()?
            .into_iter()
            .find(|r| {
                r.story.as_deref() == Some(key)
                    && (r.work_session_id.as_deref() == Some(id)
                        || r.command
                            .windows(2)
                            .any(|a| a[0] == "--session-id" && a[1] == s.external_id)
                        || r.command.iter().any(|a| {
                            a.strip_prefix("--session-id=") == Some(s.external_id.as_str())
                        }))
            })
            .map(|r| r.dir)
    });
    let can_launch = cfg!(windows) && cwd.as_ref().is_some_and(|p| p.is_absolute() && p.is_dir());
    Ok(Resume {
        session_id: s.external_id.clone(),
        cwd,
        program: "claude",
        args: vec!["--resume".into(), s.external_id.clone()],
        can_launch,
    })
}
fn resume(state_dir: &Path, key: &str, id: &str, confirmed: bool) -> Result<Value> {
    let spec = resume_spec(state_dir, key, id)?;
    if !confirmed {
        bail!("Oturumu açmak için açık onay gerekli");
    }
    // A resume is the only interactive command here. Never launch arbitrary recorded commands.
    #[cfg(windows)]
    if spec.can_launch {
        use std::os::windows::process::CommandExt;
        let cmd = crate::agent_run::resolve_program("claude");
        std::process::Command::new(cmd)
            .args(&spec.args)
            .current_dir(spec.cwd.as_ref().unwrap())
            .creation_flags(0x00000010)
            .spawn()
            .context("Claude Code terminali açılamadı")?;
        return Ok(json!({"launched":true,"resume":spec}));
    }
    Ok(
        json!({"launched":false,"resume":spec,"message":"Aynı yerel dizinde komutu terminalde çalıştırın; yeni bir oturum oluşturulmadı."}),
    )
}

fn overview(config: &TedConfig, state_dir: &Path) -> Result<Value> {
    let store = Store::new(state_dir);
    let mut sessions = Vec::<Value>::new();
    let mut warnings = Vec::new();
    for key in store.keys()? {
        match store.load(&key) {
            Ok(w) => {
                for s in w.sessions {
                    let date = s.last_seen_at.clone().unwrap_or_else(|| {
                        s.ended_at.clone().unwrap_or_else(|| s.started_at.clone())
                    });
                    sessions.push(json!({"key":key,"id":s.id,"agent":s.agent,"external_id":s.external_id,
                    "package":s.package,"repo":s.repo,"branch":s.branch,"cwd":s.cwd,"last_seen_at":date,
                    "ended_at":s.ended_at,"checkpoint":s.checkpoint,"next_action":s.next_action}));
                }
            }
            Err(_) => warnings.push(format!("{key}: çalışma kaydı okunamadı; değiştirilmedi")),
        }
    }
    sessions.sort_by(|a, b| {
        let date = |v: &Value| {
            v["last_seen_at"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp_millis())
                .unwrap_or(0)
        };
        date(b).cmp(&date(a))
    });
    let count = sessions.len();
    let focus = load_focus(state_dir)?.keys;
    let focus_sessions: Vec<_> = focus
        .iter()
        .filter_map(|key| sessions.iter().find(|s| s["key"] == *key).cloned())
        .collect();
    sessions.truncate(8);
    let state = crate::deploy::Store::new(state_dir).load();
    let now = chrono::Utc::now().timestamp();
    let fresh = config.deploy.enabled
        && state.errors.is_empty()
        && state.checked_at.is_some_and(|t| {
            t <= now
                && now.saturating_sub(t) as u64 <= config.deploy.interval_seconds.saturating_mul(2)
        });
    let deploy_rows:Vec<_>=state.items.iter().filter(|i|!matches!(i.phase,crate::deploy::Phase::UpToDate)).take(6).map(|i|
        json!({"env":i.env,"key":i.key,"service":i.service,"phase":i.phase,"detail":i.verification_error.as_ref().or(i.error.as_ref())})).collect();
    Ok(
        json!({"focus":focus,"focus_sessions":focus_sessions,"sessions":sessions,"session_count":count,"warnings":warnings,"deploy":{"enabled":config.deploy.enabled,"checked_at":state.checked_at,"fresh":fresh,"items":deploy_rows}}),
    )
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Overview,
    Issues,
    Morning,
    FocusAdd {
        key: String,
    },
    FocusRemove {
        key: String,
    },
    WorkGet {
        key: String,
    },
    WorkContext {
        key: String,
        #[serde(default)]
        include_dev: bool,
    },
    SessionAttach {
        key: String,
        #[serde(default)]
        external_id: Option<String>,
        cwd: PathBuf,
        #[serde(default)]
        package: Option<String>,
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        branch: Option<String>,
    },
    SessionCheckpoint {
        key: String,
        #[serde(default)]
        external_id: Option<String>,
        summary: String,
        next_action: String,
    },
    SessionEnd {
        key: String,
        id: String,
    },
    ResumeInfo {
        key: String,
        id: String,
    },
    Resume {
        key: String,
        id: String,
        confirmed: bool,
    },
    Note {
        key: String,
        text: String,
    },
    PackageAdd {
        key: String,
        title: String,
        #[serde(default)]
        repo: String,
        #[serde(default)]
        branch: String,
    },
    PackageSet {
        key: String,
        id: String,
        status: Option<String>,
        note: Option<String>,
        pr_url: Option<String>,
    },
}
fn identity(explicit: Option<String>) -> Result<String> {
    let id = explicit
        .or_else(|| std::env::var("CLAUDE_CODE_SESSION_ID").ok())
        .context("Claude oturum UUID'si gerekli (veya CLAUDE_CODE_SESSION_ID)")?;
    if !valid_claude_id(&id) {
        bail!("Geçerli yerel Claude Code UUID'si gerekli");
    }
    Ok(id)
}
pub async fn execute(
    req: Request,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    use Request::*;
    let store = Store::new(state_dir);
    match req {
        Overview => overview(config, state_dir),
        Issues => Ok(
            json!({"tasks":issues::list(&RadarBridge::new(&config.radar,cwd),&config.jira).await?}),
        ),
        Morning => {
            Ok(
                crate::morning::collect(&RadarBridge::new(&config.radar, cwd), config, state_dir)
                    .await,
            )
        }
        FocusAdd { key } => focus_edit(state_dir, &key, true),
        FocusRemove { key } => focus_edit(state_dir, &key, false),
        WorkGet { key } => store.context(&key),
        WorkContext { key, include_dev } => {
            let mut context = store.context(&key)?;
            let bridge = RadarBridge::new(&config.radar, cwd);
            match issues::detail(&bridge, &key).await {
                Ok(jira) => {
                    if include_dev {
                        let mut keys = vec![key.clone()];
                        keys.extend(
                            jira["subtasks"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v["key"].as_str())
                                .filter(|k| valid_issue_key(k))
                                .map(String::from)
                                .take(30),
                        );
                        match issues::dev(&bridge, &keys).await {
                            Ok(data) => context["development"] = json!(data),
                            Err(e) => context["development_error"] = json!(e.to_string()),
                        }
                    }
                    context["jira"] = jira;
                }
                Err(e) => context["jira_error"] = json!(e.to_string()),
            }
            Ok(context)
        }
        SessionAttach {
            key,
            external_id,
            cwd,
            package,
            repo,
            branch,
        } => {
            let (work, id) = store.attach_claude(
                &key,
                &identity(external_id)?,
                &cwd,
                package.as_deref(),
                repo.as_deref(),
                branch.as_deref(),
            )?;
            Ok(json!({"id":id,"work":work}))
        }
        SessionCheckpoint {
            key,
            external_id,
            summary,
            next_action,
        } => Ok(json!(store.checkpoint(
            &key,
            &identity(external_id)?,
            &summary,
            &next_action
        )?)),
        SessionEnd { key, id } => Ok(json!(store.end_session(&key, &id, None)?)),
        ResumeInfo { key, id } => Ok(json!(resume_spec(state_dir, &key, &id)?)),
        Resume { key, id, confirmed } => resume(state_dir, &key, &id, confirmed),
        Note { key, text } => {
            store.add_note(&key, &text)?;
            Ok(json!({"ok":true}))
        }
        PackageAdd {
            key,
            title,
            repo,
            branch,
        } => Ok(json!(store.add_package(&key, &title, &repo, &branch)?)),
        PackageSet {
            key,
            id,
            status,
            note,
            pr_url,
        } => Ok(json!(store.set_package(
            &key,
            &id,
            status.as_deref(),
            pr_url.as_deref(),
            note.as_deref()
        )?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_session_round_trip_backup_idempotent_and_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path());
        let d = store.dir("DEMO-1").unwrap();
        std::fs::create_dir_all(&d).unwrap();
        let id = "8bafb3ab-7ab1-4cd6-b0f4-ff10ff231234";
        let legacy = json!({"key":"DEMO-1","sessions":[{"id":"s7","agent":"Claude","external_id":id,"url":"","package":"","started_at":"2026-12-20T10:00:00+03:00","ended_at":"2026-12-20T11:00:00+03:00","note":"original note"}],"packages":[]});
        let original = serde_json::to_vec_pretty(&legacy).unwrap();
        std::fs::write(d.join("work.json"), &original).unwrap();
        assert_eq!(store.load("DEMO-1").unwrap().sessions.len(), 1);
        assert!(!d.join("work.pre-workspace.json").exists());
        assert!(
            resume_spec(tmp.path(), "DEMO-1", "s7")
                .unwrap()
                .cwd
                .is_none()
        );
        let (w, row) = store
            .attach_claude(
                "DEMO-1",
                id,
                tmp.path(),
                None,
                Some("repo"),
                Some("feature/DEMO-1"),
            )
            .unwrap();
        assert_eq!(row, "s7");
        assert_eq!(w.sessions.len(), 1);
        assert_eq!(w.sessions[0].note, "original note");
        let (w, _) = store
            .attach_claude("DEMO-1", id, tmp.path(), None, None, None)
            .unwrap();
        assert_eq!(w.sessions.len(), 1);
        assert_eq!(
            std::fs::read(d.join("work.pre-workspace.json")).unwrap(),
            original
        );
        let w = store
            .checkpoint("DEMO-1", id, "review complete", "run tests")
            .unwrap();
        assert_eq!(w.sessions[0].next_action, "run tests");
        let spec = resume_spec(tmp.path(), "DEMO-1", "s7").unwrap();
        assert_eq!(spec.args, vec!["--resume", id]);
        assert_eq!(spec.cwd, Some(tmp.path().into()));
        assert!(resume(tmp.path(), "DEMO-1", "s7", false).is_err());
        assert!(
            store
                .attach_claude(
                    "DEMO-1",
                    "--dangerously-skip-permissions",
                    tmp.path(),
                    None,
                    None,
                    None
                )
                .is_err()
        );
    }
    #[test]
    fn simultaneous_claude_registrations_preserve_all_sessions() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().to_path_buf();
        let threads: Vec<_> = (1..=8)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let s = Store::new(&path);
                    let id = format!("8bafb3ab-7ab1-4cd6-b0f4-{n:012}");
                    s.attach_claude("DEMO-2", &id, &path, None, None, None)
                        .unwrap();
                })
            })
            .collect();
        for th in threads {
            th.join().unwrap();
        }
        let w = Store::new(&path).load("DEMO-2").unwrap();
        assert_eq!(w.sessions.len(), 8);
        let ids: std::collections::BTreeSet<_> = w.sessions.iter().map(|s| &s.id).collect();
        assert_eq!(ids.len(), 8);
    }
    #[test]
    fn focus_max_three_and_idempotent() {
        let t = tempfile::tempdir().unwrap();
        for k in ["DEMO-1", "DEMO-2", "DEMO-3", "DEMO-1"] {
            focus_edit(t.path(), k, true).unwrap();
        }
        assert!(focus_edit(t.path(), "DEMO-4", true).is_err());
        assert!(focus_edit(t.path(), "../BAD", true).is_err());
        focus_edit(t.path(), "DEMO-1", false).unwrap();
        focus_edit(t.path(), "DEMO-4", true).unwrap();
        assert_eq!(
            load_focus(t.path()).unwrap().keys,
            ["DEMO-2", "DEMO-3", "DEMO-4"]
        );
    }
}
