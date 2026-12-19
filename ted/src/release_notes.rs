//! Release notes as a file-based job for an outside agent.
//!
//! `ted release-notes prepare PROJECT/REPO:FROM..TO ...` reads the commits that are on
//! `TO` but not on `FROM` for every repository, collects the Jira keys in their messages,
//! reads those issues through radar and writes a run folder:
//!
//! ```text
//! <state_dir>/release-notes/<run>/input.json       repos, commits, issues
//! <state_dir>/release-notes/<run>/notes-draft.md   plain draft ted built itself
//! <state_dir>/release-notes/<run>/TASK.md          what the agent should do
//! <state_dir>/release-notes/<run>/state.json       waiting -> done (ted owns it)
//! ```
//!
//! An agent polishes the draft and writes `result.json` (`{"version":1,"notes_md":"..."}`),
//! then `ted release-notes submit` validates it and saves `release-notes.md`.
//! TED calls no model.

use crate::radar_bridge::{RadarBridge, ReadRequest};
use crate::triage::write_atomic;
use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const RESULT_VERSION: u32 = 1;
/// radar returns at most this many commits per read.
const COMMIT_WINDOW: u32 = 100;

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct ReleaseNotesConfig {
    /// Matches a Jira key inside a commit message.
    pub key_pattern: String,
}

impl Default for ReleaseNotesConfig {
    fn default() -> Self {
        Self {
            key_pattern: r"\b[A-Z][A-Z0-9]+-\d+\b".into(),
        }
    }
}

/// `PROJECT/REPO:FROM..TO`
#[derive(Debug, PartialEq, Clone)]
pub struct RangeSpec {
    pub project: String,
    pub repo: String,
    pub from: String,
    pub to: String,
}

pub fn parse_spec(text: &str) -> Result<RangeSpec> {
    let (repo_part, range) = text
        .split_once(':')
        .with_context(|| format!("'{text}': expected PROJECT/REPO:FROM..TO"))?;
    let (project, repo) = repo_part
        .split_once('/')
        .with_context(|| format!("'{text}': expected PROJECT/REPO:FROM..TO"))?;
    let (from, to) = range
        .split_once("..")
        .with_context(|| format!("'{text}': expected PROJECT/REPO:FROM..TO"))?;
    if [project, repo, from, to]
        .iter()
        .any(|p| p.trim().is_empty())
    {
        bail!("'{text}': expected PROJECT/REPO:FROM..TO");
    }
    Ok(RangeSpec {
        project: project.into(),
        repo: repo.into(),
        from: from.into(),
        to: to.into(),
    })
}

/// Commits listed for `to` that are not in the list for `from`; both newest first.
pub fn only_in_to(to: &Value, from: &Value) -> Vec<Value> {
    let seen: std::collections::HashSet<&str> = from["values"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["id"].as_str())
        .collect();
    to["values"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["id"].as_str().is_some_and(|id| !seen.contains(id)))
        .cloned()
        .collect()
}

