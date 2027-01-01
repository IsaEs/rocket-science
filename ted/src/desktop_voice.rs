//! Native side of push-to-talk voice input in the agent terminal panel.
//!
//! The panel captures the microphone and sends 16 kHz PCM here; recognition is
//! local (see `ted::voice`). The text only ever goes into the terminal session
//! the recording started in, after the person confirmed the edited text, and
//! never with an Enter key.

#[cfg(feature = "voice")]
use crate::desktop_terminal::state_dir;
use crate::desktop_terminal::{TerminalHost, ensure_window, session_is_running, write_to_session};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{
    State, Webview,
    ipc::{InvokeBody, Request},
};
use ted::voice::{self, Install, Voice};

#[derive(Clone)]
pub struct VoiceHost {
    pub(crate) voice: Voice,
    install: Arc<Mutex<Install>>,
    cancel_install: Arc<AtomicBool>,
    #[cfg(feature = "voice")]
    engine: Arc<std::sync::OnceLock<Arc<voice::engine::Engine>>>,
}

impl VoiceHost {
    pub fn new() -> Self {
        Self {
            voice: Voice::default(),
            install: Arc::default(),
            cancel_install: Arc::default(),
            #[cfg(feature = "voice")]
            engine: Arc::default(),
        }
    }

    #[cfg(feature = "voice")]
    pub(crate) fn engine(&self, host: &TerminalHost) -> Arc<voice::engine::Engine> {
        self.engine
            .get_or_init(|| {
                // A private folder inside this app profile; CIPETPET_HOME is not honoured
                // so the model never lands in a shared location by accident.
                Arc::new(voice::engine::Engine::new(state_dir(host).join("voice")))
            })
            .clone()
    }
}

pub(crate) const UI_VOICE_SESSION: &str = "__ted_voice_ui_presentation__";

fn ensure_terminal_take(voice: &Voice, epoch: u64) -> Result<(), String> {
    if voice.session_of(epoch).map_err(|e| e.to_string())? == UI_VOICE_SESSION {
        return Err("Bu kayıt terminal ses girişine ait değil.".into());
    }
    Ok(())
}

fn install_state(v: &VoiceHost) -> Install {
    v.install.lock().map(|g| g.clone()).unwrap_or_default()
}

#[tauri::command]
pub fn voice_status(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
) -> Result<serde_json::Value, String> {
    ensure_window(&window)?;
    let install = install_state(&voice);
    #[cfg(feature = "voice")]
    {
        let mut v =
            serde_json::to_value(voice.engine(&host).status()).map_err(|e| e.to_string())?;
        v["install"] = serde_json::to_value(install).map_err(|e| e.to_string())?;
        v["compiled"] = true.into();
        v["max_seconds"] = voice::MAX_SECONDS.into();
        v["hosts"] = serde_json::json!([
            "github.com",
            "release-assets.githubusercontent.com",
            "files.pythonhosted.org"
        ]);
        Ok(v)
    }
    #[cfg(not(feature = "voice"))]
    {
        let _ = (&host, install);
        Ok(serde_json::json!({"compiled": false, "available": false, "installed": false}))
    }
}

/// Download the model and the ONNX runtime. Only the panel's own button calls
/// this, so it only happens when the person asks for it.
#[tauri::command]
pub fn voice_install(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
) -> Result<(), String> {
    ensure_window(&window)?;
    #[cfg(feature = "voice")]
    {
        {
            let mut g = voice.install.lock().unwrap_or_else(|p| p.into_inner());
            if g.running {
                return Err("Ses modeli zaten indiriliyor.".into());
            }
            *g = Install {
                running: true,
                ..Install::default()
            };
        }
        voice.cancel_install.store(false, Ordering::SeqCst);
        let engine = voice.engine(&host);
        let state = Arc::clone(&voice.install);
        let cancel = Arc::clone(&voice.cancel_install);
        let spawned = std::thread::Builder::new()
            .name("ted-voice-install".into())
            .spawn({
                let state = Arc::clone(&state);
                move || {
                    voice::run_install(&state, |progress| {
                        engine.install(&cancel, |p| progress(p.artifact, p.received, p.total))
                    })
                }
            });
        if let Err(e) = spawned {
            if let Ok(mut g) = state.lock() {
                g.running = false;
            }
            return Err(format!("İndirme başlatılamadı: {e}"));
        }
        Ok(())
    }
    #[cfg(not(feature = "voice"))]
    {
        let _ = (&host, &voice);
        Err("Bu TED sürümünde ses girişi yok.".into())
    }
}

