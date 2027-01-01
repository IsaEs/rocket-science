// Manually pasted model JSON is untrusted. Preview delegates strict parsing to
// the shared Rust core; local presentation uses only this fixed typed switch.
type AiUiAction = "open_output" | "close_output" | "open_agent_manager";
type AiUiPlan = { revision:string; actions:AiUiAction[] };
const AI_UI_MAX_BYTES=4096;
const AI_UI_ACTIONS: Record<AiUiAction,{title:string;description:string}> = {
  open_output:{title:"Output panelini aç",description:"Yalnız yerel işlem geçmişini göster. Terminal, Trace veya Pod logları açıksa değişiklik yapma."},
  close_output:{title:"Output panelini kapat",description:"Yalnız Output panelini kapat. Başka bir paneli veya terminali kapatma."},
  open_agent_manager:{title:"Agent Manager ekranını aç",description:"Yalnız yerel kayıtlı oturum ve süreç kanıtı görünümünü aç. Ajan başlatma, durdurma, devam ettirme veya çıktı paylaşma yok."},
};
const AI_UI_EXAMPLE=JSON.stringify({schema_version:1,actions:[{action:"open_output"},{action:"open_agent_manager"}]},null,2);

function aiUiBounded(raw:string): boolean {
  return raw.length<=AI_UI_MAX_BYTES && new TextEncoder().encode(raw).byteLength<=AI_UI_MAX_BYTES
    && raw.trim().length>0;
}
function aiUiIsAction(value:unknown): value is AiUiAction {
  return typeof value==="string" && Object.prototype.hasOwnProperty.call(AI_UI_ACTIONS,value);
}
function aiUiObject(value:unknown): value is Record<string,unknown> {
  return typeof value==="object" && value!==null && !Array.isArray(value);
}
function aiUiKeys(value:Record<string,unknown>,keys:string[]):boolean {
  const actual=Object.keys(value).sort(),expected=keys.slice().sort();
  return actual.length===expected.length&&actual.every((key,index)=>key===expected[index]);
}
function aiUiDecode(value:unknown):AiUiPlan {
  if(!aiUiObject(value) || !aiUiKeys(value,["schema_version","revision","steps","effect","preview_only","human_review_required","automatic_execution"])
    || value.schema_version!==1 || typeof value.revision!=="string" || !/^[0-9a-f]{64}$/.test(value.revision)
    || value.effect!=="local_presentation" || value.preview_only!==true || value.human_review_required!==true
    || value.automatic_execution!==false || !Array.isArray(value.steps) || value.steps.length<1 || value.steps.length>3) throw new Error("Invalid preview");
  const actions:AiUiAction[]=[];
  for(const step of value.steps){
    if(!aiUiObject(step)||!aiUiKeys(step,["action","title","description"])||!aiUiIsAction(step.action)
      ||actions.includes(step.action)||step.title!==AI_UI_ACTIONS[step.action].title
      ||step.description!==AI_UI_ACTIONS[step.action].description)throw new Error("Invalid preview step");
    actions.push(step.action);
  }
  return {revision:value.revision,actions};
}
function aiUiSamePlan(a:AiUiPlan,b:AiUiPlan):boolean {
  return a.revision===b.revision && a.actions.length===b.actions.length
    && a.actions.every((action,index)=>action===b.actions[index]);
}

