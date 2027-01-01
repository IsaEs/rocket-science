// Look-and-feel preferences of the shell: colour theme and sidebar width.
// Pure presentation state in localStorage; no server round trip, no polling.
type ShellTheme = "auto" | "light" | "dark" | "obsidian";
const SHELL_THEMES: readonly (readonly [ShellTheme, string])[] = [["auto", "Otomatik"], ["light", "Aydınlık"], ["dark", "Koyu"], ["obsidian", "Obsidian"]];
const shellDarkQuery = window.matchMedia("(prefers-color-scheme: dark)");

function shellStored(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}
function shellStore(key: string, value: string): void {
  try { localStorage.setItem(key, value); } catch { /* optional preference */ }
}
// Independent of the TOML, theme and application state. v0.2 is the
// default, classic stays selectable, and switching changes only presentation (not navigation or sessions).
type ShellVariant = "classic" | "experimental" | "workspace";
function shellVariantPref(): ShellVariant {
  const saved = shellStored("ted.ui.variant");
  // v0.2 is the default. An explicit stored choice (including "classic") wins;
  // a missing or unrecognised value falls back to the default.
  return saved === "classic" || saved === "workspace" ? saved : "experimental";
}
const SHELL_OPTIONAL_SHORTCUTS: readonly (readonly [string, string])[] = [
  ["prs", "PR'lar"], ["services", "Servisler"], ["confluence", "Dokümanlar"],
  ["worklog", "Worklog"], ["approvals", "Onaylar"],
];
function shellIsWorkspace(): boolean { return document.documentElement.dataset.uiVariant === "workspace"; }
function shellIsExperimental(): boolean { return document.documentElement.dataset.uiVariant === "experimental" || shellIsWorkspace(); }
function shellDetailedPresentation(): boolean {
  return shellIsExperimental() && document.documentElement.dataset.uiInfo === "detail";
}
function applyShellShortcut(id: string, visible: boolean): void {
  // A visibility preference, never a navigation permission. The active view
  // and approvals with pending badges remain visible via CSS.
  document.querySelector<HTMLElement>('#sidebar button[data-view="' + id + '"]')?.setAttribute("data-v02-hide", String(!visible));
}
// The original shell controls remain mounted; only their icon child changes.
// Alternate SVGs live in inert templates, never beside classic glyphs in the DOM.
const shellIconOriginals = new Map<HTMLElement, { classic: ChildNode | null; alternate: Element }>();
function applyShellIcons(variant: ShellVariant): void {
  if (variant !== "classic") {
    for (const source of Array.from(document.querySelectorAll<HTMLTemplateElement>("template[data-shell-icon]"))) {
      const button = document.querySelector<HTMLElement>(source.dataset.shellIcon!);
      if (!button || shellIconOriginals.has(button)) continue;
      const alternate = source.content.firstElementChild?.cloneNode(true) as Element | undefined;
      if (!alternate) continue;
      let classic: ChildNode | null = button.querySelector(":scope > svg");
      if (button.id === "command-toggle" || button.id === "command-close") classic = button.firstChild;
      // Text-only utility tabs retain their text nodes, adding a decorative icon.
      if (classic) classic.replaceWith(alternate);
      else button.prepend(alternate);
      shellIconOriginals.set(button, { classic, alternate });
    }
  } else {
    for (const { classic, alternate } of shellIconOriginals.values()) {
      if (classic) alternate.replaceWith(classic);
      else alternate.remove();
    }
    shellIconOriginals.clear();
  }
}
// Move the existing navigation controls, not clones. Their handlers, badges and
// current destination are preserved. Reversing the choice restores the original order.
let workspaceTools: HTMLDetailsElement | null = null;
const workspaceNavOrigins = new Map<HTMLElement, Comment>();
function refreshWorkspaceNavigationLabel():void {
  if(!workspaceTools)return;
  const summary=workspaceTools.querySelector("summary");
  const active=workspaceTools.querySelector<HTMLButtonElement>("button.tab.active");
  const label=document.querySelector<HTMLElement>("#workspace-nav .chip.on")?.textContent?.trim()||active?.querySelector(".lbl")?.textContent?.trim();
  if(summary)summary.textContent=active&&label?"Araçlar · "+label:"Araçlar";
}
function applyWorkspaceNavigation(enabled: boolean): void {
  const nav = document.querySelector<HTMLElement>("#sidebar nav");
  if (!nav) return;
  if (enabled && !workspaceTools) {
    const tools = document.createElement("details"); tools.className = "v3-tools";
    const summary = document.createElement("summary"); summary.textContent = "Araçlar";
    const items = document.createElement("div"); items.className = "v3-tools-menu";
    tools.append(summary, items);
    for (const tab of Array.from(nav.querySelectorAll<HTMLElement>(":scope > button.tab"))) {
      if (["issues", "project"].includes(tab.dataset.view ?? "")) continue;
      const origin = document.createComment("classic navigation position");
      tab.before(origin); workspaceNavOrigins.set(tab, origin); items.append(tab);
    }
    nav.append(tools); workspaceTools = tools;
    refreshWorkspaceNavigationLabel();
    items.addEventListener("click", e => { if ((e.target as Element).closest("button.tab")) tools.open = false; });
    tools.addEventListener("keydown", e => { if (e.key === "Escape") { tools.open = false; summary.focus(); } });
  } else if (!enabled && workspaceTools) {
    for (const [tab, origin] of workspaceNavOrigins) origin.replaceWith(tab);
    workspaceNavOrigins.clear(); workspaceTools.remove(); workspaceTools = null;
  }
}
function applyShellVariant(variant: ShellVariant = shellVariantPref()): void {
  document.documentElement.dataset.uiVariant = variant;
  applyShellIcons(variant);
  applyWorkspaceNavigation(variant === "workspace");
  if (!document.documentElement.dataset.uiInfo) {
    document.documentElement.dataset.uiInfo = shellStored("ted.ui.info") === "detail" ? "detail" : "simple";
  }
  for (const [id] of SHELL_OPTIONAL_SHORTCUTS) {
    const button = document.querySelector<HTMLElement>('#sidebar button[data-view="' + id + '"]');
    if (!button?.hasAttribute("data-v02-hide")) applyShellShortcut(id, shellStored("ted.ui.shortcut." + id) !== "hidden");
  }
}
function shellAppearancePanel(): HTMLElement {
  const panel = document.createElement("section");
  panel.className = "shell-appearance";
  panel.setAttribute("aria-label", "Arayüz görünümü");
  const label = document.createElement("label");
  label.textContent = "Arayüz";
  const select = document.createElement("select");
  select.id = "shell-variant";
  label.htmlFor = select.id;
  select.append(new Option("Klasik", "classic"), new Option("Hangar v0.2 (varsayılan)", "experimental"), new Option("Çalışma alanı (v0.3)", "workspace"));
  // The running variant is authoritative even if browser storage is unavailable.
  select.value = shellIsWorkspace() ? "workspace" : shellIsExperimental() ? "experimental" : "classic";
  const note = document.createElement("p");
  note.className = "muted small";
  note.textContent = "Varsayılan v0.2’dir; klasik görünüm seçenek olarak kalır. V3 iş akışı odaklıdır; aynı kayıtlar, kontroller ve açık oturumlar kullanılır.";
  select.addEventListener("change", () => {
    const variant: ShellVariant = select.value === "experimental" || select.value === "workspace" ? select.value : "classic";
    shellStore("ted.ui.variant", variant);
    applyShellVariant(variant);
  });
  const options = document.createElement("fieldset");
  options.className = "shell-experimental-options";
  const legend = document.createElement("legend");
  legend.textContent = "Deneysel arayüz tercihleri";
  const densityLabel = document.createElement("label");
  densityLabel.textContent = "Ayrıntı seviyesi";
  const density = document.createElement("select");
  density.id = "shell-info-level";
  densityLabel.htmlFor = density.id;
  density.append(new Option("Sade", "simple"), new Option("Detaylı", "detail"));
  density.value = document.documentElement.dataset.uiInfo === "detail" ? "detail" : "simple";
  density.addEventListener("change", () => {
    const value = density.value === "detail" ? "detail" : "simple";
    document.documentElement.dataset.uiInfo = value;
    shellStore("ted.ui.info", value);
  });
  const shortcutTitle = document.createElement("div");
  shortcutTitle.className = "shell-shortcut-title";
  shortcutTitle.textContent = "Kenar çubuğu kısayolları";
  const shortcuts = document.createElement("div");
  shortcuts.className = "shell-shortcuts";
  for (const [id, name] of SHELL_OPTIONAL_SHORTCUTS) {
    const choice = document.createElement("input");
    choice.type = "checkbox";
    choice.id = "shell-shortcut-" + id;
    const button = document.querySelector<HTMLElement>('#sidebar button[data-view="' + id + '"]');
    choice.checked = button?.getAttribute("data-v02-hide") !== "true";
    const item = document.createElement("label");
    item.htmlFor = choice.id;
    item.append(choice, name);
    shortcuts.append(item);
    choice.addEventListener("change", () => {
      shellStore("ted.ui.shortcut." + id, choice.checked ? "shown" : "hidden");
      applyShellShortcut(id, choice.checked);
    });
  }
  const explanation = document.createElement("p");
  explanation.className = "muted small";
  explanation.textContent = "V2 kısayolları burada ayarlanır. V3’te araçlar tek menüde bir arada kalır; klasik görünüm etkilenmez.";
  options.append(legend, densityLabel, density, shortcutTitle, shortcuts, explanation);
  panel.append(label, select, note, options);
  return panel;
}

