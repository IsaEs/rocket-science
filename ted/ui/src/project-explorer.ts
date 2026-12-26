// Project workbench: data comes only from authenticated, verified worktree API.
// Open code buffers live in memory, never browser persistent storage.
type ProjectTree={id:string;profile:string;service:string;path:string;branch:string;head:string};
type ProjectChange={path:string;status:string;old_path:string|null};
type ProjectInspect={tree:ProjectTree;files:string[];changes:ProjectChange[];truncated:boolean};
type ProjectRead={path:string;text:string;revision:string;size:number;line_ending:string;editable:boolean;branch:string;head:string};
type ProjectList={trees:ProjectTree[];skipped:number;configured:boolean};
type ProjectDiff={path:string;text:string;kind:string};
type ProjectBuffer={key:string;tree:string;path:string;source:ProjectRead;base:string;draft:string;busy:boolean};
type ProjectEditorOptions={path:string;text:string;readOnly:boolean;nonce:string;onChange:(text:string)=>void;onSave:()=>void};
type ProjectEditorHandle={destroy:()=>void;focus:()=>void};
type ProjectEditorModule={mount:(parent:HTMLElement,options:ProjectEditorOptions)=>ProjectEditorHandle};

let projectEditorPromise:Promise<ProjectEditorModule>|null=null;
function loadProjectEditor():Promise<ProjectEditorModule>{
  const host=window as Window & {TedProjectEditor?:ProjectEditorModule};
  if(host.TedProjectEditor)return Promise.resolve(host.TedProjectEditor);
  if(!projectEditorPromise){
    projectEditorPromise=new Promise((resolve,reject)=>{
      const script=h("script",{src:"/project-editor.js",async:true});
      script.addEventListener("load",()=>host.TedProjectEditor?resolve(host.TedProjectEditor):reject(new Error("Editör açılamadı")),{once:true});
      script.addEventListener("error",()=>{script.remove();reject(new Error("Editör yüklenemedi"));},{once:true});
      document.head.append(script);
    }).catch(e=>{projectEditorPromise=null;throw e;}) as Promise<ProjectEditorModule>;
  }
  return projectEditorPromise;
}
type FileNode={dirs:Map<string,FileNode>;files:string[]};
function fileTrie(paths:string[]):FileNode{
  const root:FileNode={dirs:new Map(),files:[]};
  for(const path of paths){
    const parts=path.split("/");parts.pop();let node=root;
    for(const part of parts){
      let child=node.dirs.get(part);
      if(!child){child={dirs:new Map(),files:[]};node.dirs.set(part,child);}
      node=child;
    }
    node.files.push(path);
  }
  return root;
}
function changeLabel(change:ProjectChange):string{
  if(change.status==="??")return "Yeni";
  if(change.status.includes("D"))return "Silindi";
  if(change.status.includes("R"))return "Taşındı";
  if(change.status.includes("A"))return "Eklendi";
  return "Değişti";
}
class ProjectExplorer {
  private target:HTMLElement|null=null;
  private editor:ProjectEditorHandle|null=null;
  private syncEditorState:(()=>void)|null=null;
  private generation=0;
  private editorEpoch=0;
  private key="";
  private selected:ProjectTree|null=null;
  private inspection:ProjectInspect|null=null;
  private data:ProjectList|null=null;
  private mode:"files"|"changes"="files";
  private filter="";
  private activeFile="";
  private readonly buffers=new Map<string,ProjectBuffer>();
  private readonly selectedTrees=new Map<string,string>();
  private readonly lastFiles=new Map<string,string>();
  private readonly expanded=new Map<string,Set<string>>();
  private header=h("div");
  private treePane=h("div");
  private editorPane=h("div");
  private tabs=h("div");
  private status=h("div");
  private identity=h("div");
  private editorAction=h("div");

