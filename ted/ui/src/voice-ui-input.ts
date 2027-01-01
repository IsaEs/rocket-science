// The same local endpointer as the terminal; loaded only on explicit capture.
// No microphone or provider call is made merely by opening this screen.
declare class VoiceSilenceDetector {
  constructor(silenceMs?:number);
  push(samples:Float32Array,sampleRate?:number):{speech:boolean;stop:boolean;noSpeech:boolean};
}
let voiceUiDetectorPromise:Promise<void>|null=null;
function voiceUiDetectorReady():Promise<void>{
  if(typeof VoiceSilenceDetector!=="undefined")return Promise.resolve();
  if(voiceUiDetectorPromise)return voiceUiDetectorPromise;
  voiceUiDetectorPromise=new Promise<void>((resolve,reject)=>{
    const script=document.createElement("script");script.src="/voice-capture.js";
    script.onload=()=>typeof VoiceSilenceDetector!=="undefined"?resolve():reject(new Error("Local detector missing"));
    script.onerror=()=>{script.remove();reject(new Error("Local detector unavailable"));};
    document.head.append(script);
  }).catch(error=>{voiceUiDetectorPromise=null;throw error;});
  return voiceUiDetectorPromise;
}

type VoiceUiInvoke=(command:string,args:Record<string,unknown>|Uint8Array,opts?:{headers:Record<string,string>})=>Promise<unknown>;
type VoiceUiTarget={schema_version:1;requested_model:string;canonical_endpoint:string;target_sha256:string;outbound_text:string};
type VoiceUiTake={id:number;epoch:number|null;stream:MediaStream|null;ctx:AudioContext|null;node:AudioWorkletNode|null;chain:Promise<void>;ending:boolean;timer:number|null;speech:boolean};
function voiceUiInvoke():VoiceUiInvoke|undefined{
  return (window as Window & {__TAURI__?:{core?:{invoke?:VoiceUiInvoke}}}).__TAURI__?.core?.invoke;
}
function voiceUiValid(text:string):boolean{
  return text.trim().length>0&&text.length<=768&&text.split(/\r?\n/).length<=10&&new TextEncoder().encode(text).length<=3072
    && !/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text);
}
function voiceUiTarget(value:unknown):VoiceUiTarget {
  if(!aiUiObject(value)||!aiUiKeys(value,["schema_version","requested_model","canonical_endpoint","target_sha256","outbound_text"])
     ||value.schema_version!==1||typeof value.requested_model!=="string"||!(/^[A-Za-z0-9_.:/-]{1,512}$/).test(value.requested_model)
     ||typeof value.canonical_endpoint!=="string"||!value.canonical_endpoint.startsWith("https://")
     ||value.canonical_endpoint.length>2200||typeof value.target_sha256!=="string"||!/^[0-9a-f]{64}$/.test(value.target_sha256)
     ||typeof value.outbound_text!=="string"||value.outbound_text.length>8192)throw new Error("Invalid voice UI target");
  return value as VoiceUiTarget;
}
function voiceUiProposal(value:unknown,target:VoiceUiTarget,transcript:string):string|null {
  if(!aiUiObject(value)||!aiUiKeys(value,["schema_version","requested_model","target_sha256","proposal"])
    ||value.schema_version!==1||value.requested_model!==target.requested_model||value.target_sha256!==target.target_sha256)
    throw new Error("Invalid voice UI interpretation");
  if(value.proposal===null)return null;
  if(typeof value.proposal!=="string"||!aiUiBounded(value.proposal))throw new Error("Invalid voice UI proposal");
  // Defensive UI check; raw response is still sent unchanged to the exact
  // Rust validator before any individual reviewed local presentation.
  const p:unknown=JSON.parse(value.proposal);
  if(!aiUiObject(p)||!aiUiKeys(p,["schema_version","actions"])||p.schema_version!==1||!Array.isArray(p.actions)
    ||p.actions.length!==1||!aiUiObject(p.actions[0])||!aiUiStepKeys(p.actions[0],["action"])||!aiUiIsAction(p.actions[0].action))
    throw new Error("Invalid voice UI action");
  if(p.actions[0].action==="search_agent_issue"){
    const explicit=[...new Set(transcript.split(/[^\p{L}\p{N}_-]+/u).filter(aiUiValidIssue))];
    if(explicit.length!==1||explicit[0]!==p.actions[0].issue)throw new Error("Invalid exact transcript key");
  }
  return value.proposal;
}

