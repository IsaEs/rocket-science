// A local review workspace. The optional Windows-native send requires an OS
// confirmation. No terminal dispatch, issue context or persistence.
type AiReviewDraft = { original: string; protected: string[] };
type AiReviewOccurrence = { kind: string; exact: string };
type AiReviewPrepared = {
  schema_version: number; revision: string; original: string; explicit_protected: string[];
  outbound_text: string; outbound_sha256: string; possible_credential: boolean;
  human_review_required: boolean; protected_occurrences: AiReviewOccurrence[]; limitations: string[];
};
type AiReviewTarget = {
  schema_version: number; config_identity: string; requested_model: string;
  canonical_endpoint: string; token_env: string; text_chat_enabled: boolean;
  draft_revision: string; outbound_sha256: string; target_sha256: string;
};
type AiReviewComparison = {
  schema_version: number; revision: string; original: string; proposal: string;
  decision: "review_required" | "blocked"; human_review_required: boolean; unchanged: boolean;
  diff: { original_changed: {start: number; end: number}; proposal_changed: {start: number; end: number} };
  original_protected: AiReviewOccurrence[]; proposal_protected: AiReviewOccurrence[] | null;
  count_changes: {anchor: AiReviewOccurrence; original_count: number; proposal_count: number}[];
  protected_sequence_changed: boolean | null; blocked_reasons: string[]; limitations: string[];
};
type AiReviewImprovement = { requested_model: string; comparison: AiReviewComparison };
type AiReviewAction = "prepare" | "compare" | "target";
type AiReviewInvoke = (command: string, args: Record<string, unknown>) => Promise<unknown>;

function aiReviewInvoke(): AiReviewInvoke | undefined {
  return (window as Window & { __TAURI__?: { core?: { invoke?: AiReviewInvoke } } }).__TAURI__?.core?.invoke;
}

const aiReviewDigest = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
// UTF-8 always uses at least one byte per UTF-16 code unit. Refuse large
// pasted data before allocating an encoded buffer; never silently truncate.
const aiReviewBytes = (value: string, limit: number): number =>
  value.length > limit ? limit + 1 : new TextEncoder().encode(value).byteLength;
const AI_REVIEW_TEXT_LIMIT = 16 * 1024;
const AI_REVIEW_JSON_LIMIT = 192 * 1024;
const AI_REVIEW_ANCHOR_LIMIT = 32;
const AI_REVIEW_ANCHOR_BYTES = 256;

function aiReviewTargetMatches(p: AiReviewPrepared, t: AiReviewTarget, choice: string | null): boolean {
  return t.schema_version === 1 && t.text_chat_enabled === true && aiReviewDigest(t.config_identity)
    && aiReviewDigest(t.target_sha256) && t.draft_revision === p.revision && t.outbound_sha256 === p.outbound_sha256
    && typeof t.canonical_endpoint === "string" && t.canonical_endpoint.startsWith("https://")
    && typeof t.requested_model === "string" && /^[A-Za-z0-9_.:/-]{1,512}$/.test(t.requested_model)
    && (choice === null || t.requested_model === choice)
    && typeof t.token_env === "string" && /^[A-Za-z_][A-Za-z0-9_]{0,127}$/.test(t.token_env);
}

function aiReviewSameTarget(a: AiReviewTarget, b: AiReviewTarget): boolean {
  return a.target_sha256 === b.target_sha256 && a.config_identity === b.config_identity
    && a.requested_model === b.requested_model && a.canonical_endpoint === b.canonical_endpoint
    && a.token_env === b.token_env && a.draft_revision === b.draft_revision
    && a.outbound_sha256 === b.outbound_sha256;
}

