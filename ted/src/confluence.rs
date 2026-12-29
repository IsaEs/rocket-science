//! Typed, manual-only Confluence UI actions. Never accept arbitrary CLI flags or paths.
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfluenceConfig {
    /// An explicit local mirror; otherwise Radar uses RADAR_MIRROR_DIR.
    pub mirror_dir: Option<PathBuf>,
    /// A push still requires an exact dry-run fingerprint and explicit user confirmation.
    pub allow_push: bool,
    /// Explicitly allow bounded excerpts from the configured exact root. Radar
    /// must separately enable the same root in its selected profile.
    pub allow_local_agent_reads: bool,
}
impl ConfluenceConfig {
    pub fn validate(&self) -> Result<()> {
        if self
            .mirror_dir
            .as_ref()
            .is_some_and(|p| p.as_os_str().is_empty())
        {
            bail!("confluence.mirror_dir must not be empty");
        }
        if self.allow_local_agent_reads {
            self.agent_root()?;
        }
        Ok(())
    }

    pub(crate) fn agent_root(&self) -> Result<&Path> {
        if !self.allow_local_agent_reads {
            bail!("Yerel ajan alıntıları kapalı; [confluence].allow_local_agent_reads gerekli");
        }
        let root = self
            .mirror_dir
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Yerel ajan alıntıları için açık mirror_dir gerekli"))?;
        if !root.is_absolute()
            || root.parent().is_none()
            || root.components().any(|c| c == Component::ParentDir)
        {
            bail!("Yerel ajan ayna kökü kesin mutlak klasör olmalı (.. yok)");
        }
        Ok(root)
    }
}
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConfluenceRequest {
    Search {
        cql: String,
        limit: u32,
    },
    Spaces {
        limit: u32,
    },
    Space {
        key: String,
    },
    Read {
        id: String,
    },
    Pull {
        id: String,
        depth: u32,
        children: bool,
    },
    Status {
        remote: bool,
    },
    Find {
        term: String,
        limit: u32,
    },
    Show {
        id: String,
    },
    LocalSearch {
        term: String,
        limit: u32,
    },
    LocalPage {
        page_id: String,
        start_line: u32,
        line_count: u32,
    },
    Diff {
        id: String,
    },
    GraphBuild {
        #[serde(default)]
        jira_projects: Vec<String>,
    },
    GraphNeighbors {
        id: String,
        depth: u32,
    },
    GraphPath {
        from: String,
        to: String,
    },
    GraphOrphans,
    GraphBrokenLinks,
    WikiInit,
    WikiLint,
    WikiStale,
    MigratePreview,
    MigrateApply {
        confirmed: bool,
    },
    PushPreview {
        id: String,
    },
    Push {
        id: String,
        preview_sha256: String,
        confirmed: bool,
    },
}

