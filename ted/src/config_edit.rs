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
/// value then comes from `ted.example.toml` and editing it adds the key.
#[derive(Debug, Serialize, PartialEq)]
pub struct Field {
    pub path: Vec<String>,
    /// Table the key lives in, e.g. `jira` or `trace.environments[0]`.
    pub section: String,
    pub key: String,
    /// string, int, float, bool or list (of strings).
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
            ("list", serde_json::json!(items?))
        }
        _ => return None,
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
    fn example_is_valid_and_sections_found() {
        validate_text(GOOD).unwrap();
        let s = sections(GOOD);
        assert!(s.contains(&"radar".to_string()));
        assert!(s.contains(&"workflows".to_string()));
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
