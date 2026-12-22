//! Local installation checks and explicitly requested, read-only connection checks.
use crate::config::TedConfig;
use crate::radar_bridge::{RadarBridge, ReadRequest, read_limited};
use serde::Serialize;
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::time::timeout;

#[derive(Debug, Serialize)]
pub(crate) struct LocalReport {
    tools: Vec<Tool>,
    ted_config: &'static str,
    workflows: &'static str,
    pist_config: &'static str,
    radar_config: &'static str,
    radar_services: Vec<Service>,
}

#[derive(Debug, Serialize)]
struct Tool {
    name: &'static str,
    version: Option<String>,
    status: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct Service {
    name: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    instance: Option<String>,
}

fn user_home() -> Option<PathBuf> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn pist_executable() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let installed_name = format!("pist{}", env::consts::EXE_SUFFIX);
    let packaged_name = format!(
        "pist-{}-{}{}",
        env::consts::OS,
        env::consts::ARCH,
        env::consts::EXE_SUFFIX
    );
    let adjacent = exe
        .parent()
        .into_iter()
        .flat_map(|dir| [dir.join(&installed_name), dir.join(&packaged_name)]);
    let path = env::var_os("PATH").unwrap_or_default();
    adjacent
        .chain(
            env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(&installed_name)),
        )
        .find(|path| path.is_file())
}

// An explicit relative path is relative to Radar's configured working directory.
// Bare names keep the application's existing PATH resolution.
fn radar_executable(config: &TedConfig, cwd: &Path) -> PathBuf {
    let exe = config.radar.resolved_executable();
    if exe.is_relative() && exe.components().count() > 1 {
        cwd.join(exe)
    } else {
        exe
    }
}

async fn command(
    path: &Path,
    args: &[&str],
    cwd: &Path,
    seconds: u64,
    limit: usize,
) -> Result<Vec<u8>, &'static str> {
    let mut child = crate::background_process::async_command(path)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "missing"
            } else {
                "unavailable"
            }
        })?;
    let stdout = child.stdout.take().ok_or("unavailable")?;
    let result = timeout(Duration::from_secs(seconds), async {
        tokio::try_join!(child.wait(), read_limited(stdout, limit))
    })
    .await;
    match result {
        Ok(Ok((status, output))) if status.success() => Ok(output),
        Ok(_) => Err("unavailable"),
        Err(_) => Err("timeout"),
    }
}

fn safe_version(name: &str, output: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(output).ok()?.trim();
    let value = line.strip_prefix(name)?.strip_prefix(' ')?;
    let version = value.split_whitespace().next()?;
    if !version.starts_with(|c: char| c.is_ascii_digit())
        || value.len() > 100
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+_ ()".contains(&c))
    {
        return None;
    }
    Some(value.to_owned())
}

async fn version(name: &'static str, path: Option<&Path>, cwd: &Path) -> Tool {
    let result = match path {
        Some(path) => command(path, &["--version"], cwd, 4, 1024)
            .await
            .and_then(|output| safe_version(name, &output).ok_or("unavailable")),
        None => Err("missing"),
    };
    match result {
        Ok(version) => Tool {
            name,
            version: Some(version),
            status: "ready",
        },
        Err(status) => Tool {
            name,
            version: None,
            status,
        },
    }
}

// Same identifier character set as Radar's setup wizard. Hand-edited values that
// resemble URLs, environment references, or multiline output are not shown.
fn instance_name(name: &str, row: &Value) -> Option<String> {
    if !matches!(name, "graylog" | "openshift") {
        return None;
    }
    row["instance"]
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
        .map(str::to_owned)
}

/// Never expose Radar's settings URLs, token source, credentials, or error text.
fn radar_settings(output: &[u8]) -> (&'static str, Vec<Service>) {
    let Ok(report) = serde_json::from_slice::<Value>(output) else {
        return ("unavailable", Vec::new());
    };
    match report["status"].as_str() {
        Some("missing_config") => ("missing", Vec::new()),
        Some("ok") => {
            let Some(rows) = report["services"].as_array() else {
                return ("unavailable", Vec::new());
            };
            let services = rows
                .iter()
                .filter_map(|row| {
                    let name = [
                        "jira",
                        "confluence",
                        "bitbucket",
                        "sonarqube",
                        "fortify",
                        "jenkins",
                        "openshift",
                        "graylog",
                    ]
                    .into_iter()
                    .find(|name| Some(*name) == row["service"].as_str())?;
                    let status = [
                        "ready",
                        "not_configured",
                        "missing_username",
                        "missing_token",
                        "invalid_url",
                        "invalid_selection",
                        "invalid_oauth",
                    ]
                    .into_iter()
                    .find(|status| Some(*status) == row["status"].as_str())
                    .unwrap_or("unavailable");
                    Some(Service {
                        name,
                        status,
                        instance: instance_name(name, row),
                    })
                })
                .collect();
            ("ready", services)
        }
        _ => ("unavailable", Vec::new()),
    }
}

