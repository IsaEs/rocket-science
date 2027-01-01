"use strict";
// This page has no HTTP access or arbitrary shell API; native commands are
// allowlisted for this one packaged child webview only.
const invoke = window.__TAURI__.core.invoke;
const $ = id => document.getElementById(id);
const tabs = new Map();
// Match the same system theme as TED's dashboard. Keep live PTYs and scrollback.
const darkTheme=window.matchMedia("(prefers-color-scheme: dark)");
function terminalTheme(){
  const chosen=document.documentElement.dataset.theme;
  const dark=chosen?chosen!=="light":darkTheme.matches;
  if(chosen==="obsidian")return {background:"#1f1f23",foreground:"#dcddde",cursor:"#dcddde",selectionBackground:"#3a2f5c"};
  return dark ? {background:"#1e1e1e",foreground:"#cccccc",cursor:"#cccccc",selectionBackground:"#264f78"} :
    {background:"#ffffff",foreground:"#1b1f24",cursor:"#1b1f24",cursorAccent:"#fff",selectionBackground:"#b6ddff",
     black:"#24292f",red:"#cf222e",green:"#116329",yellow:"#9a6700",blue:"#0969da",magenta:"#8250df",cyan:"#055d63",white:"#57606a",
     brightBlack:"#656d76",brightRed:"#a40e26",brightGreen:"#1a7f37",brightYellow:"#7d4e00",brightBlue:"#0550ae",brightMagenta:"#6639ba",brightCyan:"#1b7c83",brightWhite:"#24292f"};
}
const restyleTerminals=()=>{for(const t of tabs.values())t.term.options.theme=terminalTheme();};
darkTheme.addEventListener("change",restyleTerminals);
// The dashboard host mirrors the chosen theme as html[data-theme] and fires this event.
window.addEventListener("ted:theme",restyleTerminals);
let active = null, pending = null, polling = false, rendering = false, starting = false;
let maximized=false, detached=false, transitioning=false, collapsed=false;
function message(text){$("message").textContent=String(text);$("collapsed-message").textContent=String(text);}
function updateCollapsedCount(){
  const count=[...tabs.values()].filter(t=>!t.exited).length;
  $("collapsed-count").textContent=count+" çalışan oturum";
}
// Split view: two sessions side by side with an adjustable divider, the same
// behaviour as the dashboard's dock panels (drag, arrows, double click resets).
let split=false, shown=[], ratio=0.5;
try{const saved=Number(localStorage.getItem("ted.split.terminal.ratio"));if(saved>=0.2&&saved<=0.8)ratio=saved;}catch{/* optional */}
function visibleIds(){return split&&shown.length===2?shown:(active?[active]:[]);}
function fitActive(focus=false){
  if(collapsed||window.innerHeight<=32)return;
  for(const id of visibleIds()){
    const t=tabs.get(id);
    if(t?.pane.clientHeight>0){t.fit.fit();if(focus&&id===active)t.term.focus();}
  }
}
function layoutPanes(){
  const handle=$("split-handle");
  for(const [key,t] of tabs){
    const slot=split&&shown.length===2?shown.indexOf(key):-1;
    t.pane.hidden=!visibleIds().includes(key);
    t.pane.style.left=t.pane.style.right="";
    t.pane.classList.toggle("focused",split&&key===active);
    if(slot===0)t.pane.style.right=`calc(10px + (100% - 20px) * ${1-ratio} + 3px)`;
    if(slot===1)t.pane.style.left=`calc(10px + (100% - 20px) * ${ratio} + 3px)`;
  }
  handle.hidden=!(split&&shown.length===2);
  handle.style.left=`calc(10px + (100% - 20px) * ${ratio} - 3px)`;
  handle.setAttribute("aria-valuenow",String(Math.round(ratio*100)));
  $("split").setAttribute("aria-pressed",String(split));
  $("split").textContent=split?"▥ Bölmeyi kapat":"▥ Böl";
  requestAnimationFrame(()=>{fitActive();for(const id of visibleIds()){const t=tabs.get(id);if(t)resize(t);}});
}
function setSplit(on){
  if(on){
    const other=[...tabs.keys()].find(k=>k!==active);
    if(!active||!other){message("Bölmek için ikinci bir terminal oturumu gerekir.");return;}
    shown=[active,other];split=true;
  }else{split=false;shown=[];}
  layoutPanes();
}
$("split").addEventListener("click",()=>setSplit(!split));
{
  const handle=$("split-handle");let drag=null;
  const set=v=>{ratio=Math.max(0.2,Math.min(0.8,v));layoutPanes();try{localStorage.setItem("ted.split.terminal.ratio",String(ratio));}catch{/* optional */}};
  handle.addEventListener("pointerdown",e=>{if(e.button!==0)return;drag=e.pointerId;handle.setPointerCapture(e.pointerId);});
  handle.addEventListener("pointermove",e=>{if(drag!==e.pointerId)return;const r=$("panes").getBoundingClientRect();set((e.clientX-r.left-10)/(r.width-20));});
  for(const ev of ["pointerup","pointercancel","lostpointercapture"])handle.addEventListener(ev,e=>{if(drag===e.pointerId)drag=null;});
  handle.addEventListener("dblclick",()=>set(0.5));
  handle.addEventListener("keydown",e=>{
    const d={ArrowLeft:-0.025,ArrowRight:0.025}[e.key];
    if(d===undefined&&e.key!=="Home"&&e.key!=="End")return;
    e.preventDefault();set(e.key==="Home"?0.2:e.key==="End"?0.8:ratio+d);
  });
}
function updateReviewGuide(){
  const s=pending || tabs.get(active)?.selection;
  const prompt=s?.kind==="review"?s.review_prompt:null;
  $("review-guide").hidden=!prompt;
  if(prompt && $("review-prompt").value!==prompt){$("review-prompt").value=prompt;$("review-guide").open=false;}
}
$("review-copy").addEventListener("click",async()=>{
  const input=$("review-prompt");input.focus();input.select();
  try{await navigator.clipboard.writeText(input.value);message("İnceleme talimatı kopyalandı; Claude terminaline yapıştırabilirsin.");}
  catch{message("Talimat seçildi. Ctrl/Cmd+C ile kopyalayabilirsin.");}
});
function show(id){
  const previous=active;
  active=id;
  if(split){
    if(tabs.size<2)split=false,shown=[];
    else if(id&&!shown.includes(id)){
      // Replace the slot that does not hold the session we were working in.
      const keep=shown.includes(previous)?previous:shown.find(x=>tabs.has(x));
      shown=[keep,id].filter(Boolean);
      if(shown.length<2)split=false,shown=[];
    }
  }
  const selected=tabs.get(id)?.selection;
  $("provider-badge").textContent=selected?.program==="copilot"?"COPILOT CLI":selected?"CLAUDE CLI":"AJAN CLI";
  for(const [key,t] of tabs){
    t.button.setAttribute("aria-selected",String(key===id));
    t.button.classList.toggle("shown",split&&shown.includes(key));
  }
  layoutPanes();
  $("empty").hidden=!!id;
  $("resume").hidden=!(id&&tabs.get(id)?.restored);
  $("close").disabled=!id;
  updateReviewGuide();
  if(id && tabs.has(id)){
    const t=tabs.get(id);
    requestAnimationFrame(()=>{if(active!==id)return;if(!collapsed&&window.innerHeight>32&&t.pane.clientHeight>0){t.fit.fit(); t.term.focus(); resize(t);}});
  }
}
function resize(t){
  if(t.exited||starting||collapsed||window.innerHeight<=32)return;
  const cols=t.term.cols,rows=t.term.rows;
  invoke("terminal_resize",{sessionId:t.id,cols,rows}).then(()=>{t.sent=cols+"x"+rows;}).catch(e=>message(e));
}
// The PTY and xterm must always agree on the size, otherwise cursor-up redraws
// land on the wrong rows. Re-send whenever a skipped or failed resize left them apart.
setInterval(()=>{for(const id of visibleIds()){const t=tabs.get(id);if(t&&!t.exited&&!starting&&!collapsed&&t.sent!==t.term.cols+"x"+t.term.rows)resize(t);}},500);
// xterm must know which ConPTY it talks to: Windows 10 ConPTY does not reflow
// and needs xterm's wrapping heuristics, Windows 11 ConPTY reflows itself. A
// wrong guess makes full-screen CLIs (prompt redraws) leave stale lines.
let winBuild=19045; // Windows 10 (the older, safer assumption) until detected
function windowsPty(){return /Windows/i.test(navigator.userAgent)?{backend:"conpty",buildNumber:winBuild}:{};}
navigator.userAgentData?.getHighEntropyValues?.(["platformVersion"]).then(v=>{
  winBuild=parseInt(String(v.platformVersion).split(".")[0],10)>=13?22621:19045;
  for(const t of tabs.values())t.term.options.windowsPty=windowsPty();
}).catch(()=>{});
// Measure how many columns/rows the pane really fits, before the PTY exists,
// so the process starts at the on-screen size instead of a guessed 100x30.
function measureDims(){
  const pane=document.createElement("div");pane.className="pane";$("panes").append(pane);
  try{
    const term=new Terminal({fontSize:13,fontFamily:"Consolas, Menlo, monospace",scrollback:10000});
    const fit=new FitAddon.FitAddon();term.loadAddon(fit);term.open(pane);
    const d=fit.proposeDimensions();term.dispose();
    return d&&d.cols>=20&&d.rows>=5?d:null;
  }catch{return null;}finally{pane.remove();}
}
// What xterm.js answers by itself to cursor, attribute, status, mode, window and
// colour queries. Each reply arrives as one onData call.
const AUTO_REPLIES=[
  /^\x1b\[\??\d+(;\d+)*R$/,
  /^\x1b\[[?>=]?[\d;]*c$/,
  /^\x1b\[\??\d+n$/,
  /^\x1b\[\??\d+(;\d+)?\$y$/,
  /^\x1b\[\d+(;\d+)+t$/,
  /^\x1b\](?:4;\d+|1[0-2]);rgb:[0-9a-fA-F\/]+(?:\x07|\x1b\\)$/,
];
function addTab(selection,restored=false){
  const id=selection.session_id;
  if(tabs.has(id))return tabs.get(id);
  const pane=document.createElement("div");pane.className="pane";pane.hidden=true;$("panes").append(pane);
  const button=document.createElement("button");button.textContent=selection.key+" · "+(selection.program==="copilot"?"Copilot":"Claude");button.setAttribute("aria-selected","false");button.title=selection.cwd;button.addEventListener("click",()=>show(id));$("tabs").append(button);
  const term=new Terminal({cursorBlink:true,scrollback:10000,fontSize:13,fontFamily:"Consolas, Menlo, monospace",theme:terminalTheme(),minimumContrastRatio:4.5,allowProposedApi:false,windowsPty:windowsPty()});
  const fit=new FitAddon.FitAddon();term.loadAddon(fit);term.open(pane);
  const t={id,selection,pane,button,term,fit,exited:restored,restored,send:Promise.resolve()};
  if(restored){
    // The process died with the app: show what it printed, offer to resume.
    button.textContent=selection.key+" · Kapalı";
    invoke("terminal_history",{sessionId:id}).then(bytes=>{
      t.replaying=true;
      const done=()=>{t.replaying=false;};
      if(bytes.length)term.write(Uint8Array.from(bytes),done);else done();
      term.writeln("\r\n[Hangar yeniden açıldı · Süreç uygulamayla birlikte kapanmıştı. Önceki çıktı yukarıda; 'Oturumu devam ettir' ile aynı oturuma devam edebilirsin.]");
    }).catch(e=>message(e));
  }
  // Never interpret terminal output as HTML, never register a URL-opening handler.
  term.onData(data=>{
    // Replies the terminal view generates while old output is replayed (cursor
    // position, device attributes, colour queries) are not input of the user.
    // Only those known replies are dropped; keys typed meanwhile still go through.
    if(t.exited||starting)return;
    if(t.replaying&&AUTO_REPLIES.some(re=>re.test(data)))return;
    t.send=t.send.then(()=>invoke("terminal_write",{sessionId:id,data})).catch(e=>message(e));
  });
  term.onResize(()=>{if(visibleIds().includes(id))resize(t);});
  pane.addEventListener("focusin",()=>{if(split&&active!==id)show(id);});
  tabs.set(id,t);
  return t;
}
$("resume").addEventListener("click",async()=>{
  const id=active;if(starting||!id)return;
  try{await invoke("terminal_resume",{sessionId:id});await snapshot();
    if(pending&&pending.session_id===id)$("start").click();}
  catch(e){message(e);}
});
function removeTab(id){
  const t=tabs.get(id);if(!t)return;t.term.dispose();t.pane.remove();t.button.remove();tabs.delete(id);
  if(split&&shown.includes(id)){split=false;shown=[];}
  if(active===id)show(tabs.keys().next().value||null);else layoutPanes();
}
async function snapshot(){
  if(rendering||starting)return;rendering=true;
  try{
    const s=await invoke("terminal_snapshot");
    if(starting)return;
    pending=s.pending;
    const wasCollapsed=collapsed;
    collapsed=!!s.dock?.collapsed&&!s.dock?.detached;
    document.body.classList.toggle("dock-collapsed",collapsed);
    $("collapsed-bar").hidden=!collapsed;
    if(wasCollapsed&&!collapsed)requestAnimationFrame(()=>fitActive(true));
    maximized=!!s.dock?.maximized;
    detached=!!s.dock?.detached;
    transitioning=!!s.dock?.transitioning;
    $("detach").setAttribute("aria-label",detached?"Terminali Hangar'a sabitle":"Terminali ayrı pencerede aç");
    $("detach").title=$("detach").getAttribute("aria-label");
    $("detach").textContent=detached?"↙":"↗";
    $("detach").disabled=transitioning;
    // Docked layout actions belong to the dashboard tab strip shared with
    // Output and Trace. Detached terminals retain their native window controls.
    $("maximize").hidden=true;
    $("hide").hidden=true;
    $("dock-resize").hidden=detached||maximized;
    $("maximize").setAttribute("aria-label",maximized?"Terminali eski boyutuna getir":"Terminal panelini büyüt");
    $("maximize").title=$("maximize").getAttribute("aria-label");
    $("maximize").textContent=maximized?"❐":"⛶";
    $("dock-resize").tabIndex=maximized||detached||transitioning?-1:0;
    $("dock-resize").setAttribute("aria-disabled",String(maximized||detached||transitioning));
    if(s.error)message(s.error);
    $("pending").hidden=!pending;
    if(pending){
      $("issue").textContent=pending.key+(pending.kind==="review"?" · PR inceleme":pending.program==="copilot"?" · Copilot CLI":" · Claude Code");
      $("cwd").textContent=pending.cwd;
      $("uuid").textContent=pending.session_id;
      $("analysis-start-note").hidden=!pending.initial_prompt;
      $("start").textContent=tabs.has(pending.session_id)&&!tabs.get(pending.session_id).exited?"Açık terminale geç":pending.new_session?(pending.program==="copilot"?"Yeni Copilot oturumunu başlat":"Yeni Claude oturumunu başlat"):"Oturumu devam ettir";
    }
    for(const tab of s.tabs)addTab(tab.selection,tab.restored);
    for(const id of [...tabs.keys()])if(!s.tabs.some(t=>t.selection.session_id===id))removeTab(id);
    if(!active&&tabs.size)show(tabs.keys().next().value);
    updateReviewGuide();updateCollapsedCount();
  }catch(e){message(e);}finally{rendering=false;}
}
async function poll(){
  if(polling||starting)return;polling=true;
  try{
    for(const [id,t] of tabs){
      if(t.exited||starting)continue;
      const out=await invoke("terminal_read",{sessionId:id});
      // Ignore a late read from an earlier PTY of the same UUID.
      if(starting||tabs.get(id)!==t)continue;
      if(out.dropped_bytes){t.term.reset();t.term.writeln("[Hangar · Arka plan çıktısının "+out.dropped_bytes+" baytı bellek sınırını aştı. Oturum geçmişi korunuyor.]");}
      if(out.bytes.length){
        t.replaying=out.replay===true;
        try{await new Promise(resolve=>t.term.write(Uint8Array.from(out.bytes),resolve));}finally{t.replaying=false;}
      }
      if(!starting&&tabs.get(id)===t&&out.exit_code!==null&&out.bytes.length===0){
        t.exited=true;updateCollapsedCount();t.button.textContent=t.selection.key+" · Bitti";
        t.term.writeln("\r\n[CLI kapandı · çıkış "+out.exit_code+". Oturum kaydı korunuyor.]");
        if(active===id)message("CLI kapandı. Aynı görev üzerinden yeniden devam edebilirsin.");
      }
    }
  }catch(e){message(e);}finally{polling=false;}
}
$("start").addEventListener("click",async()=>{
  if(starting)return;
  if(!pending){message("Oturum seçilmedi. Jira işinden tekrar seçin.");return;}
  const s=pending,button=$("start"),provider=s.program==="copilot"?"Copilot":"Claude";
  starting=true;button.disabled=true;button.setAttribute("aria-busy","true");$("close").disabled=true;button.textContent=provider+" açılıyor…";
  message(s.key+" · "+provider+" başlatılıyor. Mevcut oturum ID korunuyor.");
  const slow=setTimeout(()=>message(provider+" henüz yanıt vermedi. Başlatma sürüyor; ikinci süreç açılmayacak."),8000);
  try{
    const old=tabs.get(s.session_id);
    const dims=measureDims()||{cols:old?.term.cols||100,rows:old?.term.rows||30};
    const result=await invoke("terminal_start",{sessionId:s.session_id,cols:dims.cols,rows:dims.rows});
    // Only the native host can tell whether an existing process was reused.
    // Never close an old tab first: a late exit notification could kill the new PTY.
    if(result.started&&old)removeTab(s.session_id);
    const t=addTab(result.selection);
    // The new xterm must match the PTY size before the first output is written.
    if(result.started&&(t.term.cols!==dims.cols||t.term.rows!==dims.rows))t.term.resize(dims.cols,dims.rows);
    t.restored=false;$("resume").hidden=true;
    t.exited=false;t.sent=dims.cols+"x"+dims.rows;
    t.button.textContent=t.selection.key+" · "+provider;
    pending=null;
    $("pending").hidden=true;
    show(s.session_id);
    fitActive();
    message(s.key+" · "+provider+" terminali "+(result.started?"açıldı":"zaten açık; seçildi")+".");
  }catch(e){message(provider+" açılamadı: "+String(e)+" — kayıt korunuyor.");}
  finally{
    clearTimeout(slow);starting=false;button.disabled=false;button.removeAttribute("aria-busy");$("close").disabled=!active;
    await snapshot();
    if(active&&tabs.has(active))resize(tabs.get(active));
  }
});
$("close").addEventListener("click",async()=>{
  const id=active;if(starting||!id)return;
  if(!confirm("Önce /exit ile normal çıkış yapabilirsiniz. Bu işlem çalışan Claude sürecini durdurur; kayıtları silmez. Devam edilsin mi?"))return;
  try{await invoke("terminal_close",{sessionId:id});removeTab(id);message("Terminal kapandı; kayıt korunuyor.");}catch(e){message(e);}
});
async function dock(action,height){
  if(starting){message("Terminal başlatılıyor; işlem tamamlanınca paneli düzenleyebilirsin.");return;}
  try{await invoke("terminal_dock",{action,height});await snapshot();}catch(e){message(e);}
}
$("detach").addEventListener("click",()=>{
  if(transitioning||starting)return;
  $("detach").disabled=true;
  void dock(detached?"redock":"detach");
});
$("hide").addEventListener("click",()=>dock("hide"));
$("collapsed-bar").addEventListener("click",()=>dock("restore"));
$("maximize").addEventListener("click",()=>dock("toggle_maximize"));
const handle=$("dock-resize");
let drag=null;
let requested=null, sending=false;
async function sendResize(height){
  requested=height;
  if(sending)return;sending=true;
  try {while(requested!==null){const h=requested;requested=null;await invoke("terminal_dock",{action:"resize",height:h});}}
  catch(e){message(e);}finally{sending=false;}
}
handle.addEventListener("pointerdown",e=>{
  if(collapsed||maximized||detached||transitioning||e.button!==0)return;
  handle.setPointerCapture(e.pointerId);
  drag={id:e.pointerId,y:e.screenY,h:window.innerHeight};e.preventDefault();
});
handle.addEventListener("pointermove",e=>{
  if(!drag||drag.id!==e.pointerId)return;
  // screenY stays stable while the dock's own origin is moving.
  void sendResize(drag.h+drag.y-e.screenY);
});
handle.addEventListener("lostpointercapture",()=>{drag=null;});
handle.addEventListener("pointerup",e=>{if(drag?.id===e.pointerId){drag=null;handle.releasePointerCapture(e.pointerId);}});
handle.addEventListener("pointercancel",()=>{drag=null;});
handle.addEventListener("keydown",e=>{
  if(collapsed||maximized||detached||transitioning||!["ArrowUp","ArrowDown"].includes(e.key))return;
  e.preventDefault();void sendResize(window.innerHeight+(e.key==="ArrowUp"?24:-24));
});
new ResizeObserver(()=>fitActive()).observe($("panes"));
setInterval(snapshot,750);setInterval(poll,100);snapshot();

// No browser menu (Print, Save as...) in the terminal: right click copies a
// selection, or pastes when nothing is selected. Real text fields keep theirs.
document.addEventListener("contextmenu",async e=>{
  if(e.target instanceof Element&&e.target.closest("#review-guide textarea, input"))return;
  e.preventDefault();
  const t=tabs.get(active);if(!t||t.exited||starting)return;
  try{
    if(t.term.hasSelection()){await navigator.clipboard.writeText(t.term.getSelection());t.term.clearSelection();}
    else{const text=await navigator.clipboard.readText();if(text)t.term.paste(text);}
  }catch{message("Pano erişimi reddedildi; Ctrl+C / Ctrl+V kullanabilirsin.");}
});
