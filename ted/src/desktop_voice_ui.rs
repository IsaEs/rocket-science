//! Exact dashboard-only recording and intent preview. No terminal command
//! permission is granted here, and the shared speech engine runs on this PC.
use crate::desktop_terminal::{
    MAIN, PromptSendSlot, TerminalHost, confirm_native_dialog, dashboard_url,
};
use crate::desktop_voice::{UI_VOICE_SESSION, VoiceHost};
use tauri::{
    State, Webview,
    ipc::{InvokeBody, Request},
};
use ted::{prompt_improvement as prompt, voice, voice_ui_intent as intent};

fn ensure_dashboard(window: &Webview) -> Result<(), String> {
    if window.label() != MAIN || !window.url().is_ok_and(|url| dashboard_url(&url)) {
        return Err("Sesli arayüz yalnız Hangar masaüstü penceresinde kullanılabilir.".into());
    }
    Ok(())
}

fn ensure_take(v: &voice::Voice, epoch: u64) -> Result<(), String> {
    if v.session_of(epoch).map_err(|e| e.to_string())? != UI_VOICE_SESSION {
        return Err("Bu kayıt arayüz komutuna ait değil.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn voice_ui_status(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
) -> Result<serde_json::Value, String> {
    ensure_dashboard(&window)?;
    #[cfg(feature = "voice")]
    {
        let s = voice.engine(&host).status();
        // No paths, model installation, external network or terminal state.
        Ok(serde_json::json!({"available":s.available,"installed":s.installed}))
    }
    #[cfg(not(feature = "voice"))]
    {
        let _ = (&host, &voice);
        Ok(serde_json::json!({"available":false,"installed":false}))
    }
}

#[tauri::command]
pub fn voice_ui_begin(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
) -> Result<u64, String> {
    ensure_dashboard(&window)?;
    #[cfg(feature = "voice")]
    {
        let s = voice.engine(&host).status();
        if !s.available || !s.installed {
            return Err("Yerel ses modeli hazır değil. Önce Terminal ses ayarından kur.".into());
        }
        voice
            .voice
            .begin_exclusive(UI_VOICE_SESSION)
            .map_err(|e| e.to_string())
    }
    #[cfg(not(feature = "voice"))]
    {
        let _ = (&voice, &host);
        Err("Bu sürümde yerel ses modeli yok.".into())
    }
}

#[tauri::command]
pub fn voice_ui_push(
    window: Webview,
    voice: State<'_, VoiceHost>,
    request: Request<'_>,
) -> Result<serde_json::Value, String> {
    ensure_dashboard(&window)?;
    let epoch = request
        .headers()
        .get("x-voice-epoch")
        .and_then(|x| x.to_str().ok())
        .and_then(|x| x.parse::<u64>().ok())
        .ok_or("Ses kaydı numarası eksik.")?;
    ensure_take(&voice.voice, epoch)?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Ses verisi ham bayt olmalı.".into());
    };
    let pcm = voice::pcm16_to_f32(bytes).map_err(|e| e.to_string())?;
    serde_json::to_value(voice.voice.push(epoch, &pcm).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn voice_ui_stop(
    window: Webview,
    host: State<'_, TerminalHost>,
    voice: State<'_, VoiceHost>,
    epoch: u64,
) -> Result<String, String> {
    ensure_dashboard(&window)?;
    ensure_take(&voice.voice, epoch)?;
    let job = voice.voice.stop(epoch).map_err(|e| e.to_string())?;
    let v = voice.voice.clone();
    #[cfg(feature = "voice")]
    {
        let engine = voice.engine(&host);
        let idle = engine.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            engine.transcribe(&job.samples, &job.cancel)
        })
        .await;
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(voice::engine::IDLE_UNLOAD + std::time::Duration::from_secs(5))
                .await;
            idle.unload_if_idle();
        });
        match result {
            Ok(Ok(text)) if v.finish(epoch, text.clone()) => {
                let text = v.ready_text(epoch).ok_or("Kayıt iptal edildi.")?;
                // Consume locally; result is not a ready terminal take.
                if !v.cancel_epoch(epoch) {
                    return Err("Kayıt iptal edildi.".into());
                }
                ensure_dashboard(&window)?;
                Ok(text)
            }
            Ok(Ok(_)) => Err("Kayıt iptal edildi.".into()),
            Ok(Err(_)) | Err(_) => {
                v.fail(epoch);
                Err("Yerel ses tanıma tamamlanamadı.".into())
            }
        }
    }
    #[cfg(not(feature = "voice"))]
    {
        let _ = (&host, job);
        v.fail(epoch);
        Err("Bu sürümde yerel ses modeli yok.".into())
    }
}

