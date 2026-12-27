// Project workbench: data comes only from authenticated, verified worktree API.
// Open code buffers live in memory, never browser persistent storage.
type ProjectTree={id:string;profile:string;service:string;path:string;branch:string;head:string};
type ProjectChange={path:string;status:string;old_path:string|null};
type ProjectInspect={tree:ProjectTree;files:string[];changes:ProjectChange[];truncated:boolean};
type ProjectRead={path:string;text:string;revision:string;size:number;line_ending:string;editable:boolean;branch:string;head:string};
type ProjectList={trees:ProjectTree[];skipped:number;configured:boolean};
type ProjectDiff={path:string;text:string;kind:string};
type StructuralLocation={id:string;kind:string;name:string;line:number;end_line:number;arity:number|null;path:string;revision:string};
type StructuralChange={kind:"added"|"removed"|"changed"|"reordered";before:StructuralLocation|null;after:StructuralLocation|null};
type StructuralResult={tree:string;path:string;base_sha:string;head_sha:string;from_sha:string|null;to_sha:string;uncommitted_excluded:boolean;source_presence:{before:boolean;after:boolean};language:string|null;status:string;reason?:string;side?:string;line?:number|null;changes:StructuralChange[];ambiguous_symbols?:number;unsupported_symbol_shape?:boolean;unclassified_syntax_changes?:boolean};