// Lucide Static 1.97.0 subset, ISC (LICENSE-lucide.txt). Trusted fixed SVG
// source only; no user supplied icon names/markup. Classic text is unchanged.
const SHELL_ACTION_ICONS = {"plus": "<path d=\"M5 12h14\" />\n  <path d=\"M12 5v14\" />", "refresh-cw": "<path d=\"M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8\" />\n  <path d=\"M21 3v5h-5\" />\n  <path d=\"M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16\" />\n  <path d=\"M8 16H3v5\" />", "external-link": "<path d=\"M15 3h6v6\" />\n  <path d=\"M10 14 21 3\" />\n  <path d=\"M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6\" />", "x": "<path d=\"M18 6 6 18\" />\n  <path d=\"m6 6 12 12\" />"} as const;
function shellIconLabel(button: HTMLButtonElement, kind: keyof typeof SHELL_ACTION_ICONS, text: string, experimentalText = ""): void {
  if (!shellIsExperimental()) return;
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "ted-v02-icon");
  svg.setAttribute("width", "16");
  svg.setAttribute("height", "16");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.75");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.innerHTML = SHELL_ACTION_ICONS[kind];
  button.replaceChildren(svg, ...(experimentalText ? [experimentalText] : []));
  if (!button.getAttribute("aria-label")) button.setAttribute("aria-label", text);
}

