// Pod logs live in the shared bottom dock: pod list | log + exception groups,
// in the same adjustable split Trace and Output use. Read-only oc commands via radar.
type PodRow = { name: string; phase: string; restarts: number | null; containers: string[]; optional_containers?: string[] };
type ExceptionGroupRow = { class: string; signature: string; count: number; last: string | null; sources: string[] };

function createPodsPanel(panel: HTMLElement, onClose: () => void): (open: boolean) => void {
  let namespace = "";
  let selected = "";
  let rows: PodRow[] = [];
  let warnings: string[] = [];
  let partial = false;
  let listError = "";
  let listRequested = false, listPending = false, logPending = false, groupPending = false;
  let timer: number | undefined;
  let opened = false;
  const ns = h("input", { type: "text", placeholder: "namespace (boş: radar varsayılanı)", ariaLabel: "Namespace" });
  const reload = h("button", { type: "button", textContent: "Pod'ları yükle" });
  const follow = h("input", { type: "checkbox", checked: true, ariaLabel: "Canlı takip" });
  const tail = h("select", { ariaLabel: "Satır sayısı" }, ...["100", "300", "1000"].map((n) => h("option", { value: n, textContent: `son ${n} satır` })));
  tail.value = "300";
  const containerSelect = h("select", { ariaLabel: "Container", disabled: true }, h("option", { value: "", textContent: "Container (varsayılan)" }));
  const retryLog = h("button", { type: "button", textContent: "Logu yenile", disabled: true });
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

  function stopSelected(): void {
    window.clearTimeout(timer);
    timer = undefined;
    logSeq++; groupSeq++;
    logAbort?.abort(); groupAbort?.abort();
  }

  function stopAll(): void {
    stopSelected();
    podSeq++;
    podAbort?.abort();
  }

  const noGroup = () => h("p", { class: "muted small", textContent: "Exception grupları seçili pod'un servisi için gösterilir." });
  const selectedRow = () => rows.find(p => p.name === selected);
  const containersOf = (p: PodRow) => [...p.containers, ...(p.optional_containers ?? [])];

  function configureContainers(row: PodRow | undefined, preferred?: string): void {
    const regular = row?.containers ?? [];
    const optional = row?.optional_containers ?? [];
    containerSelect.replaceChildren(
      h("option", { value: "", textContent: row ? "Container seçin" : "Container (varsayılan)" }),
      ...regular.map(name => h("option", { value: name, textContent: name })),
      ...optional.map(name => h("option", { value: name, textContent: `${name} (init/ephemeral)` })),
    );
    // Initial selection: a sole regular container is unambiguous even with init/ephemeral.
    // Refresh: retain an explicitly selected container only if it still exists; never
    // silently switch the destination of a previously selected or pending log.
    const available = [...regular, ...optional];
    containerSelect.value = preferred !== undefined
      ? (available.includes(preferred) ? preferred : "")
      : regular.length === 1 ? regular[0] : "";
    containerSelect.disabled = available.length === 0;
    retryLog.disabled = !containerSelect.value;
  }

  function clearSelection(): void {
    stopSelected();
    selected = "";
    logPending = false; groupPending = false;
    configureContainers(undefined);
    logBox.textContent = "Soldan bir pod seçin.";
    groups.replaceChildren(noGroup());
  }

  async function loadLogs(): Promise<void> {
    window.clearTimeout(timer);
    timer = undefined;
    logAbort?.abort();
    const pod = selected;
    const row = selectedRow();
    if (!pod || !row || !opened) return;
    const seq = ++logSeq;
    const container = containerSelect.value;
    retryLog.disabled = !container;
    if (!container || !containersOf(row).includes(container)) {
      logPending = false;
      logBox.textContent = "Logları görmek için container seçin.";
      return;
    }
    logPending = true;
    const controller = new AbortController();
    logAbort = controller;
    try {
      const r = await api<{ logs: string }>(`/pods/logs?${q({ pod, tail: tail.value, ...(container ? { container } : {}) })}`, { signal: controller.signal });
      if (seq !== logSeq) return;
      logPending = false;
      const atEnd = logBox.scrollTop + logBox.clientHeight >= logBox.scrollHeight - 20;
      logBox.textContent = r.logs || "(boş)";
      if (atEnd) logBox.scrollTop = logBox.scrollHeight;
    } catch (e) {
      if (seq !== logSeq || stale(e)) return;
      logPending = false;
      follow.checked = false;
      logBox.textContent = `Canlı takip durduruldu. Düzeltip Logu yenile ile tekrar deneyin veya Canlı takip'i yeniden açın.
${String(e)}`;
      return;
    }
    if (follow.checked && seq === logSeq && opened) timer = window.setTimeout(() => void loadLogs(), 3000);
  }

  async function loadGroups(): Promise<void> {
    groupAbort?.abort();
    const pod = selected;
    if (!pod || !opened) return;
    const seq = ++groupSeq;
    groupPending = true;
    const controller = new AbortController();
    groupAbort = controller;
    groups.replaceChildren(h("p", { class: "muted small", textContent: "Taranıyor…" }));
    try {
      const r = await api<{ total: number; groups: ExceptionGroupRow[] }>(`/pods/exceptions?${q({ services: serviceOf(pod), tail: "1000" })}`, { signal: controller.signal });
      if (seq !== groupSeq) return;
      groupPending = false;
      groups.replaceChildren(
        h("p", { class: "muted small", textContent: `${serviceOf(pod)}: ${r.total} kayıt, ${r.groups.length} grup` }),
        ...r.groups.map((g) => h("div", { class: "card" }, h("strong", { textContent: `${g.count}× ${g.class}` }), h("div", { class: "mono small", textContent: g.signature }), h("div", { class: "muted small", textContent: g.last ? `son: ${g.last}` : "" }))),
      );
    } catch (e) {
      if (seq === groupSeq && !stale(e)) {
        groupPending = false;
        showError(groups, e);
      }
    }
  }

  function drawList(): void {
    const counts = rows.length
      ? `${rows.length} pod · ${rows.filter((p) => p.phase !== "Running").length} Running değil · ${rows.filter((p) => (p.restarts ?? 0) > 0).length} restart'lı`
      : partial || listError || listPending ? "Tam pod listesi henüz doğrulanmadı." : "Pod yok.";
    summary.textContent = [
      listPending ? "Pod'lar yükleniyor…" : "",
      counts,
      listError ? `Pod listesi alınamadı; önceki liste güncel olmayabilir. ${listError}` : "",
      partial ? `Kısmi liste: ${warnings.join(" ") || "Bazı kayıtlar doğrulanamadı."}` : "",
    ].filter(Boolean).join(" · ");
    list.replaceChildren(
      ...(rows.length
        ? rows.map((p) => {
            const restarts = p.restarts === null ? " · restart bilinmiyor" : p.restarts ? ` · ${p.restarts} restart` : "";
            const b = h("button", { type: "button", class: `linkish${p.name === selected ? " active" : ""}`, textContent: `${p.name} · ${p.phase}${restarts}` });
            b.addEventListener("click", () => select(p.name));
            return b;
          })
        : [h("p", { class: "muted pad", textContent: listPending ? "Pod'lar yükleniyor…" : listError ? "Pod listesi alınamadı." : partial ? "Doğrulanabilen pod yok; liste eksik." : "Pod yok." })]),
    );
  }

  function select(pod: string): void {
    const row = rows.find(p => p.name === pod);
    if (!row) return;
    const previous = selected === pod ? containerSelect.value : undefined;
    selected = pod;
    configureContainers(row, previous);
    drawList();
    logBox.textContent = "Yükleniyor…";
    void loadLogs();
    void loadGroups();
  }

  // Only a namespace CHANGE invalidates the old list and details immediately.
  // A refresh of the same namespace keeps the visible data and active polling until
  // the new list is verified. The currently selected pod (not a captured old one)
  // is reconciled with that list, preserving selection and logs when possible.
  async function loadPods(): Promise<void> {
    const next = ns.value.trim();
    if (next !== namespace) {
      namespace = next;
      clearSelection();
      rows = [];
      warnings = [];
      partial = false;
    }
    listError = "";
    listRequested = true;
    listPending = true;
    drawList();
    podAbort?.abort();
    const seq = ++podSeq;
    const controller = new AbortController();
    podAbort = controller;
    try {
      const r = await api<{ pods: PodRow[]; complete: boolean; warnings: string[] }>(`/pods?${q({})}`, { signal: controller.signal });
      if (seq !== podSeq) return;
      rows = r.pods;
      warnings = r.warnings ?? [];
      partial = r.complete === false || warnings.length > 0;
      listPending = false;
      const row = selectedRow();
      if (selected && !row) {
        clearSelection();
      } else if (row) {
        const previous = containerSelect.value;
        configureContainers(row, previous);
        if (previous && !containerSelect.value) {
          // Invalidate old log data and in-flight responses, not the pod or service groups.
          window.clearTimeout(timer);
          timer = undefined;
          logSeq++;
          logAbort?.abort();
          logPending = false;
          logBox.textContent = "Seçilen container artık listede yok. Yeniden container seçin.";
        }
      }
      drawList();
    } catch (e) {
      if (seq === podSeq && !stale(e)) {
        listPending = false;
        listError = String(e);
        drawList();
      }
    }
  }

  panel.replaceChildren(
    h("div", { class: "output-toolbar" }, h("strong", { textContent: "POD LOGLARI" }), ns, reload, h("span", { class: "grow" }),
      h("label", {}, follow, "Canlı takip (3 sn)"), containerSelect, tail, retryLog, close),
    summary,
    split,
  );
  reload.addEventListener("click", () => void loadPods());
  ns.addEventListener("keydown", (e) => { if (e.key === "Enter") void loadPods(); });
  follow.addEventListener("change", () => {
    if (follow.checked) void loadLogs();
    else {
      window.clearTimeout(timer);
      timer = undefined;
    }
  });
  tail.addEventListener("change", () => void loadLogs());
  retryLog.addEventListener("click", () => void loadLogs());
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
    if (listPending || (listRequested && !rows.length)) void loadPods();
    if (selected && (follow.checked || logPending)) void loadLogs();
    if (selected && groupPending) void loadGroups();
  };
}
