//! PR gate: approves PRs waiting for your review when a configured rule says
//! `auto_approve` (e.g. every PR into `epic/*`).
//!
//! Rules are `[[pr_gate.rules]]` in ted.toml (same format as `ted pr evaluate`
//! policies, first match wins). Approval itself goes through radar's checked
//! `bb approve`, which refuses closed, draft or own PRs, merge conflicts and
//! failed or running builds; such PRs are retried on the next run. Nothing is
//! declined and no comment is posted.

use crate::pr_policy::{
    ChangeStats, Comment, Decision, PrPolicy, PrSnapshot, RuleDecision, RuleSpec,
};
use crate::radar_bridge::{RadarBridge, ReadRequest};
use anyhow::{Context, Result, bail};
use chrono::{Datelike, Local, NaiveTime, Timelike, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const HISTORY: usize = 100;

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct PrGateConfig {
    /// Default of the UI switch; the daemon runs the gate only while it is on.
    pub enabled: bool,
    /// How often the daemon checks PRs waiting for your review.
    pub interval_minutes: u32,
    /// ISO weekdays (1=Monday, 7=Sunday) for automatic approval.
    pub workdays: Vec<u8>,
    /// Local wall-clock start (inclusive).
    pub poll_window_start: String,
    /// Local wall-clock end (exclusive); 24:00 denotes the end of that day.
    pub poll_window_end: String,
    /// Desktop notification after an automatic approval (or a new failure).
    pub notify: bool,
    /// PRs read per run (Bitbucket dashboard, role reviewer).
    pub limit: u32,
    /// Evaluated in order; the first matching rule decides.
    pub rules: Vec<RuleSpec>,
}

impl Default for PrGateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 5,
            workdays: vec![1, 2, 3, 4, 5],
            poll_window_start: "08:00".into(),
            poll_window_end: "24:00".into(),
            notify: true,
            limit: 50,
            rules: Vec::new(),
        }
    }
}

