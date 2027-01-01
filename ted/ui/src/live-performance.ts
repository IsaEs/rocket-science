// A short, explicit local observation, distinct from imported synthetic A/B
// evidence. Only the daemon's own counters and browser timer observations.
// The run lives in this document (including screen navigation), never storage.
type LivePerfSample = {
  instance: string | null; elapsed: number; observedAt: string | null;
  cpu: number | null; resident: number | null; timerLate: number | null;
};
type LivePerfRun = {
  samples: LivePerfSample[]; state: "idle" | "running" | "complete" | "cancelled" | "error";
  reason: string;
};
const livePerfDurationMs=30_000, livePerfIntervalMs=2_000, livePerfMaxSamples=16;
const livePerfRun: LivePerfRun={samples:[],state:"idle",reason:""};
let livePerfGeneration=0, livePerfNext: ReturnType<typeof setTimeout>|undefined;
let livePerfDeadline: ReturnType<typeof setTimeout>|undefined;
let livePerfRequest: AbortController|null=null;
let livePerfRefresh: (()=>void)|null=null;

function livePerfNumber(value:unknown):number|null {
  return typeof value==="number"&&Number.isSafeInteger(value)&&value>=0?value:null;
}
function parseLivePerfSample(raw:unknown,timerLate:number|null):LivePerfSample {
  if(!raw||typeof raw!=="object")throw new Error("invalid sample");
  const envelope=raw as Record<string,unknown>;
  if(envelope.schema_version!==1||envelope.scope!=="ted_daemon_process_only"||
      !envelope.resources||typeof envelope.resources!=="object")throw new Error("invalid scope");
  const resource=envelope.resources as Record<string,unknown>;
  const elapsed=livePerfNumber(envelope.elapsed_ms);
  if(elapsed===null)throw new Error("invalid clock");
  const instance=typeof envelope.instance==="string"&&/^[0-9a-f]{64}$/.test(envelope.instance)?envelope.instance:null;
  const observedAt=typeof resource.observed_at==="string"&&resource.observed_at.length<=40&&
    Number.isFinite(Date.parse(resource.observed_at))?resource.observed_at:null;
  const sampled=(resource.status==="sampled"||resource.status==="partial")&&!!instance&&!!observedAt;
  return {instance:sampled?instance:null,elapsed,observedAt:sampled?observedAt:null,
    cpu:sampled?livePerfNumber(resource.cpu_time_ms):null,
    resident:sampled?livePerfNumber(resource.resident_bytes):null,timerLate};
}
function livePerfCpu(previous:LivePerfSample|undefined,next:LivePerfSample):number|null {
  // No deltas across daemon restarts, clock regression or unavailable samples.
  if(!previous||!previous.instance||previous.instance!==next.instance||previous.cpu===null||
    next.cpu===null||next.cpu<previous.cpu||next.elapsed<=previous.elapsed)return null;
  return 100*(next.cpu-previous.cpu)/(next.elapsed-previous.elapsed);
}
function stopLivePerf(state:LivePerfRun["state"],reason=""):void {
  livePerfGeneration++;
  if(livePerfNext!==undefined)clearTimeout(livePerfNext);
  if(livePerfDeadline!==undefined)clearTimeout(livePerfDeadline);
  livePerfNext=undefined;livePerfDeadline=undefined;
  livePerfRequest?.abort();livePerfRequest=null;
  livePerfRun.state=state;livePerfRun.reason=reason;
  livePerfRefresh?.();
}
function startLivePerf():void {
  if(livePerfRun.state==="running")return;
  stopLivePerf("running");livePerfRun.samples=[];
  const generation=livePerfGeneration,start=performance.now();
  const alive=()=>generation===livePerfGeneration&&livePerfRun.state==="running";
  livePerfDeadline=setTimeout(()=>{if(alive())stopLivePerf("complete");},livePerfDurationMs);
  const tick=async(due:number|null):Promise<void>=>{
    if(!alive())return;
    const now=performance.now();
    if(now-start>=livePerfDurationMs||livePerfRun.samples.length>=livePerfMaxSamples){stopLivePerf("complete");return;}
    const request=new AbortController();livePerfRequest=request;
    const timeout=setTimeout(()=>request.abort(),Math.min(livePerfIntervalMs,livePerfDurationMs-(now-start)));
    try{
      const raw=await api<unknown>("/performance/sample",{method:"GET",signal:request.signal,cache:"no-store"});
      if(!alive())return;
      if(performance.now()-start>=livePerfDurationMs){stopLivePerf("complete");return;}
      const sample=parseLivePerfSample(raw,due===null?null:Math.max(0,now-due));
      livePerfRun.samples.push(sample);
      livePerfRefresh?.();
      if(livePerfRun.samples.length>=livePerfMaxSamples){stopLivePerf("complete");return;}
      const nextDue=performance.now()+livePerfIntervalMs;
      livePerfNext=setTimeout(()=>void tick(nextDue),livePerfIntervalMs);
    }catch{
      if(alive())stopLivePerf("error","Örnek alınamadı veya zaman aşımı. Kısmi gözlem korunuyor.");
    }finally{
      clearTimeout(timeout);if(livePerfRequest===request)livePerfRequest=null;
    }
  };
  livePerfRefresh?.();void tick(null);
}
window.addEventListener("pagehide",()=>{if(livePerfRun.state==="running")stopLivePerf("cancelled");});

