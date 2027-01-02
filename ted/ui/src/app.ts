/// <reference path="config-guide.ts" />
/// <reference path="split-layout.ts" />
/// <reference path="workspace-shell.ts" />
/// <reference path="shell-prefs.ts" />
/// <reference path="trace-panel.ts" />
/// <reference path="output-panel.ts" />
/// <reference path="project-explorer.ts" />
/// <reference path="local-work-panel.ts" />
/// <reference path="local-evidence-panels.ts" />
/// <reference path="deploy-card-evidence.ts" />
/// <reference path="worklog-inventory-panel.ts" />
/// <reference path="performance-panel.ts" />
/// <reference path="live-performance.ts" />
/// <reference path="prompt-review.ts" />
/// <reference path="pist-context.ts" />
/// <reference path="ai-ui-actions.ts" />
/// <reference path="voice-ui-input.ts" />
// TED local UI. Talks only to the loopback daemon; every API call carries the
// session token the daemon printed at start-up.

type Child = { key: string; browse_url?:string|null; summary: string; status: string };
type MainTask = {
  key: string;
  browse_url?:string|null;
  summary: string;
  status: string;
  status_category: string;
  issue_type: string;
  priority: string;
  updated: string;
  children: Child[];
  sprint?: { name: string; state: string; end: string } | null;
};
type Detail = {
  key: string;
  browse_url?:string|null;
  summary: string | null;
  status: string | null;
  status_category: string | null;
  priority: string | null;
  assignee: string | null;
  reporter: string | null;
  updated: string | null;
  description: string | null;
  parent: { key: string; summary: string | null; status: string | null } | null;
  subtasks: { key: string; browse_url?:string|null; summary: string | null; status: string | null }[];
  comments: { author: string | null; created: string | null; body: string | null }[];
};
type DevPr = {
  project: string; repo: string; id: number; title: string; status: string; author: string;
  from: string; to: string; updated: string; url: string; issues: string[]; can_diff: boolean;
};
type DevReport = { prs: DevPr[]; warnings: string[] };
type EntryStatus = "draft" | "sent" | "failed" | "blocked" | "uncertain";
type Entry = {
  key: string;
  summary: string;
  minutes: number;
  comment: string;
  commits: number;
  from_jira: boolean;
  issue_type?: string;
  parent?: string;
  parent_summary?: string;
  meeting?: boolean;
  status: EntryStatus;
  error?: string;
  note?: string;
  receipt?: {payload?: {backend?: string}; outcome?: string; id?: string | null; local_observation?: {receipt_id:string; reviewed_at:string}};
};
type Draft = {
  revision: string;
  date: string;
  prepared_at: string;
  target_minutes: number;
  already_logged_minutes: number;
  warnings: string[];
  entries: Entry[];
  retry_not_before?: number | null;
};
type Live = { path: string; services: Record<string, string> };
type Scored = { key: string; score: number; readiness: string; missing: string[]; escapes: string[]; note: string };
type TriageScores = { run: string; submitted_at: string | null; items: Record<string, Scored> };
type ReleaseCheck = {
  checked_at: string;
  services: { service: string; live: string; repo: string | null; status: string; newer: string[]; newer_count: number; error: string | null }[];
};
type Settings = { auto_send: boolean; notify: boolean; pr_gate?: boolean | null; auto_deploy?: boolean };
type Status = {
  pending_approvals?: number;
  today: string;
  backend: string;
  run_at: string;
  auto_send: boolean;
  notify: boolean;
  draft_ready: boolean;
  draft_unsent: boolean;
  scheduler_error: string | null;
  version?: string;
  /** An in-app update that could not finish cleanly and waits for a person. */
  update_attention?: string | null;
};

class ApiError extends Error {
  constructor(message: string, readonly status: number) {
    super(message);
  }
}

const TOKEN_KEY = "ted-token";

function sessionToken(): string {
  const match = /token=([0-9a-f]+)/.exec(location.hash);
  if (match) {
    sessionStorage.setItem(TOKEN_KEY, match[1]);
    history.replaceState(null, "", location.pathname);
  }
  return sessionStorage.getItem(TOKEN_KEY) ?? "";
}

const token = sessionToken();
// Writes on their way to the daemon (a draft save, an approval...) are unfinished
// work and unknown busy state for the update exit check; the update request itself does not count.
let writesInFlight = 0;

async function api<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);
  headers.set("X-Ted-Token", token);
  if (init.body) headers.set("Content-Type", "application/json");
  // Background polling stays out of the progress line.
  const tracked = !/^\/(status|activity|performance\/sample)(\?|\/|$)/.test(path);
  if (tracked) shellBusy(1);
  const write = (init.method ?? "GET").toUpperCase() !== "GET" && path !== "/update/apply";
  if (write) writesInFlight++;
  try {
    // A busy approval queue or drafts lock answers 503 + Retry-After. Only read requests are
    // repeated automatically; a POST/PUT/DELETE is never resent (a repeated approval or send
    // must be impossible), the message is shown and the user retries on purpose.
    let response = await fetch(`/api${path}`, { ...init, headers });
    const readOnly = (init.method ?? "GET").toUpperCase() === "GET";
    for (let attempt = 0; readOnly && attempt < 3 && response.status === 503 && response.headers.has("Retry-After"); attempt++) {
      await new Promise((resolve) => setTimeout(resolve, 400 * (attempt + 1)));
      response = await fetch(`/api${path}`, { ...init, headers });
    }
    const body = await response.json().catch(() => ({}));
    if (!response.ok) {
      throw new ApiError(String(body.error ?? response.statusText), response.status);
    }
    return body as T;
  } finally {
    if (write) writesInFlight--;
    if (tracked) shellBusy(-1);
  }
}

type Child_ = Node | string | null | undefined | false;

function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> & { class?: string } = {},
  ...children: Child_[]
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  const { class: className, ...rest } = props;
  if (className) el.className = className;
  Object.assign(el, rest);
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    el.append(child);
  }
  return el;
}

function compact(items: Child_[]): (Node | string)[] {
  return items.filter((i): i is Node | string => i !== null && i !== undefined && i !== false);
}

function pill(text: string | null, kind = ""): HTMLElement {
  return h("span", { class: `pill ${kind}`, textContent: text ?? "-" });
}

function duration(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours === 0) return `${rest}dk`;
  return rest === 0 ? `${hours}s` : `${hours}s ${rest}dk`;
}

function dayOf(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

function localDay(): string {
  return dayOf(new Date());
}

const root = document.getElementById("view") as HTMLElement;
// Each navigation mounts a distinct view, so stale async results cannot replace another screen.
let view: HTMLElement = root;
const statusLine = document.getElementById("status") as HTMLElement;
const badge = document.getElementById("badge") as HTMLElement;

function showError(target: HTMLElement, error: unknown): void {
  const message = friendlyError(error instanceof Error ? error.message : String(error));
  target.replaceChildren(h("p", { class: "error", role: "alert", textContent: message }));
}

/// Friendly Turkish text for the raw backend/radar errors users meet most often.
function friendlyError(message: string): string {
  const m = message.trim();
  if (/invalid tempo worklogs/i.test(m)) return "Tempo yanıtı okunamadı. Ayarlar'daki [worklog] ve radar Tempo bağlantısını kontrol edin, sonra yeniden deneyin.";
  if (/timed? ?out|timeout/i.test(m)) return "İstek zaman aşımına uğradı. Bağlantıyı kontrol edip yeniden deneyin. (" + m + ")";
  if (/failed to fetch|networkerror/i.test(m)) return "Hangar daemon'una ulaşılamadı. Uygulamanın çalıştığını kontrol edip sayfayı yenileyin.";
  return m;
}

/// One shared empty/not-configured state: what this screen is, how to enable it, one action.
function emptyState(title: string, text: string, ...actions: HTMLElement[]): HTMLElement {
  return h("section", { class: "empty" }, h("h3", { textContent: title }), h("p", { class: "muted", textContent: text }), actions.length ? h("div", { class: "bar" }, ...actions) : null);
}
function openSettingsButton(label = "Ayarlar'ı aç"): HTMLButtonElement {
  const b = h("button", { type: "button", class: "primary", textContent: label });
  b.addEventListener("click", () => show("config"));
  return b;
}

// ---------- Issues ----------

/// "5 gün kaldı (3 iş günü)" for a sprint end; negative when it already ended.
function sprintLeft(end: string): { text: string; days: number } | null {
  const t = Date.parse(end);
  if (Number.isNaN(t)) return null;
  const now = new Date();
  const days = Math.ceil((t - now.getTime()) / 86_400_000);
  let work = 0;
  for (let d = new Date(now); d.getTime() < t; d = new Date(d.getTime() + 86_400_000)) {
    const wd = d.getDay();
    if (wd !== 0 && wd !== 6) work++;
  }
  if (days < 0) return { text: "sprint bitti", days };
  if (days === 0) return { text: "sprint bugün bitiyor", days };
  return { text: `${days} gün kaldı (${work} iş günü)`, days };
}

function sprintLine(sprint: MainTask["sprint"]): string {
  if (!sprint) return "";
  const left = sprint.state === "ACTIVE" || !sprint.state ? sprintLeft(sprint.end) : null;
  return `${sprint.name}${left ? ` · ${left.text}` : ""}${sprint.end ? ` (bitiş ${sprint.end.slice(0, 10)})` : ""}`;
}

let tasks: MainTask[] = [];
let triage: TriageScores | null = null;
let selectedKey = "";
// Scoped issue tab navigation belongs to the mounted issue view, not the default cache.
let openMountedIssueTab: ((key: string) => boolean) | null = null;
let requestedIssue = "";
const ISSUES_CACHE = "ted.issues.cache";

type MorningDecision = {
  title: string;
  source: string;
  state: "clear" | "action" | "stale" | "unavailable";
  verified_at: number | null;
  blocker: string;
  next_action: string;
  url: string | null;
};

function morningPanel(): HTMLDetailsElement {
  const refresh = h("button", { type: "button", textContent: "Sabah işini yenile" });
  const body = h("div", { class: "list" });
  const note = h("p", { class: "muted", role: "status" });
  const panel = h("details", { class: "morning-panel" },
    h("summary", { textContent: "Sabah işi" }),
    h("div", { class: "bar" }, refresh, note), body,
  );
  const states = { clear: "Doğrulandı", action: "Takip et", stale: "Veri güncel değil", unavailable: "Veri yok" };
  let loaded = false;
  const load = async () => {
    if (refresh.disabled) return;
    refresh.disabled = true;
    note.textContent = "Kaynaklar okunuyor…";
    body.replaceChildren();
    try {
      const data = await api<{ decision_rows: MorningDecision[] }>("/morning");
      body.replaceChildren(...data.decision_rows.map((r) => {
        const seen = r.verified_at == null ? "Doğrulanmadı" : new Date(r.verified_at * 1000).toLocaleString();
        const title = r.url && /^https?:\/\//i.test(r.url)
          ? h("a", { href: r.url, target: "_blank", rel: "noopener noreferrer", textContent: r.title })
          : h("strong", { textContent: r.title });
        return h("article", { class: "morning-row" },
          title, " ", pill(states[r.state], r.state === "clear" ? "done" : ""),
          h("p", { class: "muted", textContent: `Kaynak: ${r.source} · Son doğrulama: ${seen}` }),
          h("p", { textContent: `Engel / durum: ${r.blocker}` }),
          h("p", { textContent: `Sıradaki adım: ${r.next_action}` }),
        );
      }));
      note.textContent = "Salt okunur özet";
      loaded = true;
    } catch {
      note.textContent = "Sabah işi alınamadı; kaynakların güncel durumu bilinmiyor.";
    } finally {
      refresh.disabled = false;
    }
  };
  panel.addEventListener("toggle", () => { if (panel.open && !loaded) void load(); });
  refresh.addEventListener("click", () => { void load(); });
  return panel;
}

async function renderIssues(): Promise<void> {
  if(activeScreen!=='issues')return;
  const target=view;
  const filter = h("input", { class: "grow", type: "search", placeholder: "Ara…", title: "Anahtar, başlık veya duruma göre ara", ariaLabel: "İşleri ara" });
  const refresh = h("button", { type: "button", textContent: "Yenile" });
  const sort = h(
    "select",
    { ariaLabel: "Sıralama" },
    ...[
      ["status", "Duruma göre"],
      ["updated", "Son güncellenen"],
      ["type", "Tipe göre"],
      ["key", "Anahtara göre"],
    ].map(([value, label]) => h("option", { value, textContent: label })),
  );
  sort.value = localStorage.getItem("ted.issues.sort") ?? "status";
  const list = h("div", { class: "list" }, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  const panel = h("div", { class: "panel" }, h("p", { class: "muted", textContent: "Detay için bir işe tıklayın." }));
  const note = h("span", { class: "muted" });
  const sprintNote = h("span", { class: "sprint" });
  const closeDetail = h("button", { type: "button", class: "ghost issue-close-detail", textContent: "Detayı kapat", hidden: true });
  const shownCount=h("span",{class:"muted small"});
  type NamedFilter = { id: string; label: string };
  let namedFilters: NamedFilter[] = [];
  let activeFilter = "";
  let scopedTasks: MainTask[] = [];
  let scopeState: "loading" | "ready" | "error" = "ready";
  let scopeError = "";
  let requestEpoch = 0;
  const scopeTabs = h("div", { class: "subtabs issue-scope-tabs", hidden: true, role: "group", ariaLabel: "İş görünümü" });
  const visibleTasks = () => activeFilter ? scopedTasks : tasks;
  const listPane=h("section",{class:"issue-list-pane"},
    h("div",{class:"issue-list-heading"},h("h2",{textContent:"İşlerim"}),shownCount,refresh),
    scopeTabs,
    h("div",{class:"bar issue-list-filter"},filter,sort),
    h("div",{class:"issue-list-status"},note,sprintNote),list);
  const split = adjustableSplit(shellIsWorkspace()?"issues-v3":"issues","split",listPane,panel,shellIsWorkspace()?0.26:0.32);
  split.querySelector(".split-tools")!.append(closeDetail);
  split.classList.add("no-selection");
  filter.value=localStorage.getItem("ted.issues.filter")??"";
  selectedKey = "";
  target.replaceChildren(split);
  closeDetail.addEventListener("click", () => {
    if(!canLeaveIssue())return;
    issueTabs.clearSelection();renderIssueTabs();split.classList.add("no-selection");
    selectedKey = "";
    closeDetail.hidden = true;
    panel.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir işe tıklayın." }));
    draw();
  });
  const drawSprint = () => {
    const seen = new Map<string, NonNullable<MainTask["sprint"]>>();
    for (const t of visibleTasks()) if (t.sprint && (t.sprint.state === "ACTIVE" || !t.sprint.state)) seen.set(t.sprint.name, t.sprint);
    sprintNote.replaceChildren(...[...seen.values()].map((sp) => h("span", { class: "pill sprint-pill", textContent: sprintLine(sp), title: "Jira sprint bitiş zamanı" })));
  };

  const openIssue = (t: MainTask) => {
    if(!canLeaveIssue())return;
    issueTabs.open(t.key);renderIssueTabs();split.classList.remove("no-selection");
    selectedKey = t.key;
    closeDetail.hidden = false;
    draw();
    void showDetail(panel, t);
  };
  openMountedIssueTab = (key: string) => {
    if (!split.isConnected || activeScreen !== "issues" || !activeFilter) return false;
    if (!key) { closeDetail.click(); return true; }
    if (selectedKey === key) return true;
    // A pinned task outside the chosen scope remains directly addressable by
    // Jira key, without treating it as a member of the scoped list.
    openIssue(visibleTasks().find(t => t.key === key) ?? {key,summary:key,status:"Jira durumu bilinmiyor",status_category:"",issue_type:"",priority:"",updated:"",children:[]});
    return true;
  };
  // The list container survives filter/sort/refresh draws. Keep just two
  // handlers here, not one closure pair per displayed issue. Bind each actual
  // row to its exact task rather than looking it up by a possibly repeated key.
  let rowTasks = new WeakMap<HTMLElement, MainTask>();
  const taskForEvent = (event: Event): MainTask | undefined => {
    const element = event.target instanceof Element
      ? event.target
      : event.target instanceof Node ? event.target.parentElement : null;
    const row = element?.closest(".row");
    if (!(row instanceof HTMLElement) || row.parentElement !== list) return undefined;
    // Group headers and descendant interactive controls are not row activation.
    // The row's own tabindex remains available for keyboard Enter.
    const control = element?.closest("button,a[href],input,select,textarea,[contenteditable]:not([contenteditable='false']),[role='button'],[role='link'],[tabindex]");
    if (control && control !== row && row.contains(control)) return undefined;
    return rowTasks.get(row);
  };
  list.addEventListener("click", event => {
    const task = taskForEvent(event);
    if (task) openIssue(task);
  });
  list.addEventListener("keydown", event => {
    if (event.key !== "Enter") return;
    const task = taskForEvent(event);
    if (task) openIssue(task);
  });
  const draw = () => {
    rowTasks = new WeakMap<HTMLElement, MainTask>();
    const q = filter.value.trim().toLowerCase();
    if (activeFilter && scopeState !== "ready") {
      shownCount.textContent = "";
      sprintNote.replaceChildren();
      list.replaceChildren(h("p", {
        class: scopeState === "error" ? "error" : "muted",
        role: "status",
        textContent: scopeState === "loading" ? "Filtre yükleniyor…" : scopeError,
      }));
      return;
    }
    const shown = sortTasks(
      visibleTasks().filter((t) => !q || [t.key, t.summary, t.status, t.issue_type].some((v) => v.toLowerCase().includes(q))),
      sort.value,
    );
    drawSprint();
    shownCount.textContent=String(shown.length)+" iş";
    if (shown.length === 0) {
      list.replaceChildren(h("p", { class: "muted", textContent: "Gösterilecek iş yok." }));
      return;
    }
    let group="";
    list.replaceChildren(
      ...shown.flatMap((t) => {
        const row = h(
          "div",
          { class: `row${t.key === selectedKey ? " selected" : ""}`, tabIndex: 0 },
          h("span", { class: "key", textContent: t.key }),
          h("span", { class: `type ${typeClass(t.issue_type)}`, textContent: t.issue_type || "-", title: t.issue_type }),
          h("span", { class: "summary", textContent: t.summary || "(başlık yok)" }),
          pill(t.status, t.status_category),
          !activeFilter && scoreBadge(t.key),
          t.children.length > 0 &&
            h("span", {
              class: "sub",
              textContent: t.children.map((c) => `${c.key} · ${c.status}`).join("   "),
            }),
        );
        rowTasks.set(row, t);
        if(sort.value==="status"){
          const category=t.status_category||"new";
          if(category!==group){
            group=category;
            const label=category==="indeterminate"?"Devam eden":category==="done"?"Tamamlanan":"Yapılacak";
            return [h("div",{class:"grp",textContent:label}),row];
          }
        }
        return [row];
      }),
    );
  };

  function drawScopeTabs(): void {
    scopeTabs.hidden = namedFilters.length === 0;
    scopeTabs.replaceChildren(...[{ id: "", label: "Tümü" }, ...namedFilters].map(f => {
      const b = h("button", { type: "button", class: `chip${activeFilter === f.id ? " on" : ""}`,
        textContent: f.label, disabled: refresh.disabled });
      b.setAttribute("aria-pressed", String(activeFilter === f.id));
      b.addEventListener("click", () => {
        if (activeFilter === f.id || refresh.disabled || !canLeaveIssue()) return;
        issueTabs.clearSelection();
        renderIssueTabs();
        split.classList.add("no-selection");
        selectedKey = "";
        closeDetail.hidden = true;
        panel.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir işe tıklayın." }));
        activeFilter = f.id;
        // Custom views have no persisted/cache fallback; never substitute Tümü.
        scopedTasks = [];
        scopeState = activeFilter ? "loading" : "ready";
        draw();
        void load();
      });
      return b;
    }));
  }
  function setNamedFilters(value: unknown): void {
    if (!Array.isArray(value)) return;
    namedFilters = value.filter((f): f is NamedFilter => Boolean(f) &&
      typeof f.id === "string" && /^[a-z][a-z0-9_-]{0,39}$/.test(f.id) &&
      typeof f.label === "string" && f.label.length > 0).slice(0, 12);
    drawScopeTabs();
  }

  // The last default list is shown at once. Named filters never use this
  // cache or the global task/triage state, including when a query fails.
  const load = async (fresh = false) => {
    const epoch = ++requestEpoch;
    const scope = activeFilter;
    refresh.disabled = true;
    drawScopeTabs();
    if (scope) {
      scopeState = "loading";
      scopedTasks = [];
      note.textContent = "";
      draw();
      try {
        const got = await api<{ filter: string; tasks: MainTask[] }>(
          "/issues?filter=" + encodeURIComponent(scope));
        if (!split.isConnected || epoch !== requestEpoch || scope !== activeFilter) return;
        if (got.filter !== scope || !Array.isArray(got.tasks)) throw new Error("Filtre yanıtının kapsamı doğrulanamadı.");
        scopedTasks = got.tasks;
        scopeState = "ready";
        draw();
        note.textContent = `Güncellendi ${new Date().toTimeString().slice(0, 5)}`;
      } catch (error) {
        if (!split.isConnected || epoch !== requestEpoch || scope !== activeFilter) return;
        scopeState = "error";
        scopeError = `Filtre alınamadı: ${error instanceof Error ? error.message : String(error)}`;
        scopedTasks = [];
        draw();
      } finally {
        if (epoch === requestEpoch) { refresh.disabled = false; drawScopeTabs(); }
      }
      return;
    }
    note.textContent = tasks.length > 0 ? "Güncelleniyor…" : "";
    try {
      const got = await api<{ tasks: MainTask[]; triage?: TriageScores; filters?: NamedFilter[] }>(fresh ? "/issues?refresh=1" : "/issues");
      if(!target.isConnected || !split.isConnected || epoch !== requestEpoch || activeFilter)return;
      tasks = got.tasks;
      triage = got.triage ?? null;
      setNamedFilters(got.filters ?? []);
      localStorage.setItem(ISSUES_CACHE, JSON.stringify({ tasks }));
      draw();
      const selected=tasks.find(t=>t.key===selectedKey);
      const title=panel.querySelector("h2");
      if(selected&&title?.textContent===selectedKey)title.textContent=selected.summary;
      note.textContent = `Güncellendi ${new Date().toTimeString().slice(0, 5)}`;
    } catch (error) {
      if (tasks.length === 0) showError(list, error);
      else note.textContent = `Güncellenemedi: ${error instanceof Error ? error.message : String(error)}`;
      // Even if the base Jira query fails, configured view names are local.
      try {
        const names = await api<{ filters: NamedFilter[] }>("/issues?list_filters=1");
        if (split.isConnected && epoch === requestEpoch && !activeFilter) setNamedFilters(names.filters);
      } catch { /* keep the base query's actionable error */ }
    } finally {
      if (epoch === requestEpoch) { refresh.disabled = false; drawScopeTabs(); }
    }
  };
  if (tasks.length === 0) {
    try {
      tasks = (JSON.parse(localStorage.getItem(ISSUES_CACHE) ?? "{}") as { tasks?: MainTask[] }).tasks ?? [];
    } catch {
      tasks = [];
    }
  }
  if (tasks.length > 0) draw();
  filter.addEventListener("input",()=>{localStorage.setItem("ted.issues.filter",filter.value);draw();});
  sort.addEventListener("change", () => {
    localStorage.setItem("ted.issues.sort", sort.value);
    draw();
  });
  refresh.addEventListener("click", () => void load(true));
  // A pinned/previous session's issue must open even when Jira is unavailable or
  // it no longer matches the current assigned-issues filter.
  const wanted = requestedIssue || issueTabs.current();
  requestedIssue = "";
  if (wanted) {
    openIssue(tasks.find(t => t.key === wanted) ?? {key:wanted,summary:wanted,status:"Jira durumu bilinmiyor",status_category:"",issue_type:"",priority:"",updated:"",children:[]});
  }
  await load();
}

// Score from the last agent triage run (`ted triage submit`), if any.
function scoreBadge(key: string): HTMLElement | false {
  const s = triage?.items[key];
  if (!s) return false;
  const level = s.score >= 85 ? "ok" : s.score >= 70 ? "mid" : s.score >= 50 ? "warn" : "bad";
  return h("span", { class: `score ${level}`, textContent: `${s.score} · ${s.readiness}`, title: s.missing.join("\n") || s.note });
}

function typeClass(issueType: string): string {
  const t = issueType.toLowerCase();
  if (/bug|hata/.test(t)) return "bug";
  if (/story|hikaye/.test(t)) return "story";
  if (/epic/.test(t)) return "epic";
  return "task";
}

// In progress first, then to do, then done; inside a group the most recently updated first.
const STATUS_ORDER: Record<string, number> = { indeterminate: 0, new: 1, done: 2 };

function sortTasks(items: MainTask[], by: string): MainTask[] {
  const newest = (a: MainTask, b: MainTask) => b.updated.localeCompare(a.updated);
  const keyOrder = (a: MainTask, b: MainTask) => {
    const [pa, na] = a.key.split("-");
    const [pb, nb] = b.key.split("-");
    return pa.localeCompare(pb) || Number(nb) - Number(na);
  };
  const status = (t: MainTask) => STATUS_ORDER[t.status_category] ?? 1;
  const compare: Record<string, (a: MainTask, b: MainTask) => number> = {
    status: (a, b) => status(a) - status(b) || newest(a, b),
    updated: newest,
    type: (a, b) => a.issue_type.localeCompare(b.issue_type, "tr") || status(a) - status(b) || newest(a, b),
    key: keyOrder,
  };
  return [...items].sort(compare[by] ?? compare.status);
}

function devStatusKind(status: string): string {
  return status === "MERGED" ? "done" : status === "DECLINED" ? "failed" : "indeterminate";
}

// Development done for a task (and its sub-tasks): the linked pull requests in any state,
// each opening the same file diff as the PR screen.
async function loadDev(box: HTMLElement, task: MainTask): Promise<DevReport | null> {
  box.replaceChildren(h("p", { class: "muted", textContent: "Geliştirme yükleniyor…" }));
  try {
    const keys = task.children.map((c) => c.key).join(",");
    const report = await api<DevReport>(`/issues/${encodeURIComponent(task.key)}/dev${keys ? `?with=${encodeURIComponent(keys)}` : ""}`);
    if (report.prs.length === 0) {
      box.replaceChildren(h("p", { class: "muted", textContent: "Bu işe bağlı PR yok; geliştirme yapılmamış olabilir." }), ...report.warnings.map((w) => h("p", { class: "warn", textContent: w })));
      return report;
    }
    box.replaceChildren(
      ...report.prs.map((p) => {
        const diffBox = h("div", { class: "prdiff" });
        diffBox.hidden = true;
        const open = h("button", { type: "button", textContent: "Farkı göster", disabled: !p.can_diff });
        if (!p.can_diff) open.title = "Bitbucket adresi çözülemedi";
        let loaded = false;
        open.addEventListener("click", () => {
          diffBox.hidden = !diffBox.hidden;
          open.textContent = diffBox.hidden ? "Farkı göster" : "Farkı gizle";
          if (!diffBox.hidden && !loaded) {
            loaded = true;
            diffBox.replaceChildren(h("p", { class: "muted", textContent: "Diff yükleniyor…" }));
            void loadDiff(`/prs/${encodeURIComponent(p.project)}/${encodeURIComponent(p.repo)}/${p.id}`, diffBox);
          }
        });
        return h(
          "div",
          { class: "devpr" },
          h(
            "div",
            { class: "bar" },
            pill(p.status, devStatusKind(p.status)),
            h("span", { class: "key", textContent: `${p.repo || "-"} #${p.id}` }),
            h("span", { class: "grow", textContent: p.title }),
            open,
          ),
          h("div", { class: "meta" }, h("span", { class: "mono", textContent: `${p.from || "?"} → ${p.to || "?"}` }), p.author && h("span", { textContent: p.author }), p.updated && h("span", { textContent: p.updated.slice(0, 16).replace("T", " ") }), h("span", { textContent: p.issues.join(", ") }), p.url && h("a", { href: p.url, target: "_blank", rel: "noreferrer", textContent: "Bitbucket'ta aç" })),
          diffBox,
        );
      }),
      ...report.warnings.map((w) => h("p", { class: "warn", textContent: w })),
    );
    return report;
  } catch (error) {
    showError(box, error);
    return null;
  }
}

function triageBlock(key: string): Child_[] {
  const s = triage?.items[key];
  if (!s) return [];
  const when = (triage?.submitted_at ?? "").slice(0, 16).replace("T", " ");
  return [
    h("h3", { textContent: "Puanlama" }),
    h("div", { class: "meta" }, scoreBadge(key), h("span", { class: "muted", textContent: `run ${triage?.run} · ${when}` })),
    s.note && h("p", { textContent: s.note }),
    s.missing.length > 0 && h("ul", {}, ...s.missing.map((m) => h("li", { textContent: m }))),
    s.escapes.length > 0 && h("p", { class: "muted", textContent: "Analizden kaçanlar:" }),
    s.escapes.length > 0 && h("ul", {}, ...s.escapes.map((m) => h("li", { textContent: m }))),
  ];
}

function jiraTitleLink(label:string,key:string,url?:string|null):HTMLElement {
  if (url) {
    try {
      const target=new URL(url);
      if ((target.protocol==="https:"||target.protocol==="http:")&&!target.username&&!target.password&&!target.search&&!target.hash&&target.pathname.endsWith("/browse/"+encodeURIComponent(key))) {
        return h("a",{class:"jira-header-link",href:target.href,target:"_blank",rel:"noopener noreferrer",title:key+" · Jira’da aç",textContent:label});
      }
    } catch { /* A missing/malformed self URL leaves safe plain text. */ }
  }
  return h("span",{textContent:label});
}

// Map only explicit workflow labels. An unfamiliar status is not a completed
// step or permission to proceed. The stage indicator is navigation, not a gate.
function workspaceStage(status: string): number | null {
  const value=status.trim().toLowerCase();
  if (["open","backlog","to do","analysis","refinement","ready for refinement","ready for development"].includes(value)) return 0;
  if (["development","in development"].includes(value)) return 1;
  if (["code review","review","in review"].includes(value)) return 2;
  if (["development done","ready for deploy","deploy"].includes(value)) return 3;
  if (["ready to test","ready for test","test","testing","in test"].includes(value)) return 4;
  return null;
}
const WORKSPACE_STAGES = ["Refinement","Development","Review","Deploy","Test"] as const;
type WorkspacePackageSummary = {counts:string; allBlocked:boolean; needsInspection:boolean; inspect:()=>void};
function workspaceStageOverview(task: MainTask, navigate: (index:number)=>void, openTest:()=>void): {element:HTMLElement; refresh:(status:string,source:string)=>void; refreshPackages:(summary:WorkspacePackageSummary|null)=>void} {
  const row=h("ol",{class:"v3-stages",ariaLabel:"Jira iş akışı"});
  const title=h("h3",{class:"v3-stage-title"});
  const note=h("p",{class:"muted small",role:"status"});
  const action=h("button",{type:"button",class:"primary v3-main-action"});
  let next=0, test=false, packages:WorkspacePackageSummary|null=null;
  let stageTitle="", stageAction="";
  const refreshAction=()=>{
    // Package counts describe recorded statuses, never per-package executable readiness.
    title.textContent=stageTitle+(packages?.counts?" · "+packages.counts:packages?"":" · Paket durumu doğrulanmadı");
    action.textContent=packages?.allBlocked?"Engeli incele":packages?.needsInspection?"Paketleri incele":packages?stageAction:"Yerel kayıtları incele";
  };
  action.addEventListener("click",()=>{
    if(packages?.allBlocked||packages?.needsInspection)packages.inspect();
    else if(!packages)navigate(4);
    else if(test)openTest();
    else navigate(next);
  });
  const refreshPackages=(value:WorkspacePackageSummary|null)=>{packages=value;refreshAction();};
  const refresh=(status:string,source:string)=>{
    const stage=workspaceStage(status);
    row.replaceChildren(...WORKSPACE_STAGES.map((name,index)=>{
      const button=h("button",{type:"button",textContent:name,title:name+" kapsamını incele"});
      button.addEventListener("click",()=>index===4?openTest():navigate(index<2?1:index===2?2:3));
      return h("li",{class:index===stage?"current":"",...(index===stage?{ariaCurrent:"step"}:{} )},button);
    }));
    stageTitle=stage===null?"Aşama doğrulanmadı":WORKSPACE_STAGES[stage];
    note.textContent=source+": "+(status||"Bilinmiyor")+" · Bu etiket deploy veya test kanıtı değildir.";
    next=stage===2?2:stage===3?3:stage===4?0:stage===null?4:1;
    stageAction=stage===0?"Refinement’i aç":stage===1?"Development’ı aç":stage===2?"PR’ları incele":stage===3?"Deploy durumunu incele":stage===4?"Test kapsamını incele":"Yerel kayıtları incele";
    // The test stage links to the existing Jira details/child test tasks, not a fabricated test runner.
    test=stage===4;
    refreshAction();
  };
  refresh(task.status,"Jira liste durumu");
  const records=h("button",{type:"button",class:"ghost v3-records",textContent:"Oturumlar / paketler"});
  records.addEventListener("click",()=>navigate(4));
  return {element:h("section",{class:"v3-current-stage"},h("div",{class:"v3-stage-navigation"},row,records),h("div",{class:"v3-current-heading"},h("div",{},title,note),action)),refresh,refreshPackages};
}
async function showDetail(panel: HTMLElement, task: MainTask, back?: MainTask): Promise<void> {
  projectIssueKey=task.key;
  const experimental = shellIsExperimental();
  const v3 = shellIsWorkspace();
  // What the list already knows is shown immediately; Jira's full detail fills in below.
  const backLink = back ? h("button", { type: "button", textContent: `← ${back.key}` }) : null;
  backLink?.addEventListener("click", () => {if(canLeaveIssue())void showDetail(panel, back as MainTask);});
  const keyHead=h("span",{},jiraTitleLink(task.key,task.key,task.browse_url));
  const titleHead=h("h2",{},jiraTitleLink(task.summary,task.key,task.browse_url));
  const head = [
    ...(backLink ? [backLink] : []),
    h("div", { class: "meta" }, keyHead, h("span", { textContent: task.issue_type }), task.sprint && h("span", { class: "pill sprint-pill", textContent: sprintLine(task.sprint) })),
    titleHead,
    h("div", { class: "meta" }, pill(task.status, task.status_category), task.priority && h("span", { textContent: `Öncelik: ${task.priority}` })),
  ];
  const devBox = h("div");
  const workBox = h("div",{class:"issue-section"});
  const analysisBox = h("div",{class:"issue-section"});
  const workSummary = h("div",{class:"issue-work-summary"});
  const deployBox = h("div");
  const overview = h("div",{class:"issue-section"});
  const prSection = h("div",{class:"issue-section"},devBox);
  const deploySection = h("div",{class:"issue-section"},deployBox);
  const focus = h("button", {type:"button",textContent:"Günüm'e sabitle"});
  const focusMsg = h("span", {class:"muted small", role:"status"});
  focus.addEventListener("click", async()=>{focus.disabled=true;try{await workspaceRequest({action:"focus_add",key:task.key});focusMsg.textContent="Günüm'e eklendi";}catch(e){focusMsg.textContent=String(e);}finally{focus.disabled=false;}});
  const body = h("div", {}, h("p", { class: "muted", textContent: `${task.key} ayrıntıları yükleniyor…` }));
  const workEvidence=localWorkEvidencePanel(task.key);
  const detailDisclosure=h("details",{class:"v3-disclosure",open:!v3},h("summary",{textContent:"Jira açıklaması, alt görevler ve yorumlar"}),body);
  const evidenceDisclosure=h("details",{class:"v3-disclosure"},h("summary",{textContent:"Yerel iş kanıtı"}),workEvidence);
  const stageOverview=v3?workspaceStageOverview(task,index=>select(index),()=>{detailDisclosure.open=true;detailDisclosure.querySelector("summary")?.focus();}):null;
  if(v3) overview.append(stageOverview!.element,workSummary,detailDisclosure,evidenceDisclosure);
  else overview.append(workSummary,workEvidence,body);
  const tabs = h("div",{class:"issue-section-tabs",role:"tablist",ariaLabel:"İş ayrıntıları"});
  const sections = [
    [v3?"İş durumu":"Özet",overview],[experimental?"Refinement / Development":"Analiz / Development",analysisBox],[v3?"Review":"PR'lar",prSection],["Deploy",deploySection],[v3?"Oturumlar / paketler":"Oturumlar",workBox],
  ] as const;
  let devRequest:Promise<DevReport|null>|null=null;
  const getDev=()=>devRequest??(devRequest=loadDev(devBox,task).then(report=>{if(!report)devRequest=null;return report;}));
  let deployLoaded=false;
  const buttons:HTMLButtonElement[]=[];
  const select=(index:number)=>{
    sections.forEach(([,section],i)=>{
      section.hidden=i!==index;
      buttons[i].setAttribute("aria-selected",String(i===index));
      buttons[i].tabIndex=i===index?0:-1;
    });
    if(index===2)void getDev();
    if(index===3&&!deployLoaded){
      deployLoaded=true;
      void drawIssueDeploy(deployBox,getDev,()=>{deployLoaded=false;select(3);});
    }
  };
  sections.forEach(([label,section],index)=>{
    const id="issue-section-"+task.key+"-"+index;
    section.id=id;section.setAttribute("role","tabpanel");
    const button=h("button",{type:"button",role:"tab",textContent:label,id:id+"-tab"});
    button.setAttribute("aria-controls",id);
    section.setAttribute("aria-labelledby",button.id);
    button.addEventListener("click",()=>select(index));
    button.addEventListener("keydown",e=>{
      if(!["ArrowLeft","ArrowRight","Home","End"].includes(e.key))return;
      e.preventDefault();
      const next=e.key==="Home"?0:e.key==="End"?buttons.length-1:(index+(e.key==="ArrowLeft"?-1:1)+buttons.length)%buttons.length;
      select(next);buttons[next].focus();
    });
    tabs.append(button);buttons.push(button);
  });
  const project=h("button",{type:"button",class:experimental?"issue-project-link":"primary",textContent:"Projeyi aç"});
  project.addEventListener("click",()=>{if(canLeaveIssue()){projectIssueKey=task.key;show("project",true);}});
  const headerActions=h("div",{class:"issue-header-actions"},project,focus,focusMsg);
  panel.replaceChildren(h("div",{class:"issue-detail-head"},h("div",{},...head),headerActions),tabs,...sections.map(([,section])=>section));
  select(0);
  void drawWork(task.key,workBox,analysisBox,workSummary,false,stageOverview?.refreshPackages);
  try {
    const d = await api<Detail>(`/issues/${encodeURIComponent(task.key)}`);
    if (selectedKey !== (back ?? task).key || !body.isConnected) return;
    if(v3){
      stageOverview?.refresh(d.status??"","Jira ayrıntısı");
      // Test work is visible directly; no claim or mutation of test state.
      if(workspaceStage(d.status??"")===4)detailDisclosure.open=true;
    }
    if(d.browse_url){keyHead.replaceChildren(jiraTitleLink(task.key,task.key,d.browse_url));titleHead.replaceChildren(jiraTitleLink(task.summary,task.key,d.browse_url));}
    const mine = new Set(task.children.map((c) => c.key));
    const comments = d.comments.map((c) =>
      h("div", {},
        h("div", { class: "meta", textContent: `${c.author ?? "-"} · ${(c.created ?? "").slice(0, 16).replace("T", " ")}` }),
        wikiBlock(c.body)));
    const commentsSection = experimental && comments.length ? [h("details", {class: "issue-comments-disclosure", open: shellDetailedPresentation()}, h("summary",{textContent: "Son yorumlar ("+comments.length+")"}), ...comments)] : [...(comments.length?[h("h3",{textContent:"Son yorumlar"})]:[]), ...comments];
    body.replaceChildren(...compact([
      h(
        "div",
        { class: "meta" },
        d.assignee && h("span", { textContent: `Atanan: ${d.assignee}` }),
        d.updated && h("span", { textContent: `Güncellendi: ${d.updated.slice(0, 16).replace("T", " ")}` }),
      ),
      d.parent &&
        h("p", { class: "muted", textContent: `Üst iş: ${d.parent.key} ${d.parent.summary ?? ""} (${d.parent.status ?? "-"})` }),
      ...triageBlock(task.key),
      d.subtasks.length > 0 && h("h3", { textContent: "Alt görevler" }),
      d.subtasks.length > 0 &&
        h(
          "table",
          {},
          ...d.subtasks.map((s) => {
            const row = h(
              "tr",
              { class: "clickable", tabIndex: 0, title: "Ayrıntıyı ve PR'ları aç" },
              h("td", { class: "key", textContent: s.key + (mine.has(s.key) ? " ★" : "") }),
              h("td", { textContent: s.summary ?? "" }),
              h("td", {}, pill(s.status)),
            );
            const open = (): void => {
              if(!canLeaveIssue())return;
              const sub: MainTask = {
                key: s.key,
                browse_url:s.browse_url,
                summary: s.summary ?? "",
                status: s.status ?? "",
                status_category: "",
                issue_type: "Alt görev",
                priority: "",
                updated: "",
                children: [],
              };
              void showDetail(panel, sub, task);
            };
            row.addEventListener("click", open);
            row.addEventListener("keydown", (e) => {
              if (e.key === "Enter") open();
            });
            return row;
          }),
        ),
      h("h3", { textContent: "Açıklama" }),
      wikiBlock(d.description, "Açıklama yok."),
      ...commentsSection,
    ]));
  } catch (error) {
    showError(body, error);
    if(v3){detailDisclosure.open=true;stageOverview?.refresh("","Jira ayrıntısı okunamadı");}
  }
}

type WorkPackage = { id: string; title: string; repo: string; branch: string; status: string; pr_url: string; note: string; subtask?: string };
type CopilotHandoff = {source_provider:string;source_record_id:string;source_external_id:string;context:string;launched:boolean};
type AnalysisSession = {stage:"analysis"|"development";launched:boolean;source_record_id?:string};
type AgentSession = { id: string; agent: string; external_id: string; url: string; package: string; started_at: string; ended_at: string | null; note: string; cwd?:string; repo?:string; branch?:string; checkpoint?:string; next_action?:string; last_seen_at?:string; run_id?:string; handoff?:CopilotHandoff; analysis_session?:AnalysisSession; cli_prepared?:boolean };
type ResumeInfo = {session_id:string;cwd:string|null;program:string;args:string[];can_launch:boolean;new_session?:boolean;initial_prompt?:string};
function workspaceRequest<T=unknown>(data:Record<string,unknown>):Promise<T>{return api<T>("/workspace",{method:"POST",body:JSON.stringify(data)});}

type MemorySnapshot = {
  schema_version: number,key:string,partial:boolean,
  work:{state:string,data:null|{record_sha256:string,package_records:number,session_records:number,invalid_records:number,omitted_packages:number,omitted_sessions:number,analysis:null|{revision:number,current_approval:boolean,approval_revision:number|null,reviewed_at:string|null,open_questions:boolean},
    packages:{id:string,status:string,subtask:string|null,pr_link_recorded:boolean}[],
    sessions:{id:string,provider_recorded:string|null,stage:string|null,package:string|null,record_status:string,checkpoint_recorded:boolean,next_action_recorded:boolean}[]}},
  history:{state:string,data:null|{older_bytes_omitted:boolean,incomplete_last_line:boolean,invalid_rows:number,unknown_kinds:number,omitted_rows:number,events:{at:string,kind:string,byte_offset:number}[]}},
};
function projectMemoryCard(key:string):HTMLElement {
  const section=h("section",{class:"project-memory",ariaLabel:"Proje belleği"});
  const button=h("button",{type:"button",class:"ghost",textContent:"Yerel kanıt özetini oku"});
  const result=h("div",{class:"project-memory-result"});
  const status=h("p",{class:"muted small",role:"status",textContent:"Yalnız bu işin kayıtları; canlı süreç, Git/PR onayı veya yetki kanıtı değil. Not ve oturum içerikleri dahil edilmez."});
  const states:Record<string,string>={recorded:"Kayıt okundu",missing:"Kayıt yok",unavailable:"Okunamadı",oversized:"Boyut sınırı",changed:"Okurken değişti; yeniden oku",invalid:"Geçersiz kayıt"};
  const kinds:Record<string,string>={note:"Not",plan:"Plan",package:"Paket",session:"Oturum",checkpoint:"Kontrol noktası",analysis:"Analiz",unknown:"Bilinmeyen"};
  button.addEventListener("click",async()=>{
    button.disabled=true;
    result.replaceChildren();
    status.textContent="Yerel kayıt özeti okunuyor…";
    try{
      const r=await workspaceRequest<MemorySnapshot>({action:"project_memory",key,limit:12});
      if(!section.isConnected)return;
      if(r.schema_version!==1||r.key!==key)throw new Error("Beklenmeyen kayıt özeti");
      const w=r.work.data,hist=r.history.data;
      status.textContent="Kayıt kanıtı · canlı süreç, Git veya PR doğrulaması değil"+(r.partial?" · Kısmi kayıt / sınır aşıldı":"");
      const stateText=(state:string)=>Object.prototype.hasOwnProperty.call(states,state)?states[state]:"Bilinmiyor";
      const kindText=(kind:string)=>Object.prototype.hasOwnProperty.call(kinds,kind)?kinds[kind]:"Bilinmeyen";
      const recordedLabels:Record<string,string>={todo:"Yapılacak",doing:"Sürüyor (kayıt)",done:"Tamamlandı (kayıt)",blocked:"Engelli (kayıt)",open_recorded:"Açık kayıt",prepared_recorded:"Hazır kayıt",ended_recorded:"Kapanış kaydı",unknown:"Bilinmiyor"};
      const recordedLabel=(value:string)=>Object.prototype.hasOwnProperty.call(recordedLabels,value)?recordedLabels[value]:"Bilinmiyor";
      const bindings=w?h("details",{},
        h("summary",{textContent:"Paket / oturum kayıt kanıtı"}),
        ...(w.packages??[]).map(p=>h("div",{class:"project-memory-event"},h("strong",{textContent:p.id}),pill(recordedLabel(p.status)),p.subtask?h("span",{textContent:p.subtask}):null,p.pr_link_recorded?h("span",{class:"muted small",textContent:"PR bağlantısı kayıtlı"}):null)),
        ...(w.sessions??[]).map(s=>h("div",{class:"project-memory-event"},h("strong",{textContent:s.id}),h("span",{textContent:s.provider_recorded||"Sağlayıcı bilinmiyor"}),s.stage?h("span",{textContent:s.stage==="analysis"?"Analiz":s.stage==="development"?"Development":"Bilinmiyor"}):null,pill(recordedLabel(s.record_status)),s.package?h("span",{textContent:s.package}):null,s.checkpoint_recorded?h("span",{class:"muted small",textContent:"Kontrol noktası kayıtlı"}):null,s.next_action_recorded?h("span",{class:"muted small",textContent:"Sıradaki adım kayıtlı"}):null)),
        w.omitted_packages+w.omitted_sessions>0?h("p",{class:"muted small",textContent:"Sınır nedeniyle gösterilmeyen paket/oturum: "+(w.omitted_packages+w.omitted_sessions)}):null):null;
      result.append(h("div",{class:"day-signal"},
        h("strong",{textContent:"İş kaydı · "+stateText(r.work.state)}),
        w?h("p",{class:"small",textContent:w.package_records+" paket · "+w.session_records+" oturum kaydı · "+w.invalid_records+" geçersiz alan/satır"}):null,
        w?.analysis?h("p",{class:"small",textContent:"Analiz r"+w.analysis.revision+" · "+(w.analysis.current_approval?"Güncel onay kaydı":"Güncel onay yok")+(w.analysis.approval_revision!==null?" · Onay r"+w.analysis.approval_revision:"")+(w.analysis.open_questions?" · Açık soru var":"")}):null,
        w?h("p",{class:"muted small",textContent:"work.json SHA-256: "+w.record_sha256.slice(0,12)+"…"}):null,bindings),
        h("div",{class:"day-signal"},
          h("strong",{textContent:"Zaman çizelgesi · "+stateText(r.history.state)}),
          hist?h("p",{class:"muted small",textContent:(hist.older_bytes_omitted?"Yalnız son dosya bölümü. ":"")+(hist.omitted_rows?"Son "+hist.events.length+" kayıt gösteriliyor. ":"")+(hist.invalid_rows+hist.unknown_kinds>0?"Geçersiz/bilinmeyen satır: "+(hist.invalid_rows+hist.unknown_kinds)+". ":"")+(hist.incomplete_last_line?"Son satır tamamlanmamış.":"")}):null,
          ...(hist?.events??[]).map(e=>h("div",{class:"project-memory-event"},h("time",{class:"muted small",dateTime:e.at,textContent:e.at}),h("span",{textContent:kindText(e.kind)}),h("span",{class:"muted small",textContent:"@"+e.byte_offset})))));
    }catch(e){if(section.isConnected)showError(status,e);}
    finally{button.disabled=false;}
  });
  section.append(h("div",{class:"session-head"},h("h3",{textContent:"Proje belleği"}),button),status,result);
  return section;
}

function openWorkspaceIssue(key:string):void {if(activeScreen==="issues"&&selectedKey===key&&root.querySelector(".issue-section-tabs"))return;requestedIssue=key;show("issues");}
type HandoffPreview={source_id:string;source_external_id:string;cwd:string|null;suggested_context:string;existing_claude_id:string|null;expected_preview:string|null};
type DevelopmentHandoffGuard={blocked:()=>boolean;verify:(current:()=>boolean)=>Promise<void>;subscribe:(refresh:()=>void)=>void};
function copilotHandoffForm(key:string,s:AgentSession,reload:()=>void,blocked=false,guard?:DevelopmentHandoffGuard):{button:HTMLButtonElement;panel:HTMLElement;notice:HTMLElement} {
 const panel=h("section",{class:"session-handoff",hidden:true,ariaLabel:"Claude aktarım önizlemesi"});
 const body=h("div",{}),msg=h("p",{class:"small",role:"status"}),notice=h("p",{class:"muted small",role:"status",hidden:true});
 const panelId="claude-handoff-"+key+"-"+s.id;
 panel.id=panelId;
 const button=h("button",{type:"button",class:"primary",textContent:"Claude’a aktar",disabled:blocked,
   title:blocked?"Güncel development analiz onayı gerekli.":"Yerel özetin önizlemesini aç; Claude başlatılmaz.",ariaExpanded:"false"});
 button.setAttribute("aria-controls",panelId);
 const cancel=h("button",{type:"button",class:"ghost",textContent:"Önizlemeyi kapat"});
 let generation=0,working=false,invalidated=false;
 const unavailable=()=>blocked||invalidated||!!guard?.blocked();
 const active=(version:number)=>generation===version&&panel.isConnected&&!panel.hidden;
 const current=(version:number)=>active(version)&&!unavailable();
 const close=(focus=true)=>{generation++;working=false;panel.hidden=true;button.setAttribute("aria-expanded","false");body.replaceChildren();msg.replaceChildren();cancel.disabled=false;button.disabled=unavailable();if(focus)button.focus();};
 const invalidate=(reason:string)=>{close(false);notice.textContent=reason;notice.hidden=false;};
 const refresh=()=>{
   if(unavailable()){
     invalidate("Güncel development onayı doğrulanamadı. Analizi yenile veya kaydedilmemiş değişiklikleri gider.");
   }else button.disabled=working;
 };
 guard?.subscribe(refresh);refresh();
 cancel.addEventListener("click",()=>close());
 const busy=(value:boolean)=>{working=value;button.disabled=value||unavailable();cancel.disabled=value;};
 const fresh=async(version:number)=>{
   if(!current(version))throw new Error("Güncel development onayını doğrula.");
   if(guard)await guard.verify(()=>current(version));
   if(!current(version))throw new Error("Aktarım önizlemesi geçersizleşti.");
 };
 const deny=(version:number,e:unknown)=>{
   if(!active(version))return;
   if(guard){invalidated=true;invalidate("Development aktarımı durduruldu: "+(e instanceof Error?e.message:String(e))+" Analizi yenile ve yeniden incele.");}
   else showError(msg,e);
 };
 button.addEventListener("click",async()=>{
   if(unavailable()||working)return;
   if(!panel.hidden){close();return;}
   const version=++generation;
   panel.hidden=false;button.setAttribute("aria-expanded","true");working=true;button.disabled=true;notice.hidden=true;
   body.replaceChildren();msg.textContent="Yerel aktarım özeti hazırlanıyor…";
   try {
    await fresh(version);
    if(!current(version))return;
    const draft=await workspaceRequest<HandoffPreview>({action:"handoff_preview",key,source_id:s.id});
    if(!current(version))return;
    msg.replaceChildren();
    if(draft.source_id!==s.id||(guard&&(draft.source_external_id!==s.external_id||draft.cwd!==s.cwd)))throw new Error("Aktarım kaydı değişti; önizlemeyi yeniden aç.");
    if(draft.existing_claude_id){body.replaceChildren(h("p",{textContent:"Aktarım zaten bağlı: Claude · "+draft.existing_claude_id+". İlgili Claude kartından devam et."}));return;}
    if(!draft.cwd||!draft.source_external_id){
      if(guard)throw new Error("Development oturum kimliği veya özgün dizin eksik.");
      const missingId=h("input",{value:draft.source_external_id,readOnly:!!draft.source_external_id,placeholder:"Copilot session ID",ariaLabel:"Bu kaydın Copilot ID’si"});
      const missingCwd=h("input",{value:draft.cwd||"",readOnly:!!draft.cwd,placeholder:"Orijinal çalışma dizini (tam yol)",ariaLabel:"Bu kaydın çalışma dizini"});
      const complete=h("button",{type:"button",class:"primary",textContent:"Bu Copilot kaydını tamamla"});
      complete.addEventListener("click",async()=>{if(!current(version))return;complete.disabled=true;busy(true);try{
        await workspaceRequest({action:"copilot_attach",key,record_id:s.id,external_id:missingId.value.trim(),cwd:missingCwd.value.trim()});
        if(current(version))reload();
      }catch(e){if(current(version)){showError(msg,e);complete.disabled=false;busy(false);}}});
      body.replaceChildren(h("p",{class:"muted",textContent:"Bu eski Copilot kaydının eksik ID/dizin bilgisini tamamla. Mevcut notlar ve özgün kayıt korunur."}),h("div",{class:"bar"},missingId,missingCwd,complete));return;
    }
    if(!draft.expected_preview||!(/^[0-9a-f]{64}$/).test(draft.expected_preview))throw new Error("Kaynak kaydı veya çalışma dizini doğrulanamadı; önizlemeyi yenile.");
    const expectedPreview=draft.expected_preview;
    const summary=h("textarea",{rows:9,maxLength:20000,ariaLabel:"Claude aktarım metni"});summary.value=draft.suggested_context;
    const reviewed=h("input",{type:"checkbox"});
    const save=h("button",{type:"button",class:"primary",textContent:"Yeni Claude kaydı oluştur",disabled:true});
    let saving=false;
    const check=()=>{save.disabled=saving||!reviewed.checked||!summary.value.trim()||new TextEncoder().encode(summary.value).length>20000;};
    reviewed.addEventListener("change",check);summary.addEventListener("input",()=>{reviewed.checked=false;check();});
    save.addEventListener("click",async()=>{if(!current(version)||save.disabled)return;saving=true;busy(true);summary.readOnly=true;reviewed.disabled=true;check();try{
      await fresh(version);
      if(!current(version))return;
      await workspaceRequest({action:"handoff_create",key,source_id:s.id,context:summary.value,confirmed:reviewed.checked,expected_preview:expectedPreview});
      if(current(version))reload();
    }catch(e){if(current(version)){if(guard)deny(version,e);else{showError(msg,e);saving=false;busy(false);summary.readOnly=false;reviewed.disabled=false;reviewed.checked=false;check();}}}});
    body.replaceChildren(h("p",{class:"muted small session-path",textContent:"Çalışma dizini: "+draft.cwd}),
      h("p",{class:"muted small",textContent:"Copilot ile Claude farklı oturumlardır. Yerel kayıt önerisini düzenle, istersen Copilot’un özetini buraya yapıştır. Gizli bilgileri çıkar. Hangar bu metni hiçbir servise otomatik göndermez."}),
      summary,h("label",{class:"handoff-check"},reviewed,h("span",{textContent:"Metni ve dizini gözden geçirdim; yeni bir Claude UUID’si oluşturulsun."})),save);
   }catch(e){if(active(version))deny(version,e);}finally{if(current(version)){working=false;button.disabled=unavailable();}}
 });
 panel.append(h("div",{class:"session-head"},h("strong",{textContent:"Claude aktarım önizlemesi"}),cancel),
   h("p",{class:"muted small",textContent:"Yalnız yerel özet ve ayrı oturum kaydı hazırlanır. Claude’u açmak ve onaylı metni göndermek ayrı, manuel adımlardır."}),body,msg);return {button,panel,notice};
}
function savedHandoff(key:string,s:AgentSession,reload:()=>void):HTMLElement|null {
 const data=s.handoff;if(!data)return null;
 const summary=h("textarea",{rows:6,readOnly:true,ariaLabel:"Onaylanan aktarım metni"});summary.value=data.context;
 const copy=h("button",{type:"button",textContent:"Aktarım metnini kopyala"});const status=h("p",{class:"small",role:"status"});
 copy.addEventListener("click",async()=>{try{if(!navigator.clipboard)throw new Error("Pano kullanılamıyor");await navigator.clipboard.writeText(data.context);status.textContent="Kopyalandı. Claude terminaline kendin yapıştırıp gönder.";}catch{summary.focus();summary.select();status.textContent="Metin seçildi. Ctrl+C ile kopyala.";}});
 const retry=h("button",{type:"button",textContent:"İlk açılışı yeniden hazırla"});
 retry.addEventListener("click",async()=>{
   if(!confirm("Yalnızca Claude ilk açılışta başarısız olduysa, konuşma hiç oluşmadıysa ve önceki terminal kapalıysa kullan. Aynı yeni Claude UUID ile tekrar başlangıç hazırlansın mı?"))return;
   retry.disabled=true;try{await workspaceRequest({action:"handoff_retry",key,id:s.id,external_id:s.external_id,confirmed:true});reload();}catch(e){showError(status,e);retry.disabled=false;}
 });
 return h("details",{class:"session-handoff",open:!data.launched},h("summary",{textContent:"Copilot · "+data.source_record_id+" üzerinden aktarım"}),
    h("p",{class:"muted small session-path",textContent:"Kaynak Copilot ID: "+data.source_external_id}),
    h("p",{class:"muted small",textContent:"Aşağıdaki onaylanmış yerel metni kopyala, Claude terminaline kendin yapıştır. Otomatik gönderim yapılmaz."}),
    summary,h("div",{class:"bar"},copy,data.launched?retry:null),status);
}
function sessionCard(key:string,s:AgentSession,reload:()=>void,analysisReady=true,developmentGuard?:DevelopmentHandoffGuard):HTMLElement{
 const shell = h("div",{class:"session-card"});
 const copilot = s.agent.toLowerCase().includes("copilot");
 const claude = !copilot && s.agent.toLowerCase().includes("claude");
 const launchable=(claude||copilot)&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(s.external_id);
 const provider=copilot?"Copilot":"Claude";
 const status = s.ended_at ? pill("Kayıt kapalı") : pill("Açık kayıt · canlı durum bilinmiyor","indeterminate");
 const msg=h("div",{class:"small",role:"status"});
 const blocked=s.analysis_session?.stage==="development"&&!analysisReady;
 const handoff=copilot?copilotHandoffForm(key,s,reload,blocked||s.analysis_session?.stage==="development"&&!developmentGuard,developmentGuard):null;
 const resume=h("button",{type:"button",class:"primary",textContent:s.analysis_session?.stage==="analysis"?"Analiz terminalini aç":s.analysis_session?.stage==="development"?"Development terminalini aç":s.handoff?"Claude’da aç":s.cli_prepared===false?"Yeni "+provider+" oturumu":"Devam et",disabled:!launchable||blocked});
 const copy=h("button",{type:"button",textContent:"Oturum ID kopyala",disabled:!s.external_id});
 copy.addEventListener("click",()=>{if(!navigator.clipboard){msg.textContent=s.external_id;return;}void navigator.clipboard.writeText(s.external_id).then(()=>{msg.textContent="ID kopyalandı";},()=>{msg.textContent=s.external_id;});});
 resume.addEventListener("click",async()=>{
   resume.disabled=true;
   try{
    const spec=await workspaceRequest<ResumeInfo>({action:"resume_info",key,id:s.id});
    msg.replaceChildren(h("div",{class:"mono",textContent:spec.cwd||"Çalışma dizini bilinmiyor. Aynı ID'yi aşağıdan orijinal klasörle bağlayın."}),h("pre",{class:"code",textContent:[spec.program,...spec.args].join(" ")}),...(spec.initial_prompt?[h("p",{class:"muted small",textContent:"İlk açılış yönergesi: canlı sürüm başlangıç referansını doğrula."}), h("details",{},h("summary",{textContent:"İlk açılış yönergesi (harici terminal için kopyalanabilir)"}),h("textarea",{readOnly:true,rows:5,value:spec.initial_prompt,ariaLabel:"İlk açılış yönergesi"}))]:[]));
    if ((window as Window & { __TED_DESKTOP__?: boolean }).__TED_DESKTOP__ && spec.cwd) {
     msg.append(h("p",{textContent:"Hangar terminal panelinden oturumu açın."}));
     openNativeTerminal("/__ted_terminal?key="+encodeURIComponent(key)+"&id="+encodeURIComponent(s.id));
    } else if(spec.can_launch&&confirm(spec.new_session?"Aynı dizinde yeni, ayrılmış "+provider+" oturumu başlatılsın mı? Özet otomatik gönderilmez.":"Bu "+provider+" oturumu aynı çalışma dizininde bir terminalde açılsın mı? Yeni session oluşturulmaz.")){
     const r=await workspaceRequest<{launched:boolean}>({action:"resume",key,id:s.id,confirmed:true});
     if(r.launched){msg.append(h("p",{textContent:provider+" terminali açıldı."}));if(spec.new_session)reload();}
    }
   }catch(e){showError(msg,e);}finally{resume.disabled=false;}
 });
 const close=h("button",{type:"button",textContent:"Kaydı kapat",disabled:!!s.ended_at});
 close.addEventListener("click",async()=>{if(!confirm("Sadece Hangar oturum kaydı kapanır; sağlayıcı sohbeti silinmez veya durdurulmaz."))return;try{await workspaceRequest({action:"session_end",key,id:s.id});reload();}catch(e){showError(msg,e);}});
 shell.append(...compact([h("div",{class:"session-head"},h("strong",{textContent:s.agent+" · "+s.id}),status),
   h("div",{class:"session-id mono",textContent:s.external_id||"Harici ID yok"}),
   h("div",{class:"meta"},h("span",{textContent:"Son kayıt: "+(s.last_seen_at||s.ended_at||s.started_at).slice(0,16).replace("T"," ")}),s.package&&h("span",{textContent:"Paket "+s.package}),s.repo&&h("span",{textContent:s.repo}),s.branch&&h("span",{textContent:s.branch})),
   s.cwd?h("p",{class:"muted small session-path",textContent:s.cwd}):h("p",{class:"muted small",textContent:"Orijinal dizin kayıtlı değil (eski kayıt)."}),
   s.checkpoint?h("p",{textContent:s.checkpoint}):null,s.next_action?h("p",{class:"session-next",textContent:"Sıradaki: "+s.next_action}):null,
   s.note?h("details",{},h("summary",{textContent:"Eski oturum notu"}),h("p",{textContent:s.note})):null,
   savedHandoff(key,s,reload),
   s.analysis_session?.source_record_id?h("p",{class:"muted small",textContent:"Bağlı analiz oturumu: "+s.analysis_session.source_record_id}):null,
   s.analysis_session?analysisRetry(key,s,reload):s.cli_prepared===true?cliRetry(key,s,reload):null,
   blocked?h("p",{class:"muted small",textContent:"Güncel analizi onaylayana kadar development yeniden açılamaz."}):null,
   h("div",{class:"bar"},launchable?resume:null,handoff?.button,copy,close,s.url&&/^https?:\/\//i.test(s.url)?h("a",{href:s.url,target:"_blank",rel:"noopener noreferrer",textContent:"Oturumu aç"}):null),handoff?.panel,handoff?.notice,msg]));
 if(shellIsWorkspace()){
   // The exact session identity and recovery controls remain inspectable, while
   // the primary terminal operation and any warning stay in the main flow.
   const tech=h("details",{class:"v3-disclosure"},h("summary",{textContent:"Oturum kimliği ve kayıt işlemleri"}));
   const identity=Array.from(shell.querySelectorAll<HTMLElement>(":scope > .session-id, :scope > .meta"));
   for(const node of identity)tech.append(node);
   if(s.cwd){const cwdInfo=shell.querySelector(":scope > .session-path");if(cwdInfo)tech.append(cwdInfo);}
   const recordActions=h("div",{class:"bar"},copy,close);tech.append(recordActions);
   shell.insertBefore(tech,msg);
 }
 return shell;
}
type WorkEvent = { at: string; kind: string; text: string };
type AnalysisDraft = {problem:string;requirements:string;assumptions:string;acceptance_criteria:string;open_questions:string;decisions_risks:string};
type DevelopmentMode = "same_session"|"new_session";
type SameSessionBinding = {record_id:string;provider:"claude"|"copilot";external_id:string;cwd:string;canonical_cwd:string;repo?:string;branch?:string};
type SameSessionCandidate = {binding:SameSessionBinding;fingerprint:string};
type AnalysisApproval = {revision:number;reviewed_at:string;draft:AnalysisDraft;accepted_questions:boolean;question_reason:string;same_session?:SameSessionBinding};
type ContentApproval = {revision:number;reviewed_at:string;draft:AnalysisDraft;package_digest:string;accepted_questions:boolean;question_reason:string};
type AnalysisState = {revision:number;draft:AnalysisDraft;updated_at:string|null;approval:AnalysisApproval|null;same_session_approval?:AnalysisApproval|null;content_approvals?:ContentApproval[]};
type WorkState = { content_review_digest?:string|null;draft_digest?:string; package_binding_digest?:string;package_bindings_need_review?:boolean;work: { packages: WorkPackage[]; sessions: AgentSession[]; plan_updated_at: string | null; analysis?:AnalysisState }; plan: string; events: WorkEvent[]; development_ready?:boolean; development_error?:string|null;same_session_candidate?:SameSessionCandidate|null };
type AnalysisInfo = {analysis:AnalysisState;content_review_digest?:string|null;draft_digest?:string;ready:boolean;package_binding_digest?:string;package_bindings_need_review?:boolean;analysis_prompt:string;development_prompt:string|null;development_error?:string|null;development_mode?:DevelopmentMode|null;same_session_candidate?:SameSessionCandidate|null};
const ANALYSIS_FIELDS:[keyof AnalysisDraft,string,string][]=[
 ["problem","Amaç / problem","Neyi çözmemiz gerekiyor?"],
 ["requirements","Gereksinimler / iş kuralları","Kapsam, iş kuralları, kapsam dışı davranışlar"],
 ["acceptance_criteria","Kabul kriterleri","Doğrulanabilir beklenen sonuçlar ve senaryolar"],
 ["assumptions","Varsayımlar","Doğrulanması gereken varsayımlar"],
 ["open_questions","Açık sorular","Çözülemeyen ve karar gerektiren noktalar"],
 ["decisions_risks","Kararlar / riskler","Alınan kararlar, riskler ve bağımlılıklar"],
];
const emptyAnalysis=():AnalysisState=>({revision:0,draft:{problem:"",requirements:"",acceptance_criteria:"",assumptions:"",open_questions:"",decisions_risks:""},updated_at:null,approval:null});
function recordedAnalysisApproval(state:AnalysisState):AnalysisApproval|null{
 const legacy=state.approval,same=state.same_session_approval;
 if((legacy&&same)||legacy?.same_session||(same&&!same.same_session))return null;
 return legacy??same??null;
}
function analysisReady(state:AnalysisState):boolean {
 const a=recordedAnalysisApproval(state);
 return !!a&&a.revision===state.revision&&ANALYSIS_FIELDS.every(([k])=>a.draft[k]===state.draft[k])&&
   !!state.draft.problem.trim()&&!!state.draft.requirements.trim()&&!!state.draft.acceptance_criteria.trim()&&
   (!state.draft.open_questions.trim()||a.accepted_questions&&!!a.question_reason.trim());
}
function cliRetry(key:string,s:AgentSession,reload:()=>void):HTMLElement {
 const msg=h("p",{class:"small",role:"status"});
 const button=h("button",{type:"button",textContent:"İlk açılışı yeniden hazırla"});
 button.addEventListener("click",async()=>{if(!confirm("Yalnız ilk açılış başarısız olduysa, konuşma oluşmadıysa ve eski terminal kapalıysa kullan. Aynı UUID yeniden hazırlansın mı?"))return;
  button.disabled=true;try{await workspaceRequest({action:"session_retry",key,id:s.id,external_id:s.external_id,confirmed:true});reload();}
  catch(e){showError(msg,e);button.disabled=false;}});
 return h("div",{class:"bar"},button,msg);
}
function providerPicker(label:string,choice="claude"):HTMLSelectElement {
 const select=h("select",{ariaLabel:label},h("option",{value:"claude",textContent:"Claude CLI"}),h("option",{value:"copilot",textContent:"Copilot CLI"}));
 select.value=choice;return select;
}
function analysisRetry(key:string,s:AgentSession,reload:()=>void):HTMLElement|null {
 if(!s.analysis_session?.launched)return null;
 const msg=h("p",{class:"small",role:"status"});
 const button=h("button",{type:"button",textContent:"İlk açılışı yeniden hazırla"});
 button.addEventListener("click",async()=>{if(!confirm("İlk CLI açılışı başarısız olduysa, konuşma hiç oluşmadıysa ve önceki terminal kapalıysa aynı UUID ile tekrar hazırlamak istiyor musun?"))return;
  button.disabled=true;try{await workspaceRequest({action:"analysis_retry",key,id:s.id,external_id:s.external_id,confirmed:true});reload();}
  catch(e){showError(msg,e);button.disabled=false;}
 });
 return h("div",{class:"bar"},button,msg);
}
function analysisPrompt(key:string,stage:"analysis"|"development",provider="Claude",gate?:{generation:()=>number;allowed:()=>boolean}):HTMLElement {
 const preview=h("textarea",{rows:7,readOnly:true,ariaLabel:stage==="analysis"?provider+" analiz yönergesi":"Onaylı development yönergesi",hidden:true});
 const msg=h("p",{class:"small",role:"status"});
 const prepare=h("button",{type:"button",textContent:stage==="analysis"?"Analiz yönergesini göster":"Onaylı özeti göster"});
 const copy=h("button",{type:"button",textContent:"Yönergeyi kopyala",disabled:true});
 const valid=(token:number|undefined)=>!gate||(gate.allowed()&&gate.generation()===token&&prepare.isConnected);
 prepare.addEventListener("click",async()=>{const token=gate?.generation();if(!valid(token))return;prepare.disabled=true;try{
   const info=await workspaceRequest<AnalysisInfo>({action:"analysis_get",key});
   if(!valid(token))return;
   const text=stage==="analysis"?info.analysis_prompt:info.development_prompt;
   if(!text)throw new Error(info.development_error||"Güncel analiz onayı yok; önce revizyonu onaylayın.");
   preview.value=text;preview.hidden=false;copy.disabled=false;msg.textContent="Metni kontrol et, "+provider+" terminaline kendin yapıştır. Hangar otomatik göndermez.";
 }catch(e){preview.value="";preview.hidden=true;copy.disabled=true;showError(msg,e);}finally{prepare.disabled=false;}});
 copy.addEventListener("click",async()=>{const token=gate?.generation();if(!valid(token))return;
 if(stage==="development"){
  try{const fresh=await workspaceRequest<AnalysisInfo>({action:"analysis_get",key});
   if(!valid(token))return;
   if(!fresh.development_prompt||fresh.development_prompt!==preview.value){preview.hidden=true;preview.value="";copy.disabled=true;msg.textContent="Onaylı analiz değişti. Yönergeyi yeniden gösterip incele.";return;}
  }catch(e){showError(msg,e);return;}
 }
 if(!valid(token))return;
 try{if(!navigator.clipboard)throw new Error("Pano kullanılamıyor");await navigator.clipboard.writeText(preview.value);msg.textContent="Kopyalandı. "+provider+" terminaline yapıştırıp kendin gönder.";}
 catch{preview.focus();preview.select();msg.textContent="Metin seçildi, Ctrl+C ile kopyalayabilirsin.";}});
 return h("div",{class:"analysis-prompt"},h("div",{class:"bar"},prepare,copy),preview,msg);
}
// The native approval and analysis_get remain the authorities. The
// continuation button only previews/copies the approved instructions for the
// already bound analysis record; it never opens a process or sends input.
function sameBindingMatches(a:SameSessionBinding|undefined,b:SameSessionBinding|undefined):boolean {
 return !!a&&!!b&&a.record_id===b.record_id&&a.provider===b.provider&&a.external_id===b.external_id&&
   a.cwd===b.cwd&&a.canonical_cwd===b.canonical_cwd&&(a.repo??"")===(b.repo??"")&&(a.branch??"")===(b.branch??"");
}
function sameSessionPrompt(key:string,state:AnalysisState,record:AnalysisApproval,candidate:SameSessionCandidate,draftDigest:string,bindingDigest:string,blocked:()=>boolean) {
 const provider=candidate.binding.provider==="copilot"?"Copilot":"Claude";
 const start=h("button",{type:"button",class:"primary",textContent:"Aynı oturumda development’a devam et"});
 const copy=h("button",{type:"button",textContent:"Yönergeyi kopyala",disabled:true});
 const preview=h("textarea",{rows:7,readOnly:true,hidden:true,ariaLabel:"Onaylı development yönergesi"});
 const msg=h("p",{class:"small",role:"status"});
 let busy=false,generation=0;
 const clear=(message:string)=>{preview.hidden=true;preview.value="";copy.disabled=true;msg.textContent=message;};
 const refresh=()=>{
   const unavailable=blocked();
   start.disabled=busy||unavailable;
   copy.disabled=busy||unavailable||preview.hidden;
   if(unavailable){
     // Dirty→clean must not resurrect a request or preview previously invalidated.
     generation++;
     clear("Analiz veya hedef önizlemesi değişti. Güncel onayı yeniden doğrula.");
   }
 };
 const currentAction=(token:number)=>token===generation&&start.isConnected&&!blocked();
 const fresh=async(token:number)=>{
   if(!currentAction(token))throw new Error("Önce güncel analizi doğrula.");
   const info=await workspaceRequest<AnalysisInfo>({action:"analysis_get",key});
   if(!currentAction(token))throw new Error("Onaylı yönerge isteği geçersizleşti. Yeniden gösterip incele.");
   const current=recordedAnalysisApproval(info.analysis);
   if(info.ready!==true||info.development_mode!=="same_session"||info.package_bindings_need_review!==false||
     info.analysis.revision!==state.revision||info.draft_digest!==draftDigest||info.package_binding_digest!==bindingDigest||
     !analysisReady(info.analysis)||current?.revision!==record.revision||current.reviewed_at!==record.reviewed_at||
     current.accepted_questions!==record.accepted_questions||current.question_reason!==record.question_reason||
     !sameBindingMatches(current?.same_session,record.same_session)||
     info.same_session_candidate?.fingerprint!==candidate.fingerprint||
     !sameBindingMatches(info.same_session_candidate?.binding,candidate.binding)||!info.development_prompt)
      throw new Error(info.development_error||"Onaylı analiz veya aynı oturum hedefi değişti. Analizi yenile ve yeniden incele.");
   return info.development_prompt;
 };
 start.addEventListener("click",async()=>{
   if(busy||blocked())return;
   const token=generation;
   busy=true;clear("");refresh();
   try {
     const text=await fresh(token);
     if(!currentAction(token))return;
     preview.value=text;preview.hidden=false;
     msg.textContent="Onaylı yönerge hazır. "+provider+" analiz terminalindeki aynı konuşmaya kendin yapıştırıp gönder; yeni oturum açılmaz.";
   }catch(e){if(currentAction(token)){clear("");showError(msg,e);}}
   finally{busy=false;refresh();}
 });
 copy.addEventListener("click",async()=>{
   if(busy||blocked()||preview.hidden)return;
   const shown=preview.value,token=generation;
   busy=true;refresh();
   try {
     const text=await fresh(token);
     if(!currentAction(token))return;
     if(preview.hidden||preview.value!==shown||text!==shown){clear("Onaylı yönerge değişti; yeniden gösterip incele.");return;}
     // OS clipboard is manual and cannot be retracted once dispatched;
     // never start it from an invalidated or read-behind preview.
     try{
       if(!navigator.clipboard)throw new Error("Pano kullanılamıyor");
       await navigator.clipboard.writeText(shown);
       if(currentAction(token))msg.textContent="Kopyalandı. Özgün "+provider+" analiz terminaline kendin yapıştırıp gönder.";
     }catch{
       if(currentAction(token)&&!preview.hidden&&preview.value===shown){preview.focus();preview.select();msg.textContent="Metin seçildi, Ctrl+C ile kopyala.";}
     }
   }catch(e){if(currentAction(token)){clear("");showError(msg,e);}}
   finally{busy=false;refresh();}
 });
 return {element:h("div",{class:"analysis-prompt"},h("div",{class:"bar"},start,copy),preview,msg),refresh};
}
// A post-approval *preview*, never a target-authority mutation. Existing
// approval modes cannot be reassigned safely until the durable writer fence
// can prove the old target has no pending/live/unknown dispatch. A prepared
// session's launched=false is not that proof (launch may precede its write).
function postApprovalTargetPreview(mode:DevelopmentMode,sessions:AgentSession[],ready:boolean,showCurrent:(current:boolean)=>void=()=>{}):HTMLElement {
 const selected=h("select",{ariaLabel:"Development hedefi önizlemesi"},
   h("option",{value:"same_session",textContent:"Aynı analiz oturumu"+(mode==="same_session"?" · onaylı hedef":" · alternatif")}),
   h("option",{value:"new_session",textContent:"Ayrı development oturumu"+(mode==="new_session"?" · onaylı hedef":" · alternatif")}));
 selected.value=mode;
 const body=h("div",{class:"small",role:"status"});
 const render=()=>{
   const choice=selected.value as DevelopmentMode;
   const targets=sessions.filter(s=>s.analysis_session?.stage===(choice==="same_session"?"analysis":"development"));
   const target=targets.length===1?targets[0]:undefined;
   const alternative=choice!==mode;
   showCurrent(!alternative);
   const exact=target&&target.cwd&&(target.agent==="Claude"||target.agent==="Copilot")&&
     /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(target.external_id)&&
     sessions.filter(s=>s.id===target.id).length===1&&sessions.filter(s=>s.external_id.toLowerCase()===target.external_id.toLowerCase()).length===1;
   const status=alternative?"Alternatif önizleme · onaylı hedef değişmedi":ready?"Mevcut onaylı hedef":"Mevcut hedef · güncel doğrulama gerekli";
   body.replaceChildren(...compact([h("strong",{textContent:status}),
     h("p",{class:"muted small session-path",textContent:exact?target.agent+" · "+target.id+" · "+target.external_id+" · "+target.cwd:
       choice==="new_session"&&targets.length===0?"Ayrı development kaydı henüz yok; bu önizleme kayıt oluşturmaz.":"Özgün oturum kimliği/dizini doğrulanabilir kayıt olarak görünmüyor."}),
     alternative?h("p",{class:"muted small",textContent:"Hedef değişikliği şu an bloke: önceki oturumun bekleyen, çalışan veya belirsiz yazıcısı olmadığı doğrulanmalı ve yeni hedef ayrıca yerel olarak onaylanmalı. Hazırlanmış görünen kayıt da bunu kanıtlamaz. Mevcut onay ve tüm oturum kayıtları korunuyor."}):null,
     h("p",{class:"muted small",textContent:"Bu seçim yalnız önizlemedir; mevcut onay, terminal, yönerge ve kayıt değişmez. Kayıt, çalışan süreç veya geçmiş kanıtı değildir."})]));
 };
 selected.addEventListener("change",render);render();
 return h("div",{class:"analysis-review analysis-target-preview"},h("label",{},h("strong",{textContent:"Development hedefi · önizleme"}),selected),body);
}
const analysisViews=new Map<string,{step:number}>();
function analysisPanel(key:string,work:WorkState["work"],reload:(discardDraft?:boolean)=>void,bindingPending=false,verifiedReady?:boolean,developmentError?:string|null,candidate?:SameSessionCandidate|null,draftDigest?:string,bindingDigest?:string,invalidateReadiness:(message:string,hard?:boolean)=>void=()=>{},contentReviewDigest?:string|null):HTMLElement {
 const state=work.analysis??emptyAnalysis();
 const approved=analysisReady(state);
 const record=recordedAnalysisApproval(state);
 const approvalConflict=!!(state.approval||state.same_session_approval)&&!record;
 const same=record?.same_session;
 const ready=!approvalConflict&&approved&&!bindingPending&&(verifiedReady??!same);
 const source=work.sessions.find(s=>s.analysis_session?.stage==="analysis");
 const development=work.sessions.find(s=>s.analysis_session?.stage==="development");
 const content=state.content_approvals?.[(state.content_approvals?.length??0)-1];
 const deferredContent=!record&&!development&&!approvalConflict;
 const contentReady=deferredContent&&!!content&&!!contentReviewDigest&&/^[0-9a-f]{64}$/.test(contentReviewDigest)&&content.revision===state.revision&&content.package_digest===bindingDigest&&ANALYSIS_FIELDS.every(([k])=>content.draft[k]===state.draft[k]);
 const needsContent=deferredContent&&!contentReady;
 const sourceProvider=source?.agent==="Copilot"?"copilot":source?.agent==="Claude"?"claude":null;
 const sameEligible=!!candidate&&!!sourceProvider&&candidate.binding.provider===sourceProvider&&candidate.binding.record_id===source?.id&&candidate.binding.external_id===source?.external_id&&candidate.binding.cwd===source?.cwd&&!!candidate.binding.canonical_cwd&&(candidate.binding.repo??"")===(source?.repo??"")&&(candidate.binding.branch??"")===(source?.branch??"")&&!source?.ended_at&&!source?.package&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(candidate.binding.external_id)&&/^[0-9a-f]{64}$/.test(candidate.fingerprint);
 const msg=h("div",{class:"small",role:"status"});
 let draftDirty=()=>false;
 let continuationStale=false;
 let continuationBlocked=()=>false,refreshContinuation=()=>{},refreshDevelopmentHandoff=()=>{};
 const refreshActions=()=>{refreshContinuation();refreshDevelopmentHandoff();};
 const refresh=h("button",{type:"button",textContent:"Analizi yenile"});
 refresh.addEventListener("click",()=>{if(draftDirty()&&!confirm("Kaydedilmemiş analiz taslağı değişiklikleri var. Yenileyip bu değişiklikleri bırakmak istiyor musun?"))return;reload(true);});
 const section=h("section",{class:"analysis-workspace",ariaLabel:"Analiz ve development"},
  h("div",{class:"session-head"},h("h3",{textContent:"Analiz → Development"}),pill(ready?"Onaylı · r"+state.revision:approved?(bindingPending?"Onaylı analiz · paket bağı bekliyor":"Onaylı analiz · hedef doğrulanamadı"):contentReady?"İçerik onaylı · hedef bekliyor":source?"Analiz · r"+state.revision:"Analiz bekliyor"),refresh),
  h("p",{class:"muted small",textContent:"Ayrı Jira analiz işi gerekmiyor. Seçtiğin ajanla iş kurallarını ve kabul kriterlerini birlikte çıkar; sonuçları burada inceleyip onayla."}),
  h("div",{class:"analysis-steps"},h("span",{class:approved?"analysis-step done":"analysis-step active",textContent:"1  Analiz"}),h("span",{class:ready?"analysis-step active":"analysis-step",textContent:"2  Development"})));
 if(!source){
  const paths=[...new Set(work.sessions.flatMap(s=>s.cwd?[s.cwd]:[]))];
  const input=h("input",{type:"text",placeholder:"İsteğe bağlı: farklı yerel dizin (tam yol)",ariaLabel:"Analiz çalışma dizini",value:""});
  const suggestions=h("datalist",{id:"analysis-cwd-"+key},...paths.map(p=>h("option",{value:p})));
  input.setAttribute("list",suggestions.id);
  const provider=providerPicker("Analiz sağlayıcısı");
  const start=h("button",{type:"button",class:"primary",textContent:"Analizi başlat"});
  start.addEventListener("click",async()=>{start.disabled=true;try{const cwd=input.value.trim();await workspaceRequest({action:"analysis_start",key,provider:provider.value,...(cwd?{cwd}:{})});reload();}
    catch(e){showError(msg,e);start.disabled=false;}});
  section.append(h("div",{class:"bar analysis-start"},provider,start,h("span",{class:"muted small",textContent:"Varsayılan: ayarlardaki ortak proje kökü; yoksa kayıtlı dizin veya Jira iş klasörü."})),
    h("details",{},h("summary",{textContent:"Farklı çalışma dizini seç (isteğe bağlı)"}),input,suggestions));
 }else {
   const sourceLabel=source.agent+" analiz oturumu";
   const sourcePrompt=analysisPrompt(key,"analysis",source.agent),sourceCard=sessionCard(key,source,reload);
   if(shellIsWorkspace()&&approved&&!same) section.append(h("details",{class:"v3-disclosure"},h("summary",{textContent:"Önceki "+sourceLabel}),sourcePrompt,sourceCard));
   else section.append(h("h4",{textContent:sourceLabel}),sourcePrompt,sourceCard);
 }
 if(source||work.analysis){
  const fields=new Map<keyof AnalysisDraft,HTMLTextAreaElement>();
  const labels:HTMLElement[]=[];
  const view=analysisViews.get(key)??{step:0};
  analysisViews.set(key,view);
  const form=h("div",{class:"analysis-fields"});
  const steps=h("div",{class:"analysis-wizard-steps",ariaLabel:"Analiz adımları"});
  const stepInfo=h("span",{class:"muted small",ariaLive:"polite"});
  const saveStatus=h("span",{class:"analysis-save-status",role:"status",ariaLabel:"Analiz kayıt durumu"});
  let saving=false,remoteChanged=false;
  const copyLocal=h("button",{type:"button",textContent:"Yerel taslağı kopyala"});
  const localExport=h("textarea",{rows:8,readOnly:true,hidden:true,ariaLabel:"Kaydedilmemiş yerel taslak kopyası"});
  const conflictActions=h("div",{class:"analysis-conflict-actions",hidden:true},h("p",{class:"muted small",textContent:"Yenilemeden önce kendi düzenlemelerini kopyalayabilir, güncel taslakla karşılaştırabilirsin."}),copyLocal,localExport);
  const prev=h("button",{type:"button",textContent:"Önceki adım"});
  const next=h("button",{type:"button",class:"primary",textContent:"Sonraki adım"});
  const stepBtns:HTMLButtonElement[]=[];
  for(const [k,label,hint] of ANALYSIS_FIELDS){
    const input=h("textarea",{rows:10,placeholder:hint,ariaLabel:label,maxLength:12000});
    input.value=state.draft[k];fields.set(k,input);
    const row=h("label",{},h("span",{textContent:label+((["problem","requirements","acceptance_criteria"] as string[]).includes(k)?" *":"")}),h("small",{class:"muted analysis-field-hint",textContent:hint}),input);
    labels.push(row);form.append(row);
    const index=labels.length-1;
    const stepButton=h("button",{type:"button",class:"analysis-wizard-step",textContent:(index+1)+". "+label,ariaLabel:"Adım "+(index+1)+": "+label});
    stepButton.addEventListener("click",()=>{if(!saving){view.step=index;renderStep();}});
    steps.append(stepButton);stepBtns.push(stepButton);
  }
  const details=h("details",{class:"analysis-draft",open:!ready},
    h("summary",{},h("span",{textContent:"Analiz taslağı · r"+state.revision}),saveStatus),
    h("p",{class:"muted small",textContent:"Adımları tek tek incele. MCP ile kaydedilen taslak otomatik güncellenir; kendi kaydedilmemiş düzenlemelerin korunur."}),
    steps,stepInfo,form);
  const save=h("button",{type:"button",class:"analysis-save-button primary",textContent:"Analizi kaydet",disabled:true});
  const review=h("input",{type:"checkbox",ariaLabel:"Güncel analizi inceledim"});
  const accept=h("input",{type:"checkbox",ariaLabel:"Açık soruları kabul et"});
  const reason=h("textarea",{rows:2,maxLength:4000,ariaLabel:"Açık sorularla devam etme gerekçesi",placeholder:"Hangi riskle/varsayımla devam ediyoruz?"});
  if(contentReady&&content){accept.checked=content.accepted_questions;accept.disabled=true;reason.value=content.question_reason;reason.readOnly=true;}
  const questionReview=h("div",{class:"analysis-questions"},h("label",{class:"handoff-check"},accept,h("span",{textContent:"Açık sorularla devam etmeyi bilinçli kabul ediyorum."})),reason);
  const devProvider=providerPicker("Development sağlayıcısı",same?.provider??((development??source)?.agent.toLowerCase().includes("copilot")?"copilot":"claude"));
  const lockedMode:DevelopmentMode|null=same?"same_session":development?"new_session":null;
  devProvider.disabled=lockedMode!==null;
  const sameOption=h("option",{value:"same_session",textContent:"Aynı analiz oturumunda devam et"});
  const newOption=h("option",{value:"new_session",textContent:"Yeni development oturumu"});
  const devMode=h("select",{ariaLabel:"Development oturum seçimi"},sameOption,newOption);
  devMode.value=lockedMode??(sameEligible?"same_session":"new_session");
  devMode.disabled=lockedMode!==null;
  devProvider.hidden=needsContent;devMode.hidden=needsContent;
  const modeHint=h("p",{class:"muted small session-path",role:"status"});
  modeHint.hidden=needsContent;
  const syncDevMode=()=>{
    const canSame=sameEligible&&devProvider.value===sourceProvider;
    sameOption.disabled=!canSame&&!same;
    if(!lockedMode&&!canSame)devMode.value="new_session";
    modeHint.textContent=devMode.value==="same_session"?(candidate&&sameEligible?"Özgün analiz hedefi: "+candidate.binding.record_id+" · "+candidate.binding.external_id+" · "+candidate.binding.cwd+" · Kanonik: "+candidate.binding.canonical_cwd+". Yalnız onaylı metni mevcut terminale sen gönderirsin; yeni oturum açılmaz.":"Aynı analiz oturumu hedefi doğrulanamadı; Analizi yenile ile kontrol et.") :"Özgün analiz dizininde ayrı UUID hazırlanır; sağlayıcı farklıysa bu seçenek zorunludur.";
  };
  const approve=h("button",{type:"button",class:"primary",textContent:"Development’a geç",disabled:true});
  const hint=h("p",{class:"muted small",role:"status"});
  const draftValue=()=>Object.fromEntries([...fields].map(([k,f])=>[k,f.value])) as AnalysisDraft;
  const dirty=()=>ANALYSIS_FIELDS.some(([k])=>draftValue()[k]!==state.draft[k]);draftDirty=dirty;
  continuationBlocked=()=>saving||remoteChanged||dirty()||continuationStale;
  copyLocal.addEventListener("click",async()=>{
    const draft=draftValue();
    localExport.value=ANALYSIS_FIELDS.map(([key,label])=>label+":\n"+draft[key]).join("\n\n");
    localExport.hidden=false;
    try{if(!navigator.clipboard)throw new Error("Pano kullanılamıyor");await navigator.clipboard.writeText(localExport.value);msg.textContent="Yerel taslak kopyalandı. Güncel revizyonu yenileyip karşılaştırabilirsin.";}
    catch{localExport.focus();localExport.select();msg.textContent="Yerel taslak seçildi. Ctrl+C ile kopyalayıp saklayabilirsin.";}
  });
  function renderStep(){
    const draft=draftValue();
    labels.forEach((label,i)=>label.hidden=i!==view.step);
    stepBtns.forEach((b,i)=>{
      const [k,label]=ANALYSIS_FIELDS[i];const filled=!!draft[k].trim();
      b.textContent=(filled?"✓ ":"")+(i+1)+". "+label;
      b.classList.toggle("active",i===view.step);
      b.disabled=saving;
      if(i===view.step)b.setAttribute("aria-current","step");else b.removeAttribute("aria-current");
    });
    const filled=ANALYSIS_FIELDS.filter(([k])=>draft[k].trim()).length;
    stepInfo.textContent="Adım "+(view.step+1)+"/"+labels.length+" · "+filled+"/"+labels.length+" dolu";
    prev.disabled=saving||view.step===0;
    next.disabled=saving||view.step===labels.length-1;
    next.textContent=dirty()&&!remoteChanged?"Kaydet ve ilerle":"Sonraki adım";
  }
  prev.addEventListener("click",()=>{if(!saving&&view.step>0){view.step--;renderStep();}});
  const saveDraft=async(nextStep?:number)=>{
    if(saving||remoteChanged||!dirty())return;
    const submitted=draftValue();
    saving=true;update();
    try{
      const saved=await workspaceRequest<WorkState["work"]>({action:"analysis_save",key,expected_revision:state.revision,draft:submitted});
      if(!saved.analysis||saved.analysis.revision!==state.revision+1||ANALYSIS_FIELDS.some(([k])=>saved.analysis!.draft[k]!==submitted[k]))throw new Error("Kaydetme yanıtı doğrulanamadı; yerel taslağı saklayıp Analizi yenile ile kontrol et.");
      if(!section.isConnected)return;
      if(nextStep!==undefined)view.step=nextStep;
      // The acknowledged write is authoritative: show the new revision without
      // waiting for the additional workspace GET. A later GET failure cannot
      // leave controls locked or resurrect the previous approval.
      section.replaceWith(analysisPanel(key,saved,reload,bindingPending,undefined,undefined,candidate,undefined,undefined,invalidateReadiness));reload();
    }catch(e){if(section.isConnected)showError(msg,e);}
    finally{saving=false;if(section.isConnected)update();}
  };
  next.addEventListener("click",()=>{if(!saving&&view.step<labels.length-1){if(dirty()&&!remoteChanged)void saveDraft(view.step+1);else{view.step++;renderStep();}}});
  const update=()=>{
    const draft=draftValue(), changed=dirty(), hasQuestions=!!draft.open_questions.trim(), required=!!draft.problem.trim()&&!!draft.requirements.trim()&&!!draft.acceptance_criteria.trim();
    const wasBlocked=section.dataset.readinessBlocked==="true";
    section.dataset.dirty=String(changed);
    section.dataset.readinessBlocked=String(changed||saving||remoteChanged);
    if(wasBlocked||changed||saving||remoteChanged)invalidateReadiness("Analiz düzenleme durumu değişti; önceki gözlem kaldırıldı. Güncel kapsamı yeniden oku.");
    const persisted=state.revision>0;
    saveStatus.dataset.state=saving?"saving":remoteChanged?"conflict":changed?"dirty":persisted?"saved":"empty";
    saveStatus.textContent=saving?"Kaydediliyor…":remoteChanged?"Ajan güncelledi · yerel taslak kaydedilmedi":changed?"Kaydedilmemiş değişiklikler":persisted?"✓ Kaydedildi · r"+state.revision:"Henüz kaydedilmedi";
    save.textContent=saving?"Kaydediliyor…":!changed&&persisted?"Kaydedildi":"Analizi kaydet";
    save.dataset.state=saveStatus.dataset.state;
    save.classList.toggle("primary",changed&&!remoteChanged&&!saving);
    save.disabled=saving||remoteChanged||!changed;
    refresh.disabled=saving;
    for(const field of fields.values())field.readOnly=saving;
    conflictActions.hidden=!remoteChanged;
    if(!remoteChanged)localExport.hidden=true;
    questionReview.hidden=!hasQuestions;
    syncDevMode();
    approve.textContent=needsContent?"Analiz içeriğini onayla":devMode.value==="same_session"?"Aynı oturumda development’a geç":"Yeni development oturumu onayla";
    refreshActions();
    approve.disabled=!draftDigest||!bindingDigest||!(window as any).__TAURI__?.core?.invoke||approvalConflict||saving||remoteChanged||!source||changed||approved||!required||!review.checked||(!needsContent&&devMode.value==="same_session"&&!sameEligible)||(hasQuestions&&(!accept.checked||!reason.value.trim()));
    hint.textContent=!(window as any).__TAURI__?.core?.invoke?"Development onayı yalnız Hangar masaüstünün yerel onay penceresinde verilir.":approvalConflict?"Çelişkili analiz onay kayıtları; development bloke.":changed?"Onaylamadan önce değişiklikleri kaydet.":!required?"Amaç, gereksinimler ve kabul kriterleri gerekli.":approved?(bindingPending?"Analiz onayı korundu; paket bağlarını yeniden incele.":"Bu revizyon onaylandı."):needsContent?"Güncel analizi onayla; development hedefini sonraki adımda seçebilirsin.":contentReady?"Analiz içeriği onaylandı. Aynı veya ayrı development hedefini ayrıca inceleyip onayla.":"Development’a geçmeden önce güncel taslağı incele.";
    renderStep();
  };
  for(const field of fields.values())field.addEventListener("input",()=>{review.checked=false;if(!contentReady)accept.checked=false;update();});
  review.addEventListener("change",update);accept.addEventListener("change",update);reason.addEventListener("input",update);
  devProvider.addEventListener("change",()=>{if(!lockedMode)devMode.value=devProvider.value===sourceProvider&&sameEligible?"same_session":"new_session";review.checked=false;update();});
  devMode.addEventListener("change",()=>{review.checked=false;update();});
  save.addEventListener("click",()=>void saveDraft());
  approve.addEventListener("click",async()=>{approve.disabled=true;try{
    const invoke=(window as any).__TAURI__?.core?.invoke;
    if(!invoke||!draftDigest||!bindingDigest||!review.checked)throw new Error("Onay için güncel taslağı Hangar masaüstünde incele.");
    const questions=!!state.draft.open_questions.trim();
    const common={expected_revision:state.revision,expected_draft_digest:draftDigest,expected_package_digest:bindingDigest,accept_questions:questions&&accept.checked,question_reason:questions?reason.value:""};
    msg.textContent="Yerel onay penceresinde r"+state.revision+" taslak özetini doğrula: "+draftDigest;
    if(needsContent)await invoke("analysis_approve_content_native",{key,review:common});
    else {
     const exact={...common,expected_content_digest:contentReady?contentReviewDigest:null,expected_same_session:devMode.value==="same_session"&&candidate?candidate.fingerprint:null,provider:devProvider.value,mode:devMode.value};
     await invoke("analysis_approve_native",{key,review:exact});
    }
    reload();
  }catch(e){showError(msg,e);update();}});

  details.append(conflictActions,h("div",{class:"bar analysis-wizard-controls"},prev,next,h("span",{class:"analysis-action-spacer"}),save));section.append(details);
  if(record){section.append(h("div",{class:"analysis-review-summary"},h("strong",{textContent:(approved?"Onaylı analiz":"Önceki onay · geçersiz")+" · r"+record.revision}),h("p",{class:"muted small",textContent:record.reviewed_at}),
    record.accepted_questions?h("p",{textContent:"Açık soru kabul gerekçesi: "+record.question_reason}):null));}
  if(contentReady&&content)section.append(h("div",{class:"analysis-review-summary"},h("strong",{textContent:"Onaylı analiz içeriği · r"+content.revision}),h("p",{class:"muted small",textContent:"Development hedefi henüz seçilmedi. "+content.reviewed_at})));
  if(!approved) section.append(h("div",{class:"analysis-review"},h("label",{class:"handoff-check"},review,h("span",{textContent:"Bu kaydedilmiş revizyonu, iş kurallarını ve kabul kriterlerini inceledim."})),questionReview,hint,devProvider,devMode,modeHint,approve,
    h("p",{class:"muted small",textContent:needsContent?"Bu işlem yalnız analiz içeriğini onaylar. Hedef, terminal, development yönergesi veya Jira işlemi oluşturmaz.":"Bu işlem yalnız yerel onay ve seçilen development kaydını hazırlar; Jira geçişi, terminal başlatma veya otomatik gönderim yapmaz."})));
  update();
  // Local MCP saves can happen as the user chats. Never overwrite unsaved form input.
  const poll=async()=>{
    if(!section.isConnected)return;
    if(saving||section.closest("[hidden]")){window.setTimeout(()=>void poll(),4500);return;}
    try {
      const live=await workspaceRequest<AnalysisInfo>({action:"analysis_get",key});
      if(!section.isConnected)return;
      if(!saving&&(live.analysis.revision!==state.revision || (live.draft_digest??null)!==(draftDigest??null) || (live.content_review_digest??null)!==(contentReviewDigest??null) || (live.package_binding_digest??null)!==(bindingDigest??null) || live.ready!==ready || live.development_error!==developmentError && !!(live.development_error||developmentError) || JSON.stringify(recordedAnalysisApproval(live.analysis))!==JSON.stringify(record) || (!!(live.analysis.approval||live.analysis.same_session_approval)&&!recordedAnalysisApproval(live.analysis))!==approvalConflict || (live.same_session_candidate?.fingerprint??null)!==(candidate?.fingerprint??null) || (development&&!same&&(live.development_mode!=="new_session"||live.package_bindings_need_review!==bindingPending)) || (same&&(live.development_mode!=="same_session"||live.package_bindings_need_review!==bindingPending||((!!live.same_session_candidate||!!candidate)&&!sameBindingMatches(live.same_session_candidate?.binding,candidate?.binding)))))){
        // Invalidate immediately even on a clean form, before asynchronous
        // reload. A failed reload must not revive this old panel or request.
        continuationStale=true;refreshActions();
        if(draftDirty()){remoteChanged=true;msg.textContent="Ajan taslağı güncelledi. Kaydedilmemiş düzenlemelerin korunuyor; değerlendirmek için Analizi yenile.";update();}
        else {reload();return;}
      }
    }catch{if(development?.agent==="Copilot"){continuationStale=true;refreshDevelopmentHandoff();}}
    window.setTimeout(()=>void poll(),4500);
  };
  window.setTimeout(()=>void poll(),4500);
 }
 if(bindingPending)section.append(h("p",{class:"muted small",textContent:"Paket bağları eksik, belirsiz veya değişti. İş planı ve paketler bölümünde her development paketi için servis, benzersiz alt görev ve alt görev anahtarını içeren branch tamamlanıp onaylanmadan development açılamaz."}));

 if(same){
  const continuation=h("section",{class:"analysis-continuation"},
    h("h4",{textContent:"Aynı analiz oturumunda development"}),
    h("p",{class:"muted small session-path",textContent:"Onay hedefi: "+same.provider+" · "+same.record_id+" · "+same.external_id+" · "+same.cwd+" · "+same.canonical_cwd}),
    h("p",{class:"muted small",textContent:"Onaylı geliştirme yönergesini göster/kopyala, aynı açık analiz terminalinde devam et. Hangar terminal açmaz veya metni otomatik göndermez; oturumun açık olduğu ve sohbet geçmişi doğrulanmış sayılmaz."}));
  const currentActions=h("div",{});
  if(approved&&record)continuation.append(postApprovalTargetPreview("same_session",work.sessions,ready&&verifiedReady===true,current=>{currentActions.hidden=!current;refreshContinuation();}));
  continuation.append(currentActions);
  if(ready&&verifiedReady===true&&record&&candidate&&sameEligible&&sameBindingMatches(same,candidate.binding)&&draftDigest&&bindingDigest&&/^[0-9a-f]{64}$/.test(draftDigest)&&/^[0-9a-f]{64}$/.test(bindingDigest)){
   const action=sameSessionPrompt(key,state,record,candidate,draftDigest,bindingDigest,()=>continuationBlocked()||currentActions.hidden);
   refreshContinuation=action.refresh;currentActions.append(action.element);refreshContinuation();
  }else currentActions.append(h("p",{class:"muted small",textContent:developmentError||(bindingPending?"Paket bağlarını yeniden incele.":"Development yönergesi için güncel analiz ve özgün oturum hedefini doğrula.")+" Analiz kaydı korunur."}));
  // Keep this explicit continuation next to the original analysis session,
  // before the optionally collapsed analysis draft, not below all six fields.
  const draft=section.querySelector(".analysis-draft");
  section.insertBefore(continuation,draft);
 }else if(development){
  section.append(h("h4",{textContent:development.agent+" development oturumu"}));
  const currentActions=h("div",{});let previewGeneration=0;
  if(approved&&record)section.append(postApprovalTargetPreview("new_session",work.sessions,ready&&verifiedReady===true,current=>{if(currentActions.hidden===current)previewGeneration++;currentActions.hidden=!current;}));
  if(ready)currentActions.append(analysisPrompt(key,"development",development.agent,{generation:()=>previewGeneration,allowed:()=>!currentActions.hidden}));
  const expectedSource=development;
  const sourceMatches=(sessions:AgentSession[])=>{
    const matches=sessions.filter(s=>s.analysis_session?.stage==="development");
    if(matches.length!==1||sessions.filter(s=>s.id===expectedSource.id).length!==1)return false;
    const s=matches[0];return s.id===expectedSource.id&&s.agent===expectedSource.agent&&s.external_id===expectedSource.external_id&&s.cwd===expectedSource.cwd&&s.repo===expectedSource.repo&&s.branch===expectedSource.branch&&s.package===expectedSource.package&&s.ended_at===expectedSource.ended_at&&s.analysis_session?.source_record_id===expectedSource.analysis_session?.source_record_id;
  };
  const approvalMatches=(observed:AnalysisState)=>{
    const a=recordedAnalysisApproval(observed);
    return !!record&&!!a&&!a.same_session&&analysisReady(observed)&&observed.revision===state.revision&&a.revision===record.revision&&a.reviewed_at===record.reviewed_at&&a.accepted_questions===record.accepted_questions&&a.question_reason===record.question_reason&&ANALYSIS_FIELDS.every(([k])=>observed.draft[k]===state.draft[k]&&a.draft[k]===record.draft[k]);
  };
  const guard:DevelopmentHandoffGuard={blocked:()=>!ready||verifiedReady!==true||!record||!draftDigest||!bindingDigest||!(/^[0-9a-f]{64}$/.test(draftDigest)&&/^[0-9a-f]{64}$/.test(bindingDigest))||!sourceMatches(work.sessions)||development.agent!=="Copilot"||!development.cwd||!(/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(development.external_id))||continuationBlocked(),
    subscribe:refresh=>{refreshDevelopmentHandoff=refresh;},
    verify:async current=>{
      // Exact sequential local observations, NOT an atomic backend reservation.
      // Never dispatch from a stale/dirty or replaced UI generation.
      const info=await workspaceRequest<AnalysisInfo>({action:"analysis_get",key});
      if(!current()||info.ready!==true||info.development_mode!=="new_session"||info.package_bindings_need_review!==false||info.draft_digest!==draftDigest||info.package_binding_digest!==bindingDigest||!approvalMatches(info.analysis))throw new Error(info.development_error||"Güncel development onayı veya paket bağı değişti.");
      const observed=await api<WorkState>(`/work/${encodeURIComponent(key)}`);
      if(!current()||observed.development_ready!==true||observed.package_bindings_need_review!==false||observed.draft_digest!==draftDigest||observed.package_binding_digest!==bindingDigest||!observed.work.analysis||!approvalMatches(observed.work.analysis)||!sourceMatches(observed.work.sessions))throw new Error("Development onayı, paket bağı veya kaynak oturum değişti.");
    }};
  currentActions.append(sessionCard(key,development,reload,ready,guard));
  section.append(currentActions);
 }else if(approved&&record){
  section.append(postApprovalTargetPreview("new_session",work.sessions,false));
 }
 section.append(msg);return section;
}
// A work box is the lifetime of one issue tab; WeakMap avoids accumulating
// listeners when analysis/work are re-rendered independently.
const workReadinessInvalidators=new WeakMap<HTMLElement,ReadinessCard["invalidate"]>();
const workspacePackageRefreshGeneration=new WeakMap<HTMLElement,number>();
const PACKAGE_STATUSES: [string, string][] = [["todo", "Yapılacak"], ["doing", "Sürüyor"], ["done", "Bitti"], ["blocked", "Engelli"]];

/// Plan, work packages and agent sessions of a story (recorded with `ted work ...`).
async function drawWork(key: string, box: HTMLElement, analysisBox: HTMLElement, summary: HTMLElement, discardAnalysisDraft=false, refreshPackages?:(summary:WorkspacePackageSummary|null)=>void): Promise<void> {
  const reload=(discardDraft=false)=>drawWork(key,box,analysisBox,summary,discardDraft,refreshPackages);
  const generation=(workspacePackageRefreshGeneration.get(box)??0)+1;
  if(refreshPackages)workspacePackageRefreshGeneration.set(box,generation);
  const currentPackageRead=()=>!refreshPackages||workspacePackageRefreshGeneration.get(box)===generation;
  refreshPackages?.(null);
  const invalidateReadiness:ReadinessCard["invalidate"]=(message,hard=false)=>workReadinessInvalidators.get(box)?.(message,hard);
  invalidateReadiness("İş kaydı yenileniyor.",true);
  try {
    const state = await api<WorkState>(`/work/${encodeURIComponent(key)}`);
    const { work, plan, events, draft_digest:draftDigest, content_review_digest:contentReviewDigest, package_binding_digest:bindingDigest, package_bindings_need_review:bindingPending, development_ready, development_error, same_session_candidate } = state;
    if(!box.isConnected||!currentPackageRead())return;
    // A session refresh must not replace edits in the other visible section.
    if(discardAnalysisDraft||!analysisBox.querySelector("[data-dirty=true]")){
      analysisBox.replaceChildren(analysisPanel(key,work,discard=>void reload(discard),!!bindingPending,development_ready,development_error,same_session_candidate,draftDigest,bindingDigest,invalidateReadiness,contentReviewDigest));
    }
    const readiness=bindingPending?"Paket bağları inceleme bekliyor":work.analysis?analysisReady(work.analysis)?(development_ready===false?"Onaylı analiz · hedef doğrulanamadı":"Onaylı analiz"):"Analiz sürüyor":"Analiz bekliyor";
    const sessionCount=work.sessions.length;
    const latestSession=[...work.sessions].reverse().find(s=>!s.ended_at&&s.next_action?.trim());
    const resumeLatest=h("button",{type:"button",class:"primary",textContent:"Oturumları aç"});
    resumeLatest.addEventListener("click",()=>box.parentElement?.querySelector<HTMLButtonElement>('[role=tab][aria-controls="'+box.id+'"]')?.click());
    const renderV3PackageSummary=()=>{
      const blocked=work.packages.filter(p=>p.status==="blocked");
      const todo=work.packages.filter(p=>p.status==="todo").length;
      const doing=work.packages.filter(p=>p.status==="doing").length;
      const done=work.packages.filter(p=>p.status==="done").length;
      const unknown=work.packages.length-blocked.length-todo-doing-done;
      const counts=[todo?todo+" yapılacak":"",doing?doing+" sürüyor":"",done?done+" bitti":"",blocked.length?blocked.length+" paket engelli":"",unknown?unknown+" durumu bilinmiyor":""].filter(Boolean).join(" · ");
      const allBlocked=work.packages.length>0&&blocked.length===work.packages.length;
      const rows=work.packages.map(p=>h("div",{class:"v3-package-row",role:"group",tabIndex:-1,ariaLabel:"Paket "+p.id+" · "+p.title},
        h("strong",{textContent:p.title}),
        h("span",{class:"muted small",textContent:[p.repo,p.branch].filter(Boolean).join(" · ")||"Repo / branch kayıtlı değil"}),
        pill(PACKAGE_STATUSES.find(([status])=>status===p.status)?.[1]??"Bilinmiyor",p.status==="blocked"?"blocked":p.status==="done"?"done":""),
        p.note?h("p",{class:"v3-package-note "+(p.status==="blocked"?"warn":"muted small"),textContent:p.note}):null));
      const packages=h("details",{class:"v3-disclosure",open:summary.querySelector<HTMLDetailsElement>("details.v3-disclosure")?.open??false},h("summary",{textContent:`İş paketleri (${work.packages.length})`}),...rows);
      summary.replaceChildren(h("section",{class:"v3-work-checks",ariaLabel:"Yerel çalışma kaydı"},
        h("div",{class:"v3-check-row"},h("strong",{textContent:"Refinement"}),h("span",{class:bindingPending?"warn":"",textContent:readiness})),
        h("div",{class:"v3-check-row"},h("strong",{textContent:"İş paketleri"}),h("span",{textContent:`${work.packages.length} kayıt${counts?" · "+counts:""}`})),
        h("p",{class:"muted small",textContent:"Paket durumları yerel kayıt; development hazırlığı veya çalıştırma yetkisi değildir."}),
        h("div",{class:"v3-check-row"},h("strong",{textContent:"Oturumlar"}),h("span",{textContent:`${sessionCount} kayıt`}),sessionCount?resumeLatest:null),
        latestSession?h("p",{class:"v3-next-record",textContent:"Sonraki adım ("+latestSession.agent+" kaydı): "+latestSession.next_action}):null,
        development_error?h("p",{class:"warn",role:"status",textContent:development_error}):null,
        ...blocked.map(p=>h("p",{class:"warn",textContent:"Engelli paket: "+p.title+(p.note?" · "+p.note:"")}))),packages);
      refreshPackages?.({counts,allBlocked,needsInspection:unknown>0&&todo+doing===0,inspect:()=>{
        if(!packages.isConnected)return;
        packages.open=true;
        const index=work.packages.findIndex(p=>allBlocked?p.status==="blocked":!PACKAGE_STATUSES.some(([status])=>status===p.status));
        (rows[index]??packages.querySelector("summary"))?.focus();
      }});
      resumeLatest.classList.remove("primary");
    };
    if(shellIsWorkspace())renderV3PackageSummary();
    else summary.replaceChildren(
      latestSession?h("div",{class:"issue-next-action"},h("strong",{textContent:"Sıradaki adım"}),h("span",{textContent:latestSession.next_action??""}),h("span",{class:"muted small",textContent:"· "+latestSession.agent+" kaydı"})):h("div",{class:"issue-next-action muted"},h("strong",{textContent:"Sıradaki adım"}),h("span",{textContent:"Yerel kayıtta belirtilmedi."})),
      h("div",{class:"issue-summary-line"},pill(readiness),h("span",{textContent:`${work.packages.length} iş paketi · ${sessionCount} oturum kaydı`}),sessionCount?resumeLatest:null),
      ...(work.packages.length?[h("table",{class:"issue-package-table"},h("thead",{},h("tr",{},...["Paket / repo","Branch","Durum","PR"].map(textContent=>h("th",{textContent})))),h("tbody",{},...work.packages.map(p=>h("tr",{},
        h("td",{},h("b",{textContent:p.title}),h("div",{class:"muted small",textContent:p.repo||"Repo kayıtlı değil"})),
        h("td",{class:"mono",textContent:p.branch||"—"}),
        h("td",{},pill(PACKAGE_STATUSES.find(([status])=>status===p.status)?.[1]??p.status,p.status==="done"?"done":"")),
        h("td",{},p.pr_url&&/^https?:\/\//i.test(p.pr_url)?h("a",{href:p.pr_url,target:"_blank",rel:"noopener noreferrer",textContent:"PR"}):"—")))))]:[]));
    let pendingStatusWrites=0, statusWriteFailed=false;
    const msg = h("div");
    const note = h("input", { type: "text", placeholder: "Not ekle…", ariaLabel: "Not" });
    const addNote = h("button", { type: "button", textContent: "Ekle" });
    addNote.addEventListener("click", async () => {
      if (!note.value.trim()) return;
      addNote.disabled = true;
      try {
        await api(`/work/${encodeURIComponent(key)}/notes`, { method: "POST", body: JSON.stringify({ text: note.value }) });
        await reload();
      } catch (e) {
        showError(msg, e);
        addNote.disabled = false;
      }
    });
    const sid=h("input",{type:"text",placeholder:"Claude session UUID",ariaLabel:"Claude session UUID"});
    const cwd=h("input",{type:"text",placeholder:"Orijinal çalışma dizini (tam yol)",ariaLabel:"Orijinal çalışma dizini"});
    const attach=h("button",{type:"button",textContent:"Oturumu bağla",class:"primary"});
    attach.addEventListener("click",async()=>{attach.disabled=true;try{
      await workspaceRequest({action:"session_attach",key,external_id:sid.value.trim(),cwd:cwd.value.trim()});await reload();
    }catch(e){showError(msg,e);attach.disabled=false;}});
    const copilotId=h("input",{type:"text",placeholder:"Copilot session ID",ariaLabel:"Copilot session ID"});
    const copilotCwd=h("input",{type:"text",placeholder:"Orijinal çalışma dizini (tam yol)",ariaLabel:"Copilot çalışma dizini"});
    const copilotAttach=h("button",{type:"button",textContent:"Copilot oturumunu bağla"});
    copilotAttach.addEventListener("click",async()=>{copilotAttach.disabled=true;try{
      await workspaceRequest({action:"copilot_attach",key,external_id:copilotId.value.trim(),cwd:copilotCwd.value.trim()});await reload();
    }catch(e){showError(msg,e);copilotAttach.disabled=false;}});
    const sessionProvider=providerPicker("Yeni oturum sağlayıcısı");
    const newCwd=h("input",{type:"text",placeholder:"Farklı çalışma dizini (isteğe bağlı)",ariaLabel:"Yeni oturum çalışma dizini"});
    const prepareSession=h("button",{type:"button",textContent:"Yeni CLI oturumu hazırla"});
    prepareSession.addEventListener("click",async()=>{prepareSession.disabled=true;try{
      const cwd=newCwd.value.trim();await workspaceRequest({action:"session_prepare",key,provider:sessionProvider.value,...(cwd?{cwd}:{})});await reload();
    }catch(e){showError(msg,e);prepareSession.disabled=false;}});
    const sessions = h("section",{class:"session-section"},
      h("div",{class:"session-head"},h("h3",{textContent:"Claude ve Copilot oturumları"}),pill(String(work.sessions.filter(s=>!s.analysis_session).length)+" kayıt")),
      h("p",{class:"muted small",textContent:"Sohbet geçmişleri kendi sağlayıcılarında kalır. Hangar oturum bağlantılarını ve yalnız onayladığın aktarım metnini saklar."}),
      h("div",{class:"bar"},sessionProvider,prepareSession),
      h("details",{class:"session-attach"},h("summary",{textContent:"Farklı çalışma dizini (isteğe bağlı)"}),newCwd),
      ...[...work.sessions].reverse().filter(s=>!s.analysis_session).map(s=>sessionCard(key,s,()=>void reload())),
      h("details",{class:"session-attach"},h("summary",{textContent:"Mevcut Claude oturumu bağla / eski dizini tamamla"}),h("div",{class:"bar"},sid,cwd,attach)),
      h("details",{class:"session-attach"},h("summary",{textContent:"Mevcut Copilot oturumunu bağla / eski dizini tamamla"}),h("div",{class:"bar"},copilotId,copilotCwd,copilotAttach)));
    const readinessCard=workflowReadinessPanel(key,state,()=>!analysisBox.querySelector("[data-readiness-blocked=true], [data-dirty=true]")&&!box.querySelector("[data-readiness-dirty=true]"));
    const pistContext=pistContextCard(key,state,()=>!analysisBox.querySelector("[data-readiness-blocked=true], [data-dirty=true]")&&!box.querySelector("[data-readiness-dirty=true]"));
    if(work.packages.length)summary.append(pistContext.element);
    workReadinessInvalidators.set(box,(message,hard)=>{readinessCard.invalidate(message,hard);pistContext.invalidate();});
    const advanced = h("details", { class: "adv", open: shellIsWorkspace() ? true : work.sessions.length > 0 || events.length > 0 || work.packages.length > 0 || Boolean(plan) }, h("summary", { textContent: "Oturumlar, plan ve zaman çizelgesi" }),
      sessions,localSessionAuditPanel(key,work.sessions),
      h("h3", { textContent: "İş planı ve paketler" }),
      readinessCard.element,
      h("p", { class: "small" }, filesLink(`work/${key}`)),
      ...(bindingPending&&bindingDigest?[(()=>{
        const review=h("button",{type:"button",textContent:"Paket bağlarını onayla",disabled:!work.analysis||!analysisReady(work.analysis)});
        review.addEventListener("click",async()=>{
          const list=work.packages.map(p=>`${p.id} · ${!p.repo&&!p.branch&&!p.subtask?"Yalnız planlama (çalıştırılmaz)":`${p.subtask||"?"} · ${p.repo||"?"} · ${p.branch||"?"}`}`).join("\n");
          if(!confirm("Bu güncel paket bağlarını inceledim ve onaylıyorum:\n"+list))return;
          review.disabled=true;invalidateReadiness("Paket bağları yeniden onaylanıyor.",true);
          try{await workspaceRequest({action:"package_review",key,expected_binding:bindingDigest,confirm_binding:true});await reload();}
          catch(e){showError(msg,e);review.disabled=false;}
        });
        return h("div",{class:"bar"},h("span",{class:"muted small",textContent:"Analiz onayı korunur; yalnız güncel paket bağları yeniden incelenir."}),review);
      })()]:[]),
      ...(plan ? [h("details", {}, h("summary", { textContent: `Plan${work.plan_updated_at ? ` (${work.plan_updated_at.slice(0, 16).replace("T", " ")})` : ""}` }), h("pre", { class: "mono", textContent: plan }))] : []),
      ...(work.packages.length
        ? [
            h(
              "table",
              {},
              ...work.packages.map((p) => {
                const sel = h("select", { ariaLabel: "Durum" },
                  ...(shellIsWorkspace()&&!PACKAGE_STATUSES.some(([status])=>status===p.status)?[h("option",{value:"",textContent:"Bilinmiyor",selected:true,disabled:true})]:[]),
                  ...PACKAGE_STATUSES.map(([v, l]) => h("option", { value: v, textContent: l, selected: v === p.status })));
                sel.addEventListener("change", () => {
                  // The status write is asynchronous and existing UI does not reload.
                  // Prior branch-absence/readiness evidence must not survive it.
                  invalidateReadiness("Paket durumu değişti.",true);
                  const status=sel.value;
                  if(refreshPackages){pendingStatusWrites++;refreshPackages(null);sel.disabled=true;}
                  api(`/work/${encodeURIComponent(key)}/packages/${encodeURIComponent(p.id)}`, { method: "POST", body: JSON.stringify({ status }) }).then(()=>{
                    if(refreshPackages&&sel.isConnected&&currentPackageRead()){
                      p.status=status;sel.disabled=false;pendingStatusWrites--;
                      if(!pendingStatusWrites&&!statusWriteFailed)renderV3PackageSummary();
                    }
                  }).catch((e) => {showError(msg,e);if(refreshPackages&&sel.isConnected&&currentPackageRead()){
                    pendingStatusWrites--;statusWriteFailed=true;
                    sel.disabled=false;sel.value=p.status;summary.replaceChildren(h("p",{class:"warn",textContent:"Paket durum değişikliği doğrulanamadı; kaydı yenileyin."}));refreshPackages(null);
                  }});
                });
                const branch=h("input",{type:"text",value:p.branch,ariaLabel:`Paket ${p.id} branch`,placeholder:"Alt görev anahtarını içeren branch"});
                const unique=work.packages.filter(q=>q.repo.toLowerCase()===p.repo.toLowerCase()).length===1&&work.packages.filter(q=>q.subtask?.toLowerCase()===p.subtask?.toLowerCase()).length===1;
                const planningOnly=!p.repo&&!p.branch&&!p.subtask;
                const canBind=!!bindingDigest&&!!p.repo&&!!p.subtask&&unique&&p.subtask!==key;
                const bind=h("button",{type:"button",textContent:"Branch bağla",disabled:true});
                branch.disabled=!canBind;
                branch.addEventListener("input",()=>{bind.disabled=!canBind||!branch.value.trim()||branch.value.trim()===p.branch;branch.dataset.readinessDirty=String(branch.value!==p.branch);invalidateReadiness("Paket branch düzenleme durumu değişti; önceki gözlem kaldırıldı.");});
                bind.addEventListener("click",async()=>{
                  const next=branch.value.trim();
                  if(!confirm(`${p.id} · ${p.subtask} · ${p.repo}\n${p.branch||"(bağ yok)"} → ${next}\nBu yerel branch bağını değiştirmeyi onaylıyor musun? Development yeniden paket incelemesi gerektirecek.`))return;
                  bind.disabled=true;invalidateReadiness("Paket branch bağı değişiyor.",true);
                  try{await api(`/work/${encodeURIComponent(key)}/packages/${encodeURIComponent(p.id)}`,{method:"POST",body:JSON.stringify({branch:next,expected_binding:bindingDigest,expected_subtask:p.subtask,expected_repo:p.repo,confirm_binding:true})});await reload();}
                  catch(e){showError(msg,e);bind.disabled=false;}
                });
                return h(
                  "tr",
                  {},
                  h("td", { class: "key", textContent: p.id }),
                  h("td", {},h("b",{textContent:p.title}),h("p",{class:"muted small",textContent:[p.repo,p.subtask,p.branch].filter(Boolean).join(" · ")}),
                    h("details",{},h("summary",{textContent:"Branch bağı"}),h("div",{class:"bar"},branch,bind),!canBind?h("p",{class:"muted small",textContent:planningOnly?"Yalnız planlama · alt görev, branch veya development oturumu açılmaz.":"Bağ için güncel kayıt, benzersiz servis ve kayıtlı alt görev gerekir."}):null)),
                  h("td", {}, sel),
                  h("td", {}, p.pr_url ? h("a", { href: p.pr_url, target: "_blank", rel: "noreferrer", textContent: "PR" }) : null),
                );
              }),
            ),
          ]
        : []),
      h("section", { class: "work-timeline", ariaLabel: "Zaman çizelgesi" },
        h("h4", { textContent: "Zaman çizelgesi" }),
        h("div", { class: "bar work-timeline-note" }, note, addNote),
        events.length
          ? h("ol", { class: "work-timeline-list" }, ...[...events].reverse().map((e) =>
              h("li", { class: "work-timeline-row" },
                h("div", { class: "work-timeline-meta" },
                  h("time", { class: "work-timeline-time", dateTime: e.at, textContent: e.at.slice(0, 16).replace("T", " ") }),
                  h("span", { class: "work-timeline-kind", textContent: e.kind }),
                ),
                h("p", { class: "work-timeline-text", textContent: e.text }),
              )))
          : h("p", { class: "muted small", textContent: "Henüz kayıt yok." }),
      ),
    );
    box.replaceChildren(projectMemoryCard(key), advanced, msg);
  } catch (error) {
    if(!currentPackageRead())return;
    refreshPackages?.(null);
    showError(box,error);
    const existingAnalysis=analysisBox.querySelector(".analysis-workspace");
    if(existingAnalysis){
      // A failed refresh must preserve the last acknowledged worksheet or local draft.
      let warning=existingAnalysis.querySelector<HTMLElement>(".analysis-refresh-error");
      if(!warning){warning=h("p",{class:"small error analysis-refresh-error",role:"status"});existingAnalysis.append(warning);}
      warning.textContent="Analiz ekranı yenilenemedi; mevcut taslak korunuyor. Analizi yenile ile tekrar deneyin.";
    }else showError(analysisBox,error);
    summary.replaceChildren(h("p",{class:"muted",textContent:"Yerel çalışma kayıtları okunamadı."}));
  }
}

// ---------- Worklog ----------

let worklogDay = localDay();

// ----- Timer sessions (pomodoro / stopwatch) -----

type SessionKind = "pomodoro" | "stopwatch" | "manual";
type Session = { id: string; key: string; kind: SessionKind; started_at: string; duration_sec: number; applied: boolean };
type Clock = { start: number | null; acc: number; began: number | null };
type TimerState = { key: string; mode: "pomodoro" | "stopwatch"; minutes: number; clock: Clock };

const TIMER_KEY = "ted.timer";
const POMODORO_CHOICES = [15, 20, 25, 30, 45];
const WORK_START_HOUR = 8;
const WORK_END_HOUR = 17;

function loadTimer(): TimerState {
  const fresh: TimerState = { key: "", mode: "pomodoro", minutes: 25, clock: { start: null, acc: 0, began: null } };
  try {
    const saved = JSON.parse(localStorage.getItem(TIMER_KEY) ?? "null") as Partial<TimerState> | null;
    return saved ? { ...fresh, ...saved, clock: { ...fresh.clock, ...saved.clock } } : fresh;
  } catch {
    return fresh;
  }
}

let timer = loadTimer();
let timerMessage: { text: string; kind: string } | null = null;
let timerClock: HTMLElement | null = null;
let timerRedraw: (() => void) | null = null;
let sessionsRefresh: (() => void) | null = null;
let knownKeys: string[] = [];
let draftApi: { date: string; add: (key: string, minutes: number) => Promise<void> } | null = null;

const saveTimer = () => localStorage.setItem(TIMER_KEY, JSON.stringify(timer));
const elapsedSec = (c: Clock) => c.acc + (c.start === null ? 0 : Math.max(0, (Date.now() - c.start) / 1000));
const clockText = (sec: number) => {
  const whole = Math.max(0, Math.floor(sec));
  const pad = (n: number) => String(n).padStart(2, "0");
  return whole >= 3600 ? `${Math.floor(whole / 3600)}:${pad(Math.floor(whole / 60) % 60)}:${pad(whole % 60)}` : `${pad(Math.floor(whole / 60))}:${pad(whole % 60)}`;
};
const shownSec = () => (timer.mode === "pomodoro" ? timer.minutes * 60 - elapsedSec(timer.clock) : elapsedSec(timer.clock));
const timerIdle = () => timer.clock.start === null && timer.clock.acc === 0;

function resetClock(): void {
  timer.clock = { start: null, acc: 0, began: null };
  saveTimer();
}

async function recordTimer(sec: number): Promise<void> {
  const began = timer.clock.began ?? Date.now() - sec * 1000;
  const key = timer.key;
  const kind = timer.mode;
  const date = dayOf(new Date(began));
  resetClock();
  try {
    await api(`/sessions/${date}`, {
      method: "POST",
      body: JSON.stringify({ key, kind, started_at: new Date(began).toISOString(), duration_sec: Math.max(1, Math.round(sec)) }),
    });
    timerMessage = { text: `${key}: ${duration(Math.max(1, Math.round(sec / 60)))} kaydedildi.`, kind: "ok" };
  } catch (error) {
    timerMessage = { text: `Oturum kaydedilemedi: ${(error as Error).message}`, kind: "error" };
  }
  timerRedraw?.();
  sessionsRefresh?.();
}

// One ticker for the whole page: the timer keeps running while other tabs are open.
setInterval(() => {
  const c = timer.clock;
  if (c.start === null) return;
  if (timer.mode === "pomodoro" && elapsedSec(c) >= timer.minutes * 60) {
    c.acc = timer.minutes * 60;
    c.start = null;
    saveTimer();
    document.title = "✔ Hangar";
    void recordTimer(timer.minutes * 60);
    return;
  }
  if (timerClock && document.contains(timerClock)) timerClock.textContent = clockText(shownSec());
}, 1000);

function drawTimer(host: HTMLElement): void {
  const keyInput = h("input", { class: "key-input", placeholder: "PROJ-123", value: timer.key, size: 14 });
  keyInput.setAttribute("list", "wl-keys");
  keyInput.addEventListener("change", () => {
    timer.key = keyInput.value.trim().toUpperCase();
    saveTimer();
  });
  const keys = h("datalist", { id: "wl-keys" }, ...knownKeys.map((k) => h("option", { value: k, label: titled(k) })));
  const picked = h("div", { class: "muted small", textContent: summaries.get(timer.key) ?? "" });
  keyInput.addEventListener("input", () => {
    picked.textContent = summaries.get(keyInput.value.trim().toUpperCase()) ?? "";
  });

  const clock = h("div", { class: "clock", textContent: clockText(shownSec()) });
  timerClock = clock;
  const running = timer.clock.start !== null;
  const modeButton = (mode: TimerState["mode"], label: string) => {
    const b = h("button", { type: "button", class: `chip ${timer.mode === mode ? "on" : ""}`, textContent: label, disabled: !timerIdle() && timer.mode !== mode });
    b.addEventListener("click", () => {
      timer.mode = mode;
      saveTimer();
      drawTimer(host);
    });
    return b;
  };

  const start = h("button", { type: "button", class: "primary", textContent: running ? "Duraklat" : timerIdle() ? "Başlat" : "Devam" });
  start.addEventListener("click", () => {
    const c = timer.clock;
    if (running) {
      c.acc = elapsedSec(c);
      c.start = null;
    } else {
      timer.key = keyInput.value.trim().toUpperCase();
      if (!/^[A-Z][A-Z0-9]*-\d+$/.test(timer.key)) {
        timerMessage = { text: "Önce geçerli bir Jira anahtarı girin.", kind: "error" };
        drawTimer(host);
        return;
      }
      c.start = Date.now();
      c.began ??= c.start;
      timerMessage = null;
      document.title = "Hangar";
    }
    saveTimer();
    drawTimer(host);
  });
  const record = h("button", { type: "button", textContent: "Bitir ve kaydet", disabled: elapsedSec(timer.clock) < 1 });
  record.addEventListener("click", () => {
    const sec = elapsedSec(timer.clock);
    timer.clock.acc = sec;
    timer.clock.start = null;
    void recordTimer(sec);
  });
  const reset = h("button", { type: "button", textContent: "Sıfırla", disabled: timerIdle() });
  reset.addEventListener("click", () => {
    resetClock();
    drawTimer(host);
  });

  const durations = timer.mode === "pomodoro"
    ? h(
        "div",
        { class: "bar" },
        ...POMODORO_CHOICES.map((m) => {
          const b = h("button", { type: "button", class: `chip ${timer.minutes === m ? "on" : ""}`, textContent: `${m}dk`, disabled: !timerIdle() });
          b.addEventListener("click", () => {
            timer.minutes = m;
            saveTimer();
            drawTimer(host);
          });
          return b;
        }),
      )
    : null;

  host.replaceChildren(
    h("h3", { textContent: "Zamanlayıcı" }),
    h("div", { class: "bar" }, keyInput, keys),
    picked,
    h("div", { class: "bar" }, modeButton("pomodoro", "Pomodoro"), modeButton("stopwatch", "Kronometre")),
    clock,
    ...compact([durations]),
    h("div", { class: "bar" }, start, record, reset),
    ...compact([timerMessage ? h("p", { class: timerMessage.kind, textContent: timerMessage.text }) : null]),
  );
}

function css<T extends HTMLElement>(el: T, text: string): T {
  el.style.cssText = text;
  return el;
}

type Logged = { key: string; summary: string; start_minute: number | null; minutes: number; comment: string };

const summaries = new Map<string, string>();
const titled = (key: string) => (summaries.get(key) ? `${key} · ${summaries.get(key)}` : key);

function drawTimeline(host: HTMLElement, sessions: Session[], logged: Logged[]): void {
  const spans = sessions.map((s) => {
    const from = new Date(s.started_at);
    const startMin = from.getHours() * 60 + from.getMinutes();
    return { s, startMin, endMin: Math.min(1440, startMin + Math.max(s.duration_sec / 60, 4)) };
  });
  const jira = logged.flatMap((l) => (l.start_minute === null ? [] : [{ l, startMin: l.start_minute, endMin: Math.min(1440, l.start_minute + Math.max(l.minutes, 4)) }]));
  const all = [...spans, ...jira];
  const lo = Math.floor(Math.min(WORK_START_HOUR * 60, ...all.map((x) => x.startMin)) / 60) * 60;
  const hi = Math.ceil(Math.max(WORK_END_HOUR * 60, ...all.map((x) => x.endMin)) / 60) * 60;
  const pct = (min: number) => `${((min - lo) / (hi - lo)) * 100}%`;
  const width = (from: number, to: number) => `${(((to - from) / (hi - lo)) * 100).toFixed(2)}%`;
  const track = h("div", { class: "track" });
  for (let m = lo; m <= hi; m += 60) {
    track.append(css(h("span", { class: "tick", textContent: String(m / 60).padStart(2, "0") }), `left:${pct(m)}`));
  }
  const jiraLane = h("div", { class: "lane" });
  for (const { l, startMin, endMin } of jira) {
    jiraLane.append(
      css(
        h("div", { class: "blk jira", title: `${l.key}${l.summary ? ` · ${l.summary}` : ""} · ${duration(l.minutes)}${l.comment ? `\n${l.comment}` : ""}` }),
        `left:${pct(startMin)};width:${width(startMin, endMin)}`,
      ),
    );
  }
  const lane = h("div", { class: "lane" });
  for (const { s, startMin, endMin } of spans) {
    lane.append(
      css(
        h("div", {
          class: `blk ${s.kind}${s.applied ? " applied" : ""}`,
          title: `${titled(s.key)} · ${new Date(s.started_at).toTimeString().slice(0, 5)} · ${duration(Math.round(s.duration_sec / 60))}`,
        }),
        `left:${pct(startMin)};width:${width(startMin, endMin)}`,
      ),
    );
  }
  const total = sessions.reduce((n, s) => n + s.duration_sec, 0);
  host.replaceChildren(
    h("h3", { textContent: "Gün çizelgesi" }),
    h("div", { class: "muted small", textContent: "Jira'da girilmiş" }),
    jiraLane,
    h("div", { class: "muted small", textContent: "Zamanlayıcı" }),
    lane,
    track,
    h("p", { class: "muted small", textContent: sessions.length === 0 ? "Bu gün kayıtlı oturum yok." : `${sessions.length} oturum · ${duration(Math.round(total / 60))}` }),
  );
}

function drawLogged(host: HTMLElement, logged: Logged[] | null, error: string | null): void {
  const total = (logged ?? []).reduce((n, l) => n + l.minutes, 0);
  host.replaceChildren(
    h("h3", { textContent: logged ? `Jira'da girilmiş · ${duration(total)}` : "Jira'da girilmiş" }),
    ...(error ? [h("p", { class: "warn small", textContent: error })] : []),
    ...(logged && logged.length === 0 && !error ? [h("p", { class: "muted small", textContent: "Bu gün için kayıt yok." })] : []),
    ...(logged ?? []).map((l) =>
      h(
        "div",
        { class: "srow" },
        h("span", { class: "key", textContent: l.key }),
        h("span", { class: "grow small", textContent: l.summary || summaries.get(l.key) || l.comment }),
        h("span", { class: "muted small nowrap", textContent: `${l.start_minute === null ? "" : `${String(Math.floor(l.start_minute / 60)).padStart(2, "0")}:${String(l.start_minute % 60).padStart(2, "0")} · `}${duration(l.minutes)}` }),
      ),
    ),
  );
}

function drawSessions(host: HTMLElement, sessions: Session[], reload: () => void): void {
  const message = h("p", { class: "small" });
  const rows = sessions.map((s) => {
    const from = new Date(s.started_at);
    const to = new Date(from.getTime() + s.duration_sec * 1000);
    const hhmm = (d: Date) => d.toTimeString().slice(0, 5);
    const add = h("button", { type: "button", class: "small-btn", textContent: s.applied ? "Eklendi" : "Taslağa ekle", disabled: s.applied });
    add.addEventListener("click", async () => {
      if (!draftApi || draftApi.date !== worklogDay) {
        message.className = "error small";
        message.textContent = "Önce bu gün için taslak hazırlayın.";
        return;
      }
      add.disabled = true;
      try {
        await draftApi.add(s.key, Math.max(1, Math.round(s.duration_sec / 60)));
        await api(`/sessions/${worklogDay}/${s.id}/apply`, { method: "POST" });
        reload();
      } catch (error) {
        message.className = "error small";
        message.textContent = String((error as Error).message);
        add.disabled = false;
      }
    });
    const del = h("button", { type: "button", class: "ghost", textContent: "×", title: "Oturumu sil" });
    del.addEventListener("click", async () => {
      del.disabled = true;
      try {
        await api(`/sessions/${worklogDay}/${s.id}`, { method: "DELETE" });
        reload();
      } catch (error) {
        message.className = "error small";
        message.textContent = String((error as Error).message);
        del.disabled = false;
      }
    });
    return h(
      "div",
      { class: "srow" },
      h("span", { class: `dot ${s.kind}` }),
      h("span", { class: "key", textContent: s.key, title: titled(s.key) }),
      h("span", { class: "muted small", textContent: `${summaries.get(s.key) ? `${summaries.get(s.key)} · ` : ""}${hhmm(from)}–${hhmm(to)} · ${duration(Math.max(1, Math.round(s.duration_sec / 60)))}` }),
      add,
      del,
    );
  });
  host.replaceChildren(h("h3", { textContent: "Oturumlar" }), ...(rows.length ? rows : [h("p", { class: "muted small", textContent: "Henüz oturum yok." })]), message);
}

async function renderWorklog(): Promise<void> {
  if(activeScreen!=='worklog')return;
  const target=view;
  draftApi = null;
  const goto = (date: string) => {
    worklogDay = date || localDay();
    void renderWorklog();
  };
  const shift = (days: number) => {
    const d = new Date(`${worklogDay}T12:00:00`);
    d.setDate(d.getDate() + days);
    goto(dayOf(d));
  };
  const day = h("input", { type: "date", value: worklogDay });
  day.addEventListener("change", () => goto(day.value));
  const prev = h("button", { type: "button", textContent: "‹", title: "Önceki gün" });
  prev.addEventListener("click", () => shift(-1));
  const next = h("button", { type: "button", textContent: "›", title: "Sonraki gün" });
  next.addEventListener("click", () => shift(1));
  const today = h("button", { type: "button", textContent: "Bugün", disabled: worklogDay === localDay() });
  today.addEventListener("click", () => goto(localDay()));

  const body = h("div", { class: "wl-main" }, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  const timerHost = h("section", { class: "card" });
  const timelineHost = h("section", { class: "card" });
  const loggedHost = h("section", { class: "card" });
  const sessionsHost = h("section", { class: "card" });
  const settings = await api<Settings>("/settings").catch(() => null);
  const toggles: HTMLElement[] = [];
  if (settings) {
    const toggle = (name: keyof Settings, label: string) => {
      const box = h("input", { type: "checkbox", checked: Boolean(settings[name]) });
      box.addEventListener("change", async () => {
        box.disabled = true;
        try {
          Object.assign(settings, await api<Settings>("/settings", { method: "PUT", body: JSON.stringify({ ...settings, [name]: box.checked }) }));
          void refreshStatus();
        } catch (error) {
          box.checked = Boolean(settings[name]);
          showError(body, error);
        }
        box.disabled = false;
      });
      toggles.push(h("label", { class: "toggle" }, box, ` ${label}`));
    };
    toggle("auto_send", `${statusCache?.run_at ?? ""}'da otomatik gönder`);
    toggle("notify", "Bildirim göster");
  }
  target.replaceChildren(
    h("div", { class: "bar" }, prev, day, next, today, h("span", { class: "grow" }), ...toggles),
    h("div", { class: "wl" }, h("aside", { class: "wl-side" }, timerHost, timelineHost, loggedHost, sessionsHost), body),
  );

  let logged: Logged[] = [];
  let sessions: Session[] = [];
  const redrawDay = () => {
    drawTimeline(timelineHost, sessions, logged);
    drawSessions(sessionsHost, sessions, () => void reload());
  };
  const reload = async () => {
    try {
      sessions = (await api<{ sessions: Session[] }>(`/sessions/${worklogDay}`)).sessions;
      redrawDay();
    } catch (error) {
      showError(sessionsHost, error);
    }
  };
  drawLogged(loggedHost, null, null);
  void api<{ logged: Logged[] }>(`/worklog/${worklogDay}/logged`)
    .then((data) => {
      logged = data.logged;
      for (const l of logged) if (l.summary) summaries.set(l.key, l.summary);
      drawLogged(loggedHost, logged, null);
      redrawDay();
    })
    .catch((error) => drawLogged(loggedHost, [], `Jira kayıtları okunamadı: ${friendlyError((error as Error).message)}`));
  timerRedraw = () => drawTimer(timerHost);
  sessionsRefresh = () => void reload();
  drawTimer(timerHost);
  void reload();
  if (knownKeys.length === 0) {
    void api<{ tasks: MainTask[] }>("/issues")
      .then(({ tasks }) => {
        for (const t of tasks) {
          summaries.set(t.key, t.summary);
          for (const c of t.children) summaries.set(c.key, c.summary);
        }
        knownKeys = [...summaries.keys()];
        redrawDay();
        if (document.contains(timerHost) && timerIdle()) drawTimer(timerHost);
      })
      .catch(() => undefined);
  }
  await loadDraft(body);
}

async function loadDraft(body: HTMLElement): Promise<void> {
  try {
    drawDraft(body, await api<Draft>(`/worklog/${worklogDay}`));
  } catch (error) {
    if (error instanceof ApiError && error.status === 404) {
      draftApi = null;
      const prepare = h("button", { type: "button", class: "primary", textContent: "Taslak hazırla" });
      prepare.addEventListener("click", () => void prepareDraft(body, prepare));
      body.replaceChildren(h("p", { class: "muted", textContent: "Bu gün için taslak yok." }), prepare);
    } else {
      showError(body, error);
    }
  }
}

async function prepareDraft(body: HTMLElement, button: HTMLButtonElement): Promise<void> {
  button.disabled = true;
  button.textContent = "Hazırlanıyor…";
  try {
    drawDraft(body, await api<Draft>(`/worklog/${worklogDay}/prepare`, { method: "POST" }));
    void refreshStatus();
  } catch (error) {
    showError(body, error);
  }
}

function confirmWorklogPreview(detail: string, observeOnly=false): Promise<boolean> {
  return new Promise(resolve => {
    const dialog = h("dialog", {class: "worklog-preview-dialog", ariaLabel: "Kesin worklog önizlemesi"});
    const cancel = h("button", {type: "button", textContent: "İptal"});
    const apply = h("button", {type: "button", class: "primary", textContent: observeOnly ? "Sadece mevcut kaydı doğrula" : "Bu kayıtları onayla ve gönder"});
    cancel.addEventListener("click", () => dialog.close("cancel"));
    apply.addEventListener("click", () => dialog.close("confirmed"));
    dialog.addEventListener("close", () => { const ok = dialog.returnValue === "confirmed"; dialog.remove(); resolve(ok); }, {once: true});
    dialog.append(h("h3", {textContent: "Kesin worklog önizlemesi"}), h("pre", {textContent: detail}), h("div", {class: "bar"}, cancel, apply));
    document.body.append(dialog);
    dialog.showModal();
    cancel.focus();
  });
}

// A fresh observation is deliberately separate from save/send, including
// the old observe-only blocked-send action. It never changes row or draft.
function worklogProofControl(draft: Draft, entry: Entry, onRecorded:()=>void): HTMLElement | null {
  const backend = entry.receipt?.payload?.backend;
  if (!(backend === "jira" || backend === "tempo") ||
      !((entry.status === "uncertain" && entry.receipt?.outcome === "attempted") ||
        (entry.status === "blocked" && entry.receipt?.outcome === "blocked"))) return null;
  const box = h("div", {class: "worklog-proof"});
  const result = h("div", {class: "muted", role: "status"});
  if(entry.receipt?.local_observation){
    box.append(h("p",{class:"muted",textContent:`Önceki yerel kanıt kaydı (ID ${entry.receipt.local_observation.receipt_id}). Günün gönderim engeli korunuyor; güncel uzak kanıt veya gönderim izni değil.`}));
    return box;
  }
  const id = h("input", {type:"text", size:10, maxLength:20, inputMode:"numeric",
    ariaLabel:"Jira worklog ID", placeholder:"Worklog ID", value:entry.receipt?.id ?? ""});
  const check = h("button", {type:"button", textContent:"Kaydı doğrula (salt okuma)"});
  const record=h("button",{type:"button",textContent:"Yerel kanıtı kaydet (native onay)",hidden:true});
  let observed: {request:{date:string;issue:string;revision:string;jira_id?:string}; id:string}|null=null;
  id.addEventListener("input",()=>{observed=null;record.hidden=true;});
  record.addEventListener("click",async()=>{
    const invoke=(window as any).__TAURI__?.core?.invoke;
    if(!invoke||!observed)return;
    const exact=observed;record.disabled=true;check.disabled=true;id.disabled=true;
    try{await invoke("worklog_record_evidence_native",{request:exact.request,expectedId:exact.id});
      result.textContent="Yerel kanıt kaydedildi. Günün gönderim engeli korunuyor; yeniden gönderme yok.";
      observed=null;record.hidden=true;
      check.hidden=true;id.hidden=true;
      if(entry.receipt)entry.receipt.local_observation={receipt_id:exact.id,reviewed_at:""};onRecorded();
    }catch{result.textContent="Yerel kanıt kaydı sonucu doğrulanamadı. Günün gönderim engeli korunuyor; kaydı yenileyin.";observed=null;record.hidden=true;}
    finally{record.disabled=false;check.disabled=false;id.disabled=false;}
  });
  check.addEventListener("click", async () => {
    observed=null;record.hidden=true;
    const jiraId=id.value.trim();
    if (backend==="jira" && !/^[1-9][0-9]{0,19}$/.test(jiraId)) {
      result.textContent="Jira'daki pozitif worklog ID girin.";
      return;
    }
    check.disabled=true; id.disabled=true; result.textContent="Kanıt okunuyor…";
    try {
      const request = {date:draft.date,issue:entry.key,revision:draft.revision,
        ...(backend==="jira" ? {jira_id:jiraId} : {})};
      const view=await api<{date:string;issue:string;backend:string;revision:string;outcome:string;
        receipt_id?:string | null;apply_available:boolean;retry_allowed:boolean;full_day_blocked:boolean;status:string;diagnosis:string;
        review_plan?:{action:string;unchanged_status:string;native_confirmation_required:boolean;
          local_write_available:boolean;remote_write_available:boolean;day_unlock_available:boolean} | null}>(`/worklog/${draft.date}/reconcile/preview`,
          {method:"POST",body:JSON.stringify(request)});
      if (view.date!==draft.date || view.issue!==entry.key || view.revision!==draft.revision ||
          view.backend!==backend || view.status!==entry.status || view.full_day_blocked!==true ||
          view.apply_available!==false || view.retry_allowed!==false)
        throw new Error("Kanıt sonucu eşleşmedi");
      if (view.outcome==="positive" && typeof view.receipt_id==="string" && /^[1-9][0-9]{0,19}$/.test(view.receipt_id) &&
          (backend==="tempo" || view.receipt_id===jiraId)) {
        const plan=view.review_plan;
        const pendingReview=entry.status==="uncertain" && view.diagnosis==="exact_positive_observation" &&
          plan?.action==="record_positive_observation_only" && plan.unchanged_status==="uncertain" &&
          plan.native_confirmation_required===true && plan.local_write_available===false &&
          plan.remote_write_available===false && plan.day_unlock_available===false;
        const blockedReview=entry.status==="blocked" && view.diagnosis==="exact_positive_preflight_blocked" && plan===null;
        if (!pendingReview && !blockedReview) throw new Error("İnceleme önerisi eşleşmedi");
        // The separate native confirmation (desktop only) records the observation locally.
        if (pendingReview && (window as any).__TAURI__?.core?.invoke) { observed = { request, id: view.receipt_id }; record.hidden = false; }
        result.replaceChildren(h("div", {textContent:`Uzak kayıt doğrulandı (ID ${view.receipt_id}). Yerel durum değişmedi; yeniden gönderme izni yok.`}),
          h("div", {textContent:pendingReview
            ? "İnceleme önerisi: yalnızca gözlemi kaydetme. Ayrı yerel native onay gerekli (masaüstü); uzak yazma ve günün kilidini açma yok. Günün gönderim engeli sürüyor."
            : "Ön kontrol engeli devam ediyor; mevcut kayıt ayrı incelenmeli."}));
      } else if (view.outcome==="unknown" && view.receipt_id===null && view.review_plan===null) {
        const description=view.diagnosis==="remote_facts_unverified" ? "Mevcut uzak kayıt kesin doğrulanamadı."
          : view.diagnosis==="proof_unavailable" ? "Kanıt okuması tamamlanamadı veya uyumlu değil."
          : view.diagnosis==="proof_binding_mismatch" ? "Kanıt mevcut kayıtla eşleşmedi." : null;
        if (!description) throw new Error("Kanıt tanısı eşleşmedi");
        result.textContent=`${description} Durum değişmedi; yeniden göndermeyin.`;
      } else throw new Error("Kanıt sonucu eşleşmedi");
    } catch {
      result.textContent="Kanıt doğrulanamadı; gerekirse kaydı yenileyin. Yerel durum değişmedi.";
    } finally { check.disabled=false; id.disabled=false; }
  });
  if (backend==="jira") box.append(id);
  box.append(check,result,record);
  return box;
}

function drawDraft(body: HTMLElement, draft: Draft): void {
  const rows: { entry: Entry; minutes: HTMLInputElement; comment: HTMLInputElement; removed: boolean }[] = [];
  const total = h("span", { class: "total" });
  const message = h("p");
  const tbody = h("tbody");

  const updateTotal = () => {
    const sum = rows.filter((r) => !r.removed).reduce((n, r) => n + (Number(r.minutes.value) || 0), 0);
    const logged = sum + draft.already_logged_minutes;
    total.textContent = `Toplam ${duration(logged)} / hedef ${duration(draft.target_minutes)}`;
    total.className = `total ${logged === draft.target_minutes ? "" : "warn"}`;
  };

  const addRow = (entry: Entry) => {
    const locked = entry.status !== "draft";
    const minutes = h("input", { class: "min", type: "number", min: "0", step: "15", value: String(entry.minutes), disabled: locked });
    const comment = h("input", { class: "comment", value: entry.comment, disabled: locked, maxLength: 4000 });
    const record = { entry, minutes, comment, removed: false };
    rows.push(record);
    const remove = h("button", { type: "button", textContent: "Sil", disabled: locked });
    const tr = h(
      "tr",
      {},
      h("td", { class: "key", textContent: entry.key }),
      h(
        "td",
        {},
        entry.meeting ? pill("toplantı", "meeting") : null,
        h("span", { textContent: ` ${entry.summary}` }),
        h("div", {
          class: "muted",
          textContent: [entry.issue_type, entry.parent ? `${entry.parent} ${entry.parent_summary ?? ""}`.trim() : "", entry.commits ? `${entry.commits} commit` : ""]
            .filter(Boolean)
            .join(" · "),
        }),
      ),
      h("td", {}, minutes),
      h("td", {}, comment, entry.error ? h("div", { class: "error", textContent: entry.error }) : null, entry.note ? h("div", { class: "muted", textContent: entry.note }) : null),
      h("td", {}, pill(entry.status === "sent" ? "gönderildi" : entry.status === "failed" ? "hata" : entry.status === "uncertain" ? "belirsiz; tekrar gönderme" : entry.status === "blocked" ? "ön kontrol engeli; POST yok" : "taslak", entry.status)),
      h("td", {}, remove, worklogProofControl(draft, entry,()=>{busy(isBusy);message.textContent="Yerel kanıt kaydedildi; günün gönderim engeli korunuyor.";})),
    );
    remove.addEventListener("click", () => {
      record.removed = true;
      tr.remove();
      updateTotal();
    });
    minutes.addEventListener("input", updateTotal);
    tbody.append(tr);
  };
  for (const e of draft.entries) if (e.summary) summaries.set(e.key, e.summary);
  draft.entries.forEach(addRow);

  const newKey = h("input", { placeholder: "PROJ-123", size: 12 });
  const add = h("button", { type: "button", textContent: "Satır ekle" });
  add.addEventListener("click", () => {
    const key = newKey.value.trim().toUpperCase();
    if (!/^[A-Z][A-Z0-9]*-\d+$/.test(key)) {
      message.className = "error";
      message.textContent = "Geçerli bir Jira anahtarı girin.";
      return;
    }
    if (rows.some((r) => !r.removed && r.entry.key === key)) {
      message.className = "error";
      message.textContent = `${key} zaten listede.`;
      return;
    }
    addRow({ key, summary: "", minutes: 0, comment: "", commits: 0, from_jira: false, status: "draft" });
    newKey.value = "";
    updateTotal();
  });

  const edits = () =>
    rows
      .filter((r) => !r.removed)
      .map((r) => ({ key: r.entry.key, minutes: Number(r.minutes.value) || 0, comment: r.comment.value }));

  const save = h("button", { type: "button", textContent: "Kaydet" });
  const hasBlocked = draft.entries.some(e=>e.status==="blocked");
  const send = h("button", { type: "button", class: "primary", textContent: hasBlocked ? "Engelli kaydı yeniden kontrol et" : draft.entries.some(e => e.status === "failed") ? "Kalanları gönder" : "Gönder" });
  const hasSent = draft.entries.some((e) => e.status !== "draft");
  const hasUncertain = draft.entries.some(e => e.status === "uncertain");
  const hasLocalEvidence=()=>draft.entries.some(e=>!!e.receipt?.local_observation);
  const rebuild = h("button", { type: "button", textContent: "Yeniden hazırla", disabled: hasSent });
  const cooldown = () => Math.max(0, (draft.retry_not_before ?? 0) * 1000 - Date.now());
  let isBusy = false;
  let unresolvedSend = false;
  const busy = (on: boolean) => {
    isBusy = on;
    save.disabled = add.disabled = on;
    send.disabled = on || hasUncertain || hasLocalEvidence() || unresolvedSend || cooldown() > 0;
    rebuild.disabled = on || hasSent || unresolvedSend || cooldown() > 0;
  };
  const remaining = draft.entries.filter(e => e.status !== "sent" && e.minutes > 0).length;
  const cooldownNote = h("p", { class: "wl-cooldown warn", hidden: !cooldown() });
  const updateCooldown = () => {
    const ms = cooldown();
    cooldownNote.hidden = ms === 0;
    if (ms > 0) {
      const dt = new Date((draft.retry_not_before ?? 0) * 1000);
      cooldownNote.textContent = `Sunucu istek sınırı (429). ${remaining} kayıt gönderilmeyi bekliyor. Yeniden deneme: ${Number.isFinite(dt.getTime()) ? dt.toLocaleString("tr-TR") : "sunucunun bekleme süresi sonunda"}. Gönderilen kayıtlar tekrarlanmayacak.`;
      setTimeout(() => { if (body.contains(send)) { updateCooldown(); busy(isBusy); } }, Math.min(ms + 100, 60_000));
    }
  };
  updateCooldown();
  if (hasUncertain) { message.className = "error"; message.textContent = "Önceki gönderimin sonucu belirsiz. Bu günün tüm yeni gönderimleri, Jira/Tempo kaydı güvenli biçimde uzlaştırılana kadar durduruldu. Tekrar gönderme veya taslağı silme."; }
  if (hasBlocked && !hasUncertain) { message.className = "warn"; message.textContent = "Ön kontrolde gönderim yapılmadı. Yalnız engelli kaydın aynı içeriği yeniden kontrol edilebilir; önceki çelişkili marker için yeni kayıt açılamaz. Diğer kayıtlar bekler."; }
  busy(false);

  const persist = () => api<Draft>(`/worklog/${draft.date}`, { method: "PUT", body: JSON.stringify({ entries: edits(), revision: draft.revision }) });

  save.addEventListener("click", async () => {
    busy(true);
    try {
      drawDraft(body, await persist());
    } catch (error) {
      message.className = "error";
      message.textContent = String((error as Error).message);
      busy(false);
    }
  });
  send.addEventListener("click", async () => {
    if (cooldown() > 0 || hasLocalEvidence()) return;
    const pending = edits().filter((e) => e.minutes > 0 && rows.find((r) => r.entry.key === e.key)?.entry.status !== "sent");
    if (pending.length === 0) {
      message.className = "muted";
      message.textContent = "Gönderilecek kayıt yok.";
      return;
    }
    busy(true);
    let dispatching = false;
    try {
      const saved = await persist();
      const preview = await api<{expected: string; observe_only?: boolean; entries: {backend: string; context: {profile: string; site: string; actor: string}; issue: string; date: string; start: string; utc_offset: string; minutes: number; comment: string; attributes: [string,string][]; marker: string}[]}>(`/worklog/${draft.date}/preview`);
      const detail = preview.entries.map(e => `${e.backend} · ${e.context.profile} · ${e.context.actor} · ${e.context.site}\n${e.issue} · ${e.date} ${e.start} ${e.utc_offset || "(sunucu yerel saati)"} · ${e.minutes} dk\n${e.comment} ${e.marker}\n${JSON.stringify(e.attributes)}`).join("\n\n");
      if (!preview.entries.length || !await confirmWorklogPreview(preview.observe_only ? "Sadece mevcut marker doğrulanacak; yeni kayıt gönderilmeyecek.\n\n"+detail : detail, preview.observe_only)) { drawDraft(body, saved); return; }
      dispatching = true;
      drawDraft(body, await api<Draft>(`/worklog/${draft.date}/send`, { method: "POST", body: JSON.stringify({expected: preview.expected, confirmed: true}) }));
      void refreshStatus();
    } catch (error) {
      if (dispatching) {
        unresolvedSend = true;
        try {
          const latest = await api<Draft>(`/worklog/${draft.date}`);
          drawDraft(body, latest);
          body.prepend(h("p", {class: "error", textContent: String((error as Error).message)}));
          return;
        } catch { /* show original failure; stale revision cannot authorize another send */ }
      }
      message.className = "error";
      message.textContent = String((error as Error).message);
      busy(false);
    }
  });
  rebuild.addEventListener("click", () => void prepareDraft(body, rebuild));

  // Lets a tracked timer session add its minutes to this draft.
  draftApi = {
    date: draft.date,
    add: async (key, minutes) => {
      const existing = rows.find((r) => !r.removed && r.entry.key === key);
      if (existing) {
        if (existing.entry.status !== "draft") throw new Error(`${key} daha önce gönderilmeye çalışılmış; satır kilitli.`);
        existing.minutes.value = String((Number(existing.minutes.value) || 0) + minutes);
      } else {
        addRow({ key, summary: "", minutes, comment: "", commits: 0, from_jira: false, status: "draft" });
      }
      updateTotal();
      drawDraft(body, await persist());
    },
  };

  body.replaceChildren(
    h("div", { class: "wl-draft-header" },
      h("div", {}, h("h2", { textContent: "Worklog taslağı" }),
        h("p", { class: "muted small", textContent: `Hazırlandı: ${draft.prepared_at.slice(0, 16).replace("T", " ")} · daha önce girilmiş: ${duration(draft.already_logged_minutes)}` })),
      h("div", { class: "bar inline" }, pill(`${draft.entries.filter(e => e.status === "sent").length} gönderildi`, "done"), pill(`${remaining} bekliyor`, remaining ? "indeterminate" : ""))),
    cooldownNote,
    worklogInventoryPanel(draft),
    ...draft.warnings.map((w) => h("p", { class: "warn", textContent: w })),
    h("div", { class: "wl-table-scroll", tabIndex: 0, ariaLabel: "Worklog kayıtları" },
      h("table", { class: "wl-table" },
        h("colgroup", {}, ...["wl-key", "wl-summary", "wl-mins", "wl-comment", "wl-status", "wl-remove"].map(c => h("col", { class: c }))),
        h("thead", {}, h("tr", {}, ...["İş", "Başlık", "Dakika", "Açıklama", "Durum", ""].map(t => h("th", { textContent: t })))),
        tbody)),
    h("div", { class: "bar wl-add" }, newKey, add),
    h("div", { class: "bar wl-actions" }, total, h("span", { class: "grow" }), rebuild, save, send),
    message,
  );
  updateTotal();
}

// ---------- Live versions ----------

// Same list pist shows under "Canlı sürümler"; radar keeps it in a shared file.
async function renderLive(): Promise<void> {
  if(activeScreen!=='live')return;
  const target=view;
  const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  target.replaceChildren(body);
  const message = h("p", {});

  const save = async (service: string, reference: string, button: HTMLButtonElement) => {
    button.disabled = true;
    message.className = "";
    message.textContent = "";
    try {
      const live = await api<Live>(`/live/${encodeURIComponent(service)}`, {
        method: "PUT",
        body: JSON.stringify({ reference }),
      });
      draw(live);
    } catch (error) {
      message.className = "error";
      message.textContent = String((error as Error).message);
      button.disabled = false;
    }
  };

  let check: ReleaseCheck | null = await api<ReleaseCheck | null>("/releases/check").catch(() => null);
  let current: Live | null = null;
  const checkButton = h("button", { type: "button", textContent: "Güncelliği kontrol et" });
  checkButton.addEventListener("click", async () => {
    checkButton.disabled = true;
    checkButton.textContent = "Kontrol ediliyor…";
    message.className = "";
    message.textContent = "";
    try {
      check = await api<ReleaseCheck>("/releases/check", { method: "POST" });
    } catch (error) {
      message.className = "error";
      message.textContent = String((error as Error).message);
    }
    checkButton.disabled = false;
    checkButton.textContent = "Güncelliği kontrol et";
    if (current) draw(current);
  });
  const STATUS: Record<string, [string, string]> = {
    current: ["güncel", "ok"],
    outdated: ["yeni release var", "warn"],
    not_found: ["branch bulunamadı", "bad"],
    not_branch: ["branch değil, atlandı", "muted"],
    no_repo: ["repo tanımsız", "muted"],
    error: ["hata", "bad"],
  };
  const freshness = (service: string, reference: string): Child_ => {
    const c = check?.services.find((s) => s.service === service);
    if (!c) return h("span", { class: "muted", textContent: "-" });
    if (c.live !== reference) return h("span", { class: "muted", textContent: "değişti, tekrar kontrol et" });
    const [label, cls] = STATUS[c.status] ?? [c.status, "muted"];
    const extra = c.status === "outdated" ? `: ${c.newer.join(", ")}${c.newer_count > c.newer.length ? ` (+${c.newer_count - c.newer.length})` : ""}` : "";
    return h("span", { class: cls, textContent: label + extra, title: c.error ?? c.repo ?? "" });
  };

  const draw = (live: Live) => {
    current = live;
    const rows = Object.entries(live.services).map(([service, reference]) => {
      const input = h("input", { class: "ref", value: reference, title: reference, ariaLabel: `${service} canlı sürümü` });
      const set = h("button", { type: "button", textContent: "Kaydet" });
      const remove = h("button", { type: "button", class: "ghost", textContent: "Sil" });
      set.addEventListener("click", () => void save(service, input.value.trim(), set));
      remove.addEventListener("click", () => void save(service, "", remove));
      return h(
        "tr",
        {},
        h("td", { class: "key", textContent: service }),
        h("td", { class: "ref" }, input),
        h("td", {}, freshness(service, reference)),
        h("td", { class: "actions" }, set, remove),
      );
    });
    const newService = h("input", { placeholder: "servis" });
    const newRef = h("input", { class: "grow ref", placeholder: "origin/release/…" });
    const add = h("button", { type: "button", textContent: "Ekle" });
    add.addEventListener("click", () => void save(newService.value.trim(), newRef.value.trim(), add));
    body.replaceChildren(
      h(
        "div",
        { class: "bar" },
        h("span", { class: "muted grow", textContent: `pist ve radar ile ortak liste: ${live.path}` }),
        check && h("span", { class: "muted", textContent: `Son kontrol: ${check.checked_at.slice(0, 16).replace("T", " ")}` }),
        checkButton,
      ),
      h("p", { class: "muted small", textContent: "Yeni Jira işlerinde ajan yönergesi, doğru servis ve ortam kaydını seçip başlangıç commit SHA’sını doğrulamayı ister. Örn. order-dev ve order-test ayrı kayıtlar olabilir. Liste otomatik deploy kanıtı değildir; Hangar mevcut işlere dokunmaz." }),
      rows.length === 0
        ? h("p", { class: "muted", textContent: "Liste boş." })
        : h(
            "table",
            { class: "live" },
            h("thead", {}, h("tr", {}, ...["Servis", "Tag / branch", "Güncellik", ""].map((t) => h("th", { textContent: t })))),
            h("tbody", {}, ...rows),
          ),
      h("div", { class: "bar" }, newService, newRef, add),
      message,
    );
  };

  try {
    draw(await api<Live>("/live?refresh=1"));
  } catch (error) {
    showError(body, error);
  }
}

// ---------- Compare ----------

type CmpEnv = { id: string; label: string; color: string; kind: "code" | "config"; live: boolean; application: string; values: string };
type CmpView = { id: string; left: string; right: string; file: "application" | "values"; live: boolean; label: string };
type CmpSummary = { changed: number; added: number; removed: number; excluded: number; same: number; total: number };
type CmpState = "same" | "different" | "missing_left" | "missing_right" | "missing_both" | "error";
type CmpCell = { state: CmpState; complete: boolean; left_exists: boolean; right_exists: boolean; summary: CmpSummary; error: string | null };
type Overview = {
  environments: CmpEnv[];
  comparisons: CmpView[];
  services: { id: string; label: string }[];
  cells: Record<string, Record<string, CmpCell>>;
  branches: { env: string; branches: { branch: string; services: string[] }[] }[];
};
type GitInfo = { root: string | null; branch: string | null; commit: string | null; ahead: number | null; behind: number | null; dirty: boolean; error: string | null };
type FileView = { env: string; path: string | null; exists: boolean; format: string | null; errors: string[]; lines: string[]; git: GitInfo; reference: { name: string; commit: string } | null; hash: string; secret_lines: Record<string, string> };
type CmpRow = {
  key: string;
  status: "same" | "changed" | "added" | "removed";
  secret: boolean;
  movable: boolean;
  left: { value: string; line: number } | null;
  right: { value: string; line: number } | null;
  excluded_by: string | null;
};
type DiffView = { service: string; comparison: string; state: CmpState; complete: boolean; left: FileView; right: FileView; rows: CmpRow[]; summary: CmpSummary };
type HistoryEntry = {
  id: string;
  at: string;
  service: string;
  comparison: string;
  from: string;
  to: string;
  file: string;
  keys: { key: string; action: string; edited: boolean }[];
  created: boolean;
  undone: boolean;
};
type Exclusion = { id: string; pattern: string; kind: "glob" | "regex"; service: string; comparison: string; ignore: "all" | "value"; note: string; enabled: boolean };

const MASK = "••••••";
const cmp = {
  tab: "dashboard",
  overview: null as Overview | null,
  service: "",
  comparison: "",
  mode: "key" as "key" | "line",
  filter: "diff" as "all" | "diff" | "removed" | "added" | "excluded",
  find: "",
};

function envLabel(o: Overview | null, id: string): string {
  const e = o?.environments.find((x) => x.id === id);
  return e ? e.label || e.id : id;
}

function subTabs(items: [string, string][], current: string, pick: (id: string) => void): HTMLElement {
  return h(
    "div",
    { class: "bar subtabs" },
    ...items.map(([id, label]) => {
      const b = h("button", { type: "button", class: `chip${id === current ? " on" : ""}`, textContent: label });
      b.addEventListener("click", () => pick(id));
      return b;
    }),
  );
}

async function renderCompare(): Promise<void> {
  if(activeScreen!=='compare')return;
  const target=view;
  const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  const tabs: [string, string][] = [
    ["story", "Story kontrolü"],
    ["dashboard", "Dashboard"],
    ["diff", "Karşılaştır"],
    ["history", "Geçmiş"],
    ["exclusions", "İstisnalar"],
    ["settings", "Ayarlar"],
  ];
  target.replaceChildren(
    subTabs(tabs, cmp.tab, (id) => {
      cmp.tab = id;
      void renderCompare();
    }),
    body,
  );
  try {
    if (cmp.tab === "diff") await drawDiff(body);
    else if (cmp.tab === "story") await drawStory(body);
    else if (cmp.tab === "history") await drawHistory(body);
    else if (cmp.tab === "exclusions") await drawExclusions(body);
    else if (cmp.tab === "settings") await drawCompareSettings(body);
    else await drawDashboard(body);
  } catch (error) {
    showError(body, error);
  }
}

function openDiff(service: string, comparison: string): void {
  cmp.service = service;
  cmp.comparison = comparison;
  cmp.tab = "diff";
  void renderCompare();
}

function cellContent(cell: CmpCell | undefined): HTMLElement {
  if (!cell) return h("span", { class: "muted", textContent: "-" });
  if (cell.error) return h("span", { class: "error", textContent: "hata", title: cell.error });
  if (cell.state === "missing_both") return h("span", { class: "muted", textContent: "dosya yok" });
  const s = cell.summary;
  const parts = compact([
    !cell.left_exists && h("span", { class: "warn", textContent: "sol yok " }),
    !cell.right_exists && h("span", { class: "warn", textContent: "sağ yok " }),
    s.changed > 0 && h("span", { class: "d-changed", textContent: `~${s.changed} ` }),
    s.removed > 0 && h("span", { class: "d-removed", textContent: `−${s.removed} ` }),
    s.added > 0 && h("span", { class: "d-added", textContent: `+${s.added} ` }),
    s.excluded > 0 && h("span", { class: "muted", textContent: `⊘${s.excluded}` }),
  ]);
  if (cell.state === "same") return h("span", { class: "ok", textContent: "✓ aynı" });
  return parts.length ? h("span", {}, ...parts) : h("span", { class: "warn", textContent: "karşılaştırılamadı" });
}

async function drawDashboard(body: HTMLElement): Promise<void> {
  const o = await api<Overview>("/compare/overview");
  cmp.overview = o;
  if (o.services.length === 0 || o.comparisons.length === 0) {
    body.replaceChildren(emptyState("Karşılaştırma tanımlı değil", "Ortam config'lerini yan yana görmek için ted.toml içinde [compare] ortamlarını, karşılaştırmalarını ve servislerini tanımlayın. Ayarlar > Kılavuz bölümünde hazır örnek var.", openSettingsButton()));
    return;
  }
  let diffs = 0;
  let missing = 0;
  let clean = 0;
  for (const row of Object.values(o.cells))
    for (const c of Object.values(row)) {
      diffs += c.summary.total;
      if (!c.complete) missing++;
      else if (c.state === "same") clean++;
    }
  const kpi = (label: string, value: number, kind = "") => h("div", { class: `kpi ${kind}` }, h("b", { textContent: String(value) }), h("span", { textContent: label }));
  const groups: [string, (c: CmpView) => boolean][] = [
    ["Application", (c) => c.file === "application" && !c.live],
    ["Application · LIVE", (c) => c.file === "application" && c.live],
    ["Values", (c) => c.file === "values" && !c.live],
    ["Values · LIVE", (c) => c.file === "values" && c.live],
  ];
  const matrices = groups.flatMap(([title, match]) => {
    const cols = o.comparisons.filter(match);
    if (cols.length === 0) return [];
    return [
      h("h3", { textContent: title }),
      h(
        "table",
        { class: "matrix" },
        h("thead", {}, h("tr", {}, h("th", { textContent: "Servis" }), ...cols.map((c) => h("th", { textContent: c.label })))),
        h(
          "tbody",
          {},
          ...o.services.map((s) =>
            h(
              "tr",
              {},
              h("td", { class: "key", textContent: s.label }),
              ...cols.map((c) => {
                const td = h("td", { class: "cell", tabIndex: 0, title: `${s.label} · ${c.label}` }, cellContent(o.cells[s.id]?.[c.id]));
                td.addEventListener("click", () => openDiff(s.id, c.id));
                td.addEventListener("keydown", (e) => {
                  if (e.key === "Enter") openDiff(s.id, c.id);
                });
                return td;
              }),
            ),
          ),
        ),
      ),
    ];
  });
  const branches = o.branches.length
    ? h(
        "div",
        { class: "panel-lite" },
        h("h3", { textContent: "Karşılaştırılan branch'ler" }),
        ...o.branches.map((e) =>
          h(
            "div",
            { class: "branchrow" },
            h("b", { textContent: envLabel(o, e.env) }),
            ...e.branches.map((b) => h("span", { class: "pill", textContent: `⎇ ${b.branch} (${b.services.length})`, title: b.services.join(", ") })),
          ),
        ),
      )
    : null;
  const refresh = h("button", { type: "button", textContent: "Yenile" });
  refresh.addEventListener("click", () => void renderCompare());
  body.replaceChildren(
    ...compact([
      h("div", { class: "kpis" }, kpi("servis", o.services.length), kpi("karşılaştırma", o.comparisons.length), kpi("açık fark", diffs, diffs ? "warn" : ""), kpi("aynı", clean, "ok"), kpi("eksik dosya", missing, missing ? "bad" : ""), h("span", { class: "grow" }), refresh),
      h("p", { class: "muted small", textContent: "~ farklı · − yalnız solda · + yalnız sağda · ⊘ istisna. Hücreye tıklayınca karşılaştırma açılır." }),
      ...matrices,
      branches,
    ]),
  );
}

type RepoState = { root: string; branch: string | null; local: string[]; remote: string[]; changes: [string, string][]; conflicts: boolean; conflict_files: string[]; stashes: { index: number; message: string }[]; operation: string | null };

function fileBox(f: FileView, side: "left" | "right", d: DiffView, panel: HTMLElement): HTMLElement {
  const g = f.git;
  const readOnly = !!f.reference;
  const base = `/compare/git/${encodeURIComponent(d.service)}/${encodeURIComponent(d.comparison)}/${side}`;
  const act = async (body: object, button: HTMLButtonElement) => {
    button.disabled = true;
    try {
      const r = await api<{ message: string }>(base, { method: "POST", body: JSON.stringify(body) });
      cmp.overview = null;
      await renderCompare();
      view.firstElementChild?.after(h("p", { class: "ok", textContent: r.message }));
    } catch (error) {
      showError(panel, error);
      button.disabled = false;
    }
  };
  const dialog = async (kind: "checkout" | "branch" | "commit" | "stash" | "conflicts") => {
    panel.replaceChildren(h("p", { class: "muted", textContent: "Git bilgisi okunuyor…" }));
    let st: RepoState;
    try {
      st = await api<RepoState>(base);
    } catch (error) {
      showError(panel, error);
      return;
    }
    const cancel = h("button", { type: "button", textContent: "Vazgeç" });
    cancel.addEventListener("click", () => panel.replaceChildren());
    const ok = h("button", { type: "button", class: "primary" });
    const box = h("div", { class: "panel confirm" }, h("h3", { textContent: `${envLabel(cmp.overview, f.env)} · ${st.root}` }));
    if (kind === "checkout") {
      const sel = h("select", {}, h("optgroup", { label: "Yerel" } as Partial<HTMLOptGroupElement>, ...st.local.map((b) => h("option", { value: b, textContent: b }))), h("optgroup", { label: "origin" } as Partial<HTMLOptGroupElement>, ...st.remote.map((b) => h("option", { value: b, textContent: b }))));
      if (st.branch) sel.value = st.branch;
      ok.textContent = "Branch değiştir";
      ok.disabled = st.changes.length > 0;
      ok.addEventListener("click", () => void act({ action: "checkout", branch: sel.value }, ok));
      box.append(
        h("p", { class: "muted small", textContent: "Checkout aynı repoyu kullanan IDE ve diğer ekranları da etkiler. origin seçilirse yerel takip branch'i açılır." }),
        ...compact([st.changes.length > 0 && h("p", { class: "warn", textContent: `${st.changes.length} commitlenmemiş/takipsiz dosya var; branch değiştirilemez (otomatik stash yok).` })]),
        h("div", { class: "bar" }, sel, h("span", { class: "grow" }), cancel, ok),
      );
    } else if (kind === "branch") {
      const name = h("input", { class: "grow", placeholder: "feature/PROJ-123-config" });
      ok.textContent = "Branch aç";
      ok.addEventListener("click", () => void act({ action: "branch", branch: name.value.trim() }, ok));
      box.append(h("p", { class: "muted small", textContent: `Şu anki commit'ten (${st.branch ?? "detached"}) yeni branch açılır; değişiklikler yeni branch'e taşınır.` }), h("div", { class: "bar" }, name, cancel, ok));
    } else if (kind === "stash") {
      const checks = st.changes.map(([code, path]) => {
        const c = h("input", { type: "checkbox", checked: true });
        c.dataset.path = path;
        return h("label", { class: "mono small" }, c, ` ${code} ${path}`);
      });
      const msg = h("input", { class: "grow", placeholder: "Stash mesajı (isteğe bağlı)" });
      ok.textContent = "Stash'le";
      ok.disabled = st.changes.length === 0 || st.conflicts;
      ok.addEventListener("click", () => {
        const picked = checks.map((l) => l.querySelector("input") as HTMLInputElement).filter((c) => c.checked).map((c) => c.dataset.path ?? "");
        void act({ action: "stash", message: msg.value, files: picked.length === checks.length ? [] : picked }, ok);
      });
      const list = st.stashes.map((x) => {
        const apply = h("button", { type: "button", class: "small-btn", textContent: "Uygula", title: "Stash'i uygular, stash saklanır" });
        const pop = h("button", { type: "button", class: "small-btn", textContent: "Uygula ve sil", title: "Temiz uygulanırsa stash silinir; conflict olursa saklanır" });
        const drop = h("button", { type: "button", class: "small-btn", textContent: "Sil" });
        apply.addEventListener("click", () => void act({ action: "stashapply", index: x.index, pop: false }, apply));
        pop.addEventListener("click", () => void act({ action: "stashapply", index: x.index, pop: true }, pop));
        let armed = false;
        drop.addEventListener("click", () => {
          if (!armed) {
            armed = true;
            drop.textContent = "Emin misin?";
            return;
          }
          void act({ action: "stashdrop", index: x.index }, drop);
        });
        return h("div", { class: "bar" }, h("span", { class: "mono small grow", textContent: `stash@{${x.index}} ${x.message}` }), apply, pop, drop);
      });
      box.append(
        ...compact([
          st.conflicts && h("p", { class: "error", textContent: "Çözülmemiş conflict var; önce çözün." }),
          st.changes.length === 0 && h("p", { class: "muted", textContent: "Stash'lenecek değişiklik yok." }),
          h("div", { class: "checks" }, ...checks),
          h("div", { class: "bar" }, msg, cancel, ok),
          h("h4", { textContent: `Stash'ler (${st.stashes.length})` }),
          st.stashes.length === 0 && h("p", { class: "muted", textContent: "Stash yok." }),
          h("p", { class: "muted small", textContent: "Takipsiz dosyalar da stash'lenir. Uygulama conflict çıkarırsa stash silinmez; Conflict düğmesinden çözün." }),
        ]),
        ...list,
      );
    } else if (kind === "conflicts") {
      type Seg = { kind: "text"; lines: string[] } | { kind: "conflict"; ours: string[]; theirs: string[]; base: string[] };
      const area = h("div");
      const label = "Gelen";
      const openFile = async (file: string) => {
        area.replaceChildren(h("p", { class: "muted", textContent: "Okunuyor…" }));
        let v: { segments: Seg[] };
        try {
          v = await api<{ segments: Seg[] }>(`${base}/conflict?file=${encodeURIComponent(file)}`);
        } catch (error) {
          showError(area, error);
          return;
        }
        const picks: string[] = [];
        const parts = v.segments.map((seg) => {
          if (seg.kind === "text") return h("pre", { class: "mono small muted", textContent: seg.lines.join("\n") });
          const idx = picks.length;
          picks.push("ours");
          const radios = ([["ours", "Bizim"], ["theirs", label], ["both", "İkisi (bizim, gelen)"], ["bothreversed", "İkisi (gelen, bizim)"], ["neither", "Hiçbiri"]] as const).map(([val, text]) => {
            const r = h("input", { type: "radio", name: `blk-${file}-${idx}`, checked: val === "ours" });
            r.addEventListener("change", () => (picks[idx] = val));
            return h("label", { class: "small" }, r, ` ${text} `);
          });
          return h(
            "div",
            { class: "panel" },
            h("div", { class: "split" }, h("div", {}, h("b", { textContent: "Bizim (mevcut)" }), h("pre", { class: "mono small d-removed", textContent: seg.ours.join("\n") || "(boş)" })), h("div", {}, h("b", { textContent: label }), h("pre", { class: "mono small d-added", textContent: seg.theirs.join("\n") || "(boş)" }))),
            h("div", { class: "bar" }, ...radios),
          );
        });
        const save = h("button", { type: "button", class: "primary", textContent: "Çözümü kaydet" });
        save.addEventListener("click", () => void act({ action: "resolveblocks", file, choices: picks }, save));
        area.replaceChildren(h("h4", { class: "mono", textContent: file }), ...parts, h("div", { class: "bar" }, h("span", { class: "grow" }), save));
      };
      const rows = st.conflict_files.map((file) => {
        const mine = h("button", { type: "button", class: "small-btn", textContent: "Hepsi bizim" });
        const theirs = h("button", { type: "button", class: "small-btn", textContent: `Hepsi ${label.toLowerCase()}` });
        const blocks = h("button", { type: "button", class: "small-btn", textContent: "Blokları çöz" });
        mine.addEventListener("click", () => void act({ action: "resolvefile", file, take: "ours" }, mine));
        theirs.addEventListener("click", () => void act({ action: "resolvefile", file, take: "theirs" }, theirs));
        blocks.addEventListener("click", () => void openFile(file));
        return h("div", { class: "bar" }, h("span", { class: "mono small grow", textContent: file }), blocks, mine, theirs);
      });
      box.append(
        ...compact([
          st.operation && h("p", { class: "warn", textContent: `Devam eden işlem: ${st.operation}` }),
          rows.length === 0 && h("p", { class: "muted", textContent: "Çözülmemiş conflict yok." }),
        ]),
        ...rows,
        area,
        h("p", { class: "muted small", textContent: "Çözülen dosya git'e eklenir ama commitlenmez; Commit düğmesiyle commitleyin. Gizli değerler maskeli gösterilir ve dosyadan olduğu gibi alınır." }),
        h("div", { class: "bar" }, cancel),
      );
    } else {
      const rel = (f.path ?? "").replace(/\\/g, "/");
      const checks = st.changes.map(([code, path]) => {
        const c = h("input", { type: "checkbox", checked: rel.endsWith("/" + path) });
        c.dataset.path = path;
        return h("label", { class: "mono small" }, c, ` ${code} ${path}`);
      });
      const msg = h("input", { class: "grow", placeholder: "Commit mesajı" });
      const protectedBranch = /^(master|main|develop|release\/.*)$/.test(st.branch ?? "");
      ok.textContent = "Commit";
      ok.disabled = st.changes.length === 0 || st.conflicts || !st.branch;
      ok.addEventListener("click", () => {
        const files = checks.map((l) => l.querySelector("input") as HTMLInputElement).filter((c) => c.checked).map((c) => c.dataset.path ?? "");
        void act({ action: "commit", files, message: msg.value }, ok);
      });
      box.append(
        ...compact([
          st.changes.length === 0 && h("p", { class: "muted", textContent: "Değişiklik yok." }),
          !st.branch && h("p", { class: "warn", textContent: "Detached HEAD: önce branch açın." }),
          st.conflicts && h("p", { class: "error", textContent: "Çözülmemiş conflict var." }),
          protectedBranch && h("p", { class: "warn", textContent: `Dikkat: ${st.branch} korumalı bir branch olabilir.` }),
          h("div", { class: "checks" }, ...checks),
          h("p", { class: "muted small", textContent: "Yalnız seçilen dosyalar commitlenir; push yapılmaz." }),
          h("div", { class: "bar" }, msg, cancel, ok),
        ]),
      );
    }
    panel.replaceChildren(box);
  };
  const buttons = g.root && !readOnly
    ? h(
        "div",
        { class: "bar inline" },
        ...([
          ["Fetch", (b: HTMLButtonElement) => void act({ action: "fetch" }, b)],
          ["Branch değiştir", () => void dialog("checkout")],
          ["Branch aç", () => void dialog("branch")],
          ["Stash", () => void dialog("stash")],
          ["Conflict", () => void dialog("conflicts")],
          ["Commit", () => void dialog("commit")],
        ] as [string, (b: HTMLButtonElement) => void][]).map(([label, fn]) => {
          const b = h("button", { type: "button", class: "small-btn", textContent: label });
          b.addEventListener("click", () => fn(b));
          return b;
        }),
      )
    : null;
  const gitLine = h("div", { class: "small" });
  const drawGit = (g: GitInfo) => {
    gitLine.replaceChildren(
      g.branch || g.commit ? `⎇ ${g.branch ?? "(detached)"}@${g.commit ?? "?"}` : "git deposu değil",
      readOnly ? h("span", { class: "muted", textContent: " · git ref'inden okunur (salt okunur)" }) : "",
      g.ahead ? ` ↑${g.ahead}` : "",
      g.behind ? ` ↓${g.behind}` : "",
      g.dirty ? h("span", { class: "warn", textContent: " · commitlenmemiş değişiklik" }) : "",
    );
  };
  drawGit(g);
  // ahead/behind and "dirty" need git processes: fetch them after the diff is on screen.
  if (g.root)
    void api<GitInfo>(`/compare/gitdetail/${encodeURIComponent(d.service)}/${encodeURIComponent(d.comparison)}/${side}`)
      .then((full) => {
        if (gitLine.isConnected) drawGit(full);
      })
      .catch(() => {});
  return h(
    "div",
    { class: "filebox" },
    h("div", {}, h("b", { textContent: envLabel(cmp.overview, f.env) }), " ", f.format ? pill(f.format) : null, f.exists ? null : pill("dosya yok", "failed")),
    h("div", { class: "mono small path", textContent: f.path ?? "(yol tanımlı değil)", title: f.path ?? "" }),
    gitLine,
    ...f.errors.map((e) => h("div", { class: "error small", textContent: e })),
    buttons,
  );
}

async function drawDiff(body: HTMLElement): Promise<void> {
  // Only the pickers are needed here: the cheap index, not the whole overview.
  if (!cmp.overview) cmp.overview = await api<Overview>("/compare/index");
  const o = cmp.overview;
  if (!cmp.service) cmp.service = o.services[0]?.id ?? "";
  if (!cmp.comparison) cmp.comparison = o.comparisons[0]?.id ?? "";
  const service = h("select", { ariaLabel: "Servis" }, ...o.services.map((s) => h("option", { value: s.id, textContent: s.label })));
  service.value = cmp.service;
  const comparison = h("select", { ariaLabel: "Karşılaştırma" }, ...o.comparisons.map((c) => h("option", { value: c.id, textContent: `${c.label}${c.file === "values" ? " · values" : ""}` })));
  comparison.value = cmp.comparison;
  const reload = () => {
    cmp.service = service.value;
    cmp.comparison = comparison.value;
    void renderCompare();
  };
  service.addEventListener("change", reload);
  comparison.addEventListener("change", reload);
  const content = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  body.replaceChildren(h("div", { class: "bar" }, service, comparison), content);
  if (!cmp.service || !cmp.comparison) {
    content.replaceChildren(h("p", { class: "muted", textContent: "Ayarlarda servis veya karşılaştırma yok." }));
    return;
  }
  const d = await api<DiffView>(`/compare/diff/${encodeURIComponent(cmp.service)}/${encodeURIComponent(cmp.comparison)}`);
  const selected = new Set<string>();
  const message = h("div");
  const counts: Record<string, number> = {
    all: d.rows.length,
    diff: d.summary.total,
    removed: d.summary.removed,
    added: d.summary.added,
    excluded: d.summary.excluded,
  };
  const matches = (r: CmpRow) => {
    const q = cmp.find.trim().toLowerCase();
    if (q && !r.key.toLowerCase().includes(q) && !(r.left?.value ?? "").toLowerCase().includes(q) && !(r.right?.value ?? "").toLowerCase().includes(q)) return false;
    switch (cmp.filter) {
      case "all":
        return true;
      case "diff":
        return r.status !== "same" && !r.excluded_by;
      case "excluded":
        return !!r.excluded_by;
      default:
        return r.status === cmp.filter && !r.excluded_by;
    }
  };
  const filterChips = h("span", { class: "bar inline" });
  const table = h("div");
  const bulk = h("span", { class: "bar inline" });
  const find = h("input", { type: "search", value: cmp.find, placeholder: "Anahtar veya değer ara", ariaLabel: "Ara" });
  find.addEventListener("input", () => {
    cmp.find = find.value;
    drawRows();
  });
  const modes = h("span", { class: "bar inline" });

  const drawControls = () => {
    filterChips.replaceChildren(
      ...([["all", "Hepsi"], ["diff", "Farklı"], ["removed", "Sadece solda"], ["added", "Sadece sağda"], ["excluded", "İstisna"]] as const).map(([id, label]) => {
        const b = h("button", { type: "button", class: `chip${cmp.filter === id ? " on" : ""}` }, `${label} `, h("span", { class: "muted", textContent: String(counts[id]) }));
        b.addEventListener("click", () => {
          cmp.filter = id;
          drawControls();
          drawRows();
        });
        return b;
      }),
    );
    modes.replaceChildren(
      ...([["key", "Anahtar"], ["line", "Satır"]] as const).map(([id, label]) => {
        const b = h("button", { type: "button", class: `chip${cmp.mode === id ? " on" : ""}`, textContent: label });
        b.addEventListener("click", () => {
          cmp.mode = id;
          drawControls();
          drawRows();
        });
        return b;
      }),
    );
    const toRight = h("button", { type: "button", textContent: `Seçilenleri → ${envLabel(o, d.right.env)}`, disabled: selected.size === 0 });
    const toLeft = h("button", { type: "button", textContent: `← ${envLabel(o, d.left.env)}`, disabled: selected.size === 0 });
    toRight.addEventListener("click", () => confirmMove("right", [...selected]));
    toLeft.addEventListener("click", () => confirmMove("left", [...selected]));
    bulk.replaceChildren(h("span", { class: "muted small", textContent: `${selected.size} seçili` }), toRight, toLeft);
  };

  const addExclusion = async (key: string) => {
    const list = await api<Exclusion[]>("/compare/exclusions");
    list.push({ id: "", pattern: key, kind: "glob", service: d.service, comparison: d.comparison, ignore: "all", note: "", enabled: true });
    await api<Exclusion[]>("/compare/exclusions", { method: "PUT", body: JSON.stringify(list) });
    cmp.overview = null;
    void renderCompare();
  };

  const drawRows = () => {
    if (cmp.mode === "line") {
      table.replaceChildren(lineView(d, message, o));
      return;
    }
    const rows = d.rows.filter(matches);
    if (rows.length === 0) {
      table.replaceChildren(h("p", { class: "muted", textContent: !d.complete ? "Dosyalardan biri yok veya okunamadı; bu bir eşitlik sonucu değildir." : d.summary.total === 0 && cmp.filter === "diff" ? "Fark yok." : "Filtreye uyan anahtar yok." }));
      return;
    }
    const all = h("input", { type: "checkbox", ariaLabel: "Hepsini seç" });
    all.checked = rows.filter((r) => r.movable).every((r) => selected.has(r.key));
    all.addEventListener("change", () => {
      rows.filter((r) => r.movable && r.status !== "same").forEach((r) => (all.checked ? selected.add(r.key) : selected.delete(r.key)));
      drawControls();
      drawRows();
    });
    table.replaceChildren(
      h(
        "table",
        { class: "diff" },
        h("thead", {}, h("tr", {}, h("th", {}, all), h("th", { textContent: "Anahtar" }), h("th", { textContent: envLabel(o, d.left.env) }), h("th", {}), h("th", { textContent: envLabel(o, d.right.env) }), h("th", {}))),
        h(
          "tbody",
          {},
          ...rows.map((r) => {
            const box = h("input", { type: "checkbox", checked: selected.has(r.key), disabled: !r.movable, ariaLabel: `${r.key} seç` });
            box.addEventListener("change", () => {
              if (box.checked) selected.add(r.key);
              else selected.delete(r.key);
              drawControls();
            });
            const right = h("button", { type: "button", class: "ghost", textContent: "→", title: `${envLabel(o, d.right.env)} tarafına taşı`, disabled: !r.movable || r.status === "same" });
            const left = h("button", { type: "button", class: "ghost", textContent: "←", title: `${envLabel(o, d.left.env)} tarafına taşı`, disabled: !r.movable || r.status === "same" });
            right.addEventListener("click", () => confirmMove("right", [r.key]));
            left.addEventListener("click", () => confirmMove("left", [r.key]));
            const ex = h("button", { type: "button", class: "ghost", textContent: "⊘", title: r.excluded_by ? "İstisnada" : "İstisnaya ekle", disabled: !!r.excluded_by || r.status === "same" });
            ex.addEventListener("click", () => void addExclusion(r.key).catch((e) => showError(message, e)));
            const val = (side: CmpRow["left"]) => h("td", { class: `val${side ? "" : " none"}`, textContent: side ? side.value : "—", title: side ? `satır ${side.line}` : "yok" });
            return h(
              "tr",
              { class: `st-${r.status}${r.excluded_by ? " excluded" : ""}` },
              h("td", {}, box),
              h("td", { class: "mono key", textContent: r.key, title: r.movable ? r.key : "Liste öğesi: elle düzenleyin" }),
              val(r.left),
              h("td", { class: "nowrap" }, right, left),
              val(r.right),
              h("td", {}, ex),
            );
          }),
        ),
      ),
    );
  };

  const confirmMove = (to: "right" | "left", keys: string[]) => {
    const src = to === "right" ? "left" : "right";
    const rows = d.rows.filter((r) => keys.includes(r.key));
    const inputs = new Map<string, HTMLInputElement>();
    const dialog = h(
      "div",
      { class: "panel confirm" },
      h("h3", { textContent: `${rows.length} anahtar ${envLabel(o, d[src].env)} → ${envLabel(o, d[to].env)}` }),
      h("p", { class: "muted small", textContent: `Hedef dosya: ${d[to].path ?? "-"}. Önce yedek alınır ve doğrulanır; Geçmiş'ten geri alınabilir. Kaynakta olmayan anahtar yalnız bu onayla hedeften silinir.` }),
      h(
        "table",
        {},
        h("thead", {}, h("tr", {}, ...["Anahtar", "Şimdiki", "Yeni değer"].map((t) => h("th", { textContent: t })))),
        h(
          "tbody",
          {},
          ...rows.map((r) => {
            const source = r[src];
            const current = r[to];
            if (!source) return h("tr", {}, h("td", { class: "mono", textContent: r.key }), h("td", { textContent: current?.value ?? "—" }), h("td", { class: "d-removed", textContent: "silinecek" }));
            const masked = source.value === MASK;
            const input = h("input", { class: "grow", value: masked ? "" : source.value, placeholder: masked ? "boş bırakılırsa kaynaktaki gizli değer kopyalanır" : "" });
            const original = input.value;
            inputs.set(r.key, input);
            input.dataset.original = original;
            return h("tr", {}, h("td", { class: "mono", textContent: r.key }), h("td", { class: "val", textContent: current?.value ?? "—" }), h("td", {}, input));
          }),
        ),
      ),
    );
    const deletes = rows.filter((r) => !r[src]).length;
    const ok = h("button", { type: "button", class: "primary", textContent: deletes ? `Taşı ve ${deletes} anahtarı sil` : "Taşı" });
    const cancel = h("button", { type: "button", textContent: "Vazgeç" });
    const note = h("div");
    dialog.append(h("div", { class: "bar" }, h("span", { class: "grow" }), cancel, ok), note);
    cancel.addEventListener("click", () => dialog.remove());
    ok.addEventListener("click", async () => {
      const overrides: Record<string, string> = {};
      for (const [key, input] of inputs) if (input.value !== input.dataset.original && input.value !== "") overrides[key] = input.value;
      ok.disabled = true;
      try {
        const entry = await api<HistoryEntry>("/compare/apply", { method: "POST", body: JSON.stringify({ service: d.service, comparison: d.comparison, to, keys, overrides, allow_delete: deletes > 0 }) });
        cmp.overview = null;
        await renderCompare();
        view.firstElementChild?.after(h("p", { class: "ok", textContent: `${entry.keys.length} anahtar yazıldı (${entry.file}). Geçmiş'ten geri alabilirsiniz.` }));
      } catch (error) {
        showError(note, error);
        ok.disabled = false;
      }
    });
    message.replaceChildren(dialog);
    dialog.scrollIntoView({ block: "nearest" });
  };

  drawControls();
  drawRows();
  content.replaceChildren(
    h("div", { class: "files" }, fileBox(d.left, "left", d, message), h("div", { class: "vs", textContent: "↔" }), fileBox(d.right, "right", d, message)),
    h("div", { class: "bar" }, filterChips, find, h("span", { class: "grow" }), modes),
    h("div", { class: "bar" }, bulk),
    message,
    table,
  );
}

type Ln = { t: string; k: string; src: { s: "left" | "right"; i: number } | null; secret: boolean };
type Row2 = { l: number | null; r: number | null; cls: "" | "add" | "del" | "mod"; h: number };
type Hunk = { s: number; e: number };
type Merge = { left: Ln[]; right: Ln[]; base: { left: string; right: string }; hashes: { left: string; right: string }; undo: { left: Ln[]; right: Ln[] }[]; redo: { left: Ln[]; right: Ln[] }[]; cur: number; edit: boolean; onlyDiffs: boolean; open: Set<number> };
const mergeDrafts = new Map<string, Merge>();
const items = (lines: Ln[]) => lines.map((x) => (x.src ? { s: x.src.s, i: x.src.i } : { t: x.t }));
const sideDirty = (m: Merge, side: "left" | "right") => JSON.stringify(items(m[side])) !== m.base[side];

/** Aligned line diff: common prefix/suffix are trimmed, the middle uses an LCS table. Paired delete+add runs become "mod". */
function alignLines(a: Ln[], b: Ln[]): Row2[] | null {
  let p = 0;
  while (p < a.length && p < b.length && a[p].k === b[p].k) p++;
  let q = 0;
  while (q < a.length - p && q < b.length - p && a[a.length - 1 - q].k === b[b.length - 1 - q].k) q++;
  const n = a.length - p - q;
  const m = b.length - p - q;
  if (n * m > 6_000_000) return null;
  const w = m + 1;
  const t = new Uint32Array((n + 1) * w);
  for (let i = n - 1; i >= 0; i--)
    for (let j = m - 1; j >= 0; j--) t[i * w + j] = a[p + i].k === b[p + j].k ? t[(i + 1) * w + j + 1] + 1 : Math.max(t[(i + 1) * w + j], t[i * w + j + 1]);
  const rows: Row2[] = [];
  for (let i = 0; i < p; i++) rows.push({ l: i, r: i, cls: "", h: -1 });
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[p + i].k === b[p + j].k) {
      rows.push({ l: p + i, r: p + j, cls: "", h: -1 });
      i++;
      j++;
      continue;
    }
    const dels: number[] = [];
    const adds: number[] = [];
    while ((i < n || j < m) && !(i < n && j < m && a[p + i].k === b[p + j].k)) {
      if (j >= m || (i < n && t[(i + 1) * w + j] >= t[i * w + j + 1])) dels.push(p + i++);
      else adds.push(p + j++);
    }
    for (let k = 0; k < Math.max(dels.length, adds.length); k++)
      rows.push({ l: dels[k] ?? null, r: adds[k] ?? null, cls: dels[k] != null && adds[k] != null ? "mod" : dels[k] != null ? "del" : "add", h: -1 });
  }
  for (let k = 0; k < q; k++) rows.push({ l: a.length - q + k, r: b.length - q + k, cls: "", h: -1 });
  return rows;
}

function lineView(d: DiffView, message: HTMLElement, o: Overview | null): HTMLElement {
  const key = `${d.service}|${d.comparison}`;
  const toLines = (f: FileView, side: "left" | "right"): Ln[] =>
    (f.exists ? f.lines : []).map((t, i) => {
      const hash = f.secret_lines[i];
      return { t, k: hash ? `${t}\0${hash}` : t, src: { s: side, i }, secret: !!hash };
    });
  let m = mergeDrafts.get(key);
  if (!m || m.hashes.left !== d.left.hash || m.hashes.right !== d.right.hash) {
    const left = toLines(d.left, "left");
    const right = toLines(d.right, "right");
    m = { left, right, base: { left: JSON.stringify(items(left)), right: JSON.stringify(items(right)) }, hashes: { left: d.left.hash, right: d.right.hash }, undo: [], redo: [], cur: -1, edit: false, onlyDiffs: localStorage.getItem("ted.compare.hideSame") !== "0", open: new Set() };
    mergeDrafts.set(key, m);
  }
  const state = m;
  const writable = { left: d.left.exists && !d.left.reference, right: d.right.exists && !d.right.reference };
  const root = h("div", { class: "mg", tabIndex: 0 });
  const bar = h("div", { class: "bar mg-bar" });
  const grid = h("div", { class: "mg-grid" });
  const scroll = h("div", { class: "mg-scroll" }, grid);
  const map = h("div", { class: "mg-map" });
  const status = h("div", { class: "muted small" });
  let rows: Row2[] = [];
  let hunks: Hunk[] = [];
  const snap = () => ({ left: state.left.slice(), right: state.right.slice() });
  const checkpoint = () => {
    state.undo.push(snap());
    if (state.undo.length > 300) state.undo.shift();
    state.redo = [];
    state.open.clear();
  };
  const insertAt = (side: "left" | "right", row: number) => {
    const key2 = side === "left" ? "l" : "r";
    for (let i = row - 1; i >= 0; i--) if (rows[i][key2] != null) return (rows[i][key2] as number) + 1;
    return 0;
  };
  const span = (hk: Hunk, side: "left" | "right") => {
    const key2 = side === "left" ? "l" : "r";
    let start: number | null = null;
    let count = 0;
    for (let i = hk.s; i <= hk.e; i++) if (rows[i][key2] != null) {
      if (start == null) start = rows[i][key2] as number;
      count++;
    }
    return { start: start ?? insertAt(side, hk.s), count };
  };
  const copyHunk = (hi: number, dir: "left" | "right") => {
    const from = dir === "right" ? "left" : "right";
    const a = span(hunks[hi], from);
    const b = span(hunks[hi], dir);
    checkpoint();
    state[dir].splice(b.start, b.count, ...state[from].slice(a.start, a.start + a.count));
    paint();
  };
  const copyLine = (ri: number, dir: "left" | "right") => {
    const from = dir === "right" ? "left" : "right";
    const row = rows[ri];
    const f = from === "left" ? row.l : row.r;
    const t = dir === "left" ? row.l : row.r;
    checkpoint();
    if (f != null && t != null) state[dir][t] = state[from][f];
    else if (f != null) state[dir].splice(insertAt(dir, ri), 0, state[from][f]);
    else if (t != null) state[dir].splice(t, 1);
    paint();
  };
  const copyAll = (dir: "left" | "right") => {
    const from = dir === "right" ? "left" : "right";
    checkpoint();
    state[dir] = state[from].map((x) => ({ ...x }));
    paint();
  };
  const goto = (i: number) => {
    if (!hunks.length) return;
    state.cur = (i + hunks.length) % hunks.length;
    paint(true);
  };
  const save = async () => {
    const body = { service: d.service, comparison: d.comparison, left_hash: d.left.hash, right_hash: d.right.hash, left: sideDirty(state, "left") ? items(state.left) : undefined, right: sideDirty(state, "right") ? items(state.right) : undefined };
    try {
      await api("/compare/save-lines", { method: "POST", body: JSON.stringify(body) });
      mergeDrafts.delete(key);
      cmp.overview = null;
      await renderCompare();
      view.firstElementChild?.after(h("p", { class: "ok", textContent: "Satırlar kaydedildi. Geçmiş'ten geri alabilirsiniz." }));
    } catch (error) {
      showError(message, error);
    }
  };
  const undo = () => {
    const s = state.undo.pop();
    if (!s) return;
    state.redo.push(snap());
    state.left = s.left;
    state.right = s.right;
    paint();
  };
  const redo = () => {
    const s = state.redo.pop();
    if (!s) return;
    state.undo.push(snap());
    state.left = s.left;
    state.right = s.right;
    paint();
  };
  const btn = (text: string, title: string, fn: () => void, extra = "", disabled = false) => {
    const b = h("button", { type: "button", class: `small-btn ${extra}`, textContent: text, title, disabled });
    b.addEventListener("click", fn);
    return b;
  };
  const inline = (a: string, b: string): [number, number] => {
    const n = Math.min(a.length, b.length);
    let p = 0;
    while (p < n && a[p] === b[p]) p++;
    let q = 0;
    while (q < n - p && a[a.length - 1 - q] === b[b.length - 1 - q]) q++;
    return [p, q];
  };
  const textCell = (side: "left" | "right", idx: number | null, other: Ln | null, cls: string) => {
    if (idx == null) return [h("span", { class: "no" }), h("div", { class: "tx pad" })];
    const ln = state[side][idx];
    const cell = h("div", { class: "tx" });
    if (cls === "mod" && other && !ln.secret && !other.secret) {
      const [p, q] = inline(ln.t, other.t);
      const mid = ln.t.slice(p, ln.t.length - q);
      cell.append(ln.t.slice(0, p), mid ? h("mark", { textContent: mid }) : "", ln.t.slice(ln.t.length - q));
    } else cell.textContent = ln.t || " ";
    if (state.edit && writable[side] && !ln.secret) {
      cell.contentEditable = "plaintext-only";
      cell.spellcheck = false;
      cell.addEventListener("focus", () => (cell.dataset.before = ln.t));
      cell.addEventListener("blur", () => {
        const text = (cell.textContent ?? "").replace(/[\r\n]+/g, " ");
        if (text === (cell.dataset.before ?? ln.t) || text === ln.t) return;
        checkpoint();
        state[side][idx] = { t: text, k: text, src: null, secret: false };
        paint();
      });
    }
    return [h("span", { class: "no", textContent: String(idx + 1) }), cell];
  };
  const paint = (reveal = false) => {
    const aligned = alignLines(state.left, state.right);
    if (!aligned) {
      grid.replaceChildren(h("p", { class: "muted", textContent: "Dosyalar satır görünümü için çok büyük; anahtar görünümünü kullanın." }));
      return;
    }
    rows = aligned;
    hunks = [];
    for (let i = 0; i < rows.length; i++) {
      if (!rows[i].cls) continue;
      const start = i;
      while (i + 1 < rows.length && rows[i + 1].cls) i++;
      hunks.push({ s: start, e: i });
      for (let k = start; k <= i; k++) rows[k].h = hunks.length - 1;
    }
    if (state.cur >= hunks.length) state.cur = hunks.length - 1;
    const keep = new Uint8Array(rows.length);
    rows.forEach((r, i) => {
      if (r.cls) for (let k = Math.max(0, i - 3); k <= Math.min(rows.length - 1, i + 3); k++) keep[k] = 1;
    });
    const out: HTMLElement[] = [];
    for (let i = 0; i < rows.length; i++) {
      if (state.onlyDiffs && !keep[i] && !state.open.has(i)) {
        let j = i;
        while (j < rows.length && !keep[j]) j++;
        const start = i;
        const fold = h("div", { class: "mg-fold", textContent: `⋯ ${j - i} aynı satır gizlendi, göster`, title: "Bu bloğu aç" });
        fold.addEventListener("click", () => {
          // opening a block shows exactly its rows: remember them by index
          for (let k = start; k < j; k++) state.open.add(k);
          paint();
        });
        out.push(fold);
        i = j - 1;
        continue;
      }
      const r = rows[i];
      const first = !!r.cls && hunks[r.h].s === i;
      const multi = !!r.cls && hunks[r.h].e > hunks[r.h].s;
      const lt = r.l != null ? state.left[r.l] : null;
      const rt = r.r != null ? state.right[r.r] : null;
      const gut = h("div", { class: "gut" });
      if (r.cls) {
        const add = (text: string, title: string, fn: () => void, on: boolean) => gut.append(on ? btn(text, title, fn, "mg-b") : h("i"));
        add("⇐", "Bloğu sola kopyala", () => copyHunk(r.h, "left"), writable.left && first);
        add("‹", "Yalnız bu satırı sola kopyala", () => copyLine(i, "left"), writable.left && multi);
        add("›", "Yalnız bu satırı sağa kopyala", () => copyLine(i, "right"), writable.right && multi);
        add("⇒", "Bloğu sağa kopyala", () => copyHunk(r.h, "right"), writable.right && first);
      }
      const row = h("div", { class: `mg-row ${r.cls}${r.cls && r.h === state.cur ? " cur" : ""}` }, ...textCell("left", r.l, rt, r.cls), gut, ...textCell("right", r.r, lt, r.cls));
      if (first) row.dataset.hunk = String(r.h);
      out.push(row);
    }
    const head = (f: FileView, side: "left" | "right") => h("div", { class: "mg-h" }, h("b", { textContent: envLabel(o, f.env) }), f.reference ? h("span", { class: "muted small", textContent: ` ⎇ ${f.reference.name}` }) : null, !writable[side] ? h("span", { class: "pill", textContent: "salt okunur" }) : null, sideDirty(state, side) ? h("span", { class: "warn", textContent: " ● kaydedilmedi" }) : null);
    grid.replaceChildren(h("div", { class: "mg-row mg-head" }, head(d.left, "left"), h("div", { class: "gut" }), head(d.right, "right")), ...out);
    const total = rows.length || 1;
    map.replaceChildren(...hunks.map((hk, i) => {
      const s = h("span", { class: `${i === state.cur ? "cur" : ""}` });
      s.style.top = `${(hk.s / total) * 100}%`;
      s.style.height = `max(3px, ${((hk.e - hk.s + 1) / total) * 100}%)`;
      s.addEventListener("click", () => goto(i));
      return s;
    }));
    const dirty = (["left", "right"] as const).filter((s) => sideDirty(state, s));
    bar.replaceChildren(
      btn("▲", "Önceki fark (Alt+↑)", () => goto(state.cur - 1), "", !hunks.length),
      btn("▼", "Sonraki fark (Alt+↓)", () => goto(state.cur + 1), "", !hunks.length),
      h("span", { class: "muted small", textContent: hunks.length ? `${state.cur >= 0 ? state.cur + 1 : "–"} / ${hunks.length} fark` : "✓ Fark yok" }),
      btn("Tümü ⇒", "Soldaki dosyanın tamamını sağa kopyala", () => copyAll("right"), "", !writable.right || !hunks.length),
      btn("⇐ Tümü", "Sağdaki dosyanın tamamını sola kopyala", () => copyAll("left"), "", !writable.left || !hunks.length),
      btn("✎ Düzenle", "Satırları yerinde düzenle", () => {
        state.edit = !state.edit;
        paint();
      }, state.edit ? "on" : "", !writable.left && !writable.right),
      btn("≡ Aynı satırları gizle", "Değişmemiş satırları katla / hepsini göster (seçim hatırlanır)", () => {
        state.onlyDiffs = !state.onlyDiffs;
        state.open.clear();
        localStorage.setItem("ted.compare.hideSame", state.onlyDiffs ? "1" : "0");
        paint();
      }, state.onlyDiffs ? "on" : ""),
      btn("↶", "Geri al (Ctrl+Z)", undo, "", !state.undo.length),
      btn("↷", "Yinele (Ctrl+Y)", redo, "", !state.redo.length),
      h("span", { class: "grow" }),
      ...(dirty.length
        ? [
            btn("Taslağı at", "Kaydedilmemiş değişiklikleri at", () => {
              mergeDrafts.delete(key);
              void renderCompare();
            }),
            btn(`Kaydet${dirty.length > 1 ? " (2 dosya)" : ""}`, "Ctrl+S — önce yedek alınır, Geçmiş'ten geri alınır", () => void save(), "primary"),
          ]
        : []),
    );
    const cnt = (c: string) => rows.filter((r) => r.cls === c).length;
    status.textContent = `${state.left.length} / ${state.right.length} satır · − ${cnt("del")} yalnız solda · + ${cnt("add")} yalnız sağda · ~ ${cnt("mod")} farklı · Alt+↑↓ fark · Ctrl+Z/Y · Ctrl+S`;
    if (reveal) grid.querySelector<HTMLElement>(`[data-hunk="${state.cur}"]`)?.scrollIntoView({ block: "center" });
  };
  root.addEventListener("keydown", (e) => {
    if (e.target instanceof HTMLElement && e.target.isContentEditable) return;
    if (e.altKey && e.key === "ArrowDown") goto(state.cur + 1);
    else if (e.altKey && e.key === "ArrowUp") goto(state.cur - 1);
    else if (e.altKey && e.key === "ArrowRight" && state.cur >= 0 && writable.right) copyHunk(state.cur, "right");
    else if (e.altKey && e.key === "ArrowLeft" && state.cur >= 0 && writable.left) copyHunk(state.cur, "left");
    else if (e.ctrlKey && e.key.toLowerCase() === "z") undo();
    else if (e.ctrlKey && e.key.toLowerCase() === "y") redo();
    else if (e.ctrlKey && e.key.toLowerCase() === "s" && (sideDirty(state, "left") || sideDirty(state, "right"))) void save();
    else return;
    e.preventDefault();
  });
  // Both files live in one scrolling grid, so they always scroll together.
  root.append(bar, h("div", { class: "mg-wrap" }, scroll, map), status);
  paint();
  return root;
}

async function drawHistory(body: HTMLElement): Promise<void> {
  const list = await api<HistoryEntry[]>("/compare/history");
  if (list.length === 0) {
    body.replaceChildren(h("p", { class: "muted", textContent: "Henüz taşıma yapılmadı." }));
    return;
  }
  const message = h("div");
  body.replaceChildren(
    message,
    h(
      "table",
      {},
      h("thead", {}, h("tr", {}, ...["Zaman", "Servis", "Yön", "Anahtarlar", "Dosya", ""].map((t) => h("th", { textContent: t })))),
      h(
        "tbody",
        {},
        ...list.map((e) => {
          // Writes to one file are undone newest first.
          const newer = list.some((x) => x.file === e.file && !x.undone && x.id !== e.id && x.at > e.at);
          const undo = h("button", { type: "button", textContent: e.undone ? "Geri alındı" : "Geri al", disabled: e.undone || newer, title: newer ? "Bu dosyada daha yeni bir işlem var; önce onu geri alın" : "" });
          undo.addEventListener("click", async () => {
            undo.disabled = true;
            try {
              await api<HistoryEntry>(`/compare/history/${encodeURIComponent(e.id)}/undo`, { method: "POST" });
              cmp.overview = null;
              void renderCompare();
            } catch (error) {
              showError(message, error);
              message.scrollIntoView({ block: "center" });
              undo.disabled = false;
            }
          });
          return h(
            "tr",
            { class: e.undone ? "muted" : "" },
            h("td", { class: "nowrap", textContent: e.at.slice(0, 19).replace("T", " ") }),
            h("td", { textContent: e.service }),
            h("td", { class: "nowrap", textContent: `${envLabel(cmp.overview, e.from)} → ${envLabel(cmp.overview, e.to)}` }),
            h("td", {}, ...(e.keys.length ? e.keys.map((k) => h("div", { class: "mono small", textContent: `${k.action === "deleted" ? "− " : ""}${k.key}${k.edited ? " (düzenlendi)" : ""}` })) : [h("div", { class: "muted small", textContent: "satır görünümünden kayıt" })])),
            h("td", { class: "mono small path", textContent: e.file, title: e.file }),
            h("td", {}, undo),
          );
        }),
      ),
    ),
  );
}

async function drawExclusions(body: HTMLElement): Promise<void> {
  const list = await api<Exclusion[]>("/compare/exclusions");
  const shown = { count: 20 };
  const message = h("div");
  const tbody = h("tbody");
  const draw = () => {
    tbody.replaceChildren(
      ...list.slice(0, shown.count).map((e, i) => {
        const input = (name: "pattern" | "service" | "comparison" | "note", cls = "") => {
          const el = h("input", { class: cls, value: e[name] });
          el.addEventListener("input", () => (e[name] = el.value));
          return el;
        };
        const select = <K extends "kind" | "ignore">(name: K, options: [string, string][]) => {
          const el = h("select", {}, ...options.map(([v, t]) => h("option", { value: v, textContent: t })));
          el.value = e[name];
          el.addEventListener("change", () => ((e as Record<string, unknown>)[name] = el.value));
          return el;
        };
        const on = h("input", { type: "checkbox", checked: e.enabled });
        on.addEventListener("change", () => (e.enabled = on.checked));
        const del = h("button", { type: "button", class: "ghost", textContent: "Sil" });
        del.addEventListener("click", () => {
          list.splice(i, 1);
          draw();
        });
        return h("tr", {}, h("td", {}, on), h("td", {}, input("pattern", "mono grow")), h("td", {}, select("kind", [["glob", "glob"], ["regex", "regex"]])), h("td", {}, input("service")), h("td", {}, input("comparison")), h("td", {}, select("ignore", [["all", "tüm fark"], ["value", "yalnız değer"]])), h("td", {}, input("note")), h("td", {}, del));
      }),
    );
    more.hidden = list.length <= shown.count;
  };
  const more = h("button", { type: "button", textContent: "Daha fazla göster" });
  more.addEventListener("click", () => {
    shown.count += 20;
    draw();
  });
  const add = h("button", { type: "button", textContent: "Ekle" });
  add.addEventListener("click", () => {
    list.unshift({ id: "", pattern: "", kind: "glob", service: "*", comparison: "*", ignore: "all", note: "", enabled: true });
    draw();
  });
  const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
  save.addEventListener("click", async () => {
    save.disabled = true;
    try {
      const saved = await api<Exclusion[]>("/compare/exclusions", { method: "PUT", body: JSON.stringify(list.filter((e) => e.pattern.trim())) });
      list.splice(0, list.length, ...saved);
      cmp.overview = null;
      message.replaceChildren(h("p", { class: "ok", textContent: "Kaydedildi." }));
      draw();
    } catch (error) {
      showError(message, error);
    }
    save.disabled = false;
  });
  body.replaceChildren(
    h("p", { class: "muted small", textContent: "glob: ** her şey, * nokta hariç, ? tek karakter. regex anahtarla ya da 'anahtar: değer' ile eşleşir. Servis/karşılaştırma için * hepsi demek." }),
    h("div", { class: "bar" }, add, h("span", { class: "grow" }), save),
    message,
    h("table", {}, h("thead", {}, h("tr", {}, ...["Açık", "Desen", "Tür", "Servis", "Karşılaştırma", "Yok say", "Not", ""].map((t) => h("th", { textContent: t })))), tbody),
    more,
  );
  draw();
}

async function drawCompareSettings(body: HTMLElement): Promise<void> {
  type Cfg = { mask_secrets: boolean; backup: boolean; roots: Record<string, string>; environments: CmpEnv[]; comparisons: { left: string; right: string; file: string }[]; services: { id: string; label: string; enabled: boolean; vars: Record<string, string> }[] };
  const c = await api<Cfg>("/compare/config");
  const table = (head: string[], rows: (string | Node)[][]) =>
    h("table", {}, h("thead", {}, h("tr", {}, ...head.map((t) => h("th", { textContent: t })))), h("tbody", {}, ...rows.map((r) => h("tr", {}, ...r.map((v) => h("td", {}, v))))));
  body.replaceChildren(
    h("p", { class: "muted small", textContent: "Bu ayarlar ted.toml [compare] bölümünden okunur; değiştirip daemon'ı yeniden başlatın. İstisnalar ve geçmiş ekrandan yönetilir." }),
    h("p", {}, `Gizli değerleri maskele: ${c.mask_secrets ? "açık" : "kapalı"} · Yazmadan önce yedek: ${c.backup ? "açık" : "kapalı"}`),
    h("h3", { textContent: "Kökler" }),
    table(["Ad", "Klasör"], Object.entries(c.roots).map(([k, v]) => [`{${k}}`, v])),
    h("h3", { textContent: "Ortamlar" }),
    table(["Id", "Ad", "Tür", "LIVE", "Application", "Values"], c.environments.map((e) => [e.id, e.label, e.kind === "config" ? "config repo" : "kod repo", e.live ? "LIVE" : "", e.application, e.values])),
    h("h3", { textContent: "Karşılaştırmalar" }),
    table(["Sol", "Sağ", "Dosya"], c.comparisons.map((x) => [x.left, x.right, x.file ?? "application"])),
    h("h3", { textContent: "Servisler" }),
    table(["Id", "Ad", "Aktif", "Değişkenler"], c.services.map((s) => [s.id, s.label, s.enabled === false ? "pasif" : "aktif", Object.entries(s.vars ?? {}).map(([k, v]) => `${k}=${v}`).join(", ")])),
  );
}

// ---------- Story check (inside Compare) ----------

type StoryCommit = { id: string; message: string; author: string; timestamp: string; url: string; issue: string };
type StoryKeyRow = { key: string; change: string; base: string | null; story: string | null; envs: Record<string, string | null>; missing: string[] };
type StoryConfig = { service: string; code_env: string; branch: string | null; base: string | null; file: string | null; rows: StoryKeyRow[]; envs: string[]; note: string | null };
type StoryReport = {
  issue: Detail;
  repos: { repository: string; service: string | null; commits: StoryCommit[] }[];
  configs: StoryConfig[];
  warnings: string[];
};

const storyState = { key: "", report: null as StoryReport | null, selected: 0 };

async function drawStory(body: HTMLElement): Promise<void> {
  if (!cmp.overview) cmp.overview = await api<Overview>("/compare/overview").catch(() => null);
  const key = h("input", { value: storyState.key, placeholder: "PROJ-123", ariaLabel: "Story anahtarı", size: 14 });
  const run = h("button", { type: "button", class: "primary", textContent: "Kontrol et" });
  const info = h("span", { class: "muted small" });
  const out = h("div");
  body.replaceChildren(h("div", { class: "bar" }, key, run, info), out);

  const draw = () => {
    const r = storyState.report;
    if (!r) {
      out.replaceChildren(h("p", { class: "muted", textContent: "Bir story anahtarı girin: commit'ler, değişen repolar ve story'de eklenen/değişen config anahtarlarının ortamlarda olup olmadığı gösterilir." }));
      return;
    }
    const subs = r.issue.subtasks ?? [];
    const openSubs = subs.filter((s) => !/done|closed|resolved|kapalı|tamam/i.test(s.status ?? ""));
    info.replaceChildren(`${r.issue.summary ?? ""} · `, pill(r.issue.status), ` · ${subs.length} sub-task · ${r.repos.length} repo`);
    const commits = r.repos.reduce((n, x) => n + x.commits.length, 0);
    const keyRows = r.configs.reduce((n, c) => n + c.rows.length, 0);
    const missing = r.configs.reduce((n, c) => n + c.rows.filter((x) => x.missing.length).length, 0);
    type Item = { title: string; sub: string; badge: [string, string]; draw: () => (Node | string)[] };
    const items: Item[] = [
      ...r.repos.map((repo): Item => ({
        title: repo.repository,
        sub: `${repo.commits.length} commit${repo.service ? ` · servis ${repo.service}` : ""}`,
        badge: ["", repo.service ? "config izleniyor" : "repo"],
        draw: () => [
          h("h2", { textContent: repo.repository }),
          h("h3", { textContent: "Commit'ler" }),
          ...repo.commits.map((c) =>
            h("div", { class: "mono small" }, h("a", { href: c.url, target: "_blank", rel: "noreferrer", textContent: c.id.slice(0, 10) }), ` ${c.issue} · ${c.author} · ${c.timestamp.slice(0, 16).replace("T", " ")} · ${c.message}`),
          ),
        ],
      })),
      ...r.configs.map((c): Item => {
        const miss = c.rows.filter((x) => x.missing.length).length;
        return {
          title: `Config: ${c.service}`,
          sub: c.note ?? `${c.file ?? ""} · ${c.rows.length} anahtar · ${c.branch ?? ""}`,
          badge: c.note ? ["failed", "kontrol edilemedi"] : miss ? ["failed", `${miss} anahtar ortamda eksik`] : ["done", "tamam"],
          draw: () => {
            const open = h("button", { type: "button", textContent: "Karşılaştır ekranında aç" });
            const firstCmp = cmp.overview?.comparisons.find((x) => x.left === c.code_env && x.file === "application");
            open.disabled = !firstCmp;
            open.addEventListener("click", () => firstCmp && openDiff(c.service, firstCmp.id));
            const copy = h("button", { type: "button", textContent: "Raporu kopyala" });
            const text = [`${r.issue.key} ${c.service} config kontrolü (${c.branch} ← ${c.base})`, ...c.rows.map((x) => `- ${x.key} (${x.change})${x.missing.length ? `: ${x.change === "removed" ? "hâlâ var" : "eksik"} → ${x.missing.map((e) => envLabel(cmp.overview, e)).join(", ")}` : ": tamam"}`)].join("\n");
            copy.addEventListener("click", () => void copyText(text, copy));
            return compact([
              h("h2", { textContent: `Config: ${c.service}` }),
              h("div", { class: "meta" }, h("span", { class: "mono", textContent: c.file ?? "" }), c.branch ? h("span", { textContent: `⎇ ${c.branch}` }) : null, c.base ? h("span", { textContent: `base: ${c.base}` }) : null),
              c.note ? h("p", { class: "warn", textContent: c.note }) : null,
              c.rows.length === 0 && !c.note ? h("p", { class: "muted", textContent: "Story'de config anahtarı eklenmemiş veya değişmemiş." }) : null,
              c.rows.length > 0 &&
                h(
                  "table",
                  { class: "diff" },
                  h("thead", {}, h("tr", {}, ...["Anahtar", "base", "story", ...c.envs.map((e) => envLabel(cmp.overview, e))].map((t) => h("th", { textContent: t })))),
                  h(
                    "tbody",
                    {},
                    ...c.rows.map((x) =>
                      h(
                        "tr",
                        { class: `st-${x.change === "added" ? "added" : x.change === "removed" ? "removed" : "changed"}` },
                        h("td", { class: "mono key", textContent: `${x.change === "removed" ? "− " : x.change === "added" ? "+ " : "~ "}${x.key}` }),
                        h("td", { class: "val", textContent: x.base ?? "—" }),
                        h("td", { class: "val", textContent: x.story ?? "—" }),
                        ...c.envs.map((e) => {
                          const v = x.envs[e];
                          const bad = x.missing.includes(e);
                          return h("td", { class: `val${bad ? " error" : ""}`, textContent: v ?? (bad ? "eksik" : "—") });
                        }),
                      ),
                    ),
                  ),
                ),
              h("div", { class: "bar" }, copy, h("span", { class: "grow" }), open),
            ]);
          },
        };
      }),
      {
        title: "Sub-task'lar",
        sub: subs.map((s) => `${s.key} ${s.status ?? ""}`).join(" · ") || "yok",
        badge: openSubs.length ? ["indeterminate", `${openSubs.length} açık`] : ["done", "hepsi kapalı"],
        draw: () => [
          h("h2", { textContent: "Sub-task'lar" }),
          h("table", {}, ...subs.map((s) => h("tr", {}, h("td", { class: "key", textContent: s.key }), h("td", { textContent: s.summary ?? "" }), h("td", {}, pill(s.status))))),
        ],
      },
    ];
    const list = h("div", { class: "list" });
    const panel = h("div", { class: "panel" });
    const select = (i: number) => {
      storyState.selected = i;
      list.querySelectorAll(".row").forEach((el, j) => el.classList.toggle("selected", i === j));
      panel.replaceChildren(...items[i].draw());
    };
    list.replaceChildren(
      ...items.map((it, i) => {
        const title = h("b", { textContent: it.title });
        const sub = h("span", { class: "sub", textContent: it.sub });
        title.style.gridColumn = "1 / 3";
        sub.style.gridColumn = "1 / 4";
        const row = h("div", { class: "row", tabIndex: 0 }, title, pill(it.badge[1], it.badge[0]), sub);
        row.addEventListener("click", () => select(i));
        row.addEventListener("keydown", (e) => {
          if (e.key === "Enter") select(i);
        });
        return row;
      }),
    );
    const card = (n: number, label: string, bad = false) => h("div", { class: `kpi${bad ? " bad" : ""}` }, h("b", { textContent: String(n) }), h("span", { textContent: label }));
    out.replaceChildren(
      ...r.warnings.map((w) => h("p", { class: "warn", textContent: w })),
      h("div", { class: "kpis" }, card(r.repos.length, "repo değişti"), card(commits, "commit"), card(keyRows, "config anahtarı eklendi/değişti"), card(missing, "ortamda eksik", missing > 0)),
      adjustableSplit("story-compare","split",list,panel,0.40),
    );
    const preferred = items.findIndex((it) => it.title.startsWith("Config:"));
    select(Math.min(storyState.selected || Math.max(preferred, 0), items.length - 1));
  };

  const go = async () => {
    const k = key.value.trim().toUpperCase();
    if (!/^[A-Z][A-Z0-9]*-\d+$/.test(k)) {
      key.focus();
      return;
    }
    storyState.key = k;
    storyState.selected = 0;
    run.disabled = true;
    run.textContent = "Kontrol ediliyor…";
    try {
      storyState.report = await api<StoryReport>(`/compare/story/${encodeURIComponent(k)}`);
      draw();
    } catch (error) {
      showError(out, error);
    } finally {
      run.disabled = false;
      run.textContent = "Kontrol et";
    }
  };
  run.addEventListener("click", () => void go());
  key.addEventListener("keydown", (e) => {
    if (e.key === "Enter") void go();
  });
  draw();
  if (storyState.key && !storyState.report) void go();
}

// ---------- PRs ----------

type ReviewStatus = "approved" | "needs_work" | "waiting" | "unknown";
type ReviewPerson = { name: string; status: ReviewStatus; is_me: boolean; assigned: boolean };
type PrItem = { group: string; project: string; repo: string; id: number; title: string; from: string; to: string; author: string; updated: number; issue: string | null; approvals: number; reviewers: number; reviewers_known: boolean; review_people: ReviewPerson[]; my_review: ReviewStatus | null; approval_source?: "automatic"|"historical_automatic"|"manual"|"unknown"|null; url: string };
type PrDetail = {
  item: PrItem;
  description: string;
  state: string;
  head: string;
  files: [string, string][];
  builds: [string, string, string][];
  sonar: { applies: boolean; project: string; branch: string; status: string | null; error: string | null } | null;
  config_files: string[];
  can_approve: boolean;
  can_draft: boolean;
};
type DiffLine = { kind: string; text: string; line: number };
type FileDiff = { path: string; hunks: DiffLine[][] };
type ReviewDraft = { severity: string; path: string; line: number; text: string; published: boolean };
type Drafts = { head: string; drafts: ReviewDraft[] };
type PublicationPreview = { project: string; repo: string; pr: number; head: string; target: string; indexes: number[]; expected: string; comments: { index: number; text: string; path: string; line: number; line_type: string }[] };
type ReviewTask = { id: string; status: "waiting" | "done"; drafts: number; dir: string; head?: string; last_errors: string[] };

type GateItem = {
  project: string; repo: string; id: number; title: string; author: string; from: string; to: string; url: string;
  rule: string | null; status: "approved" | "waiting" | "would_approve" | "review" | "skipped" | "failed"; message: string; approved_at: string | null;
};
type GateHistory = { at: string; repo: string; id: number; title: string; to: string; approved: boolean; message: string; source?:string|null };
type Gate = {
  available: boolean; on: boolean; interval_minutes: number; error: string | null;
  schedule?: { workdays: number[]; start: string; end: string; allowed_now: boolean };
  rules: {
    id: string; target_pattern: string; source_pattern?: string | null; decision: string;
    limits?: { max_files?: number | null; max_changed_lines?: number | null } | null;
    comment?: { author_pattern: string; text_pattern: string } | null;
  }[];
  state: { checked_at: string | null; items: GateItem[]; history: GateHistory[] };
};

const GATE_STATUS: Record<GateItem["status"], [string, string]> = {
  approved: ["Onaylandı", "done"],
  waiting: ["Bekliyor", ""],
  would_approve: ["Onaylanacak", ""],
  review: ["Review", ""],
  skipped: ["Atlandı", ""],
  failed: ["Hata", "failed"],
};

/// Auto-approve panel on the PR screen: switch, rules, last run and history.
async function drawGate(box: HTMLElement): Promise<void> {
  const gate = await api<Gate>("/pr-gate").catch(() => null);
  if (!gate || !gate.available) {
    box.replaceChildren();
    return;
  }
  const box_ = h("input", { type: "checkbox", checked: gate.on });
  box_.addEventListener("change", async () => {
    box_.disabled = true;
    try {
      const s = await api<Settings>("/settings");
      await api<Settings>("/settings", { method: "PUT", body: JSON.stringify({ ...s, pr_gate: box_.checked }) });
    } catch (error) {
      box_.checked = !box_.checked;
      showError(box, error);
    }
    box_.disabled = false;
  });
  const run = h("button", { type: "button", textContent: "Şimdi kontrol et" });
  run.addEventListener("click", async () => {
    run.disabled = true;
    run.textContent = "Kontrol ediliyor…";
    try {
      await api<Gate>("/pr-gate/run", { method: "POST" });
      await drawGate(box);
    } catch (error) {
      showError(box, error);
      run.disabled = false;
      run.textContent = "Şimdi kontrol et";
    }
  });
  const ruleText = (r: Gate["rules"][number]) =>
    [
      `hedef ${r.target_pattern}`,
      r.source_pattern ? `kaynak ${r.source_pattern}` : "",
      r.comment ? `${r.comment.author_pattern} yorumu ${r.comment.text_pattern}` : "",
      r.limits?.max_files != null ? `≤${r.limits.max_files} dosya` : "",
      r.limits?.max_changed_lines != null ? `≤${r.limits.max_changed_lines} satır` : "",
    ]
      .filter(Boolean)
      .join(", ");
  const schedule = gate.schedule;
  const dayLabels = ["", "Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];
  const window = schedule ? `${schedule.workdays.map(d => dayLabels[d] ?? "?").join(", ")} · ${schedule.start}–${schedule.end === "24:00" ? "00:00 (gece)" : schedule.end} · yerel saat` : "";
  const rules = gate.rules.filter((r) => r.decision === "auto_approve").map((r) => r.id).join(", ");
  const ruleList = h(
    "ol",
    { class: "small" },
    ...gate.rules.map((r) => h("li", {}, h("b", { textContent: r.id }), ` → ${r.decision === "auto_approve" ? "otomatik onay" : "review"}: ${ruleText(r)}`)),
  );
  const checked = gate.state.checked_at ? `son kontrol ${ago(Date.parse(gate.state.checked_at))} önce` : "henüz kontrol edilmedi";
  const items = gate.state.items.filter((i) => i.status !== "approved" || i.approved_at);
  const today = new Date().toDateString();
  const approvedToday = gate.state.history.filter((x) => x.source!=="manual" && x.approved && new Date(x.at).toDateString() === today).length;
  const rows = items.map((i) =>
    h(
      "div",
      { class: "row" },
      h("span", { class: "key", textContent: `#${i.id}` }),
      h("span", { textContent: i.title }),
      pill(GATE_STATUS[i.status][0], GATE_STATUS[i.status][1]),
      h("span", { class: "sub", textContent: `${i.repo} · ${i.author} · ${i.from} → ${i.to}${i.message ? ` · ${i.message}` : ""}` }),
    ),
  );
  const history = gate.state.history.filter(x=>x.source!=="manual"&&x.source!=="observed").slice(0, 30).map((x) =>
    h(
      "div",
      { class: "row" },
      h("span", { class: "key", textContent: `#${x.id}` }),
      h("span", { textContent: `${x.repo}: ${x.title}` }),
      pill(x.approved ? "Onaylandı" : "Onaylanmadı", x.approved ? "done" : "failed"),
      h("span", { class: "sub", textContent: `${ago(Date.parse(x.at))} önce · → ${x.to}${x.approved ? "" : ` · ${x.message}`}` }),
    ),
  );
  box.replaceChildren(
    h(
      "details",
      { class: "gate" },
      h(
        "summary",
        {},
        h("b", { textContent: "Otomatik onay " }),
        h("span", { class: "muted small", textContent: `${gate.on ? "açık" : "kapalı"} · ${rules} · ${checked} · bugün ${approvedToday} onay` }),
      ),
      h("div", { class: "bar" }, h("label", { class: "toggle" }, box_, ` Her ${gate.interval_minutes} dk'da kurala uyan PR'ları onayla`), h("span", { class: "grow" }), run),
      schedule ? h("p", { class: "muted small", textContent: window + (schedule.allowed_now ? " · zaman aralığı açık" : " · zaman aralığı dışında, otomatik onay duraklatıldı") + ". Tekil manuel PR onayı her zaman kullanılabilir." }) : null,
      gate.error ? h("p", { class: "error", textContent: gate.error }) : null,
      h("details", {}, h("summary", { class: "small", textContent: "Kurallar (ilk eşleşen kazanır)" }), ruleList),
      h("p", { class: "muted small", textContent: "radar onaydan önce PR'ın açık, taslak olmadığını, sizin açmadığınızı, conflict olmadığını ve build'lerin geçtiğini kontrol eder; geçmeyenler sonraki kontrolde tekrar denenir. Yorum yazılmaz, decline yapılmaz." }),
      h("div", { class: "list" }, ...(rows.length ? rows : [h("p", { class: "muted pad", textContent: "Kurala uyan açık PR yok." })])),
      history.length ? h("details", {}, h("summary", { textContent: "Onay geçmişi" }), h("div", { class: "list" }, ...history)) : null,
    ),
  );
}

const REVIEW_GROUPS = ["Benden review bekleyen", "Onayladıklarım", "Benim açtıklarım"];
const REVIEW_LABEL: Record<ReviewStatus, [string, string]> = {
  approved: ["Onayladı", "done"],
  needs_work: ["Değişiklik istedi", "failed"],
  waiting: ["Bekliyor", ""],
  unknown: ["Durum bilinmiyor", ""],
};

function approvalPill(p: PrItem): HTMLElement {
  return p.reviewers_known
    ? pill(`Onay ${p.approvals}/${p.reviewers}`, p.reviewers > 0 && p.approvals === p.reviewers ? "done" : "")
    : pill("Onay bilgisi yok");
}

function myApprovalText(p:PrItem):string {
  switch(p.approval_source){
    case "automatic":return "✓ Otomatik onaylandı";
    case "historical_automatic":return "✓ Otomatik onay kaydı var";
    case "manual":return "✓ Sen onayladın";
    default:return "✓ Hesabın onaylı";
  }
}
function myApprovalTitle(p:PrItem):string { return p.approval_source==="historical_automatic"?"Hangar geçmişinde otomatik onay var; son commit’in onay kaynağı kesin doğrulanmadı.":p.approval_source==="unknown"||!p.approval_source?"Bitbucket hesabın onaylı; onay yöntemi bilinmiyor.":""; }
function reviewerNames(p: PrItem): string {
  const approved = (p.review_people ?? []).filter(r => r.status === "approved");
  return approved.map(r => r.is_me ? `${r.name} (Sen)` : r.name).join(", ");
}

function reviewSummary(p: PrItem): HTMLElement {
  const people = p.review_people ?? [];
  const ordered = [...people].sort((a, b) => Number(b.is_me) - Number(a.is_me) || Number(b.status === "approved") - Number(a.status === "approved"));
  const entries = ordered.map(r => {
    const [label, kind] = REVIEW_LABEL[r.status];
    return h("li", { class: "pr-person" },
      h("span", { class: "pr-person-name", textContent: r.name }),
      r.is_me ? pill("Sen", "indeterminate") : null,
      !r.assigned ? h("span", { class: "muted small", textContent: "Katılımcı" }) : null,
      pill(label, kind));
  });
  return h("section", { class: "pr-reviewers", ariaLabel: "Review durumu" },
    h("div", { class: "pr-reviewers-header" },
      h("h3", { textContent: "Reviewer’lar" }), approvalPill(p)),
    p.my_review === "approved" ? h("p", { class: "pr-self-approved", title:myApprovalTitle(p), textContent: myApprovalText(p) }) : null,
    entries.length ? h("ul", { class: "pr-people" }, ...entries) :
      h("p", { class: "muted small", textContent: p.reviewers_known ? "Atanmış reviewer yok." : "Bitbucket reviewer bilgisi göndermedi." }),
    p.my_review == null && p.group !== "Benim açtıklarım"
      ? h("p", { class: "muted small", textContent: "Kendi durumun belirlenemediğinde Ayarlar’daki Bitbucket kullanıcı adını kontrol et." }) : null);
}

const prState = { list: [] as PrItem[], group: "", find: "", selected: "" };

function ago(ms: number): string {
  if (!ms) return "";
  const m = Math.round((Date.now() - ms) / 60000);
  return m < 60 ? `${m} dk` : m < 1440 ? `${Math.round(m / 60)} sa` : `${Math.round(m / 1440)} gün`;
}

async function renderPrs(): Promise<void> {
  if(activeScreen!=='prs')return;
  const target=view;
  const list = h("div", { class: "list" }, h("p", { class: "muted pad", textContent: "Yükleniyor…" }));
  const panel = h("div", { class: "panel" }, h("p", { class: "muted", textContent: "Detay için bir PR seçin." }));
  const chips = h("span", { class: "bar inline" });
  const find = h("input", { class: "grow", type: "search", value: prState.find, placeholder: "Repo, başlık, Jira veya reviewer ara", ariaLabel: "PR ara" });
  const refresh = h("button", { type: "button", textContent: "Yenile" });
  const gateBox = h("div", {});
  const split=adjustableSplit("prs","split",list,panel,0.40);
  split.classList.toggle("no-selection",!prState.selected);
  void drawGate(gateBox);
  target.replaceChildren(
    gateBox,
    h("p", { class: "muted small", textContent: "Sonar pipeline'da yalnız release branch'lerinde çalışır: PR için \"geçti\" denmez, hedef release branch'in son analizi bilgi olarak gösterilir." }),
    h("div", { class: "bar" }, chips, find, refresh),
    split,
  );
  const key = (p: PrItem) => `${p.project}/${p.repo}/${p.id}`;
  const draw = () => {
    const groups = REVIEW_GROUPS;
    chips.replaceChildren(
      ...["", ...groups].map((g) => {
        const n = prState.list.filter((p) => !g || p.group === g).length;
        const b = h("button", { type: "button", class: `chip${prState.group === g ? " on" : ""}` }, `${g || "Hepsi"} `, h("span", { class: "muted", textContent: String(n) }));
        b.addEventListener("click", () => {
          prState.group = g;
          draw();
        });
        return b;
      }),
    );
    const q = prState.find.trim().toLowerCase();
    const shown = prState.list.filter((p) => (!prState.group || p.group === prState.group) && (!q || [p.repo, p.title, p.issue ?? "", p.author, ...(p.review_people ?? []).map(r => r.name)].some((v) => v.toLowerCase().includes(q))));
    let last = "";
    const rows: HTMLElement[] = [];
    for (const p of shown) {
      if (p.group !== last) {
        rows.push(h("div", { class: "grp", textContent: p.group }));
        last = p.group;
      }
      const row = h(
        "div",
        { class: `row pr-row${key(p) === prState.selected ? " selected" : ""}`, tabIndex: 0 },
        h("span", { class: "key", textContent: `#${p.id}` }),
        h("span", { class: "pr-title", textContent: p.title }),
        approvalPill(p),
        h("span", { class: "sub", textContent: `${p.repo} · ${p.author} · ${ago(p.updated)} önce · ${p.from} → ${p.to}` }),
        h("div", { class: "pr-list-review" },
          p.my_review === "approved" ? h("span",{title:myApprovalTitle(p)},pill(myApprovalText(p), "done")) : null,
          p.my_review === "needs_work" ? pill("Değişiklik istedin", "failed") : null,
          h("span", { class: "muted small", textContent: reviewerNames(p) ? `Onaylayan: ${reviewerNames(p)}` : p.reviewers_known ? "Henüz onaylayan yok" : "Review bilgisi yok" })),
      );
      const open = () => {
        prState.selected = key(p);
        split.classList.remove("no-selection");
        draw();
        void showPr(panel, p, () => load(true));
      };
      row.addEventListener("click", open);
      row.addEventListener("keydown", (e) => {
        if (e.key === "Enter") open();
      });
      rows.push(row);
    }
    list.replaceChildren(...(rows.length ? rows : [h("p", { class: "muted pad", textContent: "PR yok." })]));
  };
  find.addEventListener("input", () => {
    prState.find = find.value;
    draw();
  });
  const load = async (fresh = false) => {
    refresh.disabled = true;
    try {
      prState.list = await api<PrItem[]>(fresh ? "/prs?refresh=1" : "/prs");
      draw();
      const sel = prState.list.find((p) => key(p) === prState.selected);
      if (sel) {split.classList.remove("no-selection");void showPr(panel, sel, () => load(true), fresh);}
      else {
        prState.selected = "";
        split.classList.add("no-selection");
        panel.dataset.prRequest = "";
        panel.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir PR seçin." }));
      }
    } catch (error) {
      showError(list, error);
    }
    refresh.disabled = false;
  };
  refresh.addEventListener("click", () => void load(true));
  await load();
}

function buildPill(builds: [string, string, string][]): HTMLElement {
  if (builds.length === 0) return pill("Build: yok");
  const states = builds.map((b) => b[1]);
  if (states.some((s) => s === "FAILED" || s === "ERROR")) return pill("Build: kırık", "failed");
  if (states.some((s) => s === "INPROGRESS")) return pill("Build: çalışıyor", "indeterminate");
  return pill("Build: geçti", "done");
}

function sonarPill(s: PrDetail["sonar"]): HTMLElement | null {
  if (!s) return null;
  if (!s.applies) {
    const p = pill("Sonar: bu hedefte çalışmaz");
    p.title = "Pipeline Sonar'ı yalnız release branch'lerinde çalıştırır";
    return p;
  }
  const status = s.error ? "okunamadı" : s.status === "OK" ? "temiz" : s.status ? `${s.status}` : "analiz yok";
  const p = pill(`Sonar · ${s.branch} son analiz: ${status}`, s.status === "OK" ? "" : s.status ? "failed" : "");
  p.title = `PR'ın değil, hedef release branch'in son analizi (${s.project})${s.error ? ` · ${s.error}` : ""}`;
  return p;
}

let prRequest = 0;
async function showPr(panel: HTMLElement, p: PrItem, refreshList: () => Promise<void>, fresh = false): Promise<void> {
  const request = String(++prRequest);
  panel.dataset.prRequest = request;
  const base = `/prs/${encodeURIComponent(p.project)}/${encodeURIComponent(p.repo)}/${p.id}`;
  panel.replaceChildren(h("p", { class: "muted", textContent: `#${p.id} yükleniyor…` }));
  let d: PrDetail;
  try {
    d = await api<PrDetail>(fresh ? `${base}?refresh=1` : base);
  } catch (error) {
    if (panel.dataset.prRequest === request) showError(panel, error);
    return;
  }
  if (panel.dataset.prRequest !== request) return;
  const diffBox = h("div", { class: "prdiff" }, h("p", { class: "muted", textContent: "Diff yükleniyor…" }));
  const draftBox = h("div");
  const note = h("div", { ariaLive: "polite" });
  const story = h("a", { href: "#", textContent: "Story kontrolünde aç" });
  story.addEventListener("click", (e) => {
    e.preventDefault();
    storyState.key = d.item.issue ?? p.issue ?? "";
    storyState.report = null;
    cmp.tab = "story";
    show("compare");
  });
  const approve = h("button", { type: "button", textContent: "Onayla" });
  approve.hidden = !d.can_approve;
  approve.addEventListener("click", async () => {
    approve.disabled = true;
    note.textContent = "Onay önkontrolü yapılıyor…";
    const current = () => activeScreen === "prs" && panel.isConnected && panel.dataset.prRequest === request;
    try {
      const preview = await api<{
        identity:{project:string;repo:string;pr:number;actor:string;from:string;to:string;source:string;target:string};
        validation:{checks?:{name:string;status:string;detail:string}[]};
        eligible:boolean;already_approved:boolean;revision_verified:boolean;expected:string;message?:string
      }>(`${base}/approve-preview`);
      if (!current()) return;
      if (!preview.eligible) {
        // Build/merge warnings are advisory for manual review; the exact
        // backend identity/reviewer rejection—not a generic message—is useful.
        const failed=(preview.validation.checks??[]).filter(c=>c.status==="fail"&&c.name!=="builds"&&c.name!=="merge").map(c=>c.detail);
        const reason=failed.filter(v=>typeof v==="string"&&v.trim().length>0);
        showError(note, new Error("Onay gönderilmedi. "+(reason.length?[...new Set(reason)].join(" · "):
          (preview.message?preview.message+" · ":"")+"Radar bağlantısını ve Ayarlar’daki Bitbucket kullanıcı adını kontrol edip PR'ı yenileyin.")));
        return;
      }
      if (preview.already_approved) { note.textContent="Bitbucket onayı gözlemlendi; yeni onay gönderilmedi."; return; }
      const i = preview.identity;
      const checks=(preview.validation.checks??[]).map(c=>`${c.name}: ${c.status} · ${c.detail}`).join("\n");
      if (!confirm(`Bitbucket manuel onay (merge yok)\n${i.project}/${i.repo} #${i.pr} · ${i.actor}\n${i.from}: ${i.source}\n${i.to}: ${i.target}\n${checks}\nBu kesin revizyonu onaylıyor musun?`)) {
        note.textContent = "Onay iptal edildi; Bitbucket'a gönderilmedi.";
        return;
      }
      if (!current()) return;
      const result=await api<{approved:boolean;dispatched?:boolean;revision_verified?:boolean;message?:string}>(`${base}/approve`, { method: "POST", headers:{"content-type":"application/json"},body:JSON.stringify({expected:preview.expected,confirmed:true}) });
      if (!current()) return;
      if (result.dispatched===true) {
        note.textContent=result.revision_verified?"Onay gönderildi":"Onay gönderimi doğrulandı; revizyon kanıtı eksik";
        await refreshList();
      } else {
        // Keep the rejection/observation visible; a refresh previously erased it.
        note.textContent=result.message??"Yeni onay gönderilmedi";
      }
    } catch (error) {
      if (current()) showError(note, error);
    } finally { approve.disabled = false; }
  });
  panel.replaceChildren(
    ...compact([
      h("h2", { textContent: d.item.title || p.title }),
      h("div", { class: "meta" }, h("span", { textContent: `${p.repo} #${p.id}` }), h("span", { class: "mono", textContent: `${p.from} → ${p.to}` }), (d.item.issue ?? p.issue) ? h("span", { textContent: `Story ${d.item.issue ?? p.issue}` }) : null, p.url ? h("a", { href: p.url, target: "_blank", rel: "noreferrer", textContent: "Bitbucket'ta aç" }) : null),
      h("div", { class: "bar checks-row" }, buildPill(d.builds), sonarPill(d.sonar), d.config_files.length ? pill("Kural: config değişikliği", "indeterminate") : pill("Kurallar: tamam", "done"), approvalPill(d.item)),
      reviewSummary({ ...d.item, group: p.group }),
      d.can_approve && h("section", { class: "pr-reviewers", ariaLabel: "Manuel PR onayı" },
        h("div", { class: "pr-reviewers-header" }, h("h3", { textContent: "Manuel onay" }), approve),
        h("p", { class: "muted small", textContent: "Yorum veya review taslağı gerekmez. Yalnız Bitbucket onayı verir; merge yapmaz." }),
        note),
      d.config_files.length > 0 && h("p", { class: "warn" }, `Config dosyası değişti (${d.config_files.join(", ")}); ortam config'lerini kontrol edin. `, (d.item.issue ?? p.issue) ? story : null),
      d.description && h("details", {}, h("summary", { textContent: "Açıklama" }), h("div", { class: "desc", textContent: d.description })),
      h("h3", { textContent: `Değişen dosyalar (${d.files.length})` }),
      diffBox,
      h("h3", { textContent: "Review taslağı" }),
      draftBox,
    ]),
  );
  void loadDiff(base, diffBox);
  void drawDrafts(base, d, draftBox);
}

let diffHide: Promise<RegExp | null> | null = null;
function diffHidePattern(): Promise<RegExp | null> {
  diffHide ??= api<{ pattern: string }>("/prs-diff-filter")
    .then((r) => (r.pattern ? new RegExp(r.pattern) : null))
    .catch(() => null);
  return diffHide;
}

async function loadDiff(base: string, box: HTMLElement): Promise<void> {
  try {
    const all = await api<FileDiff[]>(`${base}/diff`);
    if (all.length === 0) {
      box.replaceChildren(h("p", { class: "muted", textContent: "Diff boş." }));
      return;
    }
    // Test files (configurable `[prs] diff_hide_pattern`) are hidden until asked for.
    const hide = await diffHidePattern();
    const hidden = hide ? all.filter((f) => hide.test(f.path)).length : 0;
    const showAll = h("input", { type: "checkbox", id: `all-${Math.random().toString(36).slice(2)}` });
    const toggle = h("label", { class: "muted small" }, showAll, ` Test dosyalarını da göster (${hidden} gizli)`);
    let files = hide && hidden < all.length ? all.filter((f) => !hide.test(f.path)) : all;
    let sel = 0;
    const listEl = h("div", { class: "flist" });
    const code = h("div", { class: "lines" });
    const draw = () => {
      listEl.replaceChildren(
        ...files.map((f, i) => {
          const el = h("div", { class: i === sel ? "sel" : "", textContent: f.path.split("/").pop() ?? f.path, title: f.path, tabIndex: 0 });
          const select = () => { sel = i; draw(); (listEl.children[i] as HTMLElement | undefined)?.focus(); };
          el.setAttribute("role", "button");
          el.setAttribute("aria-pressed", String(i === sel));
          el.addEventListener("click", select);
          el.addEventListener("keydown", (event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); select(); } });
          return el;
        }),
      );
      code.replaceChildren(
        h("div", { class: "ln hunk" }, h("span", { class: "no" }), h("span", { textContent: files[sel].path })),
        ...files[sel].hunks.flatMap((hunk) => [
          h("div", { class: "ln hunk" }, h("span", { class: "no", textContent: "…" }), h("span", { textContent: "" })),
          ...hunk.map((l) => h("div", { class: `ln ${l.kind === "+" ? "st-added" : l.kind === "-" ? "st-removed" : ""}` }, h("span", { class: "no", textContent: String(l.line) }), h("span", { textContent: `${l.kind} ${l.text}` }))),
        ]),
      );
    };
    showAll.addEventListener("change", () => {
      files = hide && !showAll.checked && hidden < all.length ? all.filter((f) => !hide.test(f.path)) : all;
      sel = 0;
      draw();
    });
    draw();
    box.replaceChildren(...compact([hidden > 0 && toggle, adjustableSplit("pr-diff","difflayout",listEl,code,0.27)]));
  } catch (error) {
    showError(box, error);
  }
}

async function drawDrafts(base: string, d: PrDetail, box: HTMLElement): Promise<void> {
  let drafts: Drafts;
  try {
    drafts = await api<Drafts>(`${base}/drafts`);
  } catch (error) {
    showError(box, error);
    return;
  }
  const msg = h("div");
  let previewVersion = 0, previewVisible = false;
  const invalidatePreview = () => { previewVersion++; if (previewVisible) { msg.replaceChildren(); previewVisible = false; } };
  const taskBox = h("div", { class: "small" });
  const showTask = (t: ReviewTask | null) => {
    if (!t) { taskDir = ""; return taskBox.replaceChildren(); }
    taskDir = t.dir;
    if ((window as Window & {__TED_DESKTOP__?:boolean}).__TED_DESKTOP__) {
      const open = h("button",{type:"button",class:"primary",textContent:"Claude’da incele",title:"Bu görevin ayrı Claude oturumu terminal panelinde açılır; başlatmayı orada onayla."});
      open.addEventListener("click",()=>{openNativeTerminal("/__ted_terminal?review="+encodeURIComponent(t.id));});
      taskButtons.replaceChildren(open,h("span",{class:"muted",textContent:"Aynı göreve özel Claude oturumu; yorumlar yalnız yerel taslak olarak kaydedilir."}));
    } else {
      taskButtons.replaceChildren(h("span",{class:"muted",textContent:"Claude oturumunu Hangar masaüstünden açabilir veya bu görev klasöründe harici ajan çalıştırabilirsin."}));
    }
    const waiting = t.status === "waiting";
    taskBox.replaceChildren(
      h("p", { class: waiting ? "warn" : "muted", textContent: waiting ? "Ajan sonucu bekleniyor. Harici ajan TASK.md'yi okuyup result.json yazar ve `ted review submit` çalıştırır." : `Son istek tamamlandı (${t.drafts} taslak).` }),
      h("p", { class: "mono", textContent: t.dir }),
      ...(waiting ? [h("p", { class: "mono", textContent: `ted review --config <ted.toml> submit ${t.id}` })] : []),
      ...(t.head && t.head!==d.head ? [h("p",{class:"warn",textContent:"Bu inceleme görevi eski bir PR commit’ine ait; güncel inceleme için yeniden taslak iste."})] : []),
      taskButtons,
      agentBox,
      ...t.last_errors.map((e) => h("p", { class: "error", textContent: e })),
    );
  };
  const agentBox = h("div");
  const showRun = (run: AgentRun) => agentBox.replaceChildren(agentRunView(run));
  const taskButtons = h("span", { class: "bar" });
  let taskDir = "";
  void api<AgentState>("/agent").then((a) => {
    const last = a.runs.find((r) => r.dir === taskDir);
    if (last) showRun(last);
  }, () => undefined);
  const gen = h("button", { type: "button", textContent: "Taslak iste" });
  gen.title = "ted yapay zekayı çağırmaz; ajan için görev dosyaları yazar. Sonucu harici ajan gönderir.";
  gen.addEventListener("click", async () => {
    invalidatePreview();
    gen.disabled = true;
    try {
      showTask(await api<ReviewTask>(`${base}/drafts/task`, { method: "POST" }));
    } catch (error) {
      showError(msg, error);
    }
    gen.disabled = false;
    updatePublish();
  });
  const refresh = h("button", { type: "button", textContent: "Yenile" });
  refresh.addEventListener("click", async () => {
    invalidatePreview();
    try {
      drafts = await api<Drafts>(`${base}/drafts`);
      showTask(await api<ReviewTask | null>(`${base}/drafts/task`));
      draw();
    } catch (error) {
      showError(msg, error);
    }
  });
  void api<ReviewTask | null>(`${base}/drafts/task`).then(showTask, () => undefined);
  const checks: HTMLInputElement[] = [];
  const list = h("div");
  const publish = h("button", { type: "button", class: "primary" });
  const save = () => api<Drafts>(`${base}/drafts`, { method: "PUT", body: JSON.stringify(drafts) });
  const updatePublish = () => {
    const n = checks.filter((c) => c.checked).length;
    publish.textContent = `Seçilenleri yayınla (${n})`;
    publish.disabled = n === 0;
  };
  const draw = () => {
    invalidatePreview();
    checks.length = 0;
    list.replaceChildren(
      ...(drafts.drafts.length
        ? drafts.drafts.map((x, i) => {
            const c = h("input", { type: "checkbox", checked: !x.published && x.severity !== "Not", disabled: x.published, ariaLabel: "Yayınla" });
            c.dataset.i = String(i);
            c.addEventListener("change", () => { invalidatePreview(); updatePublish(); });
            checks.push(c);
            const t = h("textarea", { value: x.text, disabled: x.published, rows: 3 });
            t.addEventListener("input", () => { invalidatePreview(); updatePublish(); });
            t.addEventListener("change", () => {
              x.text = t.value;
              void save().catch((e) => showError(msg, e));
            });
            return h(
              "div",
              { class: "draft" },
              c,
              h("div", {}, h("div", { class: "meta" }, h("span", { class: x.severity === "Önemli" ? "error" : x.severity === "Öneri" ? "warn" : "muted", textContent: x.severity }), h("span", { class: "mono", textContent: `${x.path}${x.line ? `:${x.line}` : ""}` }), x.published ? pill("yayınlandı", "done") : null), t),
            );
          })
        : [h("p", { class: "muted", textContent: "Henüz taslak yok. \"Taslak iste\" ajan için görev dosyaları yazar." })]),
    );
    if (drafts.head && drafts.head !== d.head && drafts.drafts.length) list.prepend(h("p", { class: "warn small", textContent: "Taslaklar PR'ın eski bir commit'ine göre üretildi." }));
    updatePublish();
  };
  publish.addEventListener("click", async () => {
    const indexes = checks.filter((c) => c.checked).map((c) => Number(c.dataset.i));
    invalidatePreview();
    const version = previewVersion;
    publish.disabled = true;
    try {
      // Show exactly what the server would post, including effective anchor and
      // rendered text. Selection/edit races are rejected by the preview token.
      const preview = await api<PublicationPreview>(`${base}/drafts/publish-preview`, { method: "POST", body: JSON.stringify({ indexes }) });
      if (version !== previewVersion) return;
      previewVisible = true;
      const send = h("button", { type: "button", class: "primary", textContent: "Bu yorumları onayla ve gönder" });
      const cancel = h("button", { type: "button", textContent: "Vazgeç" });
      cancel.addEventListener("click", () => { invalidatePreview(); updatePublish(); });
      send.addEventListener("click", async () => {
        if (version !== previewVersion) return;
        previewVisible = false;
        send.disabled = true; cancel.disabled = true; publish.disabled = true;
        try {
          const r = await api<{ drafts: Drafts; errors: string[] }>(`${base}/drafts/publish`, {
            method: "POST", body: JSON.stringify({ indexes: preview.indexes, expected: preview.expected, confirmed: true }),
          });
          drafts = r.drafts;
          draw();
          msg.replaceChildren(...(r.errors.length ? r.errors.map((e) => h("p", { class: "error", textContent: e })) : [h("p", { class: "ok", textContent: "Yayınlandı." })]));
        } catch (error) {
          showError(msg, error);
          // Earlier comments may have been confirmed before a later head/read
          // failure. Reload the saved published flags; never blindly replay.
          try { drafts = await api<Drafts>(`${base}/drafts`); draw(); }
          catch { updatePublish(); }
        }
      });
      msg.replaceChildren(h("section", { class: "draft-preview" },
        h("h3", { textContent: `Bitbucket yorum önizlemesi · ${preview.project}/${preview.repo} #${preview.pr}` }),
        h("p", { class: "mono small", textContent: `Kaynak: ${preview.head} · Hedef: ${preview.target}` }),
        ...preview.comments.map((c) => h("div", { class: "draft" },
          h("div", { class: "mono small", textContent: c.path ? `${c.path}${c.line ? `:${c.line} ${c.line_type}` : ""}` : "PR geneli" }),
          h("pre", { class: "desc", textContent: c.text }))),
        h("p", { class: "warn small", textContent: "Yalnız yukarıdaki metinler Bitbucket PR'a gönderilecek. Gönderim belirsiz kalırsa uzak sistemi kontrol et; tekrar gönderme." }),
        h("div", { class: "bar" }, cancel, send)));
    } catch (error) {
      if (version !== previewVersion) return;
      showError(msg, error);
      updatePublish();
    }
  });
  draw();
  box.replaceChildren(h("div", { class: "bar" }, gen, refresh, h("span", { class: "muted small", textContent: "Yalnız seçtiklerin yayınlanır; düzenlemeler kaydedilir." })), taskBox, list, h("div", { class: "bar" }, h("span", { class: "grow" }), publish), msg);
}

// ---------- Agent launcher ----------
// Runs the person's own `[agent] command` in a task folder (ted never calls a model itself) and
// shows what started when, with live output. "Terminalde aç" opens a visible window instead.

type AgentRun = {
  id: string; name: string; mode: "background" | "terminal"; dir: string; command: string[];
  status: "running" | "done" | "failed" | "stopped" | "launched";
  exit_code: number | null; started_at: string; finished_at: string | null; duration_secs: number | null;
  log: string; story: string | null; error: string | null;
};
type AgentState = { enabled: boolean; command: string[]; mode: string; auto_run: boolean; runs: AgentRun[] };

const RUN_STATUS: Record<AgentRun["status"], [string, string]> = {
  running: ["çalışıyor", "indeterminate"], done: ["bitti", "done"], failed: ["hata", "failed"], stopped: ["durduruldu", ""], launched: ["terminal açıldı", ""],
};

function runSummary(r: AgentRun): string {
  const secs = r.duration_secs ?? (r.status === "running" ? Math.max(0, Math.round((Date.now() - new Date(r.started_at).getTime()) / 1000)) : null);
  const dur = secs === null ? "" : secs >= 60 ? ` · ${Math.floor(secs / 60)} dk ${secs % 60} sn` : ` · ${secs} sn`;
  const code = r.exit_code === null ? "" : ` · çıkış ${r.exit_code}`;
  return `${r.started_at.slice(0, 16).replace("T", " ")}${dur}${code} · ${r.mode === "terminal" ? "terminal" : "arka plan"}`;
}

/// One run: status line, stop button and the output, refreshed while it runs.
function agentRunView(initial: AgentRun, onChange?: () => void): HTMLElement {
  const box = h("div", { class: "agentrun" });
  const head = h("div", { class: "meta" });
  const cmd = h("p", { class: "mono small", textContent: initial.command.join(" ") });
  const out = h("pre", { class: "mono agentlog" });
  const stop = h("button", { type: "button", textContent: "Durdur" });
  const note = h("p", { class: "muted small" });
  let run = initial;
  let offset = 0;
  let timer: number | undefined;
  const paint = () => {
    const [label, kind] = RUN_STATUS[run.status];
    head.replaceChildren(h("strong", { textContent: run.name }), pill(label, kind), h("span", { class: "muted", textContent: runSummary(run) }), ...(run.story ? [h("span", { class: "muted", textContent: run.story })] : []), ...(run.status === "running" ? [stop] : []));
    note.textContent = run.error ?? (run.mode === "terminal" ? "Çıktı terminal penceresinde; pencere kapanınca sonuç buraya yazılır." : "");
  };
  const poll = async () => {
    if (!document.contains(box)) return;
    try {
      const r = await api<{ run: AgentRun; text: string; next: number }>(`/agent/runs/${encodeURIComponent(run.id)}/log?from=${offset}`);
      const wasRunning = run.status === "running";
      run = r.run;
      if (r.text) {
        const atEnd = out.scrollTop + out.clientHeight >= out.scrollHeight - 20;
        out.textContent += r.text;
        if (atEnd) out.scrollTop = out.scrollHeight;
      }
      offset = r.next;
      paint();
      if (wasRunning && run.status !== "running") onChange?.();
    } catch (e) {
      note.textContent = e instanceof Error ? e.message : String(e);
    }
    if (run.status === "running") timer = window.setTimeout(() => void poll(), 1000);
  };
  stop.addEventListener("click", () => {
    stop.disabled = true;
    api(`/agent/runs/${encodeURIComponent(run.id)}/stop`, { method: "POST" }).catch((e) => (note.textContent = String(e)));
  });
  paint();
  box.replaceChildren(head, cmd, note, ...(initial.mode === "background" ? [out] : []));
  void poll();
  box.addEventListener("remove", () => window.clearTimeout(timer));
  return box;
}

async function renderLegacyAgents(): Promise<void> {
  if(activeScreen!=='agents')return;
  const target=view;
  const body = h("div", { class: "agents" }, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  target.replaceChildren(body);
  try {
    const st = await api<AgentState>("/agent");
    const list = h("div", { class: "list" });
    const draw = (runs: AgentRun[], open?: string) => {
      list.replaceChildren(
        ...(runs.length
          ? runs.map((r, i) => {
              const d = h("details", {}, h("summary", {}, `${r.name} · ${r.dir.split(/[\\/]/).slice(-2).join("/")} · `, pill(RUN_STATUS[r.status][0], RUN_STATUS[r.status][1]), ` ${runSummary(r)}`));
              d.open = r.id === open || (!open && i === 0 && r.status === "running");
              let filled = false;
              const fill = () => {
                if (filled || !d.open) return;
                filled = true;
                d.append(h("p", { class: "mono small", textContent: r.dir }), filesLink(r.dir), agentRunView(r));
              };
              d.addEventListener("toggle", fill);
              fill();
              return d;
            })
          : [h("p", { class: "muted pad", textContent: "Henüz ajan çalıştırılmadı. Görev klasörü yazılınca (Taslak iste, ted work prepare) buradan veya `ted agent run <klasör>` ile başlatılır." })]),
      );
    };
    const reload = async (open?: string) => draw((await api<AgentState>("/agent")).runs, open);
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    refresh.addEventListener("click", () => void reload());
    const back=h("button",{type:"button",textContent:"Agent Manager’a dön"});
    back.addEventListener("click",()=>void renderAgents());
    body.replaceChildren(
      h("div", { class: "bar" }, back, h("span", { class: "muted small", textContent: "Eski Hangar çalışma geçmişi · Yeni işler Claude/Copilot MCP üzerinden yönetilir." }), h("span", { class: "grow" }), refresh),
      list,
    );
    draw(st.runs);
  } catch (error) {
    showError(body, error);
  }
}

// ---------- Agent Manager (recorded metadata, not a live process monitor) ----------
type AgentInventoryKind = "workspace_session"|"review_task"|"legacy_run"|"workflow_context";
type AgentInventoryRow = {
  kind:AgentInventoryKind;id:string;issue:string|null;recorded_provider:"claude"|"copilot"|null;
  role:"analysis"|"development"|"reviewer"|null;native_session_id:string|null;identity:string;
  record_status:string;liveness:{state:"live"|"recorded"|"unknown";reason:string;observed_at:string|null;evidence:{pid:number;registered_at:string;ended_at:string|null}|null};created_at:string|null;last_recorded_at:string|null;recorded_cwd:string|null;
  resources?:{status:string;observed_at:string|null;cpu_time_ms:number|null;resident_bytes:number|null};
  recorded_repo:string|null;recorded_branch:string|null;untrusted_data:{trust:string;checkpoint:string|null;next_action:string|null}|null;
  package:{id:string;title:string|null;subtask:string|null;status:string|null;repo:string|null;branch:string|null}|null;
  review:{project:string;repo:string;number:number;head:string;drafts:number}|null;
  analysis:{revision:number;current_approval:boolean;open_questions:boolean}|null;
  linked_run_id:string|null;linked_workspace_record_id:string|null;workflow:string|null;task_result:string|null;
};
type AgentInventory = {schema_version:number;live_process_state:string;resource_usage:string;native_uuid_uniqueness:string;terminal_controls:string;latest_records_complete:boolean;coverage:{kind:AgentInventoryKind;enumerated:number;selected_records:number;enumeration_capped:boolean;record_cap_reached:boolean;byte_cap_reached:boolean;row_cap_reached:boolean}[];rows:AgentInventoryRow[];partial:boolean;warnings:string[]};
const inventoryKinds:Record<AgentInventoryKind,string> = {
  workspace_session:"Jira oturumu",review_task:"PR inceleme görevi",legacy_run:"Eski çalıştırıcı kaydı",workflow_context:"Workflow bağlamı",
};
const liveStates:Record<string,string> = {live:"Canlı (doğrulandı)",recorded:"Yalnız kayıt",unknown:"Bilinmiyor"};
const liveReasons:Record<string,string> = {
  process_verified:"İşletim sistemi süreci ve başlangıç zamanını Hangar kaydıyla doğruladı",
  live_shared_worktree:"Doğrulandı · aynı worktree’de birden fazla canlı oturum var",
  no_process_evidence:"Bu kayıt için süreç kanıtı yok",
  ended_by_ted:"Hangar süreci bitirdi",
  process_not_found:"Kayıtlı süreç artık çalışmıyor",
  pid_reused:"PID başka bir süreç tarafından kullanılıyor · eski kayıt canlı sayılmaz",
  evidence_mismatch:"Kanıt bu kayıtla (sağlayıcı/iş/worktree/UUID) eşleşmiyor",
  evidence_unreadable:"Kanıt dosyası okunamadı veya geçersiz",
  process_claimed_twice:"Aynı süreç iki oturuma bağlanmış · canlı sayılmaz",
  probe_unavailable:"İşletim sistemi süreci doğrulayamadı",
  evidence_directory_unsafe:"Kanıt klasörü bağlantılı veya okunamıyor · canlı sayılmaz",
  evidence_changed:"Kanıt okuma sırasında değişti · canlı sayılmaz",
  uniqueness_unverified:"Kanıt klasörü tam taranamadı · çakışma dışlanamadığı için canlı sayılmaz",
};
const inventoryStatus:Record<string,string> = {
  record_closed:"Kayıt kapalı",record_open:"Kayıt açık",record_conflict:"Çelişkili açılış kaydı",prepared:"Ayrılmış / hazırlanmış",
  launch_recorded:"Başlatma kaydedilmiş",review_task_record:"İnceleme kaydı",
  recorded_running:"Eski kayıt: çalışıyor",recorded_launched:"Eski kayıt: başlatılmış",
  recorded_done:"Eski kayıt: tamam",recorded_failed:"Eski kayıt: başarısız",recorded_stopped:"Eski kayıt: durduruldu",
  triggered:"Tetiklendi",collecting:"Topluyor",deciding:"Karar bekliyor",drafting:"Taslak",awaiting_approval:"Onay bekliyor",
  acting:"İşlem kaydı",done:"Tamam",failed:"Başarısız",skipped:"Atlandı",abandoned:"Vazgeçildi",
};
function inventoryCard(row:AgentInventoryRow):HTMLElement {
  const provider = row.recorded_provider==="claude"?"Claude":row.recorded_provider==="copilot"?"Copilot":"Bilinmiyor";
  const role = row.role==="analysis"?"Analiz":row.role==="development"?"Development":row.role==="reviewer"?"Reviewer":"Tanımlı değil";
  const identity = row.identity==="ambiguous_native_uuid"?"Aynı UUID birden fazla gözlemlenen kayıtta":row.native_session_id?"Kayıtlı native UUID":row.identity==="not_bound"?"Oturum bağlı değil":row.identity==="opaque_or_unsupported"?"Eski / desteklenmeyen kimlik":row.identity==="unverified_binding"?"Bağlama doğrulanamadı":"Native kimlik bilinmiyor";
  const head = h("summary",{},inventoryKinds[row.kind]+" · "+(row.issue??(row.review?row.review.repo+" PR #"+row.review.number:row.workflow??row.id))+" · ",pill(liveStates[row.liveness.state]??row.liveness.state,row.liveness.state==="live"?"done":row.liveness.state==="unknown"?"warn":""),pill(inventoryStatus[row.record_status]??row.record_status,"indeterminate"));
  const items:HTMLElement[]=[];
  const field=(label:string,value:string|null|undefined)=>{if(value)items.push(h("div",{class:"sub"},h("strong",{textContent:label+": "}),h("span",{textContent:value})));};
  field("Canlı durum kanıtı",liveReasons[row.liveness.reason]??row.liveness.reason);
  if(row.liveness.evidence)field("Süreç / son gözlem","PID "+row.liveness.evidence.pid+" · "+(row.liveness.observed_at?new Date(row.liveness.observed_at).toLocaleString("tr-TR"):"gözlenmedi"));
  const sample=row.resources;
  if(row.liveness.state==="live"&&sample?.observed_at){
    field("Süreç kaynakları (tek PID)",[
      "Toplam CPU: "+(sample.cpu_time_ms==null?"Bilinmiyor":(sample.cpu_time_ms/1000).toLocaleString("tr-TR",{maximumFractionDigits:3})+" sn"),
      "RAM (resident): "+(sample.resident_bytes==null?"Bilinmiyor":(sample.resident_bytes/1048576).toLocaleString("tr-TR",{maximumFractionDigits:1})+" MiB"),
      new Date(sample.observed_at).toLocaleString("tr-TR")
    ].join(" · "));
  }else field("Süreç kaynakları","Bilinmiyor · doğrulanmış ölçüm yok");
  field("Kayıt kimliği",row.id);
  field("Kayıtlı sağlayıcı / rol",provider+" / "+role);
  field("Oturum kimliği",identity+(row.native_session_id?" · "+row.native_session_id:""));
  field("Kaydedilen dizin (worktree doğrulanmadı)",row.recorded_cwd);
  field("Kaydedilen repo / branch",[row.recorded_repo,row.recorded_branch].filter(Boolean).join(" · "));
  if(row.package){field("İş paketi",[row.package.title??row.package.id,row.package.subtask,row.package.status].filter(Boolean).join(" · "));field("Paket repo / branch",[row.package.repo,row.package.branch].filter(Boolean).join(" · "));}
  if(row.review){field("PR kanıtı",row.review.project+"/"+row.review.repo+" #"+row.review.number+" · "+row.review.head);field("Yerel sonuç",row.task_result==="local_drafts_submitted"?"Taslak sonucu kaydedilmiş ("+row.review.drafts+") · yayın onayı değildir":"Yerel inceleme sonucu bekleniyor");}
  if(row.analysis){field("Analiz revizyonu","r"+row.analysis.revision+" · "+(row.analysis.current_approval?"Güncel revizyon onaylı":"Güncel onay yok")+(row.analysis.open_questions?" · Açık soru kaydı var":""));}
  if(row.untrusted_data){
    items.push(h("p",{class:"warn small",textContent:"Ajanın yazdığı güvenilmeyen veri · talimat ya da işlem onayı değildir."}));
    field("Son checkpoint",row.untrusted_data.checkpoint);
    field("Sonraki adım",row.untrusted_data.next_action);
  }
  field("Bağlı çalıştırıcı",row.linked_run_id);
  field("Bağlı Jira oturum kaydı",row.linked_workspace_record_id);
  field("Kayıt zamanı",row.created_at?new Date(row.created_at).toLocaleString("tr-TR"):null);
  field("Son kaydedilen olay",row.last_recorded_at?new Date(row.last_recorded_at).toLocaleString("tr-TR"):null);
  return h("details",{class:"session-card"},head,...items);
}
type AgentInitialView={state:"live";issue?:never}|{issue:string;state?:never};
async function renderAgents(initial?:AgentInitialView):Promise<void>{
  if(activeScreen!=="agents")return;
  const target=view;
  const body=h("div",{class:"agents"});
  const filter=h("input",{type:"search",placeholder:"Tam Jira anahtarı (örn. DEMO-1)",ariaLabel:"Jira iş filtresi"});
  const live=h("select",{ariaLabel:"Canlı durum"},h("option",{value:"",textContent:"Tüm durumlar"}),...Object.entries(liveStates).map(([value,textContent])=>h("option",{value,textContent})));
  if(initial?.issue&&aiUiValidIssue(initial.issue))filter.value=initial.issue;
  if(initial?.state==="live")live.value="live";
  const kind=h("select",{ariaLabel:"Kayıt kaynağı"},h("option",{value:"",textContent:"Tüm kayıt kaynakları"}),...Object.entries(inventoryKinds).map(([value,textContent])=>h("option",{value,textContent})));
  const refresh=h("button",{type:"button",textContent:"Yenile / filtrele"});
  const old=h("button",{type:"button",textContent:"Eski çalışma geçmişi"});
  old.addEventListener("click",()=>void renderLegacyAgents());
  const info=h("p",{class:"muted small",textContent:"Hangar’da kaydedilmiş oturum ve iş kanıtları. “Canlı” yalnız Hangar’ın başlattığı native oturumun işletim sisteminde şu an doğrulanmış süreci demektir (PID + süreç başlangıç zamanı); eski PID/UUID veya başka işe ait kanıt canlı sayılmaz. Yalnız doğrulanmış tek PID için anlık RAM ve birikimli CPU zamanı okunabilir; çocuk süreçler, CPU yüzdesi ve token maliyeti ölçülmez. UUID tekilliği küresel doğrulanmıyor. Bu ekran yalnız okur. Oturum açma/devam etme mevcut Jira veya PR terminal akışındadır."});
  const filterNote=h("p",{class:"muted small"});
  const warning=h("div",{role:"status"});
  const overlapSlot=h("div");
  const list=h("div",{class:"list"});
  body.append(h("div",{class:"bar"},h("strong",{textContent:"Agent Manager"}),h("span",{class:"grow"}),old),
    info,h("div",{class:"bar"},filter,kind,live,refresh),filterNote,warning,overlapSlot,list);
  target.replaceChildren(body);
  let generation=0;
  let queriedIssue="";
  const inputIssue=()=>filter.value.trim().toUpperCase();
  const updateFilterNote=()=>{
    const scope=queriedIssue
      ?"Tam Jira filtresi yalnız kayıtlı Jira bağı olan oturum/çalıştırıcı kayıtlarını kapsar; inceleme ve workflow bağları tahmin edilmez. Sorgulanan: "+queriedIssue+"."
      :"";
    const pending=inputIssue()!==queriedIssue
      ?" Jira filtresi henüz uygulanmadı; sonuç kapsamı: "+(queriedIssue||"tüm Jira işleri")+". Enter veya Yenile / filtrele ile uygula."
      :"";
    filterNote.textContent=(scope+pending).trim();
  };
  const load=async()=>{
    const seq=++generation;
    const q=new URLSearchParams();
    queriedIssue=inputIssue();
    if(queriedIssue)q.set("issue",queriedIssue);
    if(kind.value)q.set("kind",kind.value);
    if(live.value)q.set("state",live.value);
    updateFilterNote();
    warning.replaceChildren();overlapSlot.replaceChildren();list.replaceChildren(h("p",{class:"muted",textContent:"Kayıtlar okunuyor…"}));
    try{
      const data=await api<AgentInventory>("/agent/inventory"+(q.size?"?"+q.toString():""));
      if(seq!==generation||!body.isConnected)return;
      const capped=(data.coverage??[]).filter(c=>c.enumeration_capped||c.record_cap_reached||c.byte_cap_reached||c.row_cap_reached);
      warning.replaceChildren(h("p",{class:"muted small",textContent:data.rows.length+" kayıt gösteriliyor"+(data.partial?" · Kısmi sonuç":"")}),
        ...(data.latest_records_complete===false?[h("p",{class:"warn",textContent:"En yeni kayıtların tümü doğrulanamadı; yalnız gözlemlenebilen kayıtlar sıralanır."})]:[]),
        ...capped.map(c=>h("p",{class:"warn small",textContent:inventoryKinds[c.kind]+" · "+c.enumerated+" dizin girdisi, "+c.selected_records+" kayıt seçildi · kaynak tarama sınırı"})),
        ...data.warnings.map(textContent=>h("p",{class:"warn small",textContent})));
      overlapSlot.replaceChildren(localAgentOverlapPanel(data.rows));
      const complete=data.partial===false&&data.latest_records_complete===true&&capped.length===0;
      list.replaceChildren(...(data.rows.length?data.rows.map(inventoryCard):[h("p",{class:complete?"muted":"warn",textContent:complete
        ?"Bu kapsamda Hangar kayıtlı oturum veya görev yok."
        :"Bu sorguda kayıt gözlenmedi; tarama tamamlanmadığı için kayıt bulunmadığı doğrulanamadı. Daha dar filtreyle yeniden oku."})]));
    }catch(error){if(seq===generation)showError(list,error);}
  };
  refresh.addEventListener("click",()=>void load());
  filter.addEventListener("input",updateFilterNote);
  filter.addEventListener("keydown",event=>{if(event.key==="Enter")void load();});
  kind.addEventListener("change",()=>void load());
  live.addEventListener("change",()=>void load());
  await load();
}

// ---------- Deploy ----------

type DeployPhase = "up_to_date" | "pending" | "building" | "deploying" | "failed" | "error" | "unknown";
type DeployCommit = { id: string; author: string; time: number; message: string };
type DeployOutcome = { at: number; target: string; ok: boolean; auto: boolean; message: string };
type DeployItem = {
  stale?: boolean;
  checked_at?: number | null;
  env: string;
  key: string;
  service: string;
  summary: string;
  status: string;
  repo: string | null;
  branch: string | null;
  head: string | null;
  head_seen_at: number | null;
  version: string | null;
  build_status: string | null;
  build_url: string | null;
  linked_build?: { number: number; checked_at: number; result: string | null; building: boolean | null; error: string | null } | null;
  deployed: string | null;
  deploy_tag?: string | null;
  verification_required?: boolean;
  evidence_scope_revision?: string | null;
  expected_intent?: DeployExpectedIntent | null;
  verification_error?: string | null;
  pending: DeployCommit[];
  pending_count: number;
  pending_more: boolean;
  phase: DeployPhase;
  attempt: { target: string; at: number; auto: boolean; unconfirmed?: boolean; needs_review?: boolean } | null;
  last: DeployOutcome | null;
  error: string | null;
};
type DeployView = {
  enabled: boolean;
  auto: boolean;
  interval_seconds: number;
  poll_window_start?: string;
  poll_window_end?: string;
  settle_seconds: number;
  environments: { name: string; label: string; auto: boolean }[];
  state: { checked_at: number | null; items: DeployItem[]; errors: string[] };
  checked?: { checked_at: number | null; items: DeployItem[]; errors: string[] };
};
const checkDeployTask = (i: Pick<DeployItem, "env" | "key">) => api<DeployView>(
  `/deploy/${encodeURIComponent(i.env)}/${encodeURIComponent(i.key)}/check`, { method: "POST" });

const PHASES: Record<DeployPhase, [string, string, number]> = {
  failed: ["Başarısız", "failed", 0],
  error: ["Doğrulama hatası", "indeterminate", 1],
  pending: ["Deploy bekliyor", "indeterminate", 2],
  deploying: ["Deploy ediliyor", "indeterminate", 3],
  building: ["Build sürüyor", "indeterminate", 4],
  unknown: ["Doğrulanamadı", "", 5],
  up_to_date: ["Güncel", "done", 6],
};
function deployDisplayPhase(i: Pick<DeployItem, "phase" | "linked_build" | "stale">): [string, string, number] {
  if (i.stale) return ["Eski · doğrulanamadı", "indeterminate", 1];
  const b = i.linked_build;
  if (i.phase === "building" && b && !b.error && b.building === false && b.result) {
    return ["Jira / Jenkins uyuşmazlığı", "indeterminate", PHASES.building[2]];
  }
  return PHASES[i.phase];
}
// A PR target can be matched to a monitored deployment branch, but that does
// not prove that the issue's commit is deployed. No guessed service mapping.
async function drawIssueDeploy(box:HTMLElement, getDev:()=>Promise<DevReport|null>, retry:()=>void):Promise<void>{
  box.replaceChildren(h("p",{class:"muted",textContent:"Hedef ortam kanıtı okunuyor…"}));
  const refresh=h("button",{type:"button",textContent:"Durumu oku"});refresh.addEventListener("click",retry);
  const go=h("button",{type:"button",textContent:"Deploy ekranını aç"});go.addEventListener("click",()=>show("deploy"));
  try{
    const [report,initial]=await Promise.all([getDev(),api<DeployView>("/deploy")]);
    let data=initial;
    let checking:string|null=null;
    let message="";
    const branch=(value:string)=>value.replace(/^refs\/heads\//,"");
    const paint=()=>{
      if(!box.isConnected)return;
      const matched=report?data.state.items.filter(i=>i.repo&&i.branch&&report.prs.some(p=>(i.repo===p.project+"/"+p.repo)&&branch(i.branch!)===branch(p.to))):[];
      const rows=matched.map(i=>{
        const id=i.env+"/"+i.key;
        const check=h("button",{type:"button",disabled:checking!==null||!data.enabled,textContent:checking===id?"Kontrol ediliyor…":"Görevi kontrol et"});
        check.addEventListener("click",async()=>{
          if(checking!==null)return;
          checking=id;message="";paint();
          try{data=await checkDeployTask(i);message=data.checked?.errors.join("\n")??"";}
          catch(error){message=error instanceof Error?error.message:String(error);}
          finally{checking=null;paint();}
        });
        return h("tr",{},h("td",{textContent:i.env}),h("td",{textContent:i.service+" · "+i.repo+" · "+i.key}),h("td",{class:"mono",textContent:i.branch||"—"}),h("td",{},pill(deployDisplayPhase(i)[0],deployDisplayPhase(i)[1]),i.checked_at?h("div",{class:"muted small",textContent:new Date(i.checked_at*1000).toLocaleString("tr-TR")}):null,i.error?h("div",{class:"error small",textContent:i.error}):null),h("td",{},check));
      });
      refresh.disabled=checking!==null;
      box.replaceChildren(h("div",{class:"bar"},refresh,go),
        h("p",{class:"muted small",textContent:"Yalnız PR hedefiyle birebir eşleşen izlenen repo/branch gösterilir. Bu, işin commit'inin deploy edildiğinin kanıtı değildir."}),
        h("p",{class:"muted small",textContent:data.state.checked_at===null?"Toplu doğrulama yok.":"Son toplu doğrulama: "+new Date(data.state.checked_at*1000).toLocaleString("tr-TR")}),
        ...(message?[h("p",{class:"error",textContent:message})]:[]),
        ...(matched.length?[h("table",{},h("thead",{},h("tr",{},...["Ortam","Servis / repo","Hedef branch","Durum","Kontrol"].map(textContent=>h("th",{textContent})))),h("tbody",{},...rows))]:[h("p",{class:"muted",textContent:!report?"PR kanıtı okunamadı.":!data.enabled?"Deploy izleme kapalı.":"Bu işe ait doğrulanmış PR hedefiyle eşleşen ortam kaydı yok."})]));
    };
    paint();
  }catch(error){showError(box,error);box.append(h("div",{class:"bar"},refresh,go));}
}

const deployOpen = new Set<string>();
const deployDetailsOpen = new Set<string>();
let deployOnlyAction = false;
const DEPLOY_COMPACT_PREF = "ted.deploy.compact";
let deployCompact = false;
try { deployCompact = localStorage.getItem(DEPLOY_COMPACT_PREF) === "1"; } catch { /* optional display preference */ }

// This opens TED's existing read-only Jira issue view; that view supplies the
// validated external Jira URL. Never invent a browse URL from a Git ref.
function deployIssueLink(key: string): HTMLElement {
  if (!/^[A-Z][A-Z0-9]*-\d+$/.test(key)) return h("span", { textContent: key });
  const link = h("button", { type: "button", class: "linkish deploy-issue-link", textContent: key, title: key + " Jira işini aç" });
  link.addEventListener("click", () => openWorkspaceIssue(key));
  return link;
}

async function renderDeploy(): Promise<void> {
  if(activeScreen!=='deploy')return;
  const target=view;
  const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  const info = h("span", { class: "muted small" });
  const refresh = h("button", { type: "button", textContent: "Şimdi kontrol et" });
  const auto = h("input", { type: "checkbox" });
  const only = h("input", { type: "checkbox", checked: deployOnlyAction });
  const compactCards = h("input", { type: "checkbox", checked: deployCompact });
  target.replaceChildren(
    h("div", { class: "bar" }, h("label", { class: "toggle" }, auto, " Otomatik deploy"), h("label", { class: "toggle" }, only, " Yalnız aksiyon gerekenler"), h("label", { class: "toggle" }, compactCards, " Küçük kartlar"), h("span", { class: "grow" }), info, refresh),
    body,
  );
  let data: DeployView | null = null;
  let checkingId: string | null = null;
  let fullBusy = false;
  let deploying = false;
  const busy = () => fullBusy || checkingId !== null || deploying;
  const short = (c: string | null) => (c ? c.slice(0, 8) : "-");
  const secAgo = (t: number | null) => (t ? ago(t * 1000) : "");

  const draw = () => {
    if (!data) return;
    auto.checked = data.auto;
    const frequency = data.interval_seconds === 3600 ? "saatte bir" : `${Math.round(data.interval_seconds / 60)} dk'da bir`;
    const window = data.poll_window_start && data.poll_window_end ? ` · ${data.poll_window_start}–${data.poll_window_end}` : "";
    refresh.disabled = busy();
    info.textContent = deploying ? "deploy başlatılıyor…" : fullBusy ? "kontrol ediliyor…" : (data.state.checked_at ? `son toplu kontrol ${secAgo(data.state.checked_at)} önce` : "henüz toplu kontrol edilmedi") + " · " + frequency + window;
    if (!data.enabled) {
      body.replaceChildren(emptyState("Deploy takibi kapalı", "Merge edilen PR'ların hangi ortama gittiğini izlemek için ted.toml içinde [deploy] enabled = true yapın. Örnek: ted.example.toml.", openSettingsButton()));
      return;
    }
    const out: (Node | string)[] = data.state.errors.map((e) => h("p", { class: "error", textContent: e }));
    // Ambiguity is determined before filtering, not just among visible cards.
    const scopeCounts=new Map<string,number>();
    for(const i of data.state.items){const scope=JSON.stringify([i.env,i.key]);scopeCounts.set(scope,(scopeCounts.get(scope)??0)+1);}
    const envCounts=new Map<string,number>();
    for(const env of data.environments)envCounts.set(env.name,(envCounts.get(env.name)??0)+1);
    for (const env of data.environments) {
      const items = data.state.items
        .filter((i) => i.env === env.name && (!deployOnlyAction || i.phase !== "up_to_date"))
        .sort((a, b) => PHASES[a.phase][2] - PHASES[b.phase][2] || b.pending_count - a.pending_count || a.service.localeCompare(b.service));
      out.push(h("div", { class: "grp", textContent: `${env.label} · ${items.length}${env.auto ? "" : " · otomatik deploy kapalı"}` }));
      out.push(h("div", { class: deployCompact && items.length ? "deploy-compact-grid" : "list" }, ...(items.length ? items.map(i=>card(i,scopeCounts.get(JSON.stringify([i.env,i.key]))===1&&envCounts.get(i.env)===1)) : [h("p", { class: "muted pad", textContent: "Görev yok." })])));
    }
    body.replaceChildren(...out);
  };

  const card = (i: DeployItem, unique: boolean): HTMLElement => {
    const id = `${i.env}/${i.key}`;
    const [label, kind] = deployDisplayPhase(i);
    const open = deployOpen.has(id);
    const lines: (Node | string)[] = [];
    const epicKey = /^(?:refs\/heads\/)?epic\/([A-Z][A-Z0-9]*-\d+)(?:[_-][^/]+)?$/.exec(i.branch ?? "")?.[1];
    // The backend's task key remains authoritative for task check/deploy.
    // If a custom branch mapping differs, label the branch's Jira task separately.
    const otherEpic = epicKey && epicKey !== i.key ? epicKey : null;
    lines.push(h("div", { class: "sub deploy-identity" },
      deployCompact ? null : deployIssueLink(i.key),
      `${deployCompact ? "" : " · "}${i.status}${i.repo ? ` · ${i.repo}` : ""}${i.branch ? ` · ⎇ ${i.branch}` : ""}`,
      !deployCompact && otherEpic ? h("span", {}, " · Epic işi: ", deployIssueLink(otherEpic)) : null,
      i.checked_at ? ` · görev kontrolü ${secAgo(i.checked_at)} önce` : ""));
    if (i.head) lines.push(h("div", { class: "sub" }, `${i.verification_required ? "Doğrulanan commit" : "deploy"}: ${short(i.deployed)} → branch: ${short(i.head)}${i.pending_count ? ` · ${i.pending_count}${i.pending_more ? "+" : ""} commit bekliyor` : ""}`));
    if (i.deploy_tag) lines.push(h("div", { class: "sub" }, "Jenkins → Git tag: ", h("code", { textContent: i.deploy_tag })));
    if (i.verification_required && i.verification_error) lines.push(h("div", { class: "sub warn", textContent: `Doğrulanamadı: ${i.verification_error}. Otomatik deploy kapalı.` }));
    lines.push(
      h(
        "div",
        { class: "sub" },
        `${i.stale ? "Önceki (doğrulanmamış) " : ""}Deployed version: ${i.version ?? "—"} · Jira build: ${i.build_status ?? "—"} `,
        i.build_url && safeHref(i.build_url) ? h("a", { href: safeHref(i.build_url) ?? "", target: "_blank", rel: "noopener noreferrer", textContent: "build" }) : null,
      ),
    );
    if (i.linked_build) {
      const b = i.linked_build;
      const state = b.error ? `Doğrulanamadı: ${b.error}` : b.building ? "Çalışıyor" : b.result ?? "Bilinmiyor";
      lines.push(h("div", { class: "sub", textContent: `Jira linkindeki Jenkins #${b.number}: ${state} · kontrol ${secAgo(b.checked_at)} önce` }));
      if (!b.error && b.building === false && b.result) lines.push(h("div", { class: "sub warn", textContent: "Jira hâlâ build sürüyor diyor. Link önceki build'e ait olabilir; yeni deploy Jira güncellenene kadar engelli." }));
    }
    if (i.error) lines.push(h("div", { class: "sub error", textContent: i.error }));
    if (i.attempt) lines.push(h("div", { class: "sub warn", textContent: `${i.attempt.auto ? "Otomatik deploy" : "Deploy"} ${secAgo(i.attempt.at)} önce ${i.attempt.unconfirmed ? "gönderildi, Jira'dan cevap alınamadı" : "başlatıldı"} (${short(i.attempt.target)}); ${i.attempt.needs_review ? "sonucu bulunamadı. Jira'yı kontrol edin; deploy bittiyse kapatın. O zamana kadar yeni deploy başlatılmaz" : "toplu kontrol sonucu bekleniyor"}` }));
    if (i.last) lines.push(h("div", { class: `sub ${i.last.ok || i.phase === "up_to_date" ? "" : "error"}`, textContent: `${i.phase === "up_to_date" && !i.last.ok ? "Önceki deneme" : "Son deploy"}${i.last.auto ? " (otomatik)" : ""} ${secAgo(i.last.at)} önce · ${short(i.last.target)} · ${i.last.message}` }));
    if (open && i.pending.length) {
      lines.push(
        h(
          "ul",
          { class: "sub" },
          ...i.pending.map((c) => h("li", {}, h("code", { textContent: short(c.id) }), ` ${c.message} `, h("span", { class: "muted", textContent: `${c.author}${c.time ? ` · ${ago(c.time)} önce` : ""}` }))),
        ),
      );
    }
    const evidence = deployCardEvidence(i, unique);
    lines.push(evidence);
    const actions: HTMLElement[] = [];
    const check = h("button", { type: "button", class: "ghost", disabled: busy(), textContent: checkingId === id ? "Kontrol ediliyor…" : "Görevi kontrol et" });
    check.addEventListener("click", async () => {
      if (busy()) return;
      checkingId = id;
      draw();
      let failure: unknown = null;
      try {
        data = await checkDeployTask(i);
        if (data.checked?.errors.length) failure = new Error(data.checked.errors.join("\n"));
      } catch (error) {
        failure = error;
      } finally {
        checkingId = null;
        draw();
        if (failure) alertError(failure);
      }
    });
    actions.push(check);
    if (i.pending.length) {
      const b = h("button", { type: "button", class: "ghost", textContent: open ? "Commitleri gizle" : "Commitler" });
      b.addEventListener("click", () => {
        if (open) deployOpen.delete(id);
        else deployOpen.add(id);
        draw();
      });
      actions.push(b);
    }
    if (i.attempt?.needs_review) {
      const b = h("button", { type: "button", disabled: busy(), textContent: "Deploy bitti, kapat" });
      b.addEventListener("click", () => void resolveDeploy(i));
      actions.push(b);
    }
    if (i.head && !i.attempt && i.phase !== "building" && !i.error) {
      const needs = i.phase === "pending" || i.phase === "failed" || i.phase === "unknown";
      const b = h("button", { type: "button", class: needs ? "" : "ghost", disabled: busy(), textContent: i.pending_count ? `Deploy (${i.pending_count})` : needs ? "Deploy" : "Yeniden deploy" });
      b.addEventListener("click", () => void deployNow(i));
      actions.push(b);
    }
    if (deployCompact) {
      // Keep the summary short. All evidence and deploy controls remain in the
      // expanded card, so compact mode never encourages hidden-warning actions.
      const details = h("details", { class: "deploy-compact-details", open: deployDetailsOpen.has(id) },
        h("summary", { textContent: "Ayrıntılar" }),
        h("div", { class: "deploy-detail-body" }, ...lines,
          h("div", { class: "actions" }, ...actions.slice(1))));
      details.addEventListener("toggle", () => {
        if (!details.isConnected) return;
        if (details.open) deployDetailsOpen.add(id);
        else { deployDetailsOpen.delete(id); evidence.open = false; }
      });
      return h("div", { class: "row deploy deploy-compact-card" },
        h("div", { class: "deploy-card-head" }, h("span", { class: "key", textContent: i.service }), pill(label, kind)),
        h("div", { class: "sub deploy-identity" }, deployIssueLink(i.key),
          otherEpic ? h("span", {}, " · Epic işi: ", deployIssueLink(otherEpic)) : null,
          ` · ${i.status}${i.pending_count ? ` · ${i.pending_count}${i.pending_more ? "+" : ""} commit bekliyor` : ""}`),
        i.error || i.verification_error || i.attempt || (i.last && !i.last.ok && i.phase !== "up_to_date") ?
          h("div", { class: "sub warn", textContent: "Ayrıntılarda doğrulama veya deploy uyarısı var." }) : null,
        h("div", { class: "actions" }, check),
        details);
    }
    return h(
      "div",
      { class: "row deploy" },
      h("span", { class: "key", textContent: i.service }),
      pill(label, kind),
      h("span", { class: "actions" }, ...actions),
      ...lines,
    );
  };

  const resolveDeploy = (i: DeployItem) =>
    confirm(`${i.service} · ${i.env}: önceki deploy kapatılsın mı?\n\nÖnce Jira ${i.key} üzerinde deploy'un sürmediğini kontrol edin. Kapatınca görev yeniden deploy edilebilir.`)
      ? postDeploy(i, "/resolve") : undefined;

  const deployNow = async (i: DeployItem) => {
    if (busy()) return;
    const list = i.pending.slice(0, 8).map((c) => `• ${c.message}`).join("\n");
    if (!confirm(`${i.service} · ${i.env} deploy edilsin mi?\n\nJira ${i.key} üzerinden deploy geçişi tetiklenecek.${i.verification_required && (!i.deployed || i.verification_error) ? "\nUyarı: Mevcut deploy doğrulanamadı; bu elle tetiklenen bir deploy olacak." : ""}\n${i.branch ?? ""} @ ${short(i.head)}${list ? `\n\n${list}` : ""}`)) return;
    await postDeploy(i, "");
  };
  const postDeploy = async (i: DeployItem, action: "" | "/resolve") => {
    if (busy()) return;
    deploying = true;
    draw();
    let failure: unknown = null;
    try {
      data = await api<DeployView>(`/deploy/${encodeURIComponent(i.env)}/${encodeURIComponent(i.key)}${action}`, { method: "POST" });
    } catch (error) { failure = error; }
    finally {
      deploying = false;
      draw();
      if (failure) alertError(failure);
    }
  };
  const alertError = (error: unknown) => {
    body.prepend(h("p", { class: "error", textContent: error instanceof Error ? error.message : String(error) }));
  };

  auto.addEventListener("change", async () => {
    auto.disabled = true;
    try {
      const settings = await api<Settings>("/settings");
      const saved = await api<Settings>("/settings", { method: "PUT", body: JSON.stringify({ ...settings, auto_deploy: auto.checked }) });
      if (data) data.auto = Boolean(saved.auto_deploy);
      draw();
    } catch (error) {
      auto.checked = !auto.checked;
      alertError(error);
    }
    auto.disabled = false;
  });
  only.addEventListener("change", () => {
    deployOnlyAction = only.checked;
    draw();
  });
  compactCards.addEventListener("change", () => {
    deployCompact = compactCards.checked;
    try { localStorage.setItem(DEPLOY_COMPACT_PREF, deployCompact ? "1" : "0"); } catch { /* optional display preference */ }
    draw();
  });
  refresh.addEventListener("click", async () => {
    if (!data || busy()) return;
    fullBusy = true;
    draw();
    let failure: unknown = null;
    try { data = await api<DeployView>("/deploy/refresh", { method: "POST" }); }
    catch (error) { failure = error; }
    finally {
      fullBusy = false;
      draw();
      if (failure) alertError(failure);
    }
  });
  try {
    data = await api<DeployView>("/deploy");
    draw();
  } catch (error) {
    showError(body, error);
  }
}

// ---------- Shell ----------

let statusCache: Status | null = null;

async function refreshStatus(): Promise<void> {
  try {
    statusCache = await api<Status>("/status");
    setConnection(true);
    showPendingApprovals(statusCache.pending_approvals ?? 0);
    badge.hidden = !statusCache.draft_unsent;
    statusLine.textContent = statusCache.scheduler_error
      ? `Worklog hatası: ${statusCache.scheduler_error}`
      : statusCache.auto_send
        ? `Worklog ${statusCache.run_at}'da girilir · ${statusCache.backend}`
        : `Worklog taslağı ${statusCache.run_at}'da hazırlanır, gönderim sizde · ${statusCache.backend}`;
    statusLine.className = statusCache.scheduler_error ? "error" : "";
    if (statusCache.version) {
      // The running build is always visible, so a stale background TED is easy to spot.
      statusLine.textContent += ` · Hangar ${statusCache.version}`;
      const logo = document.querySelector("header > strong");
      if (logo) logo.setAttribute("title", `Hangar ${statusCache.version}`);
      document.title = `Hangar ${statusCache.version}`;
    }
    // A half-finished update is never reopened or retried by itself, so say so here.
    statusLine.title = statusCache.update_attention ?? "";
    if (statusCache.update_attention) {
      statusLine.textContent += " · Güncelleme tamamlanamadı: Ayarlar > Güncellemeler";
      statusLine.className = "error";
    }
  } catch (error) {
    statusLine.textContent =
      error instanceof ApiError && error.status === 401
        ? "Oturum anahtarı yok: daemon'ın yazdığı adresi açın."
        : "Daemon'a ulaşılamıyor.";
    statusLine.className = "error";
    setConnection(false);
  }
}

// ---------- Status bar ----------
// Bottom bar: daemon connection, running operations (Output), pending approvals, active dock tab.
const sbConn = document.getElementById("sb-conn")!;
const sbOps = document.getElementById("sb-ops")!;
const sbApprovals = document.getElementById("sb-approvals")!;
const sbPanel = document.getElementById("sb-panel")!;
// Browser uses the HTML footer; the actual native shell owns a separate,
// nonprivileged status child. Simulated desktop/browser pages keep the footer.
const nativeStatus = Boolean((window as Window & {__TED_NATIVE_STATUS__?:boolean}).__TED_NATIVE_STATUS__);
document.documentElement.classList.toggle("ted-native-status",nativeStatus);
function setConnection(ok: boolean): void {
  sbConn.textContent = ok ? "● Daemon bağlı" : "● Daemon yok";
  sbConn.className = "sb-item " + (ok ? "sb-ok" : "sb-bad");
}
function showPendingApprovals(pending: number): void {
  sbApprovals.hidden = !pending;
  sbApprovals.textContent = `${pending} onay bekliyor`;
  // Activity-bar style badge on the sidebar entry (hidden from the accessible name).
  const tab = document.querySelector<HTMLElement>('#sidebar [data-view="approvals"]');
  if (tab) {
    tab.querySelector(".tab-badge")?.remove();
    if (pending > 0) tab.append(h("span", { class: "tab-badge", ariaHidden: "true", textContent: pending > 99 ? "99+" : String(pending) }));
  }
}
// Names of running operations only (no history). One request at a time, bounded by a timeout,
// and none while the Output tab shows the same data or the window is hidden.
let dockActive: string | null = null;
let opsPending = false;
let opsGeneration = 0;
function paintOps(active: readonly string[]): void {
  if(nativeStatus)return;
  const names=active.slice(0,8);
  sbOps.textContent = names.length ? `${names.length} işlem sürüyor: ${names.join(" · ")}` : "Çalışan işlem yok";
  sbOps.classList.toggle("sb-busy",names.length>0);
}
async function refreshOps(): Promise<void> {
  if (nativeStatus || opsPending || dockActive === "output" || document.hidden) return;
  const seq=opsGeneration;
  opsPending = true;
  const controller = new AbortController();
  const timeout = window.setTimeout(() => controller.abort(), 3000);
  try {
    const out = await api<{ active: string[] }>("/activity", { signal: controller.signal });
    // A response started before opening Output must not replace its newer data.
    if(seq===opsGeneration&&dockActive!=="output")paintOps(out.active);
  } catch { /* the connection indicator already reports the daemon state */ }
  finally { window.clearTimeout(timeout); opsPending = false; }
}
const panelNames: Record<string, string> = { terminal: "Terminal", output: "Output", trace: "Trace", pods: "Pod logları" };

// ---------- Jenkins ----------

type JenkinsOutcome = "building" | "success" | "unstable" | "failure" | "aborted" | "not_built" | "unknown";
type JenkinsBuild = { number: number; outcome: JenkinsOutcome; started: number; duration_seconds: number; url: string | null };
type JenkinsJob = {
  name: string;
  url: string | null;
  builds: JenkinsBuild[];
  failure_log: { build: number; lines: string } | null;
  error: string | null;
};
type JenkinsView = {
  enabled: boolean;
  interval_seconds: number;
  auto_poll: boolean;
  state: { checked_at: number | null; jobs: JenkinsJob[]; errors: string[] };
};

const JENKINS_OUTCOMES: Record<JenkinsOutcome, [string, string, number]> = {
  failure: ["Başarısız", "failed", 0],
  unstable: ["Kararsız", "failed", 1],
  building: ["Çalışıyor", "indeterminate", 2],
  aborted: ["İptal", "", 3],
  not_built: ["Çalışmadı", "", 4],
  unknown: ["Bilinmiyor", "", 5],
  success: ["Başarılı", "done", 6],
};
const jenkinsOpen = new Set<string>();
let jenkinsOnlyProblems = false;

async function renderJenkins(): Promise<void> {
  if(activeScreen!=='jenkins')return;
  const target=view;
  const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
  const info = h("span", { class: "muted small" });
  const refresh = h("button", { type: "button", textContent: "Şimdi kontrol et" });
  const only = h("input", { type: "checkbox", checked: jenkinsOnlyProblems });
  target.replaceChildren(h("div", { class: "bar" }, h("label", { class: "toggle" }, only, " Yalnız sorunlular"), h("span", { class: "grow" }), info, refresh), body);
  let data: JenkinsView | null = null;
  const logs = new Map<string, string>();
  const minutes = (s: number) => (s >= 60 ? `${Math.floor(s / 60)} dk ${s % 60} sn` : `${s} sn`);

  const rank = (j: JenkinsJob) => JENKINS_OUTCOMES[j.builds[0]?.outcome ?? "unknown"][2];

  const draw = () => {
    if (!data) return;
    info.textContent = `${data.state.checked_at ? `son kontrol ${ago(data.state.checked_at * 1000)} önce` : "henüz kontrol edilmedi"} · ${data.auto_poll ? `${Math.round(data.interval_seconds / 60)} dk'da bir` : "manuel kontrol"}`;
    if (!data.enabled) {
      body.replaceChildren(emptyState("Jenkins izleme kapalı", "Build durumlarını görmek için ted.toml içinde [jenkins] enabled = true yapın. Jenkins yalnız okunur; build tetiklenmez.", openSettingsButton()));
      return;
    }
    const jobs = data.state.jobs
      .filter((j) => !jenkinsOnlyProblems || rank(j) < 2 || j.error)
      .sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
    const out: (Node | string)[] = data.state.errors.map((e) => h("p", { class: "error", textContent: e }));
    out.push(h("div", { class: "list" }, ...(jobs.length ? jobs.map(card) : [h("p", { class: "muted pad", textContent: "Job yok." })])));
    body.replaceChildren(...out);
  };

  const card = (job: JenkinsJob): HTMLElement => {
    const last = job.builds[0];
    const [label, kind] = JENKINS_OUTCOMES[last?.outcome ?? "unknown"];
    const open = jenkinsOpen.has(job.name);
    const lines: (Node | string)[] = [];
    if (last) {
      lines.push(
        h(
          "div",
          { class: "sub" },
          `#${last.number} · ${last.started ? `${ago(last.started * 1000)} önce` : ""}${last.outcome === "building" ? "" : ` · ${minutes(last.duration_seconds)}`} `,
          last.url && safeHref(last.url) ? h("a", { href: safeHref(last.url) ?? "", target: "_blank", rel: "noopener noreferrer", textContent: "aç" }) : null,
        ),
      );
    }
    if (job.error) lines.push(h("div", { class: "sub error", textContent: job.error }));
    if (open) {
      lines.push(h("ul", { class: "sub" }, ...job.builds.map((b) => h("li", {}, `#${b.number} · ${JENKINS_OUTCOMES[b.outcome][0]}${b.outcome === "building" ? "" : ` · ${minutes(b.duration_seconds)}`}`))));
      const failed = job.builds.find((b) => b.outcome === "failure" || b.outcome === "unstable");
      const text = failed ? logs.get(`${job.name}/${failed.number}`) : undefined;
      if (text !== undefined) lines.push(h("pre", { class: "sub", textContent: text }));
    }
    const actions: HTMLElement[] = [];
    const details = h("button", { type: "button", class: "ghost", textContent: open ? "Gizle" : "Ayrıntı" });
    details.addEventListener("click", () => {
      if (open) jenkinsOpen.delete(job.name);
      else {
        jenkinsOpen.add(job.name);
        const failed = job.builds.find((b) => b.outcome === "failure" || b.outcome === "unstable");
        if (failed && job.failure_log?.build === failed.number) logs.set(`${job.name}/${failed.number}`, job.failure_log.lines);
        else if (failed && !logs.has(`${job.name}/${failed.number}`)) void loadLog(job, failed.number);
      }
      draw();
    });
    actions.push(details);
    return h("div", { class: "row deploy" }, h("span", { class: "key", textContent: job.name }), pill(label, kind), h("span", { class: "actions" }, ...actions), ...lines);
  };

  const loadLog = async (job: JenkinsJob, build: number) => {
    const key = `${job.name}/${build}`;
    logs.set(key, "Log yükleniyor…");
    try {
      const r = await api<{ log: string }>(`/jenkins/log?job=${encodeURIComponent(job.name)}&build=${build}`);
      logs.set(key, r.log);
    } catch (error) {
      logs.set(key, error instanceof Error ? error.message : String(error));
    }
    draw();
  };

  only.addEventListener("change", () => {
    jenkinsOnlyProblems = only.checked;
    draw();
  });
  refresh.addEventListener("click", async () => {
    refresh.disabled = true;
    try {
      data = await api<JenkinsView>("/jenkins/refresh", { method: "POST" });
      draw();
    } catch (error) {
      body.replaceChildren(h("p", { class: "error", textContent: error instanceof Error ? error.message : String(error) }));
    }
    refresh.disabled = false;
  });
  try {
    data = await api<JenkinsView>("/jenkins");
    draw();
  } catch (error) {
    body.replaceChildren(h("p", { class: "error", textContent: error instanceof Error ? error.message : String(error) }));
  }
}

type DaySession={key:string;id:string;agent:string;external_id:string;last_seen_at:string;ended_at:string|null;checkpoint?:string;next_action?:string;repo?:string;branch?:string;analysis_stage?:"analysis"|"development"};
type DayState={focus:string[];focus_sessions:DaySession[];sessions:DaySession[];session_count:number;warnings:string[];deploy:{enabled:boolean;fresh:boolean;checked_at:number|null;items:{env:string;key:string;service:string;phase:string;detail?:string|null}[]}};
function daySignal(title: string, badge: HTMLElement, action: HTMLElement | null, detail?: string | null, subtitle?: string): HTMLElement {
  return h("article",{class:"day-signal"},
    h("div",{class:"day-signal-head"},
      h("div",{class:"day-signal-title"},h("strong",{textContent:title}),subtitle?h("span",{class:"muted small",textContent:subtitle}):null),
      h("div",{class:"day-signal-actions"},badge,action)),
    detail?h("p",{class:"small day-signal-detail",textContent:detail}):null);
}
function dayDeployBadge(phase: string): HTMLElement {
  // Share the Deploy screen vocabulary, including its fail-closed unknown label.
  const [label,kind]=Object.prototype.hasOwnProperty.call(PHASES,phase)?PHASES[phase as DeployPhase]:PHASES.unknown;
  return pill(label,kind);
}
async function renderDay():Promise<void>{
  if(activeScreen!=='today')return;
  const target=view;
  const day=h("div",{class:"daydesk"});
  const focus=h("section",{class:"day-card"});
  const sessions=h("section",{class:"day-card"});
  const signals=h("section",{class:"day-card",ariaLabel:"Bekleyen kararlar"});
  const localQueue=h("section",{class:"day-card local-today-queue",ariaLabel:"Yerel öneri kuyruğu"});
  const msg=h("p",{class:"muted small",role:"status"});
  const refresh=h("button",{type:"button",textContent:"Yerel durumu yenile"});
  day.append(h("div",{class:"day-hero"},h("div",{},h("p",{class:"muted small",textContent:new Date().toLocaleDateString("tr-TR",{weekday:"long",day:"numeric",month:"long",year:"numeric"})}),h("h1",{textContent:"Günüm"}),h("p",{class:"muted",textContent:"Üç odak işi. Bekleyen kararlar. Kaldığın yerden devam."})),refresh),
    h("div",{class:"day-grid"},h("div",{class:"day-side"},focus,localQueue),h("div",{class:"day-side"},signals,sessions)),morningPanel(),msg);
  target.replaceChildren(day);
  const pin=h("input",{placeholder:"Jira anahtarı (örn. PROJ-123)",ariaLabel:"Odak Jira anahtarı",type:"text"});
  const add=h("button",{type:"button",textContent:"Sabitle",class:"primary"});
  const pick=h("button",{type:"button",textContent:"Jira işlerine git"});pick.addEventListener("click",()=>show("issues"));
  const result=h("div");
  const signalMsg=h("p",{class:"muted",role:"status",textContent:"Review ve build kaynakları henüz sorgulanmadı."});
  const fetchSignals=h("button",{type:"button",textContent:"Review ve build sinyallerini getir"});
  fetchSignals.addEventListener("click",async()=>{
    fetchSignals.disabled=true;signalMsg.textContent="Kaynaklar okunuyor…";
    result.replaceChildren();
    try{
      const r=await workspaceRequest<{decision_rows:MorningDecision[]}>({action:"morning"});
      if(!document.contains(day))return;
      // Keep sources with required actions or unavailable evidence, not clear Jira task rows.
      const rows=r.decision_rows.filter(x=>x.state!=="clear"&&(x.source!=="Jira"||x.state==="unavailable"||x.state==="stale"));
      // Keep the counted snapshot available in this panel. Expanding it must not
      // fetch another snapshot or drop a later source's unavailable evidence.
      const previewLimit=8;
      const card=(x:MorningDecision)=>daySignal(x.title,pill(x.state==="action"?"Takip et":"Veri doğrulanmadı",x.state==="action"?"indeterminate":""),x.url&&/^https?:\/\//i.test(x.url)?h("a",{href:x.url,target:"_blank",rel:"noopener noreferrer",class:"day-signal-action",textContent:"Kaynağı aç"}):null,x.blocker,x.source+" · "+x.next_action);
      const records=h("div",{id:"day-decision-results",role:"region",ariaLabel:"Review ve build kayıtları"},...rows.slice(0,previewLimit).map(card));
      if(rows.length>previewLimit){
        const hiddenCounts=new Map<string,number>();
        for(const row of rows.slice(previewLimit))hiddenCounts.set(row.source,(hiddenCounts.get(row.source)||0)+1);
        const hiddenSummary="Gizli kaynaklar: "+Array.from(hiddenCounts,([source,count])=>`${source}: ${count}`).join(" · ");
        const shown=h("p",{class:"muted small",role:"status"});
        const hiddenInfo=h("p",{class:"muted small",textContent:hiddenSummary});
        const toggle=h("button",{type:"button"});
        toggle.setAttribute("aria-controls",records.id);
        const controls=h("div",{},shown,toggle);
        let expanded=false;
        const updatePage=()=>{
          shown.textContent=`${expanded?rows.length:previewLimit}/${rows.length} gösteriliyor`;
          toggle.textContent=expanded?`İlk ${previewLimit} kaydı göster`:`Kalan ${rows.length-previewLimit} kaydı göster`;
          toggle.setAttribute("aria-expanded",String(expanded));
          if(expanded)hiddenInfo.remove();else controls.append(hiddenInfo);
        };
        toggle.addEventListener("click",()=>{
          expanded=!expanded;
          if(expanded)records.append(...rows.slice(previewLimit).map(card));
          else while(records.childElementCount>previewLimit)records.lastElementChild!.remove();
          updatePage();
        });
        updatePage();result.replaceChildren(controls,records);
      }else result.replaceChildren(records);
      signalMsg.textContent=rows.length?rows.length+" sinyal · "+new Date().toLocaleTimeString("tr-TR"):"Kaynakların döndürdüğü acil sinyal yok.";
    }catch(e){signalMsg.textContent=String(e);}finally{fetchSignals.disabled=false;}
  });
  let cached:MainTask[]=tasks;
  if(!cached.length){try{cached=(JSON.parse(localStorage.getItem(ISSUES_CACHE)||"{}").tasks??[]) as MainTask[];}catch{cached=[];}}
  const title=(key:string)=>cached.find(t=>t.key===key)?.summary||"Jira başlığı henüz okunmadı";
  const open=(key:string,label="İşi aç")=>{const b=h("button",{type:"button",class:"linkish",textContent:label});b.addEventListener("click",()=>openWorkspaceIssue(key));return b;};
  let refreshing=false,redrawPending=false;
  const draw=async()=>{
    // A focus mutation can complete while an older overview is in flight.
    // Coalesce successful edits, but never render/enqueue the superseded scope.
    if(refreshing){redrawPending=true;localTodayLoading(localQueue,true);return;}
    refreshing=true;refresh.disabled=true;
    localTodayLoading(localQueue);
    try{
      const data=await workspaceRequest<DayState>({action:"overview"});
      if(!day.isConnected||redrawPending)return;
      focus.replaceChildren(h("div",{class:"day-title"},h("h2",{textContent:"Odak işlerim"}),pill(data.focus.length+"/3")),
       h("p",{class:"muted small",textContent:"Sıralamayı sen belirlersin. Hangar başka bir işi sessizce öne almaz."}),
       ...data.focus.map((key,index)=>{
        const info=data.focus_sessions.find(s=>s.key===key);
        const rm=h("button",{type:"button",class:"ghost",textContent:"Kaldır",ariaLabel:key+" odaktan kaldır"});
        rm.addEventListener("click",async()=>{try{await workspaceRequest({action:"focus_remove",key});await draw();}catch(e){showError(msg,e);}});
        return h("article",{class:"focus-item"},h("div",{class:"session-head"},h("span",{class:"focus-number",textContent:String(index+1)}),h("strong",{textContent:key}),rm),
         h("h3",{textContent:title(key)}),info?.next_action?h("p",{class:"session-next",textContent:"Sıradaki: "+info.next_action}):h("p",{class:"muted small",textContent:"Sıradaki adım henüz kaydedilmedi."}),open(key));
       }),
       ...(data.focus.length?[]:[h("p",{class:"muted",textContent:"Bugün hangi üç iş önemli? Jira anahtarıyla sabitle veya İşler ekranından seç."})]),
       h("div",{class:"bar"},pin,add),pick);
      add.disabled=data.focus.length>=3;
      sessions.replaceChildren(h("div",{class:"day-title"},h("h2",{textContent:"Son oturumlar"}),pill(data.session_count+" kayıt")),
       h("p",{class:"muted small",textContent:"Son kayıtlar; Claude'un canlı process durumu değildir."}),
       ...data.sessions.slice(0,5).map(s=>h("article",{class:"day-session"},h("div",{class:"session-head"},open(s.key,s.key),pill(s.ended_at?"Kapalı kayıt":"Açık kayıt")),h("strong",{textContent:title(s.key)}),h("p",{class:"muted small",textContent:s.agent+(s.analysis_stage==="analysis"?" · Analiz":s.analysis_stage==="development"?" · Development":"")+" · "+s.last_seen_at.slice(0,16).replace("T"," ")}),s.next_action?h("p",{textContent:"Sıradaki: "+s.next_action}):null)),
       ...(data.sessions.length?[]:[h("p",{class:"muted",textContent:"Jira işinin altında bir Claude veya Copilot oturumu bağladığında burada görünür."})]));
      const dep=data.deploy;
      signals.replaceChildren(h("div",{class:"day-title"},h("h2",{textContent:"Bekleyen kararlar"}),pill("Manuel","indeterminate")),
       h("h3",{textContent:"Deploy önbelleği"}),
       h("p",{class:"muted small day-signal-meta",textContent:!dep.enabled?"Deploy izleme kapalı.":!dep.fresh?"Güncel deploy kanıtı yok; Servisler'den doğrula.":dep.checked_at&&Number.isFinite(dep.checked_at)?"Son kontrol: "+new Date(dep.checked_at*1000).toLocaleString("tr-TR",{dateStyle:"short",timeStyle:"medium"}):"Son kontrol zamanı bilinmiyor."}),
       ...(dep.enabled&&dep.fresh?dep.items.map(r=>{
         const action=open(r.key);action.classList.add("day-signal-action");action.setAttribute("aria-label","İşi aç: "+r.key);
         return daySignal(r.env+" · "+r.service,dayDeployBadge(r.phase),action,r.detail,r.key);
       }):[]),
       ...(dep.enabled&&dep.fresh&&!dep.items.length?[h("p",{class:"muted small",textContent:"Son önbellekte aksiyon gerektiren deploy yok."})]:[]),
       h("h3",{textContent:"Review / Build"}), fetchSignals,signalMsg,result);
      msg.textContent=data.warnings.join(" · ");
      void drawLocalToday(localQueue,data.focus,data.sessions.slice(0,5).map(s=>s.key),open);
    }catch(e){if(day.isConnected&&!redrawPending){localTodayFailure(localQueue);showError(msg,e);}}
    finally{
      refreshing=false;refresh.disabled=false;
      if(redrawPending){redrawPending=false;if(day.isConnected)void draw();}
    }
  };
  add.addEventListener("click",async()=>{if(!pin.value.trim())return;try{await workspaceRequest({action:"focus_add",key:pin.value.trim().toUpperCase()});pin.value="";await draw();}catch(e){showError(msg,e);}});
  refresh.addEventListener("click",()=>void draw());await draw();
}

// Primary destinations are one click away; only service/settings tools have sub-navigation.
const navGroups: Record<string,[string,string][]> = {
  today: [], issues: [], project: [], prs: [], worklog: [], approvals: [], confluence: [], files: [],
  services: [["deploy","Deploy"],["jenkins","Jenkins"],["compare","Karşılaştır"],["errors","Hata Takibi · Analiz"]],
  config: [["config","Ayarlar"],["live","Canlı sürümler"],["agents","Agent Manager"],["performance","Performans"],["prompt-review","AI · Prompt"],["ai-ui-actions","AI · Arayüz eylemleri"]],
};
let activeScreen = "today";
let projectIssueKey="";
const projectExplorer=new ProjectExplorer(key=>{projectIssueKey=key;issueTabs.open(key);renderIssueTabs();});
// A settings form may hold drafts not yet reflected in the TOML textarea.
// Track edits conservatively for the lifetime of the mounted form; reloading
// the saved config establishes a new baseline, including dynamic controls.
let configEditRevision=0;
let configExitReady:(()=>boolean)|undefined;
let manualUpdateExit:{view:HTMLElement;until:number}|undefined;
for(const type of ["input","change"]) document.addEventListener(type,()=>{
  if(activeScreen==="config")configEditRevision++;
},true);
function configAllowsManualUpdate():boolean {
  return activeScreen==="config" && configExitReady?.()===true;
}
// Text the person typed lives only in its field until it is sent or saved, and
// a field cannot tell us which save (if any) has happened. So every edit is
// remembered (programmatic events count too: failing closed is the safe side)
// and an edited field keeps the screen busy until it is mounted anew, even when
// it is empty again: emptying a saved text is a change too. Choices (select,
// checkbox, radio) may be half of an unsent form and count the same way.
const TEXT_FIELD_TYPES=new Set(["","text","search","url","email","tel","password","number","date","time","datetime-local","month","week"]);
const editedFields=new WeakSet<Element>();
let choiceEdited=false;
const textField=(el:EventTarget|null):el is HTMLInputElement|HTMLTextAreaElement=>el instanceof HTMLTextAreaElement||(el instanceof HTMLInputElement&&TEXT_FIELD_TYPES.has(el.type));
for(const type of ["input","change"]) document.addEventListener(type,event=>{
  const el=event.target;
  if(textField(el))editedFields.add(el);
  else if(el instanceof HTMLSelectElement||el instanceof HTMLInputElement)choiceEdited=true;
},true);
function unsentInput():boolean {
  if(choiceEdited||writesInFlight>0)return true;
  // Voice input keeps its own phases (permission, recording, transcribing,
  // sending, ready draft), some of which leave the field empty or disabled.
  for(const card of Array.from(document.querySelectorAll<HTMLElement>(".ai-ui-card")))if((card as HTMLElement&{tedUpdateBusy?:()=>boolean}).tedUpdateBusy?.()===true)return true;
  for(const el of Array.from(document.querySelectorAll<HTMLInputElement|HTMLTextAreaElement>("textarea, input"))){
    // The terminal's hidden input forwards keys to its process and is fenced natively.
    if(el.classList.contains("xterm-helper-textarea"))continue;
    if(!textField(el))continue;
    // A half-typed number reads as an empty value but is still typed text.
    if(el.validity?.badInput||editedFields.has(el))return true;
    // Text written by code (a voice transcript, a generated draft) fires no
    // event, but it is not the markup's own value either: it counts too.
    // A disabled field still holds its text.
    if(el.value!==""&&!el.readOnly&&el.value!==el.defaultValue)return true;
  }
  return false;
}
// One switch for the whole widening beyond the read-only Files screen.
const UPDATE_WIDEN_BEYOND_FILES=true;
// Screens whose state this check understands. A screen not listed here is
// treated as unknown, and unknown never allows the app to close itself.
const UPDATE_KNOWN_SCREENS=new Set(["today","issues","project","prs","worklog","approvals","confluence","files","deploy","jenkins","compare","errors","live","agents","performance","prompt-review","ai-ui-actions"]);
function updateEditorClean():boolean {
  // A write on its way to the daemon (an autosave, an approval...) is lost by a
  // close on any screen, Files and Settings included. Only the update request
  // itself is not counted (see api()).
  if(writesInFlight>0)return false;
  // Compare drafts live in memory whichever screen is showing, and their cells
  // are contenteditable="plaintext-only", so both are checked explicitly.
  for(const draft of mergeDrafts.values())if(sideDirty(draft,"left")||sideDirty(draft,"right"))return false;
  if(projectExplorer.unsavedFiles().length || root.querySelector(".analysis-workspace[data-dirty=true]") || document.querySelector('dialog[open], [contenteditable]:not([contenteditable="false"])'))return false;
  // The file viewer is read-only and always safe to close.
  if(activeScreen==="files")return !!view.querySelector(".filedesk");
  // Settings hold a draft that is not flagged anywhere else: closing needs the
  // explicit second click, same mounted view, and the still-current clean
  // baseline. A background update cannot close it.
  if(activeScreen==="config")return configAllowsManualUpdate() && manualUpdateExit?.view===view && performance.now()<manualUpdateExit.until;
  // Every other known screen: closing is fine as long as nothing the person
  // typed or chose is still waiting to be sent or saved.
  return UPDATE_WIDEN_BEYOND_FILES && UPDATE_KNOWN_SCREENS.has(activeScreen) && view.isConnected && !unsentInput();
}
// Only the actual native dashboard receives this exact-attempt challenge.
(window as Window & {__tedGuardUpdateExit?:(attempt:string)=>Promise<void>}).__tedGuardUpdateExit=async(attempt)=>{
  const invoke=(window as any).__TAURI__?.core?.invoke;
  if(!invoke)return;
  const clean=updateEditorClean();
  manualUpdateExit=undefined;
  if(!clean){await invoke("update_editor_exit_native",{attempt,clean:false});return;}
  const inert=document.body.inert;
  document.body.inert=true;
  let accepted=false;
  const block=(event:Event)=>{event.preventDefault();event.stopImmediatePropagation();};
  const events=["keydown","beforeinput","paste","pointerdown","click","drop"];
  for(const type of events)window.addEventListener(type,block,true);
  try{accepted=await invoke("update_editor_exit_native",{attempt,clean:true})===true;}
  finally{if(!accepted){document.body.inert=inert;for(const type of events)window.removeEventListener(type,block,true);}}
};
const issueTabs = new IssueTabHistory();
const issueTabsElement = document.getElementById("issue-tabs")!;
function canLeaveIssue(): boolean {
  return !root.querySelector(".analysis-workspace[data-dirty=true]") || confirm("Kaydedilmemiş analiz değişiklikleri var. Bu işten ayrılmak istiyor musun?");
}
function renderIssueTabs(): void {
  issueTabsElement.hidden = !["issues","project"].includes(activeScreen) || !issueTabs.entries().length;
  issueTabsElement.replaceChildren(...issueTabs.entries().map(key => {
    const selected = key === issueTabs.current();
    const open = h("button", {type:"button",textContent:key, ariaPressed:String(selected),title:key});
    open.addEventListener("click",()=>{if(activeScreen==="project"){projectIssueKey=key;issueTabs.open(key);show("project",true);}else if(!openMountedIssueTab?.(key)) openWorkspaceIssue(key);});
    const close = h("button",{type:"button",textContent:"×",ariaLabel:key+" sekmesini kapat"});
    close.addEventListener("click",()=>{
      if (selected && !canLeaveIssue()) return;
      issueTabs.close(key);
      if (selected) { if(activeScreen==="project"){projectIssueKey=issueTabs.current();show("project",true);}else if(!openMountedIssueTab?.(issueTabs.current())){requestedIssue=issueTabs.current();show("issues", true);} }
      else renderIssueTabs();
    });
    const tabElement = h("div",{class:"issue-tab"+(selected?" active":"")},open,close);
    // Middle click closes a tab, like an editor.
    tabElement.addEventListener("mousedown",e=>{if(e.button===1)e.preventDefault();});
    tabElement.addEventListener("auxclick",e=>{if(e.button===1){e.preventDefault();close.click();}});
    return tabElement;
  }));
}
function show(name: string, leaveConfirmed = false, agentInitial?: AgentInitialView): void {
  if (name==="services") name="deploy";
  if (!leaveConfirmed && !canLeaveIssue()) { requestedIssue=""; return; }
  if(activeScreen==="project")projectExplorer.dispose();
  if(name==="confluence" && activeScreen!=="confluence") cfTab="tree";
  manualUpdateExit=undefined;
  configExitReady=undefined;
  choiceEdited=false;
  activeScreen=name;
  if(name==="project"&&projectIssueKey)issueTabs.open(projectIssueKey);
  const group = Object.keys(navGroups).find(k=>k===name||navGroups[k].some(([id])=>id===name))??"issues";
  document.querySelectorAll<HTMLButtonElement>("button.tab").forEach(b=>{
    const selected=b.dataset.view===group;
    b.classList.toggle("active",selected);
    if(selected)b.setAttribute("aria-current","page");else b.removeAttribute("aria-current");
  });
  const secondary = document.getElementById("workspace-nav")!;
  secondary.replaceChildren(...navGroups[group].map(([id,label])=>{
    const btn=h("button",{type:"button",class:"chip"+(id===name?" on":""),textContent:label});
    btn.addEventListener("click",()=>show(id));return btn;
  }));
  secondary.hidden=navGroups[group].length===0;
  refreshWorkspaceNavigationLabel();
  renderIssueTabs();
  const views: Record<string, () => Promise<void>> = { project:async()=>projectExplorer.mount(view,projectIssueKey||issueTabs.current()), today:renderDay,deploy: renderDeploy, jenkins: renderJenkins, worklog: renderWorklog, live: renderLive, errors:renderAnalyzer, files: renderFiles, approvals: renderApprovals, confluence: renderConfluence, compare: renderCompare, prs: renderPrs, agents:()=>renderAgents(agentInitial), config: renderConfig, performance: renderPerformance, "prompt-review": renderPromptReview, "ai-ui-actions": renderAiUiActions };
  view=h("div",{class:"screen-view"});
  root.replaceChildren(view);
  root.scrollTop=0;
  void (views[name]??renderIssues)();
}

document.querySelectorAll<HTMLButtonElement>("button.tab").forEach(b=>b.addEventListener("click",()=>show(b.dataset.view??"issues")));
const desktopTerminal = document.getElementById("desktop-terminal")!;
const isDesktop = Boolean((window as Window & {__TED_DESKTOP__?:boolean}).__TED_DESKTOP__);
function openNativeTerminal(url = "/__ted_terminal"): void {
  utilityDock.openTerminal();
  const height = utilityDock.preferredHeight();
  window.location.href = url + (url.includes("?") ? "&" : "?panel=show&") + "height=" + height;
}
if(isDesktop){desktopTerminal.hidden=false;desktopTerminal.addEventListener("click",()=>utilityDock.terminalSelected()?utilityDock.select(null):openNativeTerminal());}

// Quick pick: cached issues, screens and shell commands. Never polls remote systems.
// Plain text searches screens and issues; a leading ">" lists commands only.
type PaletteItem = { label: string; group: string; hint?: string; run: () => void };
function paletteFuzzy(query: string, text: string): number[] | null {
  if (!query) return [];
  const hay = text.toLocaleLowerCase("tr"), needle = query.toLocaleLowerCase("tr");
  const at = hay.indexOf(needle);
  if (at >= 0) return Array.from({ length: needle.length }, (_, i) => at + i);
  const hits: number[] = [];
  let from = 0;
  for (const ch of needle) {
    if (ch === " ") continue;
    const found = hay.indexOf(ch, from);
    if (found < 0) return null;
    hits.push(found); from = found + 1;
  }
  // Scattered letters are not a match: the hits must stay reasonably close together.
  return hits.length > 1 && hits[hits.length - 1] - hits[0] + 1 > hits.length * 2 + 1 ? null : hits;
}
function paletteScore(hits: number[], textLength: number): number {
  if (!hits.length) return 0;
  const span = hits[hits.length - 1] - hits[0] + 1;
  return span * 4 + hits[0] + textLength / 20 - (hits.every((h, i) => i === 0 || h === hits[i - 1] + 1) ? 30 : 0);
}
function paletteLabel(text: string, hits: number[]): HTMLElement {
  const out = h("span", { class: "pk-label" });
  const marked = new Set(hits);
  let run = "", on = false;
  const flush = () => { if (!run) return; out.append(on ? h("mark", { textContent: run }) : document.createTextNode(run)); run = ""; };
  Array.from(text).forEach((ch, i) => { const m = marked.has(i); if (m !== on) { flush(); on = m; } run += ch; });
  flush();
  return out;
}
function setupCommandPalette(): void {
  const dialog=document.getElementById("command-palette") as HTMLDialogElement;
  const query=document.getElementById("command-query") as HTMLInputElement;
  const results=document.getElementById("command-results")!;
  results.setAttribute("role","listbox");
  const hint=h("div",{class:"pk-foot",textContent:"↑↓ gezin · Enter seç · Esc kapat · > yazarak komutlar"});
  dialog.append(hint);
  const screens: [string,string,string?][] = [
    ["Günüm","today","Alt+1"],["İşler","issues","Alt+2"],["Proje / Explorer","project","Alt+3"],["PR'lar","prs","Alt+4"],
    ["Deploy / Servisler","deploy","Alt+5"],["Jenkins","jenkins"],["Hata Takibi · Analiz","errors"],["Karşılaştır","compare"],
    ["Worklog","worklog","Alt+6"],["Onaylar","approvals","Alt+7"],["Dokümanlar","confluence","Alt+8"],["Dosyalar","files","Alt+9"],
    ["Ayarlar","config","Ctrl+,"],["Canlı sürümler","live"],["AI · Prompt","prompt-review"],["AI · Arayüz eylemleri","ai-ui-actions"],
  ];
  const screenItems: PaletteItem[] = screens.map(([label,id,key])=>({label,group:"Ekranlar",hint:key,run:()=>show(id)}));
  const panelItems: PaletteItem[] = [
    {label:"Pod logları",group:"Paneller",run:()=>utilityDock.select("pods")},
    {label:"Trace",group:"Paneller",run:()=>utilityDock.select("trace")},
    {label:"Output",group:"Paneller",run:()=>utilityDock.select("output")},
    ...(isDesktop?[{label:"Terminal",group:"Paneller",run:()=>openNativeTerminal()}]:[]),
  ];
  const commandItems: PaletteItem[] = [
    {label:"Kenar çubuğunu aç/kapat",group:"Komutlar",hint:"Ctrl+B",run:toggleShellSidebar},
    {label:"Alt paneli aç/kapat",group:"Komutlar",hint:"Ctrl+J",run:()=>utilityDock.select(utilityDock.activePanel()===null?lastDockPanel:null)},
    {label:"Odak modu (Zen) aç/kapat",group:"Komutlar",hint:"Ctrl+Alt+Z",run:toggleShellZen},
    {label:"Tema: sıradakine geç",group:"Komutlar",run:cycleShellTheme},
    ...SHELL_THEMES.map(([id,name])=>({label:"Tema: "+name,group:"Komutlar",run:()=>setShellTheme(id)})),
  ];
  const draw=()=>{
    const raw=query.value, commandsOnly=raw.trimStart().startsWith(">"), q=(commandsOnly?raw.trimStart().slice(1):raw).trim();
    let searchable=tasks;
    if(!searchable.length){try{searchable=(JSON.parse(localStorage.getItem(ISSUES_CACHE)??"{}") as {tasks?:MainTask[]}).tasks??[];}catch{/* optional cache */}}
    let pool: PaletteItem[];
    if(commandsOnly)pool=[...commandItems,...screenItems.map(i=>({...i,group:"Git"})),...panelItems];
    else{
      pool=[...screenItems,...panelItems];
      if(q)pool.push(...commandItems);
      else{
        const recent=issueTabs.entries().slice().reverse().map(key=>({label:key+" · "+(searchable.find(t=>t.key===key)?.summary??"Jira işi"),group:"Son açılanlar",run:()=>openWorkspaceIssue(key)}));
        pool=[...recent.slice(0,5),...pool];
      }
      pool.push(...searchable.filter(t=>q&&[t.key,t.summary].some(v=>paletteFuzzy(q,v)))
        .slice(0,40).map(t=>({label:t.key+" · "+t.summary,group:"İşler",run:()=>openWorkspaceIssue(t.key)})));
      const key=raw.trim().toUpperCase();
      if(/^[A-Z][A-Z0-9_-]*-\d+$/.test(key)&&!searchable.some(t=>t.key===key))pool.unshift({label:key+" · Jira işini aç",group:"İşler",run:()=>openWorkspaceIssue(key)});
    }
    const scored=pool.map((item,order)=>{const hits=paletteFuzzy(q,item.label);return hits?{item,hits,order,score:paletteScore(hits,item.label.length)}:null;})
      .filter((m): m is {item:PaletteItem;hits:number[];order:number;score:number}=>m!==null);
    if(q)scored.sort((x,y)=>x.score-y.score||x.order-y.order);
    const shown=(q?scored.slice(0,30):scored);
    const nodes: HTMLElement[]=[];let lastGroup="";
    shown.forEach(({item,hits},i)=>{
      if(!q&&item.group!==lastGroup){nodes.push(h("div",{class:"pk-group",role:"presentation",textContent:item.group}));}
      lastGroup=item.group;
      const btn=h("button",{type:"button",role:"option",id:"pk-"+i,class:"pk-item"},paletteLabel(item.label,hits),
        ...(q&&item.group!=="Ekranlar"?[h("span",{class:"pk-kind",textContent:item.group})]:[]),
        ...(item.hint?[h("kbd",{textContent:item.hint})]:[]));
      btn.addEventListener("click",()=>{dialog.close();item.run();});
      btn.addEventListener("mousemove",()=>setActive(i));
      nodes.push(btn);
    });
    results.replaceChildren(...nodes,...(shown.length?[]:[h("p",{class:"muted pad",textContent:"Eşleşme yok."})]));
    active=-1;setActive(0);
  };
  let active=-1;
  const options=()=>Array.from(results.querySelectorAll<HTMLButtonElement>("button.pk-item"));
  const setActive=(index:number)=>{
    const list=options();if(!list.length){query.removeAttribute("aria-activedescendant");return;}
    active=Math.max(0,Math.min(index,list.length-1));
    list.forEach((b,i)=>{b.classList.toggle("active",i===active);b.setAttribute("aria-selected",String(i===active));});
    query.setAttribute("aria-activedescendant",list[active].id);
    list[active].scrollIntoView({block:"nearest"});
  };
  const open=(prefix="")=>{if(dialog.open)return;query.value=prefix;draw();dialog.showModal();query.focus();};
  document.getElementById("command-toggle")!.addEventListener("click",()=>open());
  document.getElementById("command-close")!.addEventListener("click",()=>dialog.close());
  query.addEventListener("input",draw);
  dialog.addEventListener("keydown",e=>{
    if(e.key==="Escape"){e.preventDefault();dialog.close();}
    else if(e.key==="Enter"){e.preventDefault();options()[Math.max(active,0)]?.click();}
    else if(e.key==="ArrowDown"||e.key==="ArrowUp"){
      e.preventDefault();const n=options().length;if(n)setActive(e.key==="ArrowDown"?(active+1)%n:(active-1+n)%n);
    }
  });
  document.addEventListener("keydown",e=>{
    const mod=e.ctrlKey||e.metaKey;
    if(mod&&e.key.toLowerCase()==="k"){e.preventDefault();open();}
    else if(mod&&e.shiftKey&&e.key.toLowerCase()==="p"){e.preventDefault();if(dialog.open){query.value=">";draw();}else open(">");}
  });
}
const outputPanel=createOutputPanel(document.getElementById("output-panel")!,()=>utilityDock.select(null),paintOps);
const showOutput=outputPanel.show;
const showPods=createPodsPanel(document.getElementById("pods-panel")!,()=>utilityDock.select(null));
let traceMounted=false;
const tracePanel=document.getElementById("trace-panel")!;
const utilityDock=new UtilityDock({
  showOutput,showPods,
  showTrace:()=>{
    if(traceMounted)return;
    traceMounted=true;
    tracePanel.replaceChildren(h("p",{class:"muted",textContent:"Trace ayarları yükleniyor…"}));
    void renderTrace(tracePanel).then(()=>{
      if(!tracePanel.querySelector("input")){
        traceMounted=false;
        const retry=h("button",{type:"button",textContent:"Trace'i yeniden aç"});
        retry.addEventListener("click",()=>{utilityDock.select(null);utilityDock.select("trace");});
        tracePanel.append(retry);
      }
    });
  },
  hideTerminal:()=>{if(isDesktop)window.location.href="/__ted_terminal?panel=hide";},
  maximizeTerminal:maximized=>{if(isDesktop)window.location.href="/__ted_terminal?panel="+(maximized?"maximize":"restore");},
});
// The native host reports layout only, including after same-webview re-docking.
const nativeDockWindow=window as Window & {__TED_NATIVE_DOCK__?:NativeDockState};
window.addEventListener("ted:native-dock-layout",()=>{if(nativeDockWindow.__TED_NATIVE_DOCK__)utilityDock.nativeChanged(nativeDockWindow.__TED_NATIVE_DOCK__);});
if(isDesktop&&nativeDockWindow.__TED_NATIVE_DOCK__)utilityDock.nativeChanged(nativeDockWindow.__TED_NATIVE_DOCK__);
setupCommandPalette();
initShellPrefs();
// Editor-style shortcuts. Alt+digit (not Ctrl) because browsers reserve Ctrl+digit for their own tabs.
let lastDockPanel: "output" | "trace" | "pods" = "output";
const shellViewOrder = ["today", "issues", "project", "prs", "services", "worklog", "approvals", "confluence", "files"];
shellViewOrder.forEach((view, i) => {
  const tab = document.querySelector<HTMLElement>("#sidebar [data-view=\"" + view + "\"]");
  if (tab) tab.title = (tab.textContent ?? "").trim() + " (Alt+" + (i + 1) + ")";
});
document.addEventListener("keydown", e => {
  if (e.defaultPrevented || e.shiftKey) return;
  const mod = e.ctrlKey || e.metaKey;
  if (mod && !e.altKey && e.key.toLowerCase() === "b") { e.preventDefault(); toggleShellSidebar(); }
  else if (mod && !e.altKey && e.key.toLowerCase() === "j") {
    e.preventDefault();
    const active = utilityDock.activePanel();
    if (active === "output" || active === "trace" || active === "pods") { lastDockPanel = active; utilityDock.select(null); }
    else if (active === null) utilityDock.select(lastDockPanel);
  }
  else if (mod && e.altKey && e.key.toLowerCase() === "z") { e.preventDefault(); toggleShellZen(); }
  else if (e.key === "Escape" && document.body.classList.contains("zen") && !document.querySelector("dialog[open]")) setShellZen(false);
  else if (mod && !e.altKey && e.key === ",") { e.preventDefault(); show("config"); }
  else if (e.altKey && !mod && /^[1-9]$/.test(e.key) && shellViewOrder[Number(e.key) - 1]) { e.preventDefault(); show(shellViewOrder[Number(e.key) - 1]); }
});
let reportedPanel: string | null = null;
let panelSignal: number | undefined;
utilityDock.onChange = active => {
  const was = dockActive;
  dockActive = active;
  if(was!==active)opsGeneration++;
  if(was==="output"&&active!=="output")void refreshOps();
  sbPanel.textContent = active ? "Alt panel: " + panelNames[active] : "";
  if(nativeStatus && active!==reportedPanel) {
    if(panelSignal!==undefined)window.clearTimeout(panelSignal);
    // UtilityDock may just have requested a native park; send the bounded
    // panel enum as a separate deferred navigation, not an overlapping one.
    panelSignal=window.setTimeout(()=>{
      reportedPanel=dockActive;
      window.location.href="/__ted_status_panel?panel="+(dockActive??"none");
    },50);
  }
};
sbOps.addEventListener("click", () => utilityDock.select("output"));
sbApprovals.addEventListener("click", () => show("approvals"));
if(nativeStatus){
  window.addEventListener("ted:status-open-output",()=>utilityDock.select("output"));
  window.addEventListener("ted:status-open-approvals",()=>show("approvals"));
}else{
  void refreshOps();
  setInterval(() => void refreshOps(), 5_000);
}
void refreshStatus();
setInterval(() => void refreshStatus(), 60_000);
show(shellIsWorkspace()?"issues":"today");

// ---------- Graylog analyzer ----------
// Scans several days of Graylog (a daemon job, so the screen stays responsive), groups errors
// by exception class and lets the user mark groups as examined, add notes and keep reports.

type AnFrame = { method: string; file: string | null; line: string | null };
type AnSample = { id: string; timestamp: string; source: string; url: string | null; message: string | null; full_message: string };
type AnOccurrence = { key: string; message: string | null; url: string | null; count: number; first: string; last: string; samples: AnSample[] };
type AnGroup = {
  key: string;
  count: number;
  first: string;
  last: string;
  messages: string[];
  urls: string[];
  frames: AnFrame[];
  caused_by: string[];
  occurrences: AnOccurrence[];
  daily: Record<string, number>;
};
type AnResult = {
  query_id: string;
  query_label: string;
  environment: string;
  from: string;
  to: string;
  scanned: number;
  grouped: number;
  ignored: number;
  groups: AnGroup[];
  stats: { requests: number; took_ms: number; partial: boolean; reason: string };
  warnings: string[];
};
type AnQuery = { id: string; label: string; query: string; description: string; kind: string; group_field: string; user?: boolean };
type AnConfig = { days: number; queries: AnQuery[]; environments: TraceEnv[] };
type AnStatus = "new" | "in-progress" | "done";
type AnReport = {
  id: string;
  created_at: string;
  name: string;
  environment: string;
  query_label: string;
  from: string;
  to: string;
  scanned: number;
  status: AnStatus;
  groups: AnGroup[];
  examined: Record<string, boolean>;
  notes: Record<string, string>;
};
type AnSummary = { id: string; created_at: string; name: string; query_label: string; environment: string; status: AnStatus; groups: number; examined: number };
type AnJob = { done: boolean; progress?: { phase: string; requests: number; messages: number; windows_done: number; windows_estimate: number }; result?: AnResult; error?: string };

const analyzerState = {
  config: null as AnConfig | null,
  query: "",
  env: "",
  days: 0,
  from: "",
  to: "",
  streams: new Set<string>(),
  job: "",
  result: null as AnResult | null,
  report: null as AnReport | null,
  selected: "",
  find: "",
  hideExamined: false,
  poll: 0,
};

const AN_DAYS = [1, 3, 7, 14, 31];
const AN_STATUS: Record<AnStatus, string> = { new: "Yeni", "in-progress": "Üzerinde çalışılıyor", done: "Bitti" };

function anSpark(daily: Record<string, number>): HTMLElement {
  const days = Object.keys(daily).sort();
  const max = Math.max(1, ...Object.values(daily));
  const box = h("span", { class: "spark", title: days.map((d) => `${d}: ${daily[d]}`).join("\n") });
  for (const d of days.slice(-14)) {
    const bar = h("i");
    bar.style.height = `${Math.max(2, Math.round((daily[d] / max) * 16))}px`;
    box.append(bar);
  }
  return box;
}

function fill(percent: number): HTMLElement {
  const el = h("i");
  el.style.width = `${percent}%`;
  return el;
}

function anDate(ts: string): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getDate())}.${pad(d.getMonth() + 1)} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

async function renderAnalyzer(): Promise<void> {
  if(activeScreen!=='errors')return;
  const target=view;
  const st = analyzerState;
  if (!st.config) {
    try {
      const config=await api<AnConfig>("/analyzer/config");
      if(!target.isConnected)return;
      st.config=config;
      st.query = st.config.queries[0]?.id ?? "";
      st.days = st.config.days;
      st.env = st.config.environments[0]?.name ?? "";
    } catch (error) {
      showError(target,error);
      return;
    }
  }
  const cfg = st.config;
  if (!cfg.queries.some((q) => q.id === st.query)) st.query = cfg.queries[0]?.id ?? "";
  const query = h("select", { ariaLabel: "Sorgu" }, ...cfg.queries.map((q) => h("option", { value: q.id, textContent: q.user ? `${q.label} (benim)` : q.label, title: q.description })));
  query.value = st.query;
  const addQuery = h("button", { type: "button", class: "ghost icon-btn", textContent: "+", title: "Yeni sorgu ekle", ariaLabel: "Yeni sorgu ekle" });
  addQuery.addEventListener("click", () => openQueryForm(null));
  const queryInfo = h("div", { class: "qinfo" });
  const queryForm = h("div", { class: "qform", hidden: true });
  const current = () => cfg.queries.find((q) => q.id === st.query);
  const reloadQueries = async () => {
    cfg.queries = (await api<AnConfig>("/analyzer/config")).queries;
    void renderAnalyzer();
  };
  const drawQueryInfo = () => {
    const q = current();
    const parts: Child_[] = [];
    if (q) {
      parts.push(
        h("div", {}, h("span", { class: "muted small", textContent: q.kind === "exception" ? "İstisna sınıfına göre" : `${q.group_field} alanına göre` }), " ", h("code", { textContent: q.query })),
        q.description ? h("div", { class: "muted small", textContent: q.description }) : null,
      );
      if (q.user) {
        const edit = h("button", { type: "button", class: "small-btn", textContent: "Düzenle" });
        edit.addEventListener("click", () => openQueryForm(q));
        const del = h("button", { type: "button", class: "small-btn", textContent: "Sil" });
        del.addEventListener("click", async () => {
          if (!confirm(`"${q.label}" sorgusu silinsin mi?`)) return;
          await api(`/analyzer/queries/${q.id}`, { method: "DELETE" }).catch((e) => showError(body, e));
          await reloadQueries();
        });
        parts.push(h("div", { class: "bar" }, edit, del));
      } else {
        parts.push(h("div", { class: "muted small", textContent: "Ayar dosyasındaki sorgu burada değiştirilemez." }));
      }
    }
    queryInfo.replaceChildren(...compact(parts));
  };
  const openQueryForm = (editing: AnQuery | null) => {
    const label = h("input", { value: editing?.label ?? "", placeholder: "Ad (örn. Sistem hataları)", ariaLabel: "Sorgu adı" });
    const text = h("input", { class: "grow", value: editing?.query ?? "", placeholder: "Graylog sorgusu (örn. logType:error AND errorType:SYSTEM_ERR)", ariaLabel: "Graylog sorgusu" });
    const description = h("input", { class: "grow", value: editing?.description ?? "", placeholder: "Açıklama (isteğe bağlı)", ariaLabel: "Açıklama" });
    const kind = h("select", { ariaLabel: "Gruplama" }, h("option", { value: "exception", textContent: "İstisna sınıfına göre" }), h("option", { value: "field", textContent: "Alan değerine göre" }));
    kind.value = editing?.kind ?? "exception";
    const field = h("input", { value: editing?.group_field ?? "", placeholder: "Alan (log alanı veya JSON yolu, örn. method)", ariaLabel: "Gruplama alanı" });
    const syncField = () => (field.hidden = kind.value !== "field");
    kind.addEventListener("change", syncField);
    syncField();
    const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
    const cancelForm = h("button", { type: "button", textContent: "Vazgeç" });
    const message = h("span", { class: "error small" });
    cancelForm.addEventListener("click", () => (queryForm.hidden = true));
    save.addEventListener("click", async () => {
      try {
        const saved = await api<AnQuery>("/analyzer/queries", {
          method: "POST",
          body: JSON.stringify({ id: editing?.id ?? "", label: label.value, query: text.value, description: description.value, kind: kind.value, group_field: kind.value === "field" ? field.value : "" }),
        });
        st.query = saved.id;
        await reloadQueries();
      } catch (error) {
        message.textContent = error instanceof Error ? error.message : String(error);
      }
    });
    queryForm.replaceChildren(h("div", { class: "bar" }, label, text), h("div", { class: "bar" }, description), h("div", { class: "bar" }, kind, field, save, cancelForm, message));
    queryForm.hidden = false;
  };
  query.addEventListener("change", () => {
    st.query = query.value;
    queryForm.hidden = true;
    drawQueryInfo();
  });
  const env = h("select", { ariaLabel: "Ortam" }, ...(cfg.environments.length ? cfg.environments.map((e) => h("option", { value: e.name, textContent: e.name })) : [h("option", { value: "", textContent: "varsayılan" })]));
  env.value = st.env;
  const days = h("select", { ariaLabel: "Aralık" }, ...AN_DAYS.map((d) => h("option", { value: String(d), textContent: `Son ${d} gün` })));
  if (!AN_DAYS.includes(st.days)) days.prepend(h("option", { value: String(st.days), textContent: `Son ${st.days} gün` }));
  days.value = String(st.days);
  days.addEventListener("change", () => (st.days = Number(days.value)));
  const from = h("input", { type: "date", value: st.from, ariaLabel: "Başlangıç tarihi", title: "İsteğe bağlı: belirli bir tarih aralığı (UTC)" });
  const to = h("input", { type: "date", value: st.to, ariaLabel: "Bitiş tarihi" });
  from.addEventListener("change", () => (st.from = from.value));
  to.addEventListener("change", () => (st.to = to.value));
  const streams = h("details", { class: "streams" });
  const drawStreams = () => {
    const current = cfg.environments.find((e) => e.name === env.value)?.streams ?? [];
    for (const id of [...st.streams]) if (!current.some((s) => s.id === id)) st.streams.delete(id);
    const label = () => (st.streams.size ? `Stream (${st.streams.size})` : "Stream (hepsi)");
    const summary = h("summary", { textContent: label() });
    streams.replaceChildren(
      summary,
      h(
        "div",
        { class: "menu" },
        current.length === 0 ? h("p", { class: "muted", textContent: "Ayarlarda stream yok; tümünde taranır." }) : null,
        ...current.map((s) => {
          const box = h("input", { type: "checkbox", checked: st.streams.has(s.id) });
          box.addEventListener("change", () => {
            if (box.checked) st.streams.add(s.id);
            else st.streams.delete(s.id);
            summary.textContent = label();
          });
          return h("label", {}, box, ` ${s.label || s.id}`);
        }),
      ),
    );
  };
  drawStreams();
  env.addEventListener("change", () => {
    st.env = env.value;
    drawStreams();
  });
  const run = h("button", { type: "button", class: "primary", textContent: "Analiz et" });
  const cancel = h("button", { type: "button", textContent: "İptal", hidden: true });
  const progress = h("span", { class: "muted small" });
  const body = h("div");
  const reports = h("details", { class: "streams" });

  const stopPolling = () => {
    window.clearTimeout(st.poll);
    st.poll = 0;
  };
  const finish = (job: AnJob) => {
    run.disabled = false;
    cancel.hidden = true;
    if (job.error) {
      progress.textContent = "";
      body.replaceChildren(h("p", { class: "error", textContent: job.error }));
      return;
    }
    st.result = job.result ?? null;
    st.report = null;
    st.selected = "";
    progress.textContent = "";
    drawBody();
  };
  const pollJob = async () => {
    try {
      const job = await api<AnJob>(`/analyzer/jobs/${st.job}`);
      if (job.done) return finish(job);
      const p = job.progress;
      if (p) progress.textContent = p.phase === "analyzing" ? "Gruplanıyor…" : `${p.windows_done}/${p.windows_estimate} pencere · ${p.messages} mesaj`;
    } catch (error) {
      run.disabled = false;
      cancel.hidden = true;
      return showError(body, error);
    }
    st.poll = window.setTimeout(() => void pollJob(), 700);
  };
  run.addEventListener("click", async () => {
    stopPolling();
    const request: Record<string, unknown> = { query_id: st.query, environment: st.env, streams: [...st.streams] };
    if (st.from && st.to) {
      request.from = `${st.from}T00:00:00Z`;
      request.to = `${st.to}T23:59:59Z`;
    } else {
      request.days = st.days;
    }
    run.disabled = true;
    cancel.hidden = false;
    progress.textContent = "Başlıyor…";
    try {
      st.job = (await api<{ id: string }>("/analyzer/run", { method: "POST", body: JSON.stringify(request) })).id;
      void pollJob();
    } catch (error) {
      run.disabled = false;
      cancel.hidden = true;
      progress.textContent = "";
      showError(body, error);
    }
  });
  cancel.addEventListener("click", () => void api(`/analyzer/jobs/${st.job}/cancel`, { method: "POST" }).catch(() => undefined));

  const loadReports = async () => {
    try {
      const list = await api<AnSummary[]>("/analyzer/reports");
      reports.replaceChildren(
        h("summary", { textContent: `Kayıtlı raporlar (${list.length})` }),
        h(
          "div",
          { class: "menu wide" },
          list.length === 0 ? h("p", { class: "muted", textContent: "Henüz rapor yok." }) : null,
          ...list.map((r) => {
            const open = h("button", { type: "button", class: "linklike", textContent: r.name });
            open.addEventListener("click", async () => {
              try {
                st.report = await api<AnReport>(`/analyzer/reports/${r.id}`);
                st.result = null;
                st.selected = "";
                reports.open = false;
                drawBody();
              } catch (error) {
                showError(body, error);
              }
            });
            const del = h("button", { type: "button", class: "small-btn", textContent: "Sil", title: "Raporu sil" });
            del.addEventListener("click", async () => {
              if (!confirm(`"${r.name}" silinsin mi?`)) return;
              await api(`/analyzer/reports/${r.id}`, { method: "DELETE" }).catch((e) => showError(body, e));
              if (st.report?.id === r.id) {
                st.report = null;
                drawBody();
              }
              void loadReports();
            });
            return h("div", { class: "rrow" }, open, pill(AN_STATUS[r.status], r.status === "done" ? "done" : ""), h("span", { class: "muted small", textContent: `${r.examined}/${r.groups}` }), del);
          }),
        ),
      );
    } catch (error) {
      reports.replaceChildren(h("summary", { textContent: "Kayıtlı raporlar" }), h("p", { class: "error", textContent: String(error) }));
    }
  };

  const drawBody = () => {
    const data = st.report ?? st.result;
    if (!data) {
      body.replaceChildren(h("p", { class: "muted", textContent: "Sorguyu ve aralığı seçip Analiz et'e basın. Sonuç, istisna sınıfına göre gruplanır." }));
      return;
    }
    const report = st.report;
    const groups = data.groups;
    const isExamined = (g: AnGroup) => !!report?.examined[g.key];
    const info = h("p", { class: "muted small" });
    const stats = "stats" in data ? data.stats : null;
    info.textContent = `${data.query_label} · ${anDate(data.from)} – ${anDate(data.to)} · ${data.scanned} mesaj tarandı, ${groups.length} grup` + ("ignored" in data && data.ignored ? `, ${data.ignored} yok sayıldı` : "") + (stats ? ` · ${stats.requests} istek, ${(stats.took_ms / 1000).toFixed(1)} sn` : "");
    const notes: Node[] = [];
    if (stats?.partial) notes.push(h("p", { class: "warn small", textContent: `Tarama yarım kaldı: ${stats.reason}. Aralığı daraltın.` }));
    if ("warnings" in data) for (const w of data.warnings) notes.push(h("p", { class: "warn small", textContent: w }));
    const find = h("input", { type: "search", class: "grow", value: st.find, placeholder: "Sınıf, mesaj veya URL ara", ariaLabel: "Gruplarda ara" });
    const list = h("div", { class: "list" });
    const detail = h("div", { class: "panel tdet" });
    const bar = h("div", { class: "bar" }, find);
    if (report) {
      const hide = h("button", { type: "button", class: `chip${st.hideExamined ? " on" : ""}`, textContent: "Bakılanları gizle" });
      hide.addEventListener("click", () => {
        st.hideExamined = !st.hideExamined;
        hide.classList.toggle("on", st.hideExamined);
        drawList();
      });
      const status = h("select", { ariaLabel: "Durum" }, ...(Object.keys(AN_STATUS) as AnStatus[]).map((s) => h("option", { value: s, textContent: AN_STATUS[s] })));
      status.value = report.status;
      status.addEventListener("change", async () => {
        report.status = (await api<AnReport>(`/analyzer/reports/${report.id}`, { method: "PATCH", body: JSON.stringify({ status: status.value }) })).status;
        void loadReports();
      });
      bar.append(hide, status);
    } else if (st.result) {
      const name = h("input", { placeholder: "Rapor adı (isteğe bağlı)", ariaLabel: "Rapor adı" });
      const save = h("button", { type: "button", textContent: "Raporu kaydet" });
      save.addEventListener("click", async () => {
        try {
          st.report = await api<AnReport>("/analyzer/reports", { method: "POST", body: JSON.stringify({ job: st.job, name: name.value }) });
          st.result = null;
          void loadReports();
          drawBody();
        } catch (error) {
          showError(detail, error);
        }
      });
      bar.append(name, save);
    }
    const match = (g: AnGroup) => {
      const q = st.find.trim().toLowerCase();
      if (st.hideExamined && isExamined(g)) return false;
      return !q || g.key.toLowerCase().includes(q) || g.messages.some((m) => m.toLowerCase().includes(q)) || g.urls.some((u) => u.toLowerCase().includes(q));
    };
    const drawDetail = () => {
      const g = groups.find((x) => x.key === st.selected);
      if (!g) {
        detail.replaceChildren(h("p", { class: "muted", textContent: "Soldan bir grup seçin." }));
        return;
      }
      const copy = h("button", { type: "button", class: "small-btn", textContent: "Kopyala" });
      copy.addEventListener("click", () => void copyText(g.occurrences[0]?.samples[0]?.full_message ?? g.key, copy));
      const parts: Child_[] = [
        h("h2", { textContent: g.key.split(".").pop() ?? g.key, title: g.key }),
        h("div", { class: "meta" }, h("span", { textContent: g.key }), h("span", { textContent: `${g.count} kez` }), h("span", { textContent: `${anDate(g.first)} → ${anDate(g.last)}` }), anSpark(g.daily), copy),
      ];
      if (report) {
        const box = h("input", { type: "checkbox", checked: isExamined(g) });
        box.addEventListener("change", async () => {
          const updated = await api<AnReport>(`/analyzer/reports/${report.id}`, { method: "PATCH", body: JSON.stringify({ key: g.key, examined: box.checked }) });
          report.examined = updated.examined;
          drawList();
        });
        const note = h("textarea", { rows: 3, value: report.notes[g.key] ?? "", placeholder: "Not (kök neden, bilet, karar…)", ariaLabel: "Not" });
        note.addEventListener("change", async () => {
          const updated = await api<AnReport>(`/analyzer/reports/${report.id}`, { method: "PATCH", body: JSON.stringify({ key: g.key, note: note.value }) });
          report.notes = updated.notes;
        });
        parts.push(h("label", { class: "small" }, box, " İncelendi"), note);
      }
      if (g.frames.length) {
        parts.push(
          h("h3", { textContent: "Stack (ilk kareler)" }),
          h("pre", { class: "code", textContent: g.frames.slice(0, 12).map((f) => `at ${f.method}${f.file ? ` (${f.file}${f.line ? `:${f.line}` : ""})` : ""}`).join("\n") }),
        );
      }
      if (g.caused_by.length) parts.push(h("h3", { textContent: "Caused by" }), h("pre", { class: "code", textContent: g.caused_by.join("\n") }));
      parts.push(h("h3", { textContent: `Ayrı oluşumlar (${g.occurrences.length})` }));
      for (const o of g.occurrences) {
        const sample = o.samples[0];
        parts.push(
          h(
            "details",
            { class: "occ" },
            h("summary", {}, pill(String(o.count)), ` ${o.message ?? "(mesaj yok)"}`, o.url ? h("span", { class: "muted small", textContent: `  ${o.url}` }) : null),
            h("p", { class: "muted small", textContent: `${anDate(o.first)} → ${anDate(o.last)}${sample?.source ? ` · ${sample.source}` : ""}` }),
            sample ? h("pre", { class: "code", textContent: sample.full_message }) : null,
          ),
        );
      }
      detail.replaceChildren(...compact(parts));
    };
    const drawList = () => {
      const shown = groups.filter(match);
      const max = Math.max(1, ...groups.map((g) => g.count));
      list.replaceChildren(
        ...(shown.length === 0 ? [h("p", { class: "muted", textContent: groups.length ? "Eşleşen grup yok." : "Bu aralıkta eşleşen hata yok." })] : []),
        ...shown.map((g) => {
          const row = h(
            "div",
            { class: `agrp${g.key === st.selected ? " selected" : ""}${isExamined(g) ? " examined" : ""}`, tabIndex: 0 },
            h("div", { class: "top" }, h("strong", { textContent: g.key.split(".").pop() ?? g.key, title: g.key }), pill(String(g.count))),
            h("div", { class: "muted small", textContent: g.messages[0] ?? g.key }),
            h("div", { class: "bottom" }, h("span", { class: "bar1" }, fill(Math.round((g.count / max) * 100))), anSpark(g.daily), h("span", { class: "muted small", textContent: anDate(g.last) })),
          );
          const select = () => {
            st.selected = g.key;
            drawList();
            drawDetail();
          };
          row.addEventListener("click", select);
          row.addEventListener("keydown", (e) => {
            if (e.key === "Enter") select();
          });
          return row;
        }),
      );
    };
    find.addEventListener("input", () => {
      st.find = find.value;
      drawList();
    });
    drawList();
    drawDetail();
    body.replaceChildren(info, ...notes, bar, h("div", { class: "split" }, list, detail));
  };

  run.disabled = run.disabled || !st.query;
  target.replaceChildren(h("div", { class: "bar" }, query, addQuery, env, streams, days, from, "–", to, run, cancel, progress, reports), queryInfo, queryForm, body);
  drawQueryInfo();
  drawBody();
  void loadReports();
  if (st.job && !st.result && !st.report) {
    // Come back to a scan that was still running when the tab was left.
    run.disabled = true;
    cancel.hidden = false;
    void pollJob();
  }
}

// ---------- Jira wiki markup ----------
// Jira Data Center returns descriptions and comments as wiki markup. This renders the
// common subset with DOM nodes only (no innerHTML), so issue text can never inject markup.

function wikiBlock(text: string | null | undefined, empty = ""): HTMLElement {
  const box = h("div", { class: "desc wiki" });
  let source = (text ?? "").replace(/\r\n?/g, "\n");
  // HTML that arrived entity-escaped (&lt;p&gt;…) is decoded once, then sanitised like any HTML.
  if (!looksLikeHtml(source) && /&lt;\/?(p|div|br|span|strong|b|ul|ol|li|table|tr|td|a)\b/i.test(source)) {
    source = new DOMParser().parseFromString(source, "text/html").body.textContent ?? source;
  }
  if (!source.trim()) {
    box.append(empty);
    return box;
  }
  box.append(...(looksLikeHtml(source) ? htmlNodes(source) : wikiBlocks(source.split("\n"))));
  return box;
}

// Some Jira setups (rich-text editor plugins, imported issues, e-mail handlers) store
// descriptions and comments as HTML. It is parsed inertly with DOMParser (no scripts run,
// nothing is attached to the page) and rebuilt from an allow-list of tags: attributes are
// dropped except a checked http(s)/mailto href, so issue text can never inject markup.
const HTML_HINT = /<\/?(p|div|br|span|strong|b|em|i|u|s|ul|ol|li|table|tbody|thead|tr|td|th|h[1-6]|a|font|pre|code|blockquote|img|hr)\b[^>]*>/i;

function looksLikeHtml(text: string): boolean {
  return HTML_HINT.test(text) && !/\{html\}/i.test(text);
}

const HTML_KEEP: Record<string, string> = {
  p: "p", div: "div", span: "span", br: "br", hr: "hr",
  b: "strong", strong: "strong", i: "em", em: "em", u: "u", s: "s", strike: "s", del: "s", ins: "u",
  sub: "sub", sup: "sup", code: "code", tt: "code", kbd: "code", pre: "pre", blockquote: "blockquote", cite: "cite",
  ul: "ul", ol: "ol", li: "li", dl: "dl", dt: "dt", dd: "dd",
  table: "table", thead: "thead", tbody: "tbody", tfoot: "tfoot", tr: "tr", th: "th", td: "td", caption: "caption",
  h1: "h3", h2: "h3", h3: "h4", h4: "h5", h5: "h6", h6: "h6",
  font: "span", center: "div", section: "div", article: "div", header: "div", footer: "div", main: "div",
};
const HTML_DROP = new Set(["script", "style", "iframe", "object", "embed", "noscript", "template", "head", "title", "meta", "link", "svg", "math", "form", "input", "button", "select", "textarea"]);

function htmlNodes(html: string): Node[] {
  const doc = new DOMParser().parseFromString(html, "text/html");
  return Array.from(doc.body.childNodes).flatMap(cleanNode);
}

function cleanNode(node: Node): Node[] {
  if (node.nodeType === Node.TEXT_NODE) return [document.createTextNode(node.textContent ?? "")];
  if (node.nodeType !== Node.ELEMENT_NODE) return [];
  const el = node as Element;
  const tag = el.tagName.toLowerCase();
  if (HTML_DROP.has(tag)) return [];
  const children = () => Array.from(el.childNodes).flatMap(cleanNode);
  if (tag === "a") {
    const href = safeHref(el.getAttribute("href") ?? "");
    const inner = children();
    return [href ? h("a", { href, target: "_blank", rel: "noreferrer" }, ...inner) : h("span", {}, ...inner)];
  }
  if (tag === "img") {
    const name = (el.getAttribute("alt") || el.getAttribute("src") || "görsel").split("/").pop() ?? "görsel";
    return [h("span", { class: "muted", textContent: `[görsel: ${name}]` })];
  }
  if (tag === "table") return [h("table", { class: "wiki-table" }, ...children())];
  const mapped = HTML_KEEP[tag];
  if (!mapped) return children(); // unknown wrapper: keep its content only
  const out = document.createElement(mapped);
  if (mapped === "th" || mapped === "td") {
    for (const attr of ["colspan", "rowspan"]) {
      const v = Number(el.getAttribute(attr));
      if (Number.isInteger(v) && v > 1 && v < 50) out.setAttribute(attr, String(v));
    }
  }
  out.append(...children());
  return [out];
}

function wikiBlocks(lines: string[]): Node[] {
  const out: Node[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length) {
      const p = h("p");
      para.forEach((line, i) => {
        if (i > 0) p.append(h("br"));
        p.append(...wikiInline(line));
      });
      out.push(p);
      para = [];
    }
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();
    const fence = /^\{(code|noformat|quote|panel|html)(?::[^}]*)?\}(.*)$/.exec(trimmed);
    if (fence) {
      flush();
      const kind = fence[1];
      const body: string[] = [];
      let rest = fence[2];
      const close = `{${kind}}`;
      let j = i;
      for (;;) {
        const end = rest.indexOf(close);
        if (end >= 0) {
          if (rest.slice(0, end)) body.push(rest.slice(0, end));
          break;
        }
        if (j > i || rest) body.push(rest);
        j++;
        if (j >= lines.length) break;
        rest = lines[j];
      }
      i = j;
      if (kind === "html") {
        out.push(h("div", {}, ...htmlNodes(body.join("\n"))));
      } else if (kind === "code" || kind === "noformat") {
        out.push(h("pre", {}, h("code", { textContent: body.join("\n").replace(/^\n+|\n+$/g, "") })));
      } else {
        const inner = wikiBlocks(body);
        out.push(kind === "quote" ? h("blockquote", {}, ...inner) : h("div", { class: "panel" }, ...inner));
      }
      continue;
    }
    if (!trimmed) {
      flush();
      continue;
    }
    const heading = /^h([1-6])\.\s+(.*)$/.exec(trimmed);
    if (heading) {
      flush();
      const level = Math.min(6, Number(heading[1]) + 2) as 3 | 4 | 5 | 6;
      out.push(h(`h${level}` as "h3", {}, ...wikiInline(heading[2])));
      continue;
    }
    if (/^bq\.\s/.test(trimmed)) {
      flush();
      out.push(h("blockquote", {}, ...wikiInline(trimmed.slice(3).trim())));
      continue;
    }
    if (/^-{4,}$/.test(trimmed)) {
      flush();
      out.push(h("hr"));
      continue;
    }
    if (/^[*#-]+\s/.test(trimmed)) {
      flush();
      const items: string[] = [];
      while (i < lines.length && /^[*#-]+\s/.test(lines[i].trim())) items.push(lines[i++].trim());
      i--;
      // a top-level switch between bullets and numbers starts a new list
      let group: string[] = [];
      for (const item of items) {
        if (group.length && (item[0] === "#") !== (group[0][0] === "#")) {
          out.push(wikiList(group));
          group = [];
        }
        group.push(item);
      }
      out.push(wikiList(group));
      continue;
    }
    if (trimmed.startsWith("|")) {
      flush();
      const rows: string[] = [];
      while (i < lines.length && lines[i].trim().startsWith("|")) rows.push(lines[i++].trim());
      i--;
      out.push(wikiTable(rows));
      continue;
    }
    para.push(line);
  }
  flush();
  return out;
}

function wikiList(items: string[]): HTMLElement {
  const root = { el: null as HTMLElement | null };
  const stack: { marker: string; el: HTMLElement }[] = [];
  for (const item of items) {
    const m = /^([*#-]+)\s+(.*)$/.exec(item);
    if (!m) continue;
    const markers = m[1].replace(/-/g, "*");
    while (stack.length > markers.length || (stack.length && stack[stack.length - 1].marker !== markers.slice(0, stack.length))) stack.pop();
    while (stack.length < markers.length) {
      const marker = markers.slice(0, stack.length + 1);
      const list = h(marker.endsWith("#") ? "ol" : "ul");
      const parent = stack[stack.length - 1];
      if (parent) {
        const last = parent.el.lastElementChild ?? parent.el.appendChild(h("li"));
        last.append(list);
      } else if (!root.el) {
        root.el = list;
      } else {
        root.el.append(list);
      }
      stack.push({ marker, el: list });
    }
    stack[stack.length - 1].el.append(h("li", {}, ...wikiInline(m[2])));
  }
  return root.el ?? h("ul");
}

function wikiTable(rows: string[]): HTMLElement {
  const table = h("table", { class: "wiki-table" });
  for (const row of rows) {
    const tr = h("tr");
    const cells = row.replace(/\|+\s*$/, "").split(/(\|\|?)/);
    // split keeps the separators: ["", "||", "a", "||", "b"]
    for (let k = 1; k < cells.length; k += 2) {
      const header = cells[k] === "||";
      const content = (cells[k + 1] ?? "").trim();
      tr.append(h(header ? "th" : "td", {}, ...wikiInline(content)));
    }
    table.append(tr);
  }
  return table;
}

const WIKI_INLINE =
  /\{\{(.+?)\}\}|\[([^\]|]+)\|([^\]]+)\]|\[(~[^\]]+|https?:\/\/[^\]\s]+|mailto:[^\]\s]+)\]|!([^!\s][^!]*?)!|\{color:([#a-zA-Z0-9]+)\}([\s\S]*?)\{color\}|(https?:\/\/[^\s<>"\]|]+)|\\\\|(?<![\w*])\*(?!\s)([^*]+?)(?<!\s)\*(?![\w*])|(?<![\w_])_(?!\s)([^_]+?)(?<!\s)_(?![\w_])|(?<![\w-])-(?![\s-])([^-]+?)(?<![\s-])-(?![\w-])|(?<![\w+])\+(?!\s)([^+]+?)(?<!\s)\+(?![\w+])|\?\?(.+?)\?\?|\^([^^\s]+)\^|(?<!\w)~([^~\s]+)~/g;

function safeHref(url: string): string | null {
  return /^(https?:\/\/|mailto:)/i.test(url.trim()) ? url.trim() : null;
}

function wikiLink(label: string | Node[], url: string): Node {
  const href = safeHref(url);
  const children = typeof label === "string" ? [label] : label;
  return href ? h("a", { href, target: "_blank", rel: "noreferrer" }, ...children) : h("span", {}, ...children);
}

function wikiInline(text: string): Node[] {
  const out: Node[] = [];
  let last = 0;
  WIKI_INLINE.lastIndex = 0;
  const source = text.replace(/\\([*_\-+^~{}[\]|!?])/g, "\u0000$1");
  const plain = (s: string) => document.createTextNode(s.replace(/\u0000/g, ""));
  const matches = [...source.matchAll(WIKI_INLINE)];
  for (const m of matches) {
    const at = m.index ?? 0;
    if (at < last) continue;
    if (at > last) out.push(plain(source.slice(last, at)));
    last = at + m[0].length;
    const [, mono, label, url, bare, image, color, colored, auto, bold, italic, strike, under, cite, sup, sub] = m;
    if (mono !== undefined) out.push(h("code", { textContent: mono.replace(/\u0000/g, "") }));
    else if (label !== undefined) {
      const target = url.trim();
      out.push(target.startsWith("~") ? h("span", { class: "mention", textContent: "@" + target.slice(1) }) : wikiLink(wikiInline(label), target));
    } else if (bare !== undefined)
      out.push(bare.startsWith("~") ? h("span", { class: "mention", textContent: "@" + bare.slice(1) }) : wikiLink(bare, bare));
    else if (image !== undefined) {
      const name = image.split("|")[0].trim();
      out.push(safeHref(name) ? wikiLink(`[görsel: ${name}]`, name) : h("span", { class: "muted", textContent: `[ek: ${name}]` }));
    } else if (color !== undefined) {
      const span = h("span", {}, ...wikiInline(colored));
      span.style.color = color;
      out.push(span);
    } else if (auto !== undefined) out.push(wikiLink(auto, auto));
    else if (m[0] === "\\\\") out.push(h("br"));
    else if (bold !== undefined) out.push(h("strong", {}, ...wikiInline(bold)));
    else if (italic !== undefined) out.push(h("em", {}, ...wikiInline(italic)));
    else if (strike !== undefined) out.push(h("s", {}, ...wikiInline(strike)));
    else if (under !== undefined) out.push(h("u", {}, ...wikiInline(under)));
    else if (cite !== undefined) out.push(h("cite", {}, ...wikiInline(cite)));
    else if (sup !== undefined) out.push(h("sup", { textContent: sup }));
    else if (sub !== undefined) out.push(h("sub", { textContent: sub }));
  }
  if (last < source.length) out.push(plain(source.slice(last)));
  return out;
}

// ---------- Settings (ted.toml editor) ----------
// The file is edited as text so comments survive; the daemon validates before writing
// and keeps a backup of the previous file.

type ConfigFile = { path: string; text: string; sections: string[]; runtime_id?: string };
type ConfigSaved = { saved: boolean; restarting: boolean; requires_reopen?: boolean; runtime_id?: string; backup: string | null; sections: string[] };

type DoctorService = { name: string; status: string; instance?: string };
type DoctorReport = {
  tools: { name: string; status: string; version: string | null }[];
  ted_config: string;
  workflows: string;
  pist_config: string;
  radar_config: string;
  radar_services: DoctorService[];
};

const DOCTOR_STATUS: Record<string, string> = {
  ready: "Hazır",
  present: "Bulundu",
  missing: "Bulunamadı",
  invalid: "Geçersiz",
  changed: "Ayar değişti; yeniden başlatın",
  unavailable: "Doğrulanamadı",
  timeout: "Zaman aşımı",
  not_checked: "Kontrol edilmedi",
  not_configured: "Yapılandırılmamış",
  missing_username: "Kullanıcı adı eksik",
  missing_token: "Token eksik",
  invalid_url: "Adres geçersiz",
  invalid_selection: "Varsayılan seçim geçersiz",
  invalid_oauth: "OAuth ayarı eksik veya geçersiz",
  reachable: "Erişilebildi",
  reachable_empty: "Bağlantı doğrulandı, atanmış iş yok",
  access_denied: "Erişim reddedildi",
};

const DOCTOR_SERVICES: Record<string, string> = {
  jira: "Jira", confluence: "Confluence", bitbucket: "Bitbucket", sonarqube: "SonarQube",
  fortify: "Fortify", jenkins: "Jenkins", openshift: "OpenShift", graylog: "Graylog",
};

type UpdateToolStatus = { tool: string; result: string; installed_version?:string|null; installed_tag?:string|null; running_tag?:string|null };
type UpdateHostStatus = { state: "none" | "compatible" | "incompatible" | "unknown"; live_sessions: number; live_known: boolean; host_version: string | null; host_protocol: number | null; survives_app_exit: boolean | null; spawn_admission_fenced?: boolean };
type UpdateStatus = {
  installed_version: string; installed_tag: string | null; latest: string | null;
  running_version?: string; running_tag?: string | null;
  manifest_sha256?: string | null; source_id?: string | null; target_digest?: string | null; target_paths?: [string,string][];
  state: "unknown" | "up_to_date" | "available" | "deferred" | "installed_restart_needed" | "partial" | "failed";
  detail: string | null; notes_url: string | null; checked_at: string | null;
  tools: UpdateToolStatus[]; terminal_host: UpdateHostStatus | null;
  prepared_cache?: {tag:string;tools:string[];bytes:number}|null;
  prepared_stale?: {tag:string;same_tag:boolean;receipt:string}|null;
  prepared_leftover?: string|null;
  apply_pending?: boolean; apply_stuck?: boolean; auto_prepare?: boolean; auto_install?: boolean;
  apply?: {state:"waiting"|"applying"|"done"|"failed"|"rolled_back"|"rollback_failed"|"partial"|"unverified";tag:string;detail:string|null;updated_at:string}|null;
  /** The result above belongs to the request that is pending now. */
  apply_is_current?: boolean;
};
const UPDATE_STATE: Record<UpdateStatus["state"], [string, string]> = {
  unknown: ["Henüz kontrol edilmedi", ""],
  up_to_date: ["Güncel", "done"],
  available: ["Yeni sürüm hazır", "indeterminate"],
  deferred: ["Ertelendi", "indeterminate"],
  installed_restart_needed: ["Kuruldu, yeniden açın", "done"],
  partial: ["Kısmen güncellendi", "failed"],
  failed: ["Başarısız", "failed"],
};
const TOOL_NAMES: Record<string, string> = { ted: "Hangar", radar: "Radar", pist: "Pist" };
const TOOL_RESULTS: Record<string, string> = {
  current: "Güncel", available: "Yeni sürüm var", installed: "Kuruldu",
  restart_needed: "Kuruldu, yeniden açın",
};

function updatesPanel(): HTMLElement {
  const body = h("div", { ariaLive: "polite" });
  const check = h("button", { type: "button", textContent: "Güncellemeleri kontrol et" });
  const install = h("button", { type: "button", class: "primary", textContent: "İndir ve kur", hidden: true });
  const prepare = h("button", { type: "button", textContent: "Paketi önceden indir", hidden: true });
  // Only offered when a well-formed older package sits in the download cache.
  const reprepare = h("button", { type: "button", textContent: "Eski paketi doğrula, değiştir ve yeniden indir", hidden: true });
  const staleNote = h("div", { class: "small", hidden: true });
  const apply = h("button", { type: "button", class: "primary", textContent: "Güvenli güncelle ve yeniden aç", hidden: true });
  const resolve = h("button", { type: "button", textContent: "Kurulu sürümü doğrula ve kaydı kapat", hidden: true });
  const folder = h("button", { type: "button", class: "ghost", textContent: "İndirme klasörünü aç" });
  // The folder's path stays on screen, selectable, whether or not Explorer opened.
  const folderNote = h("div", { class: "small", hidden: true });
  const flags = h("div", { class: "small" });
  let armed: number | undefined;
  // The release the person was shown; installing names exactly this tag.
  let shownRelease: {tag:string;manifest_sha256:string;source_id:string;target_digest:string} | null = null;
  let shownStale: string | null = null;
  const disarm = () => {
    window.clearTimeout(armed);
    armed = undefined;
    install.textContent = "İndir ve kur";
    apply.textContent = "Güvenli güncelle ve yeniden aç";
  };
  const draw = (status: UpdateStatus) => {
    disarm();
    const [label, tone] = UPDATE_STATE[status.state] ?? UPDATE_STATE.unknown;
    const host = status.terminal_host;
    const hostText = !host || host.state === "none"
      ? "Çalışan terminal hostu yok."
      : host.state === "unknown"
        ? "Terminal hostu durumu okunamadı; açık terminal olabilir. Güncelleme ertelenir."
      : host.state === "incompatible"
        ? `Terminal hostu (${host.host_version ?? "?"}) bu sürümle uyumsuz; açık terminal olabilir.`
        : !host.live_known
          ? "Terminal hostu çalışıyor; açık terminal sayısı okunamadı."
          : host.live_sessions === 0 && host.spawn_admission_fenced !== true
            ? "Eski terminal hostu başlatma kilidini desteklemiyor; kendiliğinden kapanmasını bekleyin. Güncelleme ertelenir."
          : host.survives_app_exit !== true && host.live_sessions > 0
            ? `Terminal hostu çalışıyor (${host.live_sessions} açık terminal) ama Hangar'dan bağımsız kalacağı doğrulanmadı: terminaller Hangar ile birlikte kapanabilir. Açık terminal varken güncelleme ertelenir.`
            : `Terminal hostu çalışıyor: ${host.live_sessions} açık terminal. Windows üzerinde terminal koruması henüz doğrulanmadı.`;
    const notes = status.notes_url && status.notes_url.startsWith("https://")
      ? h("a", { href: status.notes_url, target: "_blank", rel: "noopener noreferrer", textContent: "Sürüm notları" })
      : null;
    const digest = (s:string|null|undefined): s is string => typeof s === "string" && /^[a-f0-9]{64}$/.test(s);
    shownRelease = status.state === "available" && status.latest && digest(status.manifest_sha256) && digest(status.source_id) && digest(status.target_digest)
      ? {tag:status.latest,manifest_sha256:status.manifest_sha256,source_id:status.source_id,target_digest:status.target_digest} : null;
    // Conservative first migration: an open native desktop cannot prove
    // that legacy terminals survive. The backend also enforces the lock.
    install.hidden = shownRelease === null || isDesktop;
    // The desktop cannot replace itself: a hidden helper installs after it exits,
    // through the same reviewed-release and guard path, and reopens Hangar.
    apply.hidden = shownRelease === null || !isDesktop || status.apply_pending === true;
    prepare.hidden = shownRelease === null;
    const stale = status.prepared_stale;
    // The replacement names the exact cached file that is shown here.
    shownStale = stale?.receipt ?? null;
    reprepare.hidden = shownRelease === null || !stale;
    const leftover = status.prepared_leftover;
    staleNote.hidden = !stale && !leftover;
    staleNote.textContent = [
      stale ? (stale.same_tag
        ? `Önbellekte ${stale.tag} için onaylanan sürümle eşleşmeyen bir paket var; üzerine yazılmadı. Normal kurulum paketi kendisi indirir. Düğme, eski paketi doğrular, kenara alır, yenisini indirir ve yalnız kimliği kanıtlanan eski dosyayı siler.`
        : `Önbellekte başka bir sürümün (${stale.tag}) paketi var; üzerine yazılmadı. Normal kurulum paketi kendisi indirir. Düğme, eski paketi doğrular, kenara alır, yenisini indirir ve yalnız kimliği kanıtlanan eski dosyayı siler.`) : "",
      leftover ? `Önceki paket dosyası silinmeden duruyor (silme bu platformda doğrulanmadı veya dosya doğrulanan haliyle eşleşmedi). Elle inceleyin: ${leftover}` : "",
    ].filter(Boolean).join(" ");
    const toggle = (key: "auto_prepare" | "auto_install", text: string, on: boolean | undefined) => {
      const box = h("input", { type: "checkbox", checked: on === true }) as HTMLInputElement;
      box.addEventListener("change", async () => {
        box.disabled = true;
        try {
          const file = await api<ConfigFile>("/config");
          const r = await api<{ text: string }>("/config/apply", { method: "POST", body: JSON.stringify({ text: file.text, changes: [{ path: ["update", key], value: box.checked }] }) });
          await api("/config", { method: "PUT", body: JSON.stringify({ text: r.text, restart: true }) });
        } catch (error) { box.checked = !box.checked; showError(body, error); }
        finally { box.disabled = false; }
      });
      return h("label", { class: "row" }, box, h("span", { textContent: " " + text }));
    };
    flags.replaceChildren(
      toggle("auto_prepare", "Yeni sürümü arka planda indir ve doğrula", status.auto_prepare),
      toggle("auto_install", "Hazırlanan sürümü Hangar boştayken kur ve yeniden aç (açık terminal, kaydedilmemiş metin, açık pencere, çalışan işlem veya belirsiz durumda ertelenir)", status.auto_install),
    );
    resolve.hidden = status.apply_stuck !== true;
    // What the last attempt reported. A stuck record must not hide it: the
    // reason (and where the backup is) differs between these states.
    const lastAttempt = status.apply?.state === "rollback_failed" ? `Geri alma başarısız, Hangar yeniden açılmadı: ${status.apply.detail ?? ""}`
      : status.apply?.state === "partial" ? `Paket kurulumu yarım kaldı; kurtarma kaydı korundu ve Hangar yeniden açılmadı. Kaydı inceleyin: ${status.apply.detail ?? ""}`
      : status.apply?.state === "unverified" ? `Kurulum doğrulanamadı; yedek ve kayıt korundu. Hangar'ın yeniden açılıp açılmadığı ayrıntıda yazar. Kurulu sürümü doğrulayın: ${status.apply.detail ?? ""}`
      : null;
    const applyText = status.apply_stuck ? "Önceki güncelleme yarım kalmış olabilir ve sonucu doğrulanamıyor; yeni güncelleme bekletiliyor, yedek korunuyor. Doğrulama yalnız diskteki dosyaları kayıtla karşılaştırır, dosya değiştirmez." + (lastAttempt ? " " + (status.apply_is_current === false ? "Önceki bir denemenin kaydı (bekleyen istekle eşleşmiyor): " : "") + lastAttempt : "")
      : status.apply_pending ? "Güncelleme başlatıldı; Hangar kapanıp yeniden açılacak."
      : status.apply?.state === "done" ? `Son güncelleme tamamlandı: ${status.apply.tag}.`
      : status.apply?.state === "rolled_back" ? `Yeni sürüm çalışmadı, önceki sürüme geri dönüldü: ${status.apply.detail ?? ""}`
      : lastAttempt ? lastAttempt
      : status.apply?.state === "failed" ? `Son güncelleme yapılmadı, mevcut sürüm korundu (geri alma uygulandı): ${status.apply.detail ?? "bilinmeyen neden"}`
      : null;
    if (status.prepared_cache) prepare.textContent = "İndirilen paketi doğrula";
    else prepare.textContent = "Paketi önceden indir";
    body.replaceChildren(...compact([
      h("div", { class: "srow" },
        h("div", { class: "grow" },
          h("strong", { textContent: "Kurulu Hangar" }),
          h("div", { class: "muted small", textContent: status.installed_version || "Bilinmiyor" }),
          h("div", { class: "muted small", textContent: "Çalışan Hangar: " + (status.running_version || "Bilinmiyor") }),
        ),
        pill(label, tone),
      ),
      h("div", { class: "srow" },
        h("div", { class: "grow" },
          h("strong", { textContent: "Son yayın" }),
          h("div", { class: "muted small", textContent: status.latest ?? "Bilinmiyor" }),
        ),
        ...compact([notes]),
      ),
      status.manifest_sha256 ? h("p", { class: "muted small", textContent: "SHA256SUMS: " + status.manifest_sha256 }) : null,
      status.target_digest ? h("p", { class: "muted small", textContent: "Paket hedef özeti: " + status.target_digest }) : null,
      status.target_paths?.length ? h("ul", { class: "small" }, ...status.target_paths.map(([tool,path]) =>
        h("li", {textContent: `${TOOL_NAMES[tool] ?? tool}: ${path}`}))) : null,
      status.checked_at ? h("p", { class: "muted small", textContent: "Son kontrol: " + new Date(status.checked_at).toLocaleString("tr-TR") }) : null,
      status.detail ? h("p", { class: "small", textContent: status.detail }) : null,
      applyText ? h("p", { class: "small", textContent: applyText }) : null,
      status.prepared_cache ? h("p", { class: "small", textContent: `Önceden indirilen paket kaydı: ${status.prepared_cache.tag} · ${status.prepared_cache.tools.join(", ")} · ${(status.prepared_cache.bytes / 1048576).toFixed(1)} MiB. Kurulumdan önce dosyalar yeniden doğrulanır.` }) : null,
      status.tools.length
        ? h("ul", { class: "small" }, ...status.tools.map((t) =>
          h("li", {}, h("span", {textContent: `${TOOL_NAMES[t.tool] ?? t.tool}: ${TOOL_RESULTS[t.result] ?? t.result.replace(/^failed: /, "Başarısız: ")}` }),
            t.installed_version ? h("div", {class:"muted small",textContent:`Diskte: ${t.installed_version} · Çalışan sürüm: ${t.running_tag ?? "Bilinmiyor"}`}) : null)))
        : null,
      status.state === "installed_restart_needed"
        ? h("p", { class: "small", textContent: "Yeni sürüm kuruldu. Açık terminalleri kontrol edin; terminal koruması doğrulanmadan yeniden başlatmayın." })
        : null,
      h("p", { class: "muted small", textContent: hostText }),
      isDesktop ? h("p", { class: "small", textContent: "Güvenli güncelleme: açık terminal, çalışan işlem veya belirsiz terminal durumu varsa ertelenir; oturumlar kapatılmaz. Uygun olduğunda Hangar kapanır, paket doğrulanarak kurulur ve Hangar yeniden açılır. Hata olursa önceki sürüm geri yüklenir ve Hangar o sürümle açılır. CLI gerekmez." }) : null,
      flags,
      h("p", { class: "muted small", textContent: "Önceden indirme açık terminalleri etkilemez; kurulum veya yeniden başlatma yapmaz. Kurulum yalnızca yayımlanmış sürümü ve SHA256SUMS özetini doğruladıktan sonra yapılır; kendiliğinden kurulmaz ve yeniden başlatılmaz. Çevrimdışıysanız kontrol başarısız olur ve mevcut sürüm çalışmaya devam eder." }),
    ]));
  };
  const load = async (path: string, method: "GET" | "POST", payload?: unknown) => {
    check.disabled = true;
    install.disabled = true;
    prepare.disabled = true;
    reprepare.disabled = true;
    apply.disabled = true;
    try {
      draw(await api<UpdateStatus>(path, method === "POST"
        ? { method, ...(payload === undefined ? {} : { body: JSON.stringify(payload) }) }
        : undefined));
    } catch (error) {
      if(path==="/update/apply")manualUpdateExit=undefined;
      disarm();
      shownRelease = null;
      install.hidden = true;
      prepare.hidden = true;
      reprepare.hidden = true;
      apply.hidden = true;
      showError(body, error);
    } finally {
      check.disabled = false;
      install.disabled = false;
      prepare.disabled = false;
      reprepare.disabled = false;
      apply.disabled = false;
    }
  };
  check.addEventListener("click", () => {
    disarm();
    body.replaceChildren(h("p", { class: "muted", textContent: "Yayınlar kontrol ediliyor…" }));
    void load("/update/check", "POST");
  });
  prepare.addEventListener("click", () => {
    disarm();
    if (!shownRelease) return;
    const selected = shownRelease;
    body.replaceChildren(h("p", { class: "muted", textContent: "Paket indiriliyor; kurulum yapılmıyor…" }));
    void load("/update/prepare", "POST", selected);
  });
  reprepare.addEventListener("click", () => {
    disarm();
    if (!shownRelease || !shownStale) return;
    const selected = { release: shownRelease, stale_receipt: shownStale };
    body.replaceChildren(h("p", { class: "muted", textContent: "Eski paket doğrulanıyor, sonra yenisi indiriliyor; kurulum yapılmıyor…" }));
    void load("/update/reprepare", "POST", selected);
  });
  // Installing replaces ted.exe: a second click within a few seconds confirms.
  install.addEventListener("click", () => {
    if (armed === undefined) {
      install.textContent = "Emin misiniz? Tekrar tıklayın";
      armed = window.setTimeout(disarm, 6000);
      return;
    }
    disarm();
    if (!shownRelease) return;
    const confirmed = shownRelease;
    body.replaceChildren(h("p", { class: "muted", textContent: "İndiriliyor, özet ve sürüm doğrulanıyor…" }));
    void load("/update/install", "POST", confirmed);
  });
  apply.addEventListener("click", () => {
    if (armed === undefined) {
      apply.textContent = "Emin misiniz? Tekrar tıklayın";
      armed = window.setTimeout(disarm, 6000);
      return;
    }
    disarm();
    if (!shownRelease) return;
    const confirmed = shownRelease;
    // Unsaved editor text lives only in this window and would be lost on close.
    const unsaved = projectExplorer.unsavedFiles();
    if (unsaved.length) {
      body.replaceChildren(h("p", { class: "warn", textContent: "Kaydedilmemiş dosyalar var: " + unsaved.join(", ") + ". Kaydedin veya kapatın, sonra tekrar deneyin." }));
      return;
    }
    if(!configAllowsManualUpdate()){
      body.replaceChildren(h("p",{class:"warn",textContent:"Ayarlar taslağı veya açık düzenleme var. Kaydedin ve Ayarları diskten yeniden yükleyin, sonra güncellemeyi tekrar deneyin."}));
      return;
    }
    manualUpdateExit={view,until:performance.now()+20_000};
    body.replaceChildren(h("p", { class: "muted", textContent: "Güncelleme isteniyor; Hangar kapanıp yeniden açılacak…" }));
    void load("/update/apply", "POST", confirmed);
  });
  resolve.addEventListener("click", () => { disarm(); void load("/update/resolve", "POST"); });
  folder.addEventListener("click", () => {
    void api<{ path?: string }>("/update/open-folder", { method: "POST" })
      .then((r) => { folderNote.hidden = false; folderNote.className = "small"; folderNote.textContent = `İndirme klasörü: ${r.path ?? ""}`; })
      .catch((error) => {
        folderNote.hidden = false;
        folderNote.className = "small error";
        folderNote.textContent = friendlyError(error instanceof Error ? error.message : String(error));
      });
  });
  const section = h("section", { class: "card" },
    h("h2", { textContent: "Güncellemeler" }),
    h("div", { class: "bar" }, check, prepare, reprepare, install, apply, resolve, folder),
    staleNote,
    folderNote,
    body,
  );
  void load("/update", "GET");
  return section;
}

function doctorPanel(): HTMLElement {
  const local = h("div", { ariaLive: "polite" });
  const remote = h("div", { ariaLive: "polite" });
  const jiraCheck = h("div", { ariaLive: "polite" }, h("p", { class: "muted small", textContent: "Jira bağlantısı: Henüz denenmedi." }));
  const checkJira = h("button", { type: "button", class: "primary", textContent: "Yalnız Jira bağlantısını dene" });
  const checkLocal = h("button", { type: "button", textContent: "Yerel kontrolü yenile" });
  const checkRemote = h("button", { type: "button", class: "ghost", textContent: "Jira / Jenkins bağlantısını dene" });
  const ready = (state: string) => ["ready", "present", "reachable", "reachable_empty"].includes(state);
  const attention = (state: string) => !ready(state) && state !== "not_configured";
  const row = (label: string, state: string, detail?: string) =>
    h("div", { class: "srow" },
      h("div", { class: "grow" },
        h("strong", { textContent: label }),
        detail ? h("div", { class: "muted small", textContent: detail }) : null,
      ),
      pill(DOCTOR_STATUS[state] ?? "Bilinmiyor", ready(state) ? "done" : attention(state) ? "failed" : ""),
    );
  const serviceRow = (service: DoctorService) => {
    const name = DOCTOR_SERVICES[service.name] ?? service.name;
    const target = service.instance
      ? `${name} · ${service.instance}`
      : service.status === "invalid_selection" ? `${name} · Varsayılan seçim` : name;
    return row(target, service.status,
      service.status === "missing_token" || service.status === "invalid_oauth" ? "Radar’da bu bağlantının kimlik bilgisini kontrol edin." : undefined);
  };
  const refresh = async () => {
    checkLocal.disabled = true;
    local.replaceChildren(h("p", { class: "muted", textContent: "Yerel kurulum kontrol ediliyor…" }));
    try {
      const data = await api<DoctorReport>("/doctor");
      const jira = data.radar_services.find(service => service.name === "jira");
      const otherServices = data.radar_services.filter(service => service.name !== "jira");
      const primaryTools = data.tools.filter(tool => tool.name === "ted" || tool.name === "radar");
      const otherTools = data.tools.filter(tool => !primaryTools.includes(tool));
      local.replaceChildren(h("div", { class: "card" },
        h("h3", { textContent: "İlk iş için yerel kurulum" }),
        ...primaryTools.map(tool => row(tool.name.toUpperCase(), tool.status, tool.version ?? undefined)),
        row("Hangar ayarları", data.ted_config), row("Radar ayarları", data.radar_config),
        jira ? serviceRow(jira) : row("Jira ayarı", "not_checked"),
        h("details", {}, h("summary", { textContent: "Pist, iş akışı ve diğer servislerin yerel durumu" }),
          ...otherTools.map(tool => row(tool.name.toUpperCase(), tool.status, tool.version ?? undefined)),
          row("İş akışı dizini", data.workflows), row("Pist ayar dosyası", data.pist_config),
          ...otherServices.filter(service => attention(service.status)).map(serviceRow),
          ...otherServices.filter(service => !attention(service.status)).map(serviceRow)),
      ));
    } catch (error) {
      showError(local, error);
    } finally {
      checkLocal.disabled = false;
    }
  };
  checkLocal.addEventListener("click", () => void refresh());
  checkJira.addEventListener("click", async () => {
    checkJira.disabled = checkRemote.disabled = true;
    jiraCheck.replaceChildren(h("p", { class: "muted", textContent: "Salt okunur Jira kontrolü…" }));
    try {
      const result = await api<DoctorService>("/doctor/jira", { method: "POST" });
      jiraCheck.replaceChildren(serviceRow(result));
    } catch {
      jiraCheck.replaceChildren(row("Jira", "unavailable"));
    } finally {
      checkJira.disabled = checkRemote.disabled = false;
    }
  });
  checkRemote.addEventListener("click", async () => {
    checkRemote.disabled = checkJira.disabled = true;
    remote.replaceChildren(h("p", { class: "muted", textContent: "Salt okunur bağlantı kontrolü yapılıyor…" }));
    try {
      const rows = await api<DoctorService[]>("/doctor/connections", { method: "POST" });
      const jira = rows.find(service => service.name === "jira");
      if (jira) jiraCheck.replaceChildren(serviceRow(jira));
      remote.replaceChildren(h("div", { class: "card" },
        h("h3", { textContent: "Canlı bağlantı kontrolü" }), ...rows.map(serviceRow)));
    } catch (error) {
      showError(remote, error);
    } finally {
      checkRemote.disabled = checkJira.disabled = false;
    }
  });
  const section = h("section", { class: "card" },
    h("h2", { textContent: "Kurulum teşhisi" }),
    h("p", { class: "muted small", textContent: "İlk Jira işini açmak için yalnız Hangar, Radar ve Jira ayarı gerekir. Yerel kontrol bağlantı veya token geçerliliğini kanıtlamaz." }),
    h("div", { class: "bar" }, checkLocal, checkJira),
    jiraCheck,
    h("details", {}, h("summary", { textContent: "Diğer kurulum kontrolleri" }),
      h("p", { class: "muted small", textContent: "Birlikte canlı kontrol, Jira ve yapılandırılmış ilk Jenkins işini okur." }),
      checkRemote, remote),
    local,
  );
  void refresh();
  return section;
}

type ClaudeMcpSpec={command:string;args:string[];env:Record<string,string>};
type ClaudeMcpRow={name:string;status:"missing"|"configured"|"conflict"|"unavailable";detail:string;spec:ClaudeMcpSpec|null;config_hint:string|null};
type ClaudeMcpPreview={scope:"user";claude:string|null;rows:ClaudeMcpRow[];blocker:string|null;can_apply:boolean;health_checked:boolean;preview_id:string};
type ClaudeMcpResult={added:string[];issues:string[];preview:ClaudeMcpPreview};
function claudeMcpPanel():HTMLElement {
 const box=h("section",{class:"card claude-mcp-setup",ariaLabel:"Claude CLI MCP kurulumu"});
 const rows=h("div",{class:"claude-mcp-rows"}),status=h("p",{class:"muted small",role:"status"});
 const check=h("button",{type:"button",textContent:"MCP kayıtlarını denetle"});
 const apply=h("button",{type:"button",class:"primary",textContent:"Eksik MCP’leri yapılandır",disabled:true});
 let current:ClaudeMcpPreview|null=null;
 const labels:Record<ClaudeMcpRow["status"],string>={missing:"Eksik",configured:"Yapılandırılmış",conflict:"Mevcut kayıt korunuyor",unavailable:"Hazır değil"};
 function draw(preview:ClaudeMcpPreview){
  current=preview;apply.disabled=!preview.can_apply;
  rows.replaceChildren(...compact([
   h("p",{class:"muted small session-path",textContent:"Claude CLI: "+(preview.claude||"CLI programı bulunamadı")}),
   preview.blocker?h("p",{class:"error",textContent:preview.blocker}):null,
   ...preview.rows.map(row=>h("article",{class:"claude-mcp-row"},
    h("div",{class:"session-head"},h("strong",{textContent:row.name.toUpperCase()}),pill(labels[row.status],row.status==="configured"?"done":row.status==="conflict"?"indeterminate":"")),
    h("p",{class:"small",textContent:row.detail}),
    row.config_hint?h("p",{class:"muted small session-path",textContent:"Araç ayar yolu: "+row.config_hint}):null,
    row.spec?h("details",{},h("summary",{textContent:"Önerilen sabit komut ve argümanlar"}),h("pre",{class:"claude-mcp-spec",textContent:JSON.stringify(row.spec,null,2)})):null
   )),
  ]));
 }
 check.addEventListener("click",async()=>{
  current=null;apply.disabled=true;check.disabled=true;status.textContent="Yalnız Hangar/Radar/Pist kayıtları okunuyor…";
  try{draw(await api<ClaudeMcpPreview>("/config/claude-mcp"));status.textContent="Yerel yapılandırma okundu. Sunucular başlatılmadı; bağlantı denetlenmedi.";}
  catch(e){showError(status,e);}finally{check.disabled=false;}
 });
 apply.addEventListener("click",async()=>{
  const plan=current;if(!plan?.can_apply)return;
  const names=plan.rows.filter(r=>r.status==="missing").map(r=>r.name.toUpperCase()).join(", ");
  if(!confirm(names+" eksik MCP kayıtları yalnız Claude CLI kullanıcı kapsamına eklensin mi? Farklı veya proje kayıtları değiştirilmez."))return;
  apply.disabled=check.disabled=true;status.textContent="Claude CLI kullanıcı kayıtları ekleniyor…";
  try{
    const result=await api<ClaudeMcpResult>("/config/claude-mcp",{method:"POST",body:JSON.stringify({preview_id:plan.preview_id,confirmed:true})});
    draw(result.preview);
    status.textContent=(result.added.length?"Eklenen: "+result.added.join(", ")+". ":"Yeni kayıt eklenmedi. ")+(result.issues.length?result.issues.join(" "):"Yapılandırma doğrulandı.")+" Yeni Claude oturumu aç veya mevcut oturumu normal şekilde yeniden aç. Bağlantı/model kontrolü yapılmadı.";
  }catch(e){current=null;apply.disabled=true;showError(status,e);}finally{check.disabled=false;}
 });
 box.append(h("h2",{textContent:"Claude CLI · MCP kurulumu"}),
  h("p",{textContent:"Hangar, Radar ve Pist’in yerel STDIO araçlarını Claude CLI’ye ekle. Yalnız kullanıcı kapsamına, eksik sabit kayıtlar eklenir; diğer sunucular ve kurum/proje ayarları korunur."}),
  h("p",{class:"muted small",textContent:"Çalışan Hangar’ın kaydedilmiş ayar yolu ve çalışma dizini kullanılır. Token/parola kopyalanmaz; sunucular başlatılmaz. Kullanıcı kapsamındaki araçlar yeni Claude oturumlarında görünür."}),
  h("div",{class:"bar"},check,apply),rows,status);
 return box;
}

async function renderConfig(): Promise<void> {
  if(activeScreen!=='config')return;
  const target=view;
  configExitReady=undefined;
  manualUpdateExit=undefined;
  const configBaseline=configEditRevision;
  const appearance = shellAppearancePanel();
  target.replaceChildren(appearance,h("p", { class: "muted", textContent: "Yükleniyor…" }));
  let file: ConfigFile;
  try {
    file = await api<ConfigFile>("/config");
    if(!target.isConnected)return;
  } catch (error) {
    showError(target,error);
    target.prepend(appearance);
    return;
  }
  let saved = "";
  const editor = h("textarea", { spellcheck: false });
  editor.value = file.text;
  // A textarea normalizes CRLF to LF; compare against what it actually holds, or a hand-written Windows file looks edited on open.
  saved = editor.value;
  const crlf = file.text.includes("\r\n");
  editor.rows = 32;
  editor.style.fontFamily = "ui-monospace, monospace";
  editor.style.whiteSpace = "pre";
  const msg = h("p", { class: "muted small", role: "status" });
  const jump = h("select", {});
  const fillSections = (sections: string[]) => {
    jump.replaceChildren(h("option", { value: "", textContent: "Bölüme git…" }), ...sections.map((s) => h("option", { value: s, textContent: s })));
  };
  fillSections(file.sections);
  const jumpTo = (name: string) => {
    if (!name) return;
    const match = new RegExp(`^\\[\\[?${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}[\\].]`, "m").exec(editor.value);
    if (match) {
      editor.focus();
      editor.setSelectionRange(match.index, match.index);
      const line = editor.value.slice(0, match.index).split("\n").length - 1;
      editor.scrollTop = Math.max(0, line * 19 - 40);
    } else {
      editor.focus();
      editor.setSelectionRange(editor.value.length, editor.value.length);
      editor.scrollTop = editor.scrollHeight;
      say(`[${name}] bölümü dosyada yok. Kılavuzdaki örneği mevcut ayarlara ekleyebilirsiniz; otomatik eklenmedi.`);
    }
    jump.value = "";
  };
  jump.addEventListener("change", () => jumpTo(jump.value));
  const say = (text: string, cls = "muted small") => {
    msg.className = cls;
    msg.textContent = text;
  };
  const check = h("button", { type: "button", textContent: "Doğrula" });
  const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
  const saveRestart = h("button", { type: "button", textContent: "Kaydet ve yeniden başlat" });
  const reload = h("button", { type: "button", class: "ghost", textContent: "Diskten yeniden yükle" });
  const support = h("button", { type: "button", class: "ghost", textContent: "Destek paketi oluştur" });
  support.addEventListener("click", async () => {
    support.disabled = true;
    try {
      const r = await api<{ path: string }>("/support/bundle", { method: "POST" });
      say(`Destek paketi hazır: ${r.path} (radar, ted, pist hata logları + sürümler + gizli bilgisi maskelenmiş ayarlar; hiçbir yere gönderilmedi).`, "ok small");
    } catch (error) {
      fail(error);
    }
    support.disabled = false;
  });
  const buttons = [check, save, saveRestart, reload];
  const busy = (on: boolean) => buttons.forEach((b) => (b.disabled = on));
  const fail = (error: unknown) => say(error instanceof Error ? error.message : String(error), "error");
  const body = (restart: boolean) => JSON.stringify({ text: editor.value, restart });

  // Form view: the same text as typed fields. Each edit is applied to the text on the daemon
  // (comments and layout stay), so the form and the file view always show one document.
  type CfgField = { path: string[]; section: string; key: string; kind: "string" | "int" | "float" | "bool" | "list" | "toml"; value: unknown; default: boolean; comment: string };
  const formBox = h("div", { class: "cfgform" });
  const formFind = h("input", { type: "search", class: "grow", placeholder: "Ayarlarda ara (bölüm, anahtar, açıklama)", ariaLabel: "Ayarlarda ara" });
  const guideSearch = h("input", { type: "search", class: "grow", placeholder: "Kılavuzda ara (örn. jenkins_tag, 429, user_slug)", ariaLabel: "Config kılavuzunda ara" });
  const guideBox = h("div", { class: "cfg-guide" });
  const guideCount = h("span", { class: "muted small", ariaLive: "polite" });
  const guideBar = h("div", { class: "bar" }, guideSearch, guideCount);
  const guideIntro = h("section", { class: "card cfg-intro" },
    h("h2", { textContent: "Config kullanım kılavuzu" }),
    h("p", { textContent: "Her ayarın amacı, geçerli değerleri ve örnekleri. Bu sayfa çevrimdışı çalışır; mevcut config’i değiştirmez." }),
    h("p", { class: "small muted", textContent: "Örnekler tam config değil, TOML parçalarıdır. Mevcut bölümle birleştirin; aynı başlığı ikinci defa yazmayın. Gerçek alan ID, repo, URL ve ortam isimlerinizi kullanın. Bağlı alanları ve tablo/dizi yapılarını Dosya görünümünde birlikte düzenleyin, Doğrula ve sonra Kaydet ve yeniden başlat ile uygulayın." }),
  );
  const guide = h("div", {}, guideIntro, guideBar, guideBox);
  const addPanel = h("section",{class:"card cfg-add-panel",hidden:true,ariaLabel:"Yeni ayar ekle"});
  const addToggle = h("button",{type:"button",class:"primary",textContent:"+ Ayar ekle",ariaExpanded:"false",disabled:true});
  const formBar = h("div", { class: "bar" }, formFind, addToggle,
    h("button", { type: "button", class: "ghost", textContent: "Config kullanım kılavuzu", onclick: () => setMode("guide") }));
  const formIntro = h("p", { class: "muted small", textContent: "Form yalnız tanımlı ayarları gösterir. + Ayar ekle ile henüz tanımlanmamış alanları veya yeni kural/ortam kayıtlarını seç. Ekleme yalnız taslağı değiştirir; Kaydet ile diske yazılır. Kılavuz her alanı açıklar." });
  const openGuideSection = (section: string) => {
    guideSearch.value = section;
    setMode("guide");
    guideIntro.scrollIntoView({ block: "start" });
  };
  const drawGuide = () => {
    const q = cfgSearchText(guideSearch.value.trim());
    const sections = CONFIG_GUIDE.filter((s) => !q || cfgSearchText([s.id, s.title, s.description, s.note ?? "", s.example ?? "", ...Object.entries(s.fields).flat()].join(" ")).includes(q));
    guideCount.textContent = `${sections.length} / ${CONFIG_GUIDE.length} bölüm`;
    guideBox.replaceChildren(...sections.map((s) => {
      const entries = Object.entries(s.fields);
      const parentMatch = !q || cfgSearchText(`${s.id} ${s.title} ${s.description} ${s.note ?? ""}`).includes(q);
      const matches = parentMatch ? entries : entries.filter(([key, desc]) => cfgSearchText(`${s.id}.${key} ${desc}`).includes(q));
      const fields = matches.length ? matches : entries;
      const copy = h("button", { type: "button", textContent: "Örneği kopyala" });
      const copied = h("span", { class: "muted small", ariaLive: "polite" });
      copy.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(s.example ?? "");
          copied.textContent = "Örnek kopyalandı; config değişmedi.";
        } catch {
          copied.textContent = "Kopyalama izni yok; örnek metnini seçerek kopyalayın.";
        }
      });
      const editSection = h("button", { type: "button", class: "ghost", textContent: "Dosyada aç" });
      editSection.addEventListener("click", () => {
        setMode("file");
        if (s.id === "genel") { editor.focus(); editor.setSelectionRange(0, 0); editor.scrollTop = 0; }
        else jumpTo(s.id);
        editor.scrollIntoView({ block: "nearest" });
      });
      return h("details", { class: "cfg-guide-section", open: Boolean(q) || s.id === "deploy" },
        h("summary", {}, h("strong", { textContent: s.title }), h("code", { textContent: s.id === "genel" ? "version" : `[${s.id}]` }), h("span", { class: "muted small", textContent: `${fields.length} ayar` })),
        h("div", { class: "cfg-guide-content" },
          h("p", { textContent: s.description }),
          s.note ? h("p", { class: "cfg-guide-note", textContent: s.note }) : null,
          h("dl", { class: "cfg-guide-fields" }, ...fields.flatMap(([key, desc]) => [
            h("dt", { textContent: s.id === "genel" ? key : `${s.id}.${key}` }), h("dd", { textContent: desc }),
          ])),
          s.example ? h("div", { class: "cfg-example" },
            h("div", { class: "bar" }, h("strong", { textContent: "Örnek TOML · değişiklik yapmaz" }), h("span", { class: "grow" }), copy, editSection, copied),
            h("pre", { textContent: s.example }),
          ) : null,
        ),
      );
    }), ...(sections.length ? [] : [h("p", { class: "muted", textContent: "Kılavuzda eşleşen ayar yok." })]));
  };
  guideSearch.addEventListener("input", drawGuide);
  let formFields: CfgField[] = [];
  // Blur/change and immediate Save must be serialized; previously a save could
  // submit the old text while the asynchronous form edit was still in flight.
  let editQueue: Promise<void> = Promise.resolve();
  let editFailed = false;
  let saving = false;
  const applyChanges = (changes: {path:string[];value:unknown}[]): Promise<boolean> => {
    if(saving)return Promise.resolve(false);
    configEditRevision++;
    let ok=false;
    editQueue=editQueue.then(async()=>{
      try {
        const r=await api<{text:string}>("/config/apply",{method:"POST",body:JSON.stringify({text:editor.value,changes})});
        editor.value=r.text;editFailed=false;ok=true;
        say("Kaydedilmemiş değişiklik var.");
      } catch(error){editFailed=true;fail(error);}
    });
    return editQueue.then(()=>ok);
  };
  const edit = async (field: CfgField, value: unknown) => {
    if(await applyChanges([{path:field.path,value}])){
      field.value=field.kind==="toml"?(value as {$toml:string}).$toml:value;field.default=false;
    } else drawForm();
  };
  // Every documented field can be discovered, even when absent from the
  // example template. Complex values remain typed TOML and are validated by Rust.
  const arrays:Record<string,string>={
    "pr_gate.rules": 'id = ""\ntarget_pattern = ""\ndecision = "review"',
    "deploy.environments": 'name = ""\nlabel = ""\njql = ""\nauto = false',
    "trace.environments": 'name = ""\ngraylog_environment = ""\nstreams = []',
    "analyzer.queries": 'id = ""\nlabel = ""\nquery = ""\nkind = "exception"',
    "compare.environments": 'id = ""\nlabel = ""\nkind = "code"\napplication = ""',
    "compare.comparisons": 'left = ""\nright = ""',
    "compare.services": 'id = ""\nlabel = ""\nvars = {}',
    "agent.ai.models": 'name = ""\ntoken_env = ""',
  };
  type AddChoice={path:string[];label:string;description:string;field?:CfgField;entry?:string};
  const addSearch=h("input",{type:"search",placeholder:"Eksik ayar, bölüm veya kural ara",ariaLabel:"Eksik ayar ara"});
  const choices=h("div",{class:"cfg-add-options"});
  const addEditor=h("div",{class:"cfg-add-editor"});
  const samePath=(a:string[],b:string[])=>a.length===b.length&&a.every((p,i)=>p===b[i]);
  const prefix=(a:string[],b:string[])=>a.length<=b.length&&a.every((p,i)=>p===b[i]);
  const normalized=(p:string[])=>p.filter(x=>!/^\d+$/.test(x)).join(".");
  const buildChoices=():AddChoice[]=>{
    const actual=formFields.filter(f=>!f.default),out:AddChoice[]=[];
    const add=(path:string[],description:string)=>{
      if(actual.some(f=>prefix(f.path,path)||prefix(path,f.path))||out.some(c=>samePath(c.path,path)))return;
      if(deploySourceKeys.includes(path[path.length-1])&&path[0]==="deploy")return;
      const field=formFields.find(f=>samePath(f.path,path))??formFields.find(f=>normalized(f.path)===normalized(path));
      out.push({path,label:path.join("."),description,field});
    };
    for(const f of formFields.filter(f=>f.default))add(f.path,configGuideField(f.path)??f.comment);
    for(const [name,entry] of Object.entries(arrays)){
      const path=name.split(".");
      out.push({path:[...path,"+"],label:name+" · Yeni kayıt",description:"Yeni tablo dizisi kaydı. Mevcut kayıtlar korunur.",entry});
    }
    for(const group of CONFIG_GUIDE)for(const [key,description] of Object.entries(group.fields)){
      const path=group.id==="genel"?[key]:[group.id,...key.split(".")];
      const arr=Object.keys(arrays).map(a=>a.split(".")).find(a=>prefix(a,path));
      if(arr){
        if(path.length===arr.length)continue;
        const indices=[...new Set(actual.filter(f=>prefix(arr,f.path)&&/^\d+$/.test(f.path[arr.length]??"")).map(f=>f.path[arr.length]))];
        for(const i of indices)add([...arr,i,...path.slice(arr.length)],description);
      }else add(path,description);
    }
    return out.sort((a,b)=>a.label.localeCompare(b.label));
  };
  const addPrRule=(choice:AddChoice)=>{
    const field=(name:string,type="text")=>h("input",{type,ariaLabel:name,placeholder:name});
    const id=field("Kural ID"),target=field("Hedef branch regex"),source=field("Kaynak branch regex (isteğe bağlı)");
    const decision=h("select",{ariaLabel:"Kural kararı"},h("option",{value:"review",textContent:"review · manuel"}),h("option",{value:"auto_approve",textContent:"auto_approve"}));
    const files=field("En fazla dosya","number"),lines=field("En fazla değişen satır","number");
    files.min=lines.min="0";
    const author=field("Yorum sahibi regex (isteğe bağlı)"),comment=field("Yorum metni regex (isteğe bağlı)");
    const limits=h("div",{class:"bar",hidden:true},files,lines);
    decision.addEventListener("change",()=>{limits.hidden=decision.value!=="auto_approve";});
    const add=h("button",{type:"button",class:"primary",textContent:"Taslağa ekle"});
    add.addEventListener("click",async()=>{
      if(!id.value.trim()||!target.value.trim()){say("Kural ID ve hedef regex gerekli.","error");return;}
      if(Boolean(author.value.trim())!==Boolean(comment.value.trim())){say("Yorum koşulu için hem yazar hem metin regex'i gerekli.","error");return;}
      const raw=["id = "+JSON.stringify(id.value.trim()),"target_pattern = "+JSON.stringify(target.value),"decision = "+JSON.stringify(decision.value)];
      if(source.value.trim())raw.push("source_pattern = "+JSON.stringify(source.value));
      if(author.value.trim())raw.push("comment = { author_pattern = "+JSON.stringify(author.value)+", text_pattern = "+JSON.stringify(comment.value)+" }");
      if(decision.value==="auto_approve"){
        const parts=[[files,"max_files"],[lines,"max_changed_lines"]] as [HTMLInputElement,string][];
        const given=parts.filter(([i])=>i.value!=="");
        if(given.some(([i])=>!Number.isSafeInteger(Number(i.value))||Number(i.value)<0)){say("Limitler negatif olmayan tam sayı olmalı.","error");return;}
        if(given.length)raw.push("limits = { "+given.map(([i,k])=>k+" = "+Number(i.value)).join(", ")+" }");
      }
      add.disabled=true;
      if(await applyChanges([{path:choice.path,value:{$table:raw.join("\n")}}])){
        addEditor.replaceChildren();await loadForm();say("Kural taslağa eklendi; otomatik onay anahtarı değiştirilmedi.","ok small");
      }else add.disabled=false;
    });
    addEditor.replaceChildren(h("strong",{textContent:"Yeni PR kuralı"}),h("p",{class:"small muted",textContent:"İlk eşleşen kural kazanır; yeni kural listenin sonuna eklenir. Varsayılan manuel review."}),h("div",{class:"bar"},id,target,source,decision),limits,h("details",{},h("summary",{textContent:"Yorum koşulu (isteğe bağlı)"}),h("div",{class:"bar"},author,comment)),h("div",{class:"bar"},add));
    id.focus();
  };
  const showAddChoice=(choice:AddChoice)=>{
    if(choice.path.join(".")==="pr_gate.rules.+"){addPrRule(choice);return;}
    const kind=choice.entry!==undefined?"entry":choice.field?.kind??"toml";
    let input:HTMLInputElement|HTMLTextAreaElement|HTMLSelectElement;
    if(kind==="entry"||kind==="toml"||kind==="list"){
      input=h("textarea",{rows:kind==="entry"?6:3,ariaLabel:"Yeni ayar değeri",spellcheck:false,value:choice.entry??""});
      input.placeholder=kind==="toml"?'TOML değeri: örn. "metin", true, 123, [] veya {}':kind==="list"?"Her satıra bir değer":"";
    } else if(kind==="bool"){
      input=h("select",{ariaLabel:"Yeni ayar değeri"},h("option",{value:"",textContent:"Değer seç…"}),h("option",{value:"true",textContent:"true"}),h("option",{value:"false",textContent:"false"}));
    } else {
      input=h("input",{type:kind==="int"||kind==="float"?"number":"text",ariaLabel:"Yeni ayar değeri",placeholder:choice.field?.value!==undefined?String(choice.field.value):""});
      if(kind==="float")input.step="any";
    }
    const add=h("button",{type:"button",class:"primary",textContent:"Taslağa ekle"});
    add.addEventListener("click",async()=>{
      const raw=input.value;
      if(!raw.trim()&&kind!=="string"&&kind!=="list"){say("Önce bir değer girin.","error");return;}
      const value=kind==="entry"?{$table:raw}:kind==="toml"?{$toml:raw}:kind==="list"?raw.split("\n").map(s=>s.trim()).filter(Boolean):kind==="bool"?raw==="true":kind==="int"||kind==="float"?Number(raw):raw;
      add.disabled=true;
      if(await applyChanges([{path:choice.path,value}])){
        addEditor.replaceChildren();await loadForm();
        say("Ayar taslağa eklendi; henüz diske kaydedilmedi.","ok small");
      }else add.disabled=false;
    });
    addEditor.replaceChildren(h("strong",{textContent:choice.label}),h("p",{class:"small muted",textContent:choice.description}),input,h("div",{class:"bar"},add));
    input.focus();
  };
  const drawAddChoices=()=>{
    if(addPanel.hidden)return;
    const q=cfgSearchText(addSearch.value.trim());
    const list=buildChoices().filter(c=>!q||cfgSearchText(c.label+" "+c.description).includes(q));
    choices.replaceChildren(...list.map(c=>h("button",{type:"button",class:"ghost cfg-add-choice",textContent:"+ "+c.label,onclick:()=>showAddChoice(c)})),...(list.length?[]:[h("p",{class:"muted small",textContent:"Eşleşen eksik ayar yok."})]));
  };
  addSearch.addEventListener("input",drawAddChoices);
  addToggle.addEventListener("click",()=>{
    addPanel.hidden=!addPanel.hidden;addToggle.setAttribute("aria-expanded",String(!addPanel.hidden));
    if(!addPanel.hidden){drawAddChoices();addSearch.focus();}else{addEditor.replaceChildren();}
  });
  addPanel.append(h("p",{class:"muted small",textContent:"Bir ayar veya yeni kayıt seç. Örnek değerler kendiliğinden kaydedilmez."}),addSearch,choices,addEditor);
  const control = (f: CfgField): HTMLElement => {
    if(f.kind==="toml"){
      const input=h("textarea",{rows:3,spellcheck:false,value:String(f.value??""),ariaLabel:f.path.join(".")});
      input.addEventListener("change",()=>void edit(f,{$toml:input.value}));
      return input;
    }
    if (f.kind === "bool") {
      const box = h("input", { type: "checkbox", checked: f.value === true });
      box.addEventListener("change", () => void edit(f, box.checked));
      return box;
    }
    if (f.kind === "list") {
      const area = h("textarea", { rows: Math.max(2, (f.value as string[]).length + 1), spellcheck: false });
      area.value = (f.value as string[]).join("\n");
      area.addEventListener("change", () => void edit(f, area.value.split("\n").map((x) => x.trim()).filter(Boolean)));
      return area;
    }
    const input = h("input", { type: f.kind === "string" ? "text" : "number", class: "grow", spellcheck: false, ariaLabel:f.path.join(".") });
    if (f.kind === "float") input.step = "any";
    input.value = String(f.value ?? "");
    input.addEventListener("change", () => {
      if (f.kind === "string") return void edit(f, input.value);
      const n = Number(input.value);
      if (input.value.trim() === "" || Number.isNaN(n)) return say("Sayı girin.", "error");
      void edit(f, n);
    });
    return input;
  };
  // These values form one validated contract. Missing example values must not
  // look like actual saved inputs; submit the group in one apply transaction.
  const deploySourceKeys = ["commit_source", "build_url_field", "jenkins_base_url"];
  const deploySourceField = (f: CfgField) => f.section === "deploy" && deploySourceKeys.includes(f.key);
  // Group draft survives a form redraw/search; never silently discard a selection.
  let deployDraft: string[] | null = null;
  const flushDeploySource = async () => {
    await editQueue;
    if(editFailed)throw new Error("Önce başarısız form değişikliğini düzeltin.");
    if(!deployDraft)return;
    const values=deployDraft;
    if(values[0]==="jenkins_tag"&&!values[1])throw new Error("jenkins_tag için Jira build bağlantısının alan ID’si gerekli.");
    const r=await api<{text:string}>("/config/apply",{method:"POST",body:JSON.stringify({text:editor.value,changes:deploySourceKeys.map((key,i)=>({path:["deploy",key],value:values[i]}))})});
    editor.value=r.text;
    for(const [i,key] of deploySourceKeys.entries()){const f=formFields.find(f=>f.section==="deploy"&&f.key===key);if(f){f.value=values[i];f.default=false;}}
    if(deployDraft===values)deployDraft=null;
    say("Kaydedilmemiş değişiklik var.");
  };
  const deploySourceGroup = () => {
    const value = (key: string) => {
      const field = formFields.find(f => f.section === "deploy" && f.key === key);
      return deployDraft?.[deploySourceKeys.indexOf(key)] ?? (field && !field.default ? String(field.value ?? "") : "");
    };
    const source = h("select", {ariaLabel:"Deploy commit_source"},
      h("option",{value:"version_hash",textContent:"version_hash"}),h("option",{value:"jenkins_tag",textContent:"jenkins_tag"}));
    source.value=value("commit_source") || "version_hash";
    const field=h("input",{type:"text",ariaLabel:"Deploy build_url_field",placeholder:"Gerçek Jira alan ID'si",value:value("build_url_field")});
    const base=h("input",{type:"text",ariaLabel:"Deploy jenkins_base_url",placeholder:"Otomatik: Radar aktif profili",value:value("jenkins_base_url")});
    const notice=h("p",{class:"small muted",role:"status"});
    const update=()=>{
      const tag=source.value==="jenkins_tag";
      field.required=tag;
      notice.textContent=tag&&!field.value.trim()?"jenkins_tag için Jira build bağlantısının alan ID’si gerekli.": "Jenkins adresi boşsa Radar’dan alınır. Kaydet ve yeniden başlat ile etkinleştirilir.";
    };
    const changed=()=>{deployDraft=[source.value,field.value.trim(),base.value.trim()];update();say("Kaydedilmemiş değişiklik var.");};
    source.addEventListener("change",changed);field.addEventListener("input",changed);base.addEventListener("input",changed);update();
    return h("div",{class:"card",ariaLabel:"Deploy commit kaynağı"},
      h("label",{class:"cfgrow"},h("span",{textContent:"commit_source"}),source),
      h("label",{class:"cfgrow"},h("span",{textContent:"build_url_field"}),field),
      h("details",{open:!!base.value},h("summary",{textContent:"Eski Jenkins adresi kısıtı (isteğe bağlı)"}),h("label",{class:"cfgrow"},h("span",{textContent:"jenkins_base_url"}),base)),notice);
  };
  const jiraFilterField = (f: CfgField) => f.path[0] === "jira" && f.path[1] === "filters";
  const jiraFilterManager = (): HTMLElement => {
    const section = h("fieldset", { ariaLabel: "İşler filtreleri" },
      h("legend", { textContent: "İşler filtreleri" }),
      h("p", { class: "muted small", textContent: "Tümü korunur. Etkin filtreler yalnız İşler ekranında seçilince sorgulanır; Kaydet ve yeniden başlat ile uygulanır." }));
    const keys = [...new Set(formFields.filter(f => jiraFilterField(f) && !f.default).map(f => f.path[2]))];
    const labels: Record<string,string> = {
      id:"Filtre kimliği", label:"Filtre adı", jql:"İş / alt görev JQL",
      parent_jql:"Üst iş JQL (isteğe bağlı, ORDER BY olmadan)", enabled:"Etkin",
    };
    for (const index of keys) {
      const field = (key:string) => formFields.find(f => f.path.join(".") === `jira.filters.${index}.${key}`);
      const group = h("fieldset", {}, h("legend", { textContent: String(field("label")?.value ?? "Filtre") }));
      for (const key of ["id","label","jql","parent_jql","enabled"]) {
        const current = field(key);
        const f: CfgField = current ?? { path:["jira","filters",index,key], section:`jira.filters[${index}]`, key,
          kind:key === "enabled" ? "bool" : "string", value:key === "enabled" ? false : "", default:true, comment:"" };
        const input = key === "enabled" ? h("input", { type:"checkbox", checked:f.value === true })
          : h("input", { type:"text", class:"grow", value:String(f.value ?? ""), spellcheck:false, ariaLabel:labels[key],
              maxLength:key === "jql" || key === "parent_jql" ? 2048 : key === "id" ? 40 : 80 });
        input.addEventListener("change", async () => {
          await edit(f, key === "enabled" ? input.checked : input.value);
          if (!f.default && !current && !formFields.some(old => old.path.join(".") === f.path.join("."))) formFields.push(f);
        });
        group.append(h("label", { class:"cfgrow" }, h("span", { class:"k", textContent:labels[key] }), input));
      }
      const remove = h("button", { type:"button", class:"ghost", textContent:"Filtreyi taslaktan kaldır" });
      remove.addEventListener("click", async () => {
        if (!confirm("Bu filtreyi ayar taslağından kaldırın mı?")) return;
        remove.disabled=true;
        if (await applyChanges([{path:["jira","filters",index],value:null}])) await loadForm();
        else remove.disabled=false;
      });
      group.append(remove);
      section.append(group);
    }
    const newName=h("input", { type:"text", ariaLabel:"Yeni filtre adı", placeholder:"Örn. Testteki işlerim", maxLength:80 });
    const usedIds = new Set(formFields.filter(f=>jiraFilterField(f) && f.key==="id" && !f.default).map(f=>String(f.value)));
    let n=1; while(usedIds.has("filter-"+n))n++;
    const newId=h("input",{type:"text",ariaLabel:"Yeni filtre kimliği",value:"filter-"+n,maxLength:40,spellcheck:false});
    const child=h("input",{type:"text",ariaLabel:"Yeni iş / alt görev JQL",placeholder:'assignee = currentUser() AND issuetype = "Development Task"',maxLength:2048,spellcheck:false});
    const parent=h("input",{type:"text",ariaLabel:"Yeni üst iş JQL",placeholder:'issuetype = Story AND status = "Test" AND (assignee != currentUser() OR assignee IS EMPTY)',maxLength:2048,spellcheck:false});
    const enabled=h("input",{type:"checkbox",checked:true});
    const add=h("button",{type:"button",textContent:"Filtreyi taslağa ekle"});
    add.addEventListener("click",async()=>{
      if(!newName.value.trim()||!newId.value.trim()||!child.value.trim()) { say("Filtre adı, kimliği ve iş JQL gerekli.","error");return; }
      const raw = ["id = "+JSON.stringify(newId.value.trim()),"label = "+JSON.stringify(newName.value.trim()),
        "jql = "+JSON.stringify(child.value),"parent_jql = "+JSON.stringify(parent.value), "enabled = "+String(enabled.checked)].join("\n");
      add.disabled=true;
      if(await applyChanges([{path:["jira","filters","+"],value:{$table:raw}}])) {
        await loadForm();say("Filtre taslağa eklendi; kaydedilmedi.","ok small");
      } else add.disabled=false;
    });
    section.append(h("fieldset",{},h("legend",{textContent:"Yeni filtre"}),
      h("label",{class:"cfgrow"},h("span",{class:"k",textContent:"Filtre adı"}),newName),
      h("label",{class:"cfgrow"},h("span",{class:"k",textContent:"Filtre kimliği"}),newId),
      h("label",{class:"cfgrow"},h("span",{class:"k",textContent:"İş / alt görev JQL"}),child),
      h("label",{class:"cfgrow"},h("span",{class:"k",textContent:"Üst iş JQL (isteğe bağlı, ORDER BY olmadan)"}),parent),
      h("label",{class:"cfgrow"},h("span",{class:"k",textContent:"Etkin"}),enabled),add));
    return section;
  };
  const drawForm = () => {
    const q = cfgSearchText(formFind.value.trim());
    const shown = formFields.filter((f) => !jiraFilterField(f) && (!f.default || deploySourceField(f)) && (!q || cfgSearchText(`${f.section} ${f.key} ${f.comment} ${configGuideField(f.path) ?? ""}`).includes(q)));
    const sections = [...new Set(shown.map((f) => f.section))];
    const showJiraFilters = !q || cfgSearchText("jira filters İşler filtreleri JQL üst görev alt görev").includes(q)
      || formFields.some(f => jiraFilterField(f) && cfgSearchText(String(f.value ?? "")).includes(q));
    formBox.replaceChildren(
      ...(showJiraFilters ? [jiraFilterManager()] : []),
      ...(shown.length === 0 && !showJiraFilters ? [h("div",{class:"bar"},h("p", { class: "muted", textContent: "Tanımlı eşleşen ayar yok." }),h("button",{type:"button",class:"ghost",textContent:"+ Eksik ayarlarda ara",onclick:()=>{addPanel.hidden=false;addToggle.setAttribute("aria-expanded","true");addSearch.value=formFind.value;drawAddChoices();addSearch.focus();}}))] : []),
      ...sections.map((sec) =>
        h(
          "fieldset",
          {},
          h("legend", { textContent: sec || "genel" }),
          h("button", { type: "button", class: "ghost small cfg-section-help", textContent: "Bölüm kılavuzu", onclick: () => openGuideSection(sec.split(/[.[]/)[0] || "genel") }),
          ...(sec==="deploy"&&shown.some(deploySourceField)?[deploySourceGroup()]:[]),
          ...shown
            .filter((f) => f.section === sec && !deploySourceField(f))
            .map((f) => h("label", { class: `cfgrow${f.default ? " isdefault" : ""}` }, h("span", { class: "k", textContent: f.key, title: f.path.join(".") }), control(f),
              h("span", { class: "small c" },
                f.default ? h("span", { class: "cfg-example-label", textContent: "Örnek · dosyada yok" }) : null,
                h("span", { textContent: configGuideField(f.path) ?? (f.comment || "Bu anahtar için kılavuzda açıklama yok.") }),
                f.comment && configGuideField(f.path) ? h("span", { class: "muted cfg-file-comment", textContent: f.comment }) : null,
              ))),
        ),
      ),
    );
  };
  formFind.addEventListener("input", drawForm);
  const loadForm = async () => {
    addToggle.disabled=true;
    try {
      formFields = (await api<{ fields: CfgField[] }>("/config/fields", { method: "POST", body: JSON.stringify({ text: editor.value, restart: false }) })).fields;
      say(editor.value === saved ? "" : "Kaydedilmemiş değişiklik var.");
      drawForm();
      drawAddChoices();
    } catch (error) {
      fail(error);
      setMode("file");
    } finally {addToggle.disabled=false;}
  };
  const modeBar = h("span", { class: "subtabs" });
  const setMode = (mode: string) => {
    if(saving)return;
    if(mode!=="form"&&deployDraft){
      saving=true;busy(true);formBox.inert=addPanel.inert=true;
      void flushDeploySource().then(()=>{saving=false;busy(false);formBox.inert=addPanel.inert=false;setMode(mode);},error=>{fail(error);saving=false;busy(false);formBox.inert=addPanel.inert=false;});
      return;
    }
    localStorage.setItem("ted.config.mode", mode);
    modeBar.replaceChildren(
      ...[["form", "Form"], ["file", "Dosya"], ["guide", "Kılavuz"]].map(([id, label]) => {
        const b = h("button", { type: "button", class: `chip${id === mode ? " on" : ""}`, textContent: label });
        b.setAttribute("aria-pressed", String(id === mode));
        b.addEventListener("click", () => setMode(id));
        return b;
      }),
    );
    const isForm = mode === "form";
    formIntro.hidden = formBar.hidden = formBox.hidden = !isForm;
    if(!isForm){addPanel.hidden=true;addToggle.setAttribute("aria-expanded","false");}
    editor.hidden = jump.hidden = hint.hidden = mode !== "file";
    guide.hidden = mode !== "guide";
    for (const button of [check, save, saveRestart, reload, support]) button.hidden = mode === "guide";
    if (isForm) void loadForm();
    if (mode === "guide") drawGuide();
  };
  editor.addEventListener("keydown", (e) => {
    if (e.key === "Tab" && !e.shiftKey) {
      e.preventDefault();
      editor.setRangeText("  ", editor.selectionStart, editor.selectionEnd, "end");
      editor.dispatchEvent(new Event("input"));
    } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
      e.preventDefault();
      void doSave(false);
    }
  });

  check.addEventListener("click", async () => {
    if(saving)return;
    saving=true;busy(true);formBox.inert=addPanel.inert=true;editor.readOnly=true;
    try {
      await flushDeploySource();
      const r = await api<{ sections: string[] }>("/config/validate", { method: "POST", body: body(false) });
      fillSections(r.sections);
      say("Geçerli.", "ok small");
    } catch (error) {
      fail(error);
    }
    saving=false;busy(false);formBox.inert=addPanel.inert=false;editor.readOnly=false;
  });
  const doSave = async (restart: boolean) => {
    if(saving)return;
    saving=true;busy(true);formBox.inert=addPanel.inert=true;editor.readOnly=true;
    try {
      await flushDeploySource();
      const text=crlf?editor.value.replace(/\r?\n/g,"\r\n"):editor.value;
      const r = await api<ConfigSaved>("/config", { method: "PUT", body: JSON.stringify({text,restart}) });
      saved = editor.value;
      fillSections(r.sections);
      if(r.requires_reopen){
        say("Kaydedildi. Port veya state_dir değişti; açık ajanları korumak için Hangar'ı kendin kapatıp yeniden aç. Eski kayıtlar taşınmadı.","warn small");
      }else if(r.restarting){
        const previous=r.runtime_id??file.runtime_id;
        say("Kaydedildi. Hangar ayarları yeniden yükleniyor; terminal oturumları açık kalacak.");
        let changed=false;
        for(let i=0;i<40;i++){
          await new Promise(resolve=>setTimeout(resolve,750));
          try{
            const fresh=await api<ConfigFile>("/config",{signal:AbortSignal.timeout(2000)});
            if(fresh.runtime_id&&fresh.runtime_id!==previous&&fresh.text===text){
              file=fresh;changed=true;break;
            }
          }catch{/* Listener is temporarily unavailable during reload. */}
        }
        if(!changed)throw new Error("Ayar kaydedildi fakat yeniden yükleme doğrulanamadı. Hangar durumunu kontrol edin.");
        say("Kaydedildi ve Hangar yeniden yüklendi. Terminal oturumları korunuyor.","ok small");
        void refreshStatus();
      }else say("Kaydedildi. Değişiklikler yeniden başlatılınca geçerli olur.","ok small");
    } catch (error) {
      fail(error);
    }finally{saving=false;busy(false);formBox.inert=addPanel.inert=false;editor.readOnly=false;}
  };
  save.addEventListener("click", () => void doSave(false));
  saveRestart.addEventListener("click", () => void doSave(true));
  reload.addEventListener("click", () => {
    if ((editor.value !== saved || deployDraft) && !confirm("Kaydedilmemiş değişiklikler silinsin mi?")) return;
    void renderConfig();
  });
  editor.addEventListener("input", () => {editFailed=false;say(editor.value === saved ? "" : "Kaydedilmemiş değişiklik var.");});

  const hint = h("p", { class: "muted small", textContent: "Yorumlar korunur. Kaydetmeden önce dosya doğrulanır; geçersizse yazılmaz. Önceki hâl config-backups/ klasörüne yedeklenir (son 10). Ctrl+S kaydeder." });
  target.replaceChildren(
    appearance,
    h("div", { class: "bar" }, h("strong", { textContent: "ted.toml" }), modeBar, h("span", { class: "muted small", textContent: file.path }), h("span", { class: "grow" }), jump, check, save, saveRestart, reload, support),
    msg,
    formIntro,
    formBar,
    addPanel,
    formBox,
    guide,
    editor,
    hint,
    updatesPanel(),
    claudeMcpPanel(),
    doctorPanel(),
  );
  const lastMode = localStorage.getItem("ted.config.mode");
  setMode(lastMode === "file" || lastMode === "guide" ? lastMode : "form");
  configExitReady=()=>view===target && target.isConnected && configEditRevision===configBaseline && editor.value===saved && !deployDraft && !saving && !editFailed && addPanel.hidden;
}


// ---------- Files (read-only viewer for what ted writes for agents and analysis) ----------

type FileEntry = { name: string; dir: boolean; size: number; modified: number };
type FileContent = { path: string; size: number; modified: number; text: string; truncated: boolean; binary: boolean };

let filesPath = "";
let filesOpen = "";

/// A task folder path (absolute or relative) -> path relative to the state folder.
function stateRelative(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  const at = parts.findIndex((p) => ["review-tasks", "work", "agent-runs"].includes(p));
  return at < 0 ? "" : parts.slice(at).join("/");
}

/// Link that opens the Dosyalar tab at a task folder.
function filesLink(path: string): HTMLElement {
  const link = h("button", { type: "button", class: "linkish", textContent: "Dosyaları gör" });
  link.addEventListener("click", () => {
    filesPath = stateRelative(path);
    filesOpen = "";
    show("files");
  });
  return link;
}

function fileSize(bytes: number): string {
  return bytes < 1024 ? `${bytes} B` : bytes < 1048576 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1048576).toFixed(1)} MB`;
}

function fileTime(seconds: number): string {
  return seconds ? new Date(seconds * 1000).toLocaleString("tr-TR", { dateStyle: "short", timeStyle: "short" }) : "-";
}

function inlineMd(text: string): (Node | string)[] {
  const out: (Node | string)[] = [];
  const re = /`([^`]+)`|\*\*([^*]+)\*\*/g;
  let last = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m.index > last) out.push(text.slice(last, m.index));
    out.push(m[1] !== undefined ? h("code", { textContent: m[1] }) : h("strong", { textContent: m[2] }));
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/// Small Markdown renderer (headings, lists, code fences, tables, paragraphs); text only, no HTML.
function renderMarkdown(src: string): HTMLElement {
  const root = h("div", { class: "md" });
  const lines = src.replace(/\r\n/g, "\n").split("\n");
  let i = 0;
  const startsBlock = (l: string) => /^(#{1,6}\s|```|\s*[-*]\s|\s*\d+[.)]\s|\|)/.test(l);
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i++;
    } else if (line.startsWith("```")) {
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].startsWith("```"); i++) code.push(lines[i]);
      i++;
      root.append(h("pre", { class: "code", textContent: code.join("\n") }));
    } else if (/^#{1,6}\s/.test(line)) {
      const level = Math.min(line.match(/^#+/)![0].length + 1, 6);
      root.append(h(`h${level}` as "h2", {}, ...inlineMd(line.replace(/^#+\s+/, ""))));
      i++;
    } else if (/^\s*([-*]|\d+[.)])\s/.test(line)) {
      const ordered = /^\s*\d/.test(line);
      const list = h(ordered ? "ol" : "ul");
      for (; i < lines.length && /^\s*([-*]|\d+[.)])\s/.test(lines[i]); i++) list.append(h("li", {}, ...inlineMd(lines[i].replace(/^\s*([-*]|\d+[.)])\s+/, ""))));
      root.append(list);
    } else if (line.startsWith("|")) {
      const rows: string[][] = [];
      for (; i < lines.length && lines[i].startsWith("|"); i++) {
        if (/^\|[\s:|-]+\|?\s*$/.test(lines[i])) continue;
        rows.push(lines[i].replace(/^\||\|\s*$/g, "").split("|").map((c) => c.trim()));
      }
      const table = h("table", { class: "md-table" });
      rows.forEach((r, n) => table.append(h("tr", {}, ...r.map((c) => h(n === 0 ? "th" : "td", {}, ...inlineMd(c))))));
      root.append(table);
    } else {
      const para: string[] = [];
      for (; i < lines.length && lines[i].trim() && !startsBlock(lines[i]); i++) para.push(lines[i]);
      root.append(h("p", {}, ...inlineMd(para.join(" "))));
    }
  }
  return root;
}

function fileViewer(file: FileContent): HTMLElement {
  const name = file.path.split("/").pop() ?? "";
  const lower = name.toLowerCase();
  const raw = () => h("pre", { class: "code filetext", textContent: file.text });
  if (file.binary) return h("p", { class: "muted", textContent: "İkili dosya; gösterilemiyor." });
  if (lower.endsWith(".md")) return renderMarkdown(file.text);
  if (lower.endsWith(".json")) {
    try {
      return h("pre", { class: "code filetext", textContent: JSON.stringify(JSON.parse(file.text), null, 2) });
    } catch {
      return raw();
    }
  }
  if (lower.endsWith(".jsonl")) {
    const pretty = file.text
      .split("\n")
      .filter((l) => l.trim())
      .map((l) => {
        try {
          return JSON.stringify(JSON.parse(l));
        } catch {
          return l;
        }
      })
      .join("\n");
    return h("pre", { class: "code filetext", textContent: pretty });
  }
  return raw();
}

/// Outward actions prepared by workflows wait here until you send or reject them.
interface ApprovalRow { id: string; kind: string; mode: string; status: string; run_id: string; project: string; repo: string; pr: number; head: string; summary: string; risk_level: string; suggested_action: string; jira_reply_draft?: string | null; snapshot?: string | null; send_at?: string | null; issue?: string | null; text?: string | null; drafts: number; created_at: string; error?: string | null; uncertain?: boolean }
interface ApprovalDetail { approval: ApprovalRow; expected: string | null; blocked_reason: string | null; drafts: { head?: string; drafts: { severity: string; path: string; line: number; text: string; published: boolean }[] } }
async function renderApprovals(): Promise<void> {
  if(activeScreen!=='approvals')return;
  const target=view;
  const list = h("div", { class: "approvals" });
  const msg = h("p", { class: "muted small", role: "status" });
  const refresh = h("button", { type: "button", textContent: "Yenile" });
  const trigger = h("section", { class: "card", hidden: true });
  target.replaceChildren(
    h("div", { class: "bar" }, h("h1", { textContent: "Onaylar" }), h("span", { class: "grow" }), refresh),
    h("p", { class: "muted", textContent: "Manuel kartlar açık onayını bekler. Otomatik kartlar belirtilen süre dolmadan iptal edilebilir; düzenlersen manuel olur. Göndermeden önce tam metni kontrol et." }),
    trigger, msg, list,
  );
  const risk: Record<string, string> = { low: "düşük", medium: "orta", high: "yüksek" };
  const action: Record<string, string> = { comment_only: "yalnız yorum", approve: "onaylanabilir", none: "işlem yok" };
  const statusText: Record<string, string> = { pending: "Bekliyor", sending: "Gönderiliyor", sent: "Gönderildi", rejected: "Reddedildi", failed: "Hata" };
  async function draw(): Promise<void> {
    refresh.disabled = true;
    try {
      const all = await api<{ pending: number; approvals: ApprovalRow[] }>("/approvals");
      msg.textContent = all.pending ? `${all.pending} onay bekliyor.` : "Bekleyen onay yok.";
      const details = await Promise.all(all.approvals.slice(0, 30).map((a) => api<ApprovalDetail>(`/approvals/${encodeURIComponent(a.id)}`).catch(() => ({ approval: a, expected: null, blocked_reason: "Önizleme okunamadı; tekrar yenile.", drafts: { drafts: [] } }) as ApprovalDetail)));
      list.replaceChildren(...details.map(({ approval: a, drafts, expected, blocked_reason }) => {
        const open = a.status === "pending" || a.status === "failed";
        const actionable = open && !!expected && !a.uncertain;
        const send = h("button", { type: "button", class: "primary", textContent: "Gönder", disabled: !actionable });
        const held = a.status === "pending" && !!a.send_at && a.snapshot?.length === 64;
        const legacyHeld = a.status === "pending" && !!a.send_at && a.snapshot?.length !== 64;
        const reject = h("button", { type: "button", textContent: held ? "İptal et" : "Reddet", disabled: !open });
        const out = h("p", { class: "muted small", role: "status" });
        const edit = h("button", { type: "button", textContent: "Düzenle", disabled: !actionable });
        const body = h("div", { class: "approval-body" });
        const showBody = (): void => {
          body.replaceChildren(
            ...(a.kind === "jira_comment" && a.text ? [h("p", { class: "small", textContent: a.text })] : []),
            ...drafts.drafts.map((d) => h("p", { class: d.published ? "muted small" : "small" }, pill(d.severity), ` ${d.path ? `${d.path}:${d.line}` : "PR geneli"} · ${d.text}${d.published ? " (gönderildi)" : ""}`)));
        };
        showBody();
        edit.addEventListener("click", () => {
          if (!actionable || !expected) return;
          const fields: { index: number; area: HTMLTextAreaElement; del: HTMLInputElement }[] = [];
          const jira = h("textarea", { rows: 5, maxLength: 20000, ariaLabel: "Jira yorumu" }) as HTMLTextAreaElement;
          jira.value = a.text ?? "";
          const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
          const cancel = h("button", { type: "button", textContent: "Vazgeç" });
          const rows = a.kind === "jira_comment" ? [jira] : drafts.drafts.flatMap((d, index) => {
            if (d.published) return [];
            const area = h("textarea", { rows: 3, maxLength: 20000, ariaLabel: `Yorum: ${d.path || "PR geneli"}` }) as HTMLTextAreaElement;
            area.value = d.text;
            const del = h("input", { type: "checkbox", ariaLabel: "Bu yorumu sil" }) as HTMLInputElement;
            fields.push({ index, area, del });
            return [h("div", { class: "approval-edit" }, h("p", { class: "muted small", textContent: `${d.severity} · ${d.path ? `${d.path}:${d.line}` : "PR geneli"}` }), area, h("label", { class: "small" }, del, " Sil"))];
          });
          body.replaceChildren(...rows, h("div", { class: "bar" }, save, cancel));
          edit.disabled = send.disabled = reject.disabled = true;
          cancel.addEventListener("click", () => { showBody(); edit.disabled = send.disabled = reject.disabled = false; out.textContent = ""; });
          save.addEventListener("click", async () => {
            save.disabled = true;
            const payload = a.kind === "jira_comment"
              ? { expected, text: jira.value }
              : { expected, drafts: fields.map((f) => f.del.checked ? { index: f.index, delete: true } : { index: f.index, text: f.area.value }) };
            try { await api(`/approvals/${encodeURIComponent(a.id)}/edit`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload) }); await draw(); }
            catch (e) { showError(out, e); save.disabled = false; }
          });
        });
        send.addEventListener("click", async () => {
          if (!actionable || !expected) return;
          const n = drafts.drafts.filter((d) => !d.published).length;
          const what = a.kind === "jira_comment" ? `Jira'da ${a.issue} issue'suna yorum eklenecek.` : `${n} yorum Bitbucket'ta ${a.project}/${a.repo} #${a.pr}, commit ${a.head} üzerine eklenecek.`;
          if (!confirm(`${what} Görünen önizleme onaylansın mı?`)) return;
          send.disabled = reject.disabled = true;
          try { await api(`/approvals/${encodeURIComponent(a.id)}/approve`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ expected, confirmed: true }) }); await draw(); } catch (e) { showError(out, e); send.disabled = !actionable; reject.disabled = !open; }
        });
        reject.addEventListener("click", async () => {
          send.disabled = reject.disabled = true;
          try { await api(`/approvals/${encodeURIComponent(a.id)}/reject`, { method: "POST" }); await draw(); } catch (e) { showError(out, e); send.disabled = !actionable; reject.disabled = !open; }
        });
        return h("section", { class: "card" },
          h("div", { class: "bar" },
            h("strong", { textContent: a.kind === "jira_comment" ? `Jira yorumu · ${a.issue}` : `${a.project}/${a.repo} #${a.pr}` }),
            pill(statusText[a.status] ?? a.status, a.status === "failed" ? "bad" : a.status === "pending" ? "warn" : ""),
            pill(`risk: ${risk[a.risk_level] ?? a.risk_level}`), pill(`öneri: ${action[a.suggested_action] ?? a.suggested_action}`),
            h("span", { class: "grow" }), ...(open ? [edit, send, reject] : [])),
          h("p", { textContent: a.summary }),
          ...(a.kind === "bitbucket_review" ? [h("p", { class:"muted small", title:a.head, textContent:`Commit: ${a.head || "doğrulanamadı"}` })] : []),
          ...(expected ? [h("p", { class:"muted small", title:expected, textContent:`Önizleme: ${expected.slice(0,12)}…` })] : []),
          ...(open && blocked_reason ? [h("p", { class:"warn", textContent:blocked_reason })] : []),
          ...(legacyHeld ? [h("p", { class:"warn", textContent:"Eski otomatik kart; yalnız açıkça onaylanan geçerli önizlemeyle gönderilir." })] : []),
          ...(held ? [h("p", { class: "warn", textContent: `Otomatik gönderilecek: ${new Date(a.send_at!).toLocaleTimeString("tr-TR", { hour: "2-digit", minute: "2-digit" })}. Göndermek istemiyorsan önce İptal et.` })] : []),
          ...(a.error ? [h("p", { class: "error", textContent: a.error })] : []),
          body,
          ...(a.jira_reply_draft ? [h("p", { class: "muted small", textContent: `Jira yanıt taslağı ayrı bir onay olarak kuyrukta: ${a.jira_reply_draft}` })] : []),
          out);
      }));
    } catch (e) { showError(list, e); } finally { refresh.disabled = false; }
  }
  refresh.addEventListener("click", () => void draw());
  await drawTriggers(trigger, draw);
  await draw();
}

/// Start buttons for workflows that have a `manual` trigger (the inputs are a JSON object).
async function drawTriggers(box: HTMLElement, after: () => Promise<void>): Promise<void> {
  try {
    const t = await api<{ runner: boolean; triggers: { workflow: string; trigger: string }[]; errors: string[] }>("/workflow/triggers");
    if (!t.triggers.length && !t.errors.length) return;
    box.hidden = false;
    const result = h("p", { class: "muted small", role: "status" });
    const inputs = h("textarea", { rows: 3, ariaLabel: "Girdiler (JSON)", placeholder: '{"project":"PRJ","repo":"svc","pr":12}' }) as HTMLTextAreaElement;
    inputs.value = "{}";
    box.replaceChildren(
      h("h2", { textContent: "Elle başlat" }),
      ...(t.runner ? [] : [h("p", { class: "warn", textContent: "ted.toml içinde [workflows] runner kapalı; açmadan başlatılamaz." })]),
      ...t.errors.map((e) => h("p", { class: "error small", textContent: e })),
      h("p", { class: "muted small", textContent: "Girdiler ${event.alan} olarak iş akışına geçer. Aynı girdiyle ikinci kez başlatırsan aynı çalışma tekrar kullanılır." }),
      inputs,
      h("div", { class: "bar" }, ...t.triggers.map((x) => {
        const b = h("button", { type: "button", textContent: `${x.workflow} · ${x.trigger}`, disabled: !t.runner });
        b.addEventListener("click", async () => {
          let parsed: unknown;
          try { parsed = JSON.parse(inputs.value || "{}"); } catch { result.textContent = "Girdiler geçerli bir JSON değil."; return; }
          if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) { result.textContent = "Girdiler bir JSON nesnesi olmalı."; return; }
          b.disabled = true;
          try {
            const r = await api<{ runs: { workflow: string; status: string; already_ran: boolean; waiting_on?: string | null }[] }>("/workflow/trigger", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ trigger: x.trigger, workflow: x.workflow, inputs: parsed }) });
            result.textContent = r.runs.map((run) => `${run.workflow}: ${run.already_ran ? "bu girdi için zaten çalışmıştı" : run.status}${run.waiting_on ? ` (${run.waiting_on} bekleniyor)` : ""}`).join(" · ");
            await after();
          } catch (e) { showError(result, e); } finally { b.disabled = false; }
        });
        return b;
      })),
      result,
    );
  } catch (e) { box.hidden = false; showError(box, e); }
}

async function renderFiles(): Promise<void> {
  if(activeScreen!=='files')return;
  const target=view;
  const crumbs = h("nav", { class: "filedesk-crumbs", ariaLabel: "Klasör yolu" });
  const filter = h("input", { type: "search", placeholder: "Bu klasörde filtrele…", ariaLabel: "Dosya adına göre filtrele" });
  const list = h("div", { class: "filedesk-list" });
  const count = h("span", { class: "muted small", role: "status" });
  const current = h("h2", { class: "filedesk-heading" });
  const locationInfo = h("p", { class: "muted small", role: "status" });
  const viewer = h("section", { class: "filedesk-card filedesk-viewer", ariaLabel: "Dosya önizlemesi", tabIndex: -1 });
  const up = h("button", { type: "button", textContent: "↑ Üst klasör" });
  const refresh = h("button", { type: "button", textContent: "Yenile" });
  const open = h("button", { type: "button", textContent: "Klasörü aç", title: "İşletim sisteminin dosya yöneticisinde aç" });
  const desk = h("div", { class: "filedesk" },
    h("section", { class: "filedesk-banner" },
      h("div", {},
        h("p", { class: "filedesk-kicker", textContent: "Hangar çalışma alanı" }),
        h("h1", { textContent: "Dosyalar" }),
        h("p", { class: "muted", textContent: "Hangar’ın oluşturduğu çalışma dosyalarını, inceleme notlarını ve analiz çıktılarını tek yerden aç." }),
      ),
      h("div", { class: "filedesk-actions" }, up, refresh, open),
    ),
    crumbs, locationInfo,
    adjustableSplit("files","filedesk-grid",
      h("section", { class: "filedesk-card", ariaLabel: "Klasör içeriği" },
        h("div", { class: "filedesk-cardhead" }, current, count),
        h("div", { class: "filedesk-search" }, filter),
        list,
      ),
      viewer,0.36,
    ),
  );
  target.replaceChildren(desk);
  let entries: FileEntry[] = [];
  let timer: number | undefined;
  let dirEpoch = 0;
  let fileEpoch = 0;
  const idle = () => viewer.replaceChildren(
    h("div", { class: "filedesk-cardhead" }, h("h2", { class: "filedesk-heading", textContent: "Önizleme" }), pill("Salt okunur")),
    h("div", { class: "filedesk-empty" },
      h("span", { class: "filedesk-icon", ariaHidden: "true", textContent: "▤" }),
      h("strong", { textContent: "İncelemek için bir dosya seç" }),
      h("p", { class: "muted", textContent: "Markdown, JSON ve log dosyaları burada açılır." }),
    ),
  );
  up.addEventListener("click", () => go(filesPath.split("/").slice(0, -1).join("/")));
  refresh.addEventListener("click", () => void loadDir());
  open.addEventListener("click", async () => {
    open.disabled = true;
    try {
      await api("/files/open", { method: "POST", body: JSON.stringify({ path: filesPath }) });
      locationInfo.textContent = "Klasör dosya yöneticisinde açıldı.";
    } catch (err) {
      locationInfo.textContent = err instanceof Error ? err.message : "Klasör açılamadı.";
    } finally {
      open.disabled = false;
    }
  });
  filter.addEventListener("input", paintList);

  function go(path: string): void {
    filesPath = path;
    filesOpen = "";
    filter.value = "";
    locationInfo.textContent = "";
    void loadDir();
  }

  function paintPath(): void {
    const parts = filesPath.split("/").filter(Boolean);
    up.disabled = parts.length === 0;
    current.textContent = parts[parts.length - 1] ?? "Çalışma dizini";
    const items: (Node | string)[] = [h(parts.length ? "button" : "span", { class: parts.length ? "linkish" : "filedesk-current", textContent: "Çalışma dizini" })];
    if (parts.length) (items[0] as HTMLElement).addEventListener("click", () => go(""));
    parts.forEach((part, i) => {
      items.push(h("span", { class: "muted", ariaHidden: "true", textContent: "/" }));
      if (i === parts.length - 1) {
        items.push(h("span", { class: "filedesk-current", ariaCurrent: "page", textContent: part }));
      } else {
        const crumb = h("button", { type: "button", class: "linkish", textContent: part });
        crumb.addEventListener("click", () => go(parts.slice(0, i + 1).join("/")));
        items.push(crumb);
      }
    });
    crumbs.replaceChildren(...items);
  }

  function paintList(): void {
    const term = filter.value.trim().toLocaleLowerCase("tr");
    const shown = entries.filter((e) => e.name.toLocaleLowerCase("tr").includes(term));
    count.textContent = term ? `${shown.length} / ${entries.length} öğe` : `${entries.length} öğe`;
    if (!shown.length) {
      list.replaceChildren(h("p", { class: "muted filedesk-listmessage", textContent: term ? "Aramana uyan öğe yok." : "Bu klasör henüz boş." }));
      return;
    }
    list.replaceChildren(...shown.map((entry) => {
      const path = filesPath ? `${filesPath}/${entry.name}` : entry.name;
      const ext = /\.([a-z0-9]{1,8})$/i.exec(entry.name)?.[1].toUpperCase();
      const row = h("button", { type: "button", class: "filedesk-row", ariaPressed: entry.dir ? null : String(path === filesOpen), title: entry.name },
        h("span", { class: `filedesk-icon${entry.dir ? " folder" : ""}`, ariaHidden: "true", textContent: entry.dir ? "▰" : "▤" }),
        h("span", { class: "filedesk-name" },
          h("strong", { textContent: entry.name }),
          h("span", { class: "muted small", textContent: entry.dir ? "Klasör" : `${ext ?? "Dosya"} · ${fileSize(entry.size)}` }),
        ),
        h("span", { class: "muted small filedesk-date", textContent: fileTime(entry.modified) }),
      );
      row.dataset.filePath = path;
      row.addEventListener("click", () => entry.dir ? go(path) : void loadFile(path, true));
      return row;
    }));
  }

  async function loadFile(path: string, focus = false): Promise<void> {
    window.clearTimeout(timer);
    const request = ++fileEpoch;
    filesOpen = path;
    for (const button of Array.from(list.querySelectorAll<HTMLButtonElement>("button[aria-pressed]"))) {
      button.setAttribute("aria-pressed", String(button.dataset.filePath === path));
    }
    const live = /\.(log|jsonl)$/i.test(path);
    const title = h("h2", { class: "filedesk-heading", textContent: path.split("/").pop() ?? path });
    const meta = h("div", { class: "meta filedesk-filemeta", role: "status" });
    const content = h("div", { class: "filedesk-content" }, h("p", { class: "muted", textContent: "Dosya okunuyor…" }));
    const close = h("button", { type: "button", textContent: "Kapat", ariaLabel: "Önizlemeyi kapat" });
    close.addEventListener("click", () => {
      window.clearTimeout(timer);
      ++fileEpoch;
      filesOpen = "";
      paintList();
      idle();
      Array.from(list.querySelectorAll<HTMLButtonElement>("button")).find((b) => b.dataset.filePath === path)?.focus();
    });
    viewer.replaceChildren(h("div", { class: "filedesk-cardhead" }, title, close), meta, content);
    if (focus && window.matchMedia("(max-width: 780px)").matches) {
      viewer.focus({ preventScroll: true });
      viewer.scrollIntoView({ block: "nearest" });
    }
    const valid = () => document.contains(viewer) && request === fileEpoch;
    const draw = async () => {
      if (!valid()) return;
      try {
        const file = await api<FileContent>(`/files/read?path=${encodeURIComponent(path)}`);
        if (!valid()) return;
        const box = content.querySelector(".filetext");
        const atEnd = !box || box.scrollTop + box.clientHeight >= box.scrollHeight - 20;
        const previousTop = box?.scrollTop ?? 0;
        const previousLeft = box?.scrollLeft ?? 0;
        content.replaceChildren(fileViewer(file));
        meta.replaceChildren(
          h("span", { textContent: fileSize(file.size) }),
          h("span", { textContent: fileTime(file.modified) }),
          ...(file.truncated ? [pill("Son 512 KB", "indeterminate")] : []),
          ...(live ? [pill("Canlı · 3 sn")] : []),
        );
        const fresh = content.querySelector(".filetext");
        if (fresh && live) {
          fresh.scrollTop = atEnd ? fresh.scrollHeight : previousTop;
          fresh.scrollLeft = previousLeft;
        }
      } catch (err) {
        if (valid()) showError(content, err);
      }
      if (live && valid()) timer = window.setTimeout(() => void draw(), 3000);
    };
    await draw();
  }

  async function loadDir(): Promise<void> {
    window.clearTimeout(timer);
    ++fileEpoch;
    const request = ++dirEpoch;
    const path = filesPath;
    const selected = filesOpen;
    entries = [];
    filter.disabled = refresh.disabled = true;
    paintPath();
    idle();
    count.textContent = "";
    list.replaceChildren(h("p", { class: "muted filedesk-listmessage", textContent: "Klasör okunuyor…" }));
    const valid = () => document.contains(desk) && request === dirEpoch;
    try {
      const result = await api<{ entries: FileEntry[] }>(`/files?path=${encodeURIComponent(path)}`);
      if (!valid()) return;
      entries = result.entries;
      if (selected && !entries.some((e) => !e.dir && selected === (path ? `${path}/${e.name}` : e.name))) filesOpen = "";
      paintList();
      if (filesOpen) void loadFile(filesOpen);
    } catch (err) {
      if (valid()) showError(list, err);
    } finally {
      if (valid()) filter.disabled = refresh.disabled = false;
    }
  }

  await loadDir();
}

// ---------- Confluence (Radar; all operations are typed and manual) ----------
type CfRecord = Record<string, unknown>;
function cfObj(v: unknown): CfRecord { return v !== null && typeof v === "object" && !Array.isArray(v) ? v as CfRecord : {}; }
function cfRows(v: unknown): CfRecord[] { return Array.isArray(v) ? v.map(cfObj) : []; }
function cfText(v: unknown): string { return typeof v === "string" || typeof v === "number" || typeof v === "boolean" ? String(v) : ""; }
let cfTab = "tree";
const cfTreeOpen = new Set<string>();
const cfTreeClosedRoots = new Set<string>();
interface CfTreeNode { id: string; title: string; space: string; version: string; dirty: boolean | null; remoteAhead: boolean; missing: boolean; children: CfTreeNode[]; }
// Build the page tree from status rows (parent chain = ancestors). Ancestors that
// are not in the mirror but sit between mirrored pages become "missing" nodes.
function cfBuildTree(rows: CfRecord[]): CfTreeNode[] {
  const byId = new Map<string, CfTreeNode>();
  for (const r of rows) {
    const id = cfText(r.id);
    byId.set(id, { id, title: cfText(r.title) || id, space: cfText(r.space), version: cfText(r.version), dirty: typeof r.dirty === "boolean" ? r.dirty : null, remoteAhead: r.remote_ahead === true, missing: false, children: [] });
  }
  const roots: CfTreeNode[] = [];
  const attached = new Set<string>();
  const attach = (child: CfTreeNode, parent: CfTreeNode | null): void => {
    if (attached.has(child.id)) return;
    // Inconsistent ancestry must not create a cyclic DOM tree.
    if (parent) {
      const stack = [child];
      while (stack.length) {
        const candidate = stack.pop()!;
        if (candidate === parent) { parent = null; break; }
        stack.push(...candidate.children);
      }
    }
    attached.add(child.id);
    (parent ? parent.children : roots).push(child);
  };
  for (const r of rows) {
    const node = byId.get(cfText(r.id))!;
    const anc = cfRows(r.ancestors).map(a => ({ id: cfText(a.id), title: cfText(a.title) }));
    let k = -1;
    for (let i = anc.length - 1; i >= 0; i--) if (byId.has(anc[i]!.id) && !byId.get(anc[i]!.id)!.missing) { k = i; break; }
    if (k < 0) { attach(node, null); continue; }
    let parent = byId.get(anc[k]!.id)!;
    for (let i = k + 1; i < anc.length; i++) {
      let gap = byId.get(anc[i]!.id);
      if (!gap) { gap = { id: anc[i]!.id, title: anc[i]!.title || anc[i]!.id, space: parent.space, version: "", dirty: false, remoteAhead: false, missing: true, children: [] }; byId.set(gap.id, gap); }
      attach(gap, parent); parent = gap;
    }
    attach(node, parent);
  }
  const sort = (list: CfTreeNode[]): void => { list.sort((a, b) => a.title.localeCompare(b.title, "tr")); list.forEach(n => sort(n.children)); };
  sort(roots);
  return roots;
}

// Render Confluence storage XHTML as a readable page. The content is untrusted:
// it is parsed inertly and rebuilt from an allowlist (no attributes except
// http(s) hrefs, no scripts, styles, classes, images or macros).
const CF_BLOCKS = new Set(["p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "blockquote", "pre", "code", "table", "thead", "tbody", "tr", "th", "td", "strong", "b", "em", "i", "u", "s", "del", "sub", "sup", "br", "hr", "span", "a"]);
function cfRenderStorage(storage: string): HTMLElement {
  const doc = new DOMParser().parseFromString("<root>" + storage.replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, (_m, t: string) => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")) + "</root>", "application/xml");
  const out = h("div", { class: "cf-rendered" });
  if (doc.querySelector("parsererror") || !doc.documentElement) { out.append(h("p", { class: "muted", textContent: "Sayfa görüntülenemedi; Markdown veya ham sekmesine bakın." })); return out; }
  const walk = (src: Node, dst: Node): void => {
    src.childNodes.forEach(n => {
      if (n.nodeType === Node.TEXT_NODE) { dst.appendChild(document.createTextNode(n.textContent ?? "")); return; }
      if (!(n instanceof Element)) return;
      const tag = n.localName.toLowerCase(), qname = n.tagName.toLowerCase();
      if (qname === "ac:link") {
        const page = n.getElementsByTagName("ri:page")[0], att = n.getElementsByTagName("ri:attachment")[0];
        const body = n.getElementsByTagName("ac:plain-text-link-body")[0]?.textContent || n.getElementsByTagName("ac:link-body")[0]?.textContent || "";
        const target = page?.getAttribute("ri:content-title") || att?.getAttribute("ri:filename") || "";
        dst.appendChild(h("span", { class: "cf-ilink", title: "Confluence bağlantısı", textContent: (body || target || "bağlantı") }));
        return;
      }
      if (qname === "ac:structured-macro") {
        const name = n.getAttribute("ac:name") || "makro";
        const rich = n.getElementsByTagName("ac:rich-text-body")[0];
        const box = h("div", { class: "cf-macro" }, h("b", { textContent: name }));
        if (rich) walk(rich, box); else { const plain = n.getElementsByTagName("ac:plain-text-body")[0]; if (plain?.textContent) box.append(h("pre", { class: "code", textContent: plain.textContent })); }
        dst.appendChild(box); return;
      }
      if (!CF_BLOCKS.has(tag) || qname.includes(":")) { walk(n, dst); return; }
      const el = document.createElement(tag);
      if (tag === "a") {
        const href = n.getAttribute("href") || "";
        if (/^https?:\/\//i.test(href)) { el.setAttribute("href", href); el.setAttribute("rel", "noopener noreferrer"); }
      }
      walk(n, el); dst.appendChild(el);
    });
  };
  walk(doc.documentElement, out);
  return out;
}

// Local Markdown is untrusted. A deliberately small text-only reader keeps
// headings and fenced blocks legible without evaluating HTML/links/macros.
// Bound the number of DOM nodes; the actual Markdown tab remains available.
function cfRenderLocalMarkdown(markdown: string): HTMLElement {
  const out = h("div", { class: "cf-local-document" });
  const prefix = markdown.slice(0, 128 * 1024);
  const lines = prefix.split(/\r?\n/);
  let fenced = false, code: string[] = [], paragraph: string[] = [];
  const flush = (): void => {
    if (paragraph.length) out.append(h("p", { textContent: paragraph.join("\n") }));
    paragraph = [];
  };
  const codeFlush = (): void => { out.append(h("pre", { textContent: code.join("\n") })); code = []; };
  for (const line of lines.slice(0, 1000)) {
    if (/^\s*```/.test(line)) {
      flush();
      if (fenced) codeFlush();
      fenced = !fenced;
      continue;
    }
    if (fenced) { code.push(line); continue; }
    const heading = /^(#{1,6})\s+(.+)$/.exec(line);
    if (heading) {
      flush();
      const title = document.createElement("h" + heading[1]!.length);
      title.textContent = heading[2]!;
      out.append(title);
    } else if (!line.trim()) flush();
    else paragraph.push(line);
  }
  flush(); if (fenced) codeFlush();
  if (prefix.length < markdown.length || lines.length > 1000) out.append(h("p", { class: "muted small", textContent: "Okuma görünümü sınırlı; kalan metin Markdown sekmesinde." }));
  return out;
}
async function renderConfluence(): Promise<void> {
  if(activeScreen!=='confluence')return;
  const target=view;
  const area = h("div", { class: "cf-desk" });
  const tabs = subTabs([["tree", "Yerel belgeler"], ["search", "Uzak arama"], ["mirror", "Ayna / güncelleme"], ["graph", "Gelişmiş Graf & Wiki"]], cfTab || "tree", id => { cfTab = id; void renderConfluence(); });
  target.replaceChildren(h("section", { class: "cf-head" }, h("div", {}, h("h2", { textContent: "Confluence" }), h("p", { class: "muted", textContent: "Dokümanları bul, Markdown aynanı yönet, Jira ve sayfa bağlantılarını keşfet." })), pill("Yerel öncelikli", "indeterminate")), tabs, area);
  let busy = false;
  let latest = 0;
  let config = { mirror_configured: false, mirror_dir: "", allow_push: false, allow_local_agent_reads: false };
  const info = h("p", { class: "muted", textContent: "Ayna ayarları denetleniyor…" });
  const controls = h("div", { class: "cf-controls" });
  const results = h("section", { class: "cf-results", ariaLabel: "Sonuçlar", ariaLive: "polite" }, h("p", { class: "muted", textContent: "Bir işlem seçin. Arka planda Confluence sorgusu yapılmaz." }));
  const detail = h("section", { class: "cf-detail", ariaLabel: "Sayfa ayrıntısı" }, h("p", { class: "muted", textContent: "Bir sayfayı seçerek içeriğini okuyun." }));
  const context = h("aside", { class: "cf-context", ariaLabel: "Belge bağlamı" }, h("p", { class: "muted", textContent: "Bağlantıları görmek için belge seçin." }));
  if (cfTab === "tree") {
    area.classList.add("cf-workspace");
    area.append(info, controls, h("div", { class: "cf-local-layout" }, results, detail, context));
  } else area.append(info, controls, adjustableSplit("confluence","cf-split",results,detail,0.40));
  function input(placeholder: string, value = "", type = "text"): HTMLInputElement {
    return h("input", { type, placeholder, value, ariaLabel: placeholder, class: "cf-input" });
  }
  function button(label: string, handler: () => void, primary = false): HTMLButtonElement {
    const b = h("button", { type: "button", textContent: label, class: primary ? "primary" : "" });
    b.addEventListener("click", handler); return b;
  }
  function row(...nodes: Node[]): HTMLElement { return h("div", { class: "bar cf-bar" }, ...nodes); }
  function heading(title: string, subtitle?: string): HTMLElement {
    return h("div", { class: "cf-result-head" }, h("h3", { textContent: title }), subtitle ? h("span", { class: "muted small", textContent: subtitle }) : null);
  }
  function kpis(pairs: [string, unknown][]): HTMLElement {
    return h("div", { class: "kpis" }, ...pairs.map(([label, value]) => h("div", { class: "kpi" }, h("b", { textContent: cfText(value) || "—" }), h("span", { textContent: label }))));
  }
  function items(list: CfRecord[], render: (r: CfRecord) => HTMLElement, empty = "Sonuç yok."): HTMLElement {
    return h("div", { class: "cf-list" }, ...(list.length ? list.map(render) : [h("p", { class: "muted", textContent: empty })]));
  }
  function raw(res: CfRecord): HTMLElement {
    return h("details", { class: "cf-raw" }, h("summary", { textContent: "Radar JSON ayrıntısı" }), h("pre", { class: "code", textContent: JSON.stringify(res, null, 2) }));
  }
  function card(title: string, line: string, ...extra: Child_[]): HTMLElement {
    return h("div", { class: "cf-row" }, h("div", { class: "cf-row-main" }, h("strong", { textContent: title || "—" }), h("div", { class: "muted small", textContent: line })), ...extra);
  }
  function openPage(id: string): void {
    void run({ action: "read", id }, detail, data => {
      const storage = cfText(cfObj(cfObj(data.body).storage).value);
      const markdown = cfText(data.body_markdown) || "(İçerik boş)";
      const page = h("div", { class: "cf-page" }, storage ? cfRenderStorage(storage) : h("p", { class: "muted", textContent: "(İçerik boş)" }));
      const aiView = h("div", {}, h("p", { class: "muted small", textContent: "Yapay zekaya verilen temiz bağlam: sayfanın Markdown hali." }), h("pre", { class: "cf-document", textContent: markdown }));
      const rawView = h("pre", { class: "code", textContent: storage || "(Ham içerik yok)" });
      const views: [string, string, HTMLElement][] = [["page", "Sayfa", page], ["ai", "AI bağlamı (Markdown)", aiView], ["raw", "Ham storage", rawView]];
      const body = h("div", { class: "cf-view" });
      const bar = h("div", { class: "bar cf-bar", role: "tablist" });
      const show = (id: string): void => {
        views.forEach(([key, , el]) => { el.hidden = key !== id; });
        Array.from(bar.children).forEach((b, i) => b.setAttribute("aria-selected", String(views[i]![0] === id)));
      };
      views.forEach(([key, label, el]) => { const b = button(label, () => show(key)); b.setAttribute("role", "tab"); bar.append(b); body.append(el); });
      show("page");
      detail.replaceChildren(heading(cfText(data.title) || "Sayfa", "ID " + id + " · " + cfText(cfObj(data.space).key) + " · v" + cfText(cfObj(data.version).number)), bar, body);
    });
  }
  function pageButton(id: string): HTMLButtonElement | null { return /^\d+$/.test(id) ? button("Oku", () => openPage(id)) : null; }
  function dirtyBadge(v: unknown): HTMLElement {
    return v === true ? pill("Yerel değişiklik", "indeterminate") : v === false ? pill("Temiz", "done") : pill("Durum belirsiz", "failed");
  }
  function evidence(data: CfRecord): HTMLElement {
    const partial = data.complete === false;
    const what = cfText(data.issue_count);
    return h("p", { class: partial ? "warn small" : "muted small", textContent:
      partial ? "Kısmi yerel sonuç" + (what && what !== "0" ? " · " + what + " okuma sorunu" : " · çıktı/sınır") + ". Eksik kayıtlar temiz veya güncel sayılmaz."
              : "Yerel ayna · Uzak sürüm doğrulanmadı" });
  }
  function localPageButton(id: string, navigate: (id: string) => void = openLocalPage): HTMLButtonElement | null {
    return /^\d{1,30}$/.test(id) ? button("Yerelde oku", () => navigate(id)) : null;
  }
  function localSearch(term: string, navigate: (id: string) => void = openLocalPage, restore?: () => void): void {
    if (!term) { showError(results, "Arama terimi girin."); return; }
    void run({ action: "find", term, limit: 100 }, results, data => {
      const hits = cfRows(data.hits);
      results.replaceChildren(heading("Yerel eşleşmeler", hits.length + " kayıt"), evidence(data), ...(restore ? [button("Ağaca dön", restore)] : []),
        items(hits, r => card(cfText(r.title), "ID " + cfText(r.id) + " · Satır " + cfText(r.line),
          h("pre", { class: "cf-snippet", textContent: cfText(r.text) + (r.text_truncated === true ? " … [kesildi]" : "") }), localPageButton(cfText(r.id), navigate))));
    });
  }
  // A selected page is the anchor for all contextual reads. Text-derived
  // references are observations of the local Markdown, not verified remote links.
  let contextSelection = "";
  let localCatalog = new Map<string, CfRecord>();
  function renderContext(id: string, data: CfRecord, navigate: (id: string) => void): void {
    if (cfTab !== "tree" || contextSelection !== id || !context.isConnected) return;
    const markdown = cfText(data.markdown).slice(0, 128 * 1024);
    const known = new Set<string>();
    const localRefs: HTMLElement[] = [];
    const addLocal = (key: string, label: string): void => {
      if (!/^\d{1,30}$/.test(key) || key === id || known.has(key) || known.size >= 60) return;
      known.add(key);
      const r = localCatalog.get(key);
      localRefs.push(r ? button(cfText(r.title) || label || key, () => navigate(key)) :
        h("span", { class: "muted small", textContent: (label || "Sayfa " + key) + " · yerel listede doğrulanmadı" }));
    };
    for (const item of [...cfRows(data.ancestors), ...cfRows(data.children)].slice(0, 60)) addLocal(cfText(item.id), cfText(item.title));
    for (const match of markdown.matchAll(/(?:pageId=|\/pages\/)([0-9]{1,30})(?![0-9])/g)) addLocal(match[1]!, "");
    const jira = [...new Set(markdown.match(/\b[A-Z][A-Z0-9_]{1,19}-[1-9][0-9]{0,14}\b/g) ?? [])].slice(0, 40);
    const graph = h("div", { class: "cf-context-group" });
    const wiki = h("div", { class: "cf-context-group" });
    const graphOut = h("div", { class: "cf-context-links" });
    const wikiOut = h("div", { class: "cf-context-links" });
    graph.append(h("h4", { textContent: "Graf · bağlı sayfalar" }), h("p", { class: "muted small", textContent: "Mevcut yerel grafı oku; oluşturmaz veya ağ kullanmaz. Güncelliği doğrulanmadı." }),
      button("Yerel grafı incele", () => void run({ action: "graph_neighbors", id, depth: 1 }, graphOut, g => {
        if (contextSelection !== id || !graphOut.isConnected) return;
        const nodes = cfRows(g.nodes), edges = cfRows(g.edges), start = cfText(g.start);
        if (start !== "page:" + id) { showError(graphOut, "Graf seçili sayfaya ait değil."); return; }
        const pages = nodes.filter(n => cfText(n.type) === "page" && cfText(n.id) !== start && /^page:\d{1,30}$/.test(cfText(n.id)));
        const js = nodes.filter(n => cfText(n.type) === "jira");
        graphOut.replaceChildren(h("p", { class: "muted small", textContent: "Kayıtlı graf · ilişkiler güncel olmayabilir" }),
          ...(pages.length ? pages.slice(0, 40).map(n => {
            const key = cfText(n.id).slice(5), title = cfText(n.title) || key;
            const links = edges.filter(e => [cfText(e.from), cfText(e.to)].includes(cfText(n.id))).slice(0, 3).map(e => cfText(e.type));
            return h("div", {}, localCatalog.has(key) ? button(cfText(localCatalog.get(key)?.title) || title, () => navigate(key)) : h("span", { textContent: title + " · yerelde doğrulanmadı" }), h("small", { class: "muted", textContent: links.join(" · ") }));
          }) : [h("p", { class: "muted", textContent: "Kayıtlı komşu sayfa yok." })]),
          ...js.slice(0, 40).map(n => h("span", { class: "cf-context-ref", textContent: cfText(n.key) || cfText(n.id) })),
          ...(pages.length > 40 || js.length > 40 ? [h("p", { class: "muted small", textContent: "İlk 40 kayıt gösteriliyor." })] : []));
      })), graphOut);
    wiki.append(h("h4", { textContent: "Wiki · kaynak uyarıları" }), h("p", { class: "muted small", textContent: "Notların kaynak sürümlerindeki uyarıları gösterir; sağlıklı notların tam listesi değildir." }),
      button("Wiki kaynaklarını incele", () => void run({ action: "wiki_lint" }, wikiOut, w => {
        if (contextSelection !== id || !wikiOut.isConnected) return;
        const issues = cfRows(w.issues).filter(r => cfText(r.page_id) === id);
        wikiOut.replaceChildren(...(issues.length ? issues.slice(0, 40).map(r => h("div", { class: "cf-context-note" }, h("strong", { textContent: cfText(r.note) }), h("p", { class: "muted small", textContent: cfText(r.message) }))) :
          [h("p", { class: "muted", textContent: "Bu sayfaya ait kaynak uyarısı bulunmadı; ilgili sağlıklı notlar bilinmiyor." })]),
          ...(issues.length > 40 ? [h("p", { class: "muted small", textContent: "İlk 40 uyarı gösteriliyor." })] : []));
      })), wikiOut);
    context.replaceChildren(h("h3", { textContent: "Belge bağlamı" }), h("p", { class: "muted small", textContent: cfText(data.title) + " · ID " + id }),
      h("div", { class: "cf-context-group" }, h("h4", { textContent: "Yerel bağlantılar" }), h("div", { class: "cf-context-links" }, ...(localRefs.length ? localRefs : [h("p", { class: "muted small", textContent: "Görünür bağlantı yok." })]))),
      h("div", { class: "cf-context-group" }, h("h4", { textContent: "Jira referansları" }), h("div", { class: "cf-context-links" }, ...(jira.length ? jira.map(key => h("span", { class: "cf-context-ref", textContent: key })) : [h("p", { class: "muted small", textContent: "Metinde Jira anahtarı bulunmadı." })])), h("p", { class: "muted small", textContent: "Yerel metinden · Jira durumu sorgulanmadı." })), graph, wiki);
  }
  function openLocalPage(id: string, navigate?: (id: string) => void, onRefresh?: () => void): void {
    const select = navigate ?? ((next: string) => openLocalPage(next));
    contextSelection = id;
    if (cfTab === "tree") context.replaceChildren(h("p", { class: "muted", textContent: "Belge bağlamı okunuyor…" }));
    void run({ action: "show", id }, detail, data => {
      if (cfText(data.id) !== id) { showError(detail, "Sayfa kimliği eşleşmedi."); context.replaceChildren(h("p", { class: "warn", textContent: "Bağlam doğrulanamadı." })); return; }
      renderContext(id, data, select);
      const crumbs = cfRows(data.ancestors).map(a => cfText(a.title)).filter(Boolean);
      const kids = cfRows(data.children);
      const dirty = data.dirty !== false;
      const markdown = cfText(data.markdown) || "(Boş sayfa)";
      const head = h("div", { class: "cf-treehead" }, heading(cfText(data.title) || "Yerel sayfa", "ID " + id + " · " + cfText(data.space) + " · v" + cfText(data.version)),
        h("p", { class: "muted small", textContent: crumbs.length ? crumbs.join(" › ") : "Kök sayfa" }),
        row(dirtyBadge(data.dirty), cfText(data.pulled_at) ? h("span", { class: "muted small", textContent: "Çekildi: " + new Date(Number(data.pulled_at) * 1000).toLocaleString("tr-TR") }) : h("span")), evidence(data));
      const view = h("div", { class: "cf-view" });
      const showDocument = (): void => { view.replaceChildren(cfRenderLocalMarkdown(markdown)); };
      const showMarkdown = (): void => { view.replaceChildren(h("pre", { class: "cf-document", textContent: markdown })); };
      const showDiff = (): void => void run({ action: "diff", id }, view, d => {
        const lines = cfRows(d.lines);
        view.replaceChildren(heading(d.too_large === true || d.complete === false ? "Yerel fark (kısmi / doğrulanamadı)" : d.changed === true ? "Yerel fark" : "Fark yok", "+" + cfText(d.added) + " −" + cfText(d.removed)), evidence(d),
          d.too_large === true ? h("p", { class: "muted", textContent: "Sayfa fark göstermek için çok büyük; fark hesaplanmadı." }) : h("pre", { class: "cf-diff" }, ...lines.map(l => h("div", { class: "cf-d" + (l.op === "+" ? " add" : l.op === "-" ? " del" : ""), textContent: (l.op === "=" ? "  " : cfText(l.op) + " ") + cfText(l.text) }))));
      });
      let lastExcerptRevision = "";
      const excerpt = (start: number, count = 40, cursor?: { revision: string; count: number; starts: number[] }): void => void run({ action: "local_page", page_id: id, start_line: start, line_count: count }, view, d => {
        if (cfText(d.page_id) !== id || Number(d.start_line) !== start) { showError(view, "Alıntı sayfası veya başlangıç satırı eşleşmedi."); return; }
        const lines = cfRows(d.lines);
        const version = cfText(d.version), hash = cfText(d.content_sha256);
        if (!/^\d+$/.test(version) || !/^[0-9a-f]{64}$/i.test(hash)) { showError(view, "Alıntı kaynak sürümü doğrulanamadı."); return; }
        const revision = version + ":" + hash.toLowerCase();
        const changed = !!lastExcerptRevision && lastExcerptRevision !== revision;
        const history = cursor?.revision === revision && cursor.count === count ? cursor.starts : [];
        lastExcerptRevision = revision;
        const citation = "Yerel ayna · sayfa " + cfText(d.page_id) + " · v" + cfText(d.version) + " · SHA256 " + cfText(d.content_sha256);
        const text = citation + "\n" + lines.map(l => cfText(l.line) + ": " + cfText(l.excerpt) + (l.excerpt_truncated === true ? " … [kesildi]" : "")).join("\n");
        const next = Number(d.next_line);
        const area = h("textarea", { class: "cf-excerpt", readOnly: true, value: text, ariaLabel: "Sınırlı ajan alıntısı" });
        const message = h("span", { class: "muted small" });
        const copy = button("Alıntıyı kopyala", () => { void (async () => { try { await navigator.clipboard.writeText(text); message.textContent = "Kopyalandı. Ajanınıza kendiniz yapıştırın."; } catch { area.focus(); area.select(); message.textContent = "Metin seçildi. Ctrl+C ile kopyalayın."; } })(); });
        const total = Number(d.total_lines);
        if (!Number.isSafeInteger(total) || total < 0) { showError(view, "Alıntı satır sınırı doğrulanamadı."); return; }
        const startInput = input("Başlangıç satırı", String(start), "number");
        startInput.min = "1"; startInput.max = String(Math.min(1_000_000, Math.max(1, total))); startInput.step = "1";
        const countInput = input("Satır sayısı (1–100)", String(count), "number");
        countInput.min = "1"; countInput.max = "100"; countInput.step = "1";
        const rangeMessage = h("span", { class: "warn small", role: "status" });
        const jump = (): void => {
          const first = startInput.valueAsNumber, size = countInput.valueAsNumber;
          if (!Number.isInteger(first) || first < 1 || first > Number(startInput.max) || !Number.isInteger(size) || size < 1 || size > 100) {
            rangeMessage.textContent = "Geçerli başlangıç satırı ve 1–100 arası satır sayısı girin."; return;
          }
          excerpt(first, size);
        };
        const labelRange = row(h("label", {}, "Başlangıç ", startInput), h("label", {}, "Satır sayısı ", countInput), button("Aralığı oku", jump), rangeMessage);
        const previous = history[history.length - 1] ?? Math.max(1, start - count);
        const pageRange = row(copy, message,
          ...(start > 1 ? [button(history.length ? "Önceki okunan aralık" : "Önceki aralık (yaklaşık)", () => excerpt(previous, count, { revision, count, starts: history.slice(0, -1) }))] : []),
          ...(Number.isInteger(next) && next === start + lines.length && next > start && next <= Math.min(1_000_000, total) ?
            [button("Sonraki " + count + " satır", () => excerpt(next, count, { revision, count, starts: [...history, start].slice(-256) }))] : []));
        view.replaceChildren(heading("Sınırlı yerel ajan alıntısı", "Satır " + start + " · " + cfText(d.total_lines) + " toplam"), evidence(d), dirtyBadge(d.dirty),
          ...(changed ? [h("p", { class: "warn small", textContent: "Yerel sayfa sürümü veya içeriği değişti; önceki aralık geçmişi sıfırlandı. Eski alıntılarla birleştirmeyin." })] : []),
          labelRange, area, pageRange);
      });
      const refreshLocal = (children: boolean): void => {
        if (!confirm(children ? "Alt sayfalar dahil (en çok 3 derinlik) ağdan çekilecek; yerel değişiklikler korunur. Devam?" : (dirty ? "Yerel değişiklik korunur; sayfa atlanabilir. Devam?" : "Bu sayfa ağdan güncellenecek. Devam?"))) return;
        void run({ action: "pull", id, depth: children ? 3 : 0, children }, view, d => {
          view.replaceChildren(heading("Güncelleme raporu"), kpis([["Çekildi", cfRows(d.pulled).length], ["Korundu", cfRows(d.skipped).length], ["Hata", cfRows(d.failed).length]]), raw(d));
          if (onRefresh) setTimeout(onRefresh, 0);
        });
      };
      const actions = row(button("Sayfa", showDocument), button("Markdown", showMarkdown), button("Fark", showDiff),
        ...(config.allow_local_agent_reads ? [button("AI alıntısı (yerel)", () => excerpt(1))] : []),
        ...(cfTab === "tree" ? [] : [button("Push önizleme", () => pushPreview(id, view)), button("Bu sayfayı güncelle", () => refreshLocal(false)), button("Alt sayfalarla güncelle", () => refreshLocal(true))]));
      const childBar = kids.length ? h("div", { class: "cf-children" }, h("div", { class: "muted small", textContent: "Alt sayfalar (" + kids.length + ")" }), row(...kids.map(k => button(cfText(k.title), () => select(cfText(k.id)))))) : null;
      showDocument();
      detail.replaceChildren(head, actions, ...(childBar ? [childBar] : []), view);
    });
  }
  async function run(body: CfRecord, target: HTMLElement, draw: (data: CfRecord) => void): Promise<void> {
    if (busy || !document.contains(area)) return;
    busy = true; const request = ++latest;
    const active = () => document.contains(area) && latest === request;
    // Keep the request scope stable (including the search text and selectors),
    // and restore pre-existing disabled controls rather than enabling everything.
    const fields = Array.from(area.querySelectorAll<HTMLButtonElement | HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>("button,input,select,textarea"))
      .map(el => ({ el, disabled: el.disabled }));
    fields.forEach(({ el }) => el.disabled = true);
    target.replaceChildren(h("p", { class: "muted", role: "status", textContent: "Radar çalışıyor…" }));
    try {
      const data = await api<CfRecord>("/confluence", { method: "POST", body: JSON.stringify(body) });
      if (active()) { draw(data); target.append(h("p", { class: "muted small", textContent: "Son işlem: " + new Date().toLocaleTimeString("tr-TR") })); }
    } catch (err) {
      if (active()) {
        showError(target, err);
        if (body.action === "show" && cfTab === "tree") context.replaceChildren(h("p", { class: "warn", textContent: "Yerel belge okunamadı; bağlam gösterilemiyor." }));
      }
    }
    finally { busy = false; if (active()) fields.forEach(({ el, disabled }) => el.disabled = disabled); }
  }
  function listResult(title: string, list: CfRecord[], render: (r: CfRecord) => HTMLElement, data: CfRecord): void {
    results.replaceChildren(heading(title, list.length + " kayıt"), items(list, render), raw(data));
  }
  function search(query: string, limit = 50): void {
    void run({ action: "search", cql: query, limit }, results, data => listResult("Arama sonuçları", cfRows(data.results), r => {
      const id = cfText(r.id);
      return card(cfText(r.title), "ID " + id + " · " + cfText(cfObj(r.space).key) + " · v" + cfText(cfObj(r.version).number), pageButton(id));
    }, data));
  }
  function pushPreview(id0: string, target: HTMLElement): void {
    void run({ action: "push_preview", id: id0 }, target, data => {
      const id = cfText(data.id), fingerprint = cfText(data.preview_sha256);
      target.replaceChildren(heading("Gönderim önizlemesi", cfText(data.status)), h("p", { textContent: cfText(data.title) || cfText(data.message) }), kpis([["Temel sürüm", data.base_version], ["Blok", data.blocks], ["Korunan ham blok", data.raw_kept]]), h("pre", { class: "cf-document", textContent: cfText(data.preview_markdown) || cfText(data.message) }), h("details", { class: "cf-raw" }, h("summary", { textContent: "Gönderilecek XHTML (metin)" }), h("pre", { class: "code", textContent: cfText(data.preview_storage) })), raw(data));
      if (data.status === "dry-run" && /^[0-9a-f]{64}$/.test(fingerprint)) {
        if (config.allow_push) target.append(button("Onayla ve Confluence'a gönder", () => { if (confirm("ID " + id + " sayfasına bu önizlemenin içeriği gönderilsin mi? Yereldeki page.md'yi incelemiş olmalısınız. Değişmiş içerik/sürüm reddedilir.")) void run({ action: "push", id, preview_sha256: fingerprint, confirmed: true }, target, d => target.replaceChildren(heading("Gönderildi", "Yeni sürüm " + cfText(d.new_version)), raw(d))); }, true));
        else target.append(h("p", { class: "muted", textContent: "Gerçek gönderim kapalı: [confluence].allow_push = true yapıp Hangar'ı yeniden başlatın. Önizleme hiçbir şeyi göndermez." }));
      }
    });
  }
  config = await api<typeof config>("/confluence/config").catch(() => config);
  if (!document.contains(area)) return;
  info.textContent = config.mirror_configured ? "Ayna: " + config.mirror_dir + " · " + (config.allow_push ? "Onaylı gönderim açık" : "Uzak yazma kapalı") : "Ayna yolu yok. Ayarlar → Kılavuz → Confluence: mirror_dir veya RADAR_MIRROR_DIR. Doküman arama bağımsız çalışır.";
  if (cfTab === "search") {
    const term = input("Doküman adı / kelime");
    const cql = input("Gelişmiş CQL", 'type = page AND text ~ "payment"');
    const pageId = input("Sayfa ID");
    const space = input("Space anahtarı");
    const doSearch = () => { const value = term.value.trim(); if (value) search('type = page AND text ~ "' + value.replace(/\\/g, "\\\\").replace(/"/g, '\\"') + '"'); };
    term.addEventListener("keydown", e => { if (e.key === "Enter") doSearch(); });
    controls.append(row(term, button("Ara", doSearch, true), pageId, button("Sayfa oku", () => openPage(pageId.value.trim()))),
      row(cql, button("CQL çalıştır", () => search(cql.value.trim()))),
      row(space, button("Space sayfaları", () => { const key = space.value.trim(); if (/^[A-Za-z0-9~_-]+$/.test(key)) search('type = page AND space = "' + key + '"'); else showError(results, "Geçerli space anahtarı girin."); }),
        button("Space ayrıntısı", () => void run({ action: "space", key: space.value.trim() }, detail, data => detail.replaceChildren(heading(cfText(data.name) || cfText(data.key), cfText(data.type)), raw(data)))),
        button("Space listesi", () => void run({ action: "spaces", limit: 100 }, results, data => listResult("Space listesi", cfRows(data.results), r => card(cfText(r.name), cfText(r.key), button("Sayfalar", () => { const key = cfText(r.key); if (/^[A-Za-z0-9~_-]+$/.test(key)) search('type = page AND space = "' + key + '"'); })), data)))));
  } else if (cfTab === "tree") {
    const filter = input("Belge adı, ID veya içerik");
    filter.type = "search";
    const space = h("select", { ariaLabel: "Yerel space" });
    const rootFilter = h("select", { ariaLabel: "Yerel kök proje" });
    let rows: CfRecord[] = [], localStatus: CfRecord = {};
    let selected = "", mode: "tree" | "list" = "tree", maxVisible = 200;
    let roots: CfTreeNode[] = [], showingHits = false;
    const treeBox = h("div", { class: "cf-tree", role: "tree", ariaLabel: "Confluence sayfa ağacı" });
    const count = h("p", { class: "muted small", textContent: "Yerel liste okunuyor…" });
    const option = (value: string, label: string): HTMLOptionElement => h("option", { value, textContent: label });
    const rootOf = (r: CfRecord): string => cfText(r.path).replace(/\\/g, "/").split("/")[0] || "";
    function fillFilters(): void {
      const oldSpace = space.value, oldRoot = rootFilter.value;
      const spaces = [...new Set(rows.map(r => cfText(r.space)).filter(Boolean))].sort();
      space.replaceChildren(option("", "Tüm space'ler"), ...spaces.map(x => option(x, x)));
      space.value = spaces.includes(oldSpace) ? oldSpace : "";
      const effectiveSpace = space.value;
      const projects = [...new Set(rows.filter(r => !effectiveSpace || cfText(r.space) === effectiveSpace).map(rootOf).filter(Boolean))].sort();
      rootFilter.replaceChildren(option("", "Tüm kökler"), ...projects.map(x => option(x, x)));
      if (projects.includes(oldRoot)) rootFilter.value = oldRoot;
    }
    const inScope = (r: CfRecord): boolean => (!space.value || cfText(r.space) === space.value) && (!rootFilter.value || rootOf(r) === rootFilter.value);
    const matchesFilter = (id: string, title: string, q: string): boolean =>
      !q || title.toLocaleLowerCase("tr").includes(q) || (/^\d+$/.test(q) && id === q);
    function draw(): void {
      if (showingHits) return;
      const scoped = rows.filter(inScope);
      roots = cfBuildTree(scoped);
      const q = filter.value.trim().toLocaleLowerCase("tr");
      const shown = (n: CfTreeNode): boolean => matchesFilter(n.id, n.title, q) || n.children.some(shown);
      let visible = 0, limited = false;
      const nodeEl = (n: CfTreeNode, depth: number): HTMLElement | null => {
        if (visible >= maxVisible || depth > 64) { limited = true; return null; }
        visible++;
        const kids = n.children.filter(shown);
        const open = !!q || (depth === 0 ? !cfTreeClosedRoots.has(n.id) : cfTreeOpen.has(n.id));
        const toggle = h("button", { type: "button", class: "cf-toggle", ariaLabel: kids.length ? (open ? "Daralt" : "Genişlet") : "Alt sayfa yok", textContent: kids.length ? (open ? "▾" : "▸") : "·", disabled: !kids.length });
        toggle.addEventListener("click", () => {
          if (depth === 0) { if (cfTreeClosedRoots.has(n.id)) cfTreeClosedRoots.delete(n.id); else cfTreeClosedRoots.add(n.id); }
          else if (cfTreeOpen.has(n.id)) cfTreeOpen.delete(n.id); else cfTreeOpen.add(n.id);
          draw();
        });
        const label = h("button", { type: "button", class: "cf-node" + (n.id === selected ? " on" : ""), title: n.missing ? "Bu üst sayfa aynada yok." : "v" + n.version + " · " + n.space, textContent: n.title, disabled: n.missing });
        if (!n.missing) label.addEventListener("click", () => showPage(n.id));
        if (n.id === selected) label.setAttribute("aria-current", "page");
        const marks: Node[] = [];
        if (n.missing) marks.push(pill("çekilmemiş", "failed"));
        if (n.dirty === true) marks.push(pill("Yerel değişiklik", "indeterminate"));
        if (!n.missing && n.dirty === null) marks.push(pill("Durum belirsiz", "failed"));
        if (depth === 0 && n.space) marks.push(h("span", { class: "muted small", textContent: n.space }));
        const line = h("div", { class: "cf-treerow" }, toggle, label, ...marks);
        line.style.paddingLeft = Math.min(depth, 12) * 12 + "px";
        const li = h("div", { class: "cf-treeitem", role: "treeitem", ariaExpanded: kids.length ? String(open) : "", ariaLevel: String(depth + 1) }, line);
        if (open && kids.length) {
          const group = h("div", { role: "group" });
          for (const k of kids) { const child = nodeEl(k, depth + 1); if (!child) break; group.append(child); }
          li.append(group);
        }
        return li;
      };
      const matching = scoped.filter(r => matchesFilter(cfText(r.id), cfText(r.title), q));
      const fragment = document.createDocumentFragment();
      if (mode === "tree") {
        treeBox.setAttribute("role", "tree");
        for (const n of roots.filter(shown)) { const el = nodeEl(n, 0); if (!el) break; fragment.append(el); }
      } else {
        treeBox.setAttribute("role", "list");
        for (const r of matching.slice(0, maxVisible)) {
          const id = cfText(r.id);
          const label = button(cfText(r.title) || id, () => showPage(id));
          if (id === selected) label.setAttribute("aria-current", "page");
          fragment.append(h("div", { role: "listitem", class: "cf-doc-row" },
            label, h("span", { class: "muted small", textContent: cfText(r.space) + " · ID " + id + " · v" + cfText(r.version) }), dirtyBadge(r.dirty)));
        }
        limited = matching.length > maxVisible;
      }
      if (!fragment.childNodes.length) fragment.append(h("p", { class: "muted", textContent: rows.length ? "Filtreye uyan sayfa yok." : "Bu yerel listede belge yok." }));
      treeBox.replaceChildren(fragment);
      if (limited) treeBox.append(maxVisible < 2000 ? button("Daha fazla göster", () => { maxVisible += 200; draw(); }, false) : h("p", { class: "muted small", textContent: "Görünüm sınırı: 2.000. Space, kök veya arama ile daraltın." }));
      count.textContent = matching.length + " belge" + (limited ? " · görünüm sınırlı" : "") + (localStatus.complete === false ? " · liste kısmi" : "");
    }
    function clearSelection(message = "Belge kapsamı değişti; tekrar belge seçin."): void {
      selected = ""; contextSelection = "";
      detail.replaceChildren(h("p", { class: "muted", textContent: message }));
      context.replaceChildren(h("p", { class: "muted", textContent: "Bağlantıları görmek için belge seçin." }));
    }
    function showPage(id: string): void {
      const r = localCatalog.get(id);
      if (busy || !r) return;
      // A local cross-scope link explicitly widens navigation before selecting.
      const widened = !inScope(r);
      if (widened) {
        space.value = ""; rootFilter.value = ""; filter.value = "";
        fillFilters();
        clearSelection();
        restoreTree();
      }
      selected = id;
      if (!showingHits) {
        // A reader/context link may select a document hidden by the active title filter.
        if (!matchesFilter(id, cfText(r.title), filter.value.trim().toLocaleLowerCase("tr"))) filter.value = "";
        revealAncestors(r);
        draw();
        if (widened) count.textContent += " · bağlantı için kapsam genişletildi";
      }
      openLocalPage(id, showPage);
    }
    function revealAncestors(r: CfRecord): void {
      cfRows(r.ancestors).forEach(a => {
        const id = cfText(a.id);
        cfTreeOpen.add(id);
        cfTreeClosedRoots.delete(id);
      });
    }
    function restoreTree(): void {
      showingHits = false;
      results.replaceChildren(evidence(localStatus), count, treeBox);
      draw();
    }
    function returnToBrowse(): void {
      // A content match need not occur in the title. Restore the browsable
      // catalogue, keeping the project/space and chosen document, not the query.
      if (showingHits) {
        filter.value = "";
        const r = localCatalog.get(selected);
        if (r && inScope(r)) revealAncestors(r);
      }
      restoreTree();
    }
    async function reload(): Promise<void> {
      if (busy) return;
      showingHits = false;
      clearSelection("Yerel liste yenileniyor; tekrar belge seçin.");
      rows = []; localStatus = {}; localCatalog.clear();
      results.replaceChildren(treeBox);
      await run({ action: "status", remote: false }, treeBox, data => {
        // Invalid or duplicate ID is not a selectable local identity.
        const seen = new Set<string>(), duplicate = new Set<string>();
        const candidates = cfRows(data.pages).filter(r => /^\d{1,30}$/.test(cfText(r.id)));
        for (const r of candidates) { const id = cfText(r.id); if (seen.has(id)) duplicate.add(id); seen.add(id); }
        rows = candidates.filter(r => !duplicate.has(cfText(r.id)));
        localCatalog = new Map(rows.map(r => [cfText(r.id), r]));
        localStatus = duplicate.size ? { ...data, complete: false } : data;
        if (!config.mirror_configured) info.textContent = "Yerel ayna Radar üzerinden okunuyor · uzak sürümler kontrol edilmedi.";
        fillFilters(); restoreTree();
      });
      if (!rows.length && !localStatus.source) context.replaceChildren(h("p", { class: "muted", textContent: "Yerel bağlam yüklenemedi." }));
    }
    const searchLocal = (): void => {
      const term = filter.value.trim();
      if (!term || busy) return;
      const requestedSpace = space.value, requestedRoot = rootFilter.value;
      showingHits = true;
      void run({ action: "find", term, limit: 100 }, results, data => {
        const scopedChanged = space.value !== requestedSpace || rootFilter.value !== requestedRoot;
        if (scopedChanged || filter.value.trim() !== term) {
          // Even programmatic scope changes cannot reinterpret a delayed result.
          if (scopedChanged) { clearSelection(); fillFilters(); }
          restoreTree();
          count.textContent += " · eski arama sonucu gösterilmedi";
          return;
        }
        const hits = cfRows(data.hits);
        const scopedHits = hits.filter(r => localCatalog.has(cfText(r.id)) && inScope(localCatalog.get(cfText(r.id))!));
        results.replaceChildren(heading("Yerel eşleşmeler", scopedHits.length + " kayıt"), evidence(data),
          ...(scopedHits.length < hits.length ? [h("p", { class: "muted small", textContent: "Yerel katalog/proje kapsamı dışında kalan sonuçlar gizlendi." })] : []),
          button("Listeye dön", returnToBrowse), items(scopedHits, r => card(cfText(r.title), "Satır " + cfText(r.line),
            h("pre", { class: "cf-snippet", textContent: cfText(r.text) + (r.text_truncated === true ? " … [kesildi]" : "") }), localPageButton(cfText(r.id), showPage))));
      });
    };
    filter.addEventListener("input", () => { if (!busy) { maxVisible = 200; restoreTree(); } });
    filter.addEventListener("keydown", e => { if (e.key === "Enter") searchLocal(); });
    space.addEventListener("change", () => { if (!busy) { clearSelection(); rootFilter.value = ""; fillFilters(); restoreTree(); } });
    rootFilter.addEventListener("change", () => { if (!busy) { clearSelection(); restoreTree(); } });
    controls.append(row(filter, button("İçerikte ara", searchLocal), button("Yerel listeyi yenile", () => void reload(), true)),
      row(space, rootFilter, button("Ağaç", () => { mode = "tree"; returnToBrowse(); }), button("Liste", () => { mode = "list"; returnToBrowse(); })));
    // The config summary may lack Radar's own selected profile/environment root.
    // Attempt exactly one *local* status read; report errors without falling back remotely.
    await reload();
  } else if (cfTab === "mirror") {
    const pid = input("Sayfa ID");
    const term = input("Aynada metin ara");
    const depth = input("Derinlik 1–3", "1", "number"); depth.min = "1"; depth.max = "3";
    const children = h("input", { type: "checkbox" });
    const state = (remote: boolean) => void run({ action: "status", remote }, results, data => {
      const pages = cfRows(data.pages);
      results.replaceChildren(heading(remote ? "Ayna ve uzak sürümler" : "Yerel ayna"), ...(remote ? [] : [evidence(data)]), kpis([["Sayfa", data.total], ["Yerel değişiklik", data.dirty], ["Belirsiz", data.dirty_unknown ?? "—"], ["Uzakta ileride", remote ? data.remote_ahead : "Kontrol edilmedi"]]), items(pages, r => {
        const id = cfText(r.id);
        const marks = [dirtyBadge(r.dirty), r.remote_error ? pill("Uzak sürüm okunamadı", "failed") : r.remote_ahead === true ? pill("Uzakta yeni sürüm", "indeterminate") : null];
        return card(cfText(r.title), "ID " + id + " · v" + cfText(r.version) + " · " + cfText(r.path), ...marks, localPageButton(id), button("ID seç", () => { pid.value = id; }));
      }), raw(data));
    });
    controls.append(row(button("Yerel durum", () => state(false), true), button("Uzak sürümleri kontrol et", () => { if (confirm("Aynadaki her sayfa için Confluence sürümü okunacak. Devam?")) state(true); })),
      row(term, button("Yerelde ara", () => localSearch(term.value.trim()))),
      row(pid, h("label", { class: "toggle" }, children, "Alt sayfaları da çek"), depth,
        button("Aynaya çek", () => { if (children.checked && !confirm("Alt sayfalar dahil ağdan çekilecek; yerel değişiklikler korunur. Devam?")) return; void run({ action: "pull", id: pid.value.trim(), children: children.checked, depth: children.checked ? Number(depth.value) : 0 }, results, data => {
          const pulled = cfRows(data.pulled), skipped = cfRows(data.skipped), failed = cfRows(data.failed);
          results.replaceChildren(heading("Aynaya çekme raporu"), kpis([["Çekildi", pulled.length], ["Yerel değişiklik korundu", skipped.length], ["Hata", failed.length]]), ...[["Çekildi", pulled], ["Atlandı", skipped], ["Hata", failed]].map(([label, rows]) => h("section", {}, h("h4", { textContent: String(label) }), items(rows as CfRecord[], r => card(cfText(r.title) || cfText(r.id), cfText(r.reason) || cfText(r.path), localPageButton(cfText(r.id)))))), raw(data));
        }); }, true),
        button("Push önizleme", () => pushPreview(pid.value.trim(), results))),
      row(button("Eski ayna taşıma önizlemesi", () => void run({ action: "migrate_preview" }, results, data => {
        results.replaceChildren(heading("Taşıma önizlemesi"), h("p", { textContent: cfText(data.note) }), items(cfRows(data.pages), r => card(cfText(r.path), cfText(r.status))), raw(data),
          button("Yerel taşımayı uygula", () => { if (confirm("Eski ayna yerel olarak dönüştürülsün mü? page.legacy.md yedekleri oluşturulur.")) void run({ action: "migrate_apply", confirmed: true }, results, d => results.replaceChildren(heading("Taşıma sonucu"), raw(d))); }));
      }))));
  } else {
    const from = input("Düğüm / sayfa ID");
    const to = input("Hedef düğüm / sayfa ID");
    const depth = input("Derinlik 1–3", "1", "number"); depth.min = "1"; depth.max = "3";
    // Graph reads are derived from the retained legacy snapshot. Its source
    // revisions/generation are not verified by Radar. Keep that limitation in
    // the visible result, not only in the collapsed raw JSON.
    const graphNotice = () => h("p", { class: "warn small", textContent: "Kayıtlı yerel graf · Kaynak sürümleri, graf üretimi ve uzak güncellik doğrulanmadı. Sonuçlar kanıt değil, araştırma adaylarıdır." });
    const nodeLabel = (r: CfRecord) => cfText(r.title) || cfText(r.key) || cfText(r.host) || cfText(r.id);
    const nodeKind = (r: CfRecord): string => {
      switch (cfText(r.type)) {
        case "page": return "Sayfa";
        case "section": return "Bölüm";
        case "jira": return "Jira referansı";
        case "site": return "Dış kaynak";
        default: return "Düğüm türü belirsiz";
      }
    };
    const graphNode = (r: CfRecord): HTMLElement => {
      const id = cfText(r.id), kind = cfText(r.type);
      const meta = [nodeKind(r), id];
      if (kind === "page") {
        if (cfText(r.space)) meta.push(cfText(r.space));
        if (cfText(r.version)) meta.push("Kayıtlı v" + cfText(r.version));
      }
      if (typeof r.distance === "number" && Number.isInteger(r.distance) && r.distance >= 0) meta.push(r.distance === 0 ? "Başlangıç" : r.distance + " adım");
      const pageId = kind === "page" && /^page:\d{1,30}$/.test(id) ? id.slice(5)
        : kind === "section" && /^\d{1,30}$/.test(cfText(r.page)) && id.startsWith("section:" + cfText(r.page) + "#") ? cfText(r.page) : "";
      return card(nodeLabel(r), meta.join(" · "), localPageButton(pageId));
    };
    function graphList(title: string, rows: CfRecord[], render: (r: CfRecord) => HTMLElement, data: CfRecord, note?: string): void {
      results.replaceChildren(heading(title, rows.length + " kayıt"), graphNotice(), ...(note ? [h("p", { class: "muted small", textContent: note })] : []), items(rows, render, "Kayıtlı grafta gösterilecek sonuç yok."), raw(data));
    }
    function graphEdges(nodes: CfRecord[], edges: CfRecord[]): HTMLElement {
      const names = new Map(nodes.map(r => [cfText(r.id), nodeLabel(r)]));
      const relationship = (kind: string): string => {
        switch (kind) {
          case "parent_of": return "Üst sayfa ilişkisi";
          case "contains": return "Bölüm içerir";
          case "links_to": return "Sayfaya bağlantı verir";
          case "mentions_jira": return "Jira anahtarını anıyor";
          case "links_site": return "Dış kaynağa bağlantı verir";
          default: return "İlişki türü belirsiz";
        }
      };
      return items(edges, r => {
        const f = cfText(r.from), t = cfText(r.to);
        return card((names.get(f) || f) + " → " + (names.get(t) || t), relationship(cfText(r.type)), h("small", { class: "muted", textContent: f + " → " + t }));
      }, "Kayıtlı bağlantı yok.");
    }
    const projects = input("Jira proje anahtarları (isteğe bağlı)");
    controls.append(h("p", { class: "muted small", textContent: "Graf, yerel aynadaki sayfa, bölüm ve metin referanslarından oluşur. Wiki ise türetilmiş notların kaynak uyarılarını denetler; uzak Confluence/Jira durumunu doğrulamaz." }),
      row(projects, button("Grafı oluştur", () => void run({ action: "graph_build", jira_projects: projects.value.split(",").map(x => x.trim().toUpperCase()).filter(Boolean) }, results, data => results.replaceChildren(heading("Graf oluşturuldu"), graphNotice(), kpis([["Düğüm", data.nodes], ["Bağlantı", data.edges], ["Aynada olmayan bağlantı", data.broken_links]]), raw(data))), true),
      button("Yetim sayfalar", () => void run({ action: "graph_orphans" }, results, data => graphList("Kayıtlı grafta yetim sayfalar", cfRows(data.pages), graphNode, data, "Yalnız sayfadan sayfaya bağlantılar dikkate alınır; üst-alt sayfa ilişkileri sayılmaz."))),
      button("Kırık / eksik bağlantılar", () => void run({ action: "graph_broken_links" }, results, data => graphList("Graf oluşturulurken aynada olmayan bağlantılar", cfRows(data.links), r => card(cfText(r.from_title), cfText(r.target_title) || cfText(r.target_id), localPageButton(cfText(r.from))), data, "Uzak sayfanın bulunmadığı veya silindiği anlamına gelmez.")))),
      row(from, depth, button("Komşuları bul", () => void run({ action: "graph_neighbors", id: from.value.trim(), depth: Number(depth.value) }, results, data => {
        const nodes = cfRows(data.nodes), edges = cfRows(data.edges);
        results.replaceChildren(heading("Kayıtlı graf komşuları"), graphNotice(), h("p", { class: "muted small", textContent: "Başlangıç: " + cfText(data.start) + " · İlişkiler iki yönde taranır; oklar kayıtlı bağlantı yönünü gösterir." }), kpis([["Düğüm", nodes.length], ["Bağlantı", edges.length]]), items(nodes, graphNode), h("h4", { textContent: "Bağlantılar" }), graphEdges(nodes, edges), raw(data));
      })), to,
        button("En kısa yol", () => void run({ action: "graph_path", from: from.value.trim(), to: to.value.trim() }, results, data => graphList(data.found === true ? "Kayıtlı grafta en kısa yol" : data.found === false ? "Kayıtlı grafta yol bulunamadı" : "Yol sonucu belirsiz", cfRows(data.path), graphNode, data, "İlişkiler iki yönde taranır. Yol, yönlü bir bağımlılık veya uzak sistemde yol bulunmadığının kanıtı değildir.")))),
      row(button("Wiki iskeleti", () => void run({ action: "wiki_init" }, results, data => results.replaceChildren(heading("Wiki iskeleti"), h("p", { textContent: cfText(data.wiki) }), raw(data)))),
        ...[["wiki_lint", "Wiki denetle"], ["wiki_stale", "Bayat notlar"]].map(([action, label]) => button(label, () => void run({ action }, results, data => results.replaceChildren(heading(label), h("p", { class: "muted small", textContent: "Yerel not ve kaynak sürümü denetimi · Uzak güncellik veya notların doğruluğu doğrulanmadı." }), ...(action === "wiki_stale" ? [h("p", { class: "muted small", textContent: "Sayaçlar tüm denetimi, liste yalnız bayat uyarıları gösterir." })] : []), kpis([["Hata", data.errors], ["Uyarı", data.warnings], ["Bayat", data.stale]]), items(cfRows(data.issues), r => card(cfText(r.note), cfText(r.message) + (r.page_id ? " · kaynak sayfa " + cfText(r.page_id) + ": nottaki sürüm v" + cfText(r.note_version) + ", aynadaki v" + cfText(r.mirror_version) : ""), pill(cfText(r.severity), r.severity === "error" ? "failed" : "indeterminate"), localPageButton(cfText(r.page_id))), "Bu yerel sonuçta uyarı yok; not doğruluğu doğrulanmadı."), raw(data)))))));

  }
}
