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
type StructuralRenameCandidate={evidence:string;confidence:string;before:StructuralLocation;after:StructuralLocation};
type StructuralResult={tree:string;path:string;base_sha:string;head_sha:string;from_sha:string|null;to_sha:string;uncommitted_excluded:boolean;source_presence:{before:boolean;after:boolean};language:string|null;status:string;reason?:string;side?:string;line?:number|null;changes:StructuralChange[];rename_candidates?:StructuralRenameCandidate[];rename_candidate_status?:string;ambiguous_symbols?:number;unsupported_symbol_shape?:boolean;unclassified_syntax_changes?:boolean};

type ReviewSymbol={change:"added"|"removed"|"changed"|"reordered";before:{name:string;kind:string;line:number;end_line:number}|null;after:{name:string;kind:string;line:number;end_line:number}|null};
type ReviewCandidate={path:string;basis:string;rule:string;evidence:"changed_in_diff"|"exists_at_to_revision";git_status?:string;revision?:string;from_sha?:string|null;to_sha?:string};
type ReviewFile={path:string;git_status:string;language:string|null;is_test:boolean;status:string;reason?:string;symbols:ReviewSymbol[];symbols_truncated?:number;hints:string[];test_candidates:ReviewCandidate[];test_lookup?:"incomplete"};
type ReviewSummary={schema:string;status:"complete"|"partial";partial_reasons:string[];tree:string;base_sha:string;head_sha:string;to_sha:string;commit:string|null;uncommitted_excluded:boolean;totals:{files:number;listed_files:number;analyzed_files:number;tests_changed_in_diff:number;symbols:Record<string,number>};files:ReviewFile[]};
type LiveBaseline={key:string;reference:string};
type HistoryCommit={sha:string;author:string;date:string;subject:string};
type ProjectHistory={baseline:LiveBaseline;base_sha:string;head_sha:string;commits:HistoryCommit[];truncated:boolean;changes:ProjectChange[];ancestor:boolean};
type CommitDetail={commit:string;parent:string|null;changes:ProjectChange[]};
type ProjectMode="files"|"changes"|"live"|"commits"|"search";
type SearchHit={path:string;line:number;col:number;text:string;masked:boolean;revision:string};
type SearchCount={files:number;hits:number};
type SearchResult={invalid?:number;tree:{id:string;head:string};limit:number;matches:SearchHit[];complete:boolean;partial:boolean;partial_reasons:string[];stale:SearchCount;unverified:SearchCount;skipped:Record<string,number>;inventory_truncated:boolean};
type SymbolHit={path:string;line:number;end_line:number;name:string;kind:string;container:string|null;language:string;match:string;revision:string;dirty:boolean|null};
type SymbolResult={invalid?:number;tree:{id:string;head:string};limit:number;matches:SymbolHit[];complete:boolean;partial:boolean;partial_reasons:string[];stale:SearchCount;unverified:SearchCount;skipped:Record<string,number>;inventory_truncated:boolean;unsupported_language_files:number;snapshot:{dirty_known:boolean;dirty_files:number|null}};
const SYMBOL_KINDS:Record<string,string>={class:"sınıf",interface:"arayüz",enum:"enum",record:"record",annotation:"annotation",type:"tip",namespace:"namespace",method:"metot",constructor:"yapıcı",function:"fonksiyon"};
const SYMBOL_MAX=128;
const SEARCH_MIN=2,SEARCH_MAX=256,SEARCH_DEBOUNCE=300,SEARCH_LIMIT=100;
const SEARCH_REASONS:Record<string,string>={candidates:"aday sınırı",time:"süre doldu",bytes:"bayt sınırı doldu",limit:"sonuç sınırı ("+SEARCH_LIMIT+")",output:"yanıt sınırı",inventory:"dosya sınırı",per_file:"dosya başına hit sınırı"};
const SEARCH_SKIPPED:Record<string,string>={not_regular:"normal olmayan dosya",too_large:"büyük dosya",binary:"ikili dosya",non_utf8:"UTF-8 olmayan dosya",changed_during_read:"okunurken değişen dosya",parse_error:"sözdizimi hatalı dosya",unresolved:"çözülemeyen tanım/dosya"};
function safeHitPath(path:string):boolean{
  return path.length>0&&!path.startsWith("/")&&!/[\\\u0000:]/.test(path)&&!path.split("/").some(p=>p===""||p==="."||p==="..");
}
type ProjectBuffer={key:string;tree:string;path:string;source:ProjectRead;base:string;draft:string;busy:boolean};
type ProjectEditorOptions={path:string;text:string;readOnly:boolean;nonce:string;line?:number;onChange:(text:string)=>void;onSave:()=>void};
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
  private reviewShown=false;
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
  private searchQuery="";
  private searchSymbolMode=false;
  private symbolKind="";
  private symbolResult:SymbolResult|null=null;
  private searchResult:SearchResult|null=null;
  private searchBusy=false;
  private searchError="";
  private searchEpoch=0;
  private searchTimer=0;
  private searchAbort:AbortController|null=null;
  private searchBody:HTMLElement|null=null;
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

  private dirtySignature="";
  constructor(private readonly onIssue:(key:string)=>void,private readonly onUnsavedChange:()=>void=()=>{}){
    window.addEventListener("beforeunload",e=>{
      if([...this.buffers.values()].some(b=>b.draft!==b.base)){e.preventDefault();e.returnValue="";}
    });
  }
  /** Open files whose text differs from what was last saved; only this view knows them. */
  unsavedFiles():string[]{
    return [...this.buffers.values()].filter(b=>b.draft!==b.base).map(b=>b.path);
  }
  /** Tells the daemon at once when the set of unsaved files changes (no waiting for the next heartbeat). */
  private notifyUnsaved():void{
    const signature=this.unsavedFiles().join("\n");
    if(signature===this.dirtySignature)return;
    this.dirtySignature=signature;this.onUnsavedChange();
  }
  dispose():void{
    this.generation++;this.editorEpoch++;this.historyEpoch++;this.resetSearch();
    this.editor?.destroy();this.editor=null;this.syncEditorState=null;this.target=null;
  }
  private request<T>(action:Record<string,unknown>,key=this.key,signal?:AbortSignal):Promise<T>{
    return api<T>("/project",{method:"POST",body:JSON.stringify({key,...action}),signal});
  }
  private valid(generation:number):boolean{return generation===this.generation&&Boolean(this.target?.isConnected);}
  mount(target:HTMLElement,key:string):void{
    this.dispose();this.target=target;this.key=key;this.selected=null;this.inspection=null;this.data=null;this.activeFile="";this.filter="";this.resetHistory();this.resetSearch(true);
    this.header=h("div",{class:"project-header"});
    this.treePane=h("div",{class:"project-tree-pane"});
    this.editorPane=h("div",{class:"project-editor-pane"});
    this.tabs=h("div",{class:"project-file-tabs",ariaLabel:"Açık proje dosyaları"});
    this.status=h("div",{class:"project-message",role:"status"});
    this.identity=h("div",{class:"project-identity"});
    this.editorAction=h("div",{class:"project-editor-action"});
    const tabbar=h("div",{class:"project-editor-tabbar"},this.tabs,this.editorAction);
    const left=h("section",{class:"project-explorer"},...(shellIsWorkspace()?[this.treePane]:[this.header,this.treePane]));
    const right=h("section",{class:"project-detail"},tabbar,this.editorPane);
    const split=adjustableSplit("project","split",left,right,0.24);
    const tools=split.querySelector(".split-tools");
    if(tools)tabbar.append(tools);
    target.replaceChildren(h("div",{class:"project-workbench"},...(shellIsWorkspace()?[this.header]:[]),split,
      h("div",{class:"project-statusbar"},this.identity,this.status)));
    this.drawHeader();this.drawTree();this.renderEmpty();
    if(key)void this.loadTrees();
  }
  private drawHeader():void{
    const pick=h("button",{type:"button",class:"project-icon",textContent:"+",ariaLabel:"Jira işi seç",title:"Jira işi seç"});
    shellIconLabel(pick,"plus","Jira işi seç");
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
    shellIconLabel(reload,"refresh-cw","Yenile");
    reload.addEventListener("click",()=>void this.loadTrees());
    const editor=h("button",{type:"button",class:"project-editor-open",textContent:"↗ VS Code",ariaLabel:"VS Code'da aç",title:"Seçili worktree'yi VS Code'da aç",disabled:!this.selected});
    shellIconLabel(editor,"external-link","VS Code'da aç","VS Code");
    editor.addEventListener("click",async()=>{
      const tree=this.selected;if(!tree)return;
      try{await this.request({action:"open_editor",tree:tree.id},tree.profile);this.message("Doğrulanmış worktree VS Code'a gönderildi.");}
      catch(e){this.message(String(e),true);}
    });
    this.editorAction.replaceChildren(editor);
    this.header.replaceChildren(
      h("div",{class:"project-title"},h("strong",{textContent:shellIsExperimental()?"Proje":"EXPLORER"}),h("span",{class:"grow"}),pick,reload));
    const select=h("select",{ariaLabel:"Worktree seç",disabled:!this.data?.trees.length},
      h("option",{value:"",textContent:this.key?"Worktree seç…":"Jira işi seç…"}),
      ...(this.data?.trees??[]).map(t=>h("option",{value:t.id,textContent:t.service+" · "+t.profile})));
    select.value=this.selected?.id??"";
    select.addEventListener("change",()=>{
      const tree=this.data?.trees.find(t=>t.id===select.value);
      if(tree)void this.selectTree(tree);
    });
    if(shellIsWorkspace()){
      const rows=(this.data?.trees??[]).map(tree=>{
        const choose=h("button",{type:"button",class:"v3-repo-choice",ariaPressed:String(this.selected?.id===tree.id),title:tree.path},
          h("strong",{textContent:tree.service}),h("span",{class:"muted small",textContent:tree.profile}),h("code",{textContent:tree.branch}),h("span",{class:"muted small mono",title:tree.head,textContent:tree.head.slice(0,10)}));
        choose.addEventListener("click",()=>{if(this.selected?.id!==tree.id)void this.selectTree(tree);});return choose;
      });
      this.header.append(h("section",{class:"v3-repos",ariaLabel:"Doğrulanmış repo ve worktree kayıtları"},
        h("div",{class:"v3-repo-caption",textContent:"Repo / worktree · "+(this.key||"İş seçilmedi")}),
        rows.length?h("div",{class:"v3-repo-cols",ariaHidden:"true"},...['Servis','Profil','Branch','HEAD'].map(textContent=>h("span",{textContent}))):null,
        ...rows,
        !rows.length?h("p",{class:"muted small",textContent:this.key?"Doğrulanmış repo kaydı bekleniyor.":"Jira işi seçin."}):null,
        this.data?.skipped?h("p",{class:"warn small",textContent:this.data.skipped+" worktree doğrulanamadı."}):null));
    }else this.header.append(h("div",{class:"project-worktree"},select));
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
    this.selected=tree;this.inspection=null;this.activeFile="";this.filter="";this.resetHistory();this.resetSearch(true);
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
    const find=h("button",{type:"button",class:"chip"+(this.mode==="search"?" on":""),textContent:"Kod ara"});
    const toolbar=h("div",{class:"project-list-toolbar"},files,changes,find,live,commits);
    find.addEventListener("click",()=>{this.mode="search";this.drawTree();});
    const content=h("div",{class:"project-file-list"});
    files.addEventListener("click",()=>{this.mode="files";this.drawTree();});
    changes.addEventListener("click",()=>{this.mode="changes";this.drawTree();});
    live.addEventListener("click",()=>this.activateHistory("live"));
    commits.addEventListener("click",()=>this.activateHistory("commits"));
    if(this.mode!=="search")this.resetSearch();
    if(this.mode==="search"){
      this.treePane.replaceChildren(toolbar,this.searchView());
      return;
    }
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
  private resetSearch(clearQuery=false):void{
    this.searchEpoch++;window.clearTimeout(this.searchTimer);this.searchAbort?.abort();this.searchAbort=null;
    this.searchResult=null;this.symbolResult=null;this.searchBusy=false;this.searchError="";this.searchBody=null;
    if(clearQuery)this.searchQuery="";
  }
  private searchView():HTMLElement{
    const symbol=this.searchSymbolMode;
    const input=h("input",{type:"search",value:this.searchQuery,placeholder:symbol?"Sembol adı (sınıf, metot, fonksiyon)…":"Kodda ara (birebir, büyük/küçük harf duyarlı)…",ariaLabel:symbol?"Projede sembol ara":"Proje kodunda ara"});
    const textChip=h("button",{type:"button",class:"chip"+(symbol?"":" on"),textContent:"Metin"});
    const symbolChip=h("button",{type:"button",class:"chip"+(symbol?" on":""),textContent:"Sembol"});
    const switchTo=(next:boolean)=>{if(this.searchSymbolMode===next)return;this.searchSymbolMode=next;this.resetSearch();this.drawTree();};
    textChip.addEventListener("click",()=>switchTo(false));
    symbolChip.addEventListener("click",()=>switchTo(true));
    const kind=h("select",{ariaLabel:"Sembol türü"},h("option",{value:"",textContent:"Tüm türler"}),...Object.entries(SYMBOL_KINDS).map(([k,v])=>h("option",{value:k,textContent:v,selected:k===this.symbolKind})));
    kind.addEventListener("change",()=>{this.symbolKind=kind.value;this.scheduleSearch(0);});
    const body=h("div",{class:"project-file-list project-search-results",role:"region",ariaLabel:"Kod arama sonuçları"});
    this.searchBody=body;
    input.addEventListener("input",()=>{this.searchQuery=input.value;this.scheduleSearch();});
    input.addEventListener("keydown",e=>{if(e.key==="Enter"){e.preventDefault();this.scheduleSearch(0);}});
    if(this.searchQuery.trim()&&!(symbol?this.symbolResult:this.searchResult)&&!this.searchBusy)this.scheduleSearch(0);
    else this.drawSearch();
    return h("div",{class:"project-search"},h("div",{class:"project-list-toolbar"},textChip,symbolChip,...(symbol?[kind]:[])),input,body);
  }
  private searchValid(q:string):string{
    if(!q.trim())return "";
    if(this.searchSymbolMode){
      if(/[\u0000-\u001f\u007f\s]/.test(q.trim()))return "Sembol adı boşluk veya kontrol karakteri içeremez.";
      if(new TextEncoder().encode(q.trim()).length>SYMBOL_MAX)return "Sembol adı en çok "+SYMBOL_MAX+" UTF-8 bayt olabilir.";
      return "";
    }
    if(/[\u0000-\u001f\u007f]/.test(q))return "Arama metni tek satır olmalı; kontrol karakteri içeremez.";
    if(new TextEncoder().encode(q).length>SEARCH_MAX)return "Arama metni en çok "+SEARCH_MAX+" UTF-8 bayt olabilir.";
    if(q.trim().length<SEARCH_MIN)return "En az "+SEARCH_MIN+" karakter yazın.";
    return "";
  }
  private scheduleSearch(delay=SEARCH_DEBOUNCE):void{
    // A new keystroke invalidates every earlier request: abort + epoch.
    this.searchEpoch++;window.clearTimeout(this.searchTimer);this.searchAbort?.abort();this.searchAbort=null;
    const q=this.searchQuery,problem=this.searchValid(q);
    this.searchResult=null;this.symbolResult=null;this.searchError=problem;this.searchBusy=!problem&&Boolean(q.trim());
    this.drawSearch();
    if(!this.searchBusy)return;
    const epoch=this.searchEpoch;
    this.searchTimer=window.setTimeout(()=>void this.runSearch(q,epoch),delay);
  }
  private async runSearch(q:string,epoch:number):Promise<void>{
    const tree=this.selected;if(!tree||epoch!==this.searchEpoch)return;
    const gen=this.generation,abort=new AbortController();this.searchAbort=abort;
    try{
      if(this.searchSymbolMode){
        const body:Record<string,unknown>={action:"search_symbols",tree:tree.id,query:q.trim(),limit:SEARCH_LIMIT};
        if(this.symbolKind)body.kind=this.symbolKind;
        const found=await this.request<SymbolResult>(body,tree.profile,abort.signal);
        if(!this.valid(gen)||epoch!==this.searchEpoch||this.selected?.id!==tree.id)return;
        if(found.tree?.id!==tree.id)throw new Error("Arama başka bir worktree için döndü; sonuç atıldı.");
        const matches=found.matches.filter(m=>safeHitPath(m.path)&&Number.isInteger(m.line)&&m.line>0&&typeof m.revision==="string"&&typeof m.name==="string");
        const invalid=found.matches.length-matches.length;
        this.symbolResult={...found,matches,invalid,complete:found.complete&&invalid===0};
        this.searchBusy=false;this.searchError="";
        this.drawSearch();return;
      }
      const result=await this.request<SearchResult>({action:"search_text",tree:tree.id,query:q,limit:SEARCH_LIMIT},tree.profile,abort.signal);
      if(!this.valid(gen)||epoch!==this.searchEpoch||this.selected?.id!==tree.id)return;
      if(result.tree?.id!==tree.id)throw new Error("Arama başka bir worktree için döndü; sonuç atıldı.");
      const matches=result.matches.filter(m=>safeHitPath(m.path)&&Number.isInteger(m.line)&&m.line>0&&typeof m.revision==="string");
      const invalid=result.matches.length-matches.length;
      // A filtered answer is never presented as complete.
      this.searchResult={...result,matches,invalid,complete:result.complete&&invalid===0};
      this.searchBusy=false;this.searchError="";
    }catch(e){
      if(abort.signal.aborted||!this.valid(gen)||epoch!==this.searchEpoch)return;
      this.searchBusy=false;this.searchResult=null;this.searchError=String(e);
    }
    this.drawSearch();
  }
  private drawSearch():void{
    const body=this.searchBody;if(!body)return;
    if(this.searchSymbolMode){this.drawSymbols(body);return;}
    const result=this.searchResult,parts:HTMLElement[]=[];
    if(!this.searchQuery.trim())parts.push(h("p",{class:"muted pad",textContent:"Yalnız .java, .rs, .ts, .tsx dosyalarında, seçili worktree'de aranır. Secret benzeri satırlar gizlenir."}));
    if(this.searchBusy)parts.push(h("p",{class:"muted pad",role:"status",textContent:"Aranıyor…"}));
    if(this.searchError)parts.push(h("p",{class:"error pad",role:"alert",textContent:this.searchError}));
    if(result){
      const notes:string[]=[];
      const reasons=result.partial_reasons.map(r=>SEARCH_REASONS[r]??r);
      const skipped=Object.entries(result.skipped).filter(([k,v])=>v>0&&k in SEARCH_SKIPPED).map(([k,v])=>v+" "+SEARCH_SKIPPED[k]);
      const stale=result.stale.hits+result.unverified.hits;
      const badges=[pill(result.complete?"Tam":"Kısmi",result.complete?"done":"warn")];
      if(result.invalid)badges.push(pill(result.invalid+" geçersiz sonuç atıldı","warn"));
      if(stale)badges.push(pill(stale+" eski/doğrulanamayan sonuç atıldı","warn"));
      const skippedTotal=Object.entries(result.skipped).filter(([k])=>k in SEARCH_SKIPPED).reduce((a,[,v])=>a+v,0);
      if(skippedTotal)badges.push(pill(skippedTotal+" dosya atlandı","warn"));
      parts.push(h("div",{class:"project-search-summary"},h("span",{textContent:result.matches.length+" sonuç"}),...badges));
      if(!result.complete){
        notes.push("Arama tamamlanmadı"+(reasons.length?": "+reasons.join(", "):"")+". "+(result.matches.length?"":"Sonuç yok ama bu 'kodda yok' demek değildir. ")+"Aramayı daraltın.");
      }
      if(skipped.length)notes.push("Atlanan: "+skipped.join(", ")+".");
      if(result.stale.files||result.unverified.files)notes.push("Taramadan sonra değişen dosyalardaki sonuçlar gösterilmedi.");
      for(const n of notes)parts.push(h("p",{class:"warn small pad",textContent:n}));
      if(!result.matches.length&&result.complete)parts.push(h("p",{class:"muted pad",textContent:"Sonuç bulunamadı."}));
      const tree=this.selected;
      let current="";
      for(const hit of result.matches){
        if(hit.path!==current){
          current=hit.path;
          parts.push(h("div",{class:"project-search-file",title:hit.path,textContent:hit.path}));
        }
        const row=h("button",{type:"button",class:"project-search-hit"+(hit.masked?" masked":""),title:hit.path+":"+hit.line,ariaLabel:"Satırı aç: "+hit.path+":"+hit.line},
          h("span",{class:"project-search-line",textContent:String(hit.line)}),
          h("span",{class:"project-search-text",textContent:hit.masked?"satır gizlendi (secret benzeri)":hit.text.trim()}));
        row.addEventListener("click",()=>{if(tree&&this.selected?.id===tree.id)void this.openFile(hit.path,false,{line:hit.line,revision:hit.revision});});
        parts.push(row);
      }
    }
    body.replaceChildren(...parts);
  }
  private drawSymbols(body:HTMLElement):void{
    const result=this.symbolResult,parts:HTMLElement[]=[];
    if(!this.searchQuery.trim())parts.push(h("p",{class:"muted pad",textContent:"Java, TypeScript ve TSX dosyalarındaki sınıf, arayüz, enum, metot ve fonksiyon tanımları aranır (referans değil). Sonuçta kaynak metin yoktur."}));
    if(this.searchBusy)parts.push(h("p",{class:"muted pad",role:"status",textContent:"Aranıyor…"}));
    if(this.searchError)parts.push(h("p",{class:"error pad",role:"alert",textContent:this.searchError}));
    if(result){
      const reasons=result.partial_reasons.map(r=>SEARCH_REASONS[r]??r);
      const skipped=Object.entries(result.skipped).filter(([k,v])=>v>0&&k in SEARCH_SKIPPED).map(([k,v])=>v+" "+SEARCH_SKIPPED[k]);
      const stale=result.stale.hits+result.unverified.hits;
      const badges=[pill(result.complete?"Tam":"Kısmi",result.complete?"done":"warn")];
      if(result.invalid)badges.push(pill(result.invalid+" geçersiz sonuç atıldı","warn"));
      if(stale)badges.push(pill(stale+" eski/doğrulanamayan sonuç atıldı","warn"));
      if(result.unsupported_language_files)badges.push(pill(result.unsupported_language_files+" desteklenmeyen dil dosyası","warn"));
      parts.push(h("div",{class:"project-search-summary"},h("span",{textContent:result.matches.length+" sembol"}),...badges));
      if(!result.complete)parts.push(h("p",{class:"warn small pad",textContent:"Arama tamamlanmadı"+(reasons.length?": "+reasons.join(", "):"")+". "+(result.matches.length?"":"Sonuç yok ama bu 'sembol yok' demek değildir. ")+"Aramayı daraltın."}));
      if(skipped.length)parts.push(h("p",{class:"warn small pad",textContent:"Atlanan: "+skipped.join(", ")+"."}));
      if(result.unsupported_language_files)parts.push(h("p",{class:"muted small pad",textContent:"Yalnız Java/TypeScript/TSX taranır; diğer dillerdeki tanımlar bu sonuçta yoktur."}));
      if(!result.matches.length&&result.complete)parts.push(h("p",{class:"muted pad",textContent:"Sembol bulunamadı."}));
      const tree=this.selected;
      for(const hit of result.matches){
        const label=SYMBOL_KINDS[hit.kind]??hit.kind;
        const row=h("button",{type:"button",class:"project-search-hit",title:hit.path+":"+hit.line,ariaLabel:"Sembolü aç: "+hit.name+" "+hit.path+":"+hit.line},
          h("span",{class:"project-search-line",textContent:label}),
          h("span",{class:"project-search-text",textContent:(hit.container?hit.container+".":"")+hit.name+"  "+hit.path+":"+hit.line+(hit.dirty?"  (değişmiş)":"")}));
        row.addEventListener("click",()=>{if(tree&&this.selected?.id===tree.id)void this.openFile(hit.path,false,{line:hit.line,revision:hit.revision});});
        parts.push(row);
      }
    }
    body.replaceChildren(...parts);
  }
  /** Any change of history identity (tree, baseline, reload, commit, mode)
   * drops a shown summary and cancels its in-flight request, so its rows can
   * never open evidence from a different snapshot. */
  private invalidateReview():void{
    this.editorEpoch++;
    if(this.reviewShown){this.reviewShown=false;this.editorPane.replaceChildren();this.message("");}
  }
  private resetHistory():void {
    this.invalidateReview();
    this.historyEpoch++;this.baselines=null;this.history=null;this.commitDetail=null;this.historyBusy=false;this.historyError="";
  }
  private activateHistory(mode:"live"|"commits"):void{
    if(this.mode!==mode)this.invalidateReview();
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
    this.invalidateReview();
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
    this.invalidateReview();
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
    const reviewButton=h("button",{type:"button",textContent:"İnceleme özeti",ariaLabel:"PR inceleme özetini aç",disabled:this.historyBusy||!this.history});
    reviewButton.addEventListener("click",()=>void this.openReviewSummary(this.mode==="commits"?this.commitDetail?.commit:undefined));
    container.append(h("div",{class:"project-history-select"},selector,reload,reviewButton));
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
        back.addEventListener("click",()=>{this.invalidateReview();this.commitDetail=null;this.historyEpoch++;this.editorEpoch++;this.drawTree();});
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
    // The summary DOM is replaced right now by a history-bound placeholder
    // (still cleared by invalidateReview) so a pending diff can never leave
    // old summary rows visible under a changed baseline/commit.
    this.reviewShown=true;this.editorPane.replaceChildren(h("p",{class:"muted pad",textContent:"Commit farkı okunuyor…"}));
    this.message("Commit farkı okunuyor…");
    try{
      const diff=await this.request<ProjectDiff>({action:commit?"commit_diff":"history_diff",tree:tree.id,...this.historyArgs(history),path,...(commit?{commit}:{})},tree.profile);
      if(!this.valid(gen)||epoch!==this.editorEpoch||this.history!==history)return;
      const label=commit?"Commit "+commit.slice(0,8):history.base_sha.slice(0,8)+" → "+history.head_sha.slice(0,8);
      this.renderDiff(diff,label,undefined,()=>void this.openStructuralDiff(tree,history,diff,label,commit));
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch){this.reviewShown=false;this.editorPane.replaceChildren();this.message(String(e),true);}}
  }
  private async openReviewSummary(commit?:string):Promise<void>{
    const tree=this.selected,history=this.history;if(!tree||!history)return;
    const gen=this.generation,epoch=++this.editorEpoch;
    this.reviewShown=true;
    const header=h("div",{class:"bar project-editor-header"},h("b",{textContent:"İnceleme özeti"}),pill(commit?"Commit "+commit.slice(0,8):"Canlı → HEAD"),h("span",{class:"grow"}));
    const content=h("div",{class:"project-structural",ariaLabel:"İnceleme özeti"},h("p",{class:"muted",textContent:"Değişmez Git kayıtları okunuyor…"}));
    this.editorPane.replaceChildren(header,content);this.message("");
    try{
      const result=await this.request<ReviewSummary>({action:commit?"review_commit_summary":"review_summary",tree:tree.id,...this.historyArgs(history),...(commit?{commit}:{})},tree.profile);
      if(!this.valid(gen)||epoch!==this.editorEpoch||this.history!==history||this.selected?.id!==tree.id)return;
      if(result.schema!=="ted.review_summary.v1"||result.tree!==tree.id||result.base_sha!==history.base_sha||result.head_sha!==history.head_sha||result.to_sha!==(commit??history.head_sha)||!result.uncommitted_excluded)throw new Error("İnceleme özetinin Git kanıtı değişti; yenileyin.");
      const reasons:Record<string,string>={file_limit:"dosya sınırı",time_limit:"süre sınırı",symbol_limit:"sembol sınırı",incomplete_files:"bazı dosyalar çözümlenemedi",lookup_limit:"test arama sınırı",lookup_failed:"bazı test aramaları doğrulanamadı",file_list_limit:"liste sınırı"};
      const names:Record<string,string>={added:"Eklendi",removed:"Silindi",changed:"Değişti",reordered:"Sırası değişti"};
      const hintNames:Record<string,string>={symbols_removed:"Silinen sembol var",symbols_changed:"İmza/gövde değişti",unclassified_syntax_changes:"Sembol dışı değişiklik",no_conventional_test_changed_in_diff:"Adına uyan test bu farkta değişmedi"};
      const t=result.totals,sy=t.symbols;
      const notes=[
        h("p",{class:"muted small",textContent:"Yalnız commit edilmiş Git kayıtları · yalnız sözdizimi sembolleri. Test adayları dosya adı eşleşmesidir; kapsama veya etki kanıtı değildir. Ayrıntı için normal Git diff."}),
        h("p",{class:"mono small",textContent:t.files+" dosya · "+t.analyzed_files+" çözümlendi · +"+sy.added+" −"+sy.removed+" ~"+sy.changed+" ↕"+sy.reordered+" · farkta değişen test dosyası: "+t.tests_changed_in_diff}),
        ...(result.status==="partial"?[h("p",{class:"warn",textContent:"Kısmi sonuç: "+result.partial_reasons.map(r=>reasons[r]??r).join(", ")})]:[])];
      const rows=result.files.map(f=>{
        const open=h("button",{type:"button",class:"project-file",title:f.path,ariaLabel:"Git farkını aç: "+f.path},h("span",{class:"project-filename",textContent:f.path}),h("span",{class:"project-change",textContent:f.git_status+(f.is_test?" · test":"")+(f.status!=="compared"?" · "+f.status+(f.reason?" ("+f.reason+")":""):"")}));
        open.addEventListener("click",()=>{if(this.history!==history||this.selected?.id!==tree.id||(commit!==undefined&&this.commitDetail?.commit!==commit))return;void this.openHistoryDiff(f.path,commit);});
        const symbols=f.symbols.map(sym=>{const at=sym.after??sym.before;return h("div",{class:"project-structural-row"},pill(names[sym.change]??sym.change),h("b",{class:"mono",textContent:at?at.name:"?"}),h("span",{class:"muted small",textContent:at?at.kind+" · L"+at.line+(at.end_line!==at.line?"–"+at.end_line:""):""}));});
        const tests=f.test_candidates.map(c=>h("div",{class:"muted small mono",textContent:"test adayı (ad eşleşmesi): "+c.path+" · "+(c.evidence==="changed_in_diff"?"farkta "+(c.git_status??"")+(c.to_sha?" · "+c.to_sha.slice(0,8):""):"bu revizyonda var · "+(c.revision??"").slice(0,8))}));
        const lookup=f.test_lookup==="incomplete"?[h("div",{class:"warn small",textContent:"Test adayı araması tamamlanamadı; yokluk anlamına gelmez."})]:[];
        const hints=f.hints.length?[h("div",{class:"warn small",textContent:f.hints.map(x=>hintNames[x]??x).join(" · ")})]:[];
        return h("div",{},open,...lookup,...hints,...symbols,...(f.symbols_truncated?[h("div",{class:"muted small",textContent:"+"+f.symbols_truncated+" sembol daha (sınır)"})]:[]),...tests);
      });
      content.replaceChildren(...notes,...rows,...(t.files>t.listed_files?[h("p",{class:"muted small",textContent:"İlk "+t.listed_files+" dosya listelendi."})]:[]));
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch){content.replaceChildren(h("p",{class:"error",textContent:String(e)}),h("p",{class:"muted",textContent:"Normal Git diff kullanılabilir."}));}}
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
      const candidates=result.rename_candidates??[];
      if(candidates.length&&(candidates.length>20||result.status!=="compared"||!result.source_presence?.before||!result.source_presence?.after||!result.from_sha||!["checked","truncated"].includes(result.rename_candidate_status??"")))throw new Error("Yeniden adlandırma adayının Git kanıtı geçersiz.");
      const renameRows=candidates.map(pair=>{
        const matches=(at:StructuralLocation,kind:"removed"|"added")=>result.changes.some(c=>c.kind===kind&&(()=>{const loc=kind==="removed"?c.before:c.after;return loc?.id===at.id&&loc.name===at.name&&loc.kind===at.kind&&loc.line===at.line&&loc.end_line===at.end_line&&loc.arity===at.arity&&loc.path===at.path&&loc.revision===at.revision})());
        if(!pair.before||!pair.after||pair.before.path!==diff.path||pair.after.path!==diff.path||pair.before.revision!==result.from_sha||pair.after.revision!==result.to_sha||pair.confidence!=="low"||pair.evidence!=="unique_same_scope_exact_declaration_except_name"||!matches(pair.before,"removed")||!matches(pair.after,"added"))throw new Error("Yeniden adlandırma adayının Git kanıtı geçersiz.");
        return h("div",{class:"project-structural-row"},pill("Olası ad değişimi"),h("div",{},h("b",{class:"mono",textContent:pair.before.name+" → "+pair.after.name}),h("div",{class:"muted small",textContent:"Düşük güven · ad dışındaki bildirim baytları aynı"})),loc(pair.before),loc(pair.after));
      });
      const renameNotes=renameRows.length?[h("p",{class:"warn small",textContent:"Yalnız aynı kapsamdaki tekil, değişmemiş gövdeli ad değişimi adayları; silinen/eklenen satırlar korunur. Davranışsal eşdeğerlik veya kesin rename kanıtı değildir."})]:[];
      if(result.rename_candidate_status==="truncated")renameNotes.push(h("p",{class:"warn small",textContent:"Ad değişimi adayı sınırı aşıldı; yalnız ilk adaylar gösteriliyor."}));
      content.replaceChildren(...notes,...renameNotes,...renameRows,...rows,...(rows.length?[]:[h("p",{class:"muted",textContent:result.status==="compared"?"Desteklenen sembollerde sınıflandırılmış değişiklik yok; Git diff'i inceleyin.":"Git diff ile satır farklarını inceleyebilirsiniz."})]));
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch){content.replaceChildren(h("p",{class:"error",textContent:String(e)}),h("p",{class:"muted",textContent:"Normal Git diff kullanılabilir."}));}}
  }
  private renderDiff(diff:ProjectDiff,label:string,open?:HTMLElement,structural?:()=>void):void{
    this.reviewShown=false;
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
      shellIconLabel(close,"x","Dosyayı kapat: "+b.path);
      close.addEventListener("click",()=>{
        if(b.busy)return;
        if(b.draft!==b.base&&!confirm("Bu dosyanın kaydedilmemiş değişiklikleri bırakılacak. Kapatılsın mı?"))return;
        this.buffers.delete(this.bufferId(b.tree,b.path));this.notifyUnsaved();
        if(b.path===this.activeFile){this.editorEpoch++;this.editor?.destroy();this.editor=null;this.activeFile="";this.renderEmpty();}
        this.drawTabs();this.drawHeader();
      });
      return h("div",{class:"project-file-tab"+(b.path===this.activeFile?" active":"")},open,close);
    }));
  }
  private async openFile(path:string,force=false,at?:{line:number;revision:string}):Promise<void>{
    const tree=this.selected;if(!tree)return;
    const id=this.bufferId(tree.id,path);
    let buffer=this.buffers.get(id);
    // A search hit is only trusted after a fresh read of a clean buffer; dirty or busy buffers are kept and never jumped.
    const protectedBuffer=Boolean(buffer&&(buffer.busy||buffer.draft!==buffer.base));
    if(at&&buffer&&!protectedBuffer)force=true;
    if(force&&buffer?.draft!==buffer?.base&&!confirm("Kaydedilmemiş değişiklikler bırakılacak. Diskten yeniden oku?"))return;
    if(!buffer&&this.buffers.size>=8){this.message("En fazla 8 dosya sekmesi. Önce bir sekmeyi kapatın.",true);return;}
    const gen=this.generation;const epoch=++this.editorEpoch;
    const before=buffer,beforeDraft=buffer?.draft,beforeBase=buffer?.base,beforeSource=buffer?.source;
    let raced=false;
    try{
      if(!buffer||force){
        this.message("Dosya okunuyor…");
        const source=await this.request<ProjectRead>({action:"read",tree:tree.id,path},tree.profile);
        if(!this.valid(gen)||epoch!==this.editorEpoch)return;
        // While the read was in flight the user may have typed or started a save: never overwrite that buffer.
        const now=this.buffers.get(id);
        if(now!==before||(now&&(now.busy||now.draft!==beforeDraft||now.base!==beforeBase||now.source!==beforeSource))){
          raced=true;buffer=now;
          if(!now){this.message("Dosya okuma sırasında kapatıldı.",true);return;}
          if(this.activeFile===path&&this.editor){this.message("Dosya okunurken düzenleme başladı; düzenleme korundu, satır gösterilmedi.",true);return;}
        }else{
          const base=source.text.replace(/\r\n/g,"\n");
          buffer={key:tree.profile,tree:tree.id,path,source,base,draft:base,busy:false};
          this.buffers.set(id,buffer);
        }
      }
      if(!this.valid(gen)||epoch!==this.editorEpoch)return;
      if(!buffer)return;
      this.lastFiles.set(tree.id,path);
      this.activeFile=path;this.drawTabs();this.drawIdentity();
      this.editor?.destroy();this.editor=null;
      const exact=Boolean(at)&&!raced&&!protectedBuffer&&!buffer.busy&&buffer.draft===buffer.base&&buffer.source.revision===at?.revision;
      this.renderEditor(buffer,gen,epoch,exact?at?.line:undefined);
      if(at&&!exact)this.message(protectedBuffer||raced?"Açık düzenleme korundu; satır gösterilmedi (disk revizyonu farklı olabilir).":"Dosya arama sonrası değişti; satır gösterilmedi. Aramayı yenileyin.",true);
    }catch(e){if(this.valid(gen)&&epoch===this.editorEpoch)this.message(String(e),true);}
  }
  private renderEditor(buffer:ProjectBuffer,gen:number,epoch:number,line?:number):void{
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
      this.editor=module.mount(host,{path:buffer.path,text:buffer.draft,readOnly:!buffer.source.editable,line,nonce:document.querySelector<HTMLMetaElement>('meta[name="ted-style-nonce"]')?.content??"",
        onChange:text=>{
          const wasDirty=buffer.draft!==buffer.base;
          buffer.draft=text;update();this.notifyUnsaved();
          if(wasDirty!==(buffer.draft!==buffer.base)){this.drawTabs();this.drawHeader();}
        },onSave:doSave});
    }).catch(e=>{
      if(!this.valid(gen)||epoch!==this.editorEpoch)return;
      // A native textarea is a bounded, safe fallback if the lazy bundle fails.
      const fallback=h("textarea",{value:buffer.draft,readOnly:!buffer.source.editable,ariaLabel:"Dosya editörü",class:"project-fallback"});
      fallback.addEventListener("input",()=>{buffer.draft=fallback.value;update();this.notifyUnsaved();this.drawTabs();});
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
      this.notifyUnsaved();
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