impl PrGateConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=240).contains(&self.interval_minutes) || !(1..=100).contains(&self.limit) {
            bail!("pr_gate.interval_minutes must be 1..240 and pr_gate.limit 1..100");
        }
        self.window()?;
        PrPolicy::from_rules(self.rules.clone()).context("Invalid [[pr_gate.rules]]")?;
        if self.enabled
            && !self
                .rules
                .iter()
                .any(|r| r.decision == RuleDecision::AutoApprove)
        {
            bail!("pr_gate.enabled needs at least one auto_approve rule");
        }
        Ok(())
    }

    fn window(&self) -> Result<(u32, u32)> {
        if self.workdays.is_empty() || self.workdays.iter().any(|day| !(1..=7).contains(day)) {
            bail!("pr_gate.workdays must list ISO weekdays 1-7");
        }
        let parse = |value: &str| -> Result<u32> {
            let time = NaiveTime::parse_from_str(value, "%H:%M")
                .context("pr_gate poll window must use HH:MM (local time)")?;
            if time.format("%H:%M").to_string() != value {
                bail!("pr_gate poll window must use HH:MM (local time)");
            }
            Ok(time.num_seconds_from_midnight())
        };
        let start = parse(&self.poll_window_start)?;
        let end = if self.poll_window_end == "24:00" {
            24 * 60 * 60
        } else {
            parse(&self.poll_window_end)?
        };
        if start >= end {
            bail!("pr_gate.poll_window_start must be before poll_window_end");
        }
        Ok((start, end))
    }

    pub fn allowed_at(&self, day: Weekday, time: NaiveTime) -> bool {
        self.workdays.contains(&(day.number_from_monday() as u8))
            && self.window().is_ok_and(|(start, end)| {
                let seconds = time.num_seconds_from_midnight();
                start <= seconds && seconds < end
            })
    }

    pub fn allowed_now(&self) -> bool {
        let now = Local::now();
        self.allowed_at(now.weekday(), now.time())
    }

    pub(crate) fn require_allowed_now(&self) -> Result<()> {
        if !self.allowed_now() {
            bail!(
                "Otomatik PR onayı zaman aralığı dışında (yerel saat {}–{}; günler {:?}). Tekil manuel onay kullanılabilir.",
                self.poll_window_start,
                self.poll_window_end,
                self.workdays
            );
        }
        Ok(())
    }

    pub fn has_auto_rules(&self) -> bool {
        self.rules
            .iter()
            .any(|r| r.decision == RuleDecision::AutoApprove)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    /// Approved by you (by TED now or earlier, or by hand).
    Approved,
    /// Matches an auto_approve rule, but radar's checks did not pass yet.
    Waiting,
    /// Dry run: would be approved.
    WouldApprove,
    /// Matches a review rule: left for you.
    Review,
    /// Matches a rule but is skipped (draft, own PR, ...) or blocked by limits.
    Skipped,
    /// radar could not be run for this PR.
    Failed,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GateItem {
    pub project: String,
    pub repo: String,
    pub id: u64,
    pub title: String,
    pub author: String,
    pub from: String,
    pub to: String,
    pub url: String,
    pub commit: String,
    pub rule: Option<String>,
    pub status: ItemStatus,
    pub message: String,
    /// When TED approved this PR.
    #[serde(default)]
    pub approved_at: Option<String>,
}

impl GateItem {
    fn key(&self) -> String {
        format!("{}/{}/{}", self.project, self.repo, self.id)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct HistoryEntry {
    pub at: String,
    pub project: String,
    pub repo: String,
    pub id: u64,
    pub title: String,
    pub to: String,
    pub approved: bool,
    pub message: String,
    /// Added for provenance; older entries prove only a historical gate result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_commit: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct GateState {
    pub checked_at: Option<String>,
    pub dry_run: bool,
    pub items: Vec<GateItem>,
    pub history: Vec<HistoryEntry>,
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("pr-gate.json"),
        }
    }

    pub fn load(&self) -> GateState {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Caller holds the common cross-process claim; no concurrent gate save.
    pub fn record_manual(
        &self,
        identity: &crate::pr_approval::Identity,
        verified: bool,
    ) -> Result<()> {
        let mut state = self.load_strict()?;
        state.history.insert(
            0,
            HistoryEntry {
                at: Local::now().to_rfc3339(),
                project: identity.project.clone(),
                repo: identity.repo.clone(),
                id: identity.pr,
                title: String::new(),
                to: identity.to.clone(),
                approved: verified,
                message: if verified {
                    "TED manuel onay"
                } else {
                    "TED manuel gönderim; commit kanıtı yok"
                }
                .into(),
                source: Some(if verified { "manual" } else { "unverified" }.into()),
                commit: verified.then(|| identity.source.clone()),
                reviewer: Some(identity.actor.clone()),
                target_commit: verified.then(|| identity.target.clone()),
            },
        );
        state.history.truncate(HISTORY);
        self.save(&state)
    }

    fn load_strict(&self) -> Result<GateState> {
        crate::pr_approval::regular_or_missing(&self.path)?;
        match std::fs::read_to_string(&self.path) {
            Ok(s) => Ok(serde_json::from_str(&s)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(GateState::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, state: &GateState) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("Cannot create {}", dir.display()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        crate::pr_approval::regular_or_missing(&self.path)?;
        crate::pr_approval::regular_or_missing(&tmp)?;
        std::fs::write(&tmp, serde_json::to_vec_pretty(state)?)
            .with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("Cannot write {}", self.path.display()))
    }
}

/// What a run changed, for notifications.
#[derive(Debug, Default)]
pub struct Outcome {
    pub approved: Vec<String>,
    pub failed: Vec<String>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// The checked approval endpoint also returns approved=true when the account
/// was already approved. Only its actual write receipt proves a TED action.
fn performed_auto_approval(report: &Value) -> bool {
    report["approved"] == true
        && report["dispatched"] == true
        && report["revision_verified"] == true
        && report["validation"]["already_approved"] == false
        && report.get("result").is_some()
}

/// Failed radar checks as one line, e.g. "Build: 1 çalışıyor; Conflict var".
fn failed_checks(report: &Value) -> String {
    let fails: Vec<String> = report["validation"]["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"] == "fail")
        .map(|c| text(&c["detail"]))
        .filter(|d| !d.is_empty())
        .collect();
    if fails.is_empty() {
        report["message"]
            .as_str()
            .unwrap_or("Onaylanmadı")
            .to_string()
    } else {
        fails.join("; ")
    }
}

/// PR comments (and replies) written after the last push to the source
/// branch, oldest first, from Bitbucket activities (newest first).
pub fn comments_since_last_push(data: &Value) -> Vec<Comment> {
    let activities = data["activities"].as_array().cloned().unwrap_or_default();
    let last_push = activities
        .iter()
        .filter(|a| {
            a["action"] == "RESCOPED"
                && a["fromHash"].is_string()
                && a["fromHash"] != a["previousFromHash"]
        })
        .filter_map(|a| a["createdDate"].as_i64())
        .max()
        .unwrap_or(i64::MIN);
    fn walk(c: &Value, after: i64, out: &mut Vec<(i64, Comment)>) {
        let at = c["createdDate"].as_i64().unwrap_or(0);
        if at > after {
            let user = &c["author"];
            out.push((
                at,
                Comment {
                    authors: [&user["slug"], &user["name"], &user["displayName"]]
                        .iter()
                        .filter_map(|v| v.as_str())
                        .map(str::to_string)
                        .collect(),
                    text: c["text"].as_str().unwrap_or_default().to_string(),
                },
            ));
        }
        for reply in c["comments"].as_array().into_iter().flatten() {
            walk(reply, after, out);
        }
    }
    let mut out = Vec::new();
    for a in &activities {
        if a["action"] == "COMMENTED" {
            walk(&a["comment"], last_push, &mut out);
        }
    }
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, c)| c).collect()
}

/// File and line counts of a Bitbucket PR diff.
pub fn change_stats(data: &Value) -> ChangeStats {
    let diffs = data["diffs"].as_array().cloned().unwrap_or_default();
    let mut stats = ChangeStats {
        complete: data["diffs"].is_array() && data["truncated"] != true,
        has_binary: false,
        files: diffs.len() as u64,
        added: 0,
        deleted: 0,
    };
    for d in &diffs {
        if d["truncated"] == true {
            stats.complete = false;
        }
        if d["binary"] == true {
            stats.has_binary = true;
        }
        for hunk in d["hunks"].as_array().into_iter().flatten() {
            if hunk["truncated"] == true {
                stats.complete = false;
            }
            for seg in hunk["segments"].as_array().into_iter().flatten() {
                let n = seg["lines"].as_array().map_or(0, Vec::len) as u64;
                match seg["type"].as_str() {
                    Some("ADDED") => stats.added += n,
                    Some("REMOVED") => stats.deleted += n,
                    _ => {}
                }
                if seg["truncated"] == true {
                    stats.complete = false;
                }
            }
        }
    }
    stats
}

/// Exact policy evidence used only for gate decisions. The generic read-only
/// comment/diff consumers remain unchanged, including their legacy shape.
#[derive(Debug, PartialEq, Eq)]
struct PolicyEvidence {
    comments: Option<Value>,
    diff: Option<Value>,
}

fn exact_comments(data: &Value, source: &str, target: &str) -> Result<Vec<Comment>> {
    anyhow::ensure!(
        data["exact_complete"] == true,
        "Complete activity evidence required"
    );
    let activities = data["activities"]
        .as_array()
        .context("Missing exact activities")?;
    let mut last_push = None;
    let mut last_target_push = None;
    for a in activities {
        let action = a["action"].as_str().context("Activity action missing")?;
        let at = a["createdDate"].as_i64().context("Activity date missing")?;
        if action == "RESCOPED" {
            let from = a["fromHash"]
                .as_str()
                .context("Rescope source hash missing")?;
            let previous = a["previousFromHash"]
                .as_str()
                .context("Rescope prior source hash missing")?;
            if from != previous {
                anyhow::ensure!(
                    !last_push.is_some_and(|(old, head)| at == old && from != head),
                    "Ambiguous source rescope order"
                );
                if last_push.is_none_or(|(old, _)| at > old) {
                    last_push = Some((at, from));
                }
            }
            match (a["toHash"].as_str(), a["previousToHash"].as_str()) {
                (Some(to), Some(prior)) if to != prior => {
                    anyhow::ensure!(
                        !last_target_push.is_some_and(|(old, head)| at == old && to != head),
                        "Ambiguous target rescope order"
                    );
                    if last_target_push.is_none_or(|(old, _)| at > old) {
                        last_target_push = Some((at, to));
                    }
                }
                (Some(_), Some(_)) | (None, None) => {}
                _ => anyhow::bail!("Incomplete target rescope evidence"),
            }
        }
    }
    if let Some((_, head)) = last_push {
        anyhow::ensure!(
            head == source,
            "Latest rescope does not match the exact source"
        );
    }
    if let Some((_, head)) = last_target_push {
        anyhow::ensure!(
            head == target,
            "Latest rescope does not match the exact target"
        );
    }
    let cutoff = last_push
        .map_or(i64::MIN, |(at, _)| at)
        .max(last_target_push.map_or(i64::MIN, |(at, _)| at));
    let mut out = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for a in activities {
        if a["createdDate"].as_i64().unwrap_or(i64::MIN) <= cutoff {
            continue;
        }
        let action = a["action"].as_str().unwrap_or_default();
        if action.starts_with("COMMENT") {
            // Activity streams retain past comment events after edits/deletes.
            // Without a trusted current-comment reconstruction, do not turn
            // historic text into authorization. Fresh clean ADDED only.
            anyhow::ensure!(
                action == "COMMENTED" && a["commentAction"] == "ADDED",
                "Changed or unknown comment activity; automatic approval needs fresh review evidence"
            );
            let c = &a["comment"];
            let id = c["id"].as_u64().context("Comment ID missing")?;
            let at = c["createdDate"].as_i64().context("Comment date missing")?;
            let text = c["text"].as_str().context("Comment text missing")?;
            let authors: Vec<String> = ["slug", "name", "displayName"]
                .iter()
                .filter_map(|k| c["author"][*k].as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            anyhow::ensure!(
                !authors.is_empty() && ids.insert(id) && at > cutoff,
                "Comment evidence malformed or repeated"
            );
            // Replies must have their own clean ADDED event. Do not reuse a
            // possibly historic embedded copy of a changed/deleted reply.
            out.push((
                at,
                Comment {
                    authors,
                    text: text.to_owned(),
                },
            ));
        }
    }
    out.sort_by_key(|(at, _)| *at);
    anyhow::ensure!(
        !out.windows(2).any(|p| p[0].0 == p[1].0),
        "Ambiguous comment event order"
    );
    Ok(out.into_iter().map(|(_, c)| c).collect())
}

fn exact_change_stats(data: &Value, source: &str) -> Result<ChangeStats> {
    anyhow::ensure!(
        data["_radar_cache"]["status"] != "stale"
            && data["toHash"] == source
            && data["truncated"] == false,
        "Exact complete diff/source evidence required"
    );
    let diffs = data["diffs"].as_array().context("Missing diff rows")?;
    for d in diffs {
        anyhow::ensure!(
            d["truncated"] != true && d["binary"] != true,
            "Incomplete or binary diff"
        );
        for h in d["hunks"].as_array().context("Missing diff hunks")? {
            anyhow::ensure!(h["truncated"] != true, "Incomplete diff hunk");
            for seg in h["segments"].as_array().context("Missing diff segments")? {
                anyhow::ensure!(
                    seg["truncated"] != true
                        && seg["lines"].is_array()
                        && matches!(seg["type"].as_str(), Some("ADDED" | "REMOVED" | "CONTEXT")),
                    "Incomplete diff segment"
                );
            }
        }
    }
    Ok(change_stats(data))
}

async fn exact_policy_snapshot(
    bridge: &RadarBridge<'_>,
    identity: &crate::pr_approval::Identity,
    needs_comments: bool,
    needs_stats: bool,
) -> Result<(PrSnapshot, PolicyEvidence)> {
    let p = &identity.project;
    let r = &identity.repo;
    let id = identity.pr;
    let raw = bridge
        .read(ReadRequest::BitbucketPr {
            project: p,
            repo: r,
            pr: id,
        })
        .await?;
    let pr = &raw["pull_request"];
    anyhow::ensure!(
        crate::pr_approval::Identity::from_pr(p, r, id, &identity.actor, pr)? == *identity,
        "PR changed before policy evidence"
    );
    let mut snapshot = PrSnapshot::from_bitbucket(pr, &identity.actor);
    let comments = if needs_comments {
        let data = bridge
            .read(ReadRequest::BitbucketCompleteActivities {
                project: p,
                repo: r,
                pr: id,
            })
            .await?;
        snapshot.set_comments(exact_comments(&data, &identity.source, &identity.target)?);
        Some(data)
    } else {
        None
    };
    let diff = if needs_stats {
        let data = bridge
            .read(ReadRequest::BitbucketDiff {
                project: p,
                repo: r,
                pr: id,
            })
            .await?;
        snapshot.set_change_stats(exact_change_stats(&data, &identity.source)?);
        Some(data)
    } else {
        None
    };
    let after = crate::pr_approval::Identity::fresh(bridge, p, r, id, &identity.actor).await?;
    anyhow::ensure!(after == *identity, "PR changed during policy evidence");
    Ok((snapshot, PolicyEvidence { comments, diff }))
}

async fn recheck_policy(
    bridge: &RadarBridge<'_>,
    identity: &crate::pr_approval::Identity,
    policy: &PrPolicy,
    prior: Option<&PolicyEvidence>,
    needs: (bool, bool),
    rule: Option<&str>,
) -> Result<()> {
    if let Some(previous) = prior {
        let (fresh, current) = exact_policy_snapshot(bridge, identity, needs.0, needs.1).await?;
        anyhow::ensure!(
            &current == previous,
            "Policy evidence changed after approval preflight; no approval sent"
        );
        let checked = policy.evaluate(&fresh)?;
        anyhow::ensure!(
            checked.decision == Decision::AutoApprove && checked.rule == rule,
            "Policy decision changed after approval preflight; no approval sent"
        );
    }
    Ok(())
}

fn approved_by(pr: &Value, me: &str) -> bool {
    !me.is_empty()
        && pr["reviewers"].as_array().into_iter().flatten().any(|r| {
            (r["status"] == "APPROVED" || r["approved"] == true)
                && [&r["user"]["slug"], &r["user"]["name"]]
                    .iter()
                    .filter_map(|v| v.as_str())
                    .any(|v| v.eq_ignore_ascii_case(me))
        })
}

/// One pass over the PRs waiting for your review. `me` is your Bitbucket user
/// slug (`prs.user_slug`); empty lets radar use the token owner.
pub async fn run(
    bridge: &RadarBridge<'_>,
    cfg: &PrGateConfig,
    me: &str,
    store: &Store,
    dry_run: bool,
    stopping: impl Fn() -> bool,
) -> Result<(GateState, Outcome)> {
    if !dry_run {
        cfg.require_allowed_now()?;
    }
    let state_dir = store
        .path
        .parent()
        .context("Missing gate state directory")?;
    let _claim = crate::pr_approval::claim(state_dir)?;
    if !dry_run {
        cfg.require_allowed_now()?;
    }
    let policy = PrPolicy::from_rules(cfg.rules.clone())?;
    let data = bridge
        .read(ReadRequest::BitbucketDashboardPrs {
            role: "reviewer",
            limit: cfg.limit,
        })
        .await?;
    let before = store.load_strict()?;
    let mut history = before.history.clone();
    let mut outcome = Outcome::default();
    let mut items = Vec::new();
    let mut closed_early = false;
    let now = || Local::now().to_rfc3339();

    for pr in data["values"].as_array().into_iter().flatten() {
        // Stop processing the batch after the window closes or when ted stops; no new approvals
        // or per-PR lookups. Preserve completed receipts and the last snapshot.
        if !dry_run && (stopping() || !cfg.allowed_now()) {
            closed_early = true;
            break;
        }
        let mut snapshot = PrSnapshot::from_bitbucket(pr, me);
        let mut item = GateItem {
            project: text(&pr["toRef"]["repository"]["project"]["key"]),
            repo: text(&pr["toRef"]["repository"]["slug"]),
            id: pr["id"].as_u64().unwrap_or(0),
            title: text(&pr["title"]),
            author: pr["author"]["user"]["displayName"]
                .as_str()
                .or(pr["author"]["user"]["name"].as_str())
                .unwrap_or_default()
                .to_string(),
            from: text(&pr["fromRef"]["displayId"]),
            to: text(&pr["toRef"]["displayId"]),
            url: text(&pr["links"]["self"][0]["href"]),
            commit: snapshot.source_commit().to_string(),
            rule: policy
                .matching_rule(
                    &text(&pr["fromRef"]["displayId"]),
                    &text(&pr["toRef"]["displayId"]),
                )
                .map(str::to_string),
            status: ItemStatus::Skipped,
            message: String::new(),
            approved_at: None,
        };
        if item.rule.is_none() {
            continue; // not a PR the gate cares about
        }
        let key = item.key();
        let old = before.items.iter().find(|o| o.key() == key);
        item.approved_at = before
            .history
            .iter()
            .find(|h| {
                h.approved
                    && h.source.as_deref() == Some("automatic")
                    && h.project.eq_ignore_ascii_case(&item.project)
                    && h.repo.eq_ignore_ascii_case(&item.repo)
                    && h.id == item.id
                    && h.reviewer
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(me))
                    && h.commit.as_deref() == Some(item.commit.as_str())
                    && h.target_commit.as_deref().is_some()
                    && h.target_commit.as_deref() == pr["toRef"]["latestCommit"].as_str()
                    && pr["reviewers"].as_array().into_iter().flatten().any(|r| {
                        r["user"]["slug"]
                            .as_str()
                            .or_else(|| r["user"]["name"].as_str())
                            .is_some_and(|s| s.eq_ignore_ascii_case(me))
                            && r["status"] == "APPROVED"
                            && r["lastReviewedCommit"].as_str() == Some(item.commit.as_str())
                    })
            })
            .map(|h| h.at.clone());
        // Comments and diff are read only when a rule for these branches needs them.
        let (needs_comments, needs_stats) = policy.needs(&item.from, &item.to);
        let open = pr["state"].as_str().unwrap_or("OPEN") == "OPEN";
        let mut evidence = None;
        if open && (needs_comments || needs_stats) {
            let result = async {
                let identity = crate::pr_approval::Identity::from_pr(
                    &item.project,
                    &item.repo,
                    item.id,
                    me,
                    pr,
                )?;
                exact_policy_snapshot(bridge, &identity, needs_comments, needs_stats).await
            }
            .await;
            match result {
                Ok((fresh, found)) => {
                    snapshot = fresh;
                    evidence = Some(found);
                }
                Err(err) => {
                    item.status = ItemStatus::Failed;
                    item.message = format!("{err:#}");
                    items.push(item);
                    continue;
                }
            }
        }
        let evaluation = match policy.evaluate(&snapshot) {
            Ok(e) => e,
            Err(err) => {
                item.status = ItemStatus::Failed;
                item.message = format!("{err:#}");
                items.push(item);
                continue;
            }
        };
        item.rule = evaluation.rule.map(str::to_string).or(item.rule);
        item.message = evaluation.reason.to_string();
        match evaluation.decision {
            Decision::Skip | Decision::Blocked => item.status = ItemStatus::Skipped,
            Decision::Review => item.status = ItemStatus::Review,
            Decision::AutoApprove => {
                let historical_attempt = before.history.iter().any(|h| {
                    h.approved
                        && h.source.as_deref() == Some("automatic")
                        && h.project.eq_ignore_ascii_case(&item.project)
                        && h.repo.eq_ignore_ascii_case(&item.repo)
                        && h.id == item.id
                        && h.reviewer
                            .as_deref()
                            .is_some_and(|s| s.eq_ignore_ascii_case(me))
                        && h.commit.as_deref() == Some(item.commit.as_str())
                });
                if approved_by(pr, me) {
                    item.status = ItemStatus::Approved;
                    item.message =
                        "Bitbucket onayı gözlemlendi; revizyon kanıtı ayrıca gerekir".into();
                } else if historical_attempt {
                    item.status = ItemStatus::Skipped;
                    item.message =
                        "Bu kaynak commit için geçmiş onay kaydı var; otomatik tekrar yok".into();
                } else if dry_run {
                    let preflight = async {
                        let identity = crate::pr_approval::Identity::from_pr(
                            &item.project,
                            &item.repo,
                            item.id,
                            me,
                            pr,
                        )?;
                        crate::pr_approval::permit_locked(&_claim, &identity)?;
                        let preview =
                            crate::pr_approval::preview(bridge, identity.clone(), false).await?;
                        if preview.eligible && !preview.already_approved {
                            recheck_policy(
                                bridge,
                                &identity,
                                &policy,
                                evidence.as_ref(),
                                (needs_comments, needs_stats),
                                evaluation.rule,
                            )
                            .await?;
                        }
                        Ok::<_, anyhow::Error>(preview)
                    }
                    .await;
                    match preflight {
                        Ok(p) if p.eligible && !p.already_approved => {
                            item.status = ItemStatus::WouldApprove;
                            item.message =
                                "Kurala ve exact kontrole uyuyor (deneme; işlem yok)".into();
                        }
                        Ok(_) => {
                            item.status = ItemStatus::Waiting;
                            item.message = "Exact onay ön kontrolü gönderime uygun değil".into();
                        }
                        Err(err) => {
                            item.status = ItemStatus::Failed;
                            item.message = format!("{err:#}");
                        }
                    }
                } else {
                    let report = async {
                        let identity=crate::pr_approval::Identity::from_pr(&item.project,&item.repo,item.id,me,pr)?;
                        let preflight=crate::pr_approval::preview(bridge,identity.clone(),false).await?;
                        if !preflight.eligible || preflight.already_approved {
                            return Ok(json!({"approved":preflight.already_approved,"dispatched":false,
                                "validation":preflight.validation,"revision_verified":preflight.revision_verified,
                                "message":"Approval observed or blocked by preflight"}));
                        }
                        recheck_policy(bridge,&identity,&policy,evidence.as_ref(),(needs_comments,needs_stats),evaluation.rule).await?;
                        if stopping() {
                            return Ok(json!({"approved":false,"dispatched":false,
                                "message":"TED kapanıyor; onay gönderilmedi"}));
                        }
                        crate::pr_approval::apply_locked(bridge,&_claim,&identity,false,Some(cfg)).await
                    }.await;
                    let label = format!("{} #{}: {}", item.repo, item.id, item.title);
                    let mut actual_auto = false;
                    let mut unverified_send = false;
                    let mut checked_commit = None;
                    let mut checked_target = None;
                    match report {
                        Ok(report) if report["approved"] == true => {
                            item.status = ItemStatus::Approved;
                            item.message = report["message"]
                                .as_str()
                                .unwrap_or("Otomatik onaylandı")
                                .to_string();
                            // A checked API may report success simply because the account
                            // had already approved. That is observation, not a TED write.
                            actual_auto = performed_auto_approval(&report);
                            unverified_send = report["dispatched"] == true && !actual_auto;
                            if unverified_send {
                                item.message = "TED onay gönderdi; revizyon kanıtı eksik".into();
                            }
                            if actual_auto {
                                checked_commit = report["source_commit"]
                                    .as_str()
                                    .filter(|v| !v.is_empty())
                                    .map(str::to_string);
                                checked_target =
                                    report["target_commit"].as_str().map(str::to_string);
                                item.approved_at = Some(now());
                                outcome.approved.push(label.clone());
                            }
                        }
                        Ok(report) => {
                            item.status = ItemStatus::Waiting;
                            item.message = failed_checks(&report);
                            if item.message.is_empty() {
                                item.message = report["message"]
                                    .as_str()
                                    .unwrap_or("Exact approval denied")
                                    .into();
                            }
                        }
                        Err(err) => {
                            item.status = ItemStatus::Failed;
                            item.message = format!("{err:#}");
                        }
                    }
                    let changed =
                        old.is_none_or(|o| o.message != item.message || o.commit != item.commit);
                    if item.status == ItemStatus::Approved || changed {
                        if item.status == ItemStatus::Failed && changed {
                            outcome.failed.push(format!("{label}: {}", item.message));
                        }
                        history.insert(
                            0,
                            HistoryEntry {
                                at: now(),
                                project: item.project.clone(),
                                repo: item.repo.clone(),
                                id: item.id,
                                title: item.title.clone(),
                                to: item.to.clone(),
                                approved: actual_auto,
                                message: item.message.clone(),
                                source: Some(
                                    if actual_auto {
                                        "automatic"
                                    } else if unverified_send {
                                        "unverified"
                                    } else if item.status == ItemStatus::Approved {
                                        "observed"
                                    } else {
                                        "attempt"
                                    }
                                    .into(),
                                ),
                                commit: checked_commit,
                                reviewer: Some(me.into()),
                                target_commit: checked_target,
                            },
                        );
                    }
                }
            }
        }
        items.push(item);
    }
    if closed_early {
        for previous in &before.items {
            if items.len() >= cfg.limit as usize {
                break;
            }
            if !items.iter().any(|item| item.key() == previous.key()) {
                items.push(previous.clone());
            }
        }
    }
    history.truncate(HISTORY);
    let state = GateState {
        checked_at: if closed_early {
            before.checked_at
        } else {
            Some(now())
        },
        dry_run,
        items,
        history,
    };
    if !dry_run {
        store.save(&state)?;
    }
    Ok((state, outcome))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> PrGateConfig {
        toml::from_str(
            r#"
enabled = true
[[rules]]
id = "epic"
target_pattern = '^epic/'
decision = "auto_approve"
[[rules]]
id = "release"
target_pattern = '^release/'
decision = "review"
"#,
        )
        .unwrap()
    }

    fn pr(target: &str, reviewer_status: &str) -> Value {
        json!({
            "id": 7, "title": "T", "state": "OPEN", "draft": false,
            "author": {"user": {"slug": "ada", "displayName": "Ada"}},
            "reviewers": [{"user": {"slug": "me"}, "status": reviewer_status}],
            "fromRef": {"displayId": "feature/X-1", "latestCommit": "a".repeat(40)},
            "toRef": {"displayId": target, "latestCommit": "b".repeat(40),
                       "repository": {"slug": "svc", "project": {"key": "P"}}},
        })
    }

    #[test]
    fn default_window_weekday_boundaries_and_midnight() {
        let c = PrGateConfig::default();
        let t = |h, m, s| NaiveTime::from_hms_opt(h, m, s).unwrap();
        for day in [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ] {
            assert!(!c.allowed_at(day, t(7, 59, 59)));
            assert!(c.allowed_at(day, t(8, 0, 0)));
            assert!(c.allowed_at(day, t(23, 59, 59)));
            assert!(!c.allowed_at(day, t(0, 0, 0)));
        }
        for day in [Weekday::Sat, Weekday::Sun] {
            assert!(!c.allowed_at(day, t(8, 0, 0)));
            assert!(!c.allowed_at(day, t(23, 59, 59)));
        }
        let legacy: PrGateConfig = toml::from_str("enabled = false").unwrap();
        assert_eq!(legacy.workdays, c.workdays);
        assert_eq!(legacy.poll_window_end, "24:00");
    }

    #[test]
    fn custom_windows_validate_and_fail_closed() {
        let mut c = PrGateConfig {
            poll_window_end: "12:00".into(),
            ..Default::default()
        };
        assert!(c.allowed_at(Weekday::Mon, NaiveTime::from_hms_opt(11, 59, 59).unwrap()));
        assert!(!c.allowed_at(Weekday::Mon, NaiveTime::from_hms_opt(12, 0, 0).unwrap()));
        for end in ["", "00:00", "8:00", "25:00", "24:01", "08:00"] {
            c.poll_window_end = end.into();
            assert!(c.validate().is_err(), "{end}");
            assert!(!c.allowed_at(Weekday::Mon, NaiveTime::from_hms_opt(10, 0, 0).unwrap()));
        }
        c.poll_window_end = "24:00".into();
        c.workdays = vec![0, 8];
        assert!(c.validate().is_err());
        c.workdays.clear();
        assert!(c.validate().is_err());
    }

    #[test]
    fn config_validates_rules() {
        cfg().validate().unwrap();
        let mut bad = cfg();
        bad.rules
            .retain(|r| r.decision != RuleDecision::AutoApprove);
        assert!(bad.validate().is_err());
        bad.enabled = false;
        bad.validate().unwrap();
        assert!(PrGateConfig::default().validate().is_ok());
    }

    #[test]
    fn snapshot_from_bitbucket_matches_rules() {
        let policy = PrPolicy::from_rules(cfg().rules).unwrap();
        let epic = PrSnapshot::from_bitbucket(&pr("epic/ABC-1_dev", "UNAPPROVED"), "me");
        let e = policy.evaluate(&epic).unwrap();
        assert_eq!(e.decision, Decision::AutoApprove);
        assert_eq!(e.rule, Some("epic"));
        let release = PrSnapshot::from_bitbucket(&pr("release/1.0", "UNAPPROVED"), "me");
        assert_eq!(
            policy.evaluate(&release).unwrap().decision,
            Decision::Review
        );
        let other = PrSnapshot::from_bitbucket(&pr("main", "UNAPPROVED"), "me");
        assert_eq!(policy.evaluate(&other).unwrap().decision, Decision::Skip);
        assert_eq!(policy.matching_rule("x", "main"), None);
        // Own PRs are never auto-approved.
        let own = PrSnapshot::from_bitbucket(&pr("epic/ABC-1_dev", "UNAPPROVED"), "ada");
        assert_eq!(policy.evaluate(&own).unwrap().decision, Decision::Skip);
    }

    #[test]
    fn rules_with_comment_source_and_file_conditions_first_match_wins() {
        let cfg: PrGateConfig = toml::from_str(
            r#"
enabled = true
[[rules]]
id = "ai-bugfix"
source_pattern = '^bugfix/'
target_pattern = '.'
decision = "auto_approve"
comment = { author_pattern = '(?i)^ai-reviewer$', text_pattern = '(?i)\bapprove\b' }
[[rules]]
id = "small"
target_pattern = '^develop$'
decision = "auto_approve"
limits = { max_files = 3 }
[[rules]]
id = "rest"
target_pattern = '.'
decision = "review"
"#,
        )
        .unwrap();
        cfg.validate().unwrap();
        let policy = PrPolicy::from_rules(cfg.rules).unwrap();
        let mut raw = pr("develop", "UNAPPROVED");
        raw["fromRef"]["displayId"] = json!("bugfix/X-2");
        assert_eq!(policy.needs("bugfix/X-2", "develop"), (true, true));
        let activities = |text: &str| {
            json!({"activities": [
                {"action": "COMMENTED", "createdDate": 30, "comment": {
                    "author": {"slug": "ai-reviewer", "name": "ai-reviewer", "displayName": "AI"},
                    "text": text, "createdDate": 30, "comments": []}},
                {"action": "RESCOPED", "createdDate": 20, "fromHash": "b", "previousFromHash": "a"},
                {"action": "COMMENTED", "createdDate": 10, "comment": {
                    "author": {"slug": "ai-reviewer"}, "text": "APPROVE", "createdDate": 10}},
            ]})
        };
        let diff = |files: usize| {
            json!({"diffs": (0..files).map(|_| json!({"hunks": [{"segments": [
                {"type": "ADDED", "lines": [{}, {}]}, {"type": "REMOVED", "lines": [{}]}]}]})).collect::<Vec<_>>()})
        };
        let eval = |comment: &str, files: usize| {
            let mut s = PrSnapshot::from_bitbucket(&raw, "me");
            s.set_comments(comments_since_last_push(&activities(comment)));
            s.set_change_stats(change_stats(&diff(files)));
            let e = policy.evaluate(&s).unwrap();
            (e.decision, e.rule.map(str::to_string))
        };
        // AI said approve after the last push: first rule.
        assert_eq!(
            eval("Karar: APPROVE", 9),
            (Decision::AutoApprove, Some("ai-bugfix".into()))
        );
        // AI asked for changes (the older APPROVE was before the push): next rule by file count.
        assert_eq!(
            eval("needs work", 2),
            (Decision::AutoApprove, Some("small".into()))
        );
        assert_eq!(
            eval("needs work", 4),
            (Decision::Review, Some("rest".into()))
        );
        let stats = change_stats(&diff(2));
        assert_eq!(
            (stats.files, stats.added, stats.deleted, stats.complete),
            (2, 4, 2, true)
        );
    }

    #[test]
    fn distinguishes_existing_approval_from_actual_checked_write() {
        assert!(!performed_auto_approval(
            &json!({"approved":true,"validation":{"already_approved":true}})
        ));
        assert!(!performed_auto_approval(&json!({"approved":true})));
        assert!(performed_auto_approval(
            &json!({"approved":true,"dispatched":true,"revision_verified":true,"validation":{"already_approved":false},"result":{"status":"APPROVED"},"source_commit":"abc"})
        ));
    }

    #[test]
    fn detects_my_approval_and_failed_checks() {
        assert!(approved_by(&pr("epic/x", "APPROVED"), "ME"));
        assert!(!approved_by(&pr("epic/x", "UNAPPROVED"), "me"));
        assert!(!approved_by(&pr("epic/x", "APPROVED"), ""));
        let report = json!({"approved": false, "validation": {"checks": [
            {"name": "state", "status": "pass", "detail": "PR açık"},
            {"name": "builds", "status": "fail", "detail": "Build çalışıyor: ci"},
        ]}});
        assert_eq!(failed_checks(&report), "Build çalışıyor: ci");
    }
}
