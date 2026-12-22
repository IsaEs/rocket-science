// Shared two-pane workspace layout. Ratios belong to each screen (not each
// record) and are stored locally; focus mode is transient and never reloads data.
let splitSequence = 0;

function adjustableSplit(scope: string, className: string, left: HTMLElement, right: HTMLElement, defaultRatio = 0.40): HTMLElement {
  const storageKey = `ted.split.${scope}.ratio`;
  const min = 0.20;
  const max = 0.75;
  const clamp = (value: number) => Math.max(min, Math.min(max, value));
  let ratio = defaultRatio;
  try {
    const saved = localStorage.getItem(storageKey);
    if (saved !== null && Number.isFinite(Number(saved))) ratio = clamp(Number(saved));
  } catch { /* Browser storage may be unavailable; layout remains usable. */ }

  const shell = h("div", { class: "adjustable-shell" });
  shell.dataset.splitScope = scope;
  const group = h("div", { class: `${className} adjustable-split` });
  left.classList.add("split-list-pane");
  right.classList.add("split-detail-pane");
  const id = ++splitSequence;
  if (!left.id) left.id = `ted-split-left-${id}`;
  if (!right.id) right.id = `ted-split-right-${id}`;

  const handle = h("div", { class: "split-handle", tabIndex: 0, role: "separator",
    ariaLabel: "Bölme genişliği", ariaOrientation: "vertical",
    ariaValueMin: String(min * 100), ariaValueMax: String(max * 100),
    title: "Genişliği sürükle veya ok tuşlarını kullan" });
  const focus = h("button", { class: "split-tool", type: "button", ariaPressed: "false",
    title: "Listeyi gizle ve ayrıntıya odaklan", textContent: "⛶ Detayı genişlet" });
  const reset = h("button", { class: "split-tool", type: "button", textContent: "↺ Düzeni sıfırla",
    title: "İki bölmeyi varsayılan genişliklerine döndür" });
  handle.setAttribute("aria-controls", `${left.id} ${right.id}`);
  focus.setAttribute("aria-controls", right.id);
  const tools = h("div", { class: "split-tools", role: "group", ariaLabel: "Bölme düzeni" }, focus, reset);
  group.append(left, handle, right);
  shell.append(tools, group);

  let focused = false;
  function apply() {
    group.style.setProperty("--split-left", `${ratio}fr`);
    group.style.setProperty("--split-right", `${1 - ratio}fr`);
    const pct = Math.round(ratio * 100);
    handle.setAttribute("aria-valuenow", String(pct));
    handle.setAttribute("aria-valuetext", `Liste %${pct}, detay %${100 - pct}`);
    shell.classList.toggle("detail-focused", focused);
    focus.setAttribute("aria-pressed", String(focused));
    focus.textContent = focused ? "▥ Listeyi göster" : "⛶ Detayı genişlet";
    focus.title = focused ? "İki bölmeyi geri getir" : "Listeyi gizle ve ayrıntıya odaklan";
  }
  function persist() {
    try { localStorage.setItem(storageKey, String(ratio)); } catch { /* Optional storage. */ }
  }
  function resetLayout() {
    focused = false;
    ratio = defaultRatio;
    try { localStorage.removeItem(storageKey); } catch { /* Optional storage. */ }
    apply();
  }
  focus.addEventListener("click", () => { focused = !focused; apply(); });
  reset.addEventListener("click", resetLayout);
  handle.addEventListener("dblclick", resetLayout);
  handle.addEventListener("keydown", event => {
    let next = ratio;
    switch (event.key) {
      case "ArrowLeft": next -= event.shiftKey ? 0.10 : 0.025; break;
      case "ArrowRight": next += event.shiftKey ? 0.10 : 0.025; break;
      case "Home": next = min; break;
      case "End": next = max; break;
      default: return;
    }
    event.preventDefault();
    ratio = clamp(next);
    apply();
    persist();
  });
  let activePointer: number | null = null;
  handle.addEventListener("pointerdown", event => {
    if (activePointer !== null || event.button !== 0) return;
    event.preventDefault();
    activePointer = event.pointerId;
    handle.focus();
    handle.setPointerCapture(event.pointerId);
    group.classList.add("split-dragging");
  });
  handle.addEventListener("pointermove", event => {
    if (activePointer !== event.pointerId) return;
    const rect = group.getBoundingClientRect();
    const available = rect.width - handle.offsetWidth;
    if (available <= 0) return;
    ratio = clamp((event.clientX - rect.left - handle.offsetWidth / 2) / available);
    apply();
  });
  function stopDrag(event: PointerEvent) {
    if (activePointer !== event.pointerId) return;
    activePointer = null;
    group.classList.remove("split-dragging");
    if (handle.hasPointerCapture(event.pointerId)) handle.releasePointerCapture(event.pointerId);
    persist();
  }
  handle.addEventListener("pointerup", stopDrag);
  handle.addEventListener("pointercancel", stopDrag);
  handle.addEventListener("lostpointercapture", stopDrag);
  apply();
  return shell;
}
