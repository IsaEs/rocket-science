// Explicit local preview of performance-budget.py's normalized v1 artifact.
// The JSON is evidence supplied by the user, not a trusted or live measurement.
const performanceReportMaxBytes = 256 * 1024;
const performanceReportRunNames = ["native-01-A.json","native-02-B.json","native-03-B.json","native-04-A.json",
  "native-05-A.json","native-06-B.json","native-07-B.json","native-08-A.json"] as const;
const performanceSoakMetrics = [
  ["soak_terminal_hide","Terminal gizle"], ["soak_issue_list","İş listesi"], ["soak_filter","Filtre"],
  ["soak_clear","Filtre temizle"], ["soak_today","Günüm"], ["soak_terminal_show","Terminal göster"],
  ["soak_terminal_input","Terminal girdi"],
] as const;
const performanceSingleMetrics = [
  ["startup_first_observed_usable","İlk kullanılabilir pencere"], ["first_issue_list","İlk iş listesi"],
  ["filter","Filtre"], ["clear_filter","Filtre temizle"], ["today","Günüm"],
  ["cached_issue_list","Önbellekli iş listesi"], ["terminal_open_and_start","Terminal aç / başlat"],
  ["terminal_round_trip","Terminal gidiş-dönüş"],
] as const;
const performanceResources = [
  ["one_core_cpu_percent_lower_bound","CPU alt sınırı (% tek çekirdek)"],
  ["private_peak_sampled_mib","Örneklenen private bytes tepe (MiB)"],
  ["private_last_window_median_mib","Son pencere private bytes medyan (MiB)"],
  ["working_set_sum_peak_sampled_mib","Working set toplam tepe (MiB)"],
] as const;
const performanceComparisonReasons = {
  environment_metadata_mismatch:"Ortam meta verileri farklı.",
  non_sequential_process_blocks:"Bloklar ardışık değil.",
  insufficient_process_sample_coverage:"Süreç örnek kapsamı yetersiz.",
} as const;
type PerformanceReason=keyof typeof performanceComparisonReasons;
type PerformanceQuantiles={sample_count:number;p50_ms:number;p95_ms:number};
type PerformancePair={A:PerformanceQuantiles;B:PerformanceQuantiles;delta:number};
type PerformanceObservations={A:number[];B:number[];delta:number|null};
type PerformancePhase={sample_count:number;coverage_fraction:number;maximum_sample_gap_ms:number|null;actual_seconds:number;
  sampled:null|{cpu:number;privatePeak:number;privateLast:number;workingSetPeak:number}};
type PerformanceRun={file:string;binary_sha256:string;issue_count:number;logical_processors:number;environment_metadata_sha256:string;
  started_epoch_ms:number|null;finished_epoch_ms:number|null;requested_idle_seconds:number;requested_soak_seconds:number;
  native_window_first_observed_ms:number;soak_actions:number;soak_actions_per_second:number;idle:PerformancePhase;soak:PerformancePhase;
  blockQuantiles:Record<string,PerformanceQuantiles>;observations:Record<string,number>};
type PerformanceComparison={state:"incomplete";missing:string[]}|{state:"incomparable";reasons:PerformanceReason[]}
  |{state:"matched_artifact_metadata";identical:boolean;latencies:PerformancePair[];singles:PerformanceObservations[];native:{idle:PerformanceObservations[];soak:PerformanceObservations[]}};
type PerformanceReport={context:{reference_commit:string;candidate_commit:string;reference_sha256:string;candidate_sha256:string;architecture:"X64"|"ARM64"};
  bundle:string;files:{name:string;sha256:string;size_bytes:number}[];comparisons:[PerformanceComparison,PerformanceComparison];runs:PerformanceRun[];extended:PerformanceRun|null};
