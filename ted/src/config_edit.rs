//! Editing `ted.toml` from the UI: validate the text, back up the old file, write atomically.
//!
//! The file is edited as text, so comments and key order survive untouched.

use crate::config::TedConfig;
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

const KEEP_BACKUPS: usize = 10;

#[derive(Debug, Serialize)]
pub struct Loaded {
    pub path: String,
    pub text: String,
    pub sections: Vec<String>,
}

/// Parses and validates configuration text without touching the disk.
pub fn validate_text(text: &str) -> Result<()> {
    TedConfig::parse(text)?.validate()
}

/// Top-level `[section]` / `[[section]]` names, in file order, without duplicates.
pub fn sections(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let rest = rest.trim_start_matches('[');
        let name = rest.split([']', '.']).next().unwrap_or("").trim();
        if !name.is_empty() && !out.iter().any(|s| s == name) {
            out.push(name.to_string());
        }
    }
    out
}

pub fn load(path: &Path) -> Result<Loaded> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
    Ok(Loaded {
        path: path.display().to_string(),
        sections: sections(&text),
        text,
    })
}

fn backup_dir(path: &Path) -> PathBuf {
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join("config-backups")
}

/// Validates `text`, copies the current file to `config-backups/` and replaces it.
/// Returns the backup path (if there was a file to back up).
pub fn save(path: &Path, text: &str) -> Result<Option<PathBuf>> {
    validate_text(text)?;
    let backup = if path.exists() {
        let dir = backup_dir(path);
        std::fs::create_dir_all(&dir)?;
        let stamp = chrono::Local::now().format("%Y%m%dT%H%M%S%.3f");
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ted.toml");
        let target = dir.join(format!("{name}.{stamp}.bak"));
        std::fs::copy(path, &target).context("Cannot back up the current configuration")?;
        prune(&dir);
        Some(target)
    } else {
        None
    };
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).context("Cannot replace the configuration file")?;
    Ok(backup)
}

fn prune(dir: &Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.sort();
    if files.len() > KEEP_BACKUPS {
        for old in &files[..files.len() - KEEP_BACKUPS] {
            std::fs::remove_file(old).ok();
        }
    }
}

// ---------- Form view: the same file as typed fields ----------

/// One editable setting for the form view. `default` marks keys missing from the file; the
/// value then comes from the example or optional catalog; explicitly adding it creates the key.
#[derive(Debug, Serialize, PartialEq)]
pub struct Field {
    pub path: Vec<String>,
    /// Table the key lives in, e.g. `jira` or `trace.environments[0]`.
    pub section: String,
    pub key: String,
    /// string, int, float, bool, list (of strings), or a compound TOML value.
    pub kind: &'static str,
    pub value: serde_json::Value,
    pub default: bool,
    /// The comment written after the value, if any.
    pub comment: String,
}

#[derive(Debug, serde::Deserialize)]
pub struct Change {
    pub path: Vec<String>,
    /// `null` removes the key (back to its default).
    pub value: serde_json::Value,
}

const EXAMPLE: &str = include_str!("../ted.example.toml");
// Optional settings deliberately commented out in the install template. These are
// type examples for the add-picker, never automatically inserted into user configs.
const OPTIONAL: &str = r#"
[confluence]
mirror_dir = ""
[worklog.meeting]
issue = ""
issue_type = ""
[releases]
default_project = ""
repos = {}
[triage]
jql = ""
rubric = ""
[compare]
secret_pattern = ""
secret_value_pattern = ""
[update]
repo = ""
base = ""
proxy = ""
[agent]
command = []
name = ""
mode = "background"
auto_run = false
terminal = []
[agent.ai]
base_url = ""
text_chat_enabled = false
model = ""
[release_notes]
key_pattern = ""
"#;

