//! `ted morning`: one start-of-day brief from what ted already reads.
//!
//! Open Jira stories, PRs that wait for your review and your own open PRs, and the watched
//! Jenkins jobs whose newest finished build failed. Every part is independent: one failing
//! source is listed under `errors` and never hides the others. TED calls no model; the brief
//! is a file (`<state_dir>/morning/<date>.json` and `.md`) an agent or you can read.

use crate::{
    config::TedConfig,
    issues,
    jenkins::{self, Outcome},
    prs,
    radar_bridge::RadarBridge,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug, Serialize)]
struct DecisionRow {
    title: String,
    source: &'static str,
    state: &'static str,
    verified_at: Option<i64>,
    blocker: String,
    next_action: &'static str,
    url: Option<String>,
}

fn row(
    title: impl Into<String>,
    source: &'static str,
    state: &'static str,
    verified_at: Option<i64>,
    blocker: impl Into<String>,
    next_action: &'static str,
    url: Option<String>,
) -> DecisionRow {
    DecisionRow {
        title: title.into(),
        source,
        state,
        verified_at,
        blocker: blocker.into(),
        next_action,
        url,
    }
}

fn jenkins_rows(
    state: &jenkins::State,
    cfg: &jenkins::JenkinsConfig,
    now: i64,
) -> Vec<DecisionRow> {
    let source = "Jenkins (daemon cache)";
    let recent = |at: i64| {
        at <= now && now.saturating_sub(at) as u64 <= cfg.interval_seconds.saturating_mul(2)
    };
    if !cfg.enabled || cfg.jobs.is_empty() {
        return vec![row(
            "Build izlemesi",
            source,
            "unavailable",
            None,
            "Jenkins izlemesi yapılandırılmamış veya kapalı.",
            "Jenkins ayarlarını kontrol et.",
            None,
        )];
    }
    let mut rows = Vec::new();
    // A successful collection timestamp is not proof that every job was read.
    // Only infer an old-schema timestamp for a job with no last-read error.
    if !state.errors.is_empty() {
        rows.push(row(
            "Jenkins kaynak kapsamı",
            source,
            "unavailable",
            None,
            "Bir veya daha fazla Jenkins kaynağı okunamadı; liste eksik olabilir.",
            "Jenkins ekranından son okuma hatasını kontrol et.",
            None,
        ));
    }
    if state.jobs.is_empty() && rows.is_empty() {
        rows.push(row(
            "İzlenen build’ler",
            source,
            "unavailable",
            None,
            "İzlenen işlerden doğrulanmış veri yok.",
            "Jenkins ekranında izleme durumunu kontrol et.",
            None,
        ));
    }
    for job in &state.jobs {
        // Persisted cache can still contain a job that has just been removed from the config.
        if !cfg.jobs.iter().any(|entry| {
            job.name == *entry
                || job
                    .name
                    .strip_prefix(entry)
                    .is_some_and(|rest| rest.starts_with('/'))
        }) {
            continue;
        }
        let at = job
            .verified_at
            .or_else(|| job.error.is_none().then_some(state.checked_at).flatten());
        let build = job
            .builds
            .iter()
            .find(|build| build.outcome != Outcome::Building);
        let title = build.map_or_else(
            || job.name.clone(),
            |b| format!("{} #{}", job.name, b.number),
        );
        let url = build
            .and_then(|b| b.url.clone())
            .or_else(|| job.url.clone());
        let outcome = build.map(|b| &b.outcome);
        let (status, blocker, next) = if job.error.is_some() || at.is_none_or(|at| !recent(at)) {
            let blocker = if job.error.is_some() {
                "Son okuma başarısız; güncel durum bilinmiyor."
            } else {
                "Önbellek güncel değil; build durumu doğrulanmadı."
            };
            (
                if at.is_some() { "stale" } else { "unavailable" },
                blocker,
                "Jenkins ekranından yeniden doğrula.",
            )
        } else {
            match outcome {
                Some(Outcome::Success) => (
                    "clear",
                    "Son tamamlanan build başarılı.",
                    "İşlem gerekmiyor.",
                ),
                Some(Outcome::Failure) => (
                    "action",
                    "Son tamamlanan build başarısız.",
                    "Build logunu incele.",
                ),
                Some(Outcome::Unstable) => (
                    "action",
                    "Son tamamlanan build kararsız.",
                    "Build logunu incele.",
                ),
                Some(Outcome::Aborted) => (
                    "action",
                    "Son build iptal edilmiş.",
                    "İptal nedenini kontrol et.",
                ),
                _ => (
                    "unavailable",
                    "Son tamamlanan build sonucu bilinmiyor.",
                    "Bir sonraki izleme turunu bekle.",
                ),
            }
        };
        rows.push(row(title, source, status, at, blocker, next, url));
    }
    if rows.is_empty() {
        rows.push(row(
            "İzlenen build’ler",
            source,
            "unavailable",
            None,
            "Mevcut ayarlarla eşleşen doğrulanmış veri yok.",
            "Jenkins ekranında izleme durumunu kontrol et.",
            None,
        ));
    }
    rows
}

