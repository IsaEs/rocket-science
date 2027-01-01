//! Opt-in, single-message, text-only gateway request. No tools, session context,
//! persistence, automatic dispatch, or provider discovery. Reuses the configured
//! model's environment token and the platform curl/TLS stack.
use crate::agent_run::{AiConfig, AiModel};
use crate::output::{Classified, ErrorClass, Operation, Stage};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
const MAX_REQUEST_BYTES: usize = 512 * 1024;
const MAX_REPLY_BYTES: usize = 1024 * 1024;
const MAX_CONFIG_BYTES: usize = 2 * MAX_REQUEST_BYTES + MAX_TOKEN_BYTES + 4096;
const MAX_TOKEN_BYTES: usize = 8 * 1024;
const MAX_OUTPUT_TOKENS: usize = 1024;
const DEADLINE: Duration = Duration::from_secs(35);

#[derive(Serialize)]
pub struct TextReply {
    pub requested_model: String,
    pub text: String,
}

/// Human-selected text only. Callers must obtain explicit consent for every
/// request; deliberately not registered as an MCP tool or daemon endpoint.
pub async fn chat(ai: &AiConfig, choice: Option<&str>, prompt: &str) -> Result<TextReply> {
    chat_impl(ai, choice, prompt, false, token).await
}

/// Same request, but reports reliable stages and a static error class to the
/// Output log. The operation never sees URLs, headers, bodies or error text.
pub async fn chat_observed(
    ai: &AiConfig,
    choice: Option<&str>,
    prompt: &str,
    op: &Operation,
) -> Result<TextReply> {
    chat_impl_obs(ai, choice, prompt, false, token, Some(op)).await
}

fn fail(class: ErrorClass, stage: Stage, status: Option<u16>, msg: &str) -> anyhow::Error {
    anyhow::Error::new(Classified {
        class,
        stage,
        http_status: status,
        message: msg.into(),
    })
}

/// A failure before any byte left this machine.
pub fn classify_preflight(e: anyhow::Error) -> anyhow::Error {
    preflight(ErrorClass::InvalidConfig)(e)
}

/// A reply arrived but this app's own checks refused to use it.
pub fn classify_validation(e: anyhow::Error) -> anyhow::Error {
    if e.downcast_ref::<Classified>().is_some() {
        return e;
    }
    fail(
        ErrorClass::Validation,
        Stage::ResponseValidation,
        Some(200),
        &e.to_string(),
    )
}

fn preflight(class: ErrorClass) -> impl Fn(anyhow::Error) -> anyhow::Error {
    move |e| {
        if e.downcast_ref::<Classified>().is_some() {
            return e;
        }
        fail(class, Stage::LocalPreflight, None, &e.to_string())
    }
}

fn valid_text(s: &str) -> bool {
    !s.trim().is_empty()
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn model<'a>(ai: &'a AiConfig, choice: Option<&str>) -> Result<&'a AiModel> {
    if !ai.text_chat_enabled {
        bail!("Text chat is disabled; enable [agent.ai] text_chat_enabled explicitly");
    }
    let wanted = choice.unwrap_or(&ai.model);
    // An explicitly provided empty name is not permission to switch to a default.
    let selected = if wanted.is_empty() && choice.is_none() {
        ai.models.first()
    } else {
        ai.models.iter().find(|m| m.name == wanted)
    }
    .context("Text chat model is not configured")?;
    if selected.name.is_empty()
        || selected.name.len() > 512
        || !selected
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
        || ai.models.iter().filter(|m| m.name == selected.name).count() != 1
        || selected.token_env.len() > 128
        || !selected
            .token_env
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !selected
            .token_env
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        bail!("Text chat model configuration is invalid or ambiguous");
    }
    Ok(selected)
}

