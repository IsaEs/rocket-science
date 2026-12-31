//! Configured, read-only Deploy and Jenkins operations. Never calls a trigger
//! or the daemon's notification/persistence cycle.
use crate::{config::TedConfig, deploy, jenkins, radar_bridge::RadarBridge};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub fn tools() -> Vec<Value> {
    let ro = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":true});
    let empty = json!({"type":"object","properties":{},"additionalProperties":false});
    vec![
        json!({"name":"ted_deploy_status","description":"Fresh status of configured deploy environments, including branch/head, deployed commit, pending commits, Jenkins build/tag evidence and errors. Never triggers, saves or notifies. Use sparingly; respect verification errors and stale timestamps.",
            "inputSchema":empty,"annotations":ro}),
        json!({"name":"ted_deploy_check","description":"Verify only one exact deployment-task key in the selected configured environment. Fresh Jira membership, branch/head, deployed commit and build/tag evidence; never triggers, saves or notifies.",
            "inputSchema":{"type":"object","properties":{"env":{"type":"string"},"key":{"type":"string"}},"required":["env","key"],"additionalProperties":false},"annotations":ro}),
        json!({"name":"ted_deploy_evidence_summary","description":"Read-only selected local recorded deployment evidence for exact env/issue/service/expected 40-hex SHA. Compares historical numbered Jenkins tag and resolved commit, optional exact cached watcher result, freshness and coverage. Tests/runtime health unknown; no remote calls, writes, raw URLs/logs or authorization.",
            "inputSchema":{"type":"object","properties":{
                "env":{"type":"string","maxLength":100},"key":{"type":"string","maxLength":80,"pattern":"^[A-Z][A-Z0-9]*-[1-9][0-9]*$"},
                "service":{"type":"string","maxLength":100},"expected_sha":{"type":"string","pattern":"^[0-9a-fA-F]{40}$"},
                "max_age_seconds":{"type":"integer","minimum":60,"maximum":deploy::summary::MAX_AGE_SECONDS,"default":deploy::summary::DEFAULT_MAX_AGE_SECONDS}
            },"required":["env","key","service","expected_sha"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}}),
        json!({"name":"ted_jenkins_status","description":"Fresh build status of exact-identity configured watched jobs and verified enabled direct folder children. Unverified or malformed entries do not grant further reads. Includes per-job verified_at and errors; never triggers, saves or notifies.",
            "inputSchema":empty,"annotations":ro}),
        json!({"name":"ted_jenkins_log","description":"Masked, bounded console tail of one numbered build of an exact-metadata-verified configured watched job (or verified direct enabled folder child). No arbitrary job/URL, no writes. Masking is best effort; logs may contain other sensitive data.",
            "inputSchema":{"type":"object","properties":{
                "job":{"type":"string"},
                "build":{"type":"integer","minimum":1},
                "lines":{"type":"integer","minimum":1,"maximum":jenkins::MAX_CONSOLE_LINES,"default":jenkins::DEFAULT_CONSOLE_LINES}
            },"required":["job","build"],"additionalProperties":false},"annotations":ro}),
    ]
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "ted_deploy_status"
            | "ted_deploy_check"
            | "ted_deploy_evidence_summary"
            | "ted_jenkins_status"
            | "ted_jenkins_log"
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeployCheck {
    env: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogRequest {
    job: String,
    build: u64,
    #[serde(default = "default_lines")]
    lines: u32,
}
fn default_lines() -> u32 {
    jenkins::DEFAULT_CONSOLE_LINES
}

pub async fn call(
    name: &str,
    args: Value,
    config: &TedConfig,
    cwd: &Path,
    state_dir: &Path,
) -> Result<Value> {
    if !args.is_object() {
        bail!("arguments must be an object");
    }
    if name == "ted_deploy_evidence_summary" {
        let request: deploy::summary::Request = serde_json::from_value(args)?;
        return Ok(serde_json::to_value(deploy::summary::read(
            config, state_dir, request,
        )?)?);
    }
    let bridge = RadarBridge::new(&config.radar, cwd);
    let result = match name {
        "ted_deploy_status" => {
            let _: Empty = serde_json::from_value(args)?;
            let previous = deploy::Store::new(state_dir).load()?;
            let state = deploy::read_status(&bridge, &config.deploy, &previous).await?;
            deploy::status_projection(config, &state, deploy::now())
        }
        "ted_deploy_check" => {
            let request: DeployCheck = serde_json::from_value(args)?;
            let previous = deploy::Store::new(state_dir).load()?;
            let state = deploy::read_task_status(
                &bridge,
                &config.deploy,
                &previous,
                &request.env,
                &request.key,
                deploy::now(),
            )
            .await?;
            deploy::status_projection(config, &state, deploy::now())
        }
        "ted_jenkins_status" => {
            let _: Empty = serde_json::from_value(args)?;
            let previous = jenkins::Store::new(state_dir).load();
            serde_json::to_value(jenkins::read_status(&bridge, &config.jenkins, &previous).await?)?
        }
        "ted_jenkins_log" => {
            let request: LogRequest = serde_json::from_value(args)?;
            serde_json::to_value(
                jenkins::console_tail(
                    &bridge,
                    &config.jenkins,
                    &request.job,
                    request.build,
                    request.lines,
                )
                .await?,
            )?
        }
        _ => bail!("Unknown TED monitoring tool"),
    };
    Ok(result)
}