// The local Rust selector returns these fixed preflight messages. Match only
// exact known errors and never display raw IPC/config/provider error strings.
function aiReviewTargetHint(error: unknown): string {
  const message = typeof error === "string" ? error : error instanceof Error ? error.message : "";
  switch (message) {
    case "Prompt model configuration could not be loaded":
      return "Kayıtlı Hangar ayarı okunamadı veya doğrulanamadı. Ayarlar ekranında kaydet ve doğrula.";
    case "Text chat is disabled; enable [agent.ai] text_chat_enabled explicitly":
      return "Metin sohbeti kapalı. Kayıtlı [agent.ai] ayarında text_chat_enabled seçeneğini kontrol et.";
    case "Text chat model is not configured":
      return "Model bulunamadı. Model adını [[agent.ai.models]] kaydıyla birebir eşleştir veya geçerli varsayılan modeli tanımla.";
    case "Text chat model configuration is invalid or ambiguous":
      return "Model kaydı geçersiz veya birden fazla eşleşiyor. Tekil model adı ve token_env ortam değişkeni adını kontrol et (token değeri değil).";
    case "Text chat requires a configured HTTPS base URL without credentials, query or fragment":
      return "[agent.ai] base_url geçerli HTTPS temel adresi olmalı; kimlik bilgisi, sorgu veya parça içermemeli.";
    default:
      return "Kayıtlı AI ayarını ve taslağı kontrol et; ayrıntılı aşama bilgisi için Output ekranında AI kanalına bak.";
  }
}

