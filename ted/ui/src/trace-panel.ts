// Existing Trace query and detail UI, mounted independently from the workspace.
// ---------- Trace ----------

type TraceField = { label: string; field: string };
type TraceEnv = { name: string; graylog_environment: string; streams: { id: string; label: string }[] };
type TraceConfigView = {
  range_seconds: number;
  search_fields: TraceField[];
  detail_fields: TraceField[];
  environments: TraceEnv[];
};
type TraceLog = {
  id: string;
  timestamp: string;
  group: string;
  log_type: string;
  message: string;
  summary: string;
  source: string;
  error: boolean;
  chunk: number | null;
  chunk_key: string;
  fields: Record<string, unknown>;
};
type TraceGroup = { id: string; complete: boolean; error: boolean; first: string; last: string; logs: TraceLog[] };
type TypeCount = { value: string; label: string; color: string; direction: string; count: number };
type TraceResult = {
  query: string;
  total: number;
  truncated: boolean;
  groups: TraceGroup[];
  types: TypeCount[];
  warnings: string[];
};

const RANGES: [string, number][] = [["15 dk", 900], ["1 saat", 3600], ["6 saat", 21600], ["24 saat", 86400], ["7 gün", 604800], ["30 gün", 2592000], ["60 gün", 5184000]];
// "All" (no field) searches an id across every field, so it looks back 60 days by default.
const ALL_RANGE = 5184000;
const RECENT_KEY = "ted-trace-recent";
// Bound real DOM work, even when a trace query returns thousands of logs.
const TRACE_PAGE_ROWS = 200;

const trace = {
  config: null as TraceConfigView | null,
  result: null as TraceResult | null,
  hidden: new Set<string>(),
  invert: false,
  closed: new Set<string>(),
  selected: "" as string,
  find: "",
  page: 0,
  format: "pretty" as "pretty" | "raw" | "merged",
  value: "",
  field: "",
  env: "",
  streams: new Set<string>(),
  range: 0,
};

function arrow(direction: string): string {
  return direction === "in" ? "←" : direction === "out" ? "→" : "•";
}

function clock(ts: string): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  const pad = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
}

function prettyText(text: string): string {
  const t = text.trim();
  if (t.startsWith("{") || t.startsWith("[")) {
    try {
      return JSON.stringify(JSON.parse(t), null, 2);
    } catch {
      return text;
    }
  }
  if (t.startsWith("<")) {
    let depth = 0;
    return t
      .replace(/>\s*</g, ">\n<")
      .split("\n")
      .map((line) => {
        if (/^<\//.test(line)) depth = Math.max(0, depth - 1);
        const out = "  ".repeat(depth) + line;
        if (/^<[^!?/][^>]*[^/]>$/.test(line) && !/<\/[^>]+>$/.test(line)) depth++;
        return out;
      })
      .join("\n");
  }
  return text;
}

function rememberSearch(value: string): string[] {
  const list = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]") as string[];
  const next = [value, ...list.filter((v) => v !== value)].slice(0, 10);
  localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  return next;
}

async function copyText(text: string, button: HTMLButtonElement): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    const old = button.textContent;
    button.textContent = "Kopyalandı";
    setTimeout(() => (button.textContent = old), 1200);
  } catch {
    button.textContent = "Kopyalanamadı";
  }
}

