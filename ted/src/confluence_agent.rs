//! Narrow persistent Radar STDIO bridge for a separately authorized local
//! mirror. Only the two bounded excerpt methods can cross this channel. Radar
//! pins the root at launch and keeps the directory handle; a failed child is
//! never transparently replaced with a newly resolved root.
use crate::{config::TedConfig, confluence::ConfluenceRequest};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
};
const RPC_LIMIT: u64 = 1024 * 1024;

pub(crate) struct LocalMirrorSession {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    timeout: Duration,
    next_id: u64,
    failed: bool,
}

impl LocalMirrorSession {
    pub(crate) async fn start(config: &TedConfig, cwd: &Path, confirmed: &Path) -> Result<Self> {
        let root = config.confluence.agent_root()?;
        ensure!(
            confirmed.components().eq(root.components()),
            "MCP başlangıç ayna kökü TED mirror_dir ile birebir eşleşmeli"
        );
        config.radar.validate()?;
        let mut child =
            crate::background_process::async_command(config.radar.resolved_executable())
                .arg("mcp")
                .arg("--allow-local-mirror")
                .arg(root)
                .current_dir(cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .context("Radar yerel ajan süreci başlatılamadı")?;
        let input = child.stdin.take().context("Radar stdin yok")?;
        let output = BufReader::new(child.stdout.take().context("Radar stdout yok")?);
        let mut scope = Self {
            child,
            input,
            output,
            timeout: Duration::from_secs(config.radar.timeout_seconds.min(120)),
            next_id: 0,
            failed: false,
        };
        let init = scope.rpc("initialize", json!({})).await?;
        ensure!(
            init["serverInfo"]["name"] == "radar",
            "Radar MCP başlangıç doğrulaması başarısız"
        );
        let tools = scope.rpc("tools/list", json!({})).await?;
        let advertised = tools["tools"]
            .as_array()
            .context("Radar MCP araç listesi geçersiz")?;
        ensure!(
            ["confluence_local_search", "confluence_local_page"]
                .iter()
                .all(|name| advertised.iter().any(|tool| tool["name"] == *name)),
            "Radar yerel ajan alıntı araçları etkin değil; profil/kök ve Radar sürümünü doğrulayın"
        );
        Ok(scope)
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        if self.failed {
            bail!("Radar yerel ayna oturumu kapalı; yeni açık onaylı MCP süreci başlatın");
        }
        self.next_id += 1;
        let id = self.next_id;
        let mut payload =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        payload.push(b'\n');
        let read = async {
            self.input.write_all(&payload).await?;
            self.input.flush().await?;
            let mut line = Vec::new();
            (&mut self.output)
                .take(RPC_LIMIT + 1)
                .read_until(b'\n', &mut line)
                .await?;
            ensure!(
                line.last() == Some(&b'\n') && line.len() as u64 <= RPC_LIMIT,
                "Radar MCP yanıtı yok veya sınırı aştı"
            );
            let value: Value = serde_json::from_slice(&line)?;
            ensure!(
                value["jsonrpc"] == "2.0"
                    && value["id"] == id
                    && value["result"].is_object()
                    && value.get("error").is_none(),
                "Radar MCP yanıt kimliği geçersiz"
            );
            Ok::<_, anyhow::Error>(value["result"].clone())
        };
        match tokio::time::timeout(self.timeout, read).await {
            Ok(Ok(result)) => Ok(result),
            _ => {
                self.failed = true;
                let _ = self.child.kill().await;
                bail!(
                    "Radar yerel ayna oturumu doğrulanamadı; yeniden başlatın (otomatik yeniden bağlanma yok)"
                );
            }
        }
    }

    pub(crate) async fn call(&mut self, request: &ConfluenceRequest) -> Result<Value> {
        let (name, arguments) = request
            .agent_call()?
            .context("Yalnızca yerel alıntı okunabilir")?;
        let result = self
            .rpc("tools/call", json!({"name":name,"arguments":arguments}))
            .await?;
        let text = result["content"]
            .as_array()
            .filter(|parts| parts.len() == 1)
            .and_then(|parts| {
                let part = &parts[0];
                (part["type"] == "text")
                    .then(|| part["text"].as_str())
                    .flatten()
            })
            .context("Radar yerel ayna yanıtı geçersiz")?;
        // A deny is not a partial report; never forward arbitrary diagnostic
        // contents from a different local root to an agent.
        let value: Value = serde_json::from_str(text).map_err(|_| {
            anyhow::anyhow!(
                "Yerel alıntı alınamadı; Radar profil/kök ve sayfa doğrulamasını kontrol edin"
            )
        })?;
        request.validate_response(&value)?;
        ensure!(
            result["isError"].as_bool() == Some(value["issue_count"].as_u64().unwrap_or(0) > 0),
            "Radar yerel ayna durum kanıtı çelişkili"
        );
        Ok(value)
    }
}
