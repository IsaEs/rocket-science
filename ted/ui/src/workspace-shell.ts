// Typed, dependency-free shell state. Screen renderers own their own data.
type UtilityPanel = "terminal" | "output" | "trace" | "pods";
type NativeDockState = { visible: boolean; collapsed: boolean; maximized: boolean; detached: boolean; height: number };
type UtilityCallbacks = {
  showOutput: (open: boolean) => void; showPods: (open: boolean) => void; showTrace: () => void;
  hideTerminal: () => void; maximizeTerminal: (maximized: boolean) => void;
};

class UtilityDock {
  private active: UtilityPanel | null = null;
  // Content only: the fixed shared toolbar is not included in this height.
  private height = 340;
  private maximized = false;
  private parkingTerminal = false;
  private readonly dock = document.getElementById("utility-dock")!;
  private readonly panels = {
    output: document.getElementById("output-panel")!,
    trace: document.getElementById("trace-panel")!,
    pods: document.getElementById("pods-panel")!,
  };
  private readonly toggles = {
    terminal: document.getElementById("desktop-terminal")!,
    output: document.getElementById("output-toggle")!,
    trace: document.getElementById("trace-toggle")!,
    pods: document.getElementById("pods-toggle")!,
  };
  private readonly handle = document.getElementById("utility-resize")!;
  private readonly maximize = document.getElementById("utility-maximize")!;
  private readonly collapse = document.getElementById("utility-collapse")!;
  // The status bar mirrors the active tab.
  onChange: ((active: UtilityPanel | null) => void) | null = null;