/// Reject URL aliases that the parser might normalize (backslashes, userinfo,
/// escaped segments, traversal, control characters, query or fragment). The only
/// endpoint is the configured base plus /chat/completions, never user input.
fn endpoint(base: &str, synthetic_loopback: bool) -> Result<String> {
    let invalid = || {
        anyhow!(
            "Text chat requires a configured HTTPS base URL without credentials, query or fragment"
        )
    };
    if base.is_empty()
        || base.len() > 2048
        || !base.is_ascii()
        || base
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        || base.contains(['@', '\\', '%', '?', '#'])
        || base.split('/').any(|part| matches!(part, "." | ".."))
    {
        return Err(invalid());
    }
    let parsed = url::Url::parse(base).map_err(|_| invalid())?;
    // The boolean is reachable only through a private unit-test helper; a
    // production caller cannot opt into plaintext, even for localhost.
    let test_http = cfg!(test)
        && synthetic_loopback
        && base.starts_with("http://127.0.0.1:")
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some();
    if !(base.starts_with("https://") && parsed.scheme() == "https" || test_http)
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.as_str().trim_end_matches('/') != base.trim_end_matches('/')
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed
            .path()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~'))
    {
        return Err(invalid());
    }
    Ok(format!(
        "{}/chat/completions",
        parsed.as_str().trim_end_matches('/')
    ))
}

/// The exact target selector used by chat itself. No token value is resolved
/// or returned. The caller can bind a separately reviewed target to these
/// immutable config values before calling chat.
pub(crate) struct SelectedTextTarget {
    pub model: String,
    pub endpoint: String,
    pub token_env: String,
}

pub(crate) fn selected_text_target(
    ai: &AiConfig,
    choice: Option<&str>,
) -> Result<SelectedTextTarget> {
    let model = model(ai, choice)?;
    Ok(SelectedTextTarget {
        model: model.name.clone(),
        endpoint: endpoint(&ai.base_url, false)?,
        token_env: model.token_env.clone(),
    })
}

fn token(model: &AiModel) -> Result<String> {
    std::env::var(&model.token_env).map_err(|_| anyhow!("Text chat model token is not available"))
}

fn checked_token(t: String) -> Result<String> {
    // RFC 6750 b64token syntax. Refuse instead of mutating arbitrary credentials;
    // no newline, quotes, or backslash can enter curl's config or header.
    if t.is_empty()
        || t.len() > MAX_TOKEN_BYTES
        || t.trim_end_matches('=').is_empty()
        || !t.trim_end_matches('=').bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/')
        })
    {
        bail!("Text chat model token is invalid");
    }
    Ok(t)
}

async fn chat_impl(
    ai: &AiConfig,
    choice: Option<&str>,
    prompt: &str,
    synthetic_loopback: bool,
    resolve_token: impl FnOnce(&AiModel) -> Result<String>,
) -> Result<TextReply> {
    chat_impl_obs(ai, choice, prompt, synthetic_loopback, resolve_token, None).await
}

