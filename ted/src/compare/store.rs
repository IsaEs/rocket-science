//! Local state of the compare screen: exclusions, write history and backups
//! (under `<state_dir>/compare`). Backups hold real config values and never
//! leave the machine.

use super::Status;
use anyhow::{Context, Result, bail};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

const HISTORY_LIMIT: usize = 500;

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum PatternKind {
    #[default]
    Glob,
    Regex,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Ignore {
    /// Hide every difference of matching keys.
    #[default]
    All,
    /// Hide only value changes (missing keys still show).
    Value,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Exclusion {
    #[serde(default)]
    pub id: String,
    pub pattern: String,
    #[serde(default)]
    pub kind: PatternKind,
    /// Service id or `*`.
    #[serde(default = "any")]
    pub service: String,
    /// Comparison id or `*`.
    #[serde(default = "any")]
    pub comparison: String,
    #[serde(default)]
    pub ignore: Ignore,
    #[serde(default)]
    pub note: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn any() -> String {
    "*".into()
}

fn yes() -> bool {
    true
}

pub struct CompiledExclusion {
    id: String,
    regex: Regex,
    kind: PatternKind,
    ignore: Ignore,
}

/// `**` any text, `*` any text without dots, `?` one character; case-insensitive.
pub fn glob_to_regex(glob: &str) -> Result<Regex> {
    let mut out = String::from("^");
    let mut chars = glob.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                out.push_str(".*");
            }
            '*' => out.push_str("[^.]*"),
            '?' => out.push('.'),
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out.push('$');
    RegexBuilder::new(&out)
        .case_insensitive(true)
        .build()
        .context("Geçersiz desen")
}

pub(crate) fn compile_one(e: &Exclusion) -> Result<Regex> {
    match e.kind {
        PatternKind::Glob => glob_to_regex(&e.pattern),
        PatternKind::Regex => RegexBuilder::new(&e.pattern)
            .case_insensitive(true)
            .size_limit(1 << 20)
            .build()
            .context("Geçersiz regex"),
    }
}

pub fn compile(
    exclusions: &[Exclusion],
    service: &str,
    comparison: &str,
) -> Vec<CompiledExclusion> {
    exclusions
        .iter()
        .filter(|e| e.enabled && !e.pattern.is_empty())
        .filter(|e| e.service == "*" || e.service.is_empty() || e.service == service)
        .filter(|e| e.comparison == "*" || e.comparison.is_empty() || e.comparison == comparison)
        .filter_map(|e| {
            compile_one(e).ok().map(|regex| CompiledExclusion {
                id: e.id.clone(),
                regex,
                kind: e.kind,
                ignore: e.ignore,
            })
        })
        .collect()
}

pub fn match_exclusion(
    compiled: &[CompiledExclusion],
    key: &str,
    status: Status,
    left: Option<&str>,
    right: Option<&str>,
) -> Option<String> {
    compiled
        .iter()
        .find(|e| {
            if e.ignore == Ignore::Value && status != Status::Changed {
                return false;
            }
            if e.regex.is_match(key) {
                return true;
            }
            e.kind == PatternKind::Regex
                && [left, right]
                    .into_iter()
                    .flatten()
                    .any(|v| e.regex.is_match(&format!("{key}: {v}")))
        })
        .map(|e| e.id.clone())
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct KeyResult {
    pub key: String,
    pub action: super::format::Action,
    pub edited: bool,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct HistoryEntry {
    pub id: String,
    pub at: String,
    pub service: String,
    pub comparison: String,
    pub from: String,
    pub to: String,
    pub file: PathBuf,
    pub keys: Vec<KeyResult>,
    /// The file did not exist before the write.
    pub created: bool,
    pub backup: Option<PathBuf>,
    pub written_hash: String,
    #[serde(default)]
    pub undone: bool,
}

pub struct Store {
    dir: PathBuf,
    lock: Mutex<()>,
}

/// FNV-1a; stable across builds, enough to notice later edits of a file.
pub fn content_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("{} oluşturulamadı", dir.display()))?;
    }
    let tmp = path.with_extension("ted-tmp");
    std::fs::write(&tmp, text).with_context(|| format!("{} yazılamadı", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("{} yazılamadı", path.display()))
}

impl Store {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            dir: state_dir.join("compare"),
            lock: Mutex::new(()),
        }
    }

    fn read_json<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> Result<T> {
        match std::fs::read_to_string(self.dir.join(name)) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("{name} bozuk")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(e).with_context(|| format!("{name} okunamadı")),
        }
    }

    fn write_json<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        write_atomic(&self.dir.join(name), &serde_json::to_string_pretty(value)?)
    }

    pub fn exclusions(&self) -> Result<Vec<Exclusion>> {
        self.read_json("exclusions.json")
    }

    pub fn save_exclusions(&self, mut list: Vec<Exclusion>) -> Result<Vec<Exclusion>> {
        let _guard = self.lock.lock().unwrap();
        for (i, e) in list.iter_mut().enumerate() {
            if e.pattern.trim().is_empty() || e.pattern.len() > 500 {
                bail!("İstisna deseni boş olamaz (en fazla 500 karakter)");
            }
            compile_one(e).with_context(|| format!("İstisna {}: {}", i + 1, e.pattern))?;
            if e.id.is_empty() {
                e.id = format!("ex-{}-{i}", chrono::Local::now().format("%Y%m%d%H%M%S%3f"));
            }
        }
        self.write_json("exclusions.json", &list)?;
        Ok(list)
    }

    pub fn history(&self) -> Result<Vec<HistoryEntry>> {
        self.read_json("history.json")
    }

    /// Writes `text` to `file` after backing up its current content, and records it.
    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &self,
        backup: bool,
        file: &Path,
        text: &str,
        service: &str,
        comparison: &str,
        from: &str,
        to: &str,
        keys: Vec<KeyResult>,
    ) -> Result<HistoryEntry> {
        let _guard = self.lock.lock().unwrap();
        let now = chrono::Local::now();
        // Two writes in the same millisecond (e.g. saving both sides) must not share an id:
        // the id names the backup file and picks the entry to undo.
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = format!(
            "{}-{:04x}{:03x}",
            now.format("%Y%m%d-%H%M%S%3f"),
            std::process::id() & 0xffff,
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xfff
        );
        let previous = match std::fs::read_to_string(file) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("{} okunamadı", file.display())),
        };
        let backup_path = match (&previous, backup) {
            (Some(old), true) => {
                let path = self.dir.join("backups").join(format!("{id}.bak"));
                write_atomic(&path, old)?;
                // Never touch the target unless the backup reads back intact.
                let copy = std::fs::read_to_string(&path).context("Yedek doğrulanamadı")?;
                if content_hash(&copy) != content_hash(old) {
                    bail!("Yedek doğrulanamadı: {}", path.display());
                }
                Some(path)
            }
            _ => None,
        };
        write_atomic(file, text)?;
        let entry = HistoryEntry {
            id,
            at: now.to_rfc3339(),
            service: service.into(),
            comparison: comparison.into(),
            from: from.into(),
            to: to.into(),
            file: file.to_path_buf(),
            keys,
            created: previous.is_none(),
            backup: backup_path,
            written_hash: content_hash(text),
            undone: false,
        };
        let mut history: Vec<HistoryEntry> = self.read_json("history.json")?;
        history.insert(0, entry.clone());
        history.truncate(HISTORY_LIMIT);
        self.write_json("history.json", &history)?;
        Ok(entry)
    }

    /// Restores the file from the entry's backup if nobody changed it since.
    pub fn undo(&self, id: &str) -> Result<HistoryEntry> {
        let _guard = self.lock.lock().unwrap();
        let mut history: Vec<HistoryEntry> = self.read_json("history.json")?;
        let entry = history
            .iter_mut()
            .find(|e| e.id == id)
            .context("Kayıt bulunamadı")?;
        if entry.undone {
            bail!("Bu işlem zaten geri alındı");
        }
        let current = std::fs::read_to_string(&entry.file).unwrap_or_default();
        if content_hash(&current) != entry.written_hash {
            let file = entry.file.clone();
            let at = entry.at.clone();
            let id = entry.id.clone();
            // Writes to the same file must be undone newest first.
            let later = history
                .iter()
                .filter(|e| e.file == file && !e.undone && e.id != id && e.at > at)
                .max_by(|a, b| a.at.cmp(&b.at));
            match later {
                Some(l) => bail!(
                    "Bu dosyada daha yeni bir işlem var ({}); önce onu geri alın",
                    l.at.get(..19).unwrap_or(&l.at).replace('T', " ")
                ),
                None => bail!("Dosya ted dışında değişmiş; geri alma güvenli değil"),
            }
        }
        if entry.created {
            std::fs::remove_file(&entry.file).context("Oluşturulan dosya silinemedi")?;
        } else {
            let backup = entry.backup.as_ref().context("Bu işlem için yedek yok")?;
            let old = std::fs::read_to_string(backup).context("Yedek okunamadı")?;
            write_atomic(&entry.file, &old)?;
        }
        entry.undone = true;
        let done = entry.clone();
        self.write_json("history.json", &history)?;
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_and_regex_exclusions() {
        let list = vec![
            Exclusion {
                id: "a".into(),
                pattern: "image.*".into(),
                kind: PatternKind::Glob,
                service: "*".into(),
                comparison: "*".into(),
                ignore: Ignore::All,
                note: String::new(),
                enabled: true,
            },
            Exclusion {
                id: "b".into(),
                pattern: "**.version".into(),
                kind: PatternKind::Glob,
                service: "svc".into(),
                comparison: "*".into(),
                ignore: Ignore::Value,
                note: String::new(),
                enabled: true,
            },
            Exclusion {
                id: "c".into(),
                pattern: "url: .*localhost".into(),
                kind: PatternKind::Regex,
                service: "*".into(),
                comparison: "x".into(),
                ignore: Ignore::All,
                note: String::new(),
                enabled: true,
            },
        ];
        let c = compile(&list, "svc", "x");
        assert_eq!(
            match_exclusion(&c, "image.tag", Status::Changed, None, None).as_deref(),
            Some("a")
        );
        assert_eq!(
            match_exclusion(&c, "image.a.b", Status::Changed, None, None),
            None
        );
        assert_eq!(
            match_exclusion(&c, "app.lib.version", Status::Changed, None, None).as_deref(),
            Some("b")
        );
        assert_eq!(
            match_exclusion(&c, "app.lib.version", Status::Added, None, None),
            None,
            "value-only"
        );
        assert_eq!(
            match_exclusion(
                &c,
                "db.url",
                Status::Changed,
                Some("http://localhost"),
                None
            )
            .as_deref(),
            Some("c")
        );
        assert!(compile(&list, "other", "y").len() == 1);
    }

    #[test]
    fn write_backup_and_undo_refuses_after_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("app.yml");
        std::fs::write(&file, "a: 1\n").unwrap();
        let e = store
            .write(true, &file, "a: 2\n", "s", "c", "l", "r", vec![])
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a: 2\n");
        store.undo(&e.id).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a: 1\n");
        assert!(store.undo(&e.id).is_err());

        let e = store
            .write(true, &file, "a: 3\n", "s", "c", "l", "r", vec![])
            .unwrap();
        std::fs::write(&file, "a: 4\n").unwrap();
        assert!(store.undo(&e.id).is_err(), "changed since");

        let new = dir.path().join("new.yml");
        let e = store
            .write(true, &new, "b: 1\n", "s", "c", "l", "r", vec![])
            .unwrap();
        store.undo(&e.id).unwrap();
        assert!(!new.exists());
        assert_eq!(store.history().unwrap().len(), 3);
    }
}
