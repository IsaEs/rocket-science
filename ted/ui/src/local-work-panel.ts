// Local advisory projections. These UI panels consume the same Rust read
// models as CLI/MCP; they do not derive authority, request remote evidence,
// or launch an operation. All data is rendered as text, never HTML.
const LOCAL_UNKNOWN = "Bilinmiyor";
type LocalProjection = Record<string, unknown>;

function localRecord(value: unknown): LocalProjection {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Yerel kayıt biçimi doğrulanamadı.");
  return value as LocalProjection;
}
function localRows(value: unknown, limit: number): LocalProjection[] {
  if (!Array.isArray(value) || value.length > limit) throw new Error("Yerel kayıt kapsamı doğrulanamadı.");
  return value.map(localRecord);
}
function localCount(value: unknown): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new Error("Yerel kayıt sayısı doğrulanamadı.");
  return value;
}
function localText(value: unknown): string {
  return typeof value === "string" && value.length > 0 && value.length <= 512 ? value : LOCAL_UNKNOWN;
}
function localRevision(value: unknown): string {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? String(value) : LOCAL_UNKNOWN;
}
function localDigest(value: unknown): string {
  return typeof value === "string" && /^[a-f0-9]{64}$/.test(value) ? value : LOCAL_UNKNOWN;
}
function localKey(value: unknown): value is string {
  return typeof value === "string" && value.length <= 80 && /^[A-Z][A-Z0-9]*-[1-9][0-9]*$/.test(value);
}
function localLabel(value: unknown, labels: Record<string, string>): string {
  return typeof value === "string" && Object.prototype.hasOwnProperty.call(labels, value) ? labels[value] : LOCAL_UNKNOWN;
}
const LOCAL_SOURCE_LABELS: Record<string, string> = {
  recorded: "Kayıt okundu · canlı doğrulanmadı", missing: "Yerel kayıt yok",
  unavailable: "Kayıt erişilemiyor", oversized: "Kayıt sınırı aşıldı",
  changed: "Okuma sırasında değişti", invalid: "Kayıt geçersiz",
};
const LOCAL_COVERAGE_LABELS: Record<string, string> = {
  recorded_scope: "Kayıt kapsamı", partial: "Eksik / belirsiz kapsam", oversized: "Sınır aşıldı · satırlar gösterilmedi",
};
const LOCAL_ANALYSIS_LABELS: Record<string, string> = {
  current_recorded: "Yerel onay revizyonu eşleşiyor", missing: "Yerel analiz/onay yok",
  draft: "Yerel taslak", unapproved: "Onay kaydı yok", incomplete: "Eksik taslak / soru çözümü", stale: "Onay revizyonu eski",
  ambiguous: "Belirsiz kayıt", invalid: "Geçersiz kayıt",
};
const LOCAL_BINDING_LABELS: Record<string, string> = {
  current_recorded: "Yerel bağ eşleşiyor", planning_only: "Sadece plan", incomplete: "Kimlik eksik",
  mismatch: "Kimlik uyuşmuyor", needs_review: "Bağ incelemesi gerekli", ambiguous: "Belirsiz bağ", invalid: "Geçersiz bağ",
};
const LOCAL_STATUS_LABELS: Record<string, string> = {todo:"Yapılacak (kayıt)",doing:"Sürüyor (kayıt)",done:"Bitti (kayıt)",blocked:"Engelli (kayıt)"};
const LOCAL_SESSION_LABELS: Record<string,string> = {open_recorded:"Açık kayıt",ended_recorded:"Kapalı kayıt",prepared_recorded:"Hazırlanmış kayıt",unknown:LOCAL_UNKNOWN};
const LOCAL_SCOPE_LABELS: Record<string,string> = {
  recorded_match_only:"Yerel bağ eşleşiyor",unbound:"Bağ yok",mismatch:"Bağ uyuşmuyor",ambiguous_or_invalid_record:"Belirsiz/geçersiz kayıt",unknown:LOCAL_UNKNOWN,
};
const LOCAL_QUEUE_CATEGORIES: Record<string, string> = {
  safety_hold: "Önce engeli incele", approval: "Refinement / onay", package_identity_review: "Paket kimliği",
  recorded_progress: "İlerleme doğrulaması", next_action: "Sıradaki inceleme",
};
const LOCAL_QUEUE_ACTIONS: Record<string, string> = {
  inspect_local_refinement: "Yerel refinement kaydını incele",
  inspect_local_record: "Okunamayan yerel kaydı incele",
  inspect_recorded_blockers: "Kayıtlı engelleri incele",
  inspect_refinement_record: "Refinement kaydını incele",
  inspect_refinement_approval: "Refinement onayını incele",
  verify_approved_session_scope: "Onaylı oturumun kapsamını doğrula",
  inspect_package_binding: "Paket bağını incele",
  inspect_approved_scope_for_packages: "Paketler için onaylı kapsamı incele",
  inspect_development_preflight_requirements: "Development ön koşullarını incele",
  verify_progress_from_authoritative_sources: "İlerlemeyi yetkili kaynaklardan doğrula",
};
const LOCAL_REASON_LABELS: Record<string, string> = {
  no_local_work_record:"Yerel iş kaydı bulunamadı", local_source_unavailable_or_invalid:"Yerel kaynak doğrulanamadı",
  local_package_blocked:"Yerel pakette engel kayıtlı", same_session_scope_not_observed:"Aynı oturum kapsamı gözlenmedi",
  local_package_scope_not_exact:"Yerel paket kapsamı kesin değil", no_recorded_packages:"Kayıtlı paket yok",
  local_packages_recorded_todo:"Yerel paketler yapılacak olarak kayıtlı",
  local_session_activity_record_at_least_24h_old:"En son yerel oturum kaydı en az 24 saat eski",
  current_progress_not_observed:"Güncel ilerleme gözlenmedi",
  no_local_analysis_record:"Yerel analiz kaydı yok", conflicting_approval_records:"Çelişkili onay kayıtları",
  no_approval_record:"Onay kaydı yok", invalid_recorded_timestamp:"Geçersiz kayıt zamanı",
  approval_revision_or_draft_changed:"Onay revizyonu veya taslak değişti", approval_precedes_draft_update:"Onay, taslak güncellemesinden önce",
  exact_recorded_approval_only:"Yalnızca yerel onay eşleşmesi", incomplete_draft_or_question_resolution:"Taslak / soru çözümü eksik",
  invalid_package_id:"Paket kimliği geçersiz", duplicate_package_id:"Paket kimliği tekrar ediyor",
  execution_identity_empty:"İşlem kimliği yok", duplicate_service_repository_or_child:"Servis/repo/alt iş çakışıyor",
  missing_execution_identity:"İşlem kimliği eksik", no_exact_configured_service_repo:"Ayarda kesin servis/repo eşleşmesi yok",
  invalid_child_or_branch:"Alt iş/branch geçersiz", local_package_binding_review_required:"Yerel paket bağı incelemeye açık",
  exact_local_binding_only:"Yalnızca kesin yerel bağ",
};
function localReason(value: unknown): string {
  // Unknown vocabulary remains unknown; never surface an unexpected payload
  // as a diagnostic or a success badge.
  return localLabel(value, LOCAL_REASON_LABELS);
}
function localFact(label: string, value: string): HTMLElement {
  return h("div",{class:"local-work-fact"},h("dt",{textContent:label}),h("dd",{textContent:value}));
}
function localFacts(...rows: HTMLElement[]): HTMLElement {
  return h("dl",{class:"local-work-facts"},...rows);
}
function localDetails(label: string, body: HTMLElement): HTMLElement {
  return h("details",{class:"local-work-details",...(shellDetailedPresentation()?{open:true}:{})},h("summary",{textContent:label}),body);
}
function localProjectionHeader(value:unknown,schema:string,scope:string):LocalProjection {
  const r=localRecord(value);
  if(r.schema!==schema||r.schema_version!==1||r.scope!==scope||r.authority!=="none")throw new Error("Yerel veri sözleşmesi doğrulanamadı.");
  return r;
}

