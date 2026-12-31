//! Local installation checks and explicitly requested, read-only connection checks.
use crate::config::TedConfig;
use crate::radar_bridge::{RadarBridge, ReadRequest, read_limited};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::time::timeout;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_RADAR_ROWS: usize = 128;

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
        || numeric_version(value).is_none()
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
fn instance_name(name: &str, label: Option<&str>) -> Option<String> {
    if !matches!(name, "graylog" | "openshift") {
        return None;
    }
    label
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
        .map(str::to_owned)
}

// Deserialize only required decision fields. Serde rejects duplicate known
// keys; arbitrary profile, URL, error and credential data are never stored.
#[derive(Deserialize)]
struct RadarDoctor {
    status: String,
    services: Option<Vec<RadarDoctorRow>>,
}
#[derive(Deserialize)]
struct RadarDoctorRow {
    service: String,
    status: String,
    instance: Option<String>,
}

/// Never expose Radar's settings URLs, token source, credentials, or error text.
fn radar_settings(output: &[u8]) -> (&'static str, Vec<Service>) {
    let Ok(report) = serde_json::from_slice::<RadarDoctor>(output) else {
        return ("unavailable", Vec::new());
    };
    match report.status.as_str() {
        "missing_config" => ("missing", Vec::new()),
        "ok" => {
            let Some(rows) = report.services else {
                return ("unavailable", Vec::new());
            };
            if rows.len() > MAX_RADAR_ROWS {
                return ("unavailable", Vec::new());
            }
            let mut services = Vec::new();
            let mut seen = BTreeSet::new();
            for row in rows {
                let Some(name) = [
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
                .find(|name| *name == row.service) else {
                    // Ignore unsupported service families (e.g. database
                    // diagnostics retain their own Radar CLI contract).
                    continue;
                };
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
                .find(|status| *status == row.status)
                .unwrap_or("unavailable");
                let instance = instance_name(name, row.instance.as_deref());
                // Distinguish configured instance rows internally, even when
                // their label is unsafe to display. Preserve the existing
                // desktop status without that label. Singleton services
                // ignore any supplied instance identity.
                let multiple = matches!(name, "graylog" | "openshift");
                let identity = if multiple { row.instance } else { None };
                // A legacy endpoint and the default selection diagnostic
                // may legitimately both occur without an instance label.
                let default_selection =
                    multiple && status == "invalid_selection" && identity.is_none();
                if !seen.insert((name, identity, default_selection)) {
                    return ("unavailable", Vec::new());
                }
                services.push(Service {
                    name,
                    status,
                    instance,
                });
            }
            ("ready", services)
        }
        _ => ("unavailable", Vec::new()),
    }
}

/// Read only one configured regular file with a bounded handle. No default
/// file creation, path/error disclosure or fresh executor selection in daemon/MCP.
fn read_config(path: &Path) -> Result<TedConfig, &'static str> {
    fn io_status(e: std::io::Error) -> &'static str {
        if e.kind() == std::io::ErrorKind::NotFound {
            "missing"
        } else {
            "unavailable"
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name().ok_or("unavailable")?;
    let dir = Dir::open_ambient_dir(parent, ambient_authority()).map_err(io_status)?;
    let meta = dir.symlink_metadata(name).map_err(io_status)?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Err("unavailable");
    }
    let file = dir
        .open_with(
            name,
            OpenOptions::new().read(true).follow(FollowSymlinks::No),
        )
        .map_err(io_status)?;
    let meta = file.metadata().map_err(io_status)?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Err("unavailable");
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io_status)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err("unavailable");
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid")?;
    TedConfig::parse(text)
        .and_then(|config| {
            config.validate()?;
            Ok(config)
        })
        .map_err(|_| "invalid")
}