function livePerformancePanel():HTMLElement {
  const start=h("button",{type:"button",textContent:"30 sn yerel ölçüm başlat"});
  const cancel=h("button",{type:"button",textContent:"Ölçümü durdur"});
  const clear=h("button",{type:"button",textContent:"Ölçümü temizle"});
  const status=h("p",{role:"status",class:"muted"});
  const results=h("div",{class:"performance-table-wrap"});
  const section=h("section",{class:"performance-panel performance-card live-performance",ariaLabel:"Gerçek yerel gözlem"},
    h("h2",{textContent:"Gerçek yerel gözlem · en çok 30 sn"}),
    h("p",{class:"muted",textContent:"Yalnız Hangar daemon süreci CPU ve yerleşik bellek (Windows Working Set / diğer platform RSS). WebView, terminal, çocuk süreçler, toplam VDI kaynakları ve private bellek dahil değil. Ekranlar arasında geçiş yapabilirsiniz; aynı pencere içinde süre dolana kadar gözlem devam eder. Otomatik iş yükü, dosyaya yazma veya dış ağ isteği yok."}),
    h("p",{class:"muted",textContent:"CPU: tek mantıksal çekirdek %100, çok çekirdekte aşabilir. Zamanlayıcı gecikmesi tarayıcı/VDI planlamasını da içerir; işlem ya da girdi gecikmesi değildir. Örnek tepe değerleri kesin tepe veya bellek kaçağı kanıtı değildir."}),
    h("div",{class:"bar"},start,cancel,clear),status,results);
  const draw=()=>{
    start.disabled=livePerfRun.state==="running";
    cancel.disabled=livePerfRun.state!=="running";
    clear.disabled=livePerfRun.state==="running"||livePerfRun.state==="idle";
    const labels={idle:"Ölçüm başlatılmadı.",running:"Ölçüm yapılıyor.",complete:"Ölçüm tamamlandı.",cancelled:"Ölçüm durduruldu.",error:livePerfRun.reason};
    status.textContent=labels[livePerfRun.state]+" "+livePerfRun.samples.length+" örnek.";
    const value=(n:number|null,unit="")=>n!==null?n.toFixed(1)+unit:"Bilinmiyor";
    const rows=livePerfRun.samples.map((sample,i)=>h("tr",{},
      h("td",{textContent:sample.observedAt??"Bilinmiyor"}),
      h("td",{textContent:value(livePerfCpu(livePerfRun.samples[i-1],sample),"%")}),
      h("td",{textContent:value(sample.resident===null?null:sample.resident/1048576," MiB")}),
      h("td",{textContent:value(sample.timerLate," ms")})));
    results.replaceChildren(...(rows.length?[h("table",{},h("thead",{},h("tr",{},
      ...["Gözlem (UTC)","Daemon CPU","Daemon RSS","Zamanlayıcı geç kalma"].map(textContent=>h("th",{textContent})))),
      h("tbody",{},...rows))]:[]));
  };
  start.addEventListener("click",startLivePerf);
  cancel.addEventListener("click",()=>{if(livePerfRun.state==="running")stopLivePerf("cancelled");});
  clear.addEventListener("click",()=>{if(livePerfRun.state!=="running"){livePerfRun.samples=[];stopLivePerf("idle");}});
  livePerfRefresh=()=>{if(section.isConnected)draw();else livePerfRefresh=null;};
  draw();return section;
}