fn field_of(
    path: &[String],
    section: &str,
    item: &toml_edit::Item,
    default: bool,
) -> Option<Field> {
    use toml_edit::Value;
    let value = item.as_value()?;
    let (kind, json) = match value {
        Value::String(s) => ("string", serde_json::json!(s.value())),
        Value::Integer(i) => ("int", serde_json::json!(i.value())),
        Value::Float(f) => ("float", serde_json::json!(f.value())),
        Value::Boolean(b) => ("bool", serde_json::json!(b.value())),
        Value::Array(a) => {
            let items: Option<Vec<&str>> = a.iter().map(|v| v.as_str()).collect();
            if let Some(items) = items {
                ("list", serde_json::json!(items))
            } else {
                ("toml", serde_json::json!(value.to_string().trim()))
            }
        }
        _ => ("toml", serde_json::json!(value.to_string().trim())),
    };
    let comment = value
        .decor()
        .suffix()
        .and_then(|s| s.as_str())
        .map(|s| s.trim().trim_start_matches('#').trim().to_string())
        .unwrap_or_default();
    Some(Field {
        path: path.to_vec(),
        section: section.to_string(),
        key: path.last().cloned().unwrap_or_default(),
        kind,
        value: json,
        default,
        comment,
    })
}

fn walk(table: &toml_edit::Table, path: &mut Vec<String>, section: &str, out: &mut Vec<Field>) {
    for (key, item) in table.iter() {
        path.push(key.to_string());
        let name = if section.is_empty() {
            key.to_string()
        } else {
            format!("{section}.{key}")
        };
        match item {
            toml_edit::Item::Table(t) => walk(t, path, &name, out),
            toml_edit::Item::ArrayOfTables(arr) => {
                for (i, t) in arr.iter().enumerate() {
                    path.push(i.to_string());
                    walk(t, path, &format!("{name}[{i}]"), out);
                    path.pop();
                }
            }
            other => {
                if let Some(f) = field_of(path, section, other, false) {
                    out.push(f);
                }
            }
        }
        path.pop();
    }
}

/// Typed fields of `text`, followed by keys of plain (non-array) sections that only the
/// example file knows, flagged `default`.
pub fn fields(text: &str) -> Result<Vec<Field>> {
    let doc: toml_edit::DocumentMut = text.parse().context("Cannot parse ted.toml")?;
    let mut out = Vec::new();
    walk(doc.as_table(), &mut Vec::new(), "", &mut out);
    let example: toml_edit::DocumentMut = EXAMPLE.parse().context("Bad example file")?;
    let mut extra = Vec::new();
    walk(example.as_table(), &mut Vec::new(), "", &mut extra);
    let optional: toml_edit::DocumentMut = OPTIONAL.parse().context("Bad optional catalog")?;
    walk(optional.as_table(), &mut Vec::new(), "", &mut extra);
    for mut f in extra {
        // Array elements differ per file; only plain tables get defaults.
        if f.path.iter().any(|p| p.parse::<usize>().is_ok()) || f.path.len() < 2 {
            continue;
        }
        if out.iter().all(|o| o.path != f.path) {
            f.default = true;
            out.push(f);
        }
    }
    Ok(out)
}

fn to_value(v: &serde_json::Value) -> Result<toml_edit::Value> {
    use serde_json::Value as J;
    Ok(match v {
        J::String(s) => s.as_str().into(),
        J::Bool(b) => (*b).into(),
        J::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().context("Bad number")?.into(),
        },
        J::Array(items) => {
            let mut arr = toml_edit::Array::new();
            for item in items {
                arr.push(item.as_str().context("Lists hold strings only")?);
            }
            arr.into()
        }
        J::Object(map) if map.len() == 1 && map.contains_key("$toml") => {
            let raw = map["$toml"].as_str().context("Expected TOML value text")?;
            let doc: toml_edit::DocumentMut = format!("value = {raw}")
                .parse()
                .context("Geçersiz TOML değeri")?;
            if doc.as_table().len() != 1 {
                anyhow::bail!("Yalnızca tek bir TOML değeri girin");
            }
            doc.get("value")
                .and_then(toml_edit::Item::as_value)
                .cloned()
                .context("TOML değeri gerekli")?
        }
        _ => anyhow::bail!("Unsupported value"),
    })
}

