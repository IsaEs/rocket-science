// Explicit, read-only inspection of the typed local audit, overlap and deploy
// projections. Existing UI records provide scope only. No background reads,
// implicit SHA, provider dispatch, takeover, deploy or other state mutation.
type EvidenceSession = {key:string;session:string};
type EvidenceDeployScope = {env:string;key:string;service:string};
type EvidenceDeployRequest = EvidenceDeployScope & {expected_sha:string;max_age_seconds:number};

function evidenceSessionId(value:unknown):value is string {
  return typeof value==="string"&&/^s[1-9][0-9]{0,9}$/.test(value);
}
function evidenceDistinct<T>(values:readonly T[],key:(value:T)=>string):T[]{
  const counts=new Map<string,number>();
  for(const value of values){const id=key(value);counts.set(id,(counts.get(id)??0)+1);}
  return values.filter(value=>counts.get(key(value))===1);
}
function evidenceSessionSelections(values:EvidenceSession[]):EvidenceSession[]{
  return evidenceDistinct(values.filter(v=>localKey(v.key)&&evidenceSessionId(v.session)),v=>v.key+"|"+v.session);
}
function evidenceSelect<T>(values:readonly T[],label:string,placeholder:string,describe:(v:T)=>string):HTMLSelectElement{
  return h("select",{ariaLabel:label,disabled:!values.length},h("option",{value:"",textContent:placeholder}),...values.map((v,i)=>h("option",{value:String(i),textContent:describe(v)})));
}
function evidenceChoice<T>(select:HTMLSelectElement,values:readonly T[]):T|undefined{
  const v=select.value;
  return /^\d+$/.test(v)?values[Number(v)]:undefined;
}
function evidenceHeader(value:unknown,schema:string,authority:string):LocalProjection{
  const result=localRecord(value);
  if(result.schema!==schema||result.schema_version!==1||result.authority!==authority)throw new Error("Kanıt veri sözleşmesi doğrulanamadı.");
  return result;
}
function evidenceSessionMatches(value:unknown,expected:EvidenceSession):boolean{
  const selection=localRecord(value);return selection.key===expected.key&&selection.session===expected.session;
}
function evidenceAt(value:unknown):string{
  if(typeof value!=="string"||value.length>50||!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(value)||!Number.isFinite(Date.parse(value)))return LOCAL_UNKNOWN;
  return value;
}
function evidenceEpoch(value:unknown):string{
  if(typeof value!=="number"||!Number.isSafeInteger(value)||value<=0)return LOCAL_UNKNOWN;
  const t=new Date(value*1000);return Number.isFinite(t.getTime())?t.toISOString():LOCAL_UNKNOWN;
}
function evidenceSha(value:unknown):string{
  return typeof value==="string"&&/^[a-f0-9]{40}$/.test(value)?value:LOCAL_UNKNOWN;
}
function evidenceBool(value:unknown):string{
  return value===true?"Evet (yerel gözlem)":value===false?"Hayır (yerel gözlem)":LOCAL_UNKNOWN;
}
function evidenceCard(title:string,content:HTMLElement):HTMLElement{
  return h("section",{class:"local-work-panel local-evidence-inspection",ariaLabel:title},h("h3",{textContent:title}),content);
}
/** A manual read has a per-panel generation; new selection aborts the old
 * browser request, and no detached panel or older generation can render. */
function evidenceReader(button:HTMLButtonElement,body:HTMLElement,ready:()=>boolean){
  let generation=0,controller:AbortController|null=null;
  const reset=(text="Kapsamı seçip yerel kanıtı oku.")=>{
    generation++;controller?.abort();controller=null;
    button.disabled=!ready();body.replaceChildren(h("p",{class:"muted small",role:"status",textContent:text}));
  };
  const read=async(path:string,data:Record<string,unknown>,render:(v:unknown)=>HTMLElement)=>{
    if(!ready()||controller)return;
    const seq=++generation,request=new AbortController();controller=request;
    button.disabled=true;body.replaceChildren(h("p",{class:"muted",role:"status",textContent:"Yerel kanıt okunuyor…"}));
    try{
      const v=await api<unknown>(path,{method:"POST",body:JSON.stringify(data),signal:request.signal});
      if(seq!==generation||!body.isConnected)return;
      body.replaceChildren(render(v));
    }catch{
      if(seq===generation&&body.isConnected)body.replaceChildren(h("p",{class:"error",role:"status",textContent:"Yerel kanıt okunamadı veya kapsam doğrulanamadı."}));
    }finally{
      if(seq===generation){controller=null;button.disabled=!ready();}
    }
  };
  reset();
  return {reset,read};
}