async fn collect(
    config: Option<&TedConfig>,
    ted_config: &'static str,
    cwd: &Path,
    probe_pist: bool,
) -> LocalReport {
    let radar_path = config.map(|c| radar_executable(c, cwd));
    let pist_path = probe_pist.then(pist_executable).flatten();
    let (radar, pist) = tokio::join!(
        async {
            if let Some(path) = radar_path.as_deref() {
                version("radar", Some(path), cwd).await
            } else {
                Tool {
                    name: "radar",
                    version: None,
                    status: "not_checked",
                }
            }
        },
        async {
            if probe_pist {
                version("pist", pist_path.as_deref(), cwd).await
            } else {
                Tool {
                    name: "pist",
                    version: None,
                    status: "not_checked",
                }
            }
        }
    );
    let (radar_config, radar_services) = if radar.status == "ready" {
        match command(
            radar_path.as_deref().expect("ready Radar path"),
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
    let pist_config = if probe_pist {
        env::var_os("PIST_HOME")
            .map(PathBuf::from)
            .or_else(|| user_home().map(|dir| dir.join(".pist")))
            .map(|dir| {
                if dir.join("pist.toml").is_file() {
                    "present"
                } else {
                    "missing"
                }
            })
            .unwrap_or("unavailable")
    } else {
        "not_checked"
    };
    let workflows = config
        .map(|config| {
            if config.workflows.directory.is_dir() {
                "present"
            } else {
                "missing"
            }
        })
        .unwrap_or("not_checked");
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

pub(crate) async fn local(config: &TedConfig, config_path: &Path, cwd: &Path) -> LocalReport {
    // Re-read current config only for validation. A running daemon or MCP
    // server never adopts a new executable or reports old workflow directory
    // evidence as current. These are exactly the config fields used by the
    // local diagnostic; other Radar settings are intentionally not consulted.
    // An invalid/stale runtime config suppresses *all* child probes.
    let result = read_config(config_path);
    match result {
        Ok(current)
            if current.radar.executable == config.radar.executable
                && current.workflows.directory == config.workflows.directory =>
        {
            collect(Some(config), "ready", cwd, true).await
        }
        Ok(_) => collect(None, "changed", cwd, false).await,
        Err(status) => collect(None, status, cwd, false).await,
    }
}

/// The desktop may show local configured instance labels, but a chosen name
/// can itself contain sensitive text. Agent surfaces receive only fixed
/// service/status counts and a strict numeric version projection.
#[derive(Debug, Serialize)]
pub struct LocalSummary {
    scope: &'static str,
    tools: Vec<Tool>,
    ted_config: &'static str,
    workflows: &'static str,
    pist_config: &'static str,
    radar_config: &'static str,
    radar_services: Vec<ServiceCount>,
    instance_labels_redacted: bool,
    version_details_redacted: bool,
    remote_checked: bool,
    write_authorized: bool,
}
#[derive(Debug, Serialize)]
struct ServiceCount {
    name: &'static str,
    status: &'static str,
    count: usize,
}

fn numeric_version(value: &str) -> Option<String> {
    // Only the numeric MAJOR.MINOR.PATCH portion is exposed. Custom tags,
    // prerelease/build strings and arbitrary executable output are omitted.
    let first = value.split_whitespace().next()?;
    let core = first.split(['-', '+']).next()?;
    let parts: Vec<_> = core.split('.').collect();
    if parts.len() != 3
        || !parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(core.into())
}

fn agent_version(value: &str) -> Option<String> {
    let core = numeric_version(value)?;
    // Current published package tags are date-based. Retain that useful
    // discriminator only when the entire suffix is a short numeric date tag.
    let mut words = value.split_whitespace();
    if words.next() != Some(core.as_str()) {
        return Some(core);
    }
    let Some(tag) = words
        .next()
        .and_then(|s| s.strip_prefix("(v"))
        .and_then(|s| s.strip_suffix(')'))
    else {
        return Some(core);
    };
    if words.next().is_some() {
        return Some(core);
    }
    let parts: Vec<_> = tag.split('.').collect();
    let date_ok = matches!(parts.len(), 3 | 4)
        && parts[0].len() == 4
        && parts[0]
            .parse::<u16>()
            .is_ok_and(|n| (2000..=2100).contains(&n))
        && parts[1].len() == 2
        && parts[1].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))
        && parts[2].len() == 2
        && parts[2].parse::<u8>().is_ok_and(|n| (1..=31).contains(&n))
        && parts
            .get(3)
            .is_none_or(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()))
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()));
    Some(if date_ok {
        format!("{core} (v{tag})")
    } else {
        core
    })
}

fn summarize(report: LocalReport) -> LocalSummary {
    let mut counts = BTreeMap::new();
    for service in report.radar_services {
        *counts
            .entry((service.name, service.status))
            .or_insert(0usize) += 1;
    }
    let tools = report
        .tools
        .into_iter()
        .map(|mut tool| {
            if let Some(version) = tool.version.take() {
                tool.version = agent_version(&version);
                if tool.version.is_none() {
                    tool.status = "unavailable";
                }
            }
            tool
        })
        .collect();
    LocalSummary {
        scope: "local_installation_only",
        tools,
        ted_config: report.ted_config,
        workflows: report.workflows,
        pist_config: report.pist_config,
        radar_config: report.radar_config,
        radar_services: counts
            .into_iter()
            .map(|((name, status), count)| ServiceCount {
                name,
                status,
                count,
            })
            .collect(),
        instance_labels_redacted: true,
        version_details_redacted: true,
        remote_checked: false,
        write_authorized: false,
    }
}

