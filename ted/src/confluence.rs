//! Typed, manual-only Confluence UI actions. Never accept arbitrary CLI flags or paths.
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfluenceConfig {
    /// An explicit local mirror; otherwise Radar uses RADAR_MIRROR_DIR.
    pub mirror_dir: Option<PathBuf>,
    /// A push still requires an exact dry-run fingerprint and explicit user confirmation.
    pub allow_push: bool,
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
        Ok(())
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
pub(crate) fn operation_lock(state_dir: &Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(state_dir)?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state_dir.join("confluence.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .map_err(|_| anyhow::anyhow!("Bir Confluence işlemi zaten çalışıyor"))?;
    Ok(lock)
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
    pub fn allowed_exit_codes(&self) -> &'static [i32] {
        if matches!(self, Self::WikiLint) {
            &[1]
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
            Status { .. } | GraphOrphans => result["pages"].is_array(),
            Find { .. } => result["hits"].is_array(),
            Show { id } => result["id"] == *id && result["markdown"].is_string(),
            Diff { id } => result["id"] == *id && result["lines"].is_array(),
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

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> ConfluenceConfig {
        ConfluenceConfig {
            mirror_dir: Some(PathBuf::from("C:/docs/Confluence ayna")),
            allow_push: false,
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