// Same lock in desktop HTTP and MCP stdio processes using the same configured state_dir.
pub(crate) fn operation_lock(state_dir: &Path) -> Result<crate::file_lock::FileLock> {
    crate::file_lock::FileLock::try_acquire(&state_dir.join("confluence.lock"))?
        .ok_or_else(|| anyhow::anyhow!("Bir Confluence işlemi zaten çalışıyor"))
}
fn page(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 30
        || !id.bytes().all(|b| b.is_ascii_digit())
        || !id.bytes().any(|b| b != b'0')
    {
        bail!("Geçerli sayısal Confluence sayfa ID'si gerekli");
    }
    Ok(())
}
fn single(s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty() || s.len() > max || s.starts_with('-') || s.chars().any(char::is_control)
    {
        bail!("Boş, çok uzun veya geçersiz sorgu");
    }
    Ok(())
}
fn node(id: &str) -> Result<()> {
    single(id, 240)
}
fn limit(n: u32) -> Result<()> {
    if !(1..=100).contains(&n) {
        bail!("Sonuç sınırı 1–100 olmalı");
    }
    Ok(())
}
impl ConfluenceRequest {
    pub fn args(&self, cfg: &ConfluenceConfig) -> Result<Vec<String>> {
        cfg.validate()?;
        use ConfluenceRequest::*;
        if let Some((name, _)) = self.agent_call()? {
            let root = cfg
                .agent_root()?
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Ayna yolu UTF-8 olmalı"))?;
            let mut a = vec![
                "confluence".into(),
                name.trim_start_matches("confluence_").replace('_', "-"),
            ];
            match self {
                LocalSearch { term, limit } => a.extend([term.clone(), format!("--limit={limit}")]),
                LocalPage {
                    page_id,
                    start_line,
                    line_count,
                } => a.extend([
                    page_id.clone(),
                    format!("--start-line={start_line}"),
                    format!("--line-count={line_count}"),
                ]),
                _ => unreachable!(),
            }
            a.push(format!("--confirm-root={root}"));
            return Ok(a);
        }
        let (mut a, mirror): (Vec<String>, bool) = match self {
            Search { cql, limit: n } => {
                single(cql, 4096)?;
                limit(*n)?;
                (
                    vec![
                        "search".into(),
                        format!("--cql={cql}"),
                        format!("--limit={n}"),
                    ],
                    false,
                )
            }
            Spaces { limit: n } => {
                limit(*n)?;
                (vec!["spaces".into(), format!("--limit={n}")], false)
            }
            Space { key } => {
                single(key, 120)?;
                if !key
                    .bytes()
                    .all(|x| x.is_ascii_alphanumeric() || b"~_-".contains(&x))
                {
                    bail!("Geçersiz space anahtarı");
                }
                (vec!["space".into(), key.clone()], false)
            }
            Read { id } => {
                page(id)?;
                (vec!["read".into(), id.clone()], false)
            }
            Pull {
                id,
                depth,
                children,
            } => {
                page(id)?;
                if *depth > 3 || (*children && *depth == 0) {
                    bail!("Alt sayfa derinliği 1–3 olmalı");
                }
                let mut a = vec!["pull".into(), id.clone(), format!("--depth={depth}")];
                if !children {
                    a.push("--no-children".into());
                }
                (a, true)
            }
            Status { remote } => {
                let mut a = vec!["status".into()];
                if *remote {
                    a.push("--remote".into());
                }
                (a, true)
            }
            Find { term, limit: n } => {
                single(term, 512)?;
                limit(*n)?;
                (
                    vec!["find".into(), term.clone(), format!("--limit={n}")],
                    true,
                )
            }
            LocalSearch { .. } | LocalPage { .. } => unreachable!(),
            Show { id } => {
                page(id)?;
                (vec!["show".into(), id.clone()], true)
            }
            Diff { id } => {
                page(id)?;
                (vec!["diff".into(), id.clone()], true)
            }
            GraphBuild { jira_projects } => {
                if jira_projects.len() > 25
                    || jira_projects.iter().any(|k| {
                        k.is_empty()
                            || k.len() > 30
                            || !k
                                .bytes()
                                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                            || !k.as_bytes()[0].is_ascii_uppercase()
                    })
                {
                    bail!("Jira proje anahtarları büyük harfli ve geçerli olmalı (en fazla 25)");
                }
                let mut a = vec!["graph".into(), "build".into()];
                if !jira_projects.is_empty() {
                    a.push(format!("--jira-projects={}", jira_projects.join(",")));
                }
                (a, true)
            }
            GraphNeighbors { id, depth } => {
                node(id)?;
                if !(1..=3).contains(depth) {
                    bail!("Graf derinliği 1–3 olmalı");
                }
                (
                    vec![
                        "graph".into(),
                        "neighbors".into(),
                        id.clone(),
                        format!("--depth={depth}"),
                    ],
                    true,
                )
            }
            GraphPath { from, to } => {
                node(from)?;
                node(to)?;
                (
                    vec!["graph".into(), "path".into(), from.clone(), to.clone()],
                    true,
                )
            }
            GraphOrphans => (vec!["graph".into(), "orphans".into()], true),
            GraphBrokenLinks => (vec!["graph".into(), "broken-links".into()], true),
            WikiInit => (vec!["wiki".into(), "init".into()], true),
            WikiLint => (vec!["wiki".into(), "lint".into()], true),
            WikiStale => (vec!["wiki".into(), "stale".into()], true),
            MigratePreview => (vec!["migrate".into()], true),
            MigrateApply { confirmed } => {
                if !confirmed {
                    bail!("Yerel taşıma için açık onay gerekli");
                }
                (vec!["migrate".into(), "--apply".into()], true)
            }
            PushPreview { id } => {
                page(id)?;
                (vec!["push".into(), id.clone(), "--dry-run".into()], true)
            }
            Push {
                id,
                preview_sha256,
                confirmed,
            } => {
                page(id)?;
                if !cfg.allow_push || !confirmed {
                    bail!("Gönderim kapalı veya onay eksik");
                }
                if preview_sha256.len() != 64
                    || !preview_sha256.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    bail!("Geçerli önizleme özeti gerekli");
                }
                (
                    vec![
                        "push".into(),
                        id.clone(),
                        format!("--expected-preview-sha256={preview_sha256}"),
                    ],
                    true,
                )
            }
        };
        if mirror {
            if let Some(p) = &cfg.mirror_dir {
                // Single argument prevents a configured path from becoming a flag.
                a.push(format!(
                    "--mirror={}",
                    p.to_str()
                        .ok_or_else(|| anyhow::anyhow!("Ayna yolu UTF-8 olmalı"))?
                ));
            } else if std::env::var_os("RADAR_MIRROR_DIR").is_none_or(|p| p.is_empty()) {
                bail!("Ayarlar → Confluence: mirror_dir veya RADAR_MIRROR_DIR tanımlayın");
            }
        }
        a.insert(0, "confluence".into());
        Ok(a)
    }
    /// Only these two request kinds cross the bounded agent authority.
    pub(crate) fn agent_call(&self) -> Result<Option<(&'static str, Value)>> {
        Ok(match self {
            Self::LocalSearch { term, limit } => {
                single(term, 256)?;
                if !(1..=50).contains(limit) {
                    bail!("Yerel alıntı araması 1–50 sonuç olmalı");
                }
                Some((
                    "confluence_local_search",
                    json!({"term":term,"limit":limit}),
                ))
            }
            Self::LocalPage {
                page_id,
                start_line,
                line_count,
            } => {
                page(page_id)?;
                if !(1..=1_000_000).contains(start_line) || !(1..=100).contains(line_count) {
                    bail!("Yerel alıntı 1–100 satır, başlangıç 1–1000000 olmalı");
                }
                Some((
                    "confluence_local_page",
                    json!({"page_id":page_id,"start_line":start_line,"line_count":line_count}),
                ))
            }
            _ => None,
        })
    }

    pub fn allowed_exit_codes(&self) -> &'static [i32] {
        if matches!(self, Self::WikiLint) {
            &[1]
        } else if matches!(
            self,
            Self::Status { remote: false }
                | Self::Find { .. }
                | Self::Show { .. }
                | Self::Diff { .. }
                | Self::LocalSearch { .. }
                | Self::LocalPage { .. }
        ) {
            // Radar writes bounded partial JSON then exits 3. Preserve evidence
            // so UI/CLI/MCP can visibly distinguish partial from clean.
            &[3]
        } else {
            &[]
        }
    }
    pub fn validate_response(&self, result: &Value) -> Result<()> {
        use ConfluenceRequest::*;
        let ok = match self {
            Search { .. } | Spaces { .. } => result["results"].is_array(),
            Space { key } => result["key"] == *key,
            Read { id } => result["id"] == *id && result["body_markdown"].is_string(),
            Pull { .. } => {
                result["pulled"].is_array()
                    && result["skipped"].is_array()
                    && result["failed"].is_array()
            }
            Status { remote: true } | GraphOrphans => result["pages"].is_array(),
            Status { remote: false } => {
                local_evidence(result)
                    && result["remote_checked"] == false
                    && result["pages"].is_array()
            }
            Find { limit, .. } => {
                local_evidence(result)
                    && result["hits"]
                        .as_array()
                        .is_some_and(|rows| rows.len() <= *limit as usize)
            }
            Show { id } => {
                local_evidence(result)
                    && result["id"] == *id
                    && result["markdown"].is_string()
                    && result["dirty"].is_boolean()
            }
            Diff { id } => {
                local_evidence(result) && result["id"] == *id && result["lines"].is_array()
            }
            LocalSearch { limit, .. } => {
                agent_evidence(result)
                    && only_fields(result, AGENT_SEARCH_FIELDS)
                    && result["limit_reached"].is_boolean()
                    && (result["limit_reached"] == false || result["complete"] == false)
                    && result["hits"].as_array().is_some_and(|rows| {
                        rows.len() <= *limit as usize
                            && result["count"] == rows.len()
                            && rows.iter().all(|r| {
                                only_fields(r, AGENT_HIT_FIELDS)
                                    && agent_identity(r)
                                    && valid_excerpt(r)
                            })
                    })
            }
            LocalPage {
                page_id,
                start_line,
                line_count,
            } => {
                agent_evidence(result)
                    && only_fields(result, AGENT_PAGE_FIELDS)
                    && agent_identity(result)
                    && result["page_id"] == *page_id
                    && result["start_line"] == *start_line
                    && result["lines"].as_array().is_some_and(|rows| {
                        let next = u64::from(*start_line) + rows.len() as u64;
                        rows.len() <= *line_count as usize
                            && result["total_lines"].as_u64().is_some_and(|total| {
                                u64::from(*start_line) <= total.max(1)
                                    && (next <= total && result["next_line"] == next
                                        || next > total && result["next_line"].is_null())
                            })
                            && rows.iter().enumerate().all(|(i, r)| {
                                only_fields(r, &["line", "excerpt", "excerpt_truncated"])
                                    && valid_excerpt(r)
                                    && r["line"].as_u64() == Some(u64::from(*start_line) + i as u64)
                            })
                    })
            }
            GraphBuild { .. } => result["nodes"].is_u64() && result["edges"].is_u64(),
            GraphNeighbors { .. } => result["nodes"].is_array() && result["edges"].is_array(),
            GraphPath { .. } => result["found"].is_boolean(),
            GraphBrokenLinks => result["links"].is_array(),
            WikiLint | WikiStale => result["issues"].is_array(),
            WikiInit => result["created"].is_array(),
            MigratePreview | MigrateApply { .. } => result["pages"].is_array(),
            PushPreview { id } => {
                result["id"] == *id
                    && matches!(result["status"].as_str(), Some("dry-run" | "unchanged"))
            }
            Push { id, .. } => {
                result["id"] == *id
                    && result["status"] == "pushed"
                    && result["new_version"].is_u64()
            }
        };
        if !ok {
            bail!("Radar geçersiz veya beklenmeyen Confluence yanıtı döndürdü");
        }
        Ok(())
    }
}

