//! A short Jira list for the daemon UI: only main tasks, with sub-tasks folded
//! into their parent so the parent's status is what the user sees.

use crate::config::{JiraListConfig, JiraListFilter};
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

/// Only enabled labels/IDs are exposed in the work-list selector, never the JQL.
pub fn filters(cfg: &JiraListConfig) -> Value {
    json!({"filters": cfg.filters.iter().filter(|f| f.enabled).map(|f|
        json!({"id": f.id, "label": f.label})).collect::<Vec<_>>()})
}

#[derive(Debug, Serialize)]
pub struct FilteredTasks {
    /// Echo the selected stable view ID; clients can reject mismatched responses.
    pub filter: String,
    pub tasks: Vec<MainTask>,
}

fn filter_by_id<'a>(cfg: &'a JiraListConfig, id: &str) -> Result<&'a JiraListFilter> {
    cfg.validate_filters()?;
    cfg.filters
        .iter()
        .find(|f| f.id == id && f.enabled)
        .ok_or_else(|| anyhow::anyhow!("Unknown or disabled Jira list filter"))
}

/// Never interpret incomplete or unverifiable evidence as an empty match.
/// Current Radar returns explicit completeness; older Radar may supply an
/// exact total. Malformed/duplicate keys are a protocol failure, too.
fn complete_filter_search(data: &Value, limit: u32) -> Result<&Vec<Value>> {
    let rows = data["issues"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Invalid Jira filter response"))?;
    let count = rows.len() as u64;
    let total = data["total"].as_u64();
    if count > u64::from(limit)
        || data["complete"].as_bool() == Some(false)
        || !data["error"].is_null()
        || data["startAt"].as_u64().is_some_and(|n| n != 0)
        || total.is_some_and(|n| n != count)
        || (data["complete"].as_bool() != Some(true) && total != Some(count))
    {
        bail!("Jira filter results are incomplete or unknown; narrow the JQL or refresh Radar");
    }
    let mut keys = std::collections::HashSet::new();
    for issue in rows {
        if !issue["key"]
            .as_str()
            .is_some_and(|key| key.len() <= 80 && valid_issue_key(key) && keys.insert(key))
            || !issue["fields"].is_object()
        {
            bail!("Invalid or duplicate Jira filter issue");
        }
    }
    Ok(rows)
}

/// An exact, valid direct relation is needed for the parent predicate. A
/// genuinely standalone issue has no parent; a malformed sub-task relation is
/// not evidence of an absent parent.
fn parent_key(issue: &Value) -> Result<Option<&str>> {
    match issue["fields"]["issuetype"]["subtask"].as_bool() {
        Some(false) => return Ok(None),
        Some(true) => {}
        None => bail!("Jira filter child subtask status is unknown"),
    }
    let parent = &issue["fields"]["parent"];
    let key = parent["key"]
        .as_str()
        .filter(|k| k.len() <= 80 && valid_issue_key(k))
        .ok_or_else(|| anyhow::anyhow!("Invalid Jira filter parent key"))?;
    if issue["key"] == key {
        bail!("Jira filter self-parent relation");
    }
    Ok(Some(key))
}

fn parent_search_jql(predicate: &str, keys: &[&str]) -> Result<String> {
    if keys.is_empty()
        || keys.len() > 100
        || keys
            .iter()
            .any(|key| key.len() > 80 || !valid_issue_key(key))
    {
        bail!("Invalid Jira filter parent scope");
    }
    // The configured parent expression is a predicate, not an ORDER BY clause.
    // Jira parses it; exact parent key membership is independently checked.
    Ok(format!("key in ({}) AND ({})", keys.join(","), predicate))
}

fn filtered_main_tasks(
    children: &[Value],
    parents: &[Value],
    sprint_field: &str,
) -> Result<Vec<MainTask>> {
    let scope: std::collections::HashSet<_> = children
        .iter()
        .map(parent_key)
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let mut parent_map = std::collections::HashMap::new();
    for parent in parents {
        let key = parent["key"]
            .as_str()
            .filter(|k| valid_issue_key(k))
            .ok_or_else(|| anyhow::anyhow!("Invalid Jira filter parent result"))?;
        if !scope.contains(key) || parent_map.insert(key, parent).is_some() {
            bail!("Jira filter parent result is outside the exact requested scope");
        }
    }
    let mut result: Vec<MainTask> = Vec::new();
    for child in children {
        let Some(key) = parent_key(child)? else {
            continue;
        };
        let Some(parent) = parent_map.get(key) else {
            continue;
        };
        let fields = &child["fields"];
        let entry = if let Some(i) = result.iter().position(|item| item.key == key) {
            &mut result[i]
        } else {
            result.push(task_from(
                key,
                &parent["fields"],
                &parent["self"],
                sprint_field,
            ));
            result.last_mut().expect("just inserted parent task")
        };
        touch(entry, fields["updated"].as_str().unwrap_or_default());
        let child_key = child["key"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid Jira filter child key"))?;
        entry.children.push(Child {
            key: child_key.to_owned(),
            browse_url: browse_url(&child["self"], child_key),
            summary: text(&fields["summary"]),
            status: text(&fields["status"]["name"]),
        });
    }
    Ok(result)
}

/// Bounded, read-only named list. Two searches at most, both using the same
/// configured Radar bridge. The parent query runs only after a complete child
/// result, and only for exact keys observed in that result. No automatic writes.
pub async fn list_filtered(
    bridge: &RadarBridge<'_>,
    cfg: &JiraListConfig,
    id: &str,
) -> Result<FilteredTasks> {
    let view = filter_by_id(cfg, id)?;
    let fields = if cfg.sprint_field.is_empty() {
        LIST_FIELDS.to_owned()
    } else {
        format!("{LIST_FIELDS},{}", cfg.sprint_field)
    };
    let tasks = tokio::time::timeout(std::time::Duration::from_secs(75), async {
        let child_data = bridge
            .read(ReadRequest::JiraSearch {
                jql: &view.jql,
                fields: &fields,
                limit: cfg.limit,
            })
            .await
            .map_err(|_| {
                anyhow::anyhow!("Jira child filter query failed; check its JQL and access")
            })?;
        let children = complete_filter_search(&child_data, cfg.limit)?;
        if view.parent_jql.trim().is_empty() {
            return Ok::<_, anyhow::Error>(main_tasks(&child_data, &cfg.sprint_field));
        }
        let keys: Vec<_> = children
            .iter()
            .map(parent_key)
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let jql = parent_search_jql(&view.parent_jql, &keys)?;
        let parent_limit = keys.len() as u32;
        let parent_data = bridge
            .read(ReadRequest::JiraSearch {
                jql: &jql,
                fields: &fields,
                limit: parent_limit,
            })
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "Jira parent filter query failed; use a parent predicate without ORDER BY"
                )
            })?;
        let parents = complete_filter_search(&parent_data, parent_limit)?;
        filtered_main_tasks(children, parents, &cfg.sprint_field)
    })
    .await
    .map_err(|_| anyhow::anyhow!("Jira list filter exceeded its bounded deadline"))??;
    Ok(FilteredTasks {
        filter: id.to_owned(),
        tasks,
    })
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

    fn filtered_child(key: &str, parent: &str, subtask: bool) -> Value {
        json!({"key":key,"fields":{"summary":"Child","issuetype":{"subtask":subtask},
            "parent":{"key":parent},"status":{"name":"Development"}}})
    }

    #[test]
    fn named_parent_query_joins_only_exact_subtask_parents_in_child_order() {
        let children = vec![
            filtered_child("DEMO-3", "DEMO-1", true),
            filtered_child("DEMO-4", "DEMO-2", true),
            filtered_child("DEMO-5", "DEMO-1", true),
            filtered_child("DEMO-6", "DEMO-1", false),
        ];
        let parents = vec![json!({"key":"DEMO-1","fields":{"summary":"Story in Test",
            "status":{"name":"Test"},"issuetype":{"name":"Story"}}})];
        let tasks = filtered_main_tasks(&children, &parents, "").unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].status, "Test");
        assert_eq!(
            tasks[0]
                .children
                .iter()
                .map(|c| c.key.as_str())
                .collect::<Vec<_>>(),
            ["DEMO-3", "DEMO-5"]
        );
        assert!(
            filtered_main_tasks(&children, &[json!({"key":"DEMO-9","fields":{}})], "").is_err()
        );
        assert!(parent_search_jql("status=Test", &["DEMO-1) OR project=OTHER"]).is_err());
        assert_eq!(
            parent_search_jql("status=Test", &["DEMO-1", "DEMO-2"]).unwrap(),
            "key in (DEMO-1,DEMO-2) AND (status=Test)"
        );
        assert!(parent_key(&filtered_child("DEMO-3", "../../private", true)).is_err());
        assert!(
            parent_key(&json!({"key":"DEMO-3","fields":{"issuetype":{"subtask":true}}})).is_err()
        );
        assert!(parent_key(&json!({"key":"DEMO-3","fields":{"parent":{"key":"DEMO-1"}}})).is_err());
    }

    #[test]
    fn unknown_partial_or_malformed_results_are_not_empty_matches() {
        assert!(complete_filter_search(&json!({"issues":[]}), 2).is_err());
        assert!(
            complete_filter_search(&json!({"issues":[],"complete":false,"total":4}), 2).is_err()
        );
        assert!(
            complete_filter_search(&json!({"issues":[],"complete":true,"total":4}), 2).is_err()
        );
        assert!(
            complete_filter_search(&json!({"issues":[],"error":"page failed","total":0}), 2)
                .is_err()
        );
        assert!(complete_filter_search(&json!({"issues":[{"key":"DEMO-1","fields":{}},{"key":"DEMO-1","fields":{}}],"complete":true}),2).is_err());
        assert!(
            complete_filter_search(&json!({"issues":[],"complete":true,"total":0}), 2)
                .unwrap()
                .is_empty()
        );
        assert!(
            complete_filter_search(&json!({"issues":[],"total":0}), 2)
                .unwrap()
                .is_empty()
        );
    }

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
