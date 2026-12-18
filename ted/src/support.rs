//! `ted support bundle`: one zip to hand to whoever debugs a problem.
//!
//! Holds the shared error logs of radar, ted and pist (see `errlog`), tool versions, basic
//! system facts and `ted.toml` with secrets masked. Nothing is sent anywhere; the zip is
//! written to disk and the caller decides who gets it.

use crate::{config::TedConfig, errlog, update};
use anyhow::{Context, Result};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use zip::{ZipWriter, write::SimpleFileOptions};

/// Default number of days of logs in a bundle.
pub const DEFAULT_DAYS: i64 = 3;

/// `~/.ted-tools/support/`, next to the shared log folder.
pub fn default_dir() -> Option<PathBuf> {
    Some(errlog::log_dir()?.parent()?.join("support"))
}

/// Builds the bundle and returns its path. `out` may be a file or a directory; without it the
/// zip goes to [`default_dir`]. `config_path` is included (masked) when it can be read.
pub fn bundle(
    out: Option<&Path>,
    days: i64,
    config_path: Option<&Path>,
    config: Option<&TedConfig>,
) -> Result<PathBuf> {
    let now = errlog::now_secs();
    let stamp = errlog::timestamp(now).replace([':', '-'], "");
    let name = format!("ted-support-{}.zip", stamp.trim_end_matches('Z'));
    let target = match out {
        Some(p) if p.extension().is_some_and(|e| e == "zip") => p.to_path_buf(),
        Some(dir) => dir.join(&name),
        None => default_dir()
            .context("No home directory; pass --out")?
            .join(&name),
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let file =
        fs::File::create(&target).with_context(|| format!("Cannot create {}", target.display()))?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default();

    zip.start_file("info.txt", options)?;
    zip.write_all(info(now, days, config).as_bytes())?;

    if let Some(path) = config_path
        && let Ok(text) = fs::read_to_string(path)
    {
        zip.start_file("config/ted.toml", options)?;
        zip.write_all(errlog::mask(&text).as_bytes())?;
    }

    if let Some(dir) = errlog::log_dir()
        && let Ok(entries) = fs::read_dir(&dir)
    {
        let today = now.div_euclid(86_400);
        let mut files: Vec<_> = entries.flatten().collect();
        files.sort_by_key(|e| e.file_name());
        for entry in files {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(day) = errlog::file_day(&file_name) else {
                continue;
            };
            if today - day >= days {
                continue;
            }
            // Written masked, but mask again in case an older version logged differently.
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            zip.start_file(format!("logs/{file_name}"), options)?;
            zip.write_all(errlog::mask(&text).as_bytes())?;
        }
    }
    zip.finish()?;
    Ok(target)
}

fn info(now: i64, days: i64, config: Option<&TedConfig>) -> String {
    let mut text = format!(
        "created: {}\nlog days: {days}\nos: {} {}\nted: {}\n",
        errlog::timestamp(now),
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::selfupdate::version(),
    );
    if let Some(config) = config
        && let Ok(targets) = update::targets(config)
    {
        for (tool, path) in targets.into_iter().filter(|(t, _)| *t != "ted") {
            text.push_str(&format!(
                "{tool}: {}\n",
                tool_version(&path).unwrap_or_else(|| "unknown".into())
            ));
        }
    }
    text.push_str(&format!(
        "log folder: {}\n",
        errlog::log_dir().map_or("-".into(), |d| d.display().to_string())
    ));
    text
}

fn tool_version(path: &Path) -> Option<String> {
    let mut command = Command::new(path);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_masks_config_and_writes_zip() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("ted.toml");
        fs::write(
            &cfg,
            "[radar]\ntoken = \"hunter2\"\nexecutable = \"radar\"\n",
        )
        .unwrap();
        let out = dir.path().join("b.zip");
        let path = bundle(Some(&out), 3, Some(&cfg), None).unwrap();
        let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("config/ted.toml").unwrap(), &mut text)
            .unwrap();
        assert!(!text.contains("hunter2") && text.contains("executable"));
        assert!(archive.by_name("info.txt").is_ok());
    }
}