const AUDIT_SELECTION:Record<string,string> = {
  exact_local_record:"Kesin yerel oturum kaydı",session_missing:"Oturum kaydı bulunamadı",session_ambiguous:"Oturum kimliği belirsiz",
  invalid_work:"İş kaydı geçersiz",work_key_mismatch:"İş kaydı uyuşmuyor",oversized_session_scope:"Oturum sınırı aşıldı",
  work_changed_during_observation:"Gözlem sırasında iş kaydı değişti",...LOCAL_SOURCE_LABELS,
};
const AUDIT_SOURCE:Record<string,string> = {
  ...LOCAL_SOURCE_LABELS,not_read:"Okunmadı",recorded_exact_binding:"Yerel kayıt bağı eşleşiyor",binding_mismatch:"Kayıt bağı uyuşmuyor",
  no_link_recorded:"Bağ kayıtlı değil",unknown_legacy_or_unbound:"Eski / bağsız kayıt",ambiguous:"Belirsiz bağ",
  ambiguous_or_invalid_link:"Belirsiz veya geçersiz bağ",invalid_timestamp:"Geçersiz zaman",future_timestamp:"Gelecek tarih · kanıt değil",
  contradictory_timestamps:"Çelişkili zamanlar",contradictory_record:"Çelişkili kayıt",partial_recorded:"Kısmi yerel kayıt",
};
const AUDIT_EVENT_KINDS:Record<string,string> = {
  session_created_recorded:"Oturum kaydı oluşturuldu",session_activity_recorded:"Oturum etkinliği kaydedildi",session_closed_recorded:"Oturum kaydı kapatıldı",
  native_registration_recorded:"Native kayıt oluşturuldu",native_registration_ended_recorded:"Native kayda bitiş yazıldı",
  legacy_run_started_recorded:"Eski çalıştırıcı başlangıcı kaydedildi",legacy_run_done_recorded:"Eski çalıştırıcıya tamam yazıldı",
  legacy_run_failed_recorded:"Eski çalıştırıcıya hata yazıldı",legacy_run_stopped_recorded:"Eski çalıştırıcıya durduruldu yazıldı",legacy_launcher_returned_recorded:"Eski açıcıya dönüş yazıldı",
};
const AUDIT_EVENT_SOURCES:Record<string,string> = {"work.json":"İş kaydı","agent-live record":"Native kayıt kanıtı","agent-runs record":"Eski çalıştırıcı kaydı"};
const AUDIT_EVIDENCE:Record<string,string> = {
  session_recorded_metadata:"Kayıt metadata",native_registration_record_not_current_process_proof:"Native kayıt · canlı süreç kanıtı değil",
  legacy_launcher_record_not_current_process_proof:"Açıcı kaydı · canlı süreç kanıtı değil",
};
const ISSUE_EVENT_KINDS:Record<string,string> = {note:"Not",plan:"Plan",package:"Paket",session:"Oturum",checkpoint:"Checkpoint",analysis:"Analiz",unknown:"Bilinmeyen tür"};
function auditRows(value:unknown,cutoff:string,issue:boolean):HTMLElement[]{
  const rows=localRows(value,issue?30:7);
  let last=-Infinity;
  return rows.map(row=>{
    const at=evidenceAt(row.at),time=Date.parse(at);
    if(at===LOCAL_UNKNOWN||time> Date.parse(cutoff)||time<last)throw new Error("Denetim zamanı doğrulanamadı.");
    last=time;
    const kind=localLabel(row.kind,issue?ISSUE_EVENT_KINDS:AUDIT_EVENT_KINDS);
    const evidence=issue?"İşe ait eski JSONL metadata · oturum bilinmiyor":localLabel(row.evidence_kind,AUDIT_EVIDENCE);
    if(issue?(row.attribution!=="issue_only_session_unknown"||row.evidence_kind!=="legacy_issue_jsonl_metadata"||!Number.isSafeInteger(row.byte_offset)||Number(row.byte_offset)<0):
      (kind===LOCAL_UNKNOWN||evidence===LOCAL_UNKNOWN||localLabel(row.source,AUDIT_EVENT_SOURCES)===LOCAL_UNKNOWN))throw new Error("Denetim kanıtı doğrulanamadı.");
    return h("li",{class:"local-work-row"},h("time",{dateTime:at,textContent:at}),h("p",{textContent:kind}),
      h("p",{class:"muted small",textContent:issue?evidence+" · byte "+localRevision(row.byte_offset):localLabel(row.source,AUDIT_EVENT_SOURCES)+" · "+evidence}));
  });
}
function renderSessionAudit(value:unknown,selection:EvidenceSession):HTMLElement{
  const r=evidenceHeader(value,"ted.agent-audit-timeline","none");
  if(r.issue!==selection.key||r.session!==selection.session||r.scope!=="exact_local_work_session_with_separate_issue_context"||
    r.live_process!=="unknown_not_probed"||r.ownership!=="unknown_not_verified"||
    r.owner_transaction_receipt!=="unavailable_runtime_owner_transaction_not_supported"||r.issue_context_limit!==30)throw new Error("Denetim kapsamı uyuşmuyor.");
  const cutoff=evidenceAt(r.observed_at);
  if(cutoff===LOCAL_UNKNOWN)throw new Error("Denetim zamanı yok.");
  const source=(name:string,raw:unknown)=>{
    const s=localRecord(raw);
    return localFacts(localFact(name,localLabel(s.state,AUDIT_SOURCE)),localFact("Kayıt SHA256",localDigest(s.sha256)));
  };
  const sessionRows=auditRows(r.session_events,cutoff,false);
  const context=localRecord(r.issue_context);
  if(context.attribution!=="issue_only_session_unknown")throw new Error("İş bağlamı oturuma atfedilemez.");
  const issueRows=auditRows(context.events,cutoff,true);
  if(r.selection_state!=="exact_local_record"&&(sessionRows.length||issueRows.length||r.session_facts!==null))throw new Error("Belirsiz oturumda olay kanıtı yok.");
  const node=h("div",{},localFacts(localFact("Seçilen kayıt",selection.key+" · "+selection.session),localFact("Seçim",localLabel(r.selection_state,AUDIT_SELECTION)),localFact("Gözlem",cutoff),localFact("Canlı süreç / sahiplik","Bilinmiyor · süreç sorgulanmadı")),
    h("p",{class:"muted small",textContent:"Kalıcı owner işlem kaydı kullanılamıyor. Yerel kayıt zamanları canlı süreç, çıkış veya yazıcı sahipliği kanıtı değildir."}));
  if(r.session_facts!==null){
    const f=localRecord(r.session_facts);
    node.append(localFacts(localFact("Kayıtlı sağlayıcı",localLabel(f.provider_recorded,{claude:"Claude",copilot:"Copilot"})),
      localFact("Yerel oturum kaydı",localLabel(f.record_state,{open_recorded:"Açık kayıt",closed_recorded:"Kapalı kayıt",prepared_recorded:"Hazırlanmış kayıt",unknown:LOCAL_UNKNOWN})),
      localFact("Zaman tutarlılığı",localLabel(f.chronology,{recorded_order_only:"Yalnız kayıt sırası",unknown_future_timestamps:"Gelecek tarih · bilinmiyor",unknown_invalid_or_contradictory_timestamps:"Geçersiz / çelişkili zamanlar"}))));
  }
  node.append(localDetails("Yerel kaynak kanıtları",h("div",{},source("İş kaydı",r.work_source),source("Native kayıt",r.native_registration),source("Eski çalıştırıcı",r.legacy_run_receipt))),
    h("h4",{textContent:"Seçilen oturumun kayıtlı olayları"}),
    sessionRows.length?h("ol",{class:"local-evidence-timeline"},...sessionRows):h("p",{class:"muted",textContent:"Doğrulanabilir kayıtlı oturum olayı yok."}),
    localDetails("İşe ait bağlanmamış olaylar (oturum bilinmiyor)",h("div",{},
      h("p",{class:"muted small",textContent:"Eski issue JSONL kayıtları hiçbir oturuma atfedilmez; olay metni gösterilmez."}),
      localFacts(localFact("Issue kaynak durumu",localLabel(context.state,AUDIT_SOURCE)),localFact("Pencere SHA256",localDigest(context.window_sha256)),localFact("Eski byte'lar kapsam dışı",evidenceBool(context.older_bytes_omitted)),localFact("Eksik son satır",evidenceBool(context.incomplete_last_line)),localFact("Geçersiz satır",localRevision(context.invalid_rows)),localFact("Gelecek tarihli satır",localRevision(context.future_rows)),localFact("Bilinmeyen tür",localRevision(context.unknown_kinds)),localFact("Kapsam dışı kayıt",localRevision(context.omitted_rows))),
      issueRows.length?h("ol",{class:"local-evidence-timeline"},...issueRows):h("p",{class:"muted",textContent:"Görüntülenebilir issue olayı yok."}))));
  return node;
}
function localSessionAuditPanel(key:string,sessions:readonly {id:string}[]):HTMLElement {
  const selections=evidenceSessionSelections(sessions.map(s=>({key,session:s.id})));
  const select=evidenceSelect(selections,"Denetlenecek yerel oturum","Oturum seç",s=>s.key+" · "+s.session);
  const button=h("button",{type:"button",textContent:"Yerel denetim kaydını oku"});
  const body=h("div",{class:"local-evidence-result"});
  const reader=evidenceReader(button,body,()=>!!evidenceChoice(select,selections));
  select.addEventListener("change",()=>reader.reset());
  button.addEventListener("click",()=>{
    const selection=evidenceChoice(select,selections);if(!selection)return;
    void reader.read("/workspace",{action:"agent_audit_timeline",...selection,limit:30},v=>renderSessionAudit(v,selection));
  });
  return evidenceCard("Yerel oturum denetimi",h("div",{},h("p",{class:"muted small",textContent:"Seçilen işin kayıtlı oturumunu incele. Canlı süreç veya owner doğrulanmaz; kayıt metni gösterilmez."}),h("div",{class:"bar"},select,button),!selections.length?h("p",{class:"muted small",textContent:"Benzersiz ve geçerli yerel oturum kimliği yok."}):null,body));
}

