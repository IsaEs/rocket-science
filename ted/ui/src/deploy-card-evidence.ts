// Local evidence belongs to the selected task card, not a second task picker.
// No lookup or remote action runs on expanding a card. An accepted target is
// already bound to this task/repo/branch by the recorded deploy intent;
// legacy/missing/ambiguous evidence never becomes an inferred expected SHA.
type DeployExpectedIntent = {expected_sha:string;accepted_at:number;revision:string};
const deployCardDigest=(v:unknown):v is string=>typeof v==="string"&&/^[a-f0-9]{64}$/.test(v);
const deployFullSha=(v:unknown):v is string=>typeof v==="string"&&/^[a-fA-F0-9]{40}$/.test(v)&&!/^(0{40})$/.test(v);
function deployRecordedIntent(v:unknown):DeployExpectedIntent|null{
  if(!v||typeof v!=="object")return null;
  const o=v as Record<string,unknown>;
  const now=Math.floor(Date.now()/1000);
  if(!deployFullSha(o.expected_sha)||o.expected_sha!==o.expected_sha.toLowerCase()||!deployCardDigest(o.revision)||
    typeof o.accepted_at!=="number"||!Number.isSafeInteger(o.accepted_at)||o.accepted_at<=0||o.accepted_at>now||now-o.accepted_at>3600)return null;
  return {expected_sha:o.expected_sha,accepted_at:o.accepted_at,revision:o.revision};
}
function deployCardEvidence(item:DeployItem,unique:boolean):HTMLDetailsElement{
  const details=h("details",{class:"sub deploy-local-evidence"},h("summary",{textContent:"Yerel deploy kanıtı"}));
  const mount=h("div",{class:"deploy-local-evidence-body"});
  details.append(mount);
  let dispose:(()=>void)|null=null;
  const validScope=unique&&localKey(item.key)&&evidenceDeployName(item.env)&&evidenceDeployName(item.service,true);
  const scopeRevision=deployCardDigest(item.evidence_scope_revision)?item.evidence_scope_revision:null;
  const intent=scopeRevision&&validScope&&!item.stale&&!item.error?deployRecordedIntent(item.expected_intent):null;
  details.addEventListener("toggle",()=>{
    if(!details.isConnected)return;
    if(!details.open){dispose?.();dispose=null;mount.replaceChildren();return;}
    if(mount.childElementCount)return;
    const title=item.key+" · "+item.env+" · "+item.service;
    if(!validScope){
      mount.append(h("section",{class:"local-evidence-inspection",ariaLabel:"Yerel deploy kanıt özeti"},
        h("p",{class:"muted small",textContent:title}),
        h("p",{class:"warn small",textContent:"Görev/ortam kaydı benzersiz veya geçerli değil. Kanıt okunamaz."})));
      return;
    }
    const scope:EvidenceDeployScope={env:item.env,key:item.key,service:item.service};
    let useRecorded=!!intent;
    const sha=h("input",{type:"text",ariaLabel:"Beklenen tam commit SHA",placeholder:"Beklenen commit SHA (40 hex)",autocomplete:"off",spellcheck:false});
    const confirmed=h("input",{type:"checkbox",ariaLabel:"Beklenen SHA doğrulandı"});
    const confirmLabel=h("label",{class:"toggle"},confirmed," Beklenen commit SHA'yı doğruladım");
    const button=h("button",{type:"button",textContent:"Yerel deploy kanıtını oku"});
    const changeSource=h("button",{type:"button",class:"ghost"});
    const source=h("p",{class:"muted small"});
    const body=h("div",{class:"local-evidence-result"});
    const request=():EvidenceDeployRequest|null=>{
      const expected=useRecorded?deployRecordedIntent(intent)?.expected_sha:sha.value;
      return expected&&deployFullSha(expected)&&(useRecorded||confirmed.checked)?{...scope,expected_sha:expected.toLowerCase(),max_age_seconds:3600}:null;
    };
    const reader=evidenceReader(button,body,()=>details.open&&!!request());
    dispose=()=>reader.reset();
    const resetInput=()=>{
      const valid=deployFullSha(sha.value),invalid=sha.value!==""&&!valid;
      sha.setAttribute("aria-invalid",String(invalid));
      confirmed.checked=false;confirmed.disabled=useRecorded||!valid;
      reader.reset(invalid?"Geçersiz commit SHA: tam 40 onaltılık karakter gir; değer değiştirilmez.":useRecorded?
        "Kayıtlı hedefle yalnız yerel kanıtı oku.":"Beklenen tam SHA'yı gir ve doğrula.");
    };
    const updateSource=()=>{
      confirmLabel.hidden=useRecorded;
      sha.readOnly=useRecorded;
      sha.value=useRecorded?intent!.expected_sha:"";
      source.textContent=useRecorded?
        "Hangar'ın kabul edilen deploy isteğinde kaydettiği kesin hedef · "+evidenceEpoch(intent!.accepted_at)+". Güncel HEAD, PR merge SHA veya deploy sonucu değildir.":
        "Bu görev için güncel, kesin kayıtlı hedef yok veya başka SHA seçildi. Hedefi task/PR kaydından doğrula; HEAD ve deploy sonucu otomatik kullanılmaz.";
      changeSource.hidden=!intent;
      changeSource.textContent=useRecorded?"Başka SHA karşılaştır":"Kayıtlı hedefe dön";
      resetInput();
    };
    sha.addEventListener("input",()=>{if(!useRecorded)resetInput();});
    confirmed.addEventListener("change",()=>reader.reset("Beklenen SHA'yı doğrula ve yerel kanıtı oku."));
    changeSource.addEventListener("click",()=>{if(intent){useRecorded=!useRecorded;updateSource();}});
    button.addEventListener("click",()=>{
      const selected=request();
      if(!selected){reader.reset("Hedef eski veya doğrulanamadı. Kartı yenileyip tekrar seç.");return;}
      const expectedIntent=useRecorded?intent:null;
      void reader.read("/deploy/evidence-summary",{...selected},v=>{
        const result=localRecord(v);
        // The service can be remapped and a new intent recorded while the
        // card is open. Reject a result from any different observation.
        if(result.recorded_scope_revision!==scopeRevision){
          // An otherwise valid card can expire while open. Validate the
          // response envelope but expose only unknown until a fresh redraw.
          if(scopeRevision&&result.recorded_scope_revision===null&&localRecord(result.summary).state==="unknown"){
            renderDeployEvidence(v,selected);
            return h("p",{class:"warn small",textContent:"Yerel deploy kanıtı bilinmiyor. Kayıt eski veya kapsam artık doğrulanamıyor; kartı yenile."});
          }
          throw new Error("Deploy kartı kaydı değişti.");
        }
        if(!scopeRevision&&localRecord(result.summary).state!=="unknown")throw new Error("Kayıt kapsamı belirsiz.");
        if(expectedIntent){
          const observed=deployRecordedIntent(result.recorded_expected_intent);
          if(!observed||observed.revision!==expectedIntent.revision||
            observed.expected_sha!==selected.expected_sha||observed.accepted_at!==expectedIntent.accepted_at)throw new Error("Kayıtlı hedef değişti.");
        }
        return renderDeployEvidence(v,selected);
      });
    });
    updateSource();
    mount.append(h("section",{class:"local-evidence-inspection",ariaLabel:"Yerel deploy kanıt özeti"},
      h("p",{class:"muted small",textContent:title+" · Geçmiş yerel kayıt; uzak kontrol veya deploy yapılmaz."}),source,
      h("div",{class:"bar"},sha,changeSource,button),confirmLabel,body));
  });
  return details;
}