  constructor(private readonly callbacks: UtilityCallbacks) {
    try {
      const stored = localStorage.getItem("ted.utility.content-height");
      const legacy = localStorage.getItem("ted.utility.height");
      const height = stored !== null ? Number(stored) : legacy !== null ? Number(legacy) - 32 : 340;
      if (height >= 100 && height <= 900) this.height = Math.round(height);
    } catch { /* optional layout preference */ }
    for (const id of ["output", "trace", "pods"] as const) {
      this.toggles[id].addEventListener("click", () => this.select(this.active === id ? null : id));
    }
    this.collapse.addEventListener("click", () => this.select(null));
    this.maximize.addEventListener("click", () => {
      if (this.active === "terminal") {
        this.callbacks.maximizeTerminal(!this.maximized);
      } else {
        this.maximized = !this.maximized;
        this.apply();
      }
    });
    this.handle.addEventListener("keydown", e => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      e.preventDefault();
      this.resize(this.contentHeight() + (e.key === "ArrowUp" ? 24 : -24));
      this.persist();
    });
    let pointer: { id: number; y: number; height: number } | null = null;
    this.handle.addEventListener("pointerdown", e => {
      if (e.button !== 0) return;
      pointer = { id: e.pointerId, y: e.clientY, height: this.contentHeight() };
      this.handle.setPointerCapture(e.pointerId);
    });
    this.handle.addEventListener("pointermove", e => {
      if (pointer?.id === e.pointerId) this.resize(pointer.height + pointer.y - e.clientY);
    });
    const end = (e: PointerEvent) => {
      if (pointer?.id !== e.pointerId) return;
      pointer = null;
      this.persist();
    };
    for (const event of ["pointerup", "pointercancel", "lostpointercapture"] as const) this.handle.addEventListener(event, end);
    this.apply();
  }

  private contentHeight(): number { return this.dock.getBoundingClientRect().height - 32; }
  preferredHeight(): number { return this.height; }
  terminalSelected(): boolean { return this.active === "terminal"; }
  activePanel(): UtilityPanel | null { return this.active; }
  openTerminal(): void {
    this.stopPolling(this.active);
    this.active = "terminal";
    this.parkingTerminal = false;
    this.maximized = false;
    this.apply();
  }
  // The native host sends layout-only state; there is no PTY IPC on this page.
  nativeChanged(state: NativeDockState): void {
    if (state.visible && !state.collapsed && !state.detached) {
      // A stale native resize notification may arrive in flight while
      // Output/Trace is parking the terminal. Do not steal the new tab.
      if (this.parkingTerminal) return;
      this.stopPolling(this.active);
      this.active = "terminal";
      this.maximized = state.maximized;
      if (Number.isFinite(state.height) && state.height >= 100 && state.height <= 900 && this.height !== Math.round(state.height)) {
        this.height = Math.round(state.height);
        this.persist();
      }
    } else {
      this.parkingTerminal = false;
      if (this.active === "terminal") {
        this.active = null;
        this.maximized = false;
      }
    }
    this.apply();
  }
  select(next: Exclude<UtilityPanel, "terminal"> | null): void {
    const before = this.active;
    if (before === next) return;
    this.stopPolling(before);
    this.active = next;
    if (before === "terminal") this.parkingTerminal = true;
    if (before === "terminal" || (next && before === null)) this.callbacks.hideTerminal();
    // The same restored height is shared, but switching panels leaves
    // maximized mode so the user can see which screen they are working in.
    this.maximized = false;
    this.apply();
    if (next === "output") this.callbacks.showOutput(true);
    if (next === "pods") this.callbacks.showPods(true);
    if (next === "trace") this.callbacks.showTrace();
  }
  /** Manual AI proposal adapter. Only Output can change; never park/hide a
   * terminal or alter a different active panel, even if UI state drifted
   * since the proposal preview. No hideTerminal callback is invoked. */
  presentOutputOnly(open: boolean): boolean {
    if (this.parkingTerminal || (this.active !== null && this.active !== "output")) return false;
    const next = open ? "output" : null;
    if (this.active === next) return true;
    this.stopPolling(this.active);
    this.active = next;
    this.maximized = false;
    this.apply();
    if (open) this.callbacks.showOutput(true);
    return true;
  }
  // Live panels (Output, Pod logs) poll only while they are the visible tab.
  private stopPolling(panel: UtilityPanel | null): void {
    if (panel === "output") this.callbacks.showOutput(false);
    if (panel === "pods") this.callbacks.showPods(false);
  }

  private resize(height: number): void {
    this.maximized = false;
    this.height = Math.round(Math.max(100, Math.min(900, height)));
    this.apply();
  }
  private persist(): void {
    try { localStorage.setItem("ted.utility.content-height", String(this.height)); } catch { /* optional */ }
  }
  private apply(): void {
    const expanded = this.active !== null;
    this.dock.classList.toggle("utility-open", expanded);
    this.dock.classList.toggle("utility-terminal", this.active === "terminal");
    this.dock.classList.toggle("utility-maximized", expanded && this.maximized);
    document.body.classList.toggle("utility-maximized", expanded && this.maximized);
    this.dock.style.setProperty("--utility-height", this.height + "px");
    for (const id of ["terminal", "output", "trace", "pods"] as const) {
      const selected = this.active === id;
      if (id !== "terminal") this.panels[id].hidden = !selected;
      this.toggles[id].setAttribute("aria-expanded", String(selected));
      this.toggles[id].classList.toggle("active", selected);
    }
    // Native Terminal has its own drag surface below the same tab strip.
    this.handle.hidden = !expanded || this.active === "terminal" || this.maximized;
    this.maximize.hidden = this.collapse.hidden = !expanded;
    this.maximize.setAttribute("aria-pressed", String(this.maximized));
    const label = this.maximized ? "Alt paneli geri küçült" : "Alt paneli büyüt";
    this.maximize.setAttribute("aria-label", label);
    this.maximize.title = label;
    this.onChange?.(this.active);
  }
}

// Keep only bounded issue identities, not local drafts or server payloads.
class IssueTabHistory {
  private keys: string[] = [];
  private active = "";
  private readonly cap = 8;
  constructor() {
    try {
      const saved = JSON.parse(localStorage.getItem("ted.issue-tabs") ?? "{}") as { keys?: unknown; active?: unknown };
      if (Array.isArray(saved.keys)) this.keys = [...new Set(saved.keys.filter((k): k is string => typeof k === "string" && /^[A-Z][A-Z0-9_-]*-\d+$/.test(k) && k.length <= 128))].slice(-this.cap);
      if (typeof saved.active === "string" && this.keys.includes(saved.active)) this.active = saved.active;
    } catch { /* stale preferences are disposable */ }
  }
  current(): string { return this.active; }
  entries(): readonly string[] { return this.keys; }
  open(key: string): void {
    if (!this.keys.includes(key)) this.keys = [...this.keys, key].slice(-this.cap);
    this.active = key; this.persist();
  }
  close(key: string): void {
    const index = this.keys.indexOf(key);
    this.keys = this.keys.filter(k => k !== key);
    if (this.active === key) this.active = this.keys[Math.min(index, this.keys.length - 1)] ?? "";
    this.persist();
  }
  clearSelection(): void { this.active = ""; this.persist(); }
  private persist(): void {
    try { localStorage.setItem("ted.issue-tabs", JSON.stringify({keys: this.keys, active: this.active})); } catch { /* optional */ }
  }
}