/// Jobs whose newest finished build did not succeed.
pub fn broken_jobs(state: &jenkins::State) -> Vec<Value> {
    state
        .jobs
        .iter()
        .filter(|job| job.error.is_none())
        .filter_map(|job| {
            let build = job.builds.iter().find(|b| b.outcome != Outcome::Building)?;
            matches!(
                build.outcome,
                Outcome::Failure | Outcome::Unstable | Outcome::Aborted
            )
            .then(|| {
                json!({
                    "job": job.name,
                    "build": build.number,
                    "outcome": build.outcome,
                    "url": build.url,
                })
            })
        })
        .collect()
}

pub fn render_md(date: &str, brief: &Value) -> String {
    let mut out = format!("# Morning brief {date}\n\n");
    let section = |out: &mut String, title: &str, lines: Vec<String>| {
        out.push_str(&format!("## {title} ({})\n", lines.len()));
        if lines.is_empty() {
            out.push_str("- none\n");
        }
        for l in lines {
            out.push_str(&format!("- {l}\n"));
        }
        out.push('\n');
    };
    if let Some(rows) = brief["decision_rows"].as_array() {
        out.push_str("## Sabah işi\n\n");
        for r in rows {
            let field = |key: &str| r[key].as_str().unwrap_or_default();
            let verified = r["verified_at"]
                .as_i64()
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S %:z")
                        .to_string()
                })
                .unwrap_or_else(|| "Doğrulanmadı".to_string());
            let status = match field("state") {
                "stale" => "Veri güncel değil",
                "unavailable" => "Veri yok",
                "action" => "Takip et",
                _ => "Doğrulandı",
            };
            out.push_str(&format!("- **{}** ({status}) · Kaynak: {} · Son doğrulama: {verified} · Engel / durum: {} · Sıradaki adım: {}\n",
                field("title"), field("source"), field("blocker"), field("next_action")));
        }
        let errors = brief["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if !errors.is_empty() {
            out.push('\n');
            section(&mut out, "Could not read", errors);
        }
        return out;
    }
    let strs = |v: &Value, f: &dyn Fn(&Value) -> String| -> Vec<String> {
        v.as_array().into_iter().flatten().map(f).collect()
    };
    section(
        &mut out,
        "Open stories",
        strs(&brief["stories"], &|t| {
            format!(
                "{} [{}] {}",
                t["key"].as_str().unwrap_or("?"),
                t["status"].as_str().unwrap_or(""),
                t["summary"].as_str().unwrap_or("")
            )
        }),
    );
    for (field, title) in [
        ("review", "PRs waiting for your review"),
        ("mine", "Your open PRs"),
    ] {
        section(
            &mut out,
            title,
            strs(&brief["prs"][field], &|p| {
                format!(
                    "{}/{}#{} {} ({}/{} approvals)",
                    p["project"].as_str().unwrap_or(""),
                    p["repo"].as_str().unwrap_or(""),
                    p["id"],
                    p["title"].as_str().unwrap_or(""),
                    p["approvals"],
                    p["reviewers"]
                )
            }),
        );
    }
    section(
        &mut out,
        "Broken Jenkins jobs",
        strs(&brief["jenkins"], &|j| {
            format!(
                "{} #{} {}",
                j["job"].as_str().unwrap_or(""),
                j["build"],
                j["outcome"]
            )
        }),
    );
    let errors = strs(&brief["errors"], &|e| e.as_str().unwrap_or("").to_string());
    if !errors.is_empty() {
        section(&mut out, "Could not read", errors);
    }
    out
}