function renderLocalWorkEvidence(value: unknown, key: string): HTMLElement {
  const r=localProjectionHeader(value,"ted.work-read-model","exact_local_recorded_story");
  if(r.story!==key)throw new Error("Yerel kayıt anahtarı eşleşmedi.");
  const source=localRecord(r.source);
  const sourceLabel=localLabel(source.state,LOCAL_SOURCE_LABELS);
  if(sourceLabel===LOCAL_UNKNOWN)throw new Error("Yerel kaynak durumu doğrulanamadı.");
  // This contract has no external authority. If a future server returns
  // something else, do not present it as a live result through this panel.
  const external=localRecord(r.external_facts);
  const externalLabels: [string,string][]=[["jira","Jira"],["git_checkout_and_worktree","Git / worktree"],["pr_review","PR review"],["build","Build"],["deployed_commit","Deploy commit"],["health","Sağlık"],["test","Test"],["agent_ownership","Agent sahipliği"]];
  if(externalLabels.some(([name])=>localRecord(external[name]).state!=="unknown"))throw new Error("Uzak kanıt sözleşmesi değişti.");
  const panel=h("div",{class:"local-work-evidence"},
    h("p",{class:"muted small",textContent:"Yalnızca yerel kayıt gözlemi · canlı doğrulama veya işlem yetkisi değildir."}),
    localFacts(localFact("Kaynak",sourceLabel),localFact("Gözlem zamanı",localText(r.observed_at))),
    localDetails("Kaynak kanıtı",localFacts(localFact("Kayıt SHA256",localDigest(source.record_sha256)),localFact("Kaynak güncelliği",source.freshness==="recorded_not_live_verified"?"Kayıtlı · canlı doğrulanmadı":LOCAL_UNKNOWN),localFact("Yapılandırma",source.configuration_basis==="loaded_ted_config_not_live_file_proof"?"Yüklü Hangar ayarı · canlı dosya kanıtı değil":LOCAL_UNKNOWN))),
    localDetails("Uzak kanıtlar (bilinmiyor)",localFacts(...externalLabels.map(([,label])=>localFact(label,LOCAL_UNKNOWN)))));
  if(source.state!=="recorded"){
    if(r.data!==null)throw new Error("Yerel kaynak ve kayıt kapsamı çelişiyor.");
    panel.append(h("p",{class:"muted",textContent:"Yerel analiz, paket ve oturum durumu doğrulanamadı."}));return panel;
  }
  const d=localRecord(r.data),analysis=localRecord(d.analysis);
  const packages=localRows(d.packages,128),sessions=localRows(d.sessions,128);
  const packageCount=localCount(d.package_count),sessionCount=localCount(d.session_count);
  if(packages.length>packageCount||sessions.length>sessionCount)throw new Error("Yerel kayıt kapsamı çelişiyor.");
  panel.append(localFacts(
    localFact("Analiz",localLabel(analysis.state,LOCAL_ANALYSIS_LABELS)),
    localFact("Onay revizyonu",localRevision(analysis.approval_revision)),
    localFact("Paket bağı",d.binding_review_required===true?"İnceleme gerekli":d.binding_review_required===false?"Yerel inceleme işareti yok":LOCAL_UNKNOWN),
    localFact("Oturum kapsamı",localLabel(d.session_coverage,LOCAL_COVERAGE_LABELS))),
    localDetails("Analiz ve paket revizyonları",localFacts(
      localFact("Analiz revizyonu",localRevision(analysis.revision)),
      localFact("Analiz kayıt gerekçesi",localReason(analysis.reason)),
      localFact("Taslak SHA256",localDigest(analysis.draft_digest)),
      localFact("Onay taslağı SHA256",localDigest(analysis.approval_draft_digest)),
      localFact("Paket bağ revizyonu",localRevision(d.package_binding_revision)),
      localFact("Paket bağ SHA256",localDigest(d.package_binding_digest)),
      localFact("Aynı oturum",localLabel(analysis.same_session_scope,{not_observed:"Kapsam gözlenmedi",not_applicable:"Uygulanamaz",unknown:LOCAL_UNKNOWN})))));
  const packageBody=h("div",{},h("p",{class:"muted small",textContent:localLabel(d.package_coverage,LOCAL_COVERAGE_LABELS)+" · "+packages.length+" / "+packageCount+" satır"}));
  for(const p of packages){
    const pr=localRecord(p.pr);
    const address=pr.state==="recorded_address_only"&&typeof pr.project==="string"&&typeof pr.repo==="string"&&typeof pr.number==="number"?localText(pr.project)+"/"+localText(pr.repo)+" #"+localRevision(pr.number):LOCAL_UNKNOWN;
    packageBody.append(h("article",{class:"local-work-row"},h("strong",{textContent:p.id?localText(p.id):"Kayıt satırı "+localRevision(p.record_row)}),localFacts(
      localFact("Yerel bağ",localLabel(p.binding,LOCAL_BINDING_LABELS)),localFact("Yerel durum",localLabel(p.status_recorded,LOCAL_STATUS_LABELS)),
      localFact("Gerekçe",localReason(p.reason)),localFact("Servis",localText(p.service)),localFact("Repo",localText(p.repository)),
      localFact("Alt iş",localText(p.child)),localFact("Branch",localText(p.branch)),localFact("PR adres kaydı (doğrulanmadı)",address))));
  }
  if(!packages.length)packageBody.append(h("p",{class:"muted small",textContent:packageCount===0&&d.package_coverage==="recorded_scope"?"Yerel kayıtta paket yok.":"Doğrulanabilir paket satırı yok."}));
  const sessionBody=h("div",{},h("p",{class:"muted small",textContent:localLabel(d.session_coverage,LOCAL_COVERAGE_LABELS)+" · "+sessions.length+" / "+sessionCount+" satır · Canlı süreç durumu değil."}));
  for(const s of sessions)sessionBody.append(h("article",{class:"local-work-row"},h("strong",{textContent:s.record_id?localText(s.record_id):"Kayıt satırı "+localRevision(s.record_row)}),localFacts(
    localFact("Oturum kaydı",localLabel(s.record_state,LOCAL_SESSION_LABELS)),localFact("Kapsam",localLabel(s.scope_state,LOCAL_SCOPE_LABELS)),
    localFact("Sağlayıcı",localText(s.provider)),localFact("Aşama",localText(s.stage)),localFact("Paket",localText(s.package)),
    localFact("Son kayıt zamanı",localText(s.last_recorded_at)),localFact("Zaman tutarlılığı",localLabel(s.time_state,{recorded:"Kayıtlı",invalid_timestamp:"Geçersiz zaman",contradictory_chronology:"Çelişkili sıra"})))));
  if(!sessions.length)sessionBody.append(h("p",{class:"muted small",textContent:sessionCount===0&&d.session_coverage==="recorded_scope"?"Yerel kayıtta oturum yok.":"Doğrulanabilir oturum satırı yok."}));
  panel.append(localDetails("Yerel paket bağları ("+packageCount+")",packageBody),localDetails("Yerel oturum kayıtları ("+sessionCount+")",sessionBody));
  return panel;
}

