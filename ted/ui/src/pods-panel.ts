// Pod logs live in the shared bottom dock: pod list | log + exception groups,
// in the same adjustable split Trace and Output use. Read-only oc commands via radar.
type PodRow = { name: string; phase: string; restarts: number; containers?: string[] };
type ExceptionGroupRow = { class: string; signature: string; count: number; last: string | null; sources: string[] };

function createPodsPanel(panel: HTMLElement, onClose: () => void): (open: boolean) => void {
  let namespace = "";
  let selected = "";
  let rows: PodRow[] = [];
  let timer: number | undefined;
  let opened = false;
  const ns = h("input", { type: "text", placeholder: "namespace (boş: radar varsayılanı)", ariaLabel: "Namespace" });
  const reload = h("button", { type: "button", textContent: "Pod'ları yükle" });
  const follow = h("input", { type: "checkbox", checked: true, ariaLabel: "Canlı takip" });
  const tail = h("select", { ariaLabel: "Satır sayısı" }, ...["100", "300", "1000"].map((n) => h("option", { value: n, textContent: `son ${n} satır` })));
  tail.value = "300";
  const containerSelect = h("select", { ariaLabel: "Container", disabled: true }, h("option", { value: "", textContent: "Container (varsayılan)" }));
  const close = h("button", { type: "button", textContent: "Kapat", ariaLabel: "Pod loglarını kapat" });
  const summary = h("div", { class: "output-summary", role: "status", textContent: "Pod'ları yükleyin." });
  const list = h("div", { class: "list pods-list", ariaLabel: "Pod listesi" }, h("p", { class: "muted pad", textContent: "Pod'ları yükleyin." }));
  const logBox = h("pre", { class: "filetext pods-log", tabIndex: 0, ariaLabel: "Pod logu", textContent: "Soldan bir pod seçin." });
  const groups = h("div", { class: "pods-groups" }, h("p", { class: "muted small", textContent: "Exception grupları seçili pod'un servisi için gösterilir." }));
  const detail = h("div", { class: "pods-detail" }, logBox, h("h3", { textContent: "Exception grupları" }), groups);
  const split = adjustableSplit("pods", "pods-split", list, detail, 0.28);

  // The namespace field is a draft: requests use `namespace`, set only when it is applied.
  // Every fetch loop has its own sequence number and AbortController, so a slow answer for an
  // older pod/tail/namespace can never replace the newest one and only one poll timer exists.
  let logSeq = 0, groupSeq = 0, podSeq = 0;
  let logAbort: AbortController | undefined, groupAbort: AbortController | undefined, podAbort: AbortController | undefined;
  const q = (extra: Record<string, string>) => new URLSearchParams({ namespace, ...extra }).toString();
  // Pod names end in <replicaset hash>-<id>; the service is the rest.
  const serviceOf = (pod: string) => pod.replace(/-[a-z0-9]{6,10}-[a-z0-9]{4,6}$/, "");
  const stale = (e: unknown) => e instanceof DOMException && e.name === "AbortError";

  function stopAll(): void {
    window.clearTimeout(timer);
    timer = undefined;
    logSeq++; groupSeq++; podSeq++;
    logAbort?.abort(); groupAbort?.abort(); podAbort?.abort();
  }

  async function loadLogs(): Promise<void> {
    window.clearTimeout(timer);
    timer = undefined;
    logAbort?.abort();
    const pod = selected;
    if (!pod || !opened) return;
    const seq = ++logSeq;
    const container = containerSelect.value;
    const containers = rows.find(p => p.name === pod)?.containers ?? [];
    if (containers.length > 1 && !container) {
      logBox.textContent = "Logları görmek için container seçin.";
      return;
    }
    const controller = new AbortController();
    logAbort = controller;
    try {
      const r = await api<{ logs: string }>(`/pods/logs?${q({ pod, tail: tail.value, ...(container ? { container } : {}) })}`, { signal: controller.signal });
      if (seq !== logSeq) return;
      const atEnd = logBox.scrollTop + logBox.clientHeight >= logBox.scrollHeight - 20;
      logBox.textContent = r.logs || "(boş)";
      if (atEnd) logBox.scrollTop = logBox.scrollHeight;
    } catch (e) {
      if (seq !== logSeq || stale(e)) return;
      logBox.textContent = String(e);
      // A failed request (including permissions/auth) must not hammer the cluster.
      // The user can retry by reselecting the pod or changing the log controls.
      follow.checked = false;
      return;
    }
    if (follow.checked && seq === logSeq && opened) timer = window.setTimeout(() => void loadLogs(), 3000);
  }

  async function loadGroups(): Promise<void> {
    groupAbort?.abort();
    const pod = selected;
    if (!pod) return;
    const seq = ++groupSeq;
    const controller = new AbortController();
    groupAbort = controller;
    groups.replaceChildren(h("p", { class: "muted small", textContent: "Taranıyor…" }));
    try {
      const r = await api<{ total: number; groups: ExceptionGroupRow[] }>(`/pods/exceptions?${q({ services: serviceOf(pod), tail: "1000" })}`, { signal: controller.signal });
      if (seq !== groupSeq) return;
      groups.replaceChildren(
        h("p", { class: "muted small", textContent: `${serviceOf(pod)}: ${r.total} kayıt, ${r.groups.length} grup` }),
        ...r.groups.map((g) => h("div", { class: "card" }, h("strong", { textContent: `${g.count}× ${g.class}` }), h("div", { class: "mono small", textContent: g.signature }), h("div", { class: "muted small", textContent: g.last ? `son: ${g.last}` : "" }))),
      );
    } catch (e) {
      if (seq === groupSeq && !stale(e)) showError(groups, e);
    }
  }

  function drawList(): void {
    summary.textContent = rows.length
      ? `${rows.length} pod · ${rows.filter((p) => p.phase !== "Running").length} Running değil · ${rows.filter((p) => p.restarts > 0).length} restart'lı`
      : "Pod yok.";
    list.replaceChildren(
      ...(rows.length
        ? rows.map((p) => {
            const b = h("button", { type: "button", class: `linkish${p.name === selected ? " active" : ""}`, textContent: `${p.name} · ${p.phase}${p.restarts ? ` · ${p.restarts} restart` : ""}` });
            b.addEventListener("click", () => select(p.name));
            return b;
          })
        : [h("p", { class: "muted pad", textContent: "Pod yok." })]),
    );
  }

  function select(pod: string): void {
    selected = pod;
    const containers = rows.find(p => p.name === pod)?.containers ?? [];
    containerSelect.replaceChildren(
      h("option", { value: "", textContent: containers.length > 1 ? "Container seçin" : "Container (varsayılan)" }),
      ...containers.map(name => h("option", { value: name, textContent: name })),
    );
    containerSelect.disabled = !containers.length;
    containerSelect.value = containers.length === 1 ? containers[0] : "";
    drawList();
    logBox.textContent = "Yükleniyor…";
    void loadLogs();
    void loadGroups();
  }

  // Applying a namespace invalidates the selected pod and every request in flight.
  async function loadPods(): Promise<void> {
    const next = ns.value.trim();
    namespace = next;
    // Invalidate and physically remove prior rows immediately, even when the
    // new namespace returns an error. They must never target the new namespace.
    selected = "";
    rows = [];
    stopAll();
    containerSelect.replaceChildren(h("option", { value: "", textContent: "Container (varsayılan)" }));
    containerSelect.disabled = true;
    logBox.textContent = "Soldan bir pod seçin.";
    groups.replaceChildren(h("p", { class: "muted small", textContent: "Exception grupları seçili pod'un servisi için gösterilir." }));
    summary.textContent = "Pod'lar yükleniyor…";
    list.replaceChildren(h("p", { class: "muted pad", textContent: "Pod'lar yükleniyor…" }));
    podAbort?.abort();
    const seq = ++podSeq;
    const controller = new AbortController();
    podAbort = controller;
    try {
      const r = await api<{ pods: PodRow[] }>(`/pods?${q({})}`, { signal: controller.signal });
      if (seq !== podSeq) return;
      rows = r.pods;
      drawList();
    } catch (e) {
      if (seq === podSeq && !stale(e)) {
        summary.textContent = "Pod listesi alınamadı.";
        showError(list, e);
      }
    }
  }

  panel.replaceChildren(
    h("div", { class: "output-toolbar" }, h("strong", { textContent: "POD LOGLARI" }), ns, reload, h("span", { class: "grow" }),
      h("label", {}, follow, "Canlı takip (3 sn)"), containerSelect, tail, close),
    summary,
    split,
  );
  reload.addEventListener("click", () => void loadPods());
  ns.addEventListener("keydown", (e) => { if (e.key === "Enter") void loadPods(); });
  follow.addEventListener("change", () => void loadLogs());
  tail.addEventListener("change", () => void loadLogs());
  containerSelect.addEventListener("change", () => {
    logBox.textContent = "Yükleniyor…";
    void loadLogs();
  });
  close.addEventListener("click", onClose);
  return (open) => {
    stopAll();
    opened = open;
    if (!open) return;
    ns.value = namespace;
    if (selected) void loadLogs();
  };
}