const OVERLAP_STATES:Record<string,string>={possible_overlap:"Olası çakışma",disjoint_observed:"Gözlenen staged adlar ayrık",unknown:"Bilinmiyor / doğrulanamadı"};
const OVERLAP_REASONS:Record<string,string>={
  incomplete_observation:"Eksik gözlem",different_local_repositories_remote_identity_unknown:"Farklı yerel depolar · uzak kimlik bilinmiyor",
  same_verified_worktree:"Aynı doğrulanmış yerel worktree",same_branch_separate_worktrees:"Aynı branch · ayrı worktree",
  record_changed_between_observations:"İş kaydı gözlemler arasında değişti",staged_name_intersection:"Staged dosya adları kesişiyor",
  staged_names_only_no_writer_exclusivity:"Yalnız staged adlar · yazıcı sahipliği bilinmiyor",
  record_unavailable:"Yerel kayıt yok",invalid_record:"Yerel kayıt geçersiz",unverified_session_package_binding:"Oturum/paket bağı doğrulanamadı",
  unverified_configured_worktree:"Ayarlı worktree doğrulanamadı",git_observation_unavailable_or_changed:"Git gözlemi alınamadı veya değişti",
  verified_configured_linked_worktree_staged_names:"Ayarlı bağlı worktree · staged adlar",staged_names_unavailable_or_partial:"Staged adlar eksik veya bilinmiyor",
};
function renderAgentOverlap(value:unknown,left:EvidenceSession,right:EvidenceSession):HTMLElement{
  const r=evidenceHeader(value,"ted.agent-overlap","advisory_only_no_takeover_or_writer_authority");
  const a=localRecord(r.left),b=localRecord(r.right);
  if(!evidenceSessionMatches(a.selection,left)||!evidenceSessionMatches(b.selection,right)||r.coverage!=="two_explicit_sessions_staged_index_vs_head_only_sequential_non_atomic"||
    r.unstaged_untracked_and_committed_changes!=="not_observed"||r.live_process_and_writer_exclusivity!=="unknown")throw new Error("Çakışma kapsamı uyuşmuyor.");
  const label=localLabel(r.state,OVERLAP_STATES);
  if(label===LOCAL_UNKNOWN)throw new Error("Bilinmeyen çakışma durumu.");
  if(r.state==="disjoint_observed"&&(a.state!=="observed"||b.state!=="observed"||r.staged_overlap_count!==0||r.same_verified_local_repository!==true||r.same_verified_worktree!==false||r.same_branch_separate_worktrees!==false))throw new Error("Eksik staged ayrıklık kanıtı.");
  if(!Array.isArray(r.staged_overlap_path_sha256)||r.staged_overlap_path_sha256.length>32||r.staged_overlap_path_sha256.some(x=>localDigest(x)===LOCAL_UNKNOWN))throw new Error("Çakışma örnek kapsamı doğrulanamadı.");
  const perSide=(label:string,o:LocalProjection,selection:EvidenceSession)=>localFacts(localFact(label,selection.key+" · "+selection.session),localFact("Yerel kanıt",localLabel(o.state,{observed:"Gözlenen staged adlar",identity_only:"Yalnız kimlik · staged eksik",unknown:"Bilinmiyor"})),localFact("Gerekçe",localLabel(o.reason,OVERLAP_REASONS)),localFact("Kayıtlı iş SHA256",localDigest(o.record_sha256)),localFact("Paket bağı revizyonu",localRevision(o.package_binding_revision)),localFact("Paket bağı SHA256",localDigest(o.package_binding_digest)),localFact("Gözlenen HEAD",evidenceSha(o.head)),localFact("Staged index SHA256",localDigest(o.staged_index_sha256)),localFact("Staged ad sayısı",localRevision(o.staged_path_count)));
  return h("div",{},h("div",{class:"local-work-heading"},h("strong",{textContent:label}),pill("Yerel öneri",r.state==="possible_overlap"?"indeterminate":"")),
    h("p",{class:"muted small",textContent:localLabel(r.reason,OVERLAP_REASONS)}),
    h("p",{class:"warn small",textContent:"Yalnız iki seçilen worktree'nin HEAD'e göre staged adları sıralı gözlenir; atomik değildir. Unstaged, untracked, commit ve uzak durum gözlenmez. Canlı süreç / münhasır yazıcı sahipliği bilinmiyor. Ayrık adlar güvenli devir veya kilit değildir."}),
    localFacts(localFact("Aynı yerel worktree",evidenceBool(r.same_verified_worktree)),localFact("Aynı yerel repo",evidenceBool(r.same_verified_local_repository)),localFact("Aynı branch · ayrı worktree",evidenceBool(r.same_branch_separate_worktrees)),localFact("Staged ad kesişimi",localRevision(r.staged_overlap_count))),
    localDetails("İki gözlemin kanıtları",h("div",{},perSide("Birinci",a,left),perSide("İkinci",b,right))),
    localDetails("Kesişen adların SHA256 örnekleri",h("div",{},h("p",{class:"muted small",textContent:"Ham dosya adları gösterilmez · kapsam dışı örnek: "+localRevision(r.staged_overlap_examples_omitted)}),
      ...r.staged_overlap_path_sha256.map(x=>h("p",{class:"mono small",textContent:localDigest(x)})))));
}
function localAgentOverlapPanel(rows:readonly AgentInventoryRow[]):HTMLElement {
  const selections=evidenceSessionSelections(rows.filter(row=>row.kind==="workspace_session"&&typeof row.issue==="string").map(row=>({key:row.issue!,session:row.id})));
  const describe=(s:EvidenceSession)=>s.key+" · "+s.session;
  const left=evidenceSelect(selections,"Birinci yerel oturum","Birinci oturumu seç",describe);
  const right=evidenceSelect(selections,"İkinci yerel oturum","İkinci oturumu seç",describe);
  const button=h("button",{type:"button",textContent:"Staged çakışmayı incele"});
  const body=h("div",{class:"local-evidence-result"});
  const pair=()=>{const a=evidenceChoice(left,selections),b=evidenceChoice(right,selections);return a&&b&&(a.key!==b.key||a.session!==b.session)?[a,b] as const:null;};
  const reader=evidenceReader(button,body,()=>!!pair());
  for(const select of [left,right])select.addEventListener("change",()=>reader.reset("İki farklı yerel oturumu seç."));
  button.addEventListener("click",()=>{const selected=pair();if(selected)void reader.read("/workspace",{action:"agent_overlap",left:selected[0],right:selected[1]},v=>renderAgentOverlap(v,selected[0],selected[1]));});
  return evidenceCard("Yerel staged çakışma uyarısı",h("div",{},h("p",{class:"muted small",textContent:"Yalnız bu listede gözlenen benzersiz Jira oturumlarını seç. İki yerel staged gözlemidir, sahiplik veya dosya kilidi değildir."}),h("div",{class:"bar"},left,right,button),
    selections.length<2?h("p",{class:"muted small",textContent:"Bu kapsamda iki farklı geçerli oturum yok."}):null,body));
}