function shellThemePref(): ShellTheme {
  const saved = shellStored("ted.theme");
  return SHELL_THEMES.some(([id]) => id === saved) ? saved as ShellTheme : "auto";
}
function applyShellTheme(): void {
  const pref = shellThemePref();
  const effective = pref === "auto" ? (shellDarkQuery.matches ? "dark" : "light") : pref;
  const root = document.documentElement;
  root.dataset.theme = effective;
  root.dataset.themePref = pref;
  // The desktop host mirrors the resolved theme into its native footer and terminal dock.
  if ((window as Window & { __TED_NATIVE_STATUS__?: boolean }).__TED_NATIVE_STATUS__ && root.dataset.sentTheme !== effective) {
    root.dataset.sentTheme = effective;
    window.location.href = "/__ted_theme?theme=" + effective;
  }
  const button = document.getElementById("theme-toggle");
  if (button) {
    const name = SHELL_THEMES.find(([id]) => id === pref)?.[1] ?? "";
    button.title = "Tema: " + name + " (değiştirmek için tıkla)";
    button.setAttribute("aria-label", "Tema: " + name);
  }
}
function setShellTheme(theme: ShellTheme): void {
  shellStore("ted.theme", theme);
  applyShellTheme();
}
function cycleShellTheme(): void {
  const index = SHELL_THEMES.findIndex(([id]) => id === shellThemePref());
  setShellTheme(SHELL_THEMES[(index + 1) % SHELL_THEMES.length][0]);
}
function setShellSidebar(collapsed: boolean): void {
  document.body.classList.toggle("sb-collapsed", collapsed);
  document.getElementById("sidebar-toggle")?.setAttribute("aria-pressed", String(!collapsed));
  shellStore("ted.sidebar", collapsed ? "collapsed" : "open");
}
function toggleShellSidebar(): void {
  setShellSidebar(!document.body.classList.contains("sb-collapsed"));
}
function initShellPrefs(): void {
  applyShellVariant();
  applyShellTheme();
  shellDarkQuery.addEventListener("change", applyShellTheme);
  document.getElementById("theme-toggle")?.addEventListener("click", cycleShellTheme);
  document.getElementById("sidebar-toggle")?.addEventListener("click", toggleShellSidebar);
  setShellSidebar(shellStored("ted.sidebar") === "collapsed");
  initShellSidebarResize();
  // Native docks may finish loading after the first report: resend twice.
  for (const delay of [2000, 6000]) window.setTimeout(() => { delete document.documentElement.dataset.sentTheme; applyShellTheme(); }, delay);
  // Animate layout changes only after the first paint, never the initial restore.
  requestAnimationFrame(() => requestAnimationFrame(() => document.body.classList.add("shell-ready")));
  document.getElementById("zen-exit")?.addEventListener("click", () => setShellZen(false));
}