  constructor(private readonly onIssue:(key:string)=>void){
    window.addEventListener("beforeunload",e=>{
      if([...this.buffers.values()].some(b=>b.draft!==b.base)){e.preventDefault();e.returnValue="";}
    });
  }
  dispose():void{
    this.generation++;this.editorEpoch++;
    this.editor?.destroy();this.editor=null;this.syncEditorState=null;this.target=null;
  }
  private request<T>(action:Record<string,unknown>,key=this.key):Promise<T>{
    return api<T>("/project",{method:"POST",body:JSON.stringify({key,...action})});
  }
  private valid(generation:number):boolean{return generation===this.generation&&Boolean(this.target?.isConnected);}
  mount(target:HTMLElement,key:string):void{
    this.dispose();this.target=target;this.key=key;this.selected=null;this.inspection=null;this.data=null;this.activeFile="";this.filter="";
    this.header=h("div",{class:"project-header"});
    this.treePane=h("div",{class:"project-tree-pane"});
    this.editorPane=h("div",{class:"project-editor-pane"});
    this.tabs=h("div",{class:"project-file-tabs",ariaLabel:"Açık proje dosyaları"});
    this.status=h("div",{class:"project-message",role:"status"});
    this.identity=h("div",{class:"project-identity"});
    this.editorAction=h("div",{class:"project-editor-action"});
    const tabbar=h("div",{class:"project-editor-tabbar"},this.tabs,this.editorAction);
    const left=h("section",{class:"project-explorer"},this.header,this.treePane);
    const right=h("section",{class:"project-detail"},tabbar,this.editorPane);
    const split=adjustableSplit("project","split",left,right,0.24);
    const tools=split.querySelector(".split-tools");
    if(tools)tabbar.append(tools);
    target.replaceChildren(h("div",{class:"project-workbench"},split,
      h("div",{class:"project-statusbar"},this.identity,this.status)));
    this.drawHeader();this.drawTree();this.renderEmpty();
    if(key)void this.loadTrees();
  }
  private drawHeader():void{
    const pick=h("button",{type:"button",class:"project-icon",textContent:"+",ariaLabel:"Jira işi seç",title:"Jira işi seç"});
    pick.addEventListener("click",()=>{
      const dialog=h("dialog",{class:"project-issue-dialog",ariaLabel:"Jira işi seç"});
      const input=h("input",{type:"search",value:this.key,placeholder:"Jira anahtarı",ariaLabel:"Proje Jira anahtarı"});
      const open=h("button",{type:"button",class:"primary",textContent:"İşi aç"});
      const close=h("button",{type:"button",textContent:"İptal"});
      const selectIssue=()=>{
        const key=input.value.trim().toUpperCase();
        if(!/^[A-Z][A-Z0-9]*-\d+$/.test(key)){this.message("Geçerli Jira anahtarı girin.",true);return;}
        dialog.close();
        if(this.target){this.onIssue(key);this.mount(this.target,key);}
      };
      open.addEventListener("click",selectIssue);close.addEventListener("click",()=>dialog.close());
      input.addEventListener("keydown",e=>{if(e.key==="Enter")selectIssue();});
      dialog.addEventListener("close",()=>dialog.remove(),{once:true});
      dialog.append(h("h3",{textContent:"Jira işi seç"}),h("div",{class:"bar"},input,open,close));
      document.body.append(dialog);dialog.showModal();input.focus();
    });
    const reload=h("button",{type:"button",class:"project-icon",textContent:"⟳",ariaLabel:"Yenile",title:"Worktree ve dosyaları yenile",disabled:!this.key});
    reload.addEventListener("click",()=>void this.loadTrees());
    const editor=h("button",{type:"button",class:"project-editor-open",textContent:"↗ VS Code",ariaLabel:"VS Code'da aç",title:"Seçili worktree'yi VS Code'da aç",disabled:!this.selected});
    editor.addEventListener("click",async()=>{
      const tree=this.selected;if(!tree)return;
      try{await this.request({action:"open_editor",tree:tree.id},tree.profile);this.message("Doğrulanmış worktree VS Code'a gönderildi.");}
      catch(e){this.message(String(e),true);}
    });
    this.editorAction.replaceChildren(editor);
    this.header.replaceChildren(
      h("div",{class:"project-title"},h("strong",{textContent:"EXPLORER"}),h("span",{class:"grow"}),pick,reload));
    const select=h("select",{ariaLabel:"Worktree seç",disabled:!this.data?.trees.length},
      h("option",{value:"",textContent:this.key?"Worktree seç…":"Jira işi seç…"}),
      ...(this.data?.trees??[]).map(t=>h("option",{value:t.id,textContent:t.service+" · "+t.profile})));
    select.value=this.selected?.id??"";
    select.addEventListener("change",()=>{
      const tree=this.data?.trees.find(t=>t.id===select.value);
      if(tree)void this.selectTree(tree);
    });
    this.header.append(h("div",{class:"project-worktree"},select));
    this.drawIdentity();
  }
  private drawIdentity():void{
    const dirty=[...this.buffers.values()].filter(b=>b.draft!==b.base).length;
    const active=this.selected?this.buffers.get(this.bufferId(this.selected.id,this.activeFile)):null;
    this.identity.replaceChildren(...compact([
      this.selected?h("span",{title:this.selected.path,textContent:"⑂ "+this.selected.branch}):h("span",{textContent:this.key||"İş seçilmedi"}),
      this.selected?h("code",{title:this.selected.head,textContent:this.selected.head.slice(0,10)}):null,
      this.selected?h("span",{class:"project-status-repo",title:this.selected.path,textContent:this.selected.service+" · "+this.selected.profile}):null,
      active?h("span",{textContent:"UTF-8 · "+active.source.line_ending.toUpperCase()}):null,
      dirty?h("span",{class:"project-status-dirty",textContent:"● "+dirty+" kaydedilmemiş"}):null]));
  }
  private message(text:string,error=false):void{
    this.status.textContent=text;this.status.title=text;this.status.classList.toggle("error",error);
  }
  private async loadTrees():Promise<void>{
    const gen=++this.generation;this.message("Worktree kayıtları doğrulanıyor…");
    try{
      const result=await this.request<ProjectList>({action:"list"});
      if(!this.valid(gen))return;
      this.data=result;
      const wanted=this.selected?.id??this.selectedTrees.get(this.key);
      const tree=result.trees.find(t=>t.id===wanted)??(result.trees.length===1?result.trees[0]:null);
      if(tree){await this.selectTree(tree);return;}
      this.selected=null;this.inspection=null;this.editor?.destroy();this.editor=null;this.activeFile="";
      this.drawHeader();this.drawTree();this.renderEmpty();
      this.message(!result.configured?"Ayarlar → agent.session_root veya Pist workspace tanımlayın.":!result.trees.length?(result.skipped?result.skipped+" worktree bulundu, ancak Git/iş branch ilişkisi doğrulanamadı. Jira alt görevlerini ve branch'leri kontrol edin.":"Bu iş için doğrulanmış worktree yok. Pist'te iş worktree'sini hazırlayın."):"Bir worktree seçin."+(result.skipped?" Bazı kayıtlar doğrulanamadı.":""));
    }catch(e){if(this.valid(gen))this.message(String(e),true);}
  }
  private async selectTree(tree:ProjectTree):Promise<void>{
    const gen=++this.generation;
    this.editorEpoch++;this.editor?.destroy();this.editor=null;
    this.selected=tree;this.inspection=null;this.activeFile="";this.filter="";
    this.selectedTrees.set(this.key,tree.id);
    this.drawHeader();this.drawTree();this.drawTabs();this.renderEmpty();this.message("Dosya ve Git değişiklikleri okunuyor…");
    try{
      const result=await this.request<ProjectInspect>({action:"inspect",tree:tree.id},tree.profile);
      if(!this.valid(gen))return;
      this.selected=result.tree;this.inspection=result;
      this.drawHeader();this.drawTree();this.drawTabs();
      this.message(result.truncated?"Dosya listesi sınırlandı; aradığınız dosya görünmeyebilir.":"Git durumu yerel olarak okundu.");
      const last=this.lastFiles.get(tree.id);
      if(last&&this.buffers.has(this.bufferId(tree.id,last)))await this.openFile(last);
    }catch(e){if(this.valid(gen))this.message(String(e),true);}
  }
  private drawTree():void{
    const data=this.inspection;
    if(!data){this.treePane.replaceChildren(h("p",{class:"muted",textContent:"Worktree seçildiğinde Explorer ve değişiklikler burada görünür."}));return;}
    const filter=h("input",{type:"search",value:this.filter,placeholder:"Dosya ara…",ariaLabel:"Proje dosyalarında ara"});
    const files=h("button",{type:"button",class:"chip"+(this.mode==="files"?" on":""),textContent:"Explorer"});
    const changes=h("button",{type:"button",class:"chip"+(this.mode==="changes"?" on":""),textContent:"Changes ("+data.changes.length+")"});
    const content=h("div",{class:"project-file-list"});
    files.addEventListener("click",()=>{this.mode="files";this.drawTree();});
    changes.addEventListener("click",()=>{this.mode="changes";this.drawTree();});
    filter.addEventListener("input",()=>{this.filter=filter.value;drawContent();});
    const byPath=new Map(data.changes.map(c=>[c.path,c]));
    const fileButton=(path:string,full=false)=>{
      const change=byPath.get(path);
      const button=h("button",{type:"button",class:"project-file"+(path===this.activeFile?" active":""),title:path,
        ariaLabel:(this.mode==="changes"?"Farkı aç: ":"Dosyayı aç: ")+path},
        h("span",{class:"project-filename",textContent:full?path:path.split("/").pop()??path}),
        change?h("span",{class:"project-change",textContent:changeLabel(change),title:change.status}):null);
      button.addEventListener("click",()=>{if(this.mode==="changes")void this.openDiff(path);else void this.openFile(path);});
      return button;
    };
    const expanded=this.expanded.get(data.tree.id)??new Set<string>();
    this.expanded.set(data.tree.id,expanded);
    function drawNode(node:FileNode,prefix=""):HTMLElement[]{
      const dirs=[...node.dirs.entries()].sort(([a],[b])=>a.localeCompare(b)).slice(0,500).map(([name,child])=>{
        const path=prefix+name;
        const details=h("details",{class:"project-folder",open:expanded.has(path)},h("summary",{textContent:name}));
        const drawChildren=()=>{if(details.children.length===1)details.append(h("div",{class:"project-folder-children"},...drawNode(child,path+"/")));};
        if(details.open)drawChildren();
        details.addEventListener("toggle",()=>{if(details.open){expanded.add(path);drawChildren();}else expanded.delete(path);});
        return details;
      });
      return [...dirs,...node.files.sort((a,b)=>a.localeCompare(b)).slice(0,500).map(p=>fileButton(p)),...(node.dirs.size>500||node.files.length>500?[h("p",{class:"muted pad",textContent:"Bu klasörde ilk 500 öğe; aramayla daraltın."})]:[])];
    }
    const trie=fileTrie(data.files);
    const drawContent=()=>{
      const q=this.filter.trim().toLowerCase();
      if(this.mode==="changes"){
        const shown=data.changes.filter(c=>!q||c.path.toLowerCase().includes(q));
        content.replaceChildren(...shown.slice(0,500).map(c=>fileButton(c.path,true)),...(!shown.length?[h("p",{class:"muted pad",textContent:"Değişiklik yok."})]:[]),
          ...(shown.length>500?[h("p",{class:"muted pad",textContent:"İlk 500 değişiklik; filtreyle daraltın."})]:[]));return;
      }
      if(q){
        const shown=data.files.filter(p=>p.toLowerCase().includes(q));
        content.replaceChildren(...shown.slice(0,250).map(p=>fileButton(p,true)),...(!shown.length?[h("p",{class:"muted pad",textContent:"Dosya bulunamadı."})]:[]),
          ...(shown.length>250?[h("p",{class:"muted pad",textContent:"İlk 250 eşleşme; aramayı daraltın."})]:[]));return;
      }
      content.replaceChildren(...(data.files.length?drawNode(trie):[h("p",{class:"muted pad",textContent:"Git tarafından görünür dosya yok."})]));
    };
    this.treePane.replaceChildren(h("div",{class:"project-list-toolbar"},files,changes),filter,content);drawContent();
  }
  private bufferId(tree:string,path:string):string{return tree+"\u0000"+path;}
  private renderEmpty():void{
    this.syncEditorState=null;
    this.editorPane.replaceChildren(h("div",{class:"project-empty"},h("h3",{textContent:"Dosya veya değişiklik seçin"}),
      h("p",{class:"muted",textContent:"Yalnız seçili Jira işinin doğrulanmış Git worktree'si. Ana klon, Git metadata ve bağlantılı dosyalar düzenlenemez."})));
  }
  private drawTabs():void{
    const tree=this.selected;
    if(!tree){this.tabs.replaceChildren();return;}
    this.tabs.replaceChildren(...[...this.buffers.values()].filter(b=>b.tree===tree.id).map(b=>{
      const open=h("button",{type:"button",textContent:(b.path.split("/").pop()??b.path)+(b.draft!==b.base?" ●":""),title:b.path,ariaLabel:"Dosya sekmesi: "+b.path,ariaPressed:String(b.path===this.activeFile)});
      open.addEventListener("click",()=>void this.openFile(b.path));
      const close=h("button",{type:"button",textContent:"×",ariaLabel:"Dosyayı kapat: "+b.path});
      close.addEventListener("click",()=>{
        if(b.busy)return;
        if(b.draft!==b.base&&!confirm("Bu dosyanın kaydedilmemiş değişiklikleri bırakılacak. Kapatılsın mı?"))return;
        this.buffers.delete(this.bufferId(b.tree,b.path));
        if(b.path===this.activeFile){this.editorEpoch++;this.editor?.destroy();this.editor=null;this.activeFile="";this.renderEmpty();}
        this.drawTabs();this.drawHeader();
      });
      return h("div",{class:"project-file-tab"+(b.path===this.activeFile?" active":"")},open,close);
    }));
  }
  private async openFile(path:string,force=false):Promise<void>{
    const tree=this.selected;if(!tree)return;
    const id=this.bufferId(tree.id,path);
    let buffer=this.buffers.get(id);
    if(force&&buffer?.draft!==buffer?.base&&!confirm("Kaydedilmemiş değişiklikler bırakılacak. Diskten yeniden oku?"))return;
    if(!buffer&&this.buffers.size>=8){this.message("En fazla 8 dosya sekmesi. Önce bir sekmeyi kapatın.",true);return;}
    const gen=this.generation;const epoch=++this.editorEpoch;
    try{
      if(!buffer||force){
        this.message("Dosya okunuyor…");
        const source=await this.request<ProjectRead>({action:"read",tree:tree.id,path},tree.profile);
        if(!this.valid(gen)||epoch!==this.editorEpoch)return;
        const base=source.text.replace(/\r\n/g,"\n");
        buffer={key:tree.profile,tree:tree.id,path,source,base,draft:base,busy:false};
        this.buffers.set(id,buffer);
      }
      if(!this.valid(gen)||epoch!==this.editorEpoch)return;
      this.lastFiles.set(tree.id,path);
      this.activeFile=path;this.drawTabs();this.drawIdentity();
      this.editor?.destroy();this.editor=null;
      this.renderEditor(buffer,gen,epoch);
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch)this.message(String(e),true);}
  }
  private renderEditor(buffer:ProjectBuffer,gen:number,epoch:number):void{
    const save=h("button",{type:"button",class:"primary",textContent:"Kaydet",disabled:!buffer.source.editable||buffer.draft===buffer.base||buffer.busy});
    const reload=h("button",{type:"button",textContent:"Diskten yenile"});
    const state=h("span",{class:"muted small",textContent:buffer.source.editable?buffer.draft!==buffer.base?"Kaydedilmemiş değişiklik":"Diskteki revizyon":"Salt okunur dosya"});
    const host=h("div",{class:"project-editor-host"},h("p",{class:"muted pad",textContent:"Editör yükleniyor…"}));
    const update=()=>{
      save.disabled=!buffer.source.editable||buffer.draft===buffer.base||buffer.busy;
      state.textContent=buffer.busy?"Kaydediliyor…":!buffer.source.editable?"Salt okunur dosya":buffer.draft===buffer.base?"Diskteki revizyon":"Kaydedilmemiş değişiklik";
    };
    this.syncEditorState=update;
    const doSave=()=>void this.saveBuffer(buffer,update);
    save.addEventListener("click",doSave);reload.addEventListener("click",()=>{if(!buffer.busy)void this.openFile(buffer.path,true);});
    this.editorPane.replaceChildren(h("div",{class:"bar project-editor-header"},h("strong",{class:"mono",textContent:buffer.path}),state,h("span",{class:"grow"}),reload,save),
      host);
    save.title="Yalnız disk dosyasını kaydet; commit/push yok. Aynı dosyayı ajan düzenliyorsa önce durdurun.";
    this.message("");
    void loadProjectEditor().then(module=>{
      if(!this.valid(gen)||epoch!==this.editorEpoch)return;
      host.replaceChildren();
      this.editor=module.mount(host,{path:buffer.path,text:buffer.draft,readOnly:!buffer.source.editable,nonce:document.querySelector<HTMLMetaElement>('meta[name="ted-style-nonce"]')?.content??"",
        onChange:text=>{
          const wasDirty=buffer.draft!==buffer.base;
          buffer.draft=text;update();
          if(wasDirty!==(buffer.draft!==buffer.base)){this.drawTabs();this.drawHeader();}
        },onSave:doSave});
    }).catch(e=>{
      if(!this.valid(gen)||epoch!==this.editorEpoch)return;
      // A native textarea is a bounded, safe fallback if the lazy bundle fails.
      const fallback=h("textarea",{value:buffer.draft,readOnly:!buffer.source.editable,ariaLabel:"Dosya editörü",class:"project-fallback"});
      fallback.addEventListener("input",()=>{buffer.draft=fallback.value;update();this.drawTabs();});
      host.replaceChildren(fallback);this.message(String(e)+"; temel metin editörü kullanılıyor.",true);
    });
  }
  private async saveBuffer(buffer:ProjectBuffer,update:()=>void):Promise<void>{
    if(buffer.busy||!buffer.source.editable||buffer.draft===buffer.base)return;
    if(!confirm(buffer.path+" dosyasını yalnız "+buffer.key+" worktree'sinde kaydet? Git commit/push yapılmaz."))return;
    const generation=this.generation;
    const sent=buffer.draft;
    buffer.busy=true;update();
    try{
      const result=await this.request<ProjectRead>({action:"save",tree:buffer.tree,path:buffer.path,expected_revision:buffer.source.revision,content:sent,confirmed:true},buffer.key);
      buffer.source=result;buffer.base=result.text.replace(/\r\n/g,"\n");
      if(buffer.draft===sent)buffer.draft=buffer.base;
      if(this.valid(generation)){
        this.message("Dosya kaydedildi. Commit veya push yapılmadı.");
        this.drawTabs();this.drawHeader();
        const tree=this.selected;if(tree?.id===buffer.tree){
          try{const inspected=await this.request<ProjectInspect>({action:"inspect",tree:tree.id},tree.profile);
            if(this.valid(generation)&&this.selected?.id===tree.id){this.inspection=inspected;this.selected=inspected.tree;this.drawTree();}}
          catch{/* save already succeeded; manual refresh remains available */}
        }
      }
    }catch(e){if(this.valid(generation))this.message(String(e)+" · Yerel düzenlemen bellekte korunuyor.",true);}
    finally{buffer.busy=false;update();if(this.target?.isConnected){if(this.selected?.id===buffer.tree&&this.activeFile===buffer.path)this.syncEditorState?.();this.drawHeader();this.drawTabs();}}
  }
  private async openDiff(path:string):Promise<void>{
    const tree=this.selected;if(!tree)return;
    const gen=this.generation;const epoch=++this.editorEpoch;
    this.message("Git farkı okunuyor…");
    try{
      const diff=await this.request<ProjectDiff>({action:"diff",tree:tree.id,path},tree.profile);
      if(!this.valid(gen)||epoch!==this.editorEpoch)return;
      this.editor?.destroy();this.editor=null;this.syncEditorState=null;this.activeFile="";this.drawTabs();this.drawIdentity();
      const open=h("button",{type:"button",textContent:"Dosyayı aç",disabled:this.inspection?.changes.some(c=>c.path===path&&c.status.includes("D"))??false});
      open.addEventListener("click",()=>void this.openFile(path));
      // Plain text nodes, never HTML from repository data. Git diff is bounded.
      const pre=h("pre",{class:"project-diff",ariaLabel:"Git diff"});
      const lines=diff.text.split("\n");
      for(const line of lines.slice(0,6000)){
        const kind=line.startsWith("+")&&!line.startsWith("+++")?" added":line.startsWith("-")&&!line.startsWith("---")?" removed":line.startsWith("@@")?" hunk":"";
        pre.append(h("div",{class:"project-diff-line"+kind,textContent:line||" "}));
      }
      if(lines.length>6000)pre.append(h("p",{class:"muted",textContent:"İlk 6000 satır gösteriliyor. Tam fark için VS Code'u açın."}));
      this.editorPane.replaceChildren(h("div",{class:"bar project-editor-header"},h("b",{class:"mono",textContent:path}),pill(diff.kind==="untracked"?"Yeni dosya":"HEAD → çalışma ağacı"),h("span",{class:"grow"}),open),pre);
      this.message("");
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch)this.message(String(e),true);}
  }
}