/// Collects live read-only data and cached Jenkins state, without writing files.
pub async fn collect(bridge: &RadarBridge<'_>, cfg: &TedConfig, state_dir: &Path) -> Value {
    let mut errors: Vec<String> = Vec::new();
    let mut decision_rows = Vec::new();
    let (stories, pr_list) = tokio::join!(
        async { (issues::list(bridge, &cfg.jira).await, jenkins::now()) },
        async { (prs::list(bridge, &cfg.prs).await, jenkins::now()) },
    );
    let stories = match stories {
        (Ok(stories), at) => {
            let open: Vec<_> = stories
                .into_iter()
                .filter(|t| t.status_category != "done")
                .collect();
            for t in &open {
                let blocked = matches!(
                    t.status.to_lowercase().trim(),
                    "blocked" | "bloke" | "engelli"
                );
                decision_rows.push(row(
                    format!("{} · {}", t.key, t.summary),
                    "Jira",
                    "action",
                    Some(at),
                    if blocked {
                        format!("Jira durumu: {}", t.status)
                    } else {
                        "Bilinen engel yok.".into()
                    },
                    if blocked {
                        "Jira kartında engel nedenini kontrol et."
                    } else {
                        "Jira kartında sıradaki adımı kontrol et."
                    },
                    None,
                ));
            }
            if open.is_empty() {
                decision_rows.push(row(
                    "Açık işler",
                    "Jira",
                    "clear",
                    Some(at),
                    "Sorguda açık iş bulunmadı.",
                    "İşlem gerekmiyor.",
                    None,
                ));
            }
            open
        }
        (Err(e), _) => {
            errors.push(format!("Jira: {e:#}"));
            decision_rows.push(row(
                "Açık işler",
                "Jira",
                "unavailable",
                None,
                "Jira okunamadı; açık iş sayısı bilinmiyor.",
                "Bağlantıyı kontrol edip yeniden oku.",
                None,
            ));
            Vec::new()
        }
    };
    let pr_list = match pr_list {
        (Ok(pr_list), at) => {
            for pr in &pr_list {
                if pr.group == prs::APPROVED {
                    continue;
                }
                let review = pr.group == prs::WAITING;
                decision_rows.push(row(
                    format!("{}/{}#{} · {}", pr.project, pr.repo, pr.id, pr.title),
                    "Bitbucket",
                    "action",
                    Some(at),
                    if pr.approvals < pr.reviewers {
                        format!("Onay durumu: {}/{}", pr.approvals, pr.reviewers)
                    } else {
                        "Bilinen engel yok.".into()
                    },
                    if review {
                        "PR’ı incele."
                    } else {
                        "Açık PR’ın kalan durumunu kontrol et."
                    },
                    Some(pr.url.clone()),
                ));
            }
            if pr_list.is_empty() {
                decision_rows.push(row(
                    "Açık PR’lar",
                    "Bitbucket",
                    "clear",
                    Some(at),
                    "Sorguda açık PR bulunmadı.",
                    "İşlem gerekmiyor.",
                    None,
                ));
            }
            pr_list
        }
        (Err(e), _) => {
            errors.push(format!("Bitbucket: {e:#}"));
            decision_rows.push(row(
                "Açık PR’lar",
                "Bitbucket",
                "unavailable",
                None,
                "Bitbucket okunamadı; açık PR sayısı bilinmiyor.",
                "Bağlantıyı kontrol edip yeniden oku.",
                None,
            ));
            Vec::new()
        }
    };
    let pick = |group: &str| -> Vec<&prs::PrItem> {
        pr_list.iter().filter(|p| p.group == group).collect()
    };
    let jenkins_state = jenkins::Store::new(state_dir).load();
    decision_rows.extend(jenkins_rows(&jenkins_state, &cfg.jenkins, jenkins::now()));
    json!({
        "date": chrono::Local::now().format("%Y-%m-%d").to_string(),
        "stories": stories,
        "prs": { "review": pick("Benden review bekleyen"), "mine": pick("Benim açtıklarım") },
        "jenkins": broken_jobs(&jenkins_state),
        "errors": errors,
        "decision_rows": decision_rows,
    })
}