// Sidebar width (drag the right edge, arrows when focused, double click resets).
const SHELL_SIDEBAR_MIN = 150, SHELL_SIDEBAR_MAX = 360, SHELL_SIDEBAR_DEFAULT = 188;
// The width we asked for. The laid-out width lags it while the 140ms grid transition runs,
// so drag-end and arrow keys must start from this target, never from a mid-animation measurement.
let shellSidebarTarget: number | null = null;
function setShellSidebarWidth(width: number, persist: boolean): void {
  const clamped = Math.round(Math.max(SHELL_SIDEBAR_MIN, Math.min(SHELL_SIDEBAR_MAX, width)));
  shellSidebarTarget = clamped;
  document.body.style.setProperty("--sb-w", clamped + "px");
  if (persist) shellStore("ted.sidebar.width", String(clamped));
}
function initShellSidebarResize(): void {
  const handle = document.getElementById("sidebar-resize");
  if (!handle) return;
  const saved = Number(shellStored("ted.sidebar.width"));
  if (saved >= SHELL_SIDEBAR_MIN && saved <= SHELL_SIDEBAR_MAX) setShellSidebarWidth(saved, false);
  const current = () => shellSidebarTarget ?? Math.round(document.getElementById("sidebar")!.getBoundingClientRect().width);
  let drag: { id: number; x: number; width: number } | null = null;
  handle.addEventListener("pointerdown", e => {
    if (e.button !== 0) return;
    drag = { id: e.pointerId, x: e.clientX, width: current() };
    handle.setPointerCapture(e.pointerId);
    document.body.classList.add("sb-resizing");
  });
  handle.addEventListener("pointermove", e => { if (drag && drag.id === e.pointerId) setShellSidebarWidth(drag.width + e.clientX - drag.x, false); });
  const end = (e: PointerEvent) => {
    if (!drag || drag.id !== e.pointerId) return;
    drag = null; document.body.classList.remove("sb-resizing");
    setShellSidebarWidth(current(), true);
  };
  handle.addEventListener("pointerup", end);
  handle.addEventListener("pointercancel", end);
  handle.addEventListener("dblclick", () => { setShellSidebarWidth(SHELL_SIDEBAR_DEFAULT, true); });
  handle.addEventListener("keydown", e => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    setShellSidebarWidth(current() + (e.key === "ArrowRight" ? 16 : -16), true);
  });
}
// Focus mode hides the title bar, sidebar, tab strip and status bar; the bottom dock stays put.
function setShellZen(on: boolean): void {
  document.body.classList.toggle("zen", on);
  const exit = document.getElementById("zen-exit");
  if (exit) exit.hidden = !on;
}
function toggleShellZen(): void { setShellZen(!document.body.classList.contains("zen")); }

// Thin progress line while a user-visible request is in flight. Quick calls never flash it.
let shellBusyCount = 0;
let shellBusyTimer: number | undefined;
function shellBusy(delta: 1 | -1): void {
  shellBusyCount = Math.max(0, shellBusyCount + delta);
  if (shellBusyCount === 0) {
    window.clearTimeout(shellBusyTimer); shellBusyTimer = undefined;
    document.body.classList.remove("busy");
  } else if (shellBusyTimer === undefined) {
    shellBusyTimer = window.setTimeout(() => { shellBusyTimer = undefined; if (shellBusyCount > 0) document.body.classList.add("busy"); }, 250);
  }
}
