//! Pod logs screen backend: pod list, log tail and exception groups through radar's
//! read-only `oc pods`, `oc logs` and `oc exceptions`. TED keeps no cluster credentials.

use crate::radar_bridge::{RadarBridge, ReadRequest, check_read_command};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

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

/// Pods as `{name, phase, restarts, containers}` rows.
pub async fn list(bridge: &RadarBridge<'_>, namespace: &str) -> Result<Value> {
    let mut argv = vec!["oc".to_string(), "pods".into()];
    argv.extend(namespace_args(namespace)?);
    let data = run(bridge, argv).await?;
    Ok(json!({ "pods": rows(&data)? }))
}

pub fn rows(data: &Value) -> Result<Vec<Value>> {
    let mut pods: Vec<Value> = data["items"]
        .as_array()
        .context("Radar pod listesi geçersiz")?
        .iter()
        .map(|pod| {
            let restarts: u64 = pod["status"]["containerStatuses"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["restartCount"].as_u64())
                .sum();
            let name = pod["metadata"]["name"]
                .as_str()
                .filter(|n| valid_name(n))
                .context("Radar pod adı geçersiz")?;
            let mut containers = Vec::new();
            for field in ["containers", "initContainers", "ephemeralContainers"] {
                if let Some(items) = pod["spec"][field].as_array() {
                    for item in items {
                        let name = item["name"]
                            .as_str()
                            .filter(|n| valid_container(n))
                            .context("Radar container adı geçersiz")?;
                        if !containers.contains(&name) {
                            containers.push(name);
                        }
                    }
                }
            }
            Ok(json!({
                "name": name,
                "phase": pod["status"]["phase"].as_str().unwrap_or("Unknown"),
                "restarts": restarts,
                "containers": containers,
            }))
        })
        .collect::<Result<_>>()?;
    pods.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(pods)
}

pub async fn logs(
    bridge: &RadarBridge<'_>,
    pod: &str,
    namespace: &str,
    tail: u32,
    container: &str,
) -> Result<Value> {
    if !valid_name(pod) || !(1..=2000).contains(&tail) {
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
            {"metadata":{"name":"a"},"status":{"phase":"Pending"}}
        ]});
        let r = rows(&data).unwrap();
        assert_eq!(r[0]["name"], "a");
        assert_eq!(r[1]["restarts"], 3);
        assert_eq!(r[1]["containers"], json!(["app", "sidecar", "init"]));
        assert_eq!(r[0]["containers"], json!([]));
        assert!(rows(&json!({"status": "Failure"})).is_err());
    }
}