#[tauri::command]
pub fn voice_install_cancel(window: Webview, voice: State<'_, VoiceHost>) -> Result<(), String> {
    ensure_window(&window)?;
    voice.cancel_install.store(true, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub fn voice_remove(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
) -> Result<(), String> {
    ensure_window(&window)?;
    if !voice.voice.cancel_unless_session(UI_VOICE_SESSION) {
        return Err("Arayüz ses kaydı sürüyor; modeli şu anda silemezsiniz.".into());
    }
    #[cfg(feature = "voice")]
    return voice.engine(&host).remove();
    #[cfg(not(feature = "voice"))]
    {
        let _ = &host;
        Err("Bu TED sürümünde ses girişi yok.".into())
    }
}

/// Start a take for one terminal session (the exact session id).
#[tauri::command]
pub fn voice_begin(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
    session_id: String,
) -> Result<u64, String> {
    ensure_window(&window)?;
    if !session_is_running(&host, &session_id) {
        return Err("Bu terminal oturumu çalışmıyor; önce oturumu başlatın.".into());
    }
    voice.voice.begin(&session_id).map_err(|e| e.to_string())
}

/// Raw body: little-endian i16 PCM at 16 kHz mono. Header `x-voice-epoch`.
#[tauri::command]
pub fn voice_push(
    window: Webview,
    voice: State<'_, VoiceHost>,
    request: Request<'_>,
) -> Result<serde_json::Value, String> {
    ensure_window(&window)?;
    let epoch: u64 = request
        .headers()
        .get("x-voice-epoch")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or("Ses kaydı numarası eksik.")?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Ses verisi ham bayt olmalı.".into());
    };
    ensure_terminal_take(&voice.voice, epoch)?;
    let pcm = voice::pcm16_to_f32(bytes).map_err(|e| e.to_string())?;
    let level = voice.voice.push(epoch, &pcm).map_err(|e| e.to_string())?;
    serde_json::to_value(level).map_err(|e| e.to_string())
}

/// Stop recording and recognise locally. Returns the text for the editor.
#[tauri::command]
pub async fn voice_stop(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
    epoch: u64,
) -> Result<String, String> {
    ensure_window(&window)?;
    ensure_terminal_take(&voice.voice, epoch)?;
    let job = voice.voice.stop(epoch).map_err(|e| e.to_string())?;
    #[cfg(feature = "voice")]
    {
        let engine = voice.engine(&host);
        let v = voice.voice.clone();
        let idle = engine.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            engine.transcribe(&job.samples, &job.cancel)
        })
        .await
        .map_err(|_| "Ses tanıma görevi çöktü.".to_string())?;
        // Give the memory back when voice is not used for a while.
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(voice::engine::IDLE_UNLOAD + std::time::Duration::from_secs(5))
                .await;
            idle.unload_if_idle();
        });
        match result {
            Ok(text) => {
                if !v.finish(epoch, text) {
                    return Err("Kayıt iptal edildi.".into());
                }
                v.ready_text(epoch)
                    .ok_or_else(|| "Kayıt iptal edildi.".to_string())
            }
            Err(e) => {
                v.fail(epoch);
                Err(e)
            }
        }
    }
    #[cfg(not(feature = "voice"))]
    {
        let _ = (&host, job);
        voice.voice.fail(epoch);
        Err("Bu TED sürümünde ses girişi yok.".into())
    }
}

#[tauri::command]
pub fn voice_cancel(
    window: Webview,
    voice: State<'_, VoiceHost>,
    epoch: u64,
) -> Result<(), String> {
    ensure_window(&window)?;
    ensure_terminal_take(&voice.voice, epoch)?;
    voice.voice.cancel_epoch(epoch);
    Ok(())
}

/// Improve only the locally recognised text of this exact take. The existing
/// native disclosure dialog is required; the result never writes to a PTY.
#[tauri::command]
pub async fn voice_improve(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
    epoch: u64,
) -> Result<serde_json::Value, String> {
    ensure_window(&window)?;
    ensure_terminal_take(&voice.voice, epoch)?;
    crate::desktop_terminal::improve_voice_prompt(&window, &host, &voice.voice, epoch).await
}

/// Type the confirmed text into the session the take started in. Never sends Enter.
#[tauri::command]
pub fn voice_commit(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
    epoch: u64,
    session_id: String,
    text: String,
) -> Result<(), String> {
    ensure_window(&window)?;
    if !session_is_running(&host, &session_id) {
        return Err("Bu terminal oturumu artık çalışmıyor.".into());
    }
    ensure_terminal_take(&voice.voice, epoch)?;
    let cleaned = voice
        .voice
        .commit(epoch, &session_id, &text)
        .map_err(|e| e.to_string())?;
    write_to_session(&host, &session_id, cleaned)
}