async fn chat_impl_obs(
    ai: &AiConfig,
    choice: Option<&str>,
    prompt: &str,
    synthetic_loopback: bool,
    resolve_token: impl FnOnce(&AiModel) -> Result<String>,
    obs: Option<&Operation>,
) -> Result<TextReply> {
    let invalid = preflight(ErrorClass::InvalidConfig);
    let model = model(ai, choice).map_err(&invalid)?;
    let url = endpoint(&ai.base_url, synthetic_loopback).map_err(&invalid)?;
    if prompt.len() > MAX_PROMPT_BYTES || !valid_text(prompt) {
        return Err(fail(
            ErrorClass::InvalidConfig,
            Stage::LocalPreflight,
            None,
            "Text chat prompt is empty, invalid, or exceeds 64 KiB",
        ));
    }
    let token = resolve_token(model)
        .map_err(preflight(ErrorClass::MissingEnv))
        .and_then(|t| checked_token(t).map_err(&invalid))?;
    if prompt.contains(&token) || model.name.contains(&token) || url.contains(&token) {
        return Err(fail(
            ErrorClass::InvalidConfig,
            Stage::LocalPreflight,
            None,
            "Text chat input contains the configured credential",
        ));
    }
    let body = serde_json::json!({
        "model": model.name,
        "max_tokens": MAX_OUTPUT_TOKENS,
        "stream": false,
        "messages": [{"role": "user", "content": prompt}],
    })
    .to_string();
    if body.len() > MAX_REQUEST_BYTES {
        bail!("Text chat request exceeds its encoded size limit");
    }
    // curl's config grammar accepts double-quoted strings with escaped quote,
    // slash, and newline. JSON's quoting is compatible here because body is
    // already JSON text (control characters are escaped, no raw controls).
    let config = format!(
        "url = {}\nheader = \"Authorization: Bearer {}\"\nheader = \"Content-Type: application/json\"\nheader = \"Accept: application/json\"\nheader = \"Accept-Encoding: identity\"\nheader = \"Connection: close\"\ndata = {}\n",
        serde_json::to_string(&url).map_err(|_| anyhow!("Text chat request encoding failed"))?,
        token,
        serde_json::to_string(&body).map_err(|_| anyhow!("Text chat request encoding failed"))?,
    );
    if config.len() > MAX_CONFIG_BYTES {
        bail!("Text chat encoded request config exceeds its size limit");
    }
    if let Some(op) = obs {
        op.stage(Stage::CommStarted);
    }
    let response = tokio::time::timeout(DEADLINE, run_curl(&config, synthetic_loopback))
        .await
        .map_err(|_| {
            fail(
                ErrorClass::Timeout,
                Stage::CommStarted,
                None,
                "Text chat deadline exceeded; request not retried",
            )
        })??;
    if let Some(op) = obs {
        op.stage(Stage::HttpResult);
        if let Some(code) = received_status(&response) {
            op.http_status(code);
        }
    }
    let text = decode_reply(&response, &token)?;
    Ok(TextReply {
        requested_model: model.name.clone(),
        text,
    })
}

#[cfg(windows)]
fn curl_path() -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = vec![0u16; 32768];
    // The system directory (not PATH or a configured executable) identifies
    // Windows' in-box curl. No extra shipped application or downloaded runtime.
    let n = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    if n == 0 || n >= buf.len() {
        bail!("System curl is unavailable");
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])).join("curl.exe"))
}

#[cfg(not(windows))]
fn curl_path() -> Result<PathBuf> {
    for p in ["/usr/bin/curl", "/bin/curl"] {
        if std::path::Path::new(p).is_file() {
            return Ok(PathBuf::from(p));
        }
    }
    bail!("System curl is unavailable")
}