fn set_in(table: &mut toml_edit::Table, path: &[String], value: &serde_json::Value) -> Result<()> {
    use toml_edit::{Item, Table};
    let (first, rest) = path.split_first().context("Empty path")?;
    if rest.is_empty() {
        if value.is_null() {
            table.remove(first);
            return Ok(());
        }
        let mut new = to_value(value)?;
        if let Some(old) = table.get(first).and_then(Item::as_value) {
            *new.decor_mut() = old.decor().clone();
        }
        table.insert(first, Item::Value(new));
        return Ok(());
    }
    if rest == ["+"] {
        let raw = value
            .get("$table")
            .and_then(|v| v.as_str())
            .context("Yeni kayıt için TOML alanları gerekli")?;
        let entry: toml_edit::DocumentMut = raw.parse().context("Geçersiz yeni kayıt")?;
        if entry.as_table().is_empty() {
            anyhow::bail!("Yeni kayıt boş olamaz");
        }
        let arr = table
            .entry(first)
            .or_insert(Item::ArrayOfTables(toml_edit::ArrayOfTables::new()));
        arr.as_array_of_tables_mut()
            .context("Mevcut değer tablo dizisi değil")?
            .push(entry.into_table());
        return Ok(());
    }
    if let Some(Ok(index)) = rest.first().map(|s| s.parse::<usize>())
        && let Some(arr) = table.get_mut(first).and_then(Item::as_array_of_tables_mut)
    {
        let entry = arr.get_mut(index).context("No such array entry")?;
        return set_in(entry, &rest[1..], value);
    }
    let child = table.entry(first).or_insert(Item::Table(Table::new()));
    let child = child
        .as_table_mut()
        .with_context(|| format!("{first} is not a table"))?;
    set_in(child, rest, value)
}