/** Explicit inspection, not another automatic request for every issue navigation. */
function localWorkEvidencePanel(key:string):HTMLElement {
  const body=h("div",{class:"local-work-body",role:"status"},h("p",{class:"muted small",textContent:localKey(key)?"Yerel kanıtı isteğe bağlı getir. Jira / Git / Deploy sorgulanmaz.":"Bu Jira anahtarı yerel modelin kesin kapsam kuralına uymuyor."}));
  const button=h("button",{type:"button",textContent:"Yerel kanıtı getir",disabled:!localKey(key)});
  button.addEventListener("click",async()=>{
    button.disabled=true;body.replaceChildren(h("p",{class:"muted",textContent:"Yerel kayıt okunuyor…"}));
    try {
      const data=await workspaceRequest<unknown>({action:"read_model",key});
      if(!body.isConnected)return;
      body.replaceChildren(renderLocalWorkEvidence(data,key));button.textContent="Yerel kanıtı yenile";
    }catch{
      if(body.isConnected)body.replaceChildren(h("p",{class:"error",textContent:"Yerel kanıt okunamadı veya veri sözleşmesi doğrulanamadı."}));
    }finally{button.disabled=false;}
  });
  return h("section",{class:"local-work-panel",ariaLabel:"Yerel iş kanıtı"},h("div",{class:"local-work-heading"},h("h3",{textContent:"Yerel iş kanıtı"}),button),body);
}