function createVoiceUiInput(mount:HTMLElement,onInvalidate:()=>void,onProposal:(proposal:string)=>boolean):HTMLElement{
  const invoke=voiceUiInvoke();
  const transcript=h("textarea",{rows:3,spellcheck:false,autocomplete:"off",ariaLabel:"Sesli arayüz metni",placeholder:"Örnek: Output panelini aç."});
  const listen=h("button",{type:"button",textContent:"Konuş",class:"primary"});
  const stop=h("button",{type:"button",textContent:"Dinlemeyi bitir"});
  const cancel=h("button",{type:"button",textContent:"Sesli komutu iptal et"});
  const preview=h("button",{type:"button",textContent:"AI hedefini önizle"});
  const interpret=h("button",{type:"button",textContent:"Modelden eylem önerisi iste"});
  const status=h("p",{role:"status",class:"muted small"});
  const details=h("div",{class:"ai-ui-voice-target"});
  let generation=0,take:VoiceUiTake|null=null,target:VoiceUiTarget|null=null,reviewedText="",pending=false,sending=false,disposed=false;
  const alive=()=>!disposed&&mount.isConnected&&mount.contains(status);
  const valid=(id:number)=>alive()&&id===generation;
  const say=(m:string)=>{if(alive())status.textContent=m;};
  const controls=()=>{
    listen.disabled=!invoke||pending||take!==null;
    stop.disabled=!take||take.ending||take.epoch===null;
    cancel.disabled=sending||(!take&&!pending&&!target&&!transcript.value);
    preview.disabled=!invoke||pending||take!==null||!voiceUiValid(transcript.value);
    interpret.disabled=!invoke||pending||take!==null||!target||transcript.value!==reviewedText;
    transcript.disabled=take!==null||sending;
  };
  function invalidate():void{
    target=null;reviewedText="";details.replaceChildren();onInvalidate();
  }
  async function release(cur:VoiceUiTake):Promise<void>{
    cur.ending=true;
    if(cur.timer!==null)window.clearTimeout(cur.timer);
    cur.node?.disconnect();
    if(cur.node)cur.node.port.onmessage=null;
    cur.stream?.getTracks().forEach(track=>track.stop());
    if(cur.ctx&&cur.ctx.state!=="closed")try{await cur.ctx.close();}catch{/* closing */}
  }
  async function cancelTake(cur:VoiceUiTake):Promise<void>{
    await release(cur);
    if(cur.epoch!==null)try{await invoke?.("voice_ui_cancel",{epoch:cur.epoch});}catch{/* stale/cancelled */}
  }
  function abort(message:string):void{
    ++generation;pending=false;
    const cur=take;take=null;if(cur)void cancelTake(cur);
    invalidate();say(message);controls();
  }
  const observer=new MutationObserver(()=>{
    if(!mount.isConnected||!mount.contains(status)){dispose();}
  });
  function dispose():void{
    if(disposed)return;disposed=true;++generation;observer.disconnect();
    window.removeEventListener("pagehide",dispose);
    const cur=take;take=null;if(cur)void cancelTake(cur);
  }
  window.addEventListener("pagehide",dispose,{once:true});
  observer.observe(root,{childList:true,subtree:true});
  async function finish(cur:VoiceUiTake):Promise<void>{
    if(take!==cur||cur.ending||cur.epoch===null||!invoke)return;
    await release(cur);controls();say("Yerel ses modeli metni hazırlıyor…");
    try{
      await cur.chain;
      if(!valid(cur.id)||take!==cur)return;
      const result=await invoke("voice_ui_stop",{epoch:cur.epoch});
      if(!valid(cur.id)||take!==cur)return;
      if(typeof result!=="string"||result.length>8192)throw new Error("Invalid transcript");
      transcript.value=result;
      say(result.trim()?"Metin hazır. Düzenle, AI hedefini önizle ve modelden öneri iste.":"Konuşma tanınamadı; tekrar dene.");
    }catch{
      if(valid(cur.id)){say("Yerel ses tanıma tamamlanamadı. Mikrofonu veya modeli kontrol et.");}
      await cancelTake(cur);
    }finally{
      if(take===cur){take=null;controls();}
    }
  }
  async function start():Promise<void>{
    if(!invoke||take||pending||!alive())return;
    invalidate();
    const cur:VoiceUiTake={id:++generation,epoch:null,stream:null,ctx:null,node:null,chain:Promise.resolve(),ending:false,timer:null,speech:false};
    take=cur;controls();say("Yerel ses modeli kontrol ediliyor…");
    cur.timer=window.setTimeout(()=>{
      if(take===cur){
        if(cur.speech&&cur.epoch!==null)void finish(cur);
        else abort("Konuşma başlamadı veya mikrofon zaman aşımına uğradı.");
      }
    },30000);
    try{
      const st=await invoke("voice_ui_status",{});
      if(!valid(cur.id)||take!==cur)return;
      if(!aiUiObject(st)||st.available!==true||st.installed!==true){
        abort("Yerel ses modeli hazır değil. Terminal ses ayarından kur; metni elle de girebilirsin.");return;
      }
      await voiceUiDetectorReady();
      if(!valid(cur.id)||take!==cur)return;
      const epoch=await invoke("voice_ui_begin",{});
      if(typeof epoch!=="number"||!Number.isSafeInteger(epoch)||epoch<=0)throw new Error("Invalid recording epoch");
      cur.epoch=epoch;
      if(!valid(cur.id)||take!==cur){await cancelTake(cur);return;}
      if(!navigator.mediaDevices?.getUserMedia)throw new Error("Microphone unavailable");
      say("Mikrofon izni bekleniyor…");
      const stream=await navigator.mediaDevices.getUserMedia({audio:{channelCount:1,echoCancellation:false,noiseSuppression:true,autoGainControl:true}});
      cur.stream=stream;
      if(!valid(cur.id)||take!==cur){await cancelTake(cur);return;}
      cur.ctx=new AudioContext({sampleRate:16000});
      if(cur.ctx.sampleRate!==16000)throw new Error("Unsupported sample rate");
      await cur.ctx.audioWorklet.addModule("/voice-worklet.js");
      if(!valid(cur.id)||take!==cur){await cancelTake(cur);return;}
      cur.node=new AudioWorkletNode(cur.ctx,"voice-capture");
      const detector=new VoiceSilenceDetector(2000);
      cur.ctx.createMediaStreamSource(stream).connect(cur.node);
      let queued=0;
      cur.node.port.onmessage=event=>{
        if(cur.ending||!valid(cur.id)||take!==cur)return;
        const f=event.data;
        if(!(f instanceof Float32Array)||f.length!==4000){abort("Ses verisi geçersiz.");return;}
        const d=detector.push(f,16000);cur.speech=d.speech;
        if(d.noSpeech){abort("Konuşma duyulmadı; yeniden dene.");return;}
        if(queued>=8){abort("Ses işleme yetişemedi; yeniden dene.");return;}
        const pcm=new Int16Array(f.length);
        for(let i=0;i<f.length;i++)pcm[i]=Math.max(-1,Math.min(1,f[i]))*32767;
        ++queued;
        cur.chain=cur.chain.then(async()=>{
          if(!valid(cur.id)||take!==cur)return;
          const result=await invoke("voice_ui_push",new Uint8Array(pcm.buffer),{headers:{"x-voice-epoch":String(cur.epoch)}});
          if(!aiUiObject(result)||typeof result.full!=="boolean")throw new Error("Invalid voice level");
          if(result.full&&!cur.ending)void finish(cur);
        }).catch(()=>{if(valid(cur.id)&&take===cur)abort("Yerel ses verisi işlenemedi.");}).finally(()=>{--queued;});
        say(d.speech?"Dinleniyor… sessizlikte biter.":"Konuşmaya başla…");
        if(d.stop)void finish(cur);
      };
      await cur.ctx.resume();
      if(!valid(cur.id)||take!==cur){await cancelTake(cur);return;}
      say("Dinleniyor…");controls();
    }catch{
      if(valid(cur.id)&&take===cur)abort("Mikrofon veya yerel ses modeli açılamadı; metni elle de girebilirsin.");
      else await cancelTake(cur);
    }
  }
  transcript.addEventListener("input",()=>{++generation;pending=false;invalidate();say("Metin değişti. AI hedefini yeniden önizle.");controls();});
  listen.addEventListener("click",()=>void start());
  stop.addEventListener("click",()=>{if(take)void finish(take);});
  cancel.addEventListener("click",()=>abort("Sesli komut iptal edildi; eylem uygulanmadı."));
  preview.addEventListener("click",()=>{
    if(!invoke||pending||take||!voiceUiValid(transcript.value))return;
    invalidate();const id=++generation,text=transcript.value;pending=true;controls();say("AI hedefi yerel doğrulanıyor…");
    void (async()=>{
      try{
        const result=voiceUiTarget(await invoke("voice_ui_target_native",{transcript:text,model:null}));
        if(!valid(id)||text!==transcript.value)return;
        target=result;reviewedText=text;
        details.replaceChildren(h("p",{textContent:"Model: "+result.requested_model}),h("p",{textContent:"HTTPS hedefi: "+result.canonical_endpoint}),
          h("details",{},h("summary",{textContent:"Tam gönderilecek metin"}),h("pre",{textContent:result.outbound_text})));
        say("Hedef önizlendi; ağa gidilmedi. Model yanıtı yalnız eylem önizlemesi olur.");
      }catch{if(valid(id))say("AI hedefi doğrulanamadı. Mevcut model ayarını ve metni kontrol et.");}
      finally{if(valid(id)){pending=false;controls();}}
    })();
  });
  interpret.addEventListener("click",()=>{
    if(!invoke||!target||pending||take||transcript.value!==reviewedText)return;
    const id=++generation,text=reviewedText,saved=target;
    // The actual send is guarded by existing native OS confirmation.
    pending=true;sending=true;controls();say("Yerel gönderim onayı bekleniyor. İptal için sistem onayını reddet.");
    void (async()=>{
      try{
        const result=await invoke("voice_ui_interpret_native",{transcript:text,model:null,expectedTarget:saved.target_sha256});
        if(!valid(id)||target!==saved||transcript.value!==text)return;
        const proposal=voiceUiProposal(result,saved,text);
        target=null;reviewedText="";details.replaceChildren();
        if(proposal===null){say("Tek izinli eylem anlaşılamadı. Metni düzelt veya yeniden konuş.");return;}
        if(!onProposal(proposal)){say("Elle girilen önceki öneri korunuyor. Ses önerisi için önce JSON alanını temizle ve yeniden iste.");return;}
        say("Model önerisi gösteriliyor. Eylem kendiliğinden uygulanmaz.");
      }catch{
        if(valid(id)){target=null;reviewedText="";details.replaceChildren();say("Model isteği reddedildi, tamamlanamadı veya sonuç doğrulanamadı. Ham metin korunuyor. Output AI kanalını kontrol et.");}
      }finally{if(valid(id)){sending=false;pending=false;controls();}}
    })();
  });
  const panel=h("section",{class:"card ai-ui-card"},h("h3",{textContent:"Sesli arayüz komutu"}),
    h("p",{class:"muted small",textContent:invoke?"Konuş düğmesi mikrofonu açar. Ses yerelde kalır. Yalnız düzenlenebilir metni onayla mevcut AI modeline gönder; sonuç önizleme olarak kalır.":"Ses ve model yorumu yalnız Hangar masaüstünde kullanılabilir."}),
    transcript,h("div",{class:"bar"},listen,stop,cancel,preview,interpret),status,details);
  controls();return panel;
}