/// Local desktop/CLI read only. No remote or write request variants can pass.
pub async fn read_local(
    request: &ConfluenceRequest,
    config: &crate::config::TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    if !matches!(
        request,
        ConfluenceRequest::Status { remote: false }
            | ConfluenceRequest::Find { .. }
            | ConfluenceRequest::Show { .. }
            | ConfluenceRequest::Diff { .. }
            | ConfluenceRequest::LocalSearch { .. }
            | ConfluenceRequest::LocalPage { .. }
    ) {
        bail!("Yalnızca açıkça yerel okuma işlemleri desteklenir");
    }
    let _lock = operation_lock(state_dir)?;
    crate::radar_bridge::RadarBridge::new(&config.radar, cwd)
        .confluence(request, &config.confluence)
        .await
}

fn local_evidence(v: &Value) -> bool {
    v["source"] == "local_mirror"
        && v["complete"].is_boolean()
        && v["issue_count"].is_u64()
        && (v["issue_count"] == 0 || v["complete"] == false)
}
const AGENT_SEARCH_FIELDS: &[&str] = &[
    "count",
    "hits",
    "limit_reached",
    "output_limited",
    "excerpt_truncated",
    "source",
    "complete",
    "issue_count",
    "issues",
    "bytes_read",
    "entries_scanned",
    "remote_checked",
    "scope_profile",
];
const AGENT_HIT_FIELDS: &[&str] = &[
    "page_id",
    "title",
    "title_truncated",
    "version",
    "content_sha256",
    "dirty",
    "line",
    "excerpt",
    "excerpt_truncated",
];
const AGENT_PAGE_FIELDS: &[&str] = &[
    "page_id",
    "title",
    "title_truncated",
    "version",
    "dirty",
    "content_sha256",
    "start_line",
    "lines",
    "total_lines",
    "next_line",
    "output_limited",
    "excerpt_truncated",
    "source",
    "complete",
    "issue_count",
    "issues",
    "bytes_read",
    "entries_scanned",
    "remote_checked",
    "scope_profile",
];
fn only_fields(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())))
}
fn agent_evidence(v: &Value) -> bool {
    local_evidence(v)
        && v["remote_checked"] == false
        && v["scope_profile"]
            .as_str()
            .is_some_and(|p| !p.is_empty() && p.len() <= 256)
        && v["issues"].as_array().is_some_and(|rows| {
            rows.iter().all(|r| {
                only_fields(r, &["path", "error"])
                    && r["path"].is_string()
                    && r["error"].is_string()
            })
        })
        && v["output_limited"].is_boolean()
        && v["excerpt_truncated"].is_boolean()
        && (v["output_limited"] == false && v["excerpt_truncated"] == false
            || v["complete"] == false)
}
fn agent_identity(v: &Value) -> bool {
    v["page_id"].as_str().is_some_and(|id| page(id).is_ok())
        && v["version"].is_u64()
        && v["dirty"].is_boolean()
        && v["title_truncated"].is_boolean()
        && v["title"].as_str().is_some_and(|s| s.len() <= 1024)
        && v["content_sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn valid_excerpt(v: &Value) -> bool {
    v["line"].as_u64().is_some_and(|n| n > 0)
        && v["excerpt"].as_str().is_some_and(|s| s.len() <= 1024)
        && v["excerpt_truncated"].is_boolean()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> ConfluenceConfig {
        ConfluenceConfig {
            mirror_dir: Some(PathBuf::from("C:/docs/Confluence ayna")),
            allow_push: false,
            allow_local_agent_reads: false,
        }
    }
    #[test]
    fn rejects_arbitrary_flags_paths_and_unapproved_push() {
        assert!(
            serde_json::from_str::<ConfluenceRequest>(
                r#"{"action":"pull","id":"5","depth":1,"children":false,"overwrite_dirty":true}"#
            )
            .is_err()
        );
        assert!(
            ConfluenceRequest::Read {
                id: "--profile".into()
            }
            .args(&config())
            .is_err()
        );
        assert!(
            ConfluenceRequest::Pull {
                id: "1".into(),
                depth: 50,
                children: true
            }
            .args(&config())
            .is_err()
        );
        assert!(
            ConfluenceRequest::PushPreview {
                id: "../page".into()
            }
            .args(&config())
            .is_err()
        );
        assert!(
            ConfluenceRequest::Push {
                id: "1".into(),
                preview_sha256: "a".repeat(64),
                confirmed: true
            }
            .args(&config())
            .is_err()
        );
        let mut cfg = config();
        cfg.allow_push = true;
        assert!(
            ConfluenceRequest::Push {
                id: "1".into(),
                preview_sha256: "a".repeat(64),
                confirmed: false
            }
            .args(&cfg)
            .is_err()
        );
        let a = ConfluenceRequest::Push {
            id: "1".into(),
            preview_sha256: "a".repeat(64),
            confirmed: true,
        }
        .args(&cfg)
        .unwrap();
        assert_eq!(
            a,
            vec![
                "confluence",
                "push",
                "1",
                &format!("--expected-preview-sha256={}", "a".repeat(64)),
                "--mirror=C:/docs/Confluence ayna"
            ]
        );
        assert_eq!(
            ConfluenceRequest::Pull {
                id: "123".into(),
                depth: 0,
                children: false
            }
            .args(&cfg)
            .unwrap(),
            vec![
                "confluence",
                "pull",
                "123",
                "--depth=0",
                "--no-children",
                "--mirror=C:/docs/Confluence ayna"
            ]
        );
        assert_eq!(
            ConfluenceRequest::Diff { id: "7".into() }
                .args(&cfg)
                .unwrap(),
            vec![
                "confluence",
                "diff",
                "7",
                "--mirror=C:/docs/Confluence ayna"
            ]
        );
        assert!(
            ConfluenceRequest::Show { id: "--x".into() }
                .args(&cfg)
                .is_err()
        );
        assert!(
            ConfluenceRequest::MigrateApply { confirmed: false }
                .args(&cfg)
                .is_err()
        );
    }
    #[test]
    fn agent_excerpt_requires_exact_root_opt_in_and_bounded_evidence() {
        let mut cfg = config();
        let request = ConfluenceRequest::LocalPage {
            page_id: "42".into(),
            start_line: 1,
            line_count: 40,
        };
        assert!(request.args(&cfg).is_err());
        cfg.allow_local_agent_reads = true;
        cfg.mirror_dir = Some(PathBuf::from("relative"));
        assert!(request.args(&cfg).is_err());
        let root = tempfile::tempdir().unwrap();
        cfg.mirror_dir = Some(root.path().to_owned());
        let args = request.args(&cfg).unwrap();
        assert_eq!(
            args,
            vec![
                "confluence".to_owned(),
                "local-page".to_owned(),
                "42".to_owned(),
                "--start-line=1".to_owned(),
                "--line-count=40".to_owned(),
                format!("--confirm-root={}", root.path().display())
            ]
        );
        let data = json!({
            "source":"local_mirror","remote_checked":false,"complete":true,"issue_count":0,"issues":[],
            "scope_profile":"fixture","page_id":"42","title":"Fixture","title_truncated":false,
            "version":3,"dirty":true,"content_sha256":"a".repeat(64),
            "start_line":1,"lines":[{"line":1,"excerpt":"text","excerpt_truncated":false}],
            "total_lines":1,"next_line":null,"output_limited":false,"excerpt_truncated":false
        });
        request.validate_response(&data).unwrap();
        for (field, value) in [
            ("page_id", json!("43")),
            ("source", json!("remote")),
            ("remote_checked", json!(true)),
            ("content_sha256", json!("wrong")),
            ("markdown", json!("unbounded")),
            ("next_line", json!(1)),
            ("issue_count", json!(1)),
            (
                "lines",
                json!([{"line":2,"excerpt":"text","excerpt_truncated":false}]),
            ),
        ] {
            let mut bad = data.clone();
            bad[field] = value;
            assert!(request.validate_response(&bad).is_err(), "{field}");
        }
        assert!(
            ConfluenceRequest::LocalSearch {
                term: "x".into(),
                limit: 51
            }
            .args(&cfg)
            .is_err()
        );
        assert!(
            ConfluenceRequest::LocalPage {
                page_id: "../private".into(),
                start_line: 1,
                line_count: 40
            }
            .args(&cfg)
            .is_err()
        );
        assert!(
            ConfluenceRequest::Show { id: "42".into() }
                .validate_response(&json!({"id":"42","markdown":"old shape","dirty":false}))
                .is_err()
        );
    }
    #[test]
    fn checks_response_shapes_and_lint_nonzero_reports() {
        assert_eq!(ConfluenceRequest::WikiLint.allowed_exit_codes(), &[1]);
        assert!(
            ConfluenceRequest::WikiLint
                .validate_response(&serde_json::json!({"issues": [], "errors": 2}))
                .is_ok()
        );
        assert!(
            ConfluenceRequest::Read { id: "42".into() }
                .validate_response(&serde_json::json!({"id":"43","body_markdown":"x"}))
                .is_err()
        );
    }
}