pub fn keys_in(re: &Regex, text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for m in re.find_iter(text) {
        let key = m.as_str().to_string();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// The plain draft: issues grouped by type, then commits without a Jira key.
pub fn render_draft(input: &Value) -> String {
    let mut out = String::from("# Release notes (draft)\n\n");
    let mut by_type: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for issue in input["issues"].as_array().into_iter().flatten() {
        by_type
            .entry(issue["type"].as_str().unwrap_or("Other").to_string())
            .or_default()
            .push(format!(
                "- {} {}",
                issue["key"].as_str().unwrap_or("?"),
                issue["summary"].as_str().unwrap_or("")
            ));
    }
    for (kind, lines) in by_type {
        out.push_str(&format!("## {kind}\n"));
        out.push_str(&lines.join("\n"));
        out.push_str("\n\n");
    }
    let loose: Vec<String> = input["commits_without_key"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            format!(
                "- {} ({})",
                c["message"].as_str().unwrap_or(""),
                c["repo"].as_str().unwrap_or("")
            )
        })
        .collect();
    if !loose.is_empty() {
        out.push_str("## Other changes\n");
        out.push_str(&loose.join("\n"));
        out.push('\n');
    }
    out
}

pub fn task_text(run: &str) -> String {
    format!(
        "# Release notes {run}\n\n\
Read `input.json` (repos, commits, Jira issues) and `notes-draft.md`.\n\
Write user-facing release notes: group by theme, one short line per change, no internal\n\
commit noise. Mention every issue key once. Do not invent changes that are not in the input.\n\n\
Write `result.json` in this folder:\n\n```json\n{{ \"version\": {RESULT_VERSION}, \"notes_md\": \"# ...markdown...\" }}\n```\n\n\
Then run `ted release-notes submit {run}`.\n"
    )
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RunState {
    pub id: String,
    pub status: String, // waiting | done
    pub issues: usize,
    pub commits: usize,
    pub created_at: String,
    #[serde(skip)]
    pub dir: PathBuf,
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            root: state_dir.join("release-notes"),
        }
    }

    pub fn dir(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
            bail!("Invalid run id");
        }
        Ok(self.root.join(id))
    }

    pub fn latest(&self) -> Result<String> {
        let mut ids: Vec<String> = std::fs::read_dir(&self.root)
            .context("No release-notes runs yet")?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        ids.sort();
        ids.pop().context("No release-notes runs yet")
    }

    pub fn load(&self, id: &str) -> Result<RunState> {
        let id = if id == "latest" {
            self.latest()?
        } else {
            id.into()
        };
        let dir = self.dir(&id)?;
        let mut state: RunState = serde_json::from_slice(
            &std::fs::read(dir.join("state.json")).with_context(|| format!("No run {id}"))?,
        )?;
        state.dir = dir;
        Ok(state)
    }

    pub fn create(&self, input: &Value) -> Result<RunState> {
        let id = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let dir = self.dir(&id)?;
        std::fs::create_dir_all(&dir)?;
        let state = RunState {
            id: id.clone(),
            status: "waiting".into(),
            issues: input["issues"].as_array().map_or(0, Vec::len),
            commits: input["commits"].as_array().map_or(0, Vec::len),
            created_at: chrono::Local::now().to_rfc3339(),
            dir: dir.clone(),
        };
        write_atomic(&dir.join("input.json"), &serde_json::to_vec_pretty(input)?)?;
        write_atomic(&dir.join("notes-draft.md"), render_draft(input).as_bytes())?;
        write_atomic(&dir.join("TASK.md"), task_text(&id).as_bytes())?;
        write_atomic(&dir.join("state.json"), &serde_json::to_vec_pretty(&state)?)?;
        Ok(state)
    }

    /// Validates `result.json`, saves `release-notes.md` and marks the run done.
    pub fn submit(&self, id: &str, file: Option<&Path>) -> Result<RunState> {
        let mut state = self.load(id)?;
        let path = file.map_or_else(|| state.dir.join("result.json"), Path::to_path_buf);
        let result: Value = serde_json::from_slice(
            &std::fs::read(&path).with_context(|| format!("Cannot read {}", path.display()))?,
        )
        .context("result.json is not valid JSON")?;
        if result["version"] != RESULT_VERSION {
            bail!("result.json: version must be {RESULT_VERSION}");
        }
        let notes = result["notes_md"].as_str().unwrap_or("").trim();
        if notes.is_empty() {
            bail!("result.json: notes_md is empty");
        }
        let input: Value = serde_json::from_slice(&std::fs::read(state.dir.join("input.json"))?)?;
        let missing: Vec<&str> = input["issues"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i["key"].as_str())
            .filter(|k| !notes.contains(k))
            .collect();
        if !missing.is_empty() {
            bail!("notes_md does not mention: {}", missing.join(", "));
        }
        write_atomic(&state.dir.join("release-notes.md"), notes.as_bytes())?;
        state.status = "done".into();
        write_atomic(
            &state.dir.join("state.json"),
            &serde_json::to_vec_pretty(&state)?,
        )?;
        Ok(state)
    }
}

