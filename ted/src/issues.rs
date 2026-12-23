//! A short Jira list for the daemon UI: only main tasks, with sub-tasks folded
//! into their parent so the parent's status is what the user sees.

use crate::config::JiraListConfig;
use crate::radar_bridge::{RadarBridge, ReadRequest, valid_identifier, valid_issue_key};
use anyhow::{Result, bail};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};

pub const LIST_FIELDS: &str = "summary,status,issuetype,parent,priority,updated";

/// The sprint a task is in, with its end time (`end` is Jira's timestamp, empty if unknown).
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Sprint {
    pub name: String,
    pub state: String,
    pub end: String,
}

/// Reads the sprint field: Jira Cloud gives objects, Jira Server gives
/// `...Sprint@1[id=1,state=ACTIVE,name=S1,endDate=2026-12-20T10:00:00.000Z,...]` strings.
/// The active sprint wins; otherwise the last one listed.
pub fn sprint_from(value: &Value) -> Option<Sprint> {
    let parse = |v: &Value| -> Option<Sprint> {
        if v.is_object() {
            return Some(Sprint {
                name: text(&v["name"]),
                state: text(&v["state"]).to_uppercase(),
                end: text(&v["endDate"]),
            });
        }
        let raw = v.as_str()?;
        let inner = raw
            .split_once('[')
            .map_or(raw, |(_, rest)| rest.trim_end_matches(']'));
        let pick = |name: &str| {
            inner
                .split(',')
                .find_map(|kv| kv.trim().strip_prefix(&format!("{name}=")))
                .filter(|v| *v != "<null>")
                .unwrap_or_default()
                .to_string()
        };
        Some(Sprint {
            name: pick("name"),
            state: pick("state").to_uppercase(),
            end: pick("endDate"),
        })
    };
    let all: Vec<Sprint> = value.as_array()?.iter().filter_map(parse).collect();
    all.iter()
        .find(|s| s.state == "ACTIVE")
        .or(all.last())
        .cloned()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MainTask {
    pub key: String,
    /// Browser link derived from the Jira REST self URL, not a configured hostname guess.
    pub browse_url: Option<String>,
    pub summary: String,
    pub status: String,
    pub status_category: String,
    pub issue_type: String,
    pub priority: String,
    /// Latest `updated` of the task or any of the user's sub-tasks under it (Jira timestamp).
    pub updated: String,
    /// The user's own sub-tasks under this main task, in Jira's order.
    pub children: Vec<Child>,
    /// Current sprint (configurable Jira field, see `[jira] sprint_field`).
    pub sprint: Option<Sprint>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Child {
    pub key: String,
    pub browse_url: Option<String>,
    pub summary: String,
    pub status: String,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// Jira returns an absolute `self` REST URL. Keep the instance/context path,
/// replace only the known issue endpoint, and reject credentials or unsafe schemes.
fn browse_url(self_url: &Value, key: &str) -> Option<String> {
    if !valid_issue_key(key) {
        return None;
    }
    let mut url = tauri::Url::parse(self_url.as_str()?).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let segments: Vec<_> = url.path_segments()?.collect();
    if segments.len() < 5 {
        return None;
    }
    let tail = &segments[segments.len() - 5..];
    if tail[0] != "rest"
        || tail[1] != "api"
        || !matches!(tail[2], "2" | "3" | "latest")
        || tail[3] != "issue"
        || tail[4].is_empty()
    {
        return None;
    }
    url.path_segments_mut()
        .ok()?
        .pop()
        .pop()
        .pop()
        .pop()
        .pop()
        .push("browse")
        .push(key);
    Some(url.into())
}

fn task_from(key: &str, fields: &Value, self_url: &Value, sprint_field: &str) -> MainTask {
    MainTask {
        key: key.to_string(),
        browse_url: browse_url(self_url, key),
        summary: text(&fields["summary"]),
        status: text(&fields["status"]["name"]),
        status_category: text(&fields["status"]["statusCategory"]["key"]),
        issue_type: text(&fields["issuetype"]["name"]),
        priority: text(&fields["priority"]["name"]),
        updated: text(&fields["updated"]),
        children: Vec::new(),
        sprint: if sprint_field.is_empty() {
            None
        } else {
            sprint_from(&fields[sprint_field])
        },
    }
}

/// Jira timestamps share one format and offset per server, so string order is time order.
fn touch(task: &mut MainTask, updated: &str) {
    if updated > task.updated.as_str() {
        task.updated = updated.to_string();
    }
}

/// Fills what a parent stub (from a sub-task's `parent` field) left empty.
fn merge(task: &mut MainTask, full: MainTask) {
    for (slot, value) in [
        (&mut task.summary, full.summary),
        (&mut task.status, full.status),
        (&mut task.status_category, full.status_category),
        (&mut task.issue_type, full.issue_type),
        (&mut task.priority, full.priority),
    ] {
        if slot.is_empty() {
            *slot = value;
        }
    }
    if task.browse_url.is_none() {
        task.browse_url = full.browse_url;
    }
    if task.sprint.is_none() {
        task.sprint = full.sprint;
    }
    touch(task, &full.updated);
}

/// Folds a Jira search result into main tasks, keeping the search order.
pub fn main_tasks(search: &Value, sprint_field: &str) -> Vec<MainTask> {
    let mut tasks: Vec<MainTask> = Vec::new();
    for issue in search["issues"].as_array().into_iter().flatten() {
        let Some(key) = issue["key"].as_str() else {
            continue;
        };
        let fields = &issue["fields"];
        let parent = &fields["parent"];
        let is_subtask = fields["issuetype"]["subtask"] == true;
        match parent["key"].as_str().filter(|_| is_subtask) {
            Some(parent_key) => {
                let index = match tasks.iter().position(|t| t.key == parent_key) {
                    Some(index) => index,
                    None => {
                        let mut task =
                            task_from(parent_key, &parent["fields"], &parent["self"], sprint_field);
                        if task.browse_url.is_none() {
                            task.browse_url = browse_url(&issue["self"], parent_key);
                        }
                        tasks.push(task);
                        tasks.len() - 1
                    }
                };
                touch(
                    &mut tasks[index],
                    fields["updated"].as_str().unwrap_or_default(),
                );
                if tasks[index].sprint.is_none() && !sprint_field.is_empty() {
                    tasks[index].sprint = sprint_from(&fields[sprint_field]);
                }
                tasks[index].children.push(Child {
                    key: key.to_string(),
                    browse_url: browse_url(&issue["self"], key),
                    summary: text(&fields["summary"]),
                    status: text(&fields["status"]["name"]),
                });
            }
            None => match tasks.iter_mut().find(|t| t.key == key) {
                Some(existing) => merge(
                    existing,
                    task_from(key, fields, &issue["self"], sprint_field),
                ),
                None => tasks.push(task_from(key, fields, &issue["self"], sprint_field)),
            },
        }
    }
    tasks
}

pub async fn list(bridge: &RadarBridge<'_>, cfg: &JiraListConfig) -> Result<Vec<MainTask>> {
    let fields = if cfg.sprint_field.is_empty() {
        LIST_FIELDS.to_string()
    } else {
        format!("{LIST_FIELDS},{}", cfg.sprint_field)
    };
    let data = bridge
        .read(ReadRequest::JiraSearch {
            jql: &cfg.jql,
            fields: &fields,
            limit: cfg.limit,
        })
        .await?;
    Ok(main_tasks(&data, &cfg.sprint_field))
}

/// Details of one issue, trimmed to what the UI shows.
pub async fn detail(bridge: &RadarBridge<'_>, key: &str) -> Result<Value> {
    if !valid_issue_key(key) {
        bail!("Invalid Jira issue key");
    }
    let data = bridge.read(ReadRequest::JiraIssue { key }).await?;
    Ok(trim_detail(&data))
}

/// At most this many issues (a main task and its sub-tasks) are looked up per request.
pub const MAX_DEV_KEYS: usize = 20;
const DEV_PARALLELISM: usize = 4;

/// A pull request linked to a task or one of its sub-tasks.
#[derive(Debug, Serialize, PartialEq)]
pub struct DevPr {
    pub project: String,
    pub repo: String,
    pub id: u64,
    pub title: String,
    /// OPEN, MERGED or DECLINED.
    pub status: String,
    pub author: String,
    pub from: String,
    pub to: String,
    pub updated: String,
    pub url: String,
    /// Which of the looked-up issues this PR is linked to.
    pub issues: Vec<String>,
    /// False when the Bitbucket address could not be resolved to a project and repository
    /// ted can ask radar for; the PR is then only listed.
    pub can_diff: bool,
}

#[derive(Debug, Serialize, Default)]
pub struct DevReport {
    pub prs: Vec<DevPr>,
    pub warnings: Vec<String>,
}

/// Merges per-issue radar results into one list: a PR linked to several issues appears
/// once, newest first (Jira timestamps share one format, so string order is time order).
pub fn merge_dev_prs(results: &[(String, Value)]) -> Vec<DevPr> {
    let mut prs: Vec<DevPr> = Vec::new();
    for (issue, data) in results {
        for pr in data["pull_requests"].as_array().into_iter().flatten() {
            let (Some(id), url) = (pr["id"].as_u64(), text(&pr["url"])) else {
                continue;
            };
            let (project, repo) = (text(&pr["project"]), text(&pr["repo"]));
            let same = |p: &DevPr| {
                if project.is_empty() || repo.is_empty() {
                    !url.is_empty() && p.url == url
                } else {
                    p.project == project && p.repo == repo && p.id == id
                }
            };
            if let Some(existing) = prs.iter_mut().find(|p| same(p)) {
                if !existing.issues.contains(issue) {
                    existing.issues.push(issue.clone());
                }
                continue;
            }
            let can_diff = valid_identifier(&project) && valid_identifier(&repo);
            prs.push(DevPr {
                project,
                repo,
                id,
                title: text(&pr["title"]),
                status: text(&pr["status"]),
                author: text(&pr["author"]),
                from: text(&pr["from"]),
                to: text(&pr["to"]),
                updated: text(&pr["updated"]),
                url,
                issues: vec![issue.clone()],
                can_diff,
            });
        }
    }
    prs.sort_by(|a, b| b.updated.cmp(&a.updated));
    prs
}

/// Pull requests of the given issues (a main task and its sub-tasks). One failing
/// lookup becomes a warning; when every lookup fails the error is returned.
pub async fn dev(bridge: &RadarBridge<'_>, keys: &[String]) -> Result<DevReport> {
    let mut unique: Vec<&String> = Vec::new();
    for key in keys {
        if !valid_issue_key(key) {
            bail!("Invalid Jira issue key");
        }
        if !unique.contains(&key) {
            unique.push(key);
        }
    }
    if unique.is_empty() || unique.len() > MAX_DEV_KEYS {
        bail!("Between 1 and {MAX_DEV_KEYS} issue keys are expected");
    }
    let unique: Vec<String> = unique.into_iter().cloned().collect();
    let lookups = futures_util::stream::iter(unique.into_iter().map(|key| async move {
        let result = bridge.read(ReadRequest::JiraPrs { key: &key }).await;
        (key, result)
    }))
    .buffer_unordered(DEV_PARALLELISM)
    .collect::<Vec<_>>()
    .await;
    let mut results = Vec::new();
    let mut warnings = Vec::new();
    let mut first_error = None;
    for (key, result) in lookups {
        match result {
            Ok(data) => results.push((key, data)),
            Err(err) => {
                warnings.push(format!("{key}: {err:#}"));
                first_error.get_or_insert(err);
            }
        }
    }
    if results.is_empty()
        && let Some(err) = first_error
    {
        return Err(err);
    }
    Ok(DevReport {
        prs: merge_dev_prs(&results),
        warnings,
    })
}

pub fn trim_detail(data: &Value) -> Value {
    let fields = &data["fields"];
    let subtasks: Vec<Value> = fields["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            json!({
                "key": s["key"],
                "browse_url": s["key"].as_str().and_then(|key| browse_url(&s["self"], key).or_else(|| browse_url(&data["self"], key))),
                "summary": s["fields"]["summary"],
                "status": s["fields"]["status"]["name"],
            })
        })
        .collect();
    let comments: Vec<Value> = fields["comment"]["comments"]
        .as_array()
        .map(|all| {
            all.iter()
                .rev()
                .take(5)
                .map(|c| {
                    json!({
                        "author": c["author"]["displayName"],
                        "created": c["created"],
                        "body": c["body"],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "key": data["key"],
        "browse_url": data["key"].as_str().and_then(|key| browse_url(&data["self"], key)),
        "summary": fields["summary"],
        "status": fields["status"]["name"],
        "status_category": fields["status"]["statusCategory"]["key"],
        "priority": fields["priority"]["name"],
        "assignee": fields["assignee"]["displayName"],
        "reporter": fields["reporter"]["displayName"],
        "updated": fields["updated"],
        "description": fields["description"],
        "parent": if fields["parent"].is_object() {
            json!({
                "key": fields["parent"]["key"],
                "summary": fields["parent"]["fields"]["summary"],
                "status": fields["parent"]["fields"]["status"]["name"],
            })
        } else {
            Value::Null
        },
        "subtasks": subtasks,
        "comments": comments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jira_browse_url_preserves_context_and_refuses_unsafe_urls() {
        assert_eq!(
            browse_url(
                &json!("https://jira.example:8443/context/rest/api/2/issue/234"),
                "DEMO-1"
            )
            .as_deref(),
            Some("https://jira.example:8443/context/browse/DEMO-1")
        );
        assert_eq!(
            browse_url(
                &json!("https://jira.example/rest/api/3/issue/DEMO-1"),
                "DEMO-1"
            )
            .as_deref(),
            Some("https://jira.example/browse/DEMO-1")
        );
        for url in [
            "javascript:alert(1)",
            "https://secret:pw@jira.example/rest/api/2/issue/123",
            "https://jira.example/rest/api/2/issue/123?token=secret",
            "https://jira.example/wrong/route",
            "https://jira.example/rest/api/2/issue/123/extra",
        ] {
            assert!(browse_url(&json!(url), "DEMO-1").is_none());
        }
        assert!(
            browse_url(
                &json!("https://jira.example/rest/api/2/issue/123"),
                "../bad"
            )
            .is_none()
        );
        let search = json!({"issues":[{"key":"DEMO-2","self":"https://jira.example/context/rest/api/2/issue/234","fields":{"issuetype":{"subtask":true},"parent":{"key":"DEMO-1","fields":{"summary":"Parent"}}}}]});
        let tasks = main_tasks(&search, "");
        assert_eq!(
            tasks[0].browse_url.as_deref(),
            Some("https://jira.example/context/browse/DEMO-1")
        );
        assert_eq!(
            tasks[0].children[0].browse_url.as_deref(),
            Some("https://jira.example/context/browse/DEMO-2")
        );
        let detail = trim_detail(
            &json!({"key":"DEMO-1","self":"https://jira.example/context/rest/api/2/issue/123","fields":{"subtasks":[{"key":"DEMO-2","fields":{}}]}}),
        );
        assert_eq!(
            detail["browse_url"],
            "https://jira.example/context/browse/DEMO-1"
        );
        assert_eq!(
            detail["subtasks"][0]["browse_url"],
            "https://jira.example/context/browse/DEMO-2"
        );
    }

    #[test]
    fn subtasks_fold_into_their_parent_and_order_is_kept() {
        let search = json!({ "issues": [
            { "key": "P-11", "fields": {
                "summary": "Backend part", "status": { "name": "In Progress" },
                "issuetype": { "name": "Sub-task", "subtask": true },
                "parent": { "key": "P-10", "fields": {
                    "summary": "Checkout", "status": { "name": "Development", "statusCategory": { "key": "indeterminate" } },
                    "issuetype": { "name": "Story" }, "priority": { "name": "High" } } } } },
            { "key": "P-20", "fields": {
                "summary": "Bug", "status": { "name": "Open" },
                "issuetype": { "name": "Bug", "subtask": false } } },
            { "key": "P-12", "fields": {
                "summary": "UI part", "status": { "name": "Open" },
                "issuetype": { "name": "Sub-task", "subtask": true },
                "parent": { "key": "P-10", "fields": { "summary": "Checkout" } } } },
            { "key": "P-10", "fields": { "summary": "Checkout", "issuetype": { "name": "Story" },
                "updated": "2026-12-14T09:00:00.000+0300" } }
        ]});
        let tasks = main_tasks(&search, "customfield_10020");
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].key, "P-10");
        assert_eq!(tasks[0].status, "Development");
        assert_eq!(tasks[0].children.len(), 2);
        assert_eq!(tasks[0].children[1].key, "P-12");
        assert_eq!(tasks[1].key, "P-20");
        assert!(tasks[1].children.is_empty());
        assert_eq!(tasks[0].issue_type, "Story");
        assert_eq!(tasks[0].updated, "2026-12-14T09:00:00.000+0300");
    }

    #[test]
    fn parent_stub_is_completed_and_updated_follows_newest_subtask() {
        let search = json!({ "issues": [
            { "key": "P-11", "fields": {
                "summary": "Part", "updated": "2026-12-15T10:00:00.000+0300",
                "issuetype": { "name": "Sub-task", "subtask": true },
                "parent": { "key": "P-10", "fields": { "summary": "Checkout" } } } },
            { "key": "P-10", "fields": { "summary": "Checkout", "issuetype": { "name": "Bug" },
                "status": { "name": "Open", "statusCategory": { "key": "new" } },
                "updated": "2026-12-01T10:00:00.000+0300" } }
        ]});
        let tasks = main_tasks(&search, "customfield_10020");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].issue_type, "Bug");
        assert_eq!(tasks[0].status_category, "new");
        assert_eq!(tasks[0].updated, "2026-12-15T10:00:00.000+0300");
    }

    #[test]
    fn dev_prs_are_deduplicated_across_issues_and_sorted_newest_first() {
        let pr = |id: u64, updated: &str| {
            json!({ "id": id, "project": "CORE", "repo": "pay", "title": "t", "status": "MERGED",
                    "updated": updated, "url": format!("https://h/projects/CORE/repos/pay/pull-requests/{id}") })
        };
        let results = vec![
            (
                "P-10".to_string(),
                json!({ "pull_requests": [pr(1, "2026-12-01"), pr(2, "2026-12-10")] }),
            ),
            (
                "P-11".to_string(),
                json!({ "pull_requests": [pr(1, "2026-12-01"),
                { "id": 5, "title": "odd", "url": "https://h/odd", "updated": "2026-12-12" }] }),
            ),
        ];
        let prs = merge_dev_prs(&results);
        assert_eq!(prs.iter().map(|p| p.id).collect::<Vec<_>>(), [5, 2, 1]);
        assert!(!prs[0].can_diff);
        assert!(prs[2].can_diff);
        assert_eq!(prs[2].issues, ["P-10", "P-11"]);
    }

    #[test]
    fn detail_keeps_status_parent_subtasks_and_last_comments() {
        let data = json!({ "key": "P-11", "fields": {
            "summary": "Backend part", "status": { "name": "In Progress" },
            "parent": { "key": "P-10", "fields": { "summary": "Checkout", "status": { "name": "Development" } } },
            "subtasks": [{ "key": "P-13", "fields": { "summary": "x", "status": { "name": "Done" } } }],
            "comment": { "comments": [{ "body": "old" }, { "body": "new" }] }
        }});
        let out = trim_detail(&data);
        assert_eq!(out["parent"]["status"], "Development");
        assert_eq!(out["subtasks"][0]["status"], "Done");
        assert_eq!(out["comments"][0]["body"], "new");
    }

    #[test]
    fn sprint_is_read_from_cloud_objects_and_server_strings() {
        let cloud = json!([{"name": "S1", "state": "closed", "endDate": "2026-12-01"}, {"name": "S2", "state": "active", "endDate": "2026-12-20T10:00:00.000Z"}]);
        let got = sprint_from(&cloud).unwrap();
        assert_eq!((got.name.as_str(), got.state.as_str()), ("S2", "ACTIVE"));
        let server = json!([
            "com.atlassian.greenhopper.service.sprint.Sprint@1[id=3,state=ACTIVE,name=Sprint 9,startDate=a,endDate=2026-12-20T10:00:00.000Z,completeDate=<null>]"
        ]);
        let got = sprint_from(&server).unwrap();
        assert_eq!(
            (got.name.as_str(), got.end.as_str()),
            ("Sprint 9", "2026-12-20T10:00:00.000Z")
        );
    }
}