type LiveBaseline={key:string;reference:string};
type HistoryCommit={sha:string;author:string;date:string;subject:string};
type ProjectHistory={baseline:LiveBaseline;base_sha:string;head_sha:string;commits:HistoryCommit[];truncated:boolean;changes:ProjectChange[];ancestor:boolean};
type CommitDetail={commit:string;parent:string|null;changes:ProjectChange[]};
type ProjectMode="files"|"changes"|"live"|"commits";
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
  private mode:ProjectMode="files";
  private baselines:LiveBaseline[]|null=null;
  private history:ProjectHistory|null=null;
  private commitDetail:CommitDetail|null=null;
  private historyBusy=false;
  private historyError="";
  private historyEpoch=0;
  private readonly liveSelections=new Map<string,string>();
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
    this.generation++;this.editorEpoch++;this.historyEpoch++;
    this.editor?.destroy();this.editor=null;this.syncEditorState=null;this.target=null;
  }
  private request<T>(action:Record<string,unknown>,key=this.key):Promise<T>{
    return api<T>("/project",{method:"POST",body:JSON.stringify({key,...action})});
  }
  private valid(generation:number):boolean{return generation===this.generation&&Boolean(this.target?.isConnected);}
  mount(target:HTMLElement,key:string):void{
    this.dispose();this.target=target;this.key=key;this.selected=null;this.inspection=null;this.data=null;this.activeFile="";this.filter="";this.resetHistory();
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
      this.selected=null;this.inspection=null;this.editor?.destroy();this.editor=null;this.activeFile="";this.resetHistory();
      this.drawHeader();this.drawTree();this.renderEmpty();
      this.message(!result.configured?"Ayarlar → agent.session_root veya Pist workspace tanımlayın.":!result.trees.length?(result.skipped?result.skipped+" worktree bulundu, ancak Git/iş branch ilişkisi doğrulanamadı. Jira alt görevlerini ve branch'leri kontrol edin.":"Bu iş için doğrulanmış worktree yok. Pist'te iş worktree'sini hazırlayın."):"Bir worktree seçin."+(result.skipped?" Bazı kayıtlar doğrulanamadı.":""));
    }catch(e){if(this.valid(gen))this.message(String(e),true);}
  }
  private async selectTree(tree:ProjectTree):Promise<void>{
    const gen=++this.generation;
    this.editorEpoch++;this.editor?.destroy();this.editor=null;
    this.selected=tree;this.inspection=null;this.activeFile="";this.filter="";this.resetHistory();
    this.selectedTrees.set(this.key,tree.id);
    this.drawHeader();this.drawTree();this.drawTabs();this.renderEmpty();this.message("Dosya ve Git değişiklikleri okunuyor…");
    try{
      const result=await this.request<ProjectInspect>({action:"inspect",tree:tree.id},tree.profile);
      if(!this.valid(gen))return;
      this.selected=result.tree;this.inspection=result;
      this.drawHeader();this.drawTree();this.drawTabs();
      this.message(result.truncated?"Dosya listesi sınırlandı; aradığınız dosya görünmeyebilir.":"Git durumu yerel olarak okundu.");
      if(this.mode==="live"||this.mode==="commits")void this.loadBaselines();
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
    const live=h("button",{type:"button",class:"chip"+(this.mode==="live"?" on":""),textContent:"Canlı fark"+(this.history?" ("+this.history.changes.length+")":"")});
    const commits=h("button",{type:"button",class:"chip"+(this.mode==="commits"?" on":""),textContent:"Commitler"+(this.history?" ("+this.history.commits.length+(this.history.truncated?"+":"")+")":"")});
    const toolbar=h("div",{class:"project-list-toolbar"},files,changes,live,commits);
    const content=h("div",{class:"project-file-list"});
    files.addEventListener("click",()=>{this.mode="files";this.drawTree();});
    changes.addEventListener("click",()=>{this.mode="changes";this.drawTree();});
    live.addEventListener("click",()=>this.activateHistory("live"));
    commits.addEventListener("click",()=>this.activateHistory("commits"));
    if(this.mode==="live"||this.mode==="commits"){
      this.treePane.replaceChildren(toolbar,this.historyView());
      return;
    }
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
    this.treePane.replaceChildren(toolbar,filter,content);drawContent();
  }
  private resetHistory():void {
    this.historyEpoch++;this.baselines=null;this.history=null;this.commitDetail=null;this.historyBusy=false;this.historyError="";
  }
  private activateHistory(mode:"live"|"commits"):void{
    this.mode=mode;this.drawTree();
    if(this.baselines===null&&!this.historyBusy)void this.loadBaselines();
  }
  private async loadBaselines():Promise<void>{
    const tree=this.selected;if(!tree)return;
    const gen=this.generation,epoch=++this.historyEpoch;
    this.historyBusy=true;this.historyError="";this.drawTree();
    try{
      const result=await this.request<{baselines:LiveBaseline[]}>({action:"baselines",tree:tree.id},tree.profile);
      if(!this.valid(gen)||epoch!==this.historyEpoch)return;
      this.baselines=result.baselines;
      this.historyBusy=false;
      const preferred=this.liveSelections.get(tree.id);
      const selection=result.baselines.find(b=>b.key===preferred)??(result.baselines.length===1?result.baselines[0]:null);
      this.drawTree();
      if(selection)await this.loadHistory(selection.key);
    }catch(e){if(this.valid(gen)&&epoch===this.historyEpoch){this.historyError=String(e);this.historyBusy=false;this.drawTree();}}
  }
  private async loadHistory(baseline:string):Promise<void>{
    const tree=this.selected;if(!tree)return;
    const gen=this.generation,epoch=++this.historyEpoch;
    this.history=null;this.commitDetail=null;this.historyError="";this.historyBusy=Boolean(baseline);this.editorEpoch++;
    if(!baseline){this.liveSelections.delete(tree.id);this.drawTree();return;}
    this.liveSelections.set(tree.id,baseline);this.drawTree();
    try{
      const data=await this.request<ProjectHistory>({action:"history",tree:tree.id,baseline},tree.profile);
      if(!this.valid(gen)||epoch!==this.historyEpoch)return;
      this.history=data;this.historyBusy=false;this.drawTree();
    }catch(e){if(this.valid(gen)&&epoch===this.historyEpoch){this.historyError=String(e);this.historyBusy=false;this.drawTree();}}
  }
  private historyArgs(history:ProjectHistory):Record<string,string>{
    return {baseline:history.baseline.key,base_sha:history.base_sha,head_sha:history.head_sha};
  }
  private async loadCommit(commit:string):Promise<void>{
    const tree=this.selected,history=this.history;if(!tree||!history)return;
    const gen=this.generation,epoch=++this.historyEpoch;
    this.commitDetail=null;this.historyBusy=true;this.historyError="";this.editorEpoch++;this.drawTree();
    try{
      const result=await this.request<CommitDetail>({action:"history_commit",tree:tree.id,...this.historyArgs(history),commit},tree.profile);
      if(!this.valid(gen)||epoch!==this.historyEpoch)return;
      this.commitDetail=result;this.historyBusy=false;this.drawTree();
    }catch(e){if(this.valid(gen)&&epoch===this.historyEpoch){this.historyError=String(e);this.historyBusy=false;this.drawTree();}}
  }
  private historyView():HTMLElement{
    const tree=this.selected,history=this.history;
    const container=h("div",{class:"project-history"});
    const selector=h("select",{ariaLabel:"Canlı sürüm seç",disabled:this.historyBusy||!this.baselines?.length},
      h("option",{value:"",textContent:"Canlı sürüm seç…"}),
      ...(this.baselines??[]).map(b=>h("option",{value:b.key,textContent:b.key+" · "+b.reference})));
    selector.value=tree?this.liveSelections.get(tree.id)??"":"";
    selector.addEventListener("change",()=>void this.loadHistory(selector.value));
    const reload=h("button",{type:"button",textContent:"⟳",ariaLabel:"Canlı farkı yenile",disabled:this.historyBusy});
    reload.addEventListener("click",()=>{this.resetHistory();void this.loadBaselines();});
    container.append(h("div",{class:"project-history-select"},selector,reload));
    if(this.historyBusy)container.append(h("p",{class:"muted pad",textContent:"Yerel Git kanıtı okunuyor…"}));
    if(this.historyError)container.append(h("p",{class:"error pad",textContent:this.historyError}));
    if(!this.historyBusy&&this.baselines?.length===0)container.append(h("p",{class:"muted pad",textContent:"Bu repo için eşleşen canlı sürüm kaydı yok. Ayarlar → Canlı sürümler ve releases.repos eşlemesini kontrol edin."}));
    if(!history)return container;
    container.append(h("div",{class:"project-history-context",title:history.base_sha+" → "+history.head_sha},
      h("code",{textContent:history.base_sha.slice(0,8)}),h("span",{textContent:"→"}),h("code",{textContent:history.head_sha.slice(0,8)})));
    if(!history.ancestor)container.append(h("p",{class:"warn small pad",textContent:"Canlı commit branch atası değil. Fark iki commit'in içerik karşılaştırmasıdır; commitler yalnız branch tarafındandır."}));
    const content=h("div",{class:"project-file-list"});
    const search=h("input",{type:"search",placeholder:"Dosya veya commit ara…",ariaLabel:"Canlı fark ve commitlerde ara"});
    const draw=()=>{
      const q=search.value.trim().toLowerCase();
      const fileRows=(rows:ProjectChange[],commit?:string)=>{
        const matches=rows.filter(c=>c.path.toLowerCase().includes(q));
        return [...matches.slice(0,500).map(c=>{
          const button=h("button",{type:"button",class:"project-file",title:c.path,ariaLabel:(commit?"Commit farkını aç: ":"Canlı farkı aç: ")+c.path},
            h("span",{class:"project-filename",textContent:c.path}),h("span",{class:"project-change",textContent:changeLabel(c),title:c.status}));
          button.addEventListener("click",()=>void this.openHistoryDiff(c.path,commit));return button;
        }),...(matches.length>500?[h("p",{class:"muted pad",textContent:"İlk 500 dosya; filtreyle daraltın."})]:[]),...(!matches.length?[h("p",{class:"muted pad",textContent:"Commit edilmiş fark yok."})]:[])];
      };
      if(this.mode==="live"){content.replaceChildren(...fileRows(history.changes));return;}
      if(this.commitDetail){
        const detail=this.commitDetail;
        const back=h("button",{type:"button",textContent:"← Commitler",class:"ghost"});
        back.addEventListener("click",()=>{this.commitDetail=null;this.historyEpoch++;this.editorEpoch++;this.drawTree();});
        content.replaceChildren(h("div",{class:"project-history-select"},back,h("code",{textContent:detail.commit.slice(0,8),title:detail.commit})),
          h("p",{class:"muted small pad",textContent:"İlk parent → commit"+(detail.parent?" · "+detail.parent.slice(0,8):" · kök commit")}),...fileRows(detail.changes,detail.commit));return;
      }
      const matches=history.commits.filter(c=>(c.sha+" "+c.subject+" "+c.author).toLowerCase().includes(q));
      content.replaceChildren(...matches.map(c=>{
        const button=h("button",{type:"button",class:"project-commit",title:c.sha,ariaLabel:"Commit aç: "+c.sha.slice(0,8)},
          h("span",{class:"project-commit-subject",textContent:c.subject||"(mesaj yok)"}),
          h("span",{class:"muted small",textContent:c.sha.slice(0,8)+" · "+c.author+" · "+c.date.slice(0,10)}));
        button.addEventListener("click",()=>void this.loadCommit(c.sha));return button;
      }),...(!matches.length?[h("p",{class:"muted pad",textContent:"Branch'e özgü commit yok."})]:[]),
      ...(history.truncated?[h("p",{class:"muted pad",textContent:"İlk 100 commit gösteriliyor."})]:[]));
    };
    search.addEventListener("input",draw);container.append(search,content);draw();return container;
  }
  private async openHistoryDiff(path:string,commit?:string):Promise<void>{
    const tree=this.selected,history=this.history;if(!tree||!history)return;
    const gen=this.generation,epoch=++this.editorEpoch;
    this.message("Commit farkı okunuyor…");
    try{
      const diff=await this.request<ProjectDiff>({action:commit?"commit_diff":"history_diff",tree:tree.id,...this.historyArgs(history),path,...(commit?{commit}:{})},tree.profile);
      if(!this.valid(gen)||epoch!==this.editorEpoch||this.history!==history)return;
      const label=commit?"Commit "+commit.slice(0,8):history.base_sha.slice(0,8)+" → "+history.head_sha.slice(0,8);
      this.renderDiff(diff,label,undefined,()=>void this.openStructuralDiff(tree,history,diff,label,commit));
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch)this.message(String(e),true);}
  }
  private async openStructuralDiff(tree:ProjectTree,history:ProjectHistory,diff:ProjectDiff,label:string,commit?:string):Promise<void>{
    const gen=this.generation,epoch=++this.editorEpoch;
    const restore=()=>{this.editorEpoch++;this.renderDiff(diff,label,undefined,()=>void this.openStructuralDiff(tree,history,diff,label,commit));};
    const header=h("div",{class:"bar project-editor-header"},h("b",{class:"mono",textContent:diff.path}),pill("Yapısal fark"),h("span",{class:"grow"}));
    const back=h("button",{type:"button",textContent:"Git diff"});back.addEventListener("click",restore);header.append(back);
    const content=h("div",{class:"project-structural",ariaLabel:"Yapısal fark sonucu"},h("p",{class:"muted",textContent:"Değişmez Git kayıtları okunuyor…"}));
    this.editorPane.replaceChildren(header,content);
    this.message("");
    try{
      const result=await this.request<StructuralResult>({action:commit?"structural_commit_diff":"structural_diff",tree:tree.id,...this.historyArgs(history),path:diff.path,...(commit?{commit}:{})},tree.profile);
      if(!this.valid(gen)||epoch!==this.editorEpoch||this.history!==history||this.selected?.id!==tree.id)return;
      if(result.tree!==tree.id||result.path!==diff.path||result.base_sha!==history.base_sha||result.head_sha!==history.head_sha||result.to_sha!==(commit??history.head_sha)||!result.uncommitted_excluded)throw new Error("Yapısal farkın Git kanıtı değişti; yenileyin.");
      const statuses:Record<string,string>={compared:"Sözdizimi karşılaştırıldı",layout_only:"Yalnız sözdizimi dışındaki boşluklar değişti",identical_source:"Kaynak metni aynı",partial:"Kısmi sonuç; bazı semboller eşleştirilemedi",unsupported:"Bu dosya türü desteklenmiyor",unknown:"Sözdizimi güvenle karşılaştırılamadı"};
      const changeNames:Record<string,string>={added:"Eklendi",removed:"Silindi",changed:"Değişti",reordered:"Sırası değişti"};
      const notes:HTMLElement[]=[
        h("p",{class:"muted small",textContent:"Yalnız commit edilmiş Git kayıtları · çalışma ağacındaki kaydedilmiş/kaydedilmemiş düzenlemeler dahil değil. Davranış veya anlamsal eşdeğerlik kanıtı değildir."}),
        h("p",{class:"mono small",textContent:(result.from_sha??"Yok")+" → "+result.to_sha}),
        h("p",{class:result.status==="unknown"||result.status==="partial"||result.status==="unsupported"?"warn":"",textContent:statuses[result.status]??"Bilinmeyen sonuç"})];
      if(result.source_presence?.before===false)notes.push(h("p",{class:"warn small",textContent:"Önce ("+(result.from_sha?.slice(0,8)??"parent yok")+"): Bu revizyonda dosya yok."}));
      if(result.source_presence?.after===false)notes.push(h("p",{class:"warn small",textContent:"Sonra ("+result.to_sha.slice(0,8)+"): Bu revizyonda dosya yok."}));
      notes.push(h("p",{class:"muted small",textContent:"Alanlar, başlangıç blokları ve bazı iç içe/enum sabit gövdeleri ayrı sembol satırı olmayabilir. Üst sınıf veya enum satırını ve Git diff'i inceleyin."}));
      if(result.reason){
        const reasons:Record<string,string>={
          unsupported_language:"Desteklenmeyen dil",source_limit:"Dosya boyutu sınırı aşıldı",binary_or_non_utf8:"Dosya ikili veya UTF-8 değil",
          parse_error:"Sözdizimi ayrıştırılamadı",grammar_unavailable:"Dil ayrıştırıcısı kullanılamıyor",parse_time_limit:"Ayrıştırma emniyet süresi aşıldı",
          node_depth_or_time_limit:"Düğüm, derinlik veya emniyet süresi sınırı aşıldı",symbol_limit:"Sembol sayısı sınırı aşıldı",
          unclassified_tokens:"Bazı sözdizimi parçaları güvenle sınıflandırılamadı",invalid_tree:"Sözdizimi ağacı geçersiz",parser_busy:"Ayrıştırıcı meşgul; yeniden deneyin"
        };
        const side=result.side==="before"?"Önce":result.side==="after"?"Sonra":"";
        notes.push(h("p",{class:"muted small",title:result.reason,textContent:(reasons[result.reason]??"Bilinmeyen ayrıştırma nedeni")+(side?" · "+side:"")+(result.line?" · satır "+result.line:"")}));
      }
      if(result.ambiguous_symbols||result.unsupported_symbol_shape)notes.push(h("p",{class:"warn small",textContent:"Belirsiz veya desteklenmeyen imzalar atlandı; Git diff ile inceleyin."}));
      if(result.unclassified_syntax_changes)notes.push(h("p",{class:"warn small",textContent:"Semboller dışında sözdizimi değişiklikleri var; Git diff ile inceleyin."}));
      const loc=(at:StructuralLocation|null)=>at?h("span",{class:"mono small",title:at.revision+":"+at.path+":"+at.line,textContent:"L"+at.line+(at.end_line!==at.line?"–"+at.end_line:"")+" · "+at.revision.slice(0,8)}):h("span",{class:"muted small",textContent:"—"});
      const rows=result.changes.map(change=>{
        const at=change.after??change.before;
        if(!at)return h("p",{class:"warn",textContent:"Eksik sembol kanıtı"});
        return h("div",{class:"project-structural-row"},pill(changeNames[change.kind]??change.kind),h("div",{},
            h("b",{class:"mono",textContent:at.name}),h("div",{class:"muted small",textContent:at.kind+(at.arity===null?"":" · "+at.arity+" parametre")+" · "+at.id.slice(0,8)})),
            loc(change.before),loc(change.after));
      });
      content.replaceChildren(...notes,...rows,...(rows.length?[]:[h("p",{class:"muted",textContent:result.status==="compared"?"Desteklenen sembollerde sınıflandırılmış değişiklik yok; Git diff'i inceleyin.":"Git diff ile satır farklarını inceleyebilirsiniz."})]));
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch){content.replaceChildren(h("p",{class:"error",textContent:String(e)}),h("p",{class:"muted",textContent:"Normal Git diff kullanılabilir."}));}}
  }
  private renderDiff(diff:ProjectDiff,label:string,open?:HTMLElement,structural?:()=>void):void{
    this.editor?.destroy();this.editor=null;this.syncEditorState=null;this.activeFile="";this.drawTabs();this.drawIdentity();
    const pre=h("pre",{class:"project-diff",ariaLabel:"Git diff"});
    const lines=diff.text.split("\n"),fragment=document.createDocumentFragment();
    for(const line of lines.slice(0,6000)){
      const kind=line.startsWith("+")&&!line.startsWith("+++")?" added":line.startsWith("-")&&!line.startsWith("---")?" removed":line.startsWith("@@")?" hunk":"";
      fragment.append(h("div",{class:"project-diff-line"+kind,textContent:line||" "}));
    }
    pre.append(fragment);
    if(lines.length>6000)pre.append(h("p",{class:"muted",textContent:"İlk 6000 satır gösteriliyor. Tam fark için VS Code'u açın."}));
    const syntax=structural?h("button",{type:"button",textContent:"Yapısal fark"}):null;
    if(syntax&&structural)syntax.addEventListener("click",structural);
    this.editorPane.replaceChildren(h("div",{class:"bar project-editor-header"},h("b",{class:"mono",textContent:diff.path}),pill(label),h("span",{class:"grow"}),syntax,open??null),pre);
    this.message("");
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
      const open=h("button",{type:"button",textContent:"Dosyayı aç",disabled:this.inspection?.changes.some(c=>c.path===path&&c.status.includes("D"))??false});
      open.addEventListener("click",()=>void this.openFile(path));
      this.renderDiff(diff,diff.kind==="untracked"?"Yeni dosya":"HEAD → çalışma ağacı",open);
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch)this.message(String(e),true);}
  }
}