type PerformanceObject=Record<string,unknown>;
function perfRequire(condition:unknown):asserts condition{if(!condition)throw new Error("Invalid normalized report");}
function perfRecord(v:unknown):PerformanceObject{perfRequire(v!==null&&typeof v==="object"&&!Array.isArray(v));return v as PerformanceObject;}
function perfKeys(v:unknown,keys:readonly string[]):PerformanceObject{
  const obj=perfRecord(v);perfRequire(Object.keys(obj).length===keys.length&&keys.every(k=>Object.hasOwnProperty.call(obj,k)));return obj;
}
function perfNumber(v:unknown,min=0,max=Number.MAX_SAFE_INTEGER):number{
  perfRequire(typeof v==="number"&&Number.isFinite(v)&&v>=min&&v<=max);return v;
}
function perfInt(v:unknown,min=0,max=Number.MAX_SAFE_INTEGER):number{const n=perfNumber(v,min,max);perfRequire(Number.isInteger(n));return n;}
function perfDigest(v:unknown,len=64):string{perfRequire(typeof v==="string"&&v.length===len&&/^[0-9a-f]+$/.test(v));return v;}
function perfEnum<T extends string>(v:unknown,allowed:readonly T[]):T{perfRequire(typeof v==="string"&&(allowed as readonly string[]).includes(v));return v as T;}
function perfList(v:unknown,max:number):unknown[]{perfRequire(Array.isArray(v)&&v.length<=max);return v;}
function perfNames<T extends string>(v:unknown,allowed:readonly T[]):T[]{
  const list=perfList(v,allowed.length).map(x=>perfEnum(x,allowed));perfRequire(new Set(list).size===list.length);return list;
}
function perfSameMembers(a:readonly string[],b:readonly string[]):boolean{return a.length===b.length&&a.every(x=>b.includes(x));}
function perfQuantiles(v:unknown):PerformanceQuantiles{
  const o=perfKeys(v,["sample_count","p50_ms","p95_ms"]);
  const q={sample_count:perfInt(o.sample_count,1,32000),p50_ms:perfNumber(o.p50_ms,0,3600000),p95_ms:perfNumber(o.p95_ms,0,3600000)};
  perfRequire(q.p50_ms<=q.p95_ms);return q;
}
function perfTwo(v:unknown,max=Number.MAX_SAFE_INTEGER):number[]{
  perfRequire(Array.isArray(v)&&v.length===2);return v.map(x=>perfNumber(x,0,max));
}
function perfDelta(v:unknown,expected:number,rounding:number):number{
  const n=perfNumber(v,-Number.MAX_SAFE_INTEGER,Number.MAX_SAFE_INTEGER);perfRequire(Math.abs(n-expected)<=rounding);return n;
}
function perfMemory(v:unknown):{peak:number;last:number}{
  const m=perfKeys(v,["first_window_median_mib","last_window_median_mib","peak_sampled_mib","growth_percent"]);
  const first=perfNumber(m.first_window_median_mib),last=perfNumber(m.last_window_median_mib),peak=perfNumber(m.peak_sampled_mib);
  perfRequire(first<=peak&&last<=peak);if(m.growth_percent!==null)perfNumber(m.growth_percent,-100);return {peak,last};
}
function perfPhase(v:unknown,requestedSeconds:number):PerformancePhase{
  const o=perfKeys(v,["sample_count","coverage_fraction","maximum_sample_gap_ms","actual_seconds","sampled"]);
  const sample_count=perfInt(o.sample_count,0,4000),coverage_fraction=perfNumber(o.coverage_fraction,0,1);
  const maximum_sample_gap_ms=o.maximum_sample_gap_ms===null?null:perfInt(o.maximum_sample_gap_ms,1);
  const actual_seconds=perfNumber(o.actual_seconds,0,Number.MAX_SAFE_INTEGER/1000);
  perfRequire((sample_count<2)===(maximum_sample_gap_ms===null)&&actual_seconds>=requestedSeconds-.1
    &&(sample_count>=2||coverage_fraction===0));
  let sampled:PerformancePhase["sampled"]=null;
  if(o.sampled!==null){
    const s=perfKeys(o.sampled,["available","sample_count","covered_seconds","sampled_cpu_seconds_lower_bound",
      "one_core_cpu_percent_lower_bound","machine_cpu_percent_lower_bound","working_set_sum","private_bytes_sum",
      "peak_sampled_process_count","observed_process_exits","observer_p95_ms"]);
    perfRequire(s.available===true&&s.sample_count===sample_count&&sample_count>=2&&coverage_fraction>=.75
      &&maximum_sample_gap_ms!==null&&maximum_sample_gap_ms<=5000);
    const covered=perfNumber(s.covered_seconds,0,actual_seconds+.01);
    // The adapter rounds coverage to 4 decimals and covered seconds to 2.
    perfRequire(covered>0&&Math.abs(covered-actual_seconds*coverage_fraction)<=.0051+actual_seconds*.0000501);
    perfNumber(s.sampled_cpu_seconds_lower_bound);perfNumber(s.machine_cpu_percent_lower_bound);
    perfInt(s.peak_sampled_process_count,1,128);perfInt(s.observed_process_exits);perfNumber(s.observer_p95_ms,0,3600000);
    const privateBytes=perfMemory(s.private_bytes_sum),workingSet=perfMemory(s.working_set_sum);
    sampled={cpu:perfNumber(s.one_core_cpu_percent_lower_bound),privatePeak:privateBytes.peak,privateLast:privateBytes.last,workingSetPeak:workingSet.peak};
  }
  return {sample_count,coverage_fraction,maximum_sample_gap_ms,actual_seconds,sampled};
}
function perfRun(v:unknown,name:string,sha:string,count:number,extended:boolean):PerformanceRun{
  const raw=perfRecord(v);
  let keys=["file","binary_sha256","issue_count","logical_processors","environment_metadata_sha256","requested_idle_seconds","requested_soak_seconds",
    "native_window_first_observed_ms","ui_metrics","soak_actions","soak_actions_per_second","idle","soak","settled_private_mib"];
  const hasTime=Object.hasOwnProperty.call(raw,"started_epoch_ms")||Object.hasOwnProperty.call(raw,"finished_epoch_ms");
  if(hasTime)keys=[...keys,"started_epoch_ms","finished_epoch_ms"];
  const r=perfKeys(raw,keys);
  perfRequire(r.file===name&&r.binary_sha256===sha&&r.issue_count===count&&r.requested_idle_seconds===(extended?60:10)
    &&r.requested_soak_seconds===(extended?1800:15)&&r.settled_private_mib===null);
  const started_epoch_ms=hasTime?perfInt(r.started_epoch_ms,1):null,finished_epoch_ms=hasTime?perfInt(r.finished_epoch_ms,1):null;
  perfRequire(started_epoch_ms===null||(finished_epoch_ms!==null&&finished_epoch_ms>started_epoch_ms));
  const ui=perfKeys(r.ui_metrics,[...performanceSoakMetrics,...performanceSingleMetrics].map(([k])=>k));
  const soakActions=perfInt(r.soak_actions,7,7*16000);
  const blockQuantiles:Record<string,PerformanceQuantiles>={},observations:Record<string,number>={};
  for(const [k] of performanceSoakMetrics){const q=perfQuantiles(ui[k]);perfRequire(q.sample_count===soakActions/7);blockQuantiles[k]=q;}
  for(const [k] of performanceSingleMetrics){
    const obs=perfKeys(ui[k],["sample_count","observation_ms","p50_ms","p95_ms"]);
    perfRequire(obs.sample_count===1&&obs.p50_ms===null&&obs.p95_ms===null);observations[k]=perfNumber(obs.observation_ms,0,3600000);
  }
  const idle=perfPhase(r.idle,extended?60:10),soak=perfPhase(r.soak,extended?1800:15);
  const soakRate=perfNumber(r.soak_actions_per_second);perfRequire(Math.abs(soakRate-soakActions/soak.actual_seconds)<=.00051);
  return {file:name,binary_sha256:sha,issue_count:count,logical_processors:perfInt(r.logical_processors,1,4096),
    environment_metadata_sha256:perfDigest(r.environment_metadata_sha256),started_epoch_ms,finished_epoch_ms,
    requested_idle_seconds:extended?60:10,requested_soak_seconds:extended?1800:15,
    native_window_first_observed_ms:perfNumber(r.native_window_first_observed_ms,0,3600000),soak_actions:soakActions,
    soak_actions_per_second:soakRate,idle,soak,blockQuantiles,observations};
}
function perfComparison(v:unknown,runs:PerformanceRun[],missing:string[],identical:boolean):PerformanceComparison{
  const raw=perfRecord(v);
  if(raw.state==="incomplete"){
    const o=perfKeys(raw,["state","missing_files","metrics"]);
    const absent=perfNames(o.missing_files,performanceReportRunNames);
    perfRequire(missing.length>0&&perfSameMembers(absent,missing)&&o.metrics===null);return {state:"incomplete",missing:absent};
  }
  perfRequire(missing.length===0&&runs.length===4);
  if(raw.state==="incomparable"){
    const o=perfKeys(raw,["state","reasons","metrics"]);
    const reasons=perfNames(o.reasons,Object.keys(performanceComparisonReasons) as PerformanceReason[]);
    perfRequire(reasons.length>0&&o.metrics===null);return {state:"incomparable",reasons};
  }
  const o=perfKeys(raw,["state","reasons","metrics","identical_binary_repeatability"]);
  perfRequire(o.state==="matched_artifact_metadata"&&Array.isArray(o.reasons)&&o.reasons.length===0&&o.identical_binary_repeatability===identical);
  perfRequire(runs.every(r=>r.idle.sampled!==null&&r.soak.sampled!==null&&
    r.environment_metadata_sha256===runs[0].environment_metadata_sha256&&r.logical_processors===runs[0].logical_processors));
  for(let i=1;i<runs.length;i++){const start=runs[i].started_epoch_ms,prev=runs[i-1].finished_epoch_ms;
    if(start!==null&&prev!==null)perfRequire(prev<start);}
  const m=perfKeys(o.metrics,["ui_soak","single_observations","native_sampled","settled_memory_delta_mib"]);
  perfRequire(m.settled_memory_delta_mib===null);
  const soak=perfKeys(m.ui_soak,performanceSoakMetrics.map(([k])=>k));
  const latencies=performanceSoakMetrics.map(([k])=>{
    const m=perfKeys(soak[k],["A","B","B_minus_A_pooled_p95_ms"]);
    const a=perfKeys(m.A,["pooled","block_p95_ms"]),b=perfKeys(m.B,["pooled","block_p95_ms"]);
    const A=perfQuantiles(a.pooled),B=perfQuantiles(b.pooled);
    perfRequire(A.sample_count===(runs[0].soak_actions+runs[3].soak_actions)/7&&B.sample_count===(runs[1].soak_actions+runs[2].soak_actions)/7);
    const av=perfTwo(a.block_p95_ms,3600000),bv=perfTwo(b.block_p95_ms,3600000);
    const aq=[runs[0].blockQuantiles[k],runs[3].blockQuantiles[k]],bq=[runs[1].blockQuantiles[k],runs[2].blockQuantiles[k]];
    perfRequire(av[0]===aq[0].p95_ms&&av[1]===aq[1].p95_ms&&bv[0]===bq[0].p95_ms&&bv[1]===bq[1].p95_ms);
    // Nearest-rank quantiles of a union lie between the constituent quantiles.
    for(const key of ["p50_ms","p95_ms"] as const){
      perfRequire(A[key]>=Math.min(aq[0][key],aq[1][key])&&A[key]<=Math.max(aq[0][key],aq[1][key]));
      perfRequire(B[key]>=Math.min(bq[0][key],bq[1][key])&&B[key]<=Math.max(bq[0][key],bq[1][key]));
    }
    return {A,B,delta:perfDelta(m.B_minus_A_pooled_p95_ms,B.p95_ms-A.p95_ms,.011)};
  });
  const single=perfKeys(m.single_observations,performanceSingleMetrics.map(([k])=>k));
  const singles=performanceSingleMetrics.map(([k])=>{
    const o=perfKeys(single[k],["A_observations_ms","B_observations_ms","p95_ms"]);perfRequire(o.p95_ms===null);
    const A=perfTwo(o.A_observations_ms,3600000),B=perfTwo(o.B_observations_ms,3600000);
    perfRequire(A[0]===runs[0].observations[k]&&A[1]===runs[3].observations[k]&&B[0]===runs[1].observations[k]&&B[1]===runs[2].observations[k]);
    return {A,B,delta:null};
  });
  const n=perfKeys(m.native_sampled,["idle","soak"]);
  const resources=(phase:"idle"|"soak")=>{
    const p=perfKeys(n[phase],performanceResources.map(([k])=>k));
    return performanceResources.map(([k],index)=>{
      const m=perfKeys(p[k],["A_observations","B_observations","B_minus_A_block_median"]);
      const A=perfTwo(m.A_observations),B=perfTwo(m.B_observations);
      const metric=(r:PerformanceRun)=>{const s=r[phase].sampled!;return [s.cpu,s.privatePeak,s.privateLast,s.workingSetPeak][index];};
      perfRequire(A[0]===metric(runs[0])&&A[1]===metric(runs[3])&&B[0]===metric(runs[1])&&B[1]===metric(runs[2]));
      return {A,B,delta:perfDelta(m.B_minus_A_block_median,(B[0]+B[1]-A[0]-A[1])/2,.0011)};
    });
  };
  return {state:"matched_artifact_metadata",identical,latencies,singles,native:{idle:resources("idle"),soak:resources("soak")}};
}
// JSON.parse silently takes the last duplicate key. Match the adapter's refusal of ambiguous
// objects, including escaped spellings of the same key, and bound nesting before parsing.
function perfUnambiguousJson(text:string):unknown{
  const containers:(Set<string>|null)[]=[];
  for(let i=0;i<text.length;i++){
    const c=text[i];
    if(c==="{"||c==="["){containers.push(c==="{"?new Set<string>():null);perfRequire(containers.length<=32);}
    else if(c==="}"||c==="]"){perfRequire(containers.length>0);containers.pop();}
    else if(c==='"'){
      const start=i++;
      while(i<text.length&&text[i]!=='"'){if(text[i]==="\\")i++;i++;}
      perfRequire(i<text.length);
      let after=i+1;while(after<text.length&&/[ \r\n\t]/.test(text[after]))after++;
      if(text[after]===":"){
        const keys=containers[containers.length-1];perfRequire(keys instanceof Set);
        const key:unknown=JSON.parse(text.slice(start,i+1));perfRequire(typeof key==="string"&&!keys.has(key));
        keys.add(key);
      }
    }
  }
  perfRequire(containers.length===0);
  // Full JSON grammar validation (scanner above only bounds shape and key identity).
  return JSON.parse(text);
}
/** Format validation only: raw-file digests and producer claims are not authenticated here. */
function parsePerformanceReport(text:string):PerformanceReport{
  perfRequire(text.length>0&&text.length<=performanceReportMaxBytes);
  const report=perfKeys(perfUnambiguousJson(text),["schema_version","report_only","timing_gate","source_context","artifact_integrity","comparison","runs","extended_soak","limits"]);
  perfRequire(report.schema_version===1&&report.report_only===true&&report.timing_gate===null);
  const c=perfKeys(report.source_context,["reference_commit","candidate_commit","reference_sha256","candidate_sha256","os","architecture"]);
  perfRequire(c.os==="Windows");
  const context={reference_commit:perfDigest(c.reference_commit,40),candidate_commit:perfDigest(c.candidate_commit,40),
    reference_sha256:perfDigest(c.reference_sha256),candidate_sha256:perfDigest(c.candidate_sha256),architecture:perfEnum(c.architecture,["X64","ARM64"] as const)};
  const provenance=perfKeys(report.artifact_integrity,["files","bundle_sha256","missing_required_runs","producer_provenance_verified"]);
  perfRequire(provenance.producer_provenance_verified===false);
  const allowed=["native-comparison-context.json",...performanceReportRunNames,"native-extended.json"];
  const files=perfList(provenance.files,10).map(value=>{
    const f=perfKeys(value,["name","size_bytes","sha256"]);return {name:perfEnum(f.name,allowed),sha256:perfDigest(f.sha256),size_bytes:perfInt(f.size_bytes,1,16*1024*1024)};
  });
  const names=files.map(f=>f.name);perfRequire(new Set(names).size===names.length&&names.includes(allowed[0]));
  const missing=perfNames(provenance.missing_required_runs,performanceReportRunNames);
  perfRequire(perfSameMembers(missing,performanceReportRunNames.filter(n=>!names.includes(n))));
  const runs=perfList(report.runs,8).map(value=>{
    const n=perfEnum(perfRecord(value).file,performanceReportRunNames),i=performanceReportRunNames.indexOf(n);
    return perfRun(value,n,n.endsWith("-A.json")?context.reference_sha256:context.candidate_sha256,i<4?500:2000,false);
  }).sort((a,b)=>a.file.localeCompare(b.file));
  perfRequire(perfSameMembers(runs.map(r=>r.file),performanceReportRunNames.filter(n=>names.includes(n)))&&new Set(runs.map(r=>r.file)).size===runs.length);
  const compare=perfKeys(report.comparison,["500","2000"]);
  const identical=context.reference_sha256===context.candidate_sha256;
  const comparisons:[PerformanceComparison,PerformanceComparison]=[500,2000].map((count,i)=>{
    const group=performanceReportRunNames.slice(i*4,i*4+4);
    return perfComparison(compare[String(count)],runs.filter(r=>group.includes(r.file as typeof performanceReportRunNames[number])),
      missing.filter(n=>group.includes(n)),identical);
  }) as [PerformanceComparison,PerformanceComparison];
  let extended:null|PerformanceRun=null;
  if(report.extended_soak!==null){
    const e=perfKeys(report.extended_soak,["state","comparison","observation"]);
    perfRequire(names.includes("native-extended.json")&&e.state==="candidate_only"&&e.comparison===null);
    extended=perfRun(e.observation,"native-extended.json",context.candidate_sha256,2000,true);
  }else perfRequire(!names.includes("native-extended.json"));
  // Never render producer-supplied freeform claims. Bound the legacy limits field as well.
  perfRequire(perfList(report.limits,16).every(x=>typeof x==="string"&&x.length<=512));
  return {context,bundle:perfDigest(provenance.bundle_sha256),files,comparisons,runs,extended};
}
function perfValue(n:number|null):string{return n===null?"Bilinmiyor":n.toLocaleString("tr-TR",{maximumFractionDigits:3});}
function perfDate(n:number|null):string{return n===null||Number.isNaN(new Date(n).getTime())?"Bilinmiyor":new Date(n).toLocaleString("tr-TR",{timeZone:"UTC"})+" UTC";}
function perfTable(headers:string[],rows:string[][]):HTMLElement{
  return h("div",{class:"performance-table-wrap"},h("table",{},h("thead",{},h("tr",{},...headers.map(textContent=>h("th",{textContent,scope:"col"})))),
    h("tbody",{},...rows.map(row=>h("tr",{},...row.map((textContent,i)=>i===0?h("th",{textContent,scope:"row"}):h("td",{textContent})))))));
}
function perfObserved(values:number[]):string{return values.map(perfValue).join(" / ");}
function perfNativeTable(rows:PerformanceObservations[]):HTMLElement{
  return perfTable(["Ölçüm","A (2 blok)","B (2 blok)","B − A blok medyanı"],rows.map((x,i)=>[performanceResources[i][1],perfObserved(x.A),perfObserved(x.B),perfValue(x.delta)]));
}
function perfComparisonCard(count:number,c:PerformanceComparison):HTMLElement{
  const card=h("section",{class:"performance-card",ariaLabel:count+" iş karşılaştırması"},h("h2",{textContent:count+" iş · ABBA (10 sn idle / 15 sn soak)"}));
  if(c.state==="incomplete"){card.append(h("p",{class:"warn",textContent:"Eksik bloklar · karşılaştırma yok."}),h("p",{textContent:c.missing.join(", ")}));return card;}
  if(c.state==="incomparable"){card.append(h("p",{class:"warn",textContent:"Karşılaştırılamaz · metrik farkı yok."}),h("ul",{},...c.reasons.map(r=>h("li",{textContent:performanceComparisonReasons[r]}))));return card;}
  card.append(h("p",{textContent:c.identical?"A/A · aynı binary, tekrarlanabilirlik gözlemi":"A/B · farklı binary, keşif amaçlı karşılaştırma"}),
    h("p",{class:"muted small",textContent:"Raporun ortam meta verileri eşleşiyor (bağımsız doğrulanmadı). Farklar eşik veya hızlanma kanıtı değildir."}),
    h("h3",{textContent:"Soak kullanıcı işlemleri (ms)"}),
    perfTable(["İşlem","A p50 / p95 (n)","B p50 / p95 (n)","B − A p95"],c.latencies.map((x,i)=>[
      performanceSoakMetrics[i][1],perfObserved([x.A.p50_ms,x.A.p95_ms])+" ("+x.A.sample_count+")",
      perfObserved([x.B.p50_ms,x.B.p95_ms])+" ("+x.B.sample_count+")",perfValue(x.delta)])),
    h("details",{},h("summary",{textContent:"Tek gözlemler (p95 hesaplanmadı)"}),
      perfTable(["İşlem (ms)","A (iki gözlem)","B (iki gözlem)"],c.singles.map((x,i)=>[performanceSingleMetrics[i][1],perfObserved(x.A),perfObserved(x.B)]))),
    h("details",{},h("summary",{textContent:"Idle örneklenen kaynaklar"}),perfNativeTable(c.native.idle)),
    h("details",{open:true},h("summary",{textContent:"Soak örneklenen kaynaklar"}),perfNativeTable(c.native.soak)));
  return card;
}
function perfRunRow(r:PerformanceRun):string[]{
  const phase=(p:PerformancePhase)=>perfValue(p.coverage_fraction*100)+"% · "+p.sample_count+" örnek · "+perfValue(p.maximum_sample_gap_ms)+" ms aralık · "+(p.sampled?"raporlandı":"kaynak bilinmiyor");
  return [r.file,perfDate(r.started_epoch_ms),perfDate(r.finished_epoch_ms),phase(r.idle),phase(r.soak)];
}
function perfRender(report:PerformanceReport):HTMLElement{
  const c=report.context;
  const section=h("div",{class:"performance-report"},
    h("section",{class:"performance-card"},h("h2",{textContent:"Kaynak · Windows "+c.architecture}),
      h("p",{class:"warn",textContent:"Yerel içe aktarım · üretici ve ham dosya kanıtı bağımsız doğrulanmadı. Sentetik fixture; gerçek VDI/üretim ölçümü değil."}),
      h("dl",{class:"performance-source"},...[
        ["A (referans) commit",c.reference_commit],["A SHA256",c.reference_sha256],
        ["B (aday) commit",c.candidate_commit],["B SHA256",c.candidate_sha256],
        ["Rapordaki bundle SHA256",report.bundle],["Ham dosya kayıtları",String(report.files.length)]
      ].flatMap(([k,v])=>[h("dt",{textContent:k}),h("dd",{textContent:v,class:"mono"})])),
      h("details",{},h("summary",{textContent:"Rapordaki ham dosya manifesti"}),
        perfTable(["Dosya","Bayt","Bildirilen SHA256"],report.files.map(f=>[f.name,String(f.size_bytes),f.sha256])))),
    perfComparisonCard(500,report.comparisons[0]),perfComparisonCard(2000,report.comparisons[1]),
    h("section",{class:"performance-card"},h("h2",{textContent:"Blok kapsamı ve ölçüm zamanı"}),
      report.runs.length?perfTable(["Blok","Başlangıç","Bitiş","Idle kapsamı","Soak kapsamı"],report.runs.map(perfRunRow)):h("p",{class:"muted",textContent:"ABBA blok gözlemi yok."})),
    h("section",{class:"performance-card"},h("h2",{textContent:"Uzun soak · 2.000 iş / 30 dk"}),
      report.extended?perfExtended(report.extended):h("p",{class:"muted",textContent:"Uzun soak raporu yok. Bilinmiyor."})),
    h("section",{class:"performance-card"},h("h2",{textContent:"Yorum sınırları"}),
      h("ul",{},...["Zamanlama başarı/başarısızlık kapısı yok. İki blok küçük ve keşif amaçlıdır.",
        "Private bytes fiziksel RAM değildir; Working set toplamında ortak sayfalar birden fazla sayılabilir.",
        "CPU örneklerinden hesaplanan alt sınırdır; kısa ömürlü süreçler ve çıkış CPU’su tam gözlenmez.",
        "Soak son pencere medyanı, yerleşmiş bellek değildir. Soak sonrası settle ölçümü yok; bellek kaçağı sonucu çıkarılmaz.",
        "Ölçüm zamanı eski v1 raporlarında bulunmayabilir. İçe aktarım zamanı ölçümün zamanı değildir."].map(textContent=>h("li",{textContent})))));
  return section;
}
function perfExtended(r:PerformanceRun):HTMLElement{
  const p=r.soak.sampled;
  return h("div",{},h("p",{textContent:"Sadece aday · A/B karşılaştırması ve fark yok."}),
    perfTable(["Blok","Başlangıç","Bitiş","Idle kapsamı","Soak kapsamı"],[perfRunRow(r)]),
    h("p",{class:"muted",textContent:"Soak süresi: "+perfValue(r.soak.actual_seconds)+" sn · "+r.soak_actions+" işlem · "+perfValue(r.soak_actions_per_second)+" işlem/sn"}),
    p?perfTable(["Örneklenen kaynak","B gözlemi"],performanceResources.map(([,label],i)=>[label,perfValue([p.cpu,p.privatePeak,p.privateLast,p.workingSetPeak][i])])):
      h("p",{class:"warn",textContent:"Kaynak ölçümü bilinmiyor · yetersiz örnek kapsamı."}));
}
async function renderPerformance():Promise<void>{
  const mount=view;
  const input=h("input",{type:"file",accept:".json,application/json",ariaLabel:"Normalize performans raporu seç"});
  const clear=h("button",{type:"button",textContent:"Raporu temizle",disabled:true});
  const status=h("p",{class:"muted",role:"status",textContent:"Rapor seçilmedi. İçe aktarılan rapor yok."});
  const body=h("div");let generation=0;
  clear.addEventListener("click",()=>{generation++;input.value="";clear.disabled=true;status.className="muted";
    status.textContent="Rapor temizlendi. İçe aktarılan rapor yok.";body.replaceChildren();});
  input.addEventListener("change",()=>{const file=input.files?.[0];const version=++generation;
    body.replaceChildren();clear.disabled=false;status.className="muted";status.textContent="Rapor okunuyor…";
    void (async()=>{
      try{
        if(!file||file.size===0||file.size>performanceReportMaxBytes)throw new Error("size");
        const bytes=await file.arrayBuffer();if(bytes.byteLength!==file.size||bytes.byteLength>performanceReportMaxBytes)throw new Error("size");
        const report=parsePerformanceReport(new TextDecoder("utf-8",{fatal:true}).decode(bytes));
        if(version!==generation||!mount.isConnected)return;
        body.replaceChildren(perfRender(report));status.textContent="Rapor biçimi okundu · kaynak doğrulanmadı. İçe aktarım: "+perfDate(Date.now());
      }catch{
        if(version!==generation||!mount.isConnected)return;
        status.className="error";status.textContent="Rapor okunamadı. Normalize v1 JSON seçin (en çok 256 KiB). Hiçbir ölçüm gösterilmiyor.";
      }finally{if(version===generation&&mount.isConnected)input.value="";}
    })();
  });
  mount.append(livePerformancePanel());
  mount.append(h("section",{class:"performance-panel",ariaLabel:"Performans raporu"},
    h("h1",{textContent:"Performans raporu"}),h("p",{class:"muted",textContent:"Açıkça seçilen yerel normalize JSON'u yalnız bu ekranda önizler. Dosya yüklenmez, saklanmaz; ağ isteği veya benchmark başlatılmaz."}),
    h("p",{},h("code",{textContent:"python3 .github/scripts/performance-budget.py <artifact-directory> > report.json"})),
    h("div",{class:"bar"},input,clear),status,body));
}
