pub mod bitbucket;
pub mod confluence;
pub mod database;
pub mod fortify;
pub mod graylog;
pub mod jenkins;
pub mod jira;
pub mod openshift;
pub mod sonarqube;
pub mod tempo;
pub mod worklog_contract;
pub mod worktime;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;

/// Capability metadata is mandatory at the registration site. New tools cannot
/// fall through a name-based classifier to "read". RemoteRead can use the normal
/// HTTP observation cache; a persisted payload handle is a stronger local effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum McpEffect {
    LocalRead,
    RemoteRead,
    ReadWithLocalStore,
    ExternalWrite,
}
impl McpEffect {
    pub fn access(self) -> &'static str {
        // Preserve the v1 read/write vocabulary for existing consumers, but
        // explicit persistent local storage must not masquerade as pure read.
        match self {
            Self::LocalRead | Self::RemoteRead => "read",
            Self::ReadWithLocalStore | Self::ExternalWrite => "write",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolSpec {
    // Internal classification consumed by radar capabilities. Keep the stdio
    // tools/list wire schema unchanged.
    #[serde(skip)]
    pub effect: McpEffect,
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

#[async_trait]
pub trait ServiceTool: Send + Sync {
    /// Returns the MCP tool specifications exposed by this integration.
    fn tool_specs() -> Vec<McpToolSpec>
    where
        Self: Sized;

    /// Executes an MCP tool call by name with the given JSON arguments.
    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value>;
}

pub fn all_service_tool_specs() -> Vec<McpToolSpec> {
    let mut specs = Vec::new();
    specs.extend(jira::JiraClient::tool_specs());
    specs.extend(confluence::ConfluenceClient::tool_specs());
    specs.extend(bitbucket::BitbucketClient::tool_specs());
    specs.extend(openshift::OpenShiftClient::tool_specs());
    specs.extend(graylog::GraylogClient::tool_specs());
    specs.extend(sonarqube::SonarQubeClient::tool_specs());
    specs.extend(fortify::FortifyClient::tool_specs());
    specs.extend(jenkins::JenkinsClient::tool_specs());
    specs.extend(tempo::TempoClient::tool_specs());
    specs.extend(database::DatabaseClient::tool_specs());
    specs
}

pub fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("Eksik veya geçersiz parametre: '{key}' (string bekleniyor)"))
}

pub fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn opt_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn opt_object<'a>(
    args: &'a Value,
    key: &str,
) -> Result<Option<&'a serde_json::Map<String, Value>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(anyhow!("Parametre '{key}' JSON nesnesi olmalı")),
    }
}

pub fn opt_u32(args: &Value, key: &str, default: u32) -> u32 {
    args.get(key)
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(default)
}

pub fn opt_string_array(args: &Value, key: &str) -> Result<Vec<String>> {
    let Some(value) = args.get(key) else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| anyhow!("Parametre '{key}' string dizisi olmalı"))?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(|| anyhow!("Parametre '{key}' boş olmayan string değerler içermeli"))
        })
        .collect()
}

pub fn path_segment(value: &str) -> String {
    let encode_dots = matches!(value, "." | "..");
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'~')
            || byte == b'.' && !encode_dots
        {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::{opt_string_array, path_segment};
    use serde_json::json;

    #[test]
    fn path_segments_are_percent_encoded_without_dot_segment_traversal() {
        assert_eq!(path_segment("space key/1"), "space%20key%2F1");
        assert_eq!(path_segment(".."), "%2E%2E");
    }

    #[test]
    fn optional_string_arrays_reject_invalid_values() {
        assert_eq!(
            opt_string_array(&json!({"labels":["one","two"]}), "labels").unwrap(),
            ["one", "two"]
        );
        assert!(opt_string_array(&json!({"labels":"one"}), "labels").is_err());
        assert!(opt_string_array(&json!({"labels":[""]}), "labels").is_err());
    }
}