pub async fn summary_from_file(config_path: &Path, cwd: &Path) -> LocalSummary {
    let result = read_config(config_path);
    summarize(match result {
        Ok(config) => collect(Some(&config), "ready", cwd, true).await,
        // A freshly invoked CLI may still report the independently installed
        // Pist when TED config is invalid or missing; Radar is not checked.
        Err(status) => collect(None, status, cwd, true).await,
    })
}

pub(crate) async fn summary(config: &TedConfig, config_path: &Path, cwd: &Path) -> LocalSummary {
    summarize(local(config, config_path, cwd).await)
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

// The fixed Jira probe requests only one key, never returns issue content or raw
// stderr. An empty result is evidence only with the exact complete Radar envelope.
fn jira_probe_status(result: anyhow::Result<serde_json::Value>) -> &'static str {
    match result {
        Ok(data) => {
            let count = data["issues"].as_array().map(Vec::len);
            let total = data["total"].as_u64();
            if data["startAt"] != 0 || data["pages"] != 1 || !data["error"].is_null() {
                return "unavailable";
            }
            match (count, total) {
                (Some(0), Some(0)) if data["complete"] == true && data["returned"] == 0 => {
                    "reachable_empty"
                }
                (Some(1), Some(n))
                    if n > 0
                        && data["returned"] == 1
                        && data["issues"][0]["key"]
                            .as_str()
                            .is_some_and(|key| !key.is_empty()) =>
                {
                    "reachable"
                }
                _ => "unavailable",
            }
        }
        Err(error) => {
            // Only the leading, fixed CLI transport error prefix is recognized;
            // a status-like string inside an arbitrary response/body is not a
            // denial signal. No raw diagnostic leaves this boundary.
            let message = error.to_string();
            let first = message.lines().next().unwrap_or("");
            let denied = first
                .strip_prefix("Radar exited with ")
                .is_some_and(|tail| {
                    // std::process::ExitStatus produces an ASCII numeric status on
                    // supported OSes. Refuse any unrecognized formatting.
                    tail.split_once(": Error: Jira HTTP ")
                        .is_some_and(|(exit, http)| {
                            let numeric = exit
                                .strip_prefix("exit status: ")
                                .or_else(|| exit.strip_prefix("exit code: "));
                            numeric.is_some_and(|n| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            }) && (http.starts_with("401 Unauthorized:")
                                || http.starts_with("403 Forbidden:")
                                || http == "401 Unauthorized"
                                || http == "403 Forbidden")
                        })
                });
            if denied {
                "access_denied"
            } else {
                "unavailable"
            }
        }
    }
}

async fn probe_jira(bridge: &RadarBridge<'_>) -> Service {
    let result = bridge
        .read(ReadRequest::JiraSearch {
            jql: "assignee = currentUser()",
            fields: "key",
            limit: 1,
        })
        .await;
    Service {
        name: "jira",
        status: jira_probe_status(result),
        instance: None,
    }
}

/// User-triggered Jira-only onboarding probe; not used on opening Settings,
/// by the local doctor, or by background scheduling.
pub(crate) async fn jira_connection(config: &TedConfig, cwd: &Path) -> Service {
    let mut bounded = config.radar.clone();
    bounded.timeout_seconds = bounded.timeout_seconds.min(10);
    bounded.max_output_bytes = bounded.max_output_bytes.min(64 * 1024);
    bounded.no_daemon = true;
    probe_jira(&RadarBridge::new(&bounded, cwd)).await
}

/// Only the explicit POST calls this; the inspected data is discarded.
pub(crate) async fn connections(config: &TedConfig, cwd: &Path) -> Vec<Service> {
    let mut bounded = config.radar.clone();
    bounded.timeout_seconds = bounded.timeout_seconds.min(10);
    bounded.no_daemon = true;
    let bridge = RadarBridge::new(&bounded, cwd);
    let (jira, jenkins) = tokio::join!(jira_connection(config, cwd), async {
        if let Some(job) = config.jenkins.jobs.first() {
            probe(&bridge, "jenkins", ReadRequest::JenkinsJob { job }).await
        } else {
            Service {
                name: "jenkins",
                status: "not_configured",
                instance: None,
            }
        }
    });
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
        assert!(safe_version("radar", b"radar 123456 private").is_none());
        assert_eq!(
            agent_version("0.10.0 (v2026.12.29.2)").as_deref(),
            Some("0.10.0 (v2026.12.29.2)")
        );
        assert_eq!(
            agent_version("0.10.0 (vPRIVATE)").as_deref(),
            Some("0.10.0")
        );
        assert_eq!(
            agent_version("0.10.0 (v2026.99.99)").as_deref(),
            Some("0.10.0")
        );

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