async function renderTrace(target: HTMLElement): Promise<void> {
  if (!trace.config) {
    try {
      trace.config = await api<TraceConfigView>("/trace/config");
      trace.range = trace.field === "" ? ALL_RANGE : trace.config.range_seconds;
      trace.env = trace.config.environments[0]?.name ?? "";
    } catch (error) {
      showError(target, error);
      return;
    }
  }
  const cfg = trace.config;
  const value = h("input", { class: "grow", type: "search", value: trace.value, placeholder: "Correlation / transaction id veya Graylog sorgusu", ariaLabel: "Aranacak değer" });
  value.setAttribute("list", "trace-recent");
  const recent = h("datalist", { id: "trace-recent" });
  const fillRecent = (items: string[]) => recent.replaceChildren(...items.map((v) => h("option", { value: v })));
  try { const stored:unknown=JSON.parse(localStorage.getItem(RECENT_KEY)??"[]"); if(Array.isArray(stored))fillRecent(stored.filter((v):v is string=>typeof v==="string")); } catch { /* optional search history */ }
  const field = h("select", { ariaLabel: "Alan" }, h("option", { value: "", textContent: "All" }), ...cfg.search_fields.map((f) => h("option", { value: f.field, textContent: f.label })));
  field.value = trace.field;
  const env = h("select", { ariaLabel: "Ortam" }, ...(cfg.environments.length ? cfg.environments.map((e) => h("option", { value: e.name, textContent: e.name })) : [h("option", { value: "", textContent: "varsayılan" })]));
  env.value = trace.env;
  const range = h("select", { ariaLabel: "Zaman aralığı" }, ...RANGES.map(([label, s]) => h("option", { value: String(s), textContent: label })));
  if (!RANGES.some(([, s]) => s === trace.range)) range.prepend(h("option", { value: String(trace.range), textContent: `${Math.round(trace.range / 60)} dk` }));
  range.value = String(trace.range);
  field.addEventListener("change", () => {
    const next = field.value === "" ? ALL_RANGE : cfg.range_seconds;
    if (!RANGES.some(([, s]) => s === next)) return;
    range.value = String(next);
    trace.range = next;
  });
  const streams = h("details", { class: "streams" });
  const drawStreams = () => {
    const current = cfg.environments.find((e) => e.name === env.value)?.streams ?? [];
    for (const id of [...trace.streams]) if (!current.some((s) => s.id === id)) trace.streams.delete(id);
    const summary = h("summary", { textContent: trace.streams.size ? `Stream (${trace.streams.size})` : "Stream (hepsi)" });
    streams.replaceChildren(
      summary,
      h(
        "div",
        { class: "menu" },
        current.length === 0 ? h("p", { class: "muted", textContent: "Ayarlarda stream yok; tümünde aranır." }) : null,
        ...current.map((s) => {
          const box = h("input", { type: "checkbox", checked: trace.streams.has(s.id) });
          box.addEventListener("change", () => {
            if (box.checked) trace.streams.add(s.id);
            else trace.streams.delete(s.id);
            summary.textContent = trace.streams.size ? `Stream (${trace.streams.size})` : "Stream (hepsi)";
          });
          return h("label", {}, box, ` ${s.label || s.id}`);
        }),
      ),
    );
  };
  drawStreams();
  env.addEventListener("change", drawStreams);
  const search = h("button", { type: "button", class: "primary", textContent: "Ara" });
  const count = h("span", { class: "muted small" });
  const filterBar = h("div", { class: "bar" });
  const list = h("div", { class: "list lanes" });
  const pagePrev=h("button",{type:"button",textContent:"Önceki",ariaLabel:"Önceki trace sayfası"});
  const pageNext=h("button",{type:"button",textContent:"Sonraki",ariaLabel:"Sonraki trace sayfası"});
  const pageInfo=h("span",{class:"muted small",role:"status",ariaLive:"polite"});
  const pages=h("div",{class:"bar trace-pages",hidden:true},pagePrev,pageInfo,pageNext);
  const detail = h("div", { class: "panel tdet" });
  const foot = h("p", { class: "muted small" });
  const message = h("div");

  const visible = (log: TraceLog,q:string) => {
    if (trace.hidden.has(log.log_type) === !trace.invert) return false;
    return !q || log.summary.toLowerCase().includes(q) || log.message.toLowerCase().includes(q);
  };

  const draw = () => {
    const r = trace.result;
    if (!r) {
      filterBar.replaceChildren();pages.hidden=true;
      list.replaceChildren(h("p", { class: "muted pad", textContent: "Bir değer girip arayın. Sonuçlar işlem (transaction) gruplarıyla gelir." }));
      detail.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir loga tıklayın." }));
      foot.textContent = "";
      count.textContent = "";
      return;
    }
    const types = new Map(r.types.map((t) => [t.value, t]));
    const toggleAll = h("button", { type: "button", class: "chip", textContent: trace.closed.size ? "Hepsini aç" : "Hepsini kapat" });
    toggleAll.addEventListener("click", () => {
      if (trace.closed.size) trace.closed.clear();
      else r.groups.forEach((g) => trace.closed.add(g.id));
      trace.page=0;
      draw();
    });
    const find = h("input", { type: "search", value: trace.find, placeholder: "Mesaj veya metot ara", ariaLabel: "Sonuçlarda ara" });
    find.addEventListener("input", () => {
      trace.find = find.value;
      trace.page=0;filtered=null;
      drawList(true);
    });
    const chips = r.types.map((t) => {
      const off = trace.hidden.has(t.value) !== trace.invert;
      const chip = h("button", { type: "button", class: `chip${off ? " off" : ""}`, title: t.value }, `${arrow(t.direction)} ${t.label} `, h("span", { class: "muted", textContent: String(t.count) }));
      if (!off) chip.style.cssText = `border-color:${t.color};color:${t.color}`;
      chip.addEventListener("click", () => {
        if (trace.hidden.has(t.value)) trace.hidden.delete(t.value);
        else trace.hidden.add(t.value);
        trace.page=0;
        draw();
      });
      return chip;
    });
    const invert = h("button", { type: "button", class: `chip${trace.invert ? " on" : ""}`, textContent: "Invert", title: "Seçimi tersine çevir" });
    invert.addEventListener("click", () => {
      trace.invert = !trace.invert;
      trace.page=0;
      draw();
    });
    filterBar.replaceChildren(toggleAll, find, ...chips, invert);

    // Reuse only within this immutable fetched result and filter. No log contents
    // are persisted or transmitted by paging, filtering or opening a detail.
    let filtered: {g:TraceGroup;i:number;indices:number[]}[] | null=null;
    const drawList = (scrollTop=false) => {
      if(!filtered){
        const q=trace.find.trim().toLowerCase();
        filtered=r.groups.flatMap((g,i)=>{
          const indices:number[]=[];
          g.logs.forEach((log,index)=>{if(visible(log,q))indices.push(index);});
          return indices.length?[{g,i,indices}]:[];
        });
      }
      const logicalRows=filtered.reduce((sum,{g,indices})=>sum+1+(trace.closed.has(g.id)?0:indices.length),0);
      const totalPages=Math.max(1,Math.ceil(logicalRows/TRACE_PAGE_ROWS));
      trace.page=Math.max(0,Math.min(trace.page,totalPages-1));
      const begin=trace.page*TRACE_PAGE_ROWS,end=Math.min(begin+TRACE_PAGE_ROWS,logicalRows);
      let offset=0;
      const blocks = filtered.flatMap(({g,i,indices}) => {
        const closed = trace.closed.has(g.id);
        const length=1+(closed?0:indices.length),groupStart=offset;
        offset+=length;
        if(offset<=begin||groupStart>=end)return [];
        const from=Math.max(0,begin-groupStart-1),to=Math.max(0,Math.min(indices.length,end-groupStart-1));
        const logs=closed?[]:indices.slice(from,to).map(index=>({index,log:g.logs[index]}));
        const head = h(
          "div",
          { class: "tgh", tabIndex: 0 },
          h("span", { textContent: closed ? "▶" : "▼" }),
          h("span", { class: "muted mono small", textContent: `#${i + 1}` }),
          h("span", { class: "key mono small", textContent: g.id }),
          h("span", { class: "grow" }),
          g.error ? pill("ERROR", "failed") : g.complete ? pill("OK Complete", "done") : null,
          h("span", { class: "muted small", textContent: `${indices.length}/${g.logs.length} log${begin>groupStart?" · devam":""}` }),
        );
        const toggle = () => {
          if (closed) trace.closed.delete(g.id);
          else trace.closed.add(g.id);
          drawList(true);
        };
        head.addEventListener("click", toggle);
        head.addEventListener("keydown", (e) => {
          if (e.key === "Enter") toggle();
        });
        const rows = closed
          ? []
          : logs.map(({log,index}) => {
              const t = types.get(log.log_type);
              const key = `${g.id}\u0000${index}`;
              const row = h(
                "div",
                { class: `ev${key === trace.selected ? " sel" : ""}${log.error ? " err" : ""}`, tabIndex: 0 },
                h("span", { class: "t", textContent: clock(log.timestamp) }),
                h("span", { class: "s", textContent: `${arrow(t?.direction ?? "")} ${t?.label ?? log.log_type}` }),
                h("span", { class: "m", textContent: log.summary || log.message.slice(0, 200), title: log.summary }),
              );
              (row.children[1] as HTMLElement).style.color = t?.color ?? "";
              const open = () => {
                trace.selected = key;
                trace.format = "pretty";
                list.querySelector(".ev.sel")?.classList.remove("sel");
                row.classList.add("sel");
                drawDetail(g, log);
              };
              row.addEventListener("click", open);
              row.addEventListener("keydown", (e) => {
                if (e.key === "Enter") open();
              });
              return row;
            });
        const block = h("div", { class: "tg" }, head, ...rows);
        block.style.borderLeft = `3px solid ${g.error ? "var(--bad)" : g.complete ? "var(--ok)" : "var(--line)"}`;
        return [block];
      });
      list.replaceChildren(...(blocks.length ? blocks : [h("p", { class: "muted pad", textContent: r.total ? "Filtreye uyan log yok." : "Sonuç yok." })]));
      if(scrollTop) list.scrollTop=0;
      pageInfo.textContent=logicalRows?`Sayfa ${trace.page+1}/${totalPages} · ${filtered.reduce((sum,x)=>sum+x.indices.length,0)} eşleşen log`:"0 eşleşen log";
      pages.hidden=totalPages<=1;
      pagePrev.disabled=trace.page===0;
      pageNext.disabled=trace.page>=totalPages-1;
      pagePrev.onclick=()=>{trace.page--;drawList(true);};
      pageNext.onclick=()=>{trace.page++;drawList(true);};
    };

    const drawDetail = (g: TraceGroup, log: TraceLog) => {
      const t = types.get(log.log_type);
      const chunks = log.chunk === null ? [] : g.logs.filter((l) => l.chunk !== null && l.chunk_key === log.chunk_key).sort((a, b) => (a.chunk ?? 0) - (b.chunk ?? 0));
      const shown = trace.format === "merged" ? prettyText(chunks.map((l) => l.message).join("")) : trace.format === "raw" ? log.message : prettyText(log.message);
      const fmt = (name: typeof trace.format, label: string, disabled = false) => {
        const b = h("button", { type: "button", class: `chip${trace.format === name ? " on" : ""}`, textContent: label, disabled });
        b.addEventListener("click", () => {
          trace.format = name;
          drawDetail(g, log);
        });
        return b;
      };
      const copyMsg = h("button", { type: "button", textContent: "Kopyala" });
      copyMsg.addEventListener("click", () => void copyText(shown, copyMsg));
      const raw = JSON.stringify(log.fields, null, 2);
      const copyRaw = h("button", { type: "button", textContent: "Kopyala" });
      copyRaw.addEventListener("click", () => void copyText(raw, copyRaw));
      const rows: [string, string][] = [
        ["Zaman", log.timestamp],
        ["İşlem", g.id],
        ...cfg.detail_fields.map((f): [string, string] => [f.label, log.fields[f.field] === undefined ? "" : String(log.fields[f.field])]),
        ["Kaynak", log.source],
      ];
      const heading = h("h2", { textContent: `${arrow(t?.direction ?? "")} ${t?.label ?? log.log_type}` });
      heading.style.color = t?.color ?? "";
      detail.replaceChildren(
        heading,
        h("dl", { class: "fields" }, ...rows.filter(([, v]) => v).flatMap(([k, v]) => [h("dt", { textContent: k }), h("dd", { textContent: v })])),
        h("div", { class: "bar" }, h("b", { textContent: "Mesaj" }), h("span", { class: "grow" }), fmt("pretty", "Biçimli"), fmt("raw", "Ham"), fmt("merged", chunks.length > 1 ? `Parçaları birleştir (${chunks.length})` : "Parçaları birleştir", chunks.length < 2), copyMsg),
        h("pre", { class: "code", textContent: shown || "(boş)" }),
        h("div", { class: "bar" }, h("b", { textContent: "Ham veri" }), h("span", { class: "grow" }), copyRaw),
        h("pre", { class: "code", textContent: raw }),
      );
    };

    drawList();
    const [groupId,index]=trace.selected.split("\u0000");
    const group=r.groups.find(g=>g.id===groupId);
    const selected=group?.logs[Number(index)];
    if(group&&selected) drawDetail(group,selected);
    else detail.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir loga tıklayın." }));
    count.textContent = `${r.total} log · ${r.groups.length} işlem${r.truncated?" · Kısmi sonuç":""}`;
    const times = r.groups.flatMap((g) => [g.first, g.last]).map((t) => new Date(t).getTime()).filter((t) => !Number.isNaN(t));
    const span = times.length ? Math.max(...times) - Math.min(...times) : 0;
    foot.textContent = `Sorgu: ${r.query} · süre: ${span < 60000 ? `${(span / 1000).toFixed(1)} sn` : `${Math.floor(span / 60000)} dk ${Math.round((span % 60000) / 1000)} sn`}`;
  };

  const run = async () => {
    if (search.disabled) return;
    const v = value.value.trim();
    if (!v) {
      value.focus();
      return;
    }
    Object.assign(trace, { value: v, field: field.value, env: env.value, range: Number(range.value) });
    search.disabled = true;
    search.textContent = "Aranıyor…";
    message.replaceChildren();
    try {
      trace.result = await api<TraceResult>("/trace/search", {
        method: "POST",
        body: JSON.stringify({ value: v, field: field.value, environment: env.value, streams: [...trace.streams], range_seconds: Number(range.value) }),
      });
      trace.closed.clear();
      trace.page=0;
      trace.selected = "";
      fillRecent(rememberSearch(v));
      message.replaceChildren(...trace.result.warnings.map((w) => h("p", { class: "warn", textContent: w })));
      draw();
    } catch (error) {
      showError(message, error);
    } finally {
      search.disabled = false;
      search.textContent = "Ara";
    }
  };
  search.addEventListener("click", () => void run());
  value.addEventListener("keydown", (e) => {
    if (e.key === "Enter") void run();
  });

  target.replaceChildren(
    h("div", { class: "bar" }, value, recent, field, env, range, streams, search, count),
    message,
    filterBar,
    pages,
    adjustableSplit("trace", "trace-split", list, detail, 0.5),
    foot,
  );
  draw();
  if (!trace.result && !target.hidden) value.focus();
}
