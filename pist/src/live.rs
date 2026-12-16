//! Canlı sürümler: servis -> canlıda çalışan tag/branch.
//!
//! Dosya pist, radar ve ted arasında ortaktır; biri yazdığını diğerleri okur.
//! Yer: `LIVE_VERSIONS_FILE` ortam değişkeni, yoksa `~/.live-versions.toml`.
//!
//! ```toml
//! version = 1
//!
//! [services]
//! order = "origin/release/PROJ-1_2027"
//! shopping = "v1.4.2"
//! ```

use crate::config::{err, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

const HEADER: &str = "# Canlı sürümler: servis -> canlıda çalışan tag/branch.\n\
# pist, radar ve ted bu dosyayı ortak okur. Elle de düzenlenebilir.\n";

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default = "one")]
    version: u32,
    #[serde(default)]
    services: BTreeMap<String, String>,
}

fn one() -> u32 {
    1
}

pub fn path() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("LIVE_VERSIONS_FILE") {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .ok_or_else(|| err("ev klasörü bulunamadı"))?;
    Ok(PathBuf::from(home).join(".live-versions.toml"))
}

/// Dosya yoksa `None`; bozuksa üzerine yazılmasın diye hata döner.
pub fn load() -> io::Result<Option<BTreeMap<String, String>>> {
    let path = path()?;
    match fs::read_to_string(&path) {
        Ok(text) => {
            let file: File =
                toml::from_str(&text).map_err(|e| err(format!("{}: {e}", path.display())))?;
            if file.version != 1 {
                return Err(err(format!(
                    "{}: desteklenmeyen sürüm {}",
                    path.display(),
                    file.version
                )));
            }
            Ok(Some(file.services))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn save(services: &BTreeMap<String, String>) -> io::Result<()> {
    let file = File {
        version: 1,
        services: services.clone(),
    };
    let body = toml::to_string(&file).map_err(|e| err(e.to_string()))?;
    write_atomic(&path()?, format!("{HEADER}\n{body}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_shared_format() {
        let text = "version = 1\n[services]\norder = \"origin/release/X-1\"\n";
        let file: File = toml::from_str(text).unwrap();
        assert_eq!(file.services["order"], "origin/release/X-1");
        let again: File = toml::from_str(&toml::to_string(&file).unwrap()).unwrap();
        assert_eq!(again.services, file.services);
        assert!(toml::from_str::<File>("[services]\na = 1").is_err());
    }
}