function localTodayTitle():HTMLElement {
  return h("div",{class:"day-title"},h("h2",{textContent:"Önerilen sıradaki işler"}),pill("Yerel öneri"));
}
function localTodayLoading(container:HTMLElement,queued=false):void {
  container.replaceChildren(localTodayTitle(),h("p",{class:"muted small",role:"status",textContent:queued?"Yerel iş kapsamı yeniden hazırlanıyor…":"Yerel iş kapsamı hazırlanıyor…"}));
}
function localTodayFailure(container:HTMLElement):void {
  container.replaceChildren(localTodayTitle(),h("p",{class:"error",role:"status",textContent:"Yerel iş kapsamı okunamadı. Öneri doğrulanamadı."}));
}
function renderLocalToday(value:unknown,keys:string[],open:(key:string,label:string)=>HTMLElement):HTMLElement {
  const r=localProjectionHeader(value,"ted.today-local-queue","explicit_local_story_keys_only_non_atomic_observations");
  const storyCount=localCount(r.story_count),candidateCount=localCount(r.candidate_count),omittedCount=localCount(r.omitted_count);
  const rows=localRows(r.rows,5);
  if(storyCount!==keys.length||candidateCount!==storyCount||rows.length!==Math.min(5,storyCount)||omittedCount!==candidateCount-rows.length)throw new Error("Öneri kapsamı doğrulanamadı.");
  const seen=new Set<string>();let lastPriority=0,lastKey="";
  const cards=rows.map(row=>{
    const link=localRecord(row.link),evidence=localRecord(row.evidence);
    const key=link.story,priority=localCount(row.priority);
    if(link.kind!=="local_story"||!localKey(key)||!keys.includes(key)||seen.has(key)||priority<1||priority>5||priority<lastPriority||(priority===lastPriority&&key<lastKey)||evidence.remote_progress!=="unknown")throw new Error("Öneri kanıtı doğrulanamadı.");
    seen.add(key);lastPriority=priority;lastKey=key;
    const action=localLabel(row.next_action,LOCAL_QUEUE_ACTIONS),category=localLabel(row.category,LOCAL_QUEUE_CATEGORIES);
    if(action===LOCAL_UNKNOWN||category===LOCAL_UNKNOWN)throw new Error("Öneri eylemi tanınmadı.");
    return h("article",{class:"local-work-row"},
      h("div",{class:"local-work-heading"},h("strong",{textContent:key}),pill("Öncelik "+priority+" · "+category)),
      h("p",{textContent:action}),h("p",{class:"muted small",textContent:localReason(row.reason)+" · Uzak ilerleme: bilinmiyor"}),
      localDetails("Yerel kanıt",localFacts(localFact("Yerel kaynak",localLabel(evidence.source_state,LOCAL_SOURCE_LABELS)),localFact("Gözlem zamanı",localText(evidence.observed_at)),localFact("Kayıt SHA256",localDigest(evidence.source_sha256)),localFact("Analiz revizyonu",localRevision(evidence.analysis_revision)),localFact("Taslak SHA256",localDigest(evidence.draft_digest)),localFact("Onay revizyonu",localRevision(evidence.approval_revision)),localFact("Onay taslağı SHA256",localDigest(evidence.approval_draft_digest)),localFact("Paket bağı revizyonu",localRevision(evidence.package_binding_revision)),localFact("Paket bağ SHA256",localDigest(evidence.package_binding_digest)),localFact("Paket sayısı",localRevision(evidence.package_count)),localFact("Kayıtlı engel sayısı",localRevision(evidence.blocked_count)),localFact("Son yerel oturum kaydı",localText(evidence.local_session_last_recorded_at)))),
      open(key,"İşi incele: "+key));
  });
  return h("div",{},h("p",{class:"muted small",textContent:"Yerel gözlem: "+localText(r.observed_at)+" · "+rows.length+" / "+candidateCount+" öneri"+(omittedCount?" · "+omittedCount+" kapsam içi iş listede yok":"")}),...cards);
}

