// Typed, dependency-free shell state. Screen renderers own their own data.
type UtilityPanel = "output" | "trace";
type UtilityCallbacks = { showOutput: (open: boolean) => void; showTrace: () => void; hideTerminal: () => void };

class UtilityDock {
  private active: UtilityPanel | null = null;
  private height = 300;
  private maximized = false;
  private readonly dock = document.getElementById("utility-dock")!;
  private readonly panels = {
    output: document.getElementById("output-panel")!,
    trace: document.getElementById("trace-panel")!,
  };
  private readonly toggles = {
    output: document.getElementById("output-toggle")!,
    trace: document.getElementById("trace-toggle")!,
  };
  private readonly handle = document.getElementById("utility-resize")!;
  private readonly maximize = document.getElementById("utility-maximize")!;
  private readonly collapse = document.getElementById("utility-collapse")!;

  constructor(private readonly callbacks: UtilityCallbacks) {
    try {
      const height = Number(localStorage.getItem("ted.utility.height"));
      if (height >= 140 && height <= 900) this.height = height;
    } catch { /* optional layout preference */ }
    for (const id of ["output", "trace"] as const) {
      this.toggles[id].addEventListener("click", () => this.select(this.active === id ? null : id));
    }
    this.collapse.addEventListener("click", () => this.select(null));
    this.maximize.addEventListener("click", () => { this.maximized = !this.maximized; this.apply(); });
    this.handle.addEventListener("keydown", e => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      e.preventDefault();
      this.resize(this.height + (e.key === "ArrowUp" ? 32 : -32));
      this.persist();
    });
    let pointer: { id: number; y: number; height: number } | null = null;
    this.handle.addEventListener("pointerdown", e => {
      if (e.button !== 0) return;
      pointer = { id: e.pointerId, y: e.clientY, height: this.dock.getBoundingClientRect().height };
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

  select(next: UtilityPanel | null): void {
    const before = this.active;
    if (before === next) return;
    if (before === "output") this.callbacks.showOutput(false);
    this.active = next;
    if (next && before === null) this.callbacks.hideTerminal();
    this.apply();
    if (next === "output") this.callbacks.showOutput(true);
    if (next === "trace") this.callbacks.showTrace();
  }

  private resize(height: number): void {
    this.maximized = false;
    this.height = Math.round(Math.max(140, Math.min(900, height)));
    this.apply();
  }
  private persist(): void {
    try { localStorage.setItem("ted.utility.height", String(this.height)); } catch { /* optional */ }
  }
  private apply(): void {
    this.dock.classList.toggle("utility-open", this.active !== null);
    this.dock.classList.toggle("utility-maximized", this.active !== null && this.maximized);
    this.dock.style.setProperty("--utility-height", this.height + "px");
    for (const id of ["output", "trace"] as const) {
      const selected = this.active === id;
      this.panels[id].hidden = !selected;
      this.toggles[id].setAttribute("aria-expanded", String(selected));
      this.toggles[id].classList.toggle("active", selected);
    }
    this.handle.hidden = this.maximize.hidden = this.collapse.hidden = this.active === null;
    this.maximize.setAttribute("aria-pressed", String(this.maximized));
    this.maximize.setAttribute("aria-label", this.maximized ? "Alt paneli geri küçült" : "Alt paneli büyüt");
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