/// Applies form edits to the text (comments and layout stay) and validates the result.
pub fn apply(text: &str, changes: &[Change]) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().context("Cannot parse ted.toml")?;
    for change in changes {
        // Deleting a saved filter row is a narrow, local draft edit. Other
        // arrays keep their existing edit semantics.
        if change.value.is_null()
            && change.path.len() == 3
            && change.path[0] == "jira"
            && change.path[1] == "filters"
            && let Ok(index) = change.path[2].parse::<usize>()
        {
            let jira = doc
                .get_mut("jira")
                .and_then(toml_edit::Item::as_table_mut)
                .context("No Jira filter table")?;
            let arr = jira
                .get_mut("filters")
                .and_then(toml_edit::Item::as_array_of_tables_mut)
                .context("No Jira filter array")?;
            if index >= arr.len() {
                anyhow::bail!("No such Jira filter");
            }
            arr.remove(index);
            if arr.is_empty() {
                jira.remove("filters");
            }
            continue;
        }
        set_in(doc.as_table_mut(), &change.path, &change.value)?;
    }
    let out = doc.to_string();
    validate_text(&out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = include_str!("../ted.example.toml");

    #[test]
    fn shared_project_root_form_field_is_optional_and_validated() {
        let path = vec!["agent".to_string(), "session_root".to_string()];
        assert!(fields(GOOD).unwrap().iter().any(|f| f.path == path));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repos");
        std::fs::create_dir_all(&root).unwrap();
        let text = apply(
            GOOD,
            &[Change {
                path: path.clone(),
                value: serde_json::json!(root),
            }],
        )
        .unwrap();
        assert_eq!(TedConfig::parse(&text).unwrap().agent.session_root, root);
        assert!(
            apply(
                GOOD,
                &[Change {
                    path: path.clone(),
                    value: serde_json::json!("relative/path"),
                }]
            )
            .is_err()
        );
        let text = apply(
            &text,
            &[Change {
                path,
                value: serde_json::Value::Null,
            }],
        )
        .unwrap();
        assert!(
            TedConfig::parse(&text)
                .unwrap()
                .agent
                .session_root
                .as_os_str()
                .is_empty()
        );
    }

    #[test]
    fn deploy_commit_source_group_applies_dependencies_atomically() {
        // Edit through the same TOML API, independent of Git checkout line endings.
        let text = apply(
            GOOD,
            &[Change {
                path: vec!["deploy".into(), "enabled".into()],
                value: serde_json::json!(true),
            }],
        )
        .unwrap();
        assert!(TedConfig::parse(&text).unwrap().deploy.enabled);
        let key = |field: &str, value: &str| Change {
            path: vec!["deploy".into(), field.into()],
            value: serde_json::json!(value),
        };
        assert!(
            apply(
                &text,
                &[
                    key("commit_source", "jenkins_tag"),
                    key("build_url_field", "")
                ]
            )
            .is_err()
        );
        let automatic = apply(&text, &[key("commit_source", "jenkins_tag")]).unwrap();
        assert!(
            TedConfig::parse(&automatic)
                .unwrap()
                .deploy
                .jenkins_base_url
                .is_empty()
        );
        let output = apply(
            &text,
            &[
                key("commit_source", "jenkins_tag"),
                key("build_url_field", "customfield_20001"),
                key("jenkins_base_url", "https://jenkins.example.invalid"),
            ],
        )
        .unwrap();
        let config = TedConfig::parse(&output).unwrap();
        assert_eq!(
            config.deploy.commit_source,
            crate::deploy::CommitSource::JenkinsTag
        );
        assert_eq!(config.deploy.build_url_field, "customfield_20001");
        assert_eq!(
            config.deploy.jenkins_base_url,
            "https://jenkins.example.invalid"
        );
        assert!(output.contains("# optional legacy override"));
    }

    #[test]
    fn named_filter_draft_add_edit_disable_remove_and_validate() {
        let path = |entry: &str| vec!["jira".to_string(), "filters".to_string(), entry.to_owned()];
        let raw = r#"id = "test"
label = "Testteki işlerim"
enabled = true
jql = 'assignee = currentUser() AND issuetype = "Development Task"'
parent_jql = 'issuetype = Story AND status = "Test" AND (assignee != currentUser() OR assignee IS EMPTY)'"#;
        let text = apply(
            GOOD,
            &[Change {
                path: path("+"),
                value: serde_json::json!({"$table":raw}),
            }],
        )
        .unwrap();
        let cfg = TedConfig::parse(&text).unwrap();
        assert_eq!(cfg.jira.filters.len(), 1);
        assert_eq!(cfg.jira.jql, TedConfig::parse(GOOD).unwrap().jira.jql);
        assert_eq!(
            crate::issues::filters(&cfg.jira),
            serde_json::json!({"filters":[{"id":"test","label":"Testteki işlerim"}]})
        );
        assert!(
            apply(
                &text,
                &[Change {
                    path: path("+"),
                    value: serde_json::json!({"$table":raw})
                }]
            )
            .is_err()
        );
        let field = |name: &str| [path("0"), vec![name.to_owned()]].concat();
        for invalid in [
            "status = Test) OR (project = DEMO",
            "status = Test ORDER BY updated",
            "status = 'unterminated",
        ] {
            assert!(
                apply(
                    &text,
                    &[Change {
                        path: field("parent_jql"),
                        value: serde_json::json!(invalid)
                    }]
                )
                .is_err()
            );
        }
        let text = apply(
            &text,
            &[Change {
                path: field("enabled"),
                value: serde_json::json!(false),
            }],
        )
        .unwrap();
        assert_eq!(
            crate::issues::filters(&TedConfig::parse(&text).unwrap().jira),
            serde_json::json!({"filters":[]})
        );
        assert!(
            apply(
                &text,
                &[Change {
                    path: path("9"),
                    value: serde_json::Value::Null
                }]
            )
            .is_err()
        );
        let text = apply(
            &text,
            &[Change {
                path: path("0"),
                value: serde_json::Value::Null,
            }],
        )
        .unwrap();
        assert!(TedConfig::parse(&text).unwrap().jira.filters.is_empty());
    }

    #[test]
    fn example_is_valid_and_sections_found() {
        validate_text(GOOD).unwrap();
        let s = sections(GOOD);
        assert!(s.contains(&"radar".to_string()));
        assert!(s.contains(&"workflows".to_string()));
    }

    /// The guide is built into the same JS asset as the settings editor. Keep
    /// every example parseable and the documented field paths synchronized.
    #[test]
    fn settings_guide_examples_validate_and_cover_config() {
        use std::collections::{BTreeMap, BTreeSet};
        // The compiler checks the catalog's shape; these checks check its actual
        // TOML examples and keys against Rust's parser and checked-in template.
        // Git's Windows checkout may use CRLF. Parse syntax, not the
        // checkout's line ending convention. Exercise CRLF even on macOS.
        let guide = include_str!("../ui/src/config-guide.ts")
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .replace("\r\n", "\n");
        let header = regex::Regex::new(r#"(?m)^    id: "([a-z_]+)", title:"#).unwrap();
        let field_key =
            regex::Regex::new(r#"(?m)(?:^\s*|\{\s*)(?:"([a-z_.]+)"|([a-z_]+)):\s*"#).unwrap();
        let example = regex::Regex::new(r"example: `([^`]+)`").unwrap();
        let starts: Vec<_> = header.captures_iter(&guide).collect();
        let mut documented = BTreeMap::<String, BTreeSet<String>>::new();
        const MINIMAL: &str = "version = 1\n[radar]\nexecutable = \"radar\"\n[workflows]\ndirectory = \"workflows\"\n";
        for (index, start) in starts.iter().enumerate() {
            let id = &start[1];
            let block = &guide[start.get(0).unwrap().start()
                ..starts
                    .get(index + 1)
                    .map_or(guide.len(), |next| next.get(0).unwrap().start())];
            let fields = block
                .split_once("fields: {")
                .unwrap()
                .1
                .split_once("},\n    example:")
                .unwrap()
                .0;
            let keys: BTreeSet<String> = field_key
                .captures_iter(fields)
                .map(|c| c.get(1).or_else(|| c.get(2)).unwrap().as_str().to_owned())
                .collect();
            assert!(!keys.is_empty(), "missing fields for {id}");
            assert!(
                documented.insert(id.to_owned(), keys).is_none(),
                "duplicate section {id}"
            );
            let raw = &example
                .captures(block)
                .expect("each section has a TOML example")[1];
            // Our examples use template literals with only newline and backslash escapes.
            let mut chars = raw.chars();
            let mut decoded = String::new();
            while let Some(c) = chars.next() {
                decoded.push(if c != '\\' {
                    c
                } else {
                    match chars.next() {
                        Some('n') => '\n',
                        Some('\\') => '\\',
                        other => panic!("unexpected example escape {other:?}"),
                    }
                });
            }
            // Overlay the fragment at the table level rather than appending duplicate
            // required [radar]/[workflows] sections. No production config/services used.
            let mut base: toml::Table = toml::from_str(MINIMAL).unwrap();
            base.extend(
                toml::from_str::<toml::Table>(&decoded)
                    .unwrap_or_else(|e| panic!("invalid TOML guide example [{id}]: {e}")),
            );
            validate_text(&toml::to_string(&base).unwrap())
                .unwrap_or_else(|e| panic!("invalid TED guide example [{id}]: {e}"));
        }
        let schema_source = include_str!("config.rs").replace("\r\n", "\n");
        let schema = schema_source
            .split_once("pub struct TedConfig {")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        let schema_field = regex::Regex::new(r"(?m)^    pub ([a-z_]+):").unwrap();
        for cap in schema_field.captures_iter(schema) {
            let section = if &cap[1] == "version" {
                "genel"
            } else {
                &cap[1]
            };
            assert!(
                documented.contains_key(section),
                "undocumented config section {section}"
            );
        }
        // Check optional fields too, even if they do not appear in the example.
        // A compound field can be described as a group or via its individual children.
        for (source, structure, section, prefix) in [
            (include_str!("config.rs"), "RadarConfig", "radar", ""),
            (include_str!("config.rs"), "WorkflowConfig", "workflows", ""),
            (include_str!("config.rs"), "JiraListConfig", "jira", ""),
            (
                include_str!("confluence.rs"),
                "ConfluenceConfig",
                "confluence",
                "",
            ),
            (include_str!("config.rs"), "DaemonConfig", "daemon", ""),
            (include_str!("config.rs"), "UpdateConfig", "update", ""),
            (include_str!("config.rs"), "WorklogConfig", "worklog", ""),
            (
                include_str!("config.rs"),
                "MeetingConfig",
                "worklog",
                "meeting.",
            ),
            (include_str!("config.rs"), "TraceConfig", "trace", ""),
            (
                include_str!("config.rs"),
                "TraceEnvironment",
                "trace",
                "environments.",
            ),
            (
                include_str!("config.rs"),
                "TraceStream",
                "trace",
                "environments.streams.",
            ),
            (include_str!("deploy.rs"), "DeployConfig", "deploy", ""),
            (
                include_str!("deploy.rs"),
                "DeployEnvironment",
                "deploy",
                "environments.",
            ),
            (include_str!("jenkins.rs"), "JenkinsConfig", "jenkins", ""),
            (include_str!("prs.rs"), "PrConfig", "prs", ""),
            (include_str!("pr_gate.rs"), "PrGateConfig", "pr_gate", ""),
            (include_str!("epic_pr.rs"), "EpicPrConfig", "epic_pr", ""),
            (include_str!("epic_pr.rs"), "EpicAllow", "epic_pr", "allow."),
            (
                include_str!("epic_integration.rs"),
                "EpicIntegrationConfig",
                "epic_integration",
                "",
            ),
            (
                include_str!("epic_integration.rs"),
                "EpicIntegrationAllow",
                "epic_integration",
                "allow.",
            ),
            (
                include_str!("pr_policy.rs"),
                "RuleSpec",
                "pr_gate",
                "rules.",
            ),
            (
                include_str!("pr_policy.rs"),
                "Limits",
                "pr_gate",
                "rules.limits.",
            ),
            (
                include_str!("pr_policy.rs"),
                "CommentCondition",
                "pr_gate",
                "rules.comment.",
            ),
            (
                include_str!("analyzer.rs"),
                "AnalyzerConfig",
                "analyzer",
                "",
            ),
            (
                include_str!("analyzer.rs"),
                "AnalyzerQuery",
                "analyzer",
                "queries.",
            ),
            (
                include_str!("compare/mod.rs"),
                "CompareConfig",
                "compare",
                "",
            ),
            (
                include_str!("compare/mod.rs"),
                "Environment",
                "compare",
                "environments.",
            ),
            (
                include_str!("compare/mod.rs"),
                "Comparison",
                "compare",
                "comparisons.",
            ),
            (
                include_str!("compare/mod.rs"),
                "Service",
                "compare",
                "services.",
            ),
            (
                include_str!("releases.rs"),
                "ReleasesConfig",
                "releases",
                "",
            ),
            (include_str!("triage.rs"), "TriageConfig", "triage", ""),
            (include_str!("agent_run.rs"), "AgentConfig", "agent", ""),
            (include_str!("agent_run.rs"), "AiConfig", "agent", "ai."),
            (
                include_str!("agent_run.rs"),
                "AiModel",
                "agent",
                "ai.models.",
            ),
            (
                include_str!("release_notes.rs"),
                "ReleaseNotesConfig",
                "release_notes",
                "",
            ),
        ] {
            let source = source.replace("\r\n", "\n");
            let body = source
                .split_once(&format!("pub struct {structure} {{"))
                .unwrap()
                .1
                .split_once("\n}")
                .unwrap()
                .0;
            for cap in schema_field.captures_iter(body) {
                // serde rename: compare::Environment.git_ref becomes TOML `ref`.
                let field = if structure == "Environment" && &cap[1] == "git_ref" {
                    "ref"
                } else {
                    &cap[1]
                };
                let key = format!("{prefix}{field}");
                let fields = &documented[section];
                assert!(
                    fields.contains(&key)
                        || fields.iter().any(|doc| doc.starts_with(&format!("{key}."))),
                    "undocumented [{section}] {key}"
                );
            }
        }
        fn visit(value: &toml::Value, path: &str, keys: &BTreeSet<String>) {
            if !path.is_empty() && keys.contains(path) {
                return;
            }
            match value {
                toml::Value::Table(t) => {
                    for (k, v) in t {
                        let path = if path.is_empty() {
                            k.to_owned()
                        } else {
                            format!("{path}.{k}")
                        };
                        visit(v, &path, keys);
                    }
                }
                toml::Value::Array(a) if a.iter().all(toml::Value::is_table) => {
                    for v in a {
                        visit(v, path, keys);
                    }
                }
                _ => panic!("undocumented sample config field {path}"),
            }
        }
        let sample: toml::Table = toml::from_str(GOOD).unwrap();
        for (section, value) in sample {
            let (section, path) = if section == "version" {
                ("genel", "version")
            } else {
                (section.as_str(), "")
            };
            visit(&value, path, &documented[section]);
        }
        for (section, keys) in [
            (
                "deploy",
                &[
                    "commit_source",
                    "jenkins_base_url",
                    "jenkins_retry_seconds",
                    "environments.jenkins_target",
                ][..],
            ),
            ("jenkins", &["auto_poll", "auto_failure_log"][..]),
            (
                "prs",
                &["user_slug", "config_file_pattern", "key_pattern"][..],
            ),
            (
                "agent",
                &["command", "ai.base_url", "ai.models.token_env"][..],
            ),
            (
                "worklog",
                &["meeting.issue", "meeting.issue_type", "attributes"][..],
            ),
        ] {
            for key in keys {
                assert!(
                    documented[section].contains(*key),
                    "missing [{section}] {key}"
                );
            }
        }
    }

    #[test]
    fn missing_mirror_and_rule_can_be_added_without_overwriting_existing_values() {
        let minimal = "version = 1\n[radar]\nexecutable = \"radar\"\n[workflows]\ndirectory = \"workflows\"\n[confluence]\nallow_push = false # keep\n";
        let missing = fields(minimal).unwrap();
        let mirror = missing
            .iter()
            .find(|f| f.path == ["confluence", "mirror_dir"])
            .unwrap();
        assert!(mirror.default);
        assert_eq!(mirror.kind, "string");
        let text = apply(
            minimal,
            &[Change {
                path: vec!["confluence".into(), "mirror_dir".into()],
                value: serde_json::json!("C:/migrated mirror"),
            }],
        )
        .unwrap();
        assert!(text.contains("allow_push = false # keep"));
        assert_eq!(
            TedConfig::parse(&text).unwrap().confluence.mirror_dir,
            Some(PathBuf::from("C:/migrated mirror"))
        );
        assert!(
            !fields(&text)
                .unwrap()
                .iter()
                .find(|f| f.path == ["confluence", "mirror_dir"])
                .unwrap()
                .default
        );
        let append = |raw: &str| Change {
            path: vec!["pr_gate".into(), "rules".into(), "+".into()],
            value: serde_json::json!({"$table":raw}),
        };
        let text = apply(
            &text,
            &[append(
                "id = 'manual'\ntarget_pattern = '^release/'\ndecision = 'review'",
            )],
        )
        .unwrap();
        let text=apply(&text,&[append("id = 'small'\ntarget_pattern = '^epic/'\ndecision = 'auto_approve'\nlimits = { max_files = 3 }")]).unwrap();
        let cfg = TedConfig::parse(&text).unwrap();
        assert_eq!(cfg.pr_gate.rules.len(), 2);
        assert!(!cfg.pr_gate.enabled);
        assert_eq!(cfg.pr_gate.rules[0].id, "manual");
        assert_eq!(cfg.pr_gate.rules[1].id, "small");
        let values = fields(&text).unwrap();
        assert!(
            values
                .iter()
                .any(|f| f.path == ["pr_gate", "rules", "1", "limits"] && f.kind == "toml")
        );
        assert!(
            apply(
                &text,
                &[Change {
                    path: vec!["worklog".into(), "workdays".into()],
                    value: serde_json::json!({"$toml":"[1, 2]\nother = true"})
                }]
            )
            .is_err()
        );
        assert!(apply(&text, &[append("id = 'bad'")]).is_err());
    }

    #[test]
    fn form_fields_and_edits_keep_comments() {
        let f = fields("version = 1\n[radar]\nexecutable = \"radar\"\n[workflows]\ndirectory = \"workflows\"\n[jira]\njql = \"a\"  # my query\nlimit = 5\n").unwrap();
        let jql = f.iter().find(|x| x.path == ["jira", "jql"]).unwrap();
        assert_eq!(jql.comment, "my query");
        assert!(
            f.iter()
                .any(|x| x.path == ["jira", "sprint_field"] && x.default)
        );
        let out = apply(
            "version = 1\n[radar]\nexecutable = \"radar\"\n[workflows]\ndirectory = \"workflows\"\n[jira]\njql = \"a\"  # my query\nlimit = 5\n",
            &[
                Change { path: vec!["jira".into(), "limit".into()], value: serde_json::json!(7) },
                Change { path: vec!["jira".into(), "sprint_field".into()], value: serde_json::json!("") },
            ],
        )
        .unwrap();
        assert!(
            out.contains("# my query") && out.contains("limit = 7") && out.contains("sprint_field")
        );
        assert!(apply("version = 1\n[radar]\nexecutable = \"radar\"\n[workflows]\ndirectory = \"workflows\"\n", &[Change { path: vec!["jira".into(), "limit".into()], value: serde_json::json!("x") }]).is_err());
    }

    #[test]
    fn invalid_is_rejected_and_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ted.toml");
        std::fs::write(&path, GOOD).unwrap();
        assert!(save(&path, "version = 1\nbogus = true\n").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GOOD);
        assert!(!backup_dir(&path).exists());
    }

    #[test]
    fn save_backs_up_and_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ted.toml");
        std::fs::write(&path, GOOD).unwrap();
        let edited = format!("# my note\n{GOOD}");
        let backup = save(&path, &edited).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(backup).unwrap(), GOOD);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    }
}