fn curl_command(synthetic_loopback: bool) -> Result<tokio::process::Command> {
    let path = curl_path()?;
    let mut command = crate::background_process::async_command(&path);
    command.current_dir(path.parent().context("System curl directory unavailable")?);
    command
        // First argument ignores curlrc; explicit no proxy and no redirects,
        // no alternate protocols, no automatic retries, no content decoding.
        // stdout = body plus a fixed four-byte HTTP code suffix.
        .args([
            "-q",
            "--silent",
            "--globoff",
            "--http1.1",
            "--proxy",
            "",
            "--noproxy",
            "*",
            "--proto",
            if cfg!(test) && synthetic_loopback {
                "=https,http"
            } else {
                "=https"
            },
            "--proto-redir",
            "=https",
            "--max-redirs",
            "0",
            "--retry",
            "0",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "--max-filesize",
            "1048576",
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        // No inherited proxy, custom CA, SSL keylog, or unrelated model tokens.
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Deadline, read cap, caller cancellation, Ctrl-C: drop kills curl,
        // and the response is never published until successful completion.
        .kill_on_drop(true);
    #[cfg(windows)]
    if let Some(root) = path.parent().and_then(std::path::Path::parent) {
        command.env("SystemRoot", root);
        command.env("WINDIR", root);
    }
    Ok(command)
}

async fn run_curl(config: &str, synthetic_loopback: bool) -> Result<Vec<u8>> {
    let mut child = curl_command(synthetic_loopback)?.spawn().map_err(|_| {
        fail(
            ErrorClass::Transport,
            Stage::LocalPreflight,
            None,
            "System curl could not start",
        )
    })?;
    let mut stdin = child
        .stdin
        .take()
        .context("Text chat request pipe unavailable")?;
    stdin
        .write_all(config.as_bytes())
        .await
        .map_err(|_| anyhow!("Text chat request pipe failed"))?;
    drop(stdin);
    let mut stdout = child
        .stdout
        .take()
        .context("Text chat response pipe unavailable")?;
    // Bound bytes while reading even on versions of curl whose max-filesize
    // enforcement requires Content-Length. No files or unbounded wait_with_output.
    let mut response = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = stdout
            .read(&mut buf)
            .await
            .map_err(|_| anyhow!("Text chat response pipe failed"))?;
        if n == 0 {
            break;
        }
        if response.len() + n > MAX_REPLY_BYTES + 4 {
            return Err(fail(
                ErrorClass::TooLarge,
                Stage::CommStarted,
                None,
                "Text chat response exceeds 1 MiB",
            ));
        }
        response.extend_from_slice(&buf[..n]);
    }
    let status = child
        .wait()
        .await
        .map_err(|_| anyhow!("Text chat transport failed"))?;
    if !status.success() {
        return Err(fail(
            ErrorClass::from_curl_exit(status.code()),
            Stage::CommStarted,
            None,
            "Text chat transport failed or response was incomplete/too large; request not retried",
        ));
    }
    Ok(response)
}

// Typed parse rejects duplicate decision fields; unknown OpenAI-compatible
// metadata may exist but isn't interpreted or returned. No partial/tool reply.
#[derive(Deserialize)]
struct Envelope {
    choices: Vec<Choice>,
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Choice {
    index: usize,
    finish_reason: String,
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    role: String,
    content: String,
    tool_calls: Option<serde_json::Value>,
    function_call: Option<serde_json::Value>,
}

/// The status is trusted only when curl exited cleanly and appended a real code.
fn received_status(raw: &[u8]) -> Option<u16> {
    let body_end = raw.len().checked_sub(4)?;
    let suffix = &raw[body_end..];
    if suffix[0] != b'\n' || !suffix[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(&suffix[1..])
        .ok()?
        .parse::<u16>()
        .ok()
        .filter(|c| *c >= 100)
}

fn decode_reply(raw: &[u8], token: &str) -> Result<String> {
    let Some(code) = received_status(raw) else {
        return Err(fail(
            ErrorClass::Parse,
            Stage::HttpResult,
            None,
            "Text chat response has an invalid HTTP status",
        ));
    };
    let body = &raw[..raw.len() - 4];
    if code != 200 {
        return Err(fail(
            ErrorClass::from_http(code).unwrap_or(ErrorClass::HttpOther),
            Stage::HttpResult,
            Some(code),
            &format!("Text chat request refused (HTTP {code}); request not retried"),
        ));
    }
    if body.len() > MAX_REPLY_BYTES {
        return Err(fail(
            ErrorClass::TooLarge,
            Stage::ResponseValidation,
            Some(code),
            "Text chat response exceeds 1 MiB",
        ));
    }
    let reject = |class, m: &str| fail(class, Stage::ResponseValidation, Some(code), m);
    let mut envelope: Envelope = serde_json::from_slice(body).map_err(|_| {
        reject(
            ErrorClass::Parse,
            "Text chat response is not a complete single text completion",
        )
    })?;
    if envelope.choices.len() != 1 || envelope.error.is_some() {
        return Err(reject(
            ErrorClass::Validation,
            "Text chat response is not a single choice",
        ));
    }
    let choice = envelope
        .choices
        .pop()
        .context("Text chat response has no choice")?;
    if choice.index != 0
        || choice.finish_reason != "stop"
        || choice.message.role != "assistant"
        || choice.message.tool_calls.is_some()
        || choice.message.function_call.is_some()
        || !valid_text(&choice.message.content)
        || choice.message.content.contains(token)
    {
        return Err(reject(
            ErrorClass::Validation,
            "Text chat response is incomplete, contains a credential/tool action, or is not plain text",
        ));
    }
    Ok(choice.message.content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};

    const TEST_TOKEN: &str = "synthetic-secret-123456";
    const SUCCESS: &str = r#"{"id":"test","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Merhaba dünya","tool_calls":null}}]}"#;

    fn settings(base: String) -> AiConfig {
        AiConfig {
            base_url: base,
            text_chat_enabled: true,
            model: "model-a".into(),
            models: vec![AiModel {
                name: "model-a".into(),
                token_env: "TED_TEST_SYNTHETIC_TOKEN".into(),
            }],
        }
    }

    async fn request(stream: &mut TcpStream) -> serde_json::Value {
        let mut received = Vec::new();
        let mut buffer = [0u8; 2048];
        let header_end = loop {
            let n = stream.read(&mut buffer).await.unwrap();
            assert!(n > 0);
            received.extend_from_slice(&buffer[..n]);
            assert!(received.len() <= MAX_REQUEST_BYTES + MAX_TOKEN_BYTES + 4096);
            if let Some(offset) = received.windows(4).position(|q| q == b"\r\n\r\n") {
                break offset + 4;
            }
        };
        let header = std::str::from_utf8(&received[..header_end]).unwrap();
        assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
        assert!(header.contains(&format!("Authorization: Bearer {TEST_TOKEN}\r\n")));
        assert!(header.contains("Accept-Encoding: identity\r\n"));
        let size: usize = header
            .lines()
            .find_map(|l| {
                let (key, v) = l.split_once(':')?;
                key.eq_ignore_ascii_case("Content-Length")
                    .then(|| v.trim().parse().unwrap())
            })
            .unwrap();
        while received.len() < header_end + size {
            let n = stream.read(&mut buffer).await.unwrap();
            assert!(n > 0);
            received.extend_from_slice(&buffer[..n]);
        }
        assert_eq!(received.len(), header_end + size);
        let value: serde_json::Value = serde_json::from_slice(&received[header_end..]).unwrap();
        assert!(!String::from_utf8_lossy(&received[header_end..]).contains(TEST_TOKEN));
        assert_eq!(value["model"], "model-a");
        assert_eq!(value["max_tokens"], MAX_OUTPUT_TOKENS);
        assert_eq!(value["stream"], false);
        assert_eq!(value["messages"].as_array().unwrap().len(), 1);
        assert_eq!(value["messages"][0]["role"], "user");
        assert!(value.get("tools").is_none() && value.get("functions").is_none());
        value
    }

    fn http(code: u16, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {code} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    // One actual in-box curl request to a synthetic literal loopback fixture.
    // The listener checks the full wire request and rejects any second POST.
    async fn exchange(reply: Vec<u8>, prompt: &str) -> Result<TextReply> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ai = settings(format!("http://{}/v1", listener.local_addr().unwrap()));
        let expected = prompt.to_owned();
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let value = request(&mut stream).await;
            assert_eq!(value["messages"][0]["content"], expected);
            let _ = stream.write_all(&reply).await;
            drop(stream);
            assert!(
                tokio::time::timeout(Duration::from_millis(250), listener.accept())
                    .await
                    .is_err(),
                "unexpected retry or redirect"
            );
        });
        let result = chat_impl(&ai, None, prompt, true, |_| Ok(TEST_TOKEN.into())).await;
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .unwrap()
            .unwrap();
        result
    }

    #[tokio::test]
    async fn actual_text_roundtrip_and_escaping() {
        let output = exchange(http(200, SUCCESS), "Türkçe \"alıntı\" \\ branch\nline\t🙂")
            .await
            .unwrap();
        assert_eq!(output.text, "Merhaba dünya");
        assert_eq!(output.requested_model, "model-a");
    }

    #[tokio::test]
    async fn exact_prompt_improvement_payload_and_proposal_guard_over_loopback() {
        use crate::prompt_improvement::{CompareInput, Decision, DraftInput, compare, prepare};
        for (proposal, decision) in [
            (
                "DEMO-101 için daha açık metin hazırla.",
                Decision::ReviewRequired,
            ),
            ("DEMO-102 için daha açık metin hazırla.", Decision::Blocked),
        ] {
            let draft = DraftInput {
                original: "DEMO-101 için metin hazırla.".into(),
                protected: vec!["DEMO-101".into()],
            };
            let prepared = prepare(&draft).unwrap();
            let response = serde_json::json!({
                "choices":[{"index":0,"finish_reason":"stop","message":{
                    "role":"assistant","content":proposal,"tool_calls":null
                }}]
            })
            .to_string();
            // Test-only literal loopback helper uses the actual system curl
            // transport and asserts the full outbound text, one request and
            // no token leakage in the JSON payload or tool definitions.
            let output = exchange(http(200, &response), &prepared.outbound_text)
                .await
                .unwrap();
            let compared = compare(CompareInput {
                draft,
                expected_revision: prepared.revision,
                proposal: output.text,
            })
            .unwrap();
            assert_eq!(compared.decision, decision);
            assert!(compared.human_review_required);
        }
    }

    #[tokio::test]
    async fn actual_refusals_never_emit_body_or_retry() {
        for code in [401, 429, 500] {
            let error = exchange(http(code, TEST_TOKEN), "hey")
                .await
                .err()
                .unwrap()
                .to_string();
            assert!(error.contains(&format!("HTTP {code}")));
            assert!(!error.contains(TEST_TOKEN));
        }
        // A redirect points at a separate observable listener; no second
        // request is made and no credential reaches the target.
        let redirect_target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let reply = format!(
            "HTTP/1.1 307 Redirect\r\nLocation: http://{}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            redirect_target.local_addr().unwrap()
        );
        let error = exchange(reply.into_bytes(), "hey")
            .await
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("HTTP 307"));
        assert!(
            tokio::time::timeout(Duration::from_millis(250), redirect_target.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn actual_oversize_chunked_truncation_and_tool_output_refused() {
        let too_large = "x".repeat(MAX_REPLY_BYTES + 1);
        assert!(exchange(http(200, &too_large), "hey").await.is_err());
        // No declared Content-Length: bound reads ourselves, independently of curl.
        let mut chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        chunked.extend_from_slice(format!("{:x}\r\n", too_large.len()).as_bytes());
        chunked.extend_from_slice(too_large.as_bytes());
        chunked.extend_from_slice(b"\r\n0\r\n\r\n");
        assert!(exchange(chunked, "hey").await.is_err());
        // Even a valid-looking JSON prefix must not escape if transport reports truncation.
        let truncated = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{SUCCESS}",
            SUCCESS.len() + 512
        );
        assert!(exchange(truncated.into_bytes(), "hey").await.is_err());
        for bad in [
            SUCCESS.replace("\"stop\"", "\"length\""),
            SUCCESS.replace("\"id\":\"test\"", "\"id\":\"test\",\"error\":{}"),
            SUCCESS.replace("\"tool_calls\":null", "\"tool_calls\":[{}]"),
            SUCCESS.replace("\"tool_calls\":null", "\"function_call\":{}"),
            SUCCESS.replace("Merhaba dünya", TEST_TOKEN),
            SUCCESS.replace(
                "\"role\":\"assistant\"",
                "\"role\":\"assistant\",\"role\":\"user\"",
            ),
        ] {
            let err = exchange(http(200, &bad), "hey")
                .await
                .err()
                .unwrap()
                .to_string();
            assert!(!err.contains(TEST_TOKEN));
        }
    }

    #[tokio::test]
    async fn dropped_request_kills_curl_connection_no_result() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ai = settings(format!("http://{}/v1", listener.local_addr().unwrap()));
        let task = tokio::spawn(async move {
            chat_impl(&ai, None, "hey", true, |_| Ok(TEST_TOKEN.into())).await
        });
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let _ = request(&mut stream).await;
        task.abort();
        assert!(matches!(task.await, Err(error) if error.is_cancelled()));
        let mut buf = [0u8; 1];
        let eof = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
            .await
            .unwrap();
        // Windows may report connection reset instead of EOF after killing curl.
        assert!(matches!(eof, Ok(0) | Err(_)));
    }

    #[test]
    fn curl_command_argv_and_explicit_environment_are_fixed() {
        // The builder accepts no prompt, credential, model or URL at all. All
        // request values enter the subprocess exclusively through the stdin pipe.
        let command = curl_command(false).unwrap();
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|a| a.to_str().unwrap())
            .collect();
        assert_eq!(
            args,
            [
                "-q",
                "--silent",
                "--globoff",
                "--http1.1",
                "--proxy",
                "",
                "--noproxy",
                "*",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "0",
                "--retry",
                "0",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
                "--max-filesize",
                "1048576",
                "--write-out",
                "\n%{http_code}",
                "--config",
                "-"
            ]
        );
        assert!(command.as_std().get_envs().all(|(name, _)| {
            cfg!(windows) && matches!(name.to_str(), Some("SystemRoot" | "WINDIR"))
        }));
        assert_eq!(
            command.as_std().get_current_dir(),
            curl_path().unwrap().parent()
        );
    }

    #[test]
    fn only_configured_https_and_no_normalization_or_userinfo() {
        assert_eq!(
            endpoint("https://gateway.example.invalid/v1/", false).unwrap(),
            "https://gateway.example.invalid/v1/chat/completions"
        );
        for bad in [
            "http://127.0.0.1:1234/v1",
            "http://gateway.example.invalid",
            "https:///gateway.example.invalid/v1",
            "https://user:secret@gateway.example.invalid/v1",
            "https://gateway.example.invalid/v1?token=secret",
            "https://gateway.example.invalid/v1#fragment",
            "https://gateway.example.invalid/v1/../v2",
            "https://gateway.example.invalid/%2e%2e",
            "https://gateway.example.invalid\\v1",
            "https://gateway.example.invalid/v1\n",
        ] {
            assert!(endpoint(bad, false).is_err(), "bad URL accepted");
        }
        assert!(endpoint("http://127.0.0.1:1234/v1", true).is_ok());
        assert!(endpoint("http://localhost:1234/v1", true).is_err());
    }

    #[tokio::test]
    async fn invalid_input_never_touches_transport_or_token_resolver() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut ai = settings(format!("http://{}/v1", listener.local_addr().unwrap()));
        for prompt in [
            "".to_owned(),
            "\0bad".to_owned(),
            "x".repeat(MAX_PROMPT_BYTES + 1),
        ] {
            assert!(
                chat_impl(&ai, None, &prompt, true, |_| panic!("token called"))
                    .await
                    .is_err()
            );
        }
        assert!(
            chat_impl(&ai, Some("unlisted"), "hey", true, |_| panic!(
                "token called"
            ))
            .await
            .is_err()
        );
        ai.models.push(ai.models[0].clone());
        assert!(
            chat_impl(&ai, None, "hey", true, |_| panic!("token called"))
                .await
                .is_err()
        );
        ai.models.pop();
        for bad in ["", "secret\r\nX-Evil: inject", "secret\\", "secret\""] {
            assert!(
                chat_impl(&ai, None, "hey", true, |_| Ok(bad.into()))
                    .await
                    .is_err()
            );
        }
        assert!(
            chat_impl(&ai, None, TEST_TOKEN, true, |_| Ok(TEST_TOKEN.into()))
                .await
                .is_err()
        );
        ai.text_chat_enabled = false;
        assert!(
            chat_impl(&ai, None, "hey", true, |_| panic!("token called"))
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(250), listener.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn absent_token_is_fixed_error_without_environment_name() {
        let ai = settings("https://gateway.example.invalid/v1".into());
        let name = "TED_TEST_AI_CHAT_NONEXISTENT_4BF686018D10";
        if std::env::var_os(name).is_none() {
            let mut m = ai.models[0].clone();
            m.token_env = name.to_owned();
            let error = token(&m).unwrap_err().to_string();
            assert!(!error.contains(name));
        }
    }

    use crate::output::{Channel, OutputLog};

    fn observed_op(log: &OutputLog) -> Operation {
        log.start(Channel::Ai, "Model isteği", None)
            .network("ai_gateway", "prompt_improve")
    }

    async fn observed_exchange(reply: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ai = settings(format!("http://{}/v1", listener.local_addr().unwrap()));
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            request(&mut stream).await;
            let _ = stream.write_all(&reply).await;
        });
        let log = OutputLog::default();
        let op = observed_op(&log);
        let result =
            chat_impl_obs(&ai, None, "hey", true, |_| Ok(TEST_TOKEN.into()), Some(&op)).await;
        handle.await.unwrap();
        op.finish_net(&result);
        serde_json::to_string(&log.snapshot()).unwrap()
    }

    #[tokio::test]
    async fn output_records_real_http_results_without_leaking() {
        let ok = observed_exchange(http(200, SUCCESS)).await;
        assert!(ok.contains("\"status\":\"success\"") && ok.contains("\"http_status\":200"));
        assert!(ok.contains("\"sent\":true") && ok.contains("\"error\":null"));
        for (code, class) in [
            (401, "http401"),
            (403, "http403"),
            (404, "http404"),
            (429, "http429"),
            (503, "http5xx"),
        ] {
            let j = observed_exchange(http(code, TEST_TOKEN)).await;
            assert!(j.contains(&format!("\"http_status\":{code}")), "{j}");
            assert!(j.contains(&format!("\"error\":\"{class}\"")), "{j}");
            assert!(j.contains("\"stage\":\"http_result\"") && j.contains("\"status\":\"error\""));
            assert!(!j.contains(TEST_TOKEN) && !j.contains("127.0.0.1") && !j.contains("/v1"));
        }
        // Reachable, but not a completion: status is real, class is parse/validation.
        let parse = observed_exchange(http(200, "not json")).await;
        assert!(parse.contains("\"error\":\"parse\"") && parse.contains("\"http_status\":200"));
        assert!(parse.contains("response_validation") && !parse.contains("not json"));
        let tool = r#"{"choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":"x","tool_calls":null}}]}"#;
        let bad = observed_exchange(http(200, tool)).await;
        assert!(bad.contains("\"error\":\"validation\""));
    }

    #[tokio::test]
    async fn output_has_no_status_when_nothing_was_received_and_keeps_local_failures_local() {
        // Closed port: communication started, but there is no HTTP status to invent.
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let ai = settings(format!("http://127.0.0.1:{port}/v1"));
        let log = OutputLog::default();
        let op = observed_op(&log);
        let r = chat_impl_obs(&ai, None, "hey", true, |_| Ok(TEST_TOKEN.into()), Some(&op)).await;
        op.finish_net(&r);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(
            j.contains("\"http_status\":null") && j.contains("\"error\":\"connect\""),
            "{j}"
        );
        assert!(j.contains("comm_started") && j.contains("\"sent\":true"));
        // Missing environment variable: never left the machine.
        let log = OutputLog::default();
        let op = observed_op(&log);
        let r = chat_impl_obs(
            &ai,
            None,
            "hey",
            true,
            |_| Err(anyhow!("TED_TEST_SYNTHETIC_TOKEN missing")),
            Some(&op),
        )
        .await;
        op.finish_net(&r);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(j.contains("\"error\":\"missing_env\"") && j.contains("local_preflight"));
        assert!(j.contains("\"sent\":false") && !j.contains("TED_TEST_SYNTHETIC_TOKEN"));
    }

    #[tokio::test]
    async fn output_marks_a_cancelled_request_as_cancelled_not_failed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ai = settings(format!("http://{}/v1", listener.local_addr().unwrap()));
        let log = OutputLog::default();
        let op = observed_op(&log);
        let fut = chat_impl_obs(&ai, None, "hey", true, |_| Ok(TEST_TOKEN.into()), Some(&op));
        // The fixture accepts but never answers; the caller gives up.
        let _ = tokio::time::timeout(Duration::from_millis(600), fut).await;
        drop(op);
        let j = serde_json::to_string(&log.snapshot()).unwrap();
        assert!(
            j.contains("\"status\":\"cancelled\"") && j.contains("\"http_status\":null"),
            "{j}"
        );
        assert!(j.contains("\"stage\":\"comm_started\""));
        drop(listener);
    }
}
