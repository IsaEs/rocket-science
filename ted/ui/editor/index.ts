// Lazy, small CodeMirror surface for existing text files. No shell, network,
// filesystem access or language server lives here.
import { EditorState } from "@codemirror/state";
import { EditorView, lineNumbers, highlightActiveLine, highlightActiveLineGutter, keymap } from "@codemirror/view";
import { history, historyKeymap, defaultKeymap } from "@codemirror/commands";
import { searchKeymap, highlightSelectionMatches } from "@codemirror/search";
import { syntaxHighlighting, HighlightStyle, bracketMatching } from "@codemirror/language";
import { tags as t } from "@lezer/highlight";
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
// Token colours come from CSS variables (style.css, per theme), so the editor follows the shell theme.
const tokenStyle=HighlightStyle.define([
  {tag:[t.keyword,t.operatorKeyword,t.modifier,t.controlKeyword],color:"var(--tok-kw)"},
  {tag:[t.string,t.regexp,t.special(t.string)],color:"var(--tok-str)"},
  {tag:[t.number,t.bool,t.null,t.atom],color:"var(--tok-num)"},
  {tag:[t.comment,t.lineComment,t.blockComment,t.docComment],color:"var(--tok-com)",fontStyle:"italic"},
  {tag:[t.function(t.variableName),t.function(t.propertyName),t.macroName],color:"var(--tok-fn)"},
  {tag:[t.typeName,t.className,t.namespace,t.tagName],color:"var(--tok-type)"},
  {tag:[t.variableName,t.propertyName,t.attributeName,t.definition(t.variableName)],color:"var(--tok-var)"},
  {tag:[t.operator,t.punctuation,t.separator,t.bracket],color:"var(--tok-op)"},
  {tag:[t.meta,t.annotation],color:"var(--tok-type)"},
  {tag:[t.heading,t.strong],fontWeight:"700"},{tag:t.emphasis,fontStyle:"italic"},{tag:t.link,color:"var(--accent)",textDecoration:"underline"},
]);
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
  const forced=document.documentElement.dataset.theme;
  const dark=forced?forced!=="light":matchMedia("(prefers-color-scheme: dark)").matches;
  const theme=EditorView.theme({
    "&":{height:"100%",backgroundColor:"var(--bg)",color:"var(--fg)",fontSize:"13px"},
    ".cm-scroller":{fontFamily:"var(--font-mono, ui-monospace, Consolas, monospace)",overflow:"auto",lineHeight:"1.55"},
    ".cm-activeLine":{backgroundColor:"var(--hover)"},
    ".cm-matchingBracket":{backgroundColor:"color-mix(in srgb, var(--accent) 25%, transparent)",outline:"1px solid var(--accent)"},
    ".cm-searchMatch":{backgroundColor:"color-mix(in srgb, var(--warn) 30%, transparent)"},
    ".cm-panels":{backgroundColor:"var(--soft)",color:"var(--fg)",borderColor:"var(--line)"},
    ".cm-gutters":{backgroundColor:"var(--soft)",color:"var(--muted)",borderRight:"1px solid var(--line)"},
    ".cm-cursor":{borderLeftColor:"var(--fg)"},
    ".cm-activeLineGutter":{backgroundColor:"var(--line)"},
    "&.cm-focused .cm-selectionBackground, .cm-selectionBackground":{backgroundColor:"color-mix(in srgb, var(--accent) 30%, transparent)"}
  },{dark});
  const extensions=[
    lineNumbers(),highlightActiveLineGutter(),highlightActiveLine(),history(),bracketMatching(),highlightSelectionMatches(),
    syntaxHighlighting(tokenStyle),language(options.path),theme,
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