#[tauri::command]
pub fn voice_ui_cancel(
    window: Webview,
    voice: State<'_, VoiceHost>,
    epoch: u64,
) -> Result<(), String> {
    ensure_dashboard(&window)?;
    ensure_take(&voice.voice, epoch)?;
    if !voice.voice.cancel_epoch(epoch) {
        return Err("Kayıt artık geçerli değil.".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn voice_ui_target_native(
    window: Webview,
    host: State<'_, TerminalHost>,
    transcript: String,
    model: Option<String>,
) -> Result<intent::IntentTarget, String> {
    ensure_dashboard(&window)?;
    if transcript.len() > 3072 || model.as_ref().is_some_and(|m| m.len() > 512) {
        return Err("Sesli arayüz metin sınırı aşıldı.".into());
    }
    let path = host.config_path.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        intent::target(&prompt::load_target(&path)?, model.as_deref(), &transcript)
    })
    .await
    .map_err(|_| "Yerel model hedefi hazırlanamadı.".to_string())?
    .map_err(|_| "Yerel model hedefi doğrulanamadı; modeli ve metni kontrol et.".to_string())?;
    ensure_dashboard(&window)?;
    Ok(result)
}

#[tauri::command]
pub async fn voice_ui_interpret_native(
    window: Webview,
    host: State<'_, TerminalHost>,
    transcript: String,
    model: Option<String>,
    expected_target: String,
) -> Result<intent::Interpretation, String> {
    ensure_dashboard(&window)?;
    if !cfg!(windows)
        || transcript.len() > 3072
        || expected_target.len() != 64
        || model.as_ref().is_some_and(|m| m.len() > 512)
    {
        return Err(
            "Model isteği yalnız Windows masaüstünde ve geçerli yerel önizlemeyle kullanılabilir."
                .into(),
        );
    }
    let _slot = PromptSendSlot::acquire()?;
    let path = host.config_path.clone();
    let (p, m, t, e) = (
        path.clone(),
        model.clone(),
        transcript.clone(),
        expected_target.clone(),
    );
    let summary = tauri::async_runtime::spawn_blocking(move || {
        intent::confirmation(&prompt::load_target(&p)?, m.as_deref(), &t, &e)
    })
    .await
    .map_err(|_| "Yerel onay hazırlanamadı.".to_string())?
    .map_err(|_| "Hedef veya metin değişti; yeniden önizle.".to_string())?;
    let op = ted::output::OutputLog::shared()
        .start(
            ted::output::Channel::Ai,
            "Model isteği · sesli arayüz niyeti",
            None,
        )
        .network("ai_gateway", "voice_ui_intent");
    op.stage(ted::output::Stage::AwaitingPermission);
    if let Err(e) =
        confirm_native_dialog(&window, "Hangar · Sesli arayüz modeline gönderim", summary).await
    {
        op.finish(
            ted::output::Status::Cancelled,
            Some("Yerel onay verilmedi; gönderilmedi"),
        );
        return Err(e);
    }
    let loaded =
        match tauri::async_runtime::spawn_blocking(move || prompt::load_target(&path)).await {
            Ok(Ok(v)) => v,
            _ => {
                op.finish_net::<()>(&Err(ted::internal_ai::classify_preflight(anyhow::anyhow!(
                    "Voice UI target reload failed"
                ))));
                return Err("Model hedefi yeniden yüklenemedi.".into());
            }
        };
    if let Err(e) = ensure_dashboard(&window) {
        op.finish(
            ted::output::Status::Cancelled,
            Some("Pencere değişti; gönderilmedi"),
        );
        return Err(e);
    }
    let result = intent::interpret(
        &loaded,
        model.as_deref(),
        &transcript,
        &expected_target,
        &op,
    )
    .await;
    op.finish_net(&result);
    let result = result.map_err(|_| {
        "Model isteği tamamlanamadı veya niyet geçersiz; Output AI kanalını kontrol et.".to_string()
    })?;
    ensure_dashboard(&window)?;
    Ok(result)
}

#[cfg(test)]
#[test]
fn purpose_is_exact_before_any_read_or_cancel() {
    let v = voice::Voice::default();
    let terminal = v.begin("fixture-terminal").unwrap();
    assert!(ensure_take(&v, terminal).is_err());
    assert_eq!(
        v.begin_exclusive(UI_VOICE_SESSION),
        Err(voice::VoiceError::Busy)
    );
    v.push(terminal, &vec![0.08; voice::RATE / 2]).unwrap();
    v.stop(terminal).unwrap();
    assert!(v.finish(terminal, "review text".into()));
    assert_eq!(
        v.begin_exclusive(UI_VOICE_SESSION),
        Err(voice::VoiceError::Busy)
    );
    assert_eq!(v.ready_text(terminal).as_deref(), Some("review text"));
    assert!(v.cancel_epoch(terminal));
    let ui = v.begin_exclusive(UI_VOICE_SESSION).unwrap();
    assert!(ensure_take(&v, ui).is_ok());
    assert!(!v.cancel_unless_session(UI_VOICE_SESSION));
    assert!(ensure_take(&v, terminal).is_err());
    assert!(v.cancel_epoch(ui));
}