const DEPLOY_EVIDENCE_STATES:Record<string,string>={verified:"Yerel kayıt bağı doğrulandı",partial:"Kısmi",mismatch:"Uyuşmuyor",unknown:"Bilinmiyor"};
const DEPLOY_EVIDENCE_REASONS:Record<string,string>={
  recorded_deployment_matches_but_tests_and_runtime_unknown:"Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",
  recorded_deployment_mismatch_tests_and_runtime_unknown:"Kayıtlı deploy SHA farklı; test ve canlı sağlık bilinmiyor",
  verified_recorded_deployed_sha_differs_from_expected:"Doğrulanmış kayıtlı deploy SHA beklenenden farklı",
  expected_sha_matches_recorded_exact_build_tag_commit_only:"Yalnız kayıtlı exact build/tag/commit beklenen SHA ile eşleşiyor",
  deployment_record_unavailable:"Deploy yerel kaydı yok",recorded_commit_comparison_incomplete_or_inconsistent:"Commit kıyas eksik veya tutarsız",
  recorded_exact_numbered_build_observation_only:"Yalnız kayıtlı exact numaralı build gözlemi",
  exact_tag_evidence_unavailable:"Exact tag kanıtı yok",linked_build_not_observed:"Bağlı build gözlenmedi",exact_link_not_observed:"Exact bağlantı gözlenmedi",
  linked_build_stale_or_identity_mismatch:"Build kaydı eski veya kimlik uyuşmuyor",linked_build_result_unavailable:"Build sonucu yok",
  exact_job_not_in_configured_watch_scope_or_capped:"Exact job izleme kapsamı dışında veya sınır aşıldı",
  exact_job_not_recorded:"Exact job kaydı yok",exact_job_identity_stale_or_ambiguous:"Job kimliği eski veya belirsiz",
  exact_numbered_build_not_recorded:"Exact numaralı build kayıtlı değil",job_timestamp_unavailable:"Job zamanı yok",exact_build_identity_or_time_invalid:"Build kimliği veya zamanı geçersiz",
  legacy_or_unbound_commit_source:"Eski veya bağsız commit kaynağı",recorded_tag_identity_or_commit_inconsistent:"Tag kimliği veya commit tutarsız",
};
function deployFact(value:unknown):LocalProjection{return localRecord(value);}
function deployFactLabel(value:unknown):string{
  const f=deployFact(value),state=localLabel(f.state,DEPLOY_EVIDENCE_STATES),reason=localLabel(f.reason,DEPLOY_EVIDENCE_REASONS);
  return state+(reason===LOCAL_UNKNOWN?"":" · "+reason);
}
function evidenceDeployName(v:unknown,spaces=false):v is string {
  return typeof v==="string"&&v.length>0&&v.length<=100&&v.trim()===v&&(spaces?/^[A-Za-z0-9._ -]+$/:/^[A-Za-z0-9._-]+$/).test(v);
}
function renderDeployEvidence(value:unknown,expected:EvidenceDeployRequest):HTMLElement{
  const r=evidenceHeader(value,"ted.deploy-evidence-summary","local_recorded_advisory_only_no_deploy_test_or_release_authority"),scope=localRecord(r.scope);
  if(scope.env!==expected.env||scope.key!==expected.key||scope.service!==expected.service||scope.expected_sha!==expected.expected_sha||scope.max_age_seconds!==expected.max_age_seconds||
    r.coverage!=="selected_task_and_exact_numbered_build_local_snapshots_not_live_or_atomic"||r.release_readiness!=="not_assessed")throw new Error("Deploy kapsamı uyuşmuyor.");
  const summary=deployFact(r.summary),d=localRecord(r.deployment),fact=deployFact(d.evidence),tests=localRecord(r.tests),runtime=deployFact(r.runtime_health);
  if(!["partial","mismatch","unknown"].includes(String(summary.state))||d.expected_sha!==expected.expected_sha||deployFact(tests.evidence).state!=="unknown"||runtime.state!=="unknown"||
    ["run_id","total","passed","failed","skipped"].some(k=>tests[k]!==null))throw new Error("Canlı test/sağlık kanıtı bu sözleşmede yok.");
  if(fact.state==="verified"&&(d.recorded_deployed_sha!==expected.expected_sha||d.deployed_relation!=="matches_expected"||summary.state!=="partial"))throw new Error("Kayıtlı SHA kanıtı çelişkili.");
  if(fact.state==="mismatch"&&(evidenceSha(d.recorded_deployed_sha)===LOCAL_UNKNOWN||d.recorded_deployed_sha===expected.expected_sha||d.deployed_relation!=="differs_from_expected"||summary.state!=="mismatch"))throw new Error("Kayıtlı SHA uyuşmazlığı çelişkili.");
  const tag=localRecord(r.recorded_tag),linked=localRecord(r.recorded_linked_build),watcher=localRecord(r.exact_jenkins_watcher_build);
  const build=(label:string,b:LocalProjection)=>localFacts(localFact(label,deployFactLabel(b.evidence)),localFact("Build numarası",localRevision(b.build_number)),localFact("Kayıtlı sonuç",localLabel(b.outcome,{building:"Build sürüyordu",success:"Başarılı (kayıt)",unstable:"Kararsız (kayıt)",failure:"Başarısız (kayıt)",aborted:"İptal (kayıt)",not_built:"Build olmadı (kayıt)",unknown:LOCAL_UNKNOWN})),localFact("Kontrol zamanı",evidenceEpoch(b.checked_at)));
  const source=(label:string,raw:unknown)=>{if(raw===null)return localFacts(localFact(label,LOCAL_UNKNOWN));const s=localRecord(raw);return localFacts(localFact(label,localLabel(s.state,LOCAL_SOURCE_LABELS)),localFact("Kayıt SHA256",localDigest(s.record_sha256)),localFact("Kontrol zamanı",evidenceEpoch(s.checked_at)));};
  return h("div",{},h("div",{class:"local-work-heading"},h("strong",{textContent:localLabel(summary.state,DEPLOY_EVIDENCE_STATES)}),pill("Yerel kanıt",summary.state==="mismatch"?"indeterminate":"")),
    h("p",{textContent:deployFactLabel(summary)}),
    localFacts(localFact("Seçilen görev / ortam / servis",expected.key+" · "+expected.env+" · "+expected.service),localFact("Gözlem",evidenceEpoch(r.evaluated_at)),localFact("Görev kaydı zamanı",evidenceEpoch(r.task_checked_at)),localFact("Yerel kayıt güncelliği",localLabel(r.task_freshness,{within_requested_window:"İstenen 60 dakikalık pencere içinde",stale:"Eski",unknown:LOCAL_UNKNOWN})),localFact("Beklenen tam SHA",expected.expected_sha),localFact("Kaydedilen deploy SHA",evidenceSha(d.recorded_deployed_sha)),localFact("Kaydedilen HEAD",evidenceSha(d.recorded_head_sha)),localFact("Kayıtlı commit karşılaştırma kanıtı",deployFactLabel(fact)),localFact("Bekleyen commit sayısı",localRevision(d.pending_commit_count)),localFact("Test koşusu / sayıları","Bilinmiyor"),localFact("Canlı sağlık","Bilinmiyor"),localFact("Release hazır olma","Değerlendirilmedi")),
    h("p",{class:"warn small",textContent:"Bu geçmiş yerel kayıt; yeni Jenkins/Jira sorgusu, deploy, test, sağlık veya release onayı değildir."}),
    localDetails("Kayıtlı tag ve build kanıtları",h("div",{},localFacts(localFact("Tag kanıtı",deployFactLabel(tag.evidence)),localFact("Build numarası",localRevision(tag.build_number)),localFact("Tag kimliği SHA256",localDigest(tag.observed_tag_sha256)),localFact("Çözümlenen commit SHA256 özeti",localDigest(tag.resolved_tag_sha256)),localFact("Kayıt zamanı",evidenceEpoch(tag.captured_at))),build("Bağlı build",linked),build("Exact izlenen build",watcher))),
    localDetails("Yerel önbellek kaynakları",h("div",{},source("Deploy kaydı",r.deploy_source),source("Jenkins kaydı",r.jenkins_source))));
}
function localDeployEvidencePanel(items:readonly DeployItem[]):HTMLElement{
  const choices=evidenceDistinct(items.filter(i=>localKey(i.key)&&evidenceDeployName(i.env)&&evidenceDeployName(i.service,true)).map(i=>({env:i.env,key:i.key,service:i.service})),i=>i.env+"|"+i.key+"|"+i.service);
  const select=evidenceSelect(choices,"Yerel kanıt için deploy görevi","Görev / ortam / servis seç",s=>s.key+" · "+s.env+" · "+s.service);
  const sha=h("input",{type:"text",ariaLabel:"Beklenen tam commit SHA",placeholder:"Beklenen commit SHA (40 hex)",autocomplete:"off",spellcheck:false});
  const confirmed=h("input",{type:"checkbox",ariaLabel:"Beklenen SHA doğrulandı"});
  const button=h("button",{type:"button",textContent:"Yerel deploy kanıtını oku"});
  const body=h("div",{class:"local-evidence-result"});
  const request=():EvidenceDeployRequest|null=>{
    const scope=evidenceChoice(select,choices),expected=sha.value;
    return scope&&confirmed.checked&&/^[a-fA-F0-9]{40}$/.test(expected)?{...scope,expected_sha:expected.toLowerCase(),max_age_seconds:3600}:null;
  };
  const reader=evidenceReader(button,body,()=>!!request());
  const changed=()=>{
    const valid=/^[a-fA-F0-9]{40}$/.test(sha.value),invalid=sha.value!==""&&!valid;
    sha.setAttribute("aria-invalid",String(invalid));
    confirmed.checked=false;confirmed.disabled=!evidenceChoice(select,choices)||!valid;
    reader.reset(invalid?"Geçersiz commit SHA: tam 40 onaltılık karakter gir; değer değiştirilmez.":"Exact görevi, 40 haneli SHA'yı ve doğrulama kutusunu seç.");
  };
  select.addEventListener("change",()=>{sha.value="";changed();});sha.addEventListener("input",changed);
  confirmed.addEventListener("change",()=>reader.reset("Beklenen SHA'yı doğrula ve yerel kanıtı oku."));
  button.addEventListener("click",()=>{const selected=request();if(selected)void reader.read("/deploy/evidence-summary",{...selected},v=>renderDeployEvidence(v,selected));});
  changed();
  return evidenceCard("Yerel deploy kanıt özeti",h("div",{},h("p",{class:"muted small",textContent:"Yalnız ekrandaki görevlerden birini seç. Tam beklenen SHA'yı kendin doğrula; kayıt penceresi 60 dakika. Uzak kontrol veya deploy yapılmaz."}),
    h("div",{class:"bar"},select,sha),h("label",{class:"toggle"},confirmed," Beklenen commit SHA'yı doğruladım"),button,
    !choices.length?h("p",{class:"muted small",textContent:"Bu kapsamda benzersiz ve geçerli deploy görevi yok."}):null,body));
}
