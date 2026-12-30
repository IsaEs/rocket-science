"use strict";
// Push-to-talk voice input. The microphone is read here, recognition runs in the
// native host on this PC (nothing is uploaded), the person edits the text, and
// only then it is typed into the same terminal session. Enter is never sent.
// Shares `invoke`, `$`, `active`, `tabs` and `message` with terminal.js.
(() => {
  const talk = $("voice-talk"), box = $("voice"), info = $("voice-text"), edit = $("voice-edit");
  const go = $("voice-go"), cancelBtn = $("voice-cancel");
  let status = null, take = null, poll = null, busy = false;
  const mb = n => Math.round(n / 1048576) + " MB";
  const say = t => { info.textContent = t; box.hidden = false; };
  const close = () => { box.hidden = true; edit.hidden = go.hidden = cancelBtn.hidden = true; edit.value = ""; info.textContent = ""; };

  function micError(e) {
    const n = e && e.name;
    if (n === "NotAllowedError" || n === "SecurityError") return "Mikrofon izni verilmedi. Windows Ayarlar › Gizlilik › Mikrofon bölümünden masaüstü uygulamalarına izin verin. VDI kullanıyorsanız oturumda ses/mikrofon yönlendirmesi açık olmalı.";
    if (n === "NotFoundError" || n === "OverconstrainedError") return "Mikrofon bulunamadı. VDI'da ses cihazı yönlendirmesi kapalı olabilir; bir mikrofon takılı ve seçili olmalı.";
    if (n === "NotReadableError") return "Mikrofon başka bir uygulama tarafından kullanılıyor.";
    return "Mikrofon açılamadı: " + (e && e.message ? e.message : e);
  }

  async function refresh() {
    try { status = await invoke("voice_status"); } catch (e) { status = null; message(e); }
    talk.hidden = !status || !status.compiled;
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
      clearInterval(poll);
      if (i.error) { say(i.error); cancelBtn.textContent = "Kapat"; cancelBtn.onclick = close; }
      else if (s.installed) { say("Ses modeli hazır. Konuş düğmesini basılı tutun."); setTimeout(close, 2500); }
    }, 700);
  }

  async function start() {
    if (busy || take) return;
    const id = active, t = id && tabs.get(id);
    if (!t || t.exited) { message("Önce çalışan bir terminal oturumu seçin."); return; }
    if (!(await refresh())) return;
    if (!status.available) { say(status.error || "Bu bilgisayarda yerel ses tanıma desteklenmiyor."); return; }
    if (!status.installed) { offerInstall(); return; }
    busy = true;
    const cur = { session: id, epoch: null, ctx: null, stream: null, node: null, chain: Promise.resolve(), full: false, stopped: false };
    try {
      cur.epoch = await invoke("voice_begin", { sessionId: id });
      take = cur;
      cur.stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: false, noiseSuppression: true, autoGainControl: true } });
      cur.ctx = new AudioContext({ sampleRate: 16000 });
      await cur.ctx.audioWorklet.addModule("voice-worklet.js");
      cur.node = new AudioWorkletNode(cur.ctx, "voice-capture");
      cur.ctx.createMediaStreamSource(cur.stream).connect(cur.node);
      cur.node.port.onmessage = ev => {
        if (cur.stopped) return;
        const f = ev.data, pcm = new Int16Array(f.length);
        for (let i = 0; i < f.length; i++) pcm[i] = Math.max(-1, Math.min(1, f[i])) * 32767;
        cur.chain = cur.chain.then(() => invoke("voice_push", new Uint8Array(pcm.buffer), { headers: { "x-voice-epoch": String(cur.epoch) } }))
          .then(l => { if (l && l.full && !cur.full) { cur.full = true; stop(); } else say("Dinleniyor… " + Math.round(l.seconds) + " sn (bırakınca tanınır)"); })
          .catch(e => { message(e); });
      };
      talk.classList.add("recording");
      say("Dinleniyor… basılı tutun, bırakınca tanınır (en fazla 30 sn).");
      if (cur.stopRequested) stop();
    } catch (e) {
      const m = e && e.name ? micError(e) : String(e);
      await release(cur);
      if (take === cur) take = null;
      invoke("voice_cancel").catch(() => {});
      say(m);
      cancelBtn.textContent = "Kapat"; cancelBtn.hidden = false; cancelBtn.onclick = close;
    } finally { busy = false; }
  }

  async function release(cur) {
    cur.stopped = true;
    talk.classList.remove("recording");
    try { cur.stream && cur.stream.getTracks().forEach(t => t.stop()); } catch { /* closing */ }
    try { cur.ctx && await cur.ctx.close(); } catch { /* closing */ }
  }

  async function stop() {
    const cur = take;
    if (!cur) return;
    if (cur.epoch === null || !cur.node) { cur.stopRequested = true; return; }
    if (cur.stopped) return;
    await release(cur);
    say("Tanınıyor…");
    try {
      await cur.chain;
      const text = await invoke("voice_stop", { epoch: cur.epoch });
      review(cur, text);
    } catch (e) {
      take = null;
      say(String(e));
      cancelBtn.textContent = "Kapat"; cancelBtn.hidden = false; cancelBtn.onclick = close;
      if (/corrupt_digest|incompatible_model|unsupported_runtime|invalid_pack/.test(String(e))) {
        go.textContent = "Modeli sil (yeniden indirilebilir)"; go.hidden = false;
        go.onclick = async () => { try { await invoke("voice_remove"); say("Model silindi. Konuş düğmesiyle yeniden indirebilirsiniz."); go.hidden = true; } catch (x) { say(String(x)); } };
      }
    }
  }

  function review(cur, text) {
    say(text ? "Tanınan metni düzenleyin. “Terminale yaz” yalnızca metni yazar; Enter’a siz basarsınız." : "Konuşma tanınamadı; yeniden deneyin.");
    edit.value = text; edit.hidden = !text; go.hidden = !text; cancelBtn.hidden = false;
    go.textContent = "Terminale yaz (Enter basılmaz)"; cancelBtn.textContent = "İptal";
    go.onclick = async () => {
      if (active !== cur.session) { say("Seçili terminal oturumu değişti. Metin yalnızca kaydın başladığı oturuma yazılır; iptal edip yeniden kaydedin."); return; }
      try {
        await invoke("voice_commit", { epoch: cur.epoch, sessionId: active, text: edit.value });
        take = null; close(); message("Metin terminale yazıldı; göndermek için Enter’a basın.");
        const t = tabs.get(cur.session); if (t) t.term.focus();
      } catch (e) { say(String(e)); }
    };
    cancelBtn.onclick = abort;
    edit.focus();
  }

  async function abort() {
    const cur = take; take = null;
    if (cur) await release(cur);
    invoke("voice_cancel").catch(() => {});
    close();
  }

  talk.addEventListener("pointerdown", e => { e.preventDefault(); start(); });
  talk.addEventListener("pointerup", stop);
  talk.addEventListener("pointerleave", () => { if (take && !take.stopped) stop(); });
  talk.addEventListener("keydown", e => { if ((e.key === " " || e.key === "Enter") && !e.repeat) { e.preventDefault(); start(); } });
  talk.addEventListener("keyup", e => { if (e.key === " " || e.key === "Enter") stop(); });
  window.addEventListener("keydown", e => { if (e.ctrlKey && e.shiftKey && e.code === "Space" && !e.repeat) { e.preventDefault(); start(); } }, true);
  window.addEventListener("keyup", e => { if (e.code === "Space" && take) stop(); }, true);
  edit.addEventListener("keydown", e => { if (e.key === "Escape") abort(); });
  window.addEventListener("blur", () => { if (take && !take.stopped) stop(); });
  refresh();
})();