pub(crate) async fn local(config: &TedConfig, config_path: &Path, cwd: &Path) -> LocalReport {
    let radar_path = radar_executable(config, cwd);
    let pist_path = pist_executable();
    let (radar, pist) = tokio::join!(
        version("radar", Some(&radar_path), cwd),
        version("pist", pist_path.as_deref(), cwd)
    );
    let (radar_config, radar_services) = if radar.status == "ready" {
        match command(
            &radar_path,
            &["--json", "--no-daemon", "doctor"],
            cwd,
            8,
            128 * 1024,
        )
        .await
        {
            Ok(output) => radar_settings(&output),
            Err(status) => (status, Vec::new()),
        }
    } else {
        ("not_checked", Vec::new())
    };
    let ted_config = match fs::read_to_string(config_path) {
        Ok(text)
            if TedConfig::parse(&text)
                .and_then(|config| config.validate())
                .is_ok() =>
        {
            "ready"
        }
        Ok(_) => "invalid",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unavailable",
    };
    let pist_config = env::var_os("PIST_HOME")
        .map(PathBuf::from)
        .or_else(|| user_home().map(|dir| dir.join(".pist")))
        .map(|dir| {
            if dir.join("pist.toml").is_file() {
                "present"
            } else {
                "missing"
            }
        })
        .unwrap_or("unavailable");
    let workflows = if config.workflows.directory.is_dir() {
        "present"
    } else {
        "missing"
    };
    LocalReport {
        tools: vec![
            Tool {
                name: "ted",
                version: Some(crate::selfupdate::version().into()),
                status: "ready",
            },
            radar,
            pist,
        ],
        ted_config,
        workflows,
        pist_config,
        radar_config,
        radar_services,
    }
}

async fn probe(bridge: &RadarBridge<'_>, name: &'static str, request: ReadRequest<'_>) -> Service {
    // Never return response content or stderr, even for failures.
    let status = if bridge.read(request).await.is_ok() {
        "reachable"
    } else {
        "unavailable"
    };
    Service {
        name,
        status,
        instance: None,
    }
}

/// Only the explicit POST calls this; the inspected data is discarded.
pub(crate) async fn connections(config: &TedConfig, cwd: &Path) -> Vec<Service> {
    let mut bounded = config.radar.clone();
    bounded.timeout_seconds = bounded.timeout_seconds.min(10);
    bounded.no_daemon = true;
    let bridge = RadarBridge::new(&bounded, cwd);
    let (jira, jenkins) = tokio::join!(
        probe(
            &bridge,
            "jira",
            ReadRequest::JiraSearch {
                jql: "assignee = currentUser()",
                fields: "key",
                limit: 1
            }
        ),
        async {
            if let Some(job) = config.jenkins.jobs.first() {
                probe(&bridge, "jenkins", ReadRequest::JenkinsJob { job }).await
            } else {
                Service {
                    name: "jenkins",
                    status: "not_configured",
                    instance: None,
                }
            }
        }
    );
    vec![jira, jenkins]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_must_match_the_tool_and_single_safe_line() {
        assert_eq!(
            safe_version("radar", b"radar 0.10.0 (v2026.12.21)\r\n").as_deref(),
            Some("0.10.0 (v2026.12.21)")
        );
        assert!(safe_version("radar", b"other 0.10.0").is_none());
        assert!(safe_version("radar", b"radar 0.10.0\nURL=https://secret").is_none());
    }

    #[test]
    fn radar_report_returns_only_known_service_and_state() {
        let (status, rows) = radar_settings(br#"{"status":"ok","active_profile":"PRIVATE","services":[{"service":"jira","status":"missing_token","url":"https://internal/","error":"PRIVATE"},{"service":"unexpected","status":"ready"}]}"#);
        assert_eq!(status, "ready");
        assert_eq!(
            serde_json::to_string(&rows).unwrap(),
            r#"[{"name":"jira","status":"missing_token"}]"#
        );
        assert_eq!(
            radar_settings(br#"{"status":"missing_config"}"#).0,
            "missing"
        );
        assert_eq!(radar_settings(b"{}").0, "unavailable");
    }
    #[test]
    fn radar_report_preserves_only_supported_instance_aliases() {
        let (_, rows) = radar_settings(br#"{"status":"ok","services":[
            {"service":"graylog","instance":"uat-eu.1","status":"missing_token","token":"not_exported","url":"https://not_exported.invalid", "error":"not_exported"},
            {"service":"graylog","instance":"prod","status":"ready"},
            {"service":"graylog","instance":"https://not_exported.invalid/","status":"invalid_url"},
            {"service":"openshift","instance":"ocp_01","status":"invalid_oauth","auth_mode":"password_oauth","password_ref":"ENV:not_exported","error":"not_exported"},
            {"service":"jira","instance":"not_exported","status":"ready"}
        ]}"#);
        let value = serde_json::to_value(rows).unwrap();
        assert_eq!(value[0]["instance"], "uat-eu.1");
        assert_eq!(value[0]["status"], "missing_token");
        assert_eq!(value[1]["instance"], "prod");
        assert!(value[2].get("instance").is_none());
        assert_eq!(value[3]["instance"], "ocp_01");
        assert_eq!(value[3]["status"], "invalid_oauth");
        assert!(value[4].get("instance").is_none());
        assert!(!value.to_string().contains("not_exported"));
    }
}
