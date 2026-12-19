//! Pod logs screen backend: pod list, log tail and exception groups through radar's
//! read-only `oc pods`, `oc logs` and `oc exceptions`. TED keeps no cluster credentials.

use crate::radar_bridge::{RadarBridge, ReadRequest, check_read_command};
use anyhow::{Result, bail};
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

/// Pods as `{name, phase, restarts}` rows.
pub async fn list(bridge: &RadarBridge<'_>, namespace: &str) -> Result<Value> {
    let mut argv = vec!["oc".to_string(), "pods".into()];
    argv.extend(namespace_args(namespace)?);
    let data = run(bridge, argv).await?;
    Ok(json!({ "pods": rows(&data) }))
}

pub fn rows(data: &Value) -> Vec<Value> {
    let mut pods: Vec<Value> = data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pod| {
            let restarts: u64 = pod["status"]["containerStatuses"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["restartCount"].as_u64())
                .sum();
            json!({
                "name": pod["metadata"]["name"],
                "phase": pod["status"]["phase"],
                "restarts": restarts,
            })
        })
        .collect();
    pods.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    pods
}

pub async fn logs(
    bridge: &RadarBridge<'_>,
    pod: &str,
    namespace: &str,
    tail: u32,
) -> Result<Value> {
    if !valid_name(pod) || !(1..=2000).contains(&tail) {
        bail!("Invalid pod or tail");
    }
    let mut argv = vec!["oc".to_string(), "logs".into(), pod.into()];
    argv.extend(namespace_args(namespace)?);
    argv.extend(["--tail".to_string(), tail.to_string()]);
    let data = run(bridge, argv).await?;
    Ok(json!({ "pod": pod, "logs": data["logs"] }))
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
    }

    #[test]
    fn rows_sum_restarts_and_sort() {
        let data = json!({"items":[
            {"metadata":{"name":"b"},"status":{"phase":"Running","containerStatuses":[{"restartCount":2},{"restartCount":1}]}},
            {"metadata":{"name":"a"},"status":{"phase":"Pending"}}
        ]});
        let r = rows(&data);
        assert_eq!(r[0]["name"], "a");
        assert_eq!(r[1]["restarts"], 3);
    }
}