pub async fn prepare(
    bridge: &RadarBridge<'_>,
    cfg: &ReleaseNotesConfig,
    specs: &[RangeSpec],
    store: &Store,
) -> Result<RunState> {
    let re = Regex::new(&cfg.key_pattern).context("[release_notes] key_pattern is invalid")?;
    let mut commits: Vec<Value> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for spec in specs {
        let mut sides = Vec::new();
        for reference in [&spec.to, &spec.from] {
            sides.push(
                bridge
                    .read(ReadRequest::BitbucketCommits {
                        project: &spec.project,
                        repo: &spec.repo,
                        reference,
                        limit: COMMIT_WINDOW,
                    })
                    .await?,
            );
        }
        let (to, from) = (&sides[0], &sides[1]);
        let new = only_in_to(to, from);
        if new.len() as u32 >= COMMIT_WINDOW {
            warnings.push(format!(
                "{}/{}: {} has {COMMIT_WINDOW}+ commits beyond {}; the list may be incomplete",
                spec.project, spec.repo, spec.to, spec.from
            ));
        }
        for c in new {
            let message = c["message"].as_str().unwrap_or("").to_string();
            commits.push(json!({
                "repo": format!("{}/{}", spec.project, spec.repo),
                "id": c["id"],
                "message": message.lines().next().unwrap_or(""),
                "keys": keys_in(&re, &message),
            }));
        }
    }
    let mut keys: Vec<String> = Vec::new();
    for c in &commits {
        for k in c["keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !keys.iter().any(|x| x == k) {
                keys.push(k.to_string());
            }
        }
    }
    let mut issues = Vec::new();
    if !keys.is_empty() {
        let jql = format!("key in ({})", keys.join(","));
        let found = bridge
            .read(ReadRequest::JiraSearch {
                jql: &jql,
                fields: "summary,issuetype,status",
                limit: keys.len().clamp(1, 200) as u32,
            })
            .await?;
        for i in found["issues"].as_array().into_iter().flatten() {
            issues.push(json!({
                "key": i["key"],
                "summary": i["fields"]["summary"],
                "type": i["fields"]["issuetype"]["name"],
                "status": i["fields"]["status"]["name"],
            }));
        }
        for k in &keys {
            if !issues.iter().any(|i| i["key"] == *k) {
                warnings.push(format!("{k} was in a commit but Jira did not return it"));
            }
        }
    }
    let loose: Vec<&Value> = commits
        .iter()
        .filter(|c| c["keys"].as_array().is_none_or(Vec::is_empty))
        .collect();
    let input = json!({
        "ranges": specs.iter().map(|s| format!("{}/{}:{}..{}", s.project, s.repo, s.from, s.to)).collect::<Vec<_>>(),
        "commits": commits,
        "commits_without_key": loose,
        "issues": issues,
        "warnings": warnings,
    });
    store.create(&input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spec() {
        let s = parse_spec("PRJ/orders:release/1.0..release/1.1").unwrap();
        assert_eq!((s.project.as_str(), s.repo.as_str()), ("PRJ", "orders"));
        assert_eq!(
            (s.from.as_str(), s.to.as_str()),
            ("release/1.0", "release/1.1")
        );
        assert!(parse_spec("PRJ/orders").is_err());
        assert!(parse_spec("PRJ:a..b").is_err());
        assert!(parse_spec("PRJ/x:a..").is_err());
    }

    #[test]
    fn diff_keys_and_draft() {
        let to = json!({"values":[{"id":"c3"},{"id":"c2"},{"id":"c1"}]});
        let from = json!({"values":[{"id":"c1"}]});
        let ids: Vec<_> = only_in_to(&to, &from)
            .iter()
            .map(|c| c["id"].clone())
            .collect();
        assert_eq!(ids, vec![json!("c3"), json!("c2")]);
        let re = Regex::new(&ReleaseNotesConfig::default().key_pattern).unwrap();
        assert_eq!(
            keys_in(&re, "ABC-1 fix and ABC-1 again, XY-22"),
            vec!["ABC-1", "XY-22"]
        );
        let draft = render_draft(&json!({
            "issues":[{"key":"ABC-1","summary":"Export","type":"Story"}],
            "commits_without_key":[{"message":"bump","repo":"P/r"}]
        }));
        assert!(draft.contains("## Story") && draft.contains("- ABC-1 Export"));
        assert!(draft.contains("Other changes") && draft.contains("bump"));
    }

    #[test]
    fn submit_requires_every_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let input = json!({"issues":[{"key":"ABC-1","summary":"s","type":"Story"}],"commits":[]});
        let run = store.create(&input).unwrap();
        let result = run.dir.join("result.json");
        std::fs::write(&result, r#"{"version":1,"notes_md":"nothing"}"#).unwrap();
        assert!(
            store
                .submit(&run.id, None)
                .unwrap_err()
                .to_string()
                .contains("ABC-1")
        );
        std::fs::write(
            &result,
            r#"{"version":1,"notes_md":"- ABC-1 export added"}"#,
        )
        .unwrap();
        let done = store.submit("latest", None).unwrap();
        assert_eq!(done.status, "done");
        assert!(run.dir.join("release-notes.md").is_file());
    }
}
