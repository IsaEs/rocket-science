// Explicit, revision-bound inspection of the existing workflow_readiness
// observation. The selected local package is not a branch/PR/merge grant.
type ReadinessSelection={package:string,service:string,child:string,branch:string,status:string};
type ReadinessCard={element:HTMLElement,invalidate:(message:string,hard?:boolean)=>void};
type ReadinessSnapshot={key:string,revision:number,draft:string,binding:string,selections:ReadinessSelection[]};
type ReadinessTarget={live_key:string,environment:string,epic_ref:string,expected_epic_sha?:string};
function readinessIdentifier(value:unknown,max:number):value is string {
  return typeof value==="string"&&value.length<=max&&/^[A-Za-z0-9][A-Za-z0-9_.-]*$/.test(value)&&!value.includes("..");
}
function readinessSha(value:unknown):value is string {
  return typeof value==="string"&&/^(?:[a-fA-F0-9]{40}|[a-fA-F0-9]{64})$/.test(value)&&/[1-9a-fA-F]/.test(value);
}
function readinessRef(value:string):boolean {
  if(!value.startsWith("refs/heads/")||value.length>512||value.includes(".."))return false;
  const branch=value.slice("refs/heads/".length),lower=branch.toLowerCase();
  return !["main","master","develop","development","trunk","default","release"].includes(lower)&&!lower.startsWith("release/")&&
    branch.split("/").every(part=>part.length>0&&/^[A-Za-z0-9_.-]+$/.test(part)&&!part.startsWith(".")&&!part.endsWith(".")&&!part.endsWith(".lock"));
}
function readinessSnapshot(key:string,state:WorkState):ReadinessSnapshot|null {
  const analysis=state.work.analysis;
  if(!localKey(key)||state.development_ready!==true||state.package_bindings_need_review!==false||!analysis||!analysisReady(analysis)||
    !Number.isSafeInteger(analysis.revision)||analysis.revision<0||localDigest(state.draft_digest)===LOCAL_UNKNOWN||localDigest(state.package_binding_digest)===LOCAL_UNKNOWN||
    state.work.packages.length>128)return null;
  const packages=state.work.packages;
  const selections=packages.filter(p=>readinessIdentifier(p.id,80)&&readinessIdentifier(p.repo,80)&&localKey(p.subtask)&&p.subtask!==key&&
    typeof p.branch==="string"&&p.branch.length<=200&&readinessRef("refs/heads/"+p.branch)&&
    !p.branch.startsWith("-")&&new RegExp("(?:^|[^A-Z0-9])"+p.subtask+"(?:$|[^A-Z0-9])").test(p.branch.toUpperCase())&&
    (p.status==="doing"||p.status==="todo")&&p.pr_url===""&&packages.filter(q=>q.id===p.id).length===1&&
    packages.filter(q=>q.repo.toLowerCase()===p.repo.toLowerCase()).length===1&&packages.filter(q=>q.subtask?.toLowerCase()===p.subtask?.toLowerCase()).length===1)
    .map(p=>({package:p.id,service:p.repo,child:p.subtask!,branch:p.branch,status:p.status}));
  return {key,revision:analysis.revision,draft:state.draft_digest!,binding:state.package_binding_digest!,selections};
}
function readinessMatches(expected:ReadinessSnapshot,actual:ReadinessSnapshot|null,selection:ReadinessSelection):boolean {
  return !!actual&&actual.key===expected.key&&actual.revision===expected.revision&&actual.draft===expected.draft&&actual.binding===expected.binding&&
    actual.selections.some(p=>p.package===selection.package&&p.service===selection.service&&p.child===selection.child&&p.branch===selection.branch&&p.status===selection.status);
}
function readinessTarget(live:string,environment:string,ref:string,sha:string):ReadinessTarget|null {
  if(!readinessIdentifier(live,128)||!readinessIdentifier(environment,80)||environment.toLowerCase().split(/[^a-z0-9]+/).some(w=>["prod","production","prd","live"].includes(w))||
    !readinessRef(ref)||(sha!==""&&!readinessSha(sha)))return null;
  return {live_key:live,environment,epic_ref:ref,...(sha?{expected_epic_sha:sha.toLowerCase()}: {})};
}
function readinessRender(value:unknown,s:ReadinessSnapshot,p:ReadinessSelection,t:ReadinessTarget):HTMLElement {
  const r=localRecord(value);
  const yes=["jira_exact_child_rechecked","epic_target_configured","origin_verified","local_live_snapshot_matches","remote_refs_rechecked","evidence_complete","pr_required_before_epic_integration"];
  const no=["epic_local_object_verified","task_branch_advertised","epic_conflict_checked","deployment_proven","jira_create_authorized","worktree_preparation_authorized","branch_creation_authorized","merge_authorized","deploy_authorized","push_authorized","provider_launch_authorized","write_authorized","apply_supported"];
  const repo=typeof r.repo==="string"?r.repo.split("/"):[];
  const id=(v:unknown):v is string=>typeof v==="string"&&/^[1-9][0-9]{0,79}$/.test(v);
  const ref=(v:unknown):v is string=>typeof v==="string"&&v.length<=512&&/^[A-Za-z0-9][A-Za-z0-9_./-]*$/.test(v)&&!v.includes("..");
  if(r.contract!==1||r.scope!=="pre_branch_read_only_evidence"||r.status!=="exact_observations_match"||r.key!==s.key||r.package!==p.package||r.service!==p.service||r.subtask!==p.child||r.feature_ref!=="refs/heads/"+p.branch||
     r.analysis_revision!==s.revision||r.draft_digest!==s.draft||r.package_binding_digest!==s.binding||r.live_key!==t.live_key||r.epic_environment!==t.environment||r.epic_ref!==t.epic_ref||
     r.observation_consistency!=="sequential_rechecked_not_atomic_or_reserved"||yes.some(k=>r[k]!==true)||no.some(k=>r[k]!==false)||
     repo.length!==2||!repo.every(x=>readinessIdentifier(x,160))||!id(r.jira_development_type_id)||!id(r.jira_content_type_id)||!id(r.subtask_id)||typeof r.jira_parent_type_id_verified!=="boolean"||
     !readinessSha(r.epic_sha)||!readinessSha(r.live_commit_sha)||!readinessSha(r.remote_live_object_sha)||(t.expected_epic_sha!==undefined&&r.epic_sha.toLowerCase()!==t.expected_epic_sha)||
     !ref(r.configured_live_ref)||!ref(r.remote_live_ref)||evidenceAt(r.live_observed_at)===LOCAL_UNKNOWN||localDigest(r.work_snapshot_digest)===LOCAL_UNKNOWN||localDigest(r.jira_evidence_digest)===LOCAL_UNKNOWN||localRevision(r.package_binding_revision)===LOCAL_UNKNOWN)throw new Error("Kanıt kapsamı uyuşmuyor.");
  return h("div",{},h("strong",{textContent:"Okuma anında kesin gözlemler eşleşti (salt okunur)"}),
    h("p",{class:"warn small",textContent:"Yalnız belirtilen okuma anının tarihsel gözlemidir; güncel karar için yeniden oku. Canlı kayıt deploy kanıtı değildir. Epic SHA yalnız uzak ref ilanıdır; yerel merge/çakışma, test ve canlı sağlık henüz doğrulanmadı. Epic öncesi PR gerekir. Gözlem atomik değildir; branch/worktree oluşturma, Jira yazma, push, merge, deploy ve ajan başlatma yetkisi vermez."}),
    localFacts(localFact("Alt görev",p.child),localFact("Servis / repo",p.service+" · "+r.repo),localFact("Development ID",r.jira_development_type_id),localFact("Content Type ID",r.jira_content_type_id),localFact("Parent type ID doğrulandı",r.jira_parent_type_id_verified?"Evet":"Bilinmiyor"),localFact("Feature ref","refs/heads/"+p.branch),localFact("Live ref",r.remote_live_ref),localFact("Live commit SHA",r.live_commit_sha),localFact("Epic ref",t.epic_ref),localFact("Epic SHA",r.epic_sha),localFact("Gözlem zamanı",evidenceAt(r.live_observed_at))),
    localDetails("Bağ ve gözlem özetleri",localFacts(localFact("Analiz revizyonu",String(s.revision)),localFact("Analiz SHA256",s.draft),localFact("Paket bağı revizyonu",String(r.package_binding_revision)),localFact("Paket bağı SHA256",s.binding),localFact("İş kaydı SHA256",String(r.work_snapshot_digest)),localFact("Jira kanıtı SHA256",String(r.jira_evidence_digest)),localFact("Ayarlı live ref",r.configured_live_ref),localFact("Uzak live nesne SHA",r.remote_live_object_sha))));
}
function workflowReadinessPanel(key:string,state:WorkState,scopeClean:()=>boolean):ReadinessCard {
  const section=h("section",{class:"local-work-panel local-evidence-inspection",ariaLabel:"Branch öncesi iş akışı kanıtı"},h("h3",{textContent:"Branch öncesi iş akışı kanıtı"}),h("p",{class:"muted small",textContent:"Güncel onaylı paketten servis/alt görev ve branch bağını seç. Tam ayarlı canlı anahtarı, üretim dışı ortam ve Epic ref gir. Yalnız düğmeye basıldığında Jira ve Git salt okunur gözlenir; hiçbir kayıt ya da ref değiştirilmez."}));
  const s=readinessSnapshot(key,state);
  if(!s||!s.selections.length){section.append(h("p",{class:"muted small",textContent:"Güncel onaylı, benzersiz alt görev/servis/branch bağı olan ve PR'ı henüz açılmamış paket bulunamadı."}));return {element:section,invalidate:()=>{}};}
  const select=evidenceSelect(s.selections,"Branch öncesi paket","Paket seç",p=>`${p.package} · ${p.service} · ${p.child} · ${p.branch}`);
  const live=h("input",{type:"text",ariaLabel:"Live kayıt anahtarı",placeholder:"Ayarlı live kayıt anahtarı"});
  const env=h("input",{type:"text",ariaLabel:"Epic ortamı",placeholder:"Ayarlı üretim dışı ortam"});
  const epic=h("input",{type:"text",ariaLabel:"Epic tam ref",placeholder:"refs/heads/epic/..."});
  const sha=h("input",{type:"text",ariaLabel:"Önceki Epic SHA (isteğe bağlı)",placeholder:"Önceki tam SHA (isteğe bağlı)"});
  const button=h("button",{type:"button",textContent:"Branch öncesi kanıtı oku",disabled:true});
  const output=h("div",{class:"local-evidence-result"});
  let generation=0,controller:AbortController|null=null,hardStale=false;
  const selection=()=>evidenceChoice(select,s.selections);
  const target=()=>readinessTarget(live.value,env.value,epic.value,sha.value);
  const ready=()=>!hardStale&&scopeClean()&&!!selection()&&!!target();
  const invalidate=(message:string,hard=false)=>{hardStale||=hard;generation++;controller?.abort();controller=null;button.disabled=!ready();output.replaceChildren(h("p",{class:"muted small",role:"status",textContent:hardStale?"İş kaydı değişiyor veya değişti. Güncel iş kaydını yenile; önceki gözlem kaldırıldı.":message}));};
  const reset=()=>invalidate("Kapsamı seç. Canlı Git/Jira salt okunur kontrolü açıkça başlat.");
  select.addEventListener("change",reset);for(const input of [live,env,epic,sha])input.addEventListener("input",reset);
  button.addEventListener("click",async()=>{
    const p=selection(),t=target();if(!p||!t||controller||hardStale)return;
    if(!scopeClean()){output.replaceChildren(h("p",{class:"error",role:"status",textContent:"Kaydedilmemiş analiz düzenlemesi var. Kaydet veya vazgeç ve iş kaydını yenile."}));return;}
    const seq=++generation,c=new AbortController();controller=c;button.disabled=true;
    const current=()=>seq===generation&&section.isConnected&&section.getClientRects().length>0&&scopeClean()&&!hardStale;
    const fresh=async()=>readinessMatches(s,readinessSnapshot(key,await api<WorkState>(`/work/${encodeURIComponent(key)}`,{signal:c.signal})),p);
    output.replaceChildren(h("p",{class:"muted",role:"status",textContent:"Onay, paket bağı, Jira ve Git kanıtları okunuyor…"}));
    try{
      if(!await fresh()||!current())throw new Error("stale");
      const result=await api<unknown>("/workspace",{method:"POST",signal:c.signal,body:JSON.stringify({action:"workflow_readiness",key,package:p.package,expected_revision:s.revision,expected_draft_digest:s.draft,expected_binding:s.binding,...t})});
      if(!current()||!await fresh()||!current())throw new Error("stale");
      output.replaceChildren(readinessRender(result,s,p,t));
    }catch{if(seq===generation&&section.isConnected)output.replaceChildren(h("p",{class:"error",role:"status",textContent:"Kanıt okunamadı veya kapsam değişti. Ayarları ve güncel onaylı iş kaydını kontrol edip yeniden oku."}));}
    finally{if(seq===generation){controller=null;button.disabled=!ready();}}
  });
  section.append(h("div",{class:"bar"},select),h("div",{class:"bar"},live,env,epic,sha),button,output);reset();return {element:section,invalidate};
}