async function renderAiUiActions():Promise<void> {
  const mount=view;
  const raw=h("textarea",{rows:9,ariaLabel:"AI arayüz önerisi JSON",spellcheck:false,autocomplete:"off",placeholder:AI_UI_EXAMPLE});
  const previewBtn=h("button",{type:"button",textContent:"Yerel eylem önizle"});
  const example=h("button",{type:"button",textContent:"Örnek JSON"});
  const clear=h("button",{type:"button",textContent:"Temizle"});
  const cancel=h("button",{type:"button",textContent:"İptal"});
  const reviewed=h("input",{type:"checkbox"});
  const status=h("p",{class:"muted small",role:"status"});
  const steps=h("div",{class:"ai-ui-steps"});
  let epoch=0,pending=false;
  let plan:AiUiPlan|null=null;
  let snapshot="",voiceProposalRaw="";
  const applied=new Set<AiUiAction>();
  const clickButtons=new Map<AiUiAction,HTMLButtonElement>();

  /** No generic navigation, arbitrary selector, dynamic dispatch or PTY call.
   * Every admitted action is a fixed local presentation operation. */
  function aiUiApplyOne(action:AiUiAction):boolean {
    switch(action){
      case "open_output":return utilityDock.presentOutputOnly(true);
      case "close_output":return utilityDock.presentOutputOnly(false);
      case "open_agent_manager":show("agents");return true;
    }
  }


  function alive(ticket:number):boolean{return epoch===ticket&&status.isConnected&&mount.contains(status);}
  function controls():void{
    previewBtn.disabled=pending||!aiUiBounded(raw.value);
    cancel.disabled=!pending;
    reviewed.disabled=pending||!plan||!isDesktop;
    for(const [action,btn] of clickButtons)btn.disabled=pending||!plan||!isDesktop||!reviewed.checked||applied.has(action);
  }
  function reset():void{
    plan=null;snapshot="";reviewed.checked=false;applied.clear();clickButtons.clear();steps.replaceChildren();
  }
  function changed(message:string):void{
    ++epoch;pending=false;reset();status.textContent=message;controls();
  }
  raw.addEventListener("input",()=>{voiceProposalRaw="";changed(raw.value.length>AI_UI_MAX_BYTES||new TextEncoder().encode(raw.value).byteLength>AI_UI_MAX_BYTES
    ?"JSON 4096 UTF-8 bayt sınırını aştı. Metin kesilmedi.":"Öneri değişti. Yeniden önizle.");});
  example.addEventListener("click",()=>{voiceProposalRaw="";raw.value=AI_UI_EXAMPLE;changed("Örnek yerleştirildi. Henüz doğrulanmadı veya uygulanmadı.");});
  clear.addEventListener("click",()=>{voiceProposalRaw="";raw.value="";changed("Öneri temizlendi.");});
  cancel.addEventListener("click",()=>changed("Yerel önizleme iptal edildi. Hiçbir eylem uygulanmadı."));
  reviewed.addEventListener("change",controls);
  async function preview(input:string):Promise<AiUiPlan>{
    if(!aiUiBounded(input))throw new Error("Proposal too large");
    // Preserve raw JSON, especially duplicate keys. Never JSON.parse model
    // output and re-serialize it before the Rust validator sees it.
    return aiUiDecode(await api<unknown>("/ai-ui/preview",{method:"POST",body:JSON.stringify({proposal:input})}));
  }
  async function handle(action:AiUiAction):Promise<void>{
    if(pending||!plan||!reviewed.checked||!isDesktop||applied.has(action)||!plan.actions.includes(action)||raw.value!==snapshot)return;
    const ticket=++epoch,saved=plan,input=snapshot;
    pending=true;status.textContent="Öneri yeniden doğrulanıyor…";controls();
    try{
      const fresh=await preview(input);
      if(!alive(ticket))return;
      if(!aiUiSamePlan(saved,fresh)||raw.value!==input||!reviewed.checked||plan!==saved){
        reset();status.textContent="Öneri değişti. Yeniden önizle ve incele.";return;
      }
      // Local adapter consumes only the individually clicked action. The
      // preview is not permission to apply other steps or replay later.
      reviewed.checked=false;
      if(!aiUiApplyOne(action)){
        status.textContent="Değişiklik yapılmadı. Bu panel işlemi Terminal, Trace veya Pod loglarına dokunmaz.";return;
      }
      applied.add(action);
      const btn=clickButtons.get(action);
      if(btn)btn.textContent="Uygulandı";
      if(mount.isConnected)status.textContent="Yalnız seçilen yerel eylem uygulandı. Diğer adımlar çalıştırılmadı.";
    }catch{
      if(alive(ticket)){reset();status.textContent="Öneri yeniden doğrulanamadı. Hiçbir eylem uygulanmadı.";}
    }finally{if(alive(ticket)){pending=false;controls();}}
  }
  function draw(p:AiUiPlan):void{
    clickButtons.clear();
    const list=h("ol",{class:"ai-ui-list"});
    for(const action of p.actions){
      const label=AI_UI_ACTIONS[action],button=h("button",{type:"button",textContent:"Yalnız bu adımı uygula",ariaLabel:"Uygula: "+label.title});
      button.addEventListener("click",()=>void handle(action));clickButtons.set(action,button);
      list.append(h("li",{class:"card"},
        h("strong",{textContent:label.title}),h("p",{class:"muted small",textContent:label.description}),h("code",{textContent:action}),button));
    }
    steps.replaceChildren(
      h("h3",{textContent:"Tam eylem önizlemesi · henüz uygulanmadı"}),
      h("p",{class:"small",textContent:"Revizyon SHA256: "+p.revision}),list,
      h("p",{class:"muted small",textContent:"Yalnız tek tek, yeniden onaylayarak uygulayabilirsin. Başka ekrana geçersen kalan öneri uygulanmaz."}));
    controls();
  }
  previewBtn.addEventListener("click",()=>void (async()=>{
    if(pending||!aiUiBounded(raw.value))return;
    const ticket=++epoch,input=raw.value;
    reset();pending=true;status.textContent="Yerel öneri doğrulanıyor…";controls();
    try{
      const result=await preview(input);
      if(!alive(ticket)||raw.value!==input)return;
      snapshot=input;plan=result;draw(result);
      status.textContent="Öneri hazır. Yalnız yerel sunum eylemleri; hiçbir adım uygulanmadı.";
    }catch{
      if(alive(ticket)){reset();status.textContent="Öneri reddedildi. Yalnız tanımlı eylemler ve birebir JSON şeması geçerli; bilinmeyen/tekrar alan ve eylemlere izin yok.";}
    }finally{if(alive(ticket)){pending=false;controls();}}
  })());
  mount.replaceChildren(
    h("h2",{textContent:"AI · Arayüz eylemleri"}),
    h("p",{class:"muted",textContent:"Sesli komut veya elle yapıştırılan öneri JSON’u yalnız yerel görünüm değişiklikleri içindir. Model yanıtı otomatik çalıştırılmaz; dış sistem, terminal, dosya ve onay işlemleri yok."}),
    createVoiceUiInput(mount,()=>{
      if(voiceProposalRaw&&raw.value===voiceProposalRaw){
        raw.value="";voiceProposalRaw="";changed("Sesli komut değişti. Önceki ses önerisi iptal edildi.");
      }
    },proposal=>{
      // Do not overwrite a manually entered/reviewed proposal, including one
      // edited while the model request was in progress.
      if(raw.value.trim()!=="")return false;
      raw.value=proposal;voiceProposalRaw=proposal;changed("Model önerisi yalnız önizleme için hazır.");
      previewBtn.click();return true;
    }),
    h("section",{class:"card ai-ui-card"},h("h3",{textContent:"İzinli yerel eylemler"}),
      ...Object.entries(AI_UI_ACTIONS).map(([id,label])=>h("p",{class:"small"},h("code",{textContent:id})," · ",label.description)),
      h("p",{class:"small",textContent:"JSON biçimi: schema_version 1, actions dizisi (en çok 3 benzersiz öğe); ek alan yok. Öneri en çok 4096 UTF-8 bayt."}),
      raw,h("div",{class:"bar"},example,previewBtn,cancel,clear),status),
    h("section",{class:"card ai-ui-card"},h("h3",{textContent:"İnsan incelemesi"}),
      h("label",{class:"ai-ui-consent"},reviewed,"Tüm öneriyi inceledim. Yalnız tıklayacağım tek yerel görünüm eylemine izin veriyorum."),
      h("p",{class:"muted small",textContent:isDesktop?"Yerel görünüm değişikliği dışında işlem yok.":"Tarayıcıda yalnız önizleme kullanılabilir. Uygulama için Hangar masaüstünü aç."}),
      steps));
  controls();
}