/** Scope is only the already displayed pin and recent-session keys. */
async function drawLocalToday(container:HTMLElement,pins:readonly string[],recent:readonly string[],open:(key:string,label:string)=>HTMLElement):Promise<void>{
  const candidates=[...pins.slice(0,3),...recent.slice(0,5)];
  const keys=[...new Set(candidates.filter(localKey))].sort();
  const invalid=candidates.filter(x=>!localKey(x)).length;
  const body=h("div",{role:"status"});
  container.replaceChildren(localTodayTitle(),h("p",{class:"muted small",textContent:"Kapsam: sabitlenen en fazla 3 iş ve ekrandaki en son 5 oturumun benzersiz Jira anahtarları. Otomatik işlem yapılmaz; uzak ilerleme bilinmiyor."}),
    h("p",{class:"muted small local-today-scope",textContent:keys.length?keys.join(", ")+(invalid?" · "+invalid+" geçersiz anahtar kapsam dışı":""):invalid?"Geçerli anahtar yok · "+invalid+" geçersiz kayıt kapsam dışı":"Henüz kapsamda iş yok."}),body);
  if(!keys.length){body.textContent="Öneri için bir işi sabitle veya yerel oturum bağla.";return;}
  body.textContent="Yerel öneriler okunuyor…";
  try{
    const data=await workspaceRequest<unknown>({action:"today_queue",keys});
    if(!body.isConnected)return;
    body.replaceChildren(renderLocalToday(data,keys,open));
  }catch{
    if(body.isConnected)body.replaceChildren(h("p",{class:"error",textContent:"Yerel öneri alınamadı veya kapsam doğrulanamadı."}));
  }
}
