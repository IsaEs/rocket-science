//! PR screen: the user's open PRs (to review / authored), details with build,
//! target-branch Sonar and a config-change rule, the diff, and review drafts
//! that are only published when the user picks them.
//!
//! Sonar runs only on release branches in many pipelines, so a PR never gets a
//! "Sonar passed" badge: only the target release branch's last analysis is
//! shown, labelled as such (`release_branch_pattern`).

use crate::radar_bridge::{RadarBridge, ReadRequest, WriteRequest};
use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf};

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct PrConfig {
    /// PRs per group.
    pub limit: u32,
    /// Target branches on which the pipeline runs Sonar.
    pub release_branch_pattern: String,
    /// Sonar project key template (`{project}`, `{repo}`); empty hides Sonar.
    pub sonar_project: String,
    /// Ask Sonar for the target branch's analysis (Developer Edition and above).
    pub sonar_branch: bool,
    /// Changed files that count as config changes.
    pub config_file_pattern: String,
    /// Jira keys in PR title/branch.
    pub key_pattern: String,
    /// Your Bitbucket user slug; enables "Onayla". Empty hides it.
    pub user_slug: String,
    /// Extra instructions copied into the review task file (`ted review prepare`).
    pub review_instructions: String,
    /// Changed files hidden from the diff views (test files by default); a toggle shows them.
    pub diff_hide_pattern: String,
}

impl Default for PrConfig {
    fn default() -> Self {
        Self {
            limit: 50,
            release_branch_pattern: "^release/".into(),
            sonar_project: "{repo}".into(),
            sonar_branch: false,
            config_file_pattern:
                r"(^|/)(application|bootstrap)[^/]*\.(ya?ml|properties)$|(^|/)values[^/]*\.ya?ml$"
                    .into(),
            key_pattern: r"[A-Z][A-Z0-9]+-\d+".into(),
            user_slug: String::new(),
            review_instructions: String::new(),
            diff_hide_pattern: r"(^|/)(src/test|tests?|__tests__)/|(Test|Tests|IT|Spec)\.[A-Za-z]+$|\.(test|spec)\.[jt]sx?$"
                .into(),
        }
    }
}

