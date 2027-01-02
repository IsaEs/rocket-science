// Local diagnostic output: only a bounded daemon snapshot; no remote queries.
type OutputEntry = {
  id:number; channel:string; action:string; started_at:string; finished_at:string|null;
  status:string; detail:string|null; build:number|null; issue?:string|null; environment?:string|null;
  periodic?:boolean; net?:OutputNet|null;
};
type OutputNet = {
  source:string; operation:string; request_id:string; stage:string; sent:boolean;
  http_status:number|null; error:string|null; error_label:string|null;
};
type OutputSnapshot = {active:OutputEntry[]; history:OutputEntry[]};

function createOutputPanel(panel:HTMLElement,onClose:()=>void,onActivity:(active:string[])=>void=()=>{}):{
  show:(open:boolean)=>void;showErrorsOnly:()=>void
} {
  const channels = [["all","Tümü"],["deploy","Deploy"],["radar","Radar"],["jira","Jira"],
    ["jenkins","Jenkins"],["bitbucket","Bitbucket"],["workflow","Workflow"],["ai","AI"],["ted","Hangar"]];
  const picker = h("select",{ariaLabel:"Output kanalı"},...channels.map(([value,textContent])=>h("option",{value,textContent})));
  const outcome = h("select",{ariaLabel:"Sonuç filtresi"},...[["all","Tüm sonuçlar"],["error","Yalnız hatalar"],["success","Yalnız başarılı"],["network","Yalnız dış çağrılar"]]
    .map(([value,textContent])=>h("option",{value,textContent})));
  const periodicBox = h("input",{type:"checkbox",checked:false,ariaLabel:"Periyodik kayıtları göster"});
  const latest = h("div",{class:"output-summary",role:"status"});
  const rows = h("div",{class:"output-rows",tabIndex:0,ariaLabel:"İşlem geçmişi"});
  const detail = h("pre",{class:"output-detail",tabIndex:0,ariaLabel:"İşlem ayrıntısı",textContent:"Ayrıntı için soldan bir kayıt seçin."});
  let selectedId = -1;
  const follow = h("input",{type:"checkbox",checked:true,ariaLabel:"Otomatik kaydır"});
  const close = h("button",{type:"button",textContent:"Kapat",ariaLabel:"Output kapat"});
  const refresh = h("button",{type:"button",textContent:"Yenile"});
  const stageLabels:Record<string,string> = {
    local_preflight:"Yerel ön kontrol",awaiting_permission:"Yerel onay bekleniyor",comm_started:"İletişim başladı",
    http_result:"HTTP sonucu alındı",response_validation:"Yanıt doğrulaması"
  };
  const statusLabels:Record<string,string> = {
    running:"Çalışıyor / cevap bekliyor",success:"Tamamlandı",error:"Hata",cancelled:"Durduruldu",waiting:"Beklemede"
  };
  let snapshot:OutputSnapshot = {active:[],history:[]};
  // Cached diagnostic history remains useful during a daemon outage, but is
  // not evidence of the current state. Reopening also requires a fresh read.
  let freshness:"loading"|"fresh"|"stale"="loading";
  let snapshotAt:string|null=null;
  let fingerprint = "";
  let timer:number|undefined;
  let pending:AbortController|undefined;
  let generation = 0;
  const elapsedLabels = new Map<number,HTMLElement>();
  const clock=(value:string)=>new Date(value).toLocaleTimeString("tr-TR");
  const snapshotClock=(value:string)=>new Date(value).toLocaleString("tr-TR");
  const duration=(entry:OutputEntry)=>Math.max(0,(Date.parse(entry.finished_at??(freshness!=="fresh"&&snapshotAt?snapshotAt:new Date().toISOString()))-Date.parse(entry.started_at))/1000).toFixed(1)+"s";
  const matches=(entry:OutputEntry)=>(periodicBox.checked||!entry.periodic)
    &&(picker.value==="all"||entry.channel===picker.value||
      (picker.value==="radar"&&["jira","jenkins","bitbucket"].includes(entry.channel)))
    &&(outcome.value==="all"||(outcome.value==="network"?!!entry.net:entry.status===outcome.value));
  // Only an actually received status is shown; otherwise the stage says how far it got.
  const netSummary=(entry:OutputEntry)=>{
    const n=entry.net;if(!n)return "";
    const parts=[n.sent?"gönderildi":"yerel, gönderilmedi"];
    if(n.http_status!=null)parts.push("HTTP "+n.http_status);
    if(n.error_label)parts.push(n.error_label);
    return parts.join(" · ");
  };
  function entryRow(entry:OutputEntry):HTMLElement {
    const elapsed=h("span",{textContent:duration(entry)});
    if(!entry.finished_at)elapsedLabels.set(entry.id,elapsed);
    const label=[entry.action+(entry.build!=null?" #"+entry.build:""),entry.issue,entry.environment].filter(Boolean).join(" · ");
    const line = h("div",{class:"output-line output-row output-"+entry.status+(entry.id===selectedId?" selected":""),role:"button",tabIndex:0},
      h("time",{textContent:clock(entry.started_at)}),
      h("span",{textContent:entry.channel.toUpperCase()}),
      h("strong",{textContent:statusLabels[entry.status]??entry.status}),
      h("span",{},label+" · ",elapsed,entry.net?" · "+netSummary(entry):entry.detail?" · "+entry.detail:""));
    const choose=()=>{selectedId=entry.id;showDetail(entry);rows.querySelectorAll(".output-row.selected").forEach(e=>e.classList.remove("selected"));line.classList.add("selected");};
    line.addEventListener("click",choose);
    line.addEventListener("keydown",e=>{if(e.key==="Enter"||e.key===" "){e.preventDefault();choose();}});
    return line;
  }
  function showDetail(entry:OutputEntry):void{
    detail.textContent=[
      `${entry.channel.toUpperCase()} · ${entry.action}${entry.build!=null?" #"+entry.build:""}`,
      freshness==="fresh"?"":`Son alınan kayıt · canlı durum doğrulanmadı (${snapshotAt?snapshotClock(snapshotAt):"—"})`,
      `Durum: ${statusLabels[entry.status]??entry.status}`,
      `Başladı: ${clock(entry.started_at)}`,
      entry.finished_at?`Bitti: ${clock(entry.finished_at)} (${duration(entry)})`:`Süre: ${duration(entry)} (${freshness==="fresh"?"sürüyor":"son kayıt"})`,
      entry.issue?`İş: ${entry.issue}`:"",entry.environment?`Ortam: ${entry.environment}`:"",
      ...(entry.net?[
        `\nDış çağrı: ${entry.net.source} · ${entry.net.operation}`,
        `İstek kimliği (yerel): ${entry.net.request_id}`,
        `Aşama: ${stageLabels[entry.net.stage]??entry.net.stage}`,
        `Gerçek gönderim: ${entry.net.sent?"evet, iletişim başladı":"hayır, yalnız yerel"}`,
        `HTTP durumu: ${entry.net.http_status!=null?entry.net.http_status:"alınmadı / bilinmiyor"}`,
        `Hata sınıfı: ${entry.net.error_label??"yok"}`,
        "URL, başlık, kimlik bilgisi, istek ve yanıt içeriği kaydedilmez. Otomatik yeniden deneme yok."]:[]),
      entry.detail?`\n${entry.detail}`:""].filter(Boolean).join("\n");
  }
  function draw():void{
    const active=snapshot.active.filter(matches);
    const history=snapshot.history.filter(matches);
    // Never interpret a filter or an unverified snapshot as "nothing running".
    if(freshness!=="fresh"){
      latest.replaceChildren(h("span",{class:freshness==="stale"?"warn":"muted",textContent:
        freshness==="loading"?"Output güncelleniyor…":snapshotAt?"Output güncel değil. Hangar bağlantısı yeniden deneniyor.":"Output bilgisi alınamadı. Hangar bağlantısı yeniden deneniyor."}),
        ...(snapshotAt?[h("span",{class:"muted",textContent:"Son alınan kayıt: "+snapshotClock(snapshotAt)+" · canlı durum doğrulanmadı."})]:[]));
    }else{
      const last=[...history].reverse().find(e=>e.status==="success");
      latest.replaceChildren(
        h("span",{textContent:active.length?active.length+" işlem sürüyor: "+active.map(e=>e.action).join(" · "):
          snapshot.active.length?"Seçili filtrede çalışan işlem yok.":"Şu anda çalışan işlem yok."}),
        h("span",{class:"muted",textContent:last?"Son başarılı: "+last.action+" · "+clock(last.finished_at??last.started_at):"Seçili filtrede başarılı işlem yok."}));
    }
    const entries=[...history,...active];
    const oldScroll=rows.scrollTop;
    elapsedLabels.clear();
    const emptyText=!snapshotAt?"Output kayıtları henüz doğrulanmadı.":
      snapshot.active.length||snapshot.history.length?"Seçili filtreye uyan kayıt yok.":
        freshness==="fresh"?"Henüz kayıt yok. Hangar işlemleri burada görünecek.":"Son alınan kayıtta işlem yok; güncel durum bilinmiyor.";
    rows.replaceChildren(...(entries.length?entries.map(entryRow):[h("p",{class:"muted",textContent:emptyText})]));
    rows.scrollTop=follow.checked?rows.scrollHeight:oldScroll;
    // The selected row follows the newest snapshot; clear it when it left the list or filter.
    const current=entries.find(e=>e.id===selectedId);
    if(current)showDetail(current);
    else if(selectedId!==-1){selectedId=-1;detail.textContent="Ayrıntı için soldan bir kayıt seçin.";}
  }
  async function fetchOutput():Promise<void>{
    if(pending||panel.hidden)return;
    const controller=new AbortController();
    pending=controller;
    const seq=generation;
    const timeout=window.setTimeout(()=>controller.abort(),3000);
    try{
      const data=await api<OutputSnapshot>("/output",{signal:controller.signal});
      if(seq!==generation||panel.hidden)return;
      // Browser footer reuses the visible Output snapshot, so it stays fresh
      // without an extra /activity request or polling a hidden full history.
      const validRows=(entries:unknown):entries is OutputEntry[]=>Array.isArray(entries)&&entries.every(e=>
        e!==null&&typeof e==="object"&&Number.isFinite(e.id)&&typeof e.channel==="string"&&typeof e.action==="string"&&
        typeof e.status==="string"&&typeof e.started_at==="string"&&Number.isFinite(Date.parse(e.started_at))&&
        (e.finished_at===null||(typeof e.finished_at==="string"&&Number.isFinite(Date.parse(e.finished_at)))));
      const next=JSON.stringify(data);
      const changed=next!==fingerprint||freshness!=="fresh";
      // Identical, previously validated snapshots need no repeat row parsing.
      if(changed&&(!validRows(data?.active)||!validRows(data?.history)))throw new Error("Invalid Output snapshot");
      onActivity(data.active.map(e=>e.action).slice(0,8));
      snapshotAt=new Date().toISOString();
      freshness="fresh";
      if(changed){
        snapshot=data;fingerprint=next;draw();
      }else{
        // No large DOM rebuild for unchanged history: update only live durations.
        for(const entry of data.active){
          const elapsed=elapsedLabels.get(entry.id);
          if(elapsed)elapsed.textContent=duration(entry);
          if(entry.id===selectedId)showDetail(entry);
        }
      }
    }catch{
      if(seq===generation&&!panel.hidden&&freshness!=="stale"){
        freshness="stale";
        draw();
      }
    }finally{
      clearTimeout(timeout);
      if(pending===controller)pending=undefined;
    }
  }
  panel.replaceChildren(
    h("div",{class:"output-toolbar"},h("strong",{textContent:"OUTPUT"}),picker,outcome,
      h("label",{},periodicBox,"Periyodik"),h("label",{},follow,"Otomatik kaydır"),h("span",{class:"grow"}),refresh,close),latest,adjustableSplit("output","output-split",rows,h("div",{class:"output-detail-pane"},detail),0.62));
  picker.addEventListener("change",draw);outcome.addEventListener("change",draw);periodicBox.addEventListener("change",draw);
  refresh.addEventListener("click",()=>void fetchOutput());
  close.addEventListener("click",onClose);
  const show=(open:boolean)=>{
    generation++;
    if(timer!==undefined){clearInterval(timer);timer=undefined;}
    if(!open){pending?.abort();pending=undefined;return;}
    freshness="loading";
    draw();void fetchOutput();timer=window.setInterval(()=>void fetchOutput(),1000);
  };
  // Only the fixed local result selector changes. Other user-selected filters
  // and the normal dock guard remain untouched.
  return {show,showErrorsOnly:()=>{outcome.value="error";draw();}};
}
