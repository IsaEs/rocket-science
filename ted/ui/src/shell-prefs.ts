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