impl PrConfig {
    pub fn validate(&self) -> Result<()> {
        for (name, re) in [
            ("release_branch_pattern", &self.release_branch_pattern),
            ("config_file_pattern", &self.config_file_pattern),
            ("key_pattern", &self.key_pattern),
            ("diff_hide_pattern", &self.diff_hide_pattern),
        ] {
            Regex::new(re).with_context(|| format!("prs.{name} is not a valid regex"))?;
        }
        if !(1..=100).contains(&self.limit) {
            bail!("prs.limit must be 1..100");
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Clone)]
pub struct PrItem {
    pub group: String,
    pub project: String,
    pub repo: String,
    pub id: u64,
    pub title: String,
    pub from: String,
    pub to: String,
    pub author: String,
    pub updated: i64,
    pub issue: Option<String>,
    pub approvals: usize,
    pub reviewers: usize,
    pub reviewers_known: bool,
    pub review_people: Vec<ReviewPerson>,
    /// None when the configured identity or its review status cannot be determined.
    pub my_review: Option<ReviewStatus>,
    pub source_commit: String,
    pub target_commit: String,
    pub reviewed_commit: Option<String>,
    pub approval_source: Option<ApprovalSource>,
    pub url: String,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

pub const WAITING: &str = "Benden review bekleyen";
pub const APPROVED: &str = "Onayladıklarım";
pub const AUTHORED: &str = "Benim açtıklarım";

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Approved,
    NeedsWork,
    Waiting,
    Unknown,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalSource {
    Automatic,
    HistoricalAutomatic,
    Manual,
    Unknown,
}

/// Only exact checked successful gate writes on the observed revision get an
/// automatic badge. Historic receipts without revision/identity remain explicit.
pub fn annotate_approval(item: &mut PrItem, gate: &crate::pr_gate::GateState, me: &str) {
    if item.my_review != Some(ReviewStatus::Approved) {
        return;
    }
    item.approval_source = Some(ApprovalSource::Unknown);
    if me.trim().is_empty() {
        return;
    }
    for event in &gate.history {
        if !event.project.eq_ignore_ascii_case(&item.project)
            || !event.repo.eq_ignore_ascii_case(&item.repo)
            || event.id != item.id
        {
            continue;
        }
        if event
            .reviewer
            .as_deref()
            .is_some_and(|v| !v.eq_ignore_ascii_case(me))
        {
            continue;
        }
        if event.source.as_deref() == Some("unverified") {
            return;
        }
        let exact = event
            .reviewer
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(me))
            && !item.source_commit.is_empty()
            && !item.target_commit.is_empty()
            && event.commit.as_deref() == Some(item.source_commit.as_str())
            && event.target_commit.as_deref() == Some(item.target_commit.as_str())
            && item.reviewed_commit.as_deref() == Some(item.source_commit.as_str());
        if event.source.as_deref() == Some("manual") && event.approved {
            if exact {
                item.approval_source = Some(ApprovalSource::Manual);
            }
            return;
        }
        if !event.approved
            || event.source.as_deref() == Some("observed")
            || event.message.contains("zaten onaylanmış")
        {
            continue;
        }
        if event.source.as_deref() == Some("automatic") && exact {
            item.approval_source = Some(ApprovalSource::Automatic);
        } else {
            item.approval_source = Some(ApprovalSource::HistoricalAutomatic);
        }
        return;
    }
}

#[derive(Debug, Serialize, Clone)]
pub struct ReviewPerson {
    pub name: String,
    pub status: ReviewStatus,
    pub is_me: bool,
    pub assigned: bool,
}

fn review_status(r: &Value) -> ReviewStatus {
    match r["status"].as_str() {
        Some("APPROVED") => ReviewStatus::Approved,
        Some("NEEDS_WORK") => ReviewStatus::NeedsWork,
        Some("UNAPPROVED") => ReviewStatus::Waiting,
        _ => match r["approved"].as_bool() {
            Some(true) => ReviewStatus::Approved,
            Some(false) => ReviewStatus::Waiting,
            None => ReviewStatus::Unknown,
        },
    }
}

fn is_me(user: &Value, me: &str) -> bool {
    !me.trim().is_empty()
        && [user["slug"].as_str(), user["name"].as_str()]
            .into_iter()
            .flatten()
            .any(|v| v.eq_ignore_ascii_case(me.trim()))
}

fn review_people(pr: &Value, me: &str) -> Vec<ReviewPerson> {
    let mut people = Vec::new();
    let mut seen = HashSet::new();
    for (assigned, source) in [(true, "reviewers"), (false, "participants")] {
        for r in pr[source].as_array().into_iter().flatten() {
            if !assigned && r["role"] == "AUTHOR" {
                continue;
            }
            // Only assigned reviewers or actual reviews by other participants.
            let status = review_status(r);
            if !assigned && !matches!(status, ReviewStatus::Approved | ReviewStatus::NeedsWork) {
                continue;
            }
            let u = &r["user"];
            let identity = u["id"].as_u64().map(|id| format!("id:{id}")).or_else(|| {
                [u["slug"].as_str(), u["name"].as_str()]
                    .into_iter()
                    .flatten()
                    .find(|v| !v.is_empty())
                    .map(|v| format!("slug:{}", v.to_ascii_lowercase()))
            });
            if let Some(id) = identity
                && !seen.insert(id)
            {
                continue;
            }
            let name = [
                u["displayName"].as_str(),
                u["slug"].as_str(),
                u["name"].as_str(),
            ]
            .into_iter()
            .flatten()
            .find(|v| !v.trim().is_empty())
            .unwrap_or("Kimliği belirsiz")
            .to_string();
            people.push(ReviewPerson {
                name,
                status,
                is_me: is_me(u, me),
                assigned,
            });
        }
    }
    people
}

pub fn item(group: &str, pr: &Value, key: &Regex, me: &str) -> PrItem {
    let people = review_people(pr, me);
    let my_review = people.iter().find(|r| r.is_me).map(|r| r.status);
    let reviewers = people.iter().filter(|r| r.assigned).count();
    let approvals = people
        .iter()
        .filter(|r| r.assigned && r.status == ReviewStatus::Approved)
        .count();
    let title = s(&pr["title"]);
    let from = s(&pr["fromRef"]["displayId"]);
    PrItem {
        group: group.into(),
        project: s(&pr["toRef"]["repository"]["project"]["key"]),
        repo: s(&pr["toRef"]["repository"]["slug"]),
        id: pr["id"].as_u64().unwrap_or(0),
        issue: key
            .find(&title)
            .map(|m| m.as_str().to_string())
            .or_else(|| {
                key.find(&from.to_ascii_uppercase())
                    .map(|m| m.as_str().to_string())
            }),
        title,
        from,
        to: s(&pr["toRef"]["displayId"]),
        author: s(&pr["author"]["user"]["displayName"]),
        updated: pr["updatedDate"].as_i64().unwrap_or(0),
        approvals,
        reviewers,
        reviewers_known: pr["reviewers"].is_array(),
        review_people: people,
        my_review,
        source_commit: s(&pr["fromRef"]["latestCommit"]),
        target_commit: s(&pr["toRef"]["latestCommit"]),
        reviewed_commit: pr["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| is_me(&r["user"], me))
            .and_then(|r| r["lastReviewedCommit"].as_str())
            .map(str::to_string),
        approval_source: None,
        url: s(&pr["links"]["self"][0]["href"]),
    }
}

/// Open PRs: assigned reviews, reviews already approved by me, and authored PRs.
pub async fn list(bridge: &RadarBridge<'_>, cfg: &PrConfig) -> Result<Vec<PrItem>> {
    let key = Regex::new(&cfg.key_pattern)?;
    let (review, mine, participant) = tokio::join!(
        bridge.read(ReadRequest::BitbucketDashboardPrs {
            role: "reviewer",
            limit: cfg.limit
        }),
        bridge.read(ReadRequest::BitbucketDashboardPrs {
            role: "author",
            limit: cfg.limit
        }),
        async {
            if cfg.user_slug.trim().is_empty() {
                Ok(json!({"values": []}))
            } else {
                bridge
                    .read(ReadRequest::BitbucketDashboardPrs {
                        role: "participant",
                        limit: cfg.limit,
                    })
                    .await
            }
        },
    );
    Ok(group_items(
        &review?,
        &mine?,
        &participant?,
        &key,
        &cfg.user_slug,
    ))
}

fn group_items(
    review: &Value,
    mine: &Value,
    participant: &Value,
    key: &Regex,
    me: &str,
) -> Vec<PrItem> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    // Authored PRs have priority; reviewer dashboard entries keep data from
    // participant search only if not already present, avoiding duplicate PR IDs.
    for (group, data) in [(AUTHORED, mine), (WAITING, review), (APPROVED, participant)] {
        for pr in data["values"].as_array().into_iter().flatten() {
            let mut p = item(group, pr, key, me);
            if group != AUTHORED && p.my_review == Some(ReviewStatus::Approved) {
                p.group = APPROVED.into();
            }
            if group == APPROVED && p.my_review != Some(ReviewStatus::Approved) {
                continue;
            }
            if seen.insert((p.project.clone(), p.repo.clone(), p.id)) {
                out.push(p);
            }
        }
    }
    out.sort_by_key(|p| {
        (
            match p.group.as_str() {
                WAITING => 0,
                APPROVED => 1,
                _ => 2,
            },
            std::cmp::Reverse(p.updated),
        )
    });
    out
}

#[derive(Debug, Serialize)]
pub struct Sonar {
    /// The target is a release branch (Sonar runs there).
    pub applies: bool,
    pub project: String,
    pub branch: String,
    pub status: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Detail {
    pub item: PrItem,
    pub description: String,
    pub state: String,
    pub head: String,
    pub files: Vec<(String, String)>,
    pub builds: Vec<(String, String, String)>,
    pub sonar: Option<Sonar>,
    /// Changed files that look like config.
    pub config_files: Vec<String>,
    pub can_approve: bool,
    pub can_draft: bool,
}

pub async fn detail(
    bridge: &RadarBridge<'_>,
    cfg: &PrConfig,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Detail> {
    let data = bridge
        .read(ReadRequest::BitbucketPr {
            project,
            repo,
            pr: id,
        })
        .await?;
    let pr = &data["pull_request"];
    let key = Regex::new(&cfg.key_pattern)?;
    let mut it = item("", pr, &key, &cfg.user_slug);
    if it.project.is_empty() {
        it.project = project.into();
        it.repo = repo.into();
    }
    let files: Vec<(String, String)> = data["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (s(&c["type"]), s(&c["path"]["toString"])))
        .collect();
    let head = s(&pr["fromRef"]["latestCommit"]);
    let builds = if head.len() == 40 {
        match bridge
            .read(ReadRequest::BitbucketBuilds { commit: &head })
            .await
        {
            Ok(b) => b["values"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| {
                    (
                        Some(s(&v["name"]))
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| s(&v["key"])),
                        s(&v["state"]),
                        s(&v["url"]),
                    )
                })
                .collect(),
            Err(e) => vec![("build".into(), "ERROR".into(), format!("{e:#}"))],
        }
    } else {
        Vec::new()
    };
    let release = Regex::new(&cfg.release_branch_pattern)?;
    let sonar = if cfg.sonar_project.is_empty() {
        None
    } else {
        let project_key = cfg
            .sonar_project
            .replace("{project}", project)
            .replace("{repo}", repo);
        let applies = release.is_match(&it.to);
        let mut out = Sonar {
            applies,
            project: project_key.clone(),
            branch: it.to.clone(),
            status: None,
            error: None,
        };
        if applies {
            let branch = if cfg.sonar_branch { it.to.as_str() } else { "" };
            match bridge
                .read(ReadRequest::SonarStatus {
                    project: &project_key,
                    branch,
                })
                .await
            {
                Ok(v) => out.status = v["quality_gate"]["status"].as_str().map(str::to_string),
                Err(e) => out.error = Some(format!("{e:#}")),
            }
        }
        Some(out)
    };
    let config_re = Regex::new(&cfg.config_file_pattern)?;
    Ok(Detail {
        config_files: files
            .iter()
            .filter(|(_, p)| config_re.is_match(p))
            .map(|(_, p)| p.clone())
            .collect(),
        description: s(&pr["description"]),
        state: s(&pr["state"]),
        head,
        files,
        builds,
        sonar,
        can_approve: !cfg.user_slug.trim().is_empty()
            && pr["state"] == "OPEN"
            && !is_me(&pr["author"]["user"], &cfg.user_slug)
            && it.my_review != Some(ReviewStatus::Approved),
        can_draft: true,
        item: it,
    })
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct DiffLine {
    /// "+", "-" or " "
    pub kind: String,
    pub text: String,
    /// Line number in the new file (or old file for removed lines).
    pub line: u32,
}

#[derive(Debug, Serialize, Clone)]
pub struct FileDiff {
    pub path: String,
    pub hunks: Vec<Vec<DiffLine>>,
}

/// Bitbucket diff JSON to files and hunks.
pub fn parse_diff(data: &Value) -> Vec<FileDiff> {
    data["diffs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            let path = d["destination"]["toString"]
                .as_str()
                .or(d["source"]["toString"].as_str())
                .unwrap_or_default()
                .to_string();
            let hunks = d["hunks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|h| {
                    h["segments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|seg| {
                            let kind = match seg["type"].as_str() {
                                Some("ADDED") => "+",
                                Some("REMOVED") => "-",
                                _ => " ",
                            };
                            seg["lines"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(move |l| DiffLine {
                                    kind: kind.into(),
                                    text: s(&l["line"]),
                                    line: if kind == "-" {
                                        l["source"].as_u64()
                                    } else {
                                        l["destination"].as_u64()
                                    }
                                    .unwrap_or(0) as u32,
                                })
                        })
                        .collect()
                })
                .collect();
            FileDiff { path, hunks }
        })
        .collect()
}

pub async fn diff(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    id: u64,
) -> Result<Vec<FileDiff>> {
    Ok(parse_diff(
        &bridge
            .read(ReadRequest::BitbucketDiff {
                project,
                repo,
                pr: id,
            })
            .await?,
    ))
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Draft {
    /// "Önemli", "Öneri" or "Not"
    pub severity: String,
    pub path: String,
    pub line: u32,
    pub text: String,
    #[serde(default)]
    pub published: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct Drafts {
    pub head: String,
    pub drafts: Vec<Draft>,
}

pub struct DraftStore {
    dir: PathBuf,
}

/// Another writer (PR screen, CLI, MCP or an approval) is sending or saving these drafts.
pub const DRAFTS_BUSY: crate::file_lock::Busy = crate::file_lock::Busy(
    "Bu PR'ın taslakları şu an başka bir yerden gönderiliyor ya da kaydediliyor; hiçbir şey gönderilmedi, biraz sonra yeniden deneyin",
);

impl DraftStore {
    pub fn new(state_dir: &std::path::Path) -> Self {
        Self {
            dir: state_dir.join("reviews"),
        }
    }

    fn path(&self, project: &str, repo: &str, id: u64) -> Result<PathBuf> {
        let ok = |v: &str| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                && !v.contains("..")
        };
        if !ok(project) || !ok(repo) {
            bail!("Geçersiz proje veya repo");
        }
        match std::fs::symlink_metadata(&self.dir) {
            Ok(meta) if !meta.is_dir() => {
                bail!("Invalid review draft directory (link or non-directory)")
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(self.dir.join(format!("{project}__{repo}__{id}.json")))
    }

    /// Lock for this PR's drafts, held by every publish (PR screen, CLI, MCP, approvals)
    /// and every save, so no two writers post the same draft or overwrite each other.
    /// `None` while another holder (any ted process) has it.
    pub fn try_lock(
        &self,
        project: &str,
        repo: &str,
        id: u64,
    ) -> Result<Option<crate::file_lock::FileLock>> {
        // Bitbucket project/repo names are case-insensitive; aliases must
        // share the same cross-process send/edit claim, even on Unix.
        let path = self
            .path(
                &project.to_ascii_lowercase(),
                &repo.to_ascii_lowercase(),
                id,
            )?
            .with_extension("lock");
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => bail!("Invalid draft claim file (link or non-file)"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        crate::file_lock::FileLock::try_acquire(&path)
    }

    pub(crate) fn publication_ledger_path(
        &self,
        project: &str,
        repo: &str,
        id: u64,
    ) -> Result<PathBuf> {
        Ok(self
            .path(
                &project.to_ascii_lowercase(),
                &repo.to_ascii_lowercase(),
                id,
            )?
            .with_extension("publication.json"))
    }

    /// Saves drafts written by the PR screen. A draft that is already published on disk
    /// stays published, so a screen opened before a send cannot make it go out again.
    pub fn save_from_screen(
        &self,
        project: &str,
        repo: &str,
        id: u64,
        incoming: &Drafts,
    ) -> Result<Drafts> {
        let _lock = self
            .try_lock(project, repo, id)?
            .ok_or_else(|| anyhow::anyhow!(DRAFTS_BUSY))?;
        let on_disk = self.load(project, repo, id)?;
        let mut merged = incoming.clone();
        for d in &mut merged.drafts {
            if on_disk.drafts.iter().any(|old| {
                old.published
                    && old.severity == d.severity
                    && old.path == d.path
                    && old.line == d.line
                    && old.text == d.text
            }) {
                d.published = true;
            }
        }
        // An older same-head screen may omit a comment already sent by
        // another client. Preserve that durable confirmed evidence.
        if on_disk.head == merged.head {
            for old in on_disk.drafts.into_iter().filter(|d| d.published) {
                if !merged.drafts.iter().any(|d| {
                    d.published
                        && d.severity == old.severity
                        && d.path == old.path
                        && d.line == old.line
                        && d.text == old.text
                }) {
                    merged.drafts.push(old);
                }
            }
        }
        self.save(project, repo, id, &merged)?;
        Ok(merged)
    }

    pub fn load(&self, project: &str, repo: &str, id: u64) -> Result<Drafts> {
        let path = self.path(project, repo, id)?;
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => bail!("Invalid review draft file (link or non-file)"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Drafts::default()),
            Err(e) => return Err(e.into()),
        }
        match std::fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).context("Taslak dosyası bozuk"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Drafts::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Saves drafts after a publish and records what the person sent (see `review_memory`).
    /// Memory problems never block the save.
    pub fn save_published(
        &self,
        project: &str,
        repo: &str,
        id: u64,
        before: &Drafts,
        after: &Drafts,
    ) -> Result<()> {
        self.save(project, repo, id, after)?;
        if let Some(state_dir) = self.dir.parent()
            && let Err(err) = crate::review_memory::Memory::new(state_dir)
                .record_publish(project, repo, id, before, after)
        {
            eprintln!("Review memory not updated: {err:#}");
        }
        Ok(())
    }

    pub fn save(&self, project: &str, repo: &str, id: u64, drafts: &Drafts) -> Result<()> {
        let path = self.path(project, repo, id)?;
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => bail!("Invalid review draft file (link or non-file)"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        match std::fs::symlink_metadata(path.with_extension("tmp")) {
            Ok(meta) if !meta.is_file() => bail!("Invalid review draft temporary file"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        crate::review_task::write_atomic(&path, &serde_json::to_vec_pretty(drafts)?)
    }
}

/// The exact text and effective anchor sent to Bitbucket, also shown in
/// direct publication previews. Both paths use this single transformation.
#[derive(Debug, Clone, Serialize)]
pub struct CommentPayload {
    pub text: String,
    pub path: String,
    pub line: u32,
    pub line_type: String,
}

pub(crate) fn comment_payload(d: &Draft, diff: &[FileDiff]) -> CommentPayload {
    let line_type = diff
        .iter()
        .find(|f| f.path == d.path)
        .and_then(|f| {
            f.hunks
                .iter()
                .flatten()
                .find(|l| l.line == d.line && l.kind != "-")
        })
        .map(|l| if l.kind == "+" { "ADDED" } else { "CONTEXT" });
    let in_diff = diff.iter().any(|f| f.path == d.path);
    let text = if d.severity == "Önemli" || d.severity == "Öneri" {
        format!("**{}**: {}", d.severity, d.text)
    } else {
        d.text.clone()
    };
    CommentPayload {
        text,
        path: if in_diff {
            d.path.clone()
        } else {
            String::new()
        },
        line: if line_type.is_some() { d.line } else { 0 },
        line_type: line_type.unwrap_or("").into(),
    }
}

/// Publishes the drafts at `indexes` as PR comments; marks them published.
pub async fn publish(
    bridge: &RadarBridge<'_>,
    project: &str,
    repo: &str,
    id: u64,
    drafts: &mut Drafts,
    indexes: &[usize],
    diff: &[FileDiff],
) -> Result<Vec<String>> {
    let mut errors = Vec::new();
    for &i in indexes {
        let Some(d) = drafts.drafts.get(i).cloned() else {
            continue;
        };
        if d.published {
            continue;
        }
        let payload = comment_payload(&d, diff);
        let request = WriteRequest::BitbucketComment {
            project,
            repo,
            pr: id,
            text: &payload.text,
            path: &payload.path,
            line: payload.line,
            line_type: &payload.line_type,
        };
        match bridge.write(request).await {
            Ok(_) => drafts.drafts[i].published = true,
            Err(e) => errors.push(format!("{}:{} {e:#}", d.path, d.line)),
        }
    }
    Ok(errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_badge_requires_successful_current_revision_and_matching_user() {
        let raw = json!({"id":7,"fromRef":{"displayId":"feature/x","latestCommit":"head-one"},"toRef":{"latestCommit":"target-one","repository":{"project":{"key":"D"},"slug":"svc"}},"reviewers":[{"user":{"slug":"me"},"status":"APPROVED","lastReviewedCommit":"head-one"}]});
        let mut row = item(APPROVED, &raw, &Regex::new("DEMO-[0-9]+").unwrap(), "me");
        let evidence = |source: Option<&str>, commit: Option<&str>, reviewer: Option<&str>| {
            crate::pr_gate::HistoryEntry {
                at: "2026-12-23".into(),
                project: "D".into(),
                repo: "svc".into(),
                id: 7,
                title: "fixture".into(),
                to: "main".into(),
                approved: true,
                message: "Otomatik onaylandı".into(),
                source: source.map(str::to_string),
                commit: commit.map(str::to_string),
                reviewer: reviewer.map(str::to_string),
                target_commit: Some("target-one".into()),
            }
        };
        let mut gate = crate::pr_gate::GateState {
            history: vec![evidence(Some("automatic"), Some("head-one"), Some("ME"))],
            ..Default::default()
        };
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, Some(ApprovalSource::Automatic));
        row.source_commit = "head-two".into();
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(
            row.approval_source,
            Some(ApprovalSource::HistoricalAutomatic)
        );
        gate.history
            .insert(0, evidence(Some("manual"), None, Some("me")));
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, Some(ApprovalSource::Unknown));
        row.source_commit = "head-one".into();
        gate.history[0].commit = Some("head-one".into());
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, Some(ApprovalSource::Manual));
        row.target_commit = "target-two".into();
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, Some(ApprovalSource::Unknown));
        gate.history = vec![evidence(
            Some("automatic"),
            Some("head-two"),
            Some("someone-else"),
        )];
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, Some(ApprovalSource::Unknown));
        gate.history = vec![evidence(None, None, None)];
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(
            row.approval_source,
            Some(ApprovalSource::HistoricalAutomatic)
        );
        gate.history[0].message = "PR bu kullanıcı tarafından zaten onaylanmış".into();
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, Some(ApprovalSource::Unknown));
        gate.history[0].message = "Otomatik onaylandı".into();
        row.my_review = Some(ReviewStatus::Waiting);
        row.approval_source = None;
        annotate_approval(&mut row, &gate, "me");
        assert_eq!(row.approval_source, None);
    }

    #[test]
    fn parses_diff_and_drafts() {
        let data = json!({"diffs": [{"destination": {"toString": "src/a.yml"}, "hunks": [{"segments": [
            {"type": "CONTEXT", "lines": [{"source": 1, "destination": 1, "line": "a:"}]},
            {"type": "REMOVED", "lines": [{"source": 2, "destination": 2, "line": "  b: 1"}]},
            {"type": "ADDED", "lines": [{"source": 3, "destination": 2, "line": "  b: 2"}]}
        ]}]}]});
        let files = parse_diff(&data);
        assert_eq!(files[0].path, "src/a.yml");
        let kinds: Vec<_> = files[0].hunks[0]
            .iter()
            .map(|l| (l.kind.as_str(), l.line))
            .collect();
        assert_eq!(kinds, [(" ", 1), ("-", 2), ("+", 2)]);
    }

    #[test]
    fn items_take_issue_from_title_or_branch() {
        let key = Regex::new(r"[A-Z][A-Z0-9]+-\d+").unwrap();
        let pr = json!({"id": 4, "title": "Fix", "fromRef": {"displayId": "feature/proj-12-x"}, "toRef": {"displayId": "release/r1", "repository": {"slug": "svc", "project": {"key": "P"}}}, "reviewers": [{"approved": true}, {"approved": false}]});
        let it = item("g", &pr, &key, "");
        assert_eq!(it.issue.as_deref(), Some("PROJ-12"));
        assert_eq!((it.approvals, it.reviewers), (1, 2));
    }
    #[test]
    fn review_status_names_identity_and_open_groups() {
        let key = Regex::new(r"[A-Z]+-\d+").unwrap();
        let pr = |id: u64, reviewers: Value, participants: Value| {
            json!({
                "id":id, "title":"Synthetic change", "state":"OPEN",
                "toRef":{"repository":{"slug":"demo","project":{"key":"P"}}},
                "reviewers":reviewers,"participants":participants,
            })
        };
        let me =
            json!({"user":{"id":1,"name":"Me","displayName":"Reviewer One"},"status":"APPROVED"});
        let other =
            json!({"user":{"id":2,"slug":"other","displayName":"Reviewer Two"},"approved":true});
        let waiting = json!({"user":{"id":1,"slug":"ME","displayName":"Reviewer One"},"status":"NEEDS_WORK","approved":false});
        let approved = pr(1, json!([me.clone(), other.clone()]), json!([me.clone()]));
        let assigned = pr(2, json!([waiting.clone(), other.clone()]), json!([]));
        let participated = pr(3, json!([other.clone()]), json!([me.clone()]));
        let authored = pr(4, json!([]), json!([]));
        let irrelevant = pr(5, json!([other.clone()]), json!([]));
        let rows = group_items(
            &json!({"values":[approved.clone(),assigned]}),
            &json!({"values":[authored]}),
            &json!({"values":[approved,participated,irrelevant]}),
            &key,
            "me",
        );
        assert_eq!(
            rows.iter()
                .map(|p| (p.id, p.group.as_str()))
                .collect::<Vec<_>>(),
            [(2, WAITING), (1, APPROVED), (3, APPROVED), (4, AUTHORED)]
        );
        assert_eq!(rows[0].my_review, Some(ReviewStatus::NeedsWork));
        assert_eq!(rows[1].approvals, 2);
        assert_eq!(rows[1].review_people.len(), 2);
        assert_eq!(rows[1].review_people[0].name, "Reviewer One");
        assert!(rows[1].review_people[0].is_me);
        assert_eq!(rows[2].approvals, 1);
        assert!(
            !rows[2]
                .review_people
                .iter()
                .find(|r| r.is_me)
                .unwrap()
                .assigned
        );
        let missing = item("", &json!({"id":9}), &key, "");
        assert!(!missing.reviewers_known);
        assert_eq!(missing.my_review, None);
        let unknown = item(
            "",
            &pr(10, json!([{"user":{"slug":"me"}}]), json!([])),
            &key,
            "me",
        );
        assert_eq!(unknown.my_review, Some(ReviewStatus::Unknown));
        assert_eq!(
            item("", &pr(11, json!([me]), json!([])), &key, "").my_review,
            None
        );
    }
}
