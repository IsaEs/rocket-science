//! `radar live`: canlıda çalışan sürümler (servis -> tag/branch).
//!
//! Dosya pist ve ted ile ortaktır; biri yazdığını diğerleri okur.
//! Yer: `LIVE_VERSIONS_FILE` ortam değişkeni, yoksa `~/.live-versions.toml`.
//!
//! ```toml
//! version = 1
//!
//! [services]
//! order = "origin/release/PROJ-1_2027"
//! shopping = "v1.4.2"
//! ```

use crate::tools::McpToolSpec;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const HEADER: &str = "# Canlı sürümler: servis -> canlıda çalışan tag/branch.\n\
# pist, radar ve ted bu dosyayı ortak okur. Elle de düzenlenebilir.\n";

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LiveFile {
    #[serde(default = "one")]
    version: u32,
    #[serde(default)]
    services: BTreeMap<String, String>,
}

fn one() -> u32 {
    1
}

pub fn path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LIVE_VERSIONS_FILE") {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .ok_or_else(|| anyhow!("ev klasörü bulunamadı"))?;
    Ok(PathBuf::from(home).join(".live-versions.toml"))
}

/// Dosya yoksa boş liste döner; bozuksa üzerine yazılmasın diye hata verir.
pub fn load_from(path: &Path) -> Result<BTreeMap<String, String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e).with_context(|| format!("{} okunamadı", path.display())),
    };
    let file: LiveFile =
        toml::from_str(&text).with_context(|| format!("{} ayrıştırılamadı", path.display()))?;
    if file.version != 1 {
        bail!("{}: desteklenmeyen sürüm {}", path.display(), file.version);
    }
    Ok(file.services)
}

fn save_to(path: &Path, services: BTreeMap<String, String>) -> Result<()> {
    let body = toml::to_string(&LiveFile {
        version: 1,
        services,
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, format!("{HEADER}\n{body}"))
        .with_context(|| format!("{} yazılamadı", temp.display()))?;
    std::fs::rename(&temp, path).with_context(|| format!("{} yazılamadı", path.display()))
}

fn check_service(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if ok {
        Ok(())
    } else {
        bail!("'{name}': servis adında yalnız harf, rakam, - _ . kullanılabilir")
    }
}

fn check_ref(value: &str) -> Result<()> {
    let ok = !value.is_empty()
        && !value.starts_with(['-', '/', '.'])
        && !value.contains("..")
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./".contains(c));
    if ok {
        Ok(())
    } else {
        bail!("'{value}': geçersiz tag/branch adı")
    }
}

pub fn list_at(path: &Path) -> Result<Value> {
    Ok(json!({ "path": path, "services": load_from(path)? }))
}

pub fn set_at(path: &Path, service: &str, reference: &str) -> Result<Value> {
    check_service(service)?;
    check_ref(reference)?;
    let mut services = load_from(path)?;
    services.insert(service.to_string(), reference.to_string());
    save_to(path, services)?;
    list_at(path)
}

pub fn unset_at(path: &Path, service: &str) -> Result<Value> {
    let mut services = load_from(path)?;
    if services.remove(service).is_none() {
        bail!("'{service}' canlı sürümler listesinde yok");
    }
    save_to(path, services)?;
    list_at(path)
}

pub fn render_text(report: &Value) -> String {
    let mut out = format!(
        "Canlı sürümler ({})\n",
        report["path"].as_str().unwrap_or("-")
    );
    match report["services"].as_object() {
        Some(services) if !services.is_empty() => {
            let width = services
                .keys()
                .map(|k| k.chars().count())
                .max()
                .unwrap_or(0);
            for (service, reference) in services {
                out.push_str(&format!(
                    "  {service:<width$}  {}\n",
                    reference.as_str().unwrap_or("-")
                ));
            }
        }
        _ => out.push_str("  (boş) `radar live set <servis> <tag/branch>` ile ekleyin\n"),
    }
    out
}

pub const TOOL_NAME: &str = "radar_live_versions";

pub fn live_tool_spec() -> McpToolSpec {
    McpToolSpec {
        effect: crate::tools::McpEffect::LocalRead,
        name: TOOL_NAME,
        description: "Canlıda çalışan sürümleri döner: servis adı -> tag/branch. pist ve ted ile ortak ~/.live-versions.toml dosyasından okunur (LIVE_VERSIONS_FILE ile değişir).",
        input_schema: json!({ "type": "object", "properties": {} }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_unset_and_list_round_trip() {
        let dir = std::env::temp_dir().join(format!("radar-live-{}", std::process::id()));
        let path = dir.join("live.toml");
        assert_eq!(list_at(&path).unwrap()["services"], json!({}));
        set_at(&path, "order", "origin/release/X-1").unwrap();
        set_at(&path, "shopping", "v1.2").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Canlı"));
        assert!(text.contains("order = \"origin/release/X-1\""));
        let report = unset_at(&path, "shopping").unwrap();
        assert_eq!(report["services"], json!({ "order": "origin/release/X-1" }));
        assert!(unset_at(&path, "shopping").is_err());
        assert!(set_at(&path, "../x", "v1").is_err());
        assert!(set_at(&path, "x", "--upload-pack=y").is_err());
        assert!(render_text(&report).contains("origin/release/X-1"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_unknown_versions_and_fields() {
        assert!(toml::from_str::<LiveFile>("[services]\na = 1").is_err());
        let dir = std::env::temp_dir().join(format!("radar-live-v-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("live.toml");
        std::fs::write(&path, "version = 2\n").unwrap();
        assert!(load_from(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