/// Builds the brief, writes both files and returns (brief, markdown).
pub async fn run(
    bridge: &RadarBridge<'_>,
    cfg: &TedConfig,
    state_dir: &Path,
) -> anyhow::Result<(Value, String)> {
    let brief = collect(bridge, cfg, state_dir).await;
    let date = brief["date"].as_str().unwrap_or_default();
    let md = render_md(date, &brief);
    let dir = state_dir.join("morning");
    crate::triage::write_atomic(
        &dir.join(format!("{date}.json")),
        &serde_json::to_vec_pretty(&brief)?,
    )?;
    crate::triage::write_atomic(&dir.join(format!("{date}.md")), md.as_bytes())?;
    Ok((brief, md))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failed_newest_builds_are_broken() {
        let build = |n, outcome| jenkins::Build {
            number: n,
            outcome,
            started: 0,
            duration_seconds: 1,
            url: None,
        };
        let job = |name: &str, builds| jenkins::JobState {
            name: name.into(),
            builds,
            ..Default::default()
        };
        let state = jenkins::State {
            jobs: vec![
                job(
                    "a",
                    vec![build(3, Outcome::Building), build(2, Outcome::Failure)],
                ),
                job(
                    "b",
                    vec![build(5, Outcome::Success), build(4, Outcome::Failure)],
                ),
                job("c", vec![]),
            ],
            ..Default::default()
        };
        let broken = broken_jobs(&state);
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0]["job"], "a");
    }

    #[test]
    fn jenkins_unknown_stale_and_recent_success_are_distinct() {
        let cfg = jenkins::JenkinsConfig {
            enabled: true,
            interval_seconds: 60,
            jobs: vec!["team".into()],
            ..Default::default()
        };
        let job = |name: &str, verified_at, error: Option<&str>| jenkins::JobState {
            name: name.into(),
            verified_at,
            error: error.map(str::to_owned),
            builds: vec![jenkins::Build {
                number: 7,
                outcome: Outcome::Success,
                started: 1,
                duration_seconds: 1,
                url: None,
            }],
            ..Default::default()
        };
        let state = jenkins::State {
            checked_at: Some(995),
            jobs: vec![
                job("team/current", Some(995), None),
                job("team/stale", Some(400), None),
                job("team/unreachable", Some(980), Some("timeout")),
                job("team/legacy-error", None, Some("timeout")),
                job("team/legacy-success", None, None),
                job("other/old-config", Some(995), None),
            ],
            errors: vec!["could not list a folder".into()],
        };
        let rows = jenkins_rows(&state, &cfg, 1000);
        assert_eq!(
            rows.iter().map(|r| r.state).collect::<Vec<_>>(),
            vec![
                "unavailable",
                "clear",
                "stale",
                "stale",
                "unavailable",
                "clear"
            ]
        );
        assert_eq!(rows[3].verified_at, Some(980));
        assert_eq!(rows[4].verified_at, None);
        assert_eq!(rows[5].verified_at, Some(995));
    }

    #[test]
    fn empty_or_disabled_jenkins_does_not_report_zero_failures() {
        let cfg = jenkins::JenkinsConfig {
            enabled: true,
            jobs: vec!["team".into()],
            ..Default::default()
        };
        let rows = jenkins_rows(&jenkins::State::default(), &cfg, 1000);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, "unavailable");
        let rows = jenkins_rows(
            &jenkins::State::default(),
            &jenkins::JenkinsConfig::default(),
            1000,
        );
        let brief = json!({"decision_rows": rows, "jenkins": [], "errors": []});
        let md = render_md("2026-12-19", &brief);
        assert!(md.contains("Veri yok") && md.contains("Doğrulanmadı"));
        assert!(!md.contains("Broken Jenkins jobs (0)"));
    }

    #[test]
    fn markdown_lists_sections_and_errors() {
        let brief = json!({
            "stories": [{"key":"ABC-1","status":"Doing","summary":"Export"}],
            "prs": {"review": [], "mine": [{"project":"P","repo":"r","id":7,"title":"t","approvals":1,"reviewers":2}]},
            "jenkins": [],
            "errors": ["Jira: down"]
        });
        let md = render_md("2026-12-19", &brief);
        assert!(md.contains("- ABC-1 [Doing] Export"));
        assert!(md.contains("P/r#7 t (1/2 approvals)"));
        assert!(md.contains("Could not read") && md.contains("Jira: down"));
    }
}
