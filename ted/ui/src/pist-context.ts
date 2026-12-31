// Explicit local read, never launches a service. Keep a snapshot separate from
// readiness, Jira status and deploy evidence. Expire the displayed observation.
type PistContextRow={package:string|null;service:string|null;subtask:string|null;expected_branch:string|null;worktree_branch:string|null;worktree_commit:string|null;running_branch:string|null;running_commit:string|null;running_source:string|null;status:"matched"|"mismatch"|"unknown";reason:string};
type PistContextReport={schema:number;key:string;package_binding_digest:string;checked_unix_ms:number;rows:PistContextRow[];authority:string;deploy_proven:boolean;write_authorized:boolean};
function pistContextCard(key:string,state:WorkState,clean:()=>boolean):{element:HTMLElement;invalidate:()=>void}{
  const digest=state.package_binding_digest;
  const output=h("div",{class:"pist-context-result",ariaLive:"polite"});
  const msg=h("p",{class:"small muted",role:"status",textContent:"Henüz kontrol edilmedi."});
  const refresh=h("button",{type:"button",textContent:"Pist çalışan kaynaklarını karşılaştır",disabled:!digest});
  let epoch=0,timer:number|undefined;
  const invalidate=()=>{
    epoch++;
    if(timer!==undefined)window.clearTimeout(timer);
    timer=undefined;output.replaceChildren();
    msg.textContent="İş bağlamı değişti / gözlem eskidi. Yeniden kontrol edin.";
    refresh.disabled=!digest;
  };
  const reasons:Record<string,string>={
    exact_local_launch_observation:"Yerel başlangıç kimliği ve mevcut worktree eşleşti.",
    worktree_branch_mismatch:"Yerel worktree farklı branch'te.",
    running_record_missing:"Bu servise ait çalışan kayıt bulunamadı.",
    not_running:"Pist çalışıyor durumu bildirmedi.",
    running_scope_mismatch:"Çalışan profil veya kaynak türü farklı.",
    launch_identity_missing:"Başlangıç kaynak kimliği eksik (eski Pist olabilir).",
    launch_source_unknown:"Başlangıç kaynak türü doğrulanamadı.",
    launch_identity_stale:"Başlangıç gözlemi eski veya tarih geçersiz; yeniden doğrulanmalı.",
    running_branch_mismatch:"Çalışan branch, beklenen branch değil.",
    running_commit_mismatch:"Başlangıç commit'i mevcut worktree HEAD ile farklı.",
    dirty_or_unverified_source:"Yerel veya başlangıç kaynağında değişiklik var / bilinmiyor.",
    launch_binding_missing:"Başlangıç worktree/klon kimliği eksik.",
    running_checkout_mismatch:"Başlangıç worktree/klon kimliği farklı.",
    worktree_missing:"Beklenen yerel parent worktree bulunamadı.",
    worktree_unverified:"Beklenen yerel worktree/klon bağı doğrulanamadı veya yok.",
    package_binding_unverified:"Paket bağı eksik, belirsiz veya yeniden inceleme gerekiyor.",
    running_record_changed:"Pist kaydı gözlem sırasında değişti.",
    pist_config_unavailable:"Pist ayarı okunamadı.",
    pist_status_unavailable:"Açık Pist penceresinin kontrol kaydı bulunamadı.",
    snapshot_unavailable:"Pist durumu alınamadı veya gözlem sırasında değişti."
  };
  const field=(s:unknown):string=>typeof s==="string"&&s.length<=512?s:"—";
  const short=(s:unknown):string=>typeof s==="string"&&/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(s)?s.slice(0,12):"—";
  refresh.addEventListener("click",async()=>{
    invalidate();
    if(!digest||!clean()){msg.textContent="Önce açık paket/analiz düzenlemelerini tamamlayın.";return;}
    const ticket=epoch;refresh.disabled=true;msg.textContent="Yerel, salt okunur gözlem alınıyor…";
    try{
      const data=await workspaceRequest<PistContextReport>({action:"pist_context",key,expected_binding:digest});
      if(ticket!==epoch||!output.isConnected)return;
      if(!clean()){invalidate();return;}
      if(data.schema!==1||data.key!==key||data.package_binding_digest!==digest||data.authority!=="observation_only"||data.deploy_proven!==false||data.write_authorized!==false||!Number.isSafeInteger(data.checked_unix_ms)||!Array.isArray(data.rows)||data.rows.length>16||data.rows.length!==state.work.packages.length)throw new Error("Geçersiz gözlem");
      for(let i=0;i<data.rows.length;i++){
        const r=data.rows[i],p=state.work.packages[i];
        if(!r||!["matched","mismatch","unknown"].includes(r.status)||!Object.prototype.hasOwnProperty.call(reasons,r.reason)||(r.package!==null&&r.package!==p.id)||(r.service!==null&&r.service!==p.repo)||(r.expected_branch!==null&&r.expected_branch!==p.branch))throw new Error("Geçersiz paket gözlemi");
        if(r.status==="matched"&&(r.reason!=="exact_local_launch_observation"||r.expected_branch!==p.branch||r.worktree_branch!==p.branch||r.running_branch!==p.branch||r.running_source!=="feature"||short(r.worktree_commit)==="—"||r.worktree_commit!==r.running_commit))throw new Error("Geçersiz eşleşme");
      }
      const age=Date.now()-data.checked_unix_ms;
      if(age<0||age>=30000){invalidate();return;}
      msg.textContent="Kontrol: "+new Date(data.checked_unix_ms).toLocaleTimeString()+" · 30 saniye içinde güncelliğini yitirir.";
      output.replaceChildren(h("table",{class:"issue-package-table"},h("thead",{},h("tr",{},...["İş / servis","Beklenen branch / yerel HEAD","Pist başlangıç kimliği","Gözlem"].map(textContent=>h("th",{textContent})))),h("tbody",{},...data.rows.map(r=>h("tr",{},
        h("td",{},h("strong",{textContent:field(r.service)}),h("div",{class:"muted small",textContent:key+" · "+field(r.subtask)})),
        h("td",{},h("div",{textContent:field(r.expected_branch)}),h("div",{class:"muted small",textContent:field(r.worktree_branch)+" · "+short(r.worktree_commit)})),
        h("td",{},h("div",{textContent:field(r.running_branch)}),h("div",{class:"muted small",textContent:field(r.running_source)+" · "+short(r.running_commit)})),
        h("td",{},pill(r.status==="matched"?"Yerel gözlem eşleşti":r.status==="mismatch"?"Farklı":"Bilinmiyor",r.status==="mismatch"?"blocked":""),h("div",{class:"small muted",textContent:reasons[r.reason]})))))));
      timer=window.setTimeout(()=>{if(ticket===epoch&&output.isConnected)invalidate();},30000-age);
    }catch{if(ticket===epoch&&output.isConnected){output.replaceChildren();msg.textContent="Gözlem alınamadı. İşi yenileyip yeniden deneyin.";}}
    finally{if(ticket===epoch)refresh.disabled=false;}
  });
  return {element:h("details",{class:"card pist-context",ariaLabel:"Pist çalışan kaynak karşılaştırması"},h("summary",{textContent:"Pist · çalışan kaynak karşılaştırması"}),h("p",{class:"small muted",textContent:"Yalnız yerel iş bağı ve başlangıçtaki Git gözlemini karşılaştırır. Build, canlı deploy, test veya başlatma onayı değildir. Otomatik işlem yok; Pist --expect kontrolü korunur."}),refresh,msg,output),invalidate};
}