async function renderPromptReview(): Promise<void> {
  const mount = view;
  const invoke = aiReviewInvoke();
  const nativeSendAvailable = !!invoke && /Windows/i.test(navigator.userAgent);
  const title = h("h2", {textContent:"AI · Yazılı prompt çalışma alanı"});
  const intro = h("p",{class:"muted",textContent:"Yalnız elle girilen metni incele. Jira, dosyalar, terminal geçmişi veya seçili oturum okunmaz. Model sonucu bir öneridir, onay veya komut değildir."});
  const availability = h("p", {class:"muted small",textContent:invoke
    ? "Hazırlık, hedef önizleme ve karşılaştırma yerel çalışır. Windows masaüstünde yalnız bir yerel sistem onayıyla modele gönder; uzun metinlerde CLI yolunu kullan."
    : "Yerel önizleme için Hangar masaüstünü aç. Tarayıcıda bu işlemler ve ağ gönderimi kapalı."});
  const original = h("textarea", {rows:8, spellcheck:false, autocomplete:"off", ariaLabel:"Orijinal prompt", placeholder:"İyileştirmek istediğin metni buraya gir."});
  const anchors = h("textarea", {rows:3, spellcheck:false, autocomplete:"off", ariaLabel:"Korunacak ifadeler", placeholder:"Her satıra bir birebir korunacak ifade"});
  const model = h("input", {type:"text", spellcheck:false, autocomplete:"off", ariaLabel:"Model adı", placeholder:"Boş: yapılandırılmış varsayılan model"});
  const proposal = h("textarea", {rows:8, spellcheck:false, autocomplete:"off", ariaLabel:"Önerilen prompt", placeholder:"Herhangi bir kaynaktan aldığın öneriyi elle yapıştır."});
  const status = h("p", {role:"status", class:"muted small"});
  const targetStatus = h("p", {role:"status", class:"muted small", hidden:true});
  const targetHelp = h("p", {id:"prompt-target-help", class:"muted small"});
  const draftOut = h("div", {class:"ai-review-result"});
  const targetOut = h("div", {class:"ai-review-result"});
  const compareOut = h("div", {class:"ai-review-result"});
  const exportOut = h("div", {class:"ai-review-result"});
  const prepare = h("button", {type:"button",textContent:"Yerel önizle"});
  const targetBtn = h("button", {type:"button",textContent:"Model hedefini önizle"});
  targetBtn.setAttribute("aria-describedby", "prompt-target-help");
  const compareBtn = h("button", {type:"button",textContent:"Yerel karşılaştır"});
  const exportBtn = h("button", {type:"button",textContent:"CLI istek JSON'unu hazırla"});
  const improveBtn = h("button", {type:"button",class:"primary",textContent:"Modelden iyileştirme iste"});
  const cancel = h("button", {type:"button",textContent:"Önizlemeyi iptal et"});
  const clear = h("button", {type:"button",textContent:"Temizle"});
  const reviewed = h("input", {type:"checkbox"});
  const reviewLabel = h("label", {class:"ai-review-consent"}, reviewed,
    "Tam gönderilecek metni ve bu model hedefini inceledim. Gönderim ayrı onay gerektirir.");
  let epoch = 0;
  let pending = false;
  let sending = false;
  let prepared: AiReviewPrepared | null = null;
  let target: AiReviewTarget | null = null;
  let draft: AiReviewDraft | null = null;

  function currentDraft(): AiReviewDraft {
    return {original:original.value, protected:anchors.value.split(/\r?\n/).filter(line=>line.length>0)};
  }
  function choice(): string | null { return model.value === "" ? null : model.value; }
  function statusText(message: string, area: "draft" | "target" = "draft"): void {
    status.textContent = area === "draft" ? message : "";
    targetStatus.textContent = area === "target" ? message : "";
    targetStatus.hidden = area !== "target";
  }
  function targetFailure(error: unknown): void {
    resetTarget();
    statusText("Model hedefi doğrulanamadı; modele ağ isteği gönderilmedi. " + aiReviewTargetHint(error), "target");
  }
  function alive(ticket: number): boolean { return ticket === epoch && status.isConnected && mount.contains(status); }
  function textLimit(text: string): boolean {
    return aiReviewBytes(text,AI_REVIEW_TEXT_LIMIT)<=AI_REVIEW_TEXT_LIMIT
      && text.split(/\r?\n/).length-(text.endsWith("\n")?1:0)<=512;
  }
  function anchorsLimit(): boolean {
    // Cheap whole-field bound precedes even splitting a huge pasted value.
    if(anchors.value.length>AI_REVIEW_ANCHOR_LIMIT*(AI_REVIEW_ANCHOR_BYTES+2))return false;
    const lines=anchors.value.split(/\r?\n/).filter(line=>line.length>0);
    return lines.length<=AI_REVIEW_ANCHOR_LIMIT
      && lines.every(line=>aiReviewBytes(line,AI_REVIEW_ANCHOR_BYTES)<=AI_REVIEW_ANCHOR_BYTES);
  }
  function controls(): void {
    const valid = textLimit(original.value) && anchorsLimit() && original.value.trim() !== "";
    const busy = pending || sending;
    prepare.disabled = !invoke || busy || !valid;
    targetBtn.disabled = !invoke || busy || !prepared || prepared.possible_credential || aiReviewBytes(model.value,512)>512;
    const help = !invoke ? "Hedef önizleme yalnız masaüstünde kullanılabilir."
      : !prepared ? "Önce Taslak bölümünde Yerel önizle işlemini tamamla."
      : prepared.possible_credential ? "Taslakta olası kimlik bilgisi var; metinden çıkar ve yeniden önizle."
      : aiReviewBytes(model.value,512)>512 ? "Model adını 512 UTF-8 bayt veya altına indir."
      : "";
    targetHelp.textContent=help;
    targetHelp.hidden=!help;
    compareBtn.disabled = !invoke || busy || !prepared || !textLimit(proposal.value) || !proposal.value.trim();
    reviewed.disabled = busy || !prepared || !target || prepared.possible_credential;
    exportBtn.disabled = reviewed.disabled || !reviewed.checked;
    // Backend repeats limits independently; UI gives a clear CLI fallback.
    const compact = original.value.length <= 768 && original.value.split(/\r?\n/).length <= 10;
    improveBtn.disabled = !nativeSendAvailable || exportBtn.disabled || !compact;
    for(const field of [original, anchors, model, proposal]) field.disabled = sending;
    clear.disabled = sending;
    cancel.disabled = !pending || sending;
  }
  function resetExport(): void { reviewed.checked=false; exportOut.replaceChildren(); }
  function resetTarget(): void { target=null; targetOut.replaceChildren(); resetExport(); }
  function resetDraft(): void {
    prepared=null; draft=null; draftOut.replaceChildren(); compareOut.replaceChildren(); resetTarget();
  }
  function invalidate(message: string, area: "draft" | "target" = "draft"): void { ++epoch; pending=false; statusText(message, area); controls(); }
  function textBlock(text: string): HTMLElement { return h("pre",{class:"ai-review-text",textContent:text}); }
  function detailText(label: string, value: string): HTMLElement {
    return h("p",{class:"small"},h("strong",{textContent:label+" · "}),h("span",{textContent:value}));
  }
  function occurrenceList(rows: AiReviewOccurrence[]): HTMLElement {
    const list = h("ul",{class:"ai-review-anchors"});
    for (const item of rows) list.append(h("li",{},h("span",{class:"muted small",textContent:item.kind}),textBlock(item.exact)));
    return h("details",{},h("summary",{textContent:`Korunan gözlemler (${rows.length})`}),list);
  }
  function drawPrepared(p: AiReviewPrepared): void {
    draftOut.replaceChildren(
      h("h3",{textContent:"Tam gönderim önizlemesi (yerel)"}),
      detailText("Taslak revizyonu",p.revision),
      detailText("Gönderim SHA256",p.outbound_sha256),
      p.possible_credential
        ? h("p",{class:"warn",textContent:"Olası kimlik bilgisi tespit edildi. Model hedefi ve gönderim kapalı. Metinden çıkar."})
        : h("p",{class:"muted small",textContent:"Bu tam içerik yalnız açık gönderim onayıyla gönderilir. Bilinmeyen hassas içerikleri de kendin kontrol et."}),
      textBlock(p.outbound_text), occurrenceList(p.protected_occurrences),
      h("p",{class:"muted small",textContent:"Korunan sözdizimi anlam eşitliğini kanıtlamaz. Düz servis adlarını ayrıca belirt."}),
    );
  }
  function drawTarget(t: AiReviewTarget): void {
    targetOut.replaceChildren(
      h("h3",{textContent:"Yerel model hedefi · ağa gidilmedi"}),
      detailText("Model",t.requested_model),detailText("HTTPS hedefi",t.canonical_endpoint),
      detailText("Ortam değişkeni adı (değer değil)",t.token_env),
      detailText("Yapılandırma yolu kimliği",t.config_identity),
      detailText("Hedef SHA256",t.target_sha256),
      h("p",{class:"muted small",textContent:"Model, hedef, yapılandırma yolu veya taslak değişirse eski gönderim reddedilir. Gerçek bağlantı bu önizlemede doğrulanmaz."}),
    );
  }
  function drawComparison(c: AiReviewComparison): void {
    const blocked = c.decision==="blocked";
    compareOut.replaceChildren(
      h("h3",{textContent:blocked?"Bloke · korunan içerik değişti":"İnsan incelemesi gerekli"}),
      h("p",{class:blocked?"warn":"muted small",textContent:blocked
        ? "Bu öneriyi kabul etme: korunan içerik veya güvenlik gözlemi değişti."
        : c.unchanged?"Metin aynı. Yine de bu otomatik onay değildir.":"Tanınan korunan içerikler eşleşiyor; anlam ve niyeti ayrıca kontrol et."}),
      ...c.blocked_reasons.map(reason=>h("p",{class:"small",textContent:reason})),
      h("div",{class:"ai-review-pair"},
        h("section",{},h("strong",{textContent:"Orijinal"}),textBlock(c.original)),
        h("section",{},h("strong",{textContent:"Öneri · henüz onaylanmadı"}),textBlock(c.proposal))),
      detailText("Korunan sıra",c.protected_sequence_changed===null?"Bilinmiyor":c.protected_sequence_changed?"Değişti":"Aynı"),
      ...c.count_changes.map(change=>h("p",{class:"small"},textBlock(change.anchor.exact),
        h("span",{textContent:`Orijinal ${change.original_count} → öneri ${change.proposal_count}` }))),
      h("p",{class:"muted small",textContent:"Bu model önerisi otomatik gönderilmez, kopyalanmaz veya terminale uygulanmaz."}),
    );
  }
  async function local<T>(action: AiReviewAction, value: unknown, selected: string | null = null): Promise<T> {
    if(!invoke) throw new Error("Yerel masaüstü gerekli");
    const input = JSON.stringify(value);
    if(aiReviewBytes(input,AI_REVIEW_JSON_LIMIT)>AI_REVIEW_JSON_LIMIT) throw new Error("Girdi sınırı aşıldı");
    return await invoke("prompt_review_native", {action,input,model:selected}) as T;
  }
  async function run(work: (ticket: number)=>Promise<void>, area: "draft" | "target" = "draft"): Promise<void> {
    if(sending)return;
    const ticket=++epoch;
    pending=true; statusText("Yerel inceleme sürüyor…",area); controls();
    try { await work(ticket); }
    catch (error) {
      if(alive(ticket)) {
        if(area === "target")targetFailure(error);
        else statusText("Yerel inceleme yapılamadı. Metin sınırlarını, birebir korunan ifadeleri ve kayıtlı AI ayarını kontrol et.");
      }
    }
    finally { if(alive(ticket)){pending=false;controls();} }
  }
  original.addEventListener("input",()=>{resetDraft();invalidate(textLimit(original.value)?"Taslak değişti. Yeniden önizle.":"Orijinal prompt sınırı aşıldı (16 KiB / 512 satır). Metin kesilmedi.");});
  anchors.addEventListener("input",()=>{resetDraft();invalidate(anchorsLimit()?"Korunan ifadeler değişti. Yeniden önizle.":"Korunan ifadeler sınırı aşıldı (32 satır, her biri 256 UTF-8 bayt). Metin kesilmedi.");});
  model.addEventListener("input",()=>{resetTarget();invalidate(aiReviewBytes(model.value,512)<=512?"Model değişti. Hedefi yeniden önizle.":"Model adı 512 UTF-8 bayt sınırını aştı. Metin kesilmedi.","target");});
  proposal.addEventListener("input",()=>{compareOut.replaceChildren();invalidate(textLimit(proposal.value)?"Öneri değişti. Yeniden karşılaştır.":"Öneri sınırı aşıldı (16 KiB / 512 satır). Metin kesilmedi.");});
  reviewed.addEventListener("change",()=>{exportOut.replaceChildren();controls();});
  cancel.addEventListener("click",()=>{resetDraft();invalidate("Önizleme iptal edildi. Geç sonuçlar gösterilmeyecek.");});
  clear.addEventListener("click",()=>{
    original.value=anchors.value=model.value=proposal.value="";
    resetDraft();invalidate("Metinler temizlendi.");
  });
  prepare.addEventListener("click",()=>void run(async ticket=>{
    resetDraft();
    const snapshot=currentDraft();
    const p=await local<AiReviewPrepared>("prepare",snapshot);
    if(!alive(ticket))return;
    if(p.schema_version!==1 || p.human_review_required!==true || !aiReviewDigest(p.revision)
      || !aiReviewDigest(p.outbound_sha256) || p.original!==snapshot.original
      || JSON.stringify(p.explicit_protected)!==JSON.stringify(snapshot.protected)
      || typeof p.outbound_text!=="string" || aiReviewBytes(p.outbound_text,64*1024)>64*1024
      || typeof p.possible_credential!=="boolean" || !Array.isArray(p.protected_occurrences)) throw new Error("Invalid local preview");
    draft=snapshot;prepared=p;drawPrepared(p);statusText("Yerel önizleme hazır.");
  }));
  targetBtn.addEventListener("click",()=>void run(async ticket=>{
    const p=prepared,d=draft,selected=choice();
    resetTarget();
    if(!p||!d||p.possible_credential)return;
    const t=await local<AiReviewTarget>("target",d,selected);
    if(!alive(ticket))return;
    if(!aiReviewTargetMatches(p,t,selected))throw new Error("Invalid target preview");
    target=t;drawTarget(t);statusText("Model hedefi hazır. Her iki önizlemeyi incele.","target");
  },"target"));
  compareBtn.addEventListener("click",()=>void run(async ticket=>{
    const p=prepared,d=draft,value=proposal.value;
    compareOut.replaceChildren();
    if(!p||!d)return;
    const c=await local<AiReviewComparison>("compare",{draft:d,expected_revision:p.revision,proposal:value});
    if(!alive(ticket))return;
    if(c.schema_version!==1||c.human_review_required!==true||c.revision!==p.revision||c.original!==d.original
      ||c.proposal!==value||!["blocked","review_required"].includes(c.decision)
      ||!Array.isArray(c.blocked_reasons)||!Array.isArray(c.count_changes))throw new Error("Invalid comparison");
    drawComparison(c);statusText(c.decision==="blocked"?"Öneri bloke.":"Karşılaştırma hazır. İnsan incelemesi gerekli.");
  }));
  improveBtn.addEventListener("click",()=>{
    const p=prepared,d=draft,t=target,selected=choice();
    if(sending || improveBtn.disabled || !p || !d || !t || !reviewed.checked || p.possible_credential)return;
    sending=true;
    const ticket=++epoch;
    pending=true;
    resetExport(); compareOut.replaceChildren();
    statusText("Gönderim için hedef yeniden doğrulanıyor…","target");controls();
    void (async()=>{
      let sendInvoked=false;
      try{
        const fresh=await local<AiReviewTarget>("target",d,selected);
        if(!alive(ticket))return;
        if(!aiReviewTargetMatches(p,fresh,selected)||!aiReviewSameTarget(t,fresh)){
          resetTarget();statusText("Model hedefi değişti. Hedefi yeniden önizle ve incele.","target");return;
        }
        // Native independently derives all digests and the full original,
        // displays the human OS confirmation, and rechecks config afterwards.
        const input=JSON.stringify({draft:d,expected_revision:p.revision,expected_outbound_sha256:p.outbound_sha256,expected_target_sha256:t.target_sha256});
        if(!invoke || aiReviewBytes(input,AI_REVIEW_JSON_LIMIT)>AI_REVIEW_JSON_LIMIT)throw new Error("Invalid native input");
        statusText("Sistem onayını bekliyor; onaylanırsa tek model isteği gönderilir.","target");
        // Only after invoking this boundary might an approved network send
        // have occurred. Earlier target-recheck failures are strictly local.
        sendInvoked=true;
        const result=await invoke("prompt_improve_native",{input,model:selected}) as AiReviewImprovement;
        if(!alive(ticket))return;
        const c=result.comparison;
        if(result.requested_model!==t.requested_model || !c || c.schema_version!==1 || c.human_review_required!==true
          || c.revision!==p.revision || c.original!==d.original || typeof c.proposal!=="string" || !textLimit(c.proposal)
          || !["blocked","review_required"].includes(c.decision) || !Array.isArray(c.blocked_reasons) || !Array.isArray(c.count_changes))
          throw new Error("Invalid native proposal");
        proposal.value=c.proposal;
        drawComparison(c);
        statusText(c.decision==="blocked"?"Model önerisi bloke; kullanma.":"Model önerisi hazır. İnsan incelemesi gerekli.","target");
      }catch(error){
        if(alive(ticket)) {
          if(sendInvoked)statusText("Model isteği reddedildi, tamamlanamadı veya yanıt doğrulanamadı. Onay verildiyse veri ulaşmış olabilir. Otomatik yeniden deneme yok. Aşama ve hata sınıfı için Output ekranında AI kanalına bak.","target");
          else targetFailure(error);
        }
      }finally{
        if(status.isConnected && mount.contains(status)){sending=false;pending=false;controls();}
      }
    })();
  });
  exportBtn.addEventListener("click",()=>void run(async ticket=>{
    const p=prepared,d=draft,t=target,selected=choice();
    exportOut.replaceChildren();
    if(!p||!d||!t||!reviewed.checked||p.possible_credential)return;
    // Read the current configured destination again. The eventual CLI also
    // reconstructs all three digests from its own immutable config snapshot.
    const fresh=await local<AiReviewTarget>("target",d,selected);
    if(!alive(ticket))return;
    if(!aiReviewTargetMatches(p,fresh,selected)||!aiReviewSameTarget(t,fresh)){
      resetTarget();statusText("Model hedefi değişti. Hedefi yeniden önizle ve incele.","target");return;
    }
    const body=JSON.stringify({draft:d,expected_revision:p.revision,expected_outbound_sha256:p.outbound_sha256,expected_target_sha256:t.target_sha256},null,2);
    const json=h("textarea",{rows:7,readOnly:true,spellcheck:false,autocomplete:"off",value:body,ariaLabel:"CLI istek JSON"});
    const copy=h("button",{type:"button",textContent:"JSON'u kopyala"});
    copy.addEventListener("click",async()=>{
      const copiedAt=epoch;
      try{
        if(!navigator.clipboard)throw new Error("Clipboard unavailable");
        await navigator.clipboard.writeText(json.value);
        if(alive(copiedAt))statusText("JSON kopyalandı. Yalnız kendin dosyaya kaydet ve komutu çalıştır.","target");
      }catch{
        if(alive(copiedAt)){json.focus();json.select();statusText("JSON seçildi. Ctrl+C ile kopyala.","target");}
      }
    });
    exportOut.append(
      h("h3",{textContent:"Elle CLI adımı · gönderilmedi"}),
      h("p",{class:"muted small",textContent:"JSON'u UTF-8 improve.json olarak kaydet. Ayarlar ekranındaki aynı Hangar ayar dosyasının tam yolunu kullan. Bu dosya hassas olabilir; saklama/silme sana ait. Açık --send olmadan gönderim yok."}),
      json,copy,
      textBlock(`ted agent prompt improve --config "<aynı Hangar ayar dosyası>" --model=${t.requested_model} --send < improve.json`),
      h("p",{class:"small",textContent:"PowerShell'de UTF-8 dosya yönlendirmesi için cmd /d /c kullan veya cmd terminalinde çalıştır. Çıktıdaki comparison.proposal metnini elle yukarıya yapıştırıp karşılaştır. Hedef değişirse komut reddedilir; yeniden önizle."}),
    );
    statusText("CLI JSON hazır. Hiçbir veri modele gönderilmedi.","target");
  },"target"));
  mount.replaceChildren(title,intro,availability,
    h("section",{class:"card ai-review-card"},h("h3",{textContent:"1 · Taslak"}),
      h("label",{},h("strong",{textContent:"Orijinal prompt"}),original),
      h("label",{},h("span",{textContent:"Korunacak ifadeler (isteğe bağlı; en çok 32 satır, 256 UTF-8 bayt/satır)"}),anchors),
      h("div",{class:"bar"},prepare,cancel,clear),status,draftOut),
    h("section",{class:"card ai-review-card"},h("h3",{textContent:"2 · İsteğe bağlı model hedefi"}),
      h("label",{},h("span",{textContent:"Yapılandırılmış model adı (birebir)"}),model),
      targetBtn,targetHelp,targetStatus,targetOut,reviewLabel,
      h("div",{class:"bar"},improveBtn,exportBtn),
      h("p",{class:"muted small",textContent:"Windows masaüstünde kısa metinler (en çok 768 karakter / 10 satır) için sistem onayı; daha uzun metinlerde açık CLI adımı. Bir istek, otomatik tekrar yok."}),exportOut),
    h("section",{class:"card ai-review-card"},h("h3",{textContent:"3 · Öneriyi karşılaştır (model gerekmez)"}),
      h("label",{},h("span",{textContent:"Önerilen prompt (16 KiB / 512 satır)"}),proposal),compareBtn,compareOut),
    h("details",{class:"card"},h("summary",{textContent:"Serbest metin sohbeti · mevcut CLI"}),
      h("p",{textContent:"Yalnız kayıtlı HTTPS kurumsal model; varsayılan kapalı. Serbest sohbet için metnini kendin gözden geçirip UTF-8 dosyaya kaydet; aynı ayarı ve model adını seç."}),
      textBlock('ted agent chat --config "<Hangar ayar dosyası>" --model <model> --send < reviewed-prompt.txt'),
      h("p",{class:"muted small",textContent:"Yanıt yalnız metin. Araç, terminal, Jira veya başka işlem otomatik çalışmaz."})));
  controls();
}
