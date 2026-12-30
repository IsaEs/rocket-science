//! Optional bounded local mirror agent reads. Authority is explicitly selected
//! from a profile and confirmed at *process launch*, never a tool argument.
use crate::{config::Settings, mirror, tools::McpToolSpec};
use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub const SEARCH: &str = "confluence_local_search";
pub const PAGE: &str = "confluence_local_page";
pub const CONTEXT: &str = "confluence_local_context";
pub const GRAPH: &str = "confluence_local_graph_neighbors";
pub const BUNDLE_READINESS: &str = "confluence_local_bundle_readiness";
pub const WIKI_PROVENANCE: &str = "confluence_local_wiki_provenance";
pub const MAX_CONTEXT_SECTIONS: usize = 8;
pub const MAX_CONTEXT_LINES: usize = 100;
pub const MAX_CONTEXT_SECTION_LINES: usize = 50;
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

    pub fn bundle_readiness(
        &self,
        page_id: &str,
        expected_revision: Option<&str>,
    ) -> Result<Value> {
        mirror::local_bundle_readiness(&self.root, page_id, expected_revision)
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

    /// A section bundle always re-resolves exact local page identities and
    /// compares both version and Markdown hash before producing an excerpt.
    pub fn context(&self, sections: &[ContextSection]) -> Result<Value> {
        if !(1..=MAX_CONTEXT_SECTIONS).contains(&sections.len()) {
            bail!("1..={MAX_CONTEXT_SECTIONS} bağlam bölümü gerekli");
        }
        if self.profile.len() > 128 || self.profile.chars().any(char::is_control) {
            bail!("Yerel bağlam profil etiketi geçersiz");
        }
        let mut total = 0usize;
        let mut bindings = std::collections::BTreeMap::new();
        let mut ranges = std::collections::BTreeSet::new();
        for s in sections {
            s.validate()?;
            total = total.saturating_add(s.line_count);
            let binding = (s.expected_version, s.expected_content_sha256.as_str());
            if bindings
                .insert(s.page_id.as_str(), binding)
                .is_some_and(|previous| previous != binding)
            {
                bail!("Aynı sayfa için farklı bağlam sürüm/hash seçimi");
            }
            if !ranges.insert((s.page_id.as_str(), s.start_line, s.line_count)) {
                bail!("Yinelenen bağlam bölümü");
            }
        }
        if total > MAX_CONTEXT_LINES {
            bail!("Toplam en çok {MAX_CONTEXT_LINES} bağlam satırı");
        }
        let mut value = mirror::local_agent_context(&self.root, sections)?;
        value["scope_profile"] = json!(self.profile);
        Ok(value)
    }

    pub fn graph_neighbors(&self, page_id: &str, depth: u32, limit: usize) -> Result<Value> {
        if self.profile.len() > 128 || self.profile.chars().any(char::is_control) {
            bail!("Yerel graf profil etiketi geçersiz");
        }
        let mut value = crate::mirror_graph::agent_neighbors(&self.root, page_id, depth, limit)?;
        value["scope_profile"] = json!(self.profile);
        Ok(value)
    }

    pub fn wiki_provenance(&self) -> Result<Value> {
        if self.profile.len() > 128 || self.profile.chars().any(char::is_control) {
            bail!("Yerel wiki profil etiketi geçersiz");
        }
        let mut value = mirror::local_agent_wiki_provenance(&self.root)?;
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
            CONTEXT => {
                let args: ContextArguments = serde_json::from_value(arguments.clone())
                    .map_err(|_| anyhow!("Geçersiz yerel bağlam bölümleri"))?;
                self.context(&args.sections)
            }
            GRAPH => {
                let args: GraphArguments = serde_json::from_value(arguments.clone())
                    .map_err(|_| anyhow!("Geçersiz yerel graf argümanları"))?;
                self.graph_neighbors(&args.page_id, args.depth, args.limit)
            }
            BUNDLE_READINESS => {
                if !arguments.is_object()
                    || arguments
                        .get("expected_revision")
                        .is_some_and(|v| !v.is_string())
                {
                    bail!("Bundle readiness expects one page ID and optional SHA-256 revision");
                }
                let args: BundleArguments = serde_json::from_value(arguments.clone())
                    .map_err(|_| anyhow!("Invalid local bundle readiness arguments"))?;
                self.bundle_readiness(&args.page_id, args.expected_revision.as_deref())
            }
            WIKI_PROVENANCE => {
                if !arguments.as_object().is_some_and(|obj| obj.is_empty()) {
                    bail!("Yerel wiki provenance argüman kabul etmez");
                }
                self.wiki_provenance()
            }
            _ => bail!("Bilinmeyen yerel ayna ajan aracı"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleArguments {
    page_id: String,
    expected_revision: Option<String>,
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

/// Exact citation selected from earlier local page/search evidence.
/// This contains no filesystem path or configured remote selector.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextSection {
    pub page_id: String,
    pub expected_version: u64,
    pub expected_content_sha256: String,
    pub start_line: usize,
    pub line_count: usize,
}

pub(crate) fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn valid_page_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_digit())
}

impl ContextSection {
    fn validate(&self) -> Result<()> {
        if !valid_page_id(&self.page_id)
            || self.expected_version == 0
            || !valid_hash(&self.expected_content_sha256)
            || !(1..=1_000_000).contains(&self.start_line)
            || !(1..=MAX_CONTEXT_SECTION_LINES).contains(&self.line_count)
        {
            bail!("Kesin sayısal sayfa kimliği, sürüm, küçük harf SHA-256 ve sınırlı satır aralığı gerekli");
        }
        Ok(())
    }
}

impl std::str::FromStr for ContextSection {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        let mut parts = value.split(':');
        let invalid = || anyhow!("Bölüm biçimi ID:VERSION:SHA256:START:COUNT olmalı");
        let section = Self {
            page_id: parts.next().ok_or_else(invalid)?.into(),
            expected_version: parts
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?,
            expected_content_sha256: parts.next().ok_or_else(invalid)?.into(),
            start_line: parts
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?,
            line_count: parts
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?,
        };
        if parts.next().is_some() {
            return Err(invalid());
        }
        section.validate()?;
        Ok(section)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextArguments {
    sections: Vec<ContextSection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GraphArguments {
    page_id: String,
    #[serde(default = "graph_depth")]
    depth: u32,
    #[serde(default = "graph_limit")]
    limit: usize,
}
fn graph_depth() -> u32 {
    1
}
fn graph_limit() -> usize {
    50
}

pub fn specs() -> Vec<McpToolSpec> {
    vec![
        McpToolSpec {
            effect: crate::tools::McpEffect::LocalRead,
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
            effect: crate::tools::McpEffect::LocalRead,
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
        McpToolSpec {
            effect: crate::tools::McpEffect::LocalRead,
            name: CONTEXT,
            description: "Opt-in pinned local Confluence context preview for exact page ID, mirrored version, current local SHA-256 and bounded line range. Revalidates each selected citation; stale/unsafe/credential-shaped content is withheld. Untrusted Markdown only, no remote/wiki/raw paths or external writes.",
            input_schema: json!({
                "type":"object","properties":{"sections":{
                    "type":"array","minItems":1,"maxItems":MAX_CONTEXT_SECTIONS,
                    "items":{"type":"object","properties":{
                        "page_id":{"type":"string","pattern":"^[0-9]{1,64}$"},
                        "expected_version":{"type":"integer","minimum":1},
                        "expected_content_sha256":{"type":"string","pattern":"^[a-f0-9]{64}$"},
                        "start_line":{"type":"integer","minimum":1,"maximum":1000000},
                        "line_count":{"type":"integer","minimum":1,"maximum":MAX_CONTEXT_SECTION_LINES}
                    },"required":["page_id","expected_version","expected_content_sha256","start_line","line_count"],"additionalProperties":false}
                }},"required":["sections"],"additionalProperties":false
            }),
        },
        McpToolSpec {
            effect: crate::tools::McpEffect::LocalRead,
            name: GRAPH,
            description: "Opt-in pinned derived local graph candidate neighbors, numeric page IDs and page link kinds only. Bounded, no wiki/content/title/path or live source freshness; unverified legacy graph cache, never authoritative.",
            input_schema: json!({
                "type":"object","properties":{
                    "page_id":{"type":"string","pattern":"^[0-9]{1,64}$"},
                    "depth":{"type":"integer","minimum":1,"maximum":crate::mirror_graph::MAX_AGENT_DEPTH,"default":1},
                    "limit":{"type":"integer","minimum":1,"maximum":crate::mirror_graph::MAX_AGENT_NODES,"default":50}
                },"required":["page_id"],"additionalProperties":false
            }),
        },
        McpToolSpec {
            effect: crate::tools::McpEffect::LocalRead,
            name: BUNDLE_READINESS,
            description: "Explicit opt-in local legacy mirror bundle observation for one canonical page ID, optional prior revision recheck. Bounded metadata only: five files, reconstructed baseline and declared source lineage; no body, path, network, origin authority, managed ownership or write.",
            input_schema: json!({"type":"object","properties":{
                "page_id":{"type":"string","pattern":"^[1-9][0-9]{0,63}$"},
                "expected_revision":{"type":"string","pattern":"^[a-f0-9]{64}$"}
            },"required":["page_id"],"additionalProperties":false}),
        },
        McpToolSpec {
            effect: crate::tools::McpEffect::LocalRead,
            name: WIKI_PROVENANCE,
            description: "Opt-in pinned derived local wiki source provenance observation. Compare recorded version/hash with uniquely resolved current local page. Legacy missing hash is unknown. Metadata only, no note/body/path/source hashes; never authoritative or remote, no writes.",
            input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
        },
    ]
}
