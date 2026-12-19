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
use serde_json::{Value, json};
use std::path::Path;

/// Jobs whose newest finished build did not succeed.
pub fn broken_jobs(state: &jenkins::State) -> Vec<Value> {
    state
        .jobs
        .iter()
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

/// Builds the brief, writes both files and returns (brief, markdown).
pub async fn run(
    bridge: &RadarBridge<'_>,
    cfg: &TedConfig,
    state_dir: &Path,
) -> anyhow::Result<(Value, String)> {
    let mut errors: Vec<String> = Vec::new();
    let (stories, pr_list) =
        tokio::join!(issues::list(bridge, &cfg.jira), prs::list(bridge, &cfg.prs));
    let stories = stories
        .map(|t| {
            t.into_iter()
                .filter(|t| t.status_category != "done")
                .collect()
        })
        .unwrap_or_else(|e| {
            errors.push(format!("Jira: {e:#}"));
            Vec::new()
        });
    let pr_list = pr_list.unwrap_or_else(|e| {
        errors.push(format!("Bitbucket: {e:#}"));
        Vec::new()
    });
    let pick = |group: &str| -> Vec<&prs::PrItem> {
        pr_list.iter().filter(|p| p.group == group).collect()
    };
    let jenkins_state = jenkins::Store::new(state_dir).load();
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let brief = json!({
        "date": date,
        "stories": stories,
        "prs": { "review": pick("review"), "mine": pick("mine") },
        "jenkins": broken_jobs(&jenkins_state),
        "errors": errors,
    });
    let md = render_md(&date, &brief);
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
