//! A short Jira list for the daemon UI: only main tasks, with sub-tasks folded
//! into their parent so the parent's status is what the user sees.

use crate::config::JiraListConfig;
use crate::radar_bridge::{RadarBridge, ReadRequest, valid_issue_key};
use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::{Value, json};

pub const LIST_FIELDS: &str = "summary,status,issuetype,parent,priority,updated";

#[derive(Debug, Serialize, PartialEq)]
pub struct MainTask {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: String,
    pub issue_type: String,
    pub priority: String,
    /// Latest `updated` of the task or any of the user's sub-tasks under it (Jira timestamp).
    pub updated: String,
    /// The user's own sub-tasks under this main task, in Jira's order.
    pub children: Vec<Child>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Child {
    pub key: String,
    pub summary: String,
    pub status: String,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn task_from(key: &str, fields: &Value) -> MainTask {
    MainTask {
        key: key.to_string(),
        summary: text(&fields["summary"]),
        status: text(&fields["status"]["name"]),
        status_category: text(&fields["status"]["statusCategory"]["key"]),
        issue_type: text(&fields["issuetype"]["name"]),
        priority: text(&fields["priority"]["name"]),
        updated: text(&fields["updated"]),
        children: Vec::new(),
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
    touch(task, &full.updated);
}

/// Folds a Jira search result into main tasks, keeping the search order.
pub fn main_tasks(search: &Value) -> Vec<MainTask> {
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
                        tasks.push(task_from(parent_key, &parent["fields"]));
                        tasks.len() - 1
                    }
                };
                touch(
                    &mut tasks[index],
                    fields["updated"].as_str().unwrap_or_default(),
                );
                tasks[index].children.push(Child {
                    key: key.to_string(),
                    summary: text(&fields["summary"]),
                    status: text(&fields["status"]["name"]),
                });
            }
            None => match tasks.iter_mut().find(|t| t.key == key) {
                Some(existing) => merge(existing, task_from(key, fields)),
                None => tasks.push(task_from(key, fields)),
            },
        }
    }
    tasks
}

pub async fn list(bridge: &RadarBridge<'_>, cfg: &JiraListConfig) -> Result<Vec<MainTask>> {
    let data = bridge
        .read(ReadRequest::JiraSearch {
            jql: &cfg.jql,
            fields: LIST_FIELDS,
            limit: cfg.limit,
        })
        .await?;
    Ok(main_tasks(&data))
}

/// Details of one issue, trimmed to what the UI shows.
pub async fn detail(bridge: &RadarBridge<'_>, key: &str) -> Result<Value> {
    if !valid_issue_key(key) {
        bail!("Invalid Jira issue key");
    }
    let data = bridge.read(ReadRequest::JiraIssue { key }).await?;
    Ok(trim_detail(&data))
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
        let tasks = main_tasks(&search);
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
        let tasks = main_tasks(&search);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].issue_type, "Bug");
        assert_eq!(tasks[0].status_category, "new");
        assert_eq!(tasks[0].updated, "2026-12-15T10:00:00.000+0300");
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
}
