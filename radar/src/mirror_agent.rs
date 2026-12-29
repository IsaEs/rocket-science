//! Optional bounded local mirror agent reads. Authority is explicitly selected
//! from a profile and confirmed at *process launch*, never a tool argument.
use crate::{config::Settings, mirror, tools::McpToolSpec};
use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub const SEARCH: &str = "confluence_local_search";
pub const PAGE: &str = "confluence_local_page";
pub const DEFAULT_HITS: usize = 20;
pub const DEFAULT_LINES: usize = 40;
pub const MAX_HITS: usize = 50;
pub const MAX_LINES: usize = 100;
pub const MAX_TERM_BYTES: usize = 256;

/// Parsing failures may quote invalid config values, including token-like
/// strings. Keep this new local capability's diagnostics value-free without
/// changing the existing remote settings loader's behavior.
pub fn load_settings(cwd: Option<&Path>) -> Result<Settings> {
    let loaded = match cwd {
        Some(cwd) => Settings::load_from(cwd),
        None => Settings::load(),
    };
    loaded.map_err(|_| anyhow!("Yerel ajan ayarları okunamadı veya geçersiz"))
}

#[derive(Debug)]
pub struct Scope {
    root: mirror::AgentRoot,
    profile: String,
}

impl Scope {
    /// The configured profile's exact root and separately supplied process
    /// launch root must agree BEFORE either is inspected. The path is then
    /// canonicalized and validated by Stage A; no caller can redirect it.
    pub fn from_settings(
        settings: &Settings,
        profile: Option<&str>,
        confirmed: &Path,
    ) -> Result<Self> {
        let profile = profile.unwrap_or(&settings.active_profile).to_owned();
        let cfg = settings
            .profile(Some(&profile))
            .map_err(|_| anyhow!("Yerel ajan ayna profili bulunamadı"))?
            .confluence_local
            .as_ref()
            .filter(|cfg| cfg.enabled)
            .ok_or_else(|| anyhow!("Yerel ajan ayna okuması bu profil için etkin değil"))?;
        let root = cfg
            .root
            .as_deref()
            .ok_or_else(|| anyhow!("Yerel ayna kökü tanımlı değil"))?;
        let normalize = |p: &Path| -> Result<PathBuf> {
            if !p.is_absolute() || p.components().any(|c| c == Component::ParentDir) {
                bail!("Yerel ajan ayna kökü kesin mutlak yol olmalı (.. yok)");
            }
            #[cfg(windows)]
            if matches!(p.components().next(), Some(Component::Prefix(prefix))
                if !matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
            {
                bail!("Yerel ajan ayna kökü yerel sürücü yolu olmalı");
            }
            Ok(p.components().collect())
        };
        let root = normalize(root)?;
        if root != normalize(confirmed)? {
            bail!("Onaylanan kök profilin tanımlı mutlak ayna köküyle birebir eşleşmiyor");
        }
        Ok(Self {
            root: mirror::pin_local_agent_root(&root).map_err(|_| {
                anyhow!("Yerel ajan ayna kökü güvenli ve geçerli olarak doğrulanamadı")
            })?,
            profile,
        })
    }

    /// Read-only sync comparison uses the same startup-pinned root, not a new
    /// user path or a reload of the profile after MCP launch.
    pub(crate) fn sync_preview_snapshot(&self, id: &str) -> Result<mirror::SyncLocalEvidence> {
        mirror::sync_local_snapshot(&self.root, id)
    }

    pub fn search(&self, term: &str, limit: usize) -> Result<Value> {
        if term.trim().is_empty() || term.len() > MAX_TERM_BYTES || !(1..=MAX_HITS).contains(&limit)
        {
            bail!("Boş olmayan en çok {MAX_TERM_BYTES} bayt terim ve 1..={MAX_HITS} limit gerekli");
        }
        let mut value = mirror::local_agent_search(&self.root, term, limit)?;
        value["scope_profile"] = json!(self.profile);
        Ok(value)
    }

    pub fn page(&self, page_id: &str, start_line: usize, line_count: usize) -> Result<Value> {
        if page_id.is_empty() || page_id.len() > 64 || !page_id.bytes().all(|b| b.is_ascii_digit())
        {
            bail!("Kesin sayısal sayfa kimliği gerekli (yol kabul edilmez)");
        }
        if !(1..=1_000_000).contains(&start_line) || !(1..=MAX_LINES).contains(&line_count) {
            bail!("Geçerli satır başlangıcı (1..=1000000) ve 1..={MAX_LINES} satır gerekli");
        }
        let mut value = mirror::local_agent_page(&self.root, page_id, start_line, line_count)?;
        value["scope_profile"] = json!(self.profile);
        Ok(value)
    }

    pub fn call(&self, name: &str, arguments: &Value) -> Result<Value> {
        match name {
            SEARCH => {
                let args: SearchArguments = serde_json::from_value(arguments.clone())
                    .map_err(|_| anyhow!("Geçersiz yerel ayna arama argümanları (term, limit)"))?;
                self.search(&args.term, args.limit)
            }
            PAGE => {
                let args: PageArguments = serde_json::from_value(arguments.clone())
                    .map_err(|_| anyhow!("Geçersiz yerel ayna sayfa argümanları (page_id, start_line, line_count)"))?;
                self.page(&args.page_id, args.start_line, args.line_count)
            }
            _ => bail!("Bilinmeyen yerel ayna ajan aracı"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArguments {
    term: String,
    #[serde(default = "default_hits")]
    limit: usize,
}
fn default_hits() -> usize {
    DEFAULT_HITS
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageArguments {
    page_id: String,
    #[serde(default = "first_line")]
    start_line: usize,
    #[serde(default = "default_lines")]
    line_count: usize,
}
fn first_line() -> usize {
    1
}
fn default_lines() -> usize {
    DEFAULT_LINES
}

pub fn specs() -> Vec<McpToolSpec> {
    vec![
        McpToolSpec {
            name: SEARCH,
            description: "Only explicitly opted-in, process-pinned local Confluence mirror: bounded search excerpts with page ID, last mirrored version, current content SHA-256 and line. Never remote, raw XHTML or arbitrary paths.",
            input_schema: json!({
                "type":"object","properties":{
                    "term":{"type":"string","minLength":1,"maxLength":MAX_TERM_BYTES},
                    "limit":{"type":"integer","minimum":1,"maximum":MAX_HITS,"default":DEFAULT_HITS}
                },"required":["term"],"additionalProperties":false
            }),
        },
        McpToolSpec {
            name: PAGE,
            description: "Only explicitly opted-in, process-pinned local Confluence mirror: bounded line excerpts for an exact numeric page ID; version is last mirrored, current SHA-256 and dirty status refer to local Markdown. No path or raw/full page parameter.",
            input_schema: json!({
                "type":"object","properties":{
                    "page_id":{"type":"string","pattern":"^[0-9]{1,64}$"},
                    "start_line":{"type":"integer","minimum":1,"maximum":1000000,"default":1},
                    "line_count":{"type":"integer","minimum":1,"maximum":MAX_LINES,"default":DEFAULT_LINES}
                },"required":["page_id"],"additionalProperties":false
            }),
        },
    ]
}
