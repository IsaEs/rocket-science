//! Pod logs screen backend: pod list, log tail and exception groups through radar's
//! read-only `oc pods`, `oc logs` and `oc exceptions`. TED keeps no cluster credentials.

use crate::radar_bridge::{RadarBridge, ReadRequest, check_read_command};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        && !name.starts_with(['-', '.'])
}

fn namespace_args(namespace: &str) -> Result<Vec<String>> {
    if namespace.is_empty() {
        return Ok(Vec::new());
    }
    if !valid_name(namespace) {
        bail!("Invalid namespace");
    }
    Ok(vec!["-n".into(), namespace.into()])
}

async fn run(bridge: &RadarBridge<'_>, argv: Vec<String>) -> Result<Value> {
    let caps = bridge.capabilities().await?;
    check_read_command(&caps, &argv)?;
    bridge.read(ReadRequest::Raw { argv: &argv }).await
}

fn valid_container(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_pod_name(name: &str) -> bool {
    valid_name(name)
        && name
            .split('.')
            .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
}

/// Pods with regular and optional (init/ephemeral) container names, and explicit partial-list warnings.
pub async fn list(bridge: &RadarBridge<'_>, namespace: &str) -> Result<Value> {
    let mut argv = vec!["oc".to_string(), "pods".into()];
    argv.extend(namespace_args(namespace)?);
    let data = run(bridge, argv).await?;
    rows(&data)
}

fn container_names(items: &Value) -> Option<Vec<&str>> {
    let mut names = Vec::new();
    for item in items.as_array()? {
        let name = item["name"].as_str().filter(|n| valid_container(n))?;
        if names.contains(&name) {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

pub fn rows(data: &Value) -> Result<Value> {
    let items = data["items"]
        .as_array()
        .context("Radar pod listesi geçersiz")?;
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for pod in items {
        if let Some(name) = pod["metadata"]["name"].as_str()
            && !seen.insert(name)
        {
            duplicates.insert(name);
        }
    }

    let mut pods = Vec::new();
    let mut skipped = 0;
    let mut optional_skipped = 0;
    let mut restart_unknown = 0;
    for pod in items {
        let Some(name) = pod["metadata"]["name"]
            .as_str()
            .filter(|n| valid_pod_name(n) && !duplicates.contains(n))
        else {
            skipped += 1;
            continue;
        };
        // A malformed regular container list could make us wrongly guess a sole container.
        // Omit that entire pod instead of showing an untrustworthy selection.
        let Some(containers) =
            container_names(&pod["spec"]["containers"]).filter(|v| !v.is_empty())
        else {
            skipped += 1;
            continue;
        };
        let mut optional = Vec::new();
        for field in ["initContainers", "ephemeralContainers"] {
            let items = &pod["spec"][field];
            if items.is_null() {
                continue;
            }
            let Some(names) = container_names(items) else {
                optional_skipped += 1;
                continue;
            };
            for name in names {
                if containers.contains(&name) || optional.contains(&name) {
                    optional_skipped += 1;
                } else {
                    optional.push(name);
                }
            }
        }
        let statuses = &pod["status"]["containerStatuses"];
        let restarts = if statuses.is_null() {
            Some(0)
        } else {
            statuses.as_array().and_then(|rows| {
                rows.iter()
                    .try_fold(0u64, |acc, c| acc.checked_add(c["restartCount"].as_u64()?))
            })
        };
        if restarts.is_none() {
            restart_unknown += 1;
        }
        pods.push(json!({
            "name": name,
            "phase": pod["status"]["phase"].as_str().unwrap_or("Unknown"),
            "restarts": restarts,
            "containers": containers,
            "optional_containers": optional,
        }));
    }
    pods.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!(
            "{skipped} geçersiz veya çakışan pod kaydı atlandı."
        ));
    }
    if optional_skipped > 0 {
        warnings.push(format!(
            "{optional_skipped} geçersiz isteğe bağlı container kaydı atlandı."
        ));
    }
    if restart_unknown > 0 {
        warnings.push(format!(
            "{restart_unknown} pod için restart sayısı doğrulanamadı."
        ));
    }
    Ok(json!({"pods": pods, "complete":warnings.is_empty(), "warnings":warnings}))
}

pub async fn logs(
    bridge: &RadarBridge<'_>,
    pod: &str,
    namespace: &str,
    tail: u32,
    container: &str,
) -> Result<Value> {
    if !valid_pod_name(pod) || !(1..=2000).contains(&tail) {
        bail!("Invalid pod or tail");
    }
    let mut argv = vec!["oc".to_string(), "logs".into(), pod.into()];
    argv.extend(namespace_args(namespace)?);
    argv.extend(["--tail".to_string(), tail.to_string()]);
    if !container.is_empty() {
        if !valid_container(container) {
            bail!("Invalid container");
        }
        argv.extend(["--container".into(), container.into()]);
    }
    let data = run(bridge, argv).await?;
    let logs = data["logs"].as_str().context("Radar log yanıtı geçersiz")?;
    Ok(json!({ "pod": pod, "logs": logs }))
}

/// Exception groups of every pod whose name starts with one of `services`.
pub async fn exceptions(
    bridge: &RadarBridge<'_>,
    services: &[String],
    namespace: &str,
    tail: u32,
) -> Result<Value> {
    if services.is_empty() || services.len() > 10 || services.iter().any(|s| !valid_name(s)) {
        bail!("Invalid service list");
    }
    if !(1..=2000).contains(&tail) {
        bail!("Invalid tail");
    }
    let mut argv = vec!["oc".to_string(), "exceptions".into()];
    argv.extend(services.iter().cloned());
    argv.extend(namespace_args(namespace)?);
    argv.extend([
        "--tail".to_string(),
        tail.to_string(),
        "--top".into(),
        "30".into(),
    ]);
    run(bridge, argv).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_validated() {
        assert!(valid_name("orders-api-5d8f-x2"));
        assert!(!valid_name("../x"));
        assert!(!valid_name("Orders"));
        assert!(!valid_name(""));
        assert!(namespace_args("a b").is_err());
        assert!(namespace_args("").unwrap().is_empty());
        assert!(valid_container("main-api"));
        assert!(!valid_container("--tail"));
        assert!(!valid_container("a.b"));
        assert!(!valid_container("a-"));
    }

    #[test]
    fn rows_sum_restarts_and_sort() {
        let data = json!({"items":[
            {"metadata":{"name":"b"},"status":{"phase":"Running","containerStatuses":[{"restartCount":2},{"restartCount":1}]},"spec":{"containers":[{"name":"app"},{"name":"sidecar"}],"initContainers":[{"name":"init"}]}},
            {"metadata":{"name":"a"},"status":{"phase":"Pending"},"spec":{"containers":[{"name":"app"}]}}
        ]});
        let result = rows(&data).unwrap();
        let r = result["pods"].as_array().unwrap();
        assert_eq!(result["complete"], true);
        assert_eq!(r[0]["name"], "a");
        assert_eq!(r[1]["restarts"], 3);
        assert_eq!(r[1]["containers"], json!(["app", "sidecar"]));
        assert_eq!(r[1]["optional_containers"], json!(["init"]));
        assert_eq!(r[0]["containers"], json!(["app"]));
        assert!(rows(&json!({"status": "Failure"})).is_err());
    }

    #[test]
    fn malformed_rows_are_partial_and_never_offer_invalid_choices() {
        let data = json!({"items":[
            {"metadata":{"name":"valid"},"spec":{"containers":[{"name":"app"}],"initContainers":[{"name":"init"}],"ephemeralContainers":[{"name":"--tail"}]},"status":{"containerStatuses":[{"restartCount":u64::MAX},{"restartCount":1}]}},
            {"metadata":{"name":"bad..pod"},"spec":{"containers":[{"name":"app"}]}},
            {"metadata":{"name":"bad-container"},"spec":{"containers":[{"name":"app"},{"name":"--tail"}]}},
            {"metadata":{"name":"duplicate"},"spec":{"containers":[{"name":"app"}]}},
            {"metadata":{"name":"duplicate"},"spec":{"containers":[{"name":"app"}]}}
        ]});
        let result = rows(&data).unwrap();
        assert_eq!(result["complete"], false);
        assert_eq!(result["warnings"].as_array().unwrap().len(), 3);
        assert_eq!(result["pods"].as_array().unwrap().len(), 1);
        assert_eq!(result["pods"][0]["containers"], json!(["app"]));
        assert_eq!(result["pods"][0]["optional_containers"], json!(["init"]));
        assert!(result["pods"][0]["restarts"].is_null());
        assert!(result["warnings"].to_string().contains("4 geçersiz"));
        assert!(!result.to_string().contains("--tail"));
    }
}
