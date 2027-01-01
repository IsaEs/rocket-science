"use strict";
// Click-to-talk and push-to-talk voice input. The microphone is read here, recognition runs in the
// native host on this PC (nothing is uploaded), the person edits the text, and
// only then it is typed into the same terminal session. Enter is never sent.
// Shares `invoke`, `$`, `active`, `tabs` and `message` with terminal.js.
(() => {
  const talk = $("voice-talk"), auto = $("voice-auto"), box = $("voice"), info = $("voice-text"), edit = $("voice-edit");
  const go = $("voice-go"), cancelBtn = $("voice-cancel");
  const silenceLabel = $("voice-silence-label"), silence = $("voice-silence");
  const original = $("voice-original"), originalText = $("voice-original-text"), revert = $("voice-revert");
  let status = null, take = null, poll = null;
  const mb = n => Math.round(n / 1048576) + " MB";
  const say = t => { info.textContent = t; box.hidden = false; };
  const close = () => {
    box.hidden = true; edit.hidden = go.hidden = cancelBtn.hidden = silenceLabel.hidden = original.hidden = true;
    edit.value = ""; originalText.textContent = ""; original.open = false; info.textContent = "";
    go.disabled = false; revert.onclick = null;
  };

  function micError(e) {
    const n = e && e.name;
    if (n === "NotAllowedError" || n === "SecurityError") return "Mikrofon izni verilmedi. Windows Ayarlar › Gizlilik › Mikrofon bölümünden masaüstü uygulamalarına izin verin. VDI kullanıyorsanız oturumda ses/mikrofon yönlendirmesi açık olmalı.";
    if (n === "NotFoundError" || n === "OverconstrainedError") return "Mikrofon bulunamadı. VDI'da ses cihazı yönlendirmesi kapalı olabilir; bir mikrofon takılı ve seçili olmalı.";
    if (n === "NotReadableError") return "Mikrofon başka bir uygulama tarafından kullanılıyor.";
    return "Mikrofon açılamadı: " + (e && e.message ? e.message : e);
  }

  async function refresh() {
    try { status = await invoke("voice_status"); } catch (e) { status = null; message(e); }
    talk.hidden = auto.hidden = !status || !status.compiled;
    return status;
  }

  // Model download: only when the person presses the button below.
  function offerInstall() {
    const s = status;
    say("Sesle yazmak için yerel ses modeli gerekir (yaklaşık " + mb(s.model_bytes + s.runtime_bytes) +
      ": model " + mb(s.model_bytes) + " + çalışma kitaplığı " + mb(s.runtime_bytes) + "). Bir kez indirilir; sonra internetsiz çalışır, ses hiçbir yere gönderilmez. " +
      "İndirme adresleri: " + (s.hosts || []).join(", ") + ".");
    go.textContent = "Modeli indir"; go.hidden = false; cancelBtn.textContent = "Vazgeç"; cancelBtn.hidden = false;
    go.onclick = startInstall; cancelBtn.onclick = close;
  }
  async function startInstall() {
    go.hidden = true; cancelBtn.textContent = "İndirmeyi iptal et";
    cancelBtn.onclick = () => invoke("voice_install_cancel");
    try { await invoke("voice_install"); } catch (e) { message(e); close(); return; }
    clearInterval(poll);
    poll = setInterval(async () => {
      const s = await refresh();
      if (!s) return;
      const i = s.install || {};
      if (i.running) { say("İndiriliyor: " + (i.artifact || "") + " " + mb(i.received || 0) + " / " + mb(i.total || 0)); return; }
      clearInterval(poll); poll = null;
      if (i.error) { say(i.error); cancelBtn.textContent = "Kapat"; cancelBtn.onclick = close; }
      else if (s.installed) { say("Ses modeli hazır. Tıkla konuş veya basılı tut seçeneklerini kullanın."); setTimeout(() => { if (!take && poll === null) close(); }, 2500); }
    }, 700);
  }

  function current(cur) { return take === cur && !cur.cancelled; }
  function cancelNative(cur) {
    if (cur.epoch !== null && !cur.nativeCancelled) {
      cur.nativeCancelled = true;
      return invoke("voice_cancel", {epoch: cur.epoch}).catch(() => {});
    }
    return Promise.resolve();
  }
  function recording(cur, yes) {
    (cur.mode === "auto" ? auto : talk).classList.toggle("recording", yes);
    if (cur.mode === "auto") auto.setAttribute("aria-pressed", String(yes));
  }

  async function start(mode) {
    if (take || poll !== null) return;
    const id = active, t = id && tabs.get(id);
    if (!t || t.exited) { message("Önce çalışan bir terminal oturumu seçin."); return; }
    const cur = { mode, session: id, epoch: null, ctx: null, stream: null, node: null,
      chain: Promise.resolve(), stopped: false, cancelled: false, timer: null,
      detector: new VoiceSilenceDetector(silence.value) };
    take = cur; // Reserve before the first await (double click / rapid key release).
    close();
    say("Mikrofon hazırlanıyor…");
    cancelBtn.hidden = false; cancelBtn.textContent = "İptal"; cancelBtn.onclick = abort;
    silenceLabel.hidden = mode !== "auto";
    recording(cur, true);
    // Covers permission prompts and devices that never emit PCM as well.
    cur.timer = setTimeout(() => {
      if (!current(cur)) return;
      if (mode === "auto" && !cur.detector.speech) failTake(cur, "Konuşma duyulmadı; yeniden deneyin.");
      else if (cur.node) stop(cur);
      else failTake(cur, "Mikrofon zamanında açılamadı.");
    }, mode === "auto" ? 10000 : 30000);
    try {
      const s = await refresh();
      if (!current(cur)) return;
      if (!s || !s.available) { failTake(cur, s?.error || "Bu bilgisayarda yerel ses tanıma desteklenmiyor."); return; }
      if (!s.installed) {
        await release(cur);
        if (!current(cur)) return;
        take = null; close(); offerInstall(); return;
      }
      cur.epoch = await invoke("voice_begin", { sessionId: id });
      if (!current(cur)) { await cancelNative(cur); return; }
      cur.permissionPending = true;
      try {
        cur.stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: false, noiseSuppression: true, autoGainControl: true } });
      } finally { cur.permissionPending = false; }
      if (!current(cur)) { await release(cur); return; }
      // Native first-use permission may momentarily blur the webview.
      // Never begin capture in the background if focus did not return.
      if (document.visibilityState === "hidden" || (cur.permissionBlurred && !document.hasFocus())) {
        failTake(cur, "Mikrofon izni tamamlandı ancak terminal aktif değil; yeniden deneyin."); return;
      }
      cur.ctx = new AudioContext({ sampleRate: 16000 });
      if (cur.ctx.sampleRate !== 16000) throw new Error("16 kHz mikrofon örnekleme hızı kullanılamıyor.");
      await cur.ctx.audioWorklet.addModule("voice-worklet.js");
      if (!current(cur)) { await release(cur); return; }
      cur.node = new AudioWorkletNode(cur.ctx, "voice-capture");
      cur.source = cur.ctx.createMediaStreamSource(cur.stream);
      cur.source.connect(cur.node);
      cur.node.port.onmessage = ev => {
        if (!current(cur) || cur.stopped) return;
        const f = ev.data;
        if (!(f instanceof Float32Array) || f.length > 32000) {
          failTake(cur, "Mikrofon ses verisi geçersiz."); return;
        }
        const signal = cur.detector.push(f, cur.ctx.sampleRate);
        if (mode === "auto" && signal.noSpeech) {
          failTake(cur, "Konuşma duyulmadı; yeniden deneyin."); return;
        }
        if (mode === "auto" && signal.speech && !cur.speechTimer) {
          // Bound the entire take, including the initial listening time, to
          // 30 seconds from the beginning of actual capture.
          cur.speechTimer = true;
          clearTimeout(cur.timer);
          cur.timer = setTimeout(() => stop(cur), Math.max(0, 30000 - (Date.now() - cur.captureStarted)));
        }
        const pcm = new Int16Array(f.length);
        for (let i = 0; i < f.length; i++) pcm[i] = Math.max(-1, Math.min(1, f[i])) * 32767;
        cur.chain = cur.chain.then(async () => {
          if (!current(cur)) return;
          const l = await invoke("voice_push", new Uint8Array(pcm.buffer), { headers: { "x-voice-epoch": String(cur.epoch) } });
          if (!current(cur) || cur.stopped) return;
          if (l?.full) stop(cur);
          else say("Dinleniyor… " + Math.round(l?.seconds || 0) + " sn" +
             (mode === "auto" ? (signal.speech ? " · sessizlikte durur" : " · konuşmaya başlayın") : " (bırakınca tanınır)"));
        }).catch(() => { if (current(cur)) failTake(cur, "Ses kaydı alınamadı; yeniden deneyin."); });
        // Finish only after the current (trailing silence) block was queued.
        if (mode === "auto" && signal.stop) stop(cur);
      };
      cur.captureStarted = Date.now();
      say(mode === "auto" ? "Dinleniyor… konuşun, sessizlikte otomatik durur (en fazla 30 sn)." :
        "Dinleniyor… basılı tutun, bırakınca tanınır (en fazla 30 sn).");
      if (cur.stopRequested) stop(cur);
    } catch (e) {
      if (current(cur)) failTake(cur, micError(e));
      else await release(cur);
    }
  }

  async function release(cur) {
    cur.stopped = true;
    clearTimeout(cur.timer);
    if (take === cur) recording(cur, false);
    try { cur.node && (cur.node.port.onmessage = null); } catch { /* closing */ }
    try { cur.source && cur.source.disconnect(); } catch { /* closing */ }
    try { cur.node && cur.node.disconnect(); } catch { /* closing */ }
    try { cur.stream && cur.stream.getTracks().forEach(t => t.stop()); } catch { /* closing */ }
    try { cur.ctx && await cur.ctx.close(); } catch { /* closing */ }
  }

  async function failTake(cur, text) {
    if (!current(cur)) return;
    cur.cancelled = true;
    await release(cur);
    await cancelNative(cur);
    if (take !== cur) return;
    take = null; close(); say(text);
    cancelBtn.textContent = "Kapat"; cancelBtn.hidden = false; cancelBtn.onclick = close;
    if (/corrupt_digest|incompatible_model|unsupported_runtime|invalid_pack/.test(text)) {
      go.textContent = "Modeli sil (yeniden indirilebilir)"; go.hidden = false;
      go.onclick = async () => { try { await invoke("voice_remove"); say("Model silindi. Konuş düğmesiyle yeniden indirebilirsiniz."); go.hidden = true; } catch (x) { say(String(x)); } };
    }
  }

  async function stop(cur = take) {
    if (!cur || !current(cur) || cur.stopped) return;
    if (cur.epoch === null || !cur.node) { cur.stopRequested = true; return; }
    if (cur.mode === "auto" && !cur.detector.speech) {
      failTake(cur, "Konuşma duyulmadı; yeniden deneyin."); return;
    }
    await release(cur);
    if (!current(cur)) return;
    silenceLabel.hidden = true;
    say("Tanınıyor…");
    try {
      await cur.chain;
      if (!current(cur)) return;
      const text = await invoke("voice_stop", { epoch: cur.epoch });
      if (!current(cur)) return;
      review(cur, text);
      if (text && cur.mode === "auto") improve(cur, text);
    } catch (e) {
      if (current(cur)) failTake(cur, String(e));
    }
  }

  function review(cur, text) {
    say(text ? "Tanınan metni düzenleyin. “Terminale yaz” yalnızca metni yazar; Enter’a siz basarsınız." : "Konuşma tanınamadı; yeniden deneyin.");
    edit.value = text; edit.hidden = !text; go.hidden = !text; cancelBtn.hidden = false;
    original.hidden = !text; originalText.textContent = text;
    revert.onclick = () => { edit.value = text; edit.focus(); };
    go.textContent = "Terminale yaz (Enter basılmaz)"; cancelBtn.textContent = "İptal";
    go.onclick = async () => {
      if (!current(cur)) return;
      if (active !== cur.session) { say("Seçili terminal oturumu değişti. Metin yalnızca kaydın başladığı oturuma yazılır; iptal edip yeniden kaydedin."); return; }
      go.disabled = true;
      try {
        await invoke("voice_commit", { epoch: cur.epoch, sessionId: cur.session, text: edit.value });
        if (!current(cur)) return;
        take = null; close(); message("Metin terminale yazıldı; göndermek için Enter’a basın.");
        const t = tabs.get(cur.session); if (t) t.term.focus();
      } catch (e) { if (current(cur)) { go.disabled = false; say(String(e)); } }
    };
    cancelBtn.onclick = abort;
    edit.focus();
  }

  async function improve(cur, raw) {
    if (!current(cur)) return;
    say("İç AI modeli hazırlanıyor… Gönderim için yerel onay gerekir. Ham metin korunur.");
    go.disabled = true;
    try {
      const result = await invoke("voice_improve", {epoch: cur.epoch});
      if (!current(cur)) return;
      const c = result?.comparison;
      if (c?.decision === "review_required" && c.original === raw &&
          typeof c.proposal === "string" && c.proposal.trim() && edit.value === raw) {
        edit.value = c.proposal;
        say("AI önerisi hazır. Ham metin ile karşılaştırıp düzenleyin; terminale gönderilmedi.");
      } else {
        say("AI önerisi uygulanmadı. Korunan ifadeler değişmiş olabilir veya metni zaten düzenlediniz; mevcut metin korunuyor.");
      }
    } catch (e) {
      if (current(cur)) say("İç model iyileştiremedi; mevcut metin korunuyor. " + String(e));
    } finally { if (current(cur)) go.disabled = false; }
  }

  async function abort() {
    const cur = take;
    if (!cur) { close(); return; }
    cur.cancelled = true;
    await release(cur);
    await cancelNative(cur);
    if (take === cur) { take = null; close(); }
  }

  silence.addEventListener("change", () => {
    if (take && take.mode === "auto" && !take.stopped) take.detector.silenceMs = Number(silence.value);
  });
  auto.addEventListener("click", () => {
    if (take?.mode === "auto" && !take.stopped) { if (take.node) stop(take); else abort(); }
    else if (!take) start("auto");
  });
  talk.addEventListener("pointerdown", e => { e.preventDefault(); start("hold"); });
  talk.addEventListener("pointerup", () => { if (take?.mode === "hold") stop(take); });
  talk.addEventListener("pointerleave", () => { if (take?.mode === "hold" && !take.stopped) stop(take); });
  talk.addEventListener("pointercancel", () => { if (take?.mode === "hold") abort(); });
  talk.addEventListener("keydown", e => { if ((e.key === " " || e.key === "Enter") && !e.repeat) { e.preventDefault(); start("hold"); } });
  talk.addEventListener("keyup", e => { if ((e.key === " " || e.key === "Enter") && take?.mode === "hold") stop(take); });
  window.addEventListener("keydown", e => {
    if (e.ctrlKey && e.shiftKey && e.code === "Space" && !e.repeat) { e.preventDefault(); start("hold"); }
    if (e.key === "Escape" && take) { e.preventDefault(); abort(); }
  }, true);
  window.addEventListener("keyup", e => { if (e.code === "Space" && take?.mode === "hold") stop(take); }, true);
  window.addEventListener("blur", () => { if (take && !take.stopped) {
    if (take.mode === "hold") stop(take);
    else if (take.permissionPending) take.permissionBlurred = true;
    else abort();
  } });
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden" && take && !take.stopped) abort();
  });
  window.addEventListener("pagehide", () => { if (take) {
    const cur = take; cur.cancelled = true; release(cur); cancelNative(cur);
  } });
  refresh();
})();
