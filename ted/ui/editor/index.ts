// Lazy, small CodeMirror surface for existing text files. No shell, network,
// filesystem access or language server lives here.
import { EditorState } from "@codemirror/state";
import { EditorView, lineNumbers, highlightActiveLineGutter, keymap } from "@codemirror/view";
import { history, historyKeymap, defaultKeymap } from "@codemirror/commands";
import { searchKeymap, highlightSelectionMatches } from "@codemirror/search";
import { syntaxHighlighting, defaultHighlightStyle, bracketMatching } from "@codemirror/language";
import { java } from "@codemirror/lang-java";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { xml } from "@codemirror/lang-xml";
import { yaml } from "@codemirror/lang-yaml";

export interface Options {
  path: string;
  text: string;
  readOnly: boolean;
  nonce: string;
  line?: number;
  onChange: (text: string) => void;
  onSave: () => void;
}
function language(path: string) {
  const ext=path.split(".").pop()?.toLowerCase();
  if(ext==="java")return java();
  if(ext==="ts"||ext==="tsx")return javascript({typescript:true,jsx:ext==="tsx"});
  if(ext==="js"||ext==="jsx"||ext==="mjs"||ext==="cjs")return javascript({jsx:ext==="jsx"});
  if(ext==="json")return json();
  if(ext==="xml"||ext==="html")return xml();
  if(ext==="yml"||ext==="yaml")return yaml();
  return [];
}
export function mount(parent:HTMLElement, options: Options):{destroy:()=>void;focus:()=>void} {
  const dark=matchMedia("(prefers-color-scheme: dark)").matches;
  const theme=EditorView.theme({
    "&":{height:"100%",backgroundColor:"var(--bg)",color:"var(--fg)",fontSize:"13px"},
    ".cm-scroller":{fontFamily:"ui-monospace,Consolas,monospace",overflow:"auto"},
    ".cm-gutters":{backgroundColor:"var(--soft)",color:"var(--muted)",borderRight:"1px solid var(--line)"},
    ".cm-cursor":{borderLeftColor:"var(--fg)"},
    ".cm-activeLineGutter":{backgroundColor:"var(--line)"},
    ".cm-selectionBackground":{backgroundColor:dark?"#304d75":"#cfe3ff"}
  },{dark});
  const extensions=[
    lineNumbers(),highlightActiveLineGutter(),history(),bracketMatching(),highlightSelectionMatches(),
    syntaxHighlighting(defaultHighlightStyle,{fallback:true}),language(options.path),theme,
    EditorState.readOnly.of(options.readOnly),EditorView.editable.of(!options.readOnly),
    EditorView.contentAttributes.of({"aria-label":"Dosya editörü"}),
    keymap.of([{key:"Mod-s",run:()=>{options.onSave();return true;}},...defaultKeymap,...historyKeymap,...searchKeymap]),
    EditorView.updateListener.of(update=>{if(update.docChanged)options.onChange(update.state.doc.toString());}),
  ];
  if(options.nonce)extensions.push(EditorView.cspNonce.of(options.nonce));
  const view=new EditorView({parent,state:EditorState.create({doc:options.text,extensions})});
  if(options.line){
    const doc=view.state.doc,pos=doc.line(Math.min(Math.max(1,options.line),doc.lines)).from;
    view.dispatch({selection:{anchor:pos},effects:EditorView.scrollIntoView(pos,{y:"center"})});
  }
  return {destroy:()=>view.destroy(),focus:()=>view.focus()};
}
