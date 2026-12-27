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
}
