const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const LIVE = "canli";
const STATE = { preparing: "hazırlanıyor", starting: "başlıyor", running: "çalışıyor", stopped: "durdu", failed: "hata" };

let data = { services: [], live: {}, profiles: {}, groups: {}, hidden: [], status: {} };
let profile = LIVE;
let rendered = "";
let lines = [];
let trees = {}; // servis -> feature worktree'si { found, dir, branch }
const pendingAdoptions = new Map();
let profileEpoch = 0;
let treeRequest = 0;
let sourcePreviews = {};
let previewKey = "";
let previewGeneration = 0;
let previewTask = Promise.resolve();
const unknownIdentity = () => ({kind:"unknown"});
const previewSignature = () => JSON.stringify([profile, selected().map(name => [name, members()[name], data.live[name] || ""])]);
function identityLabel(identity) {
  if (!identity || !/^[0-9a-f]{40}([0-9a-f]{24})?$/i.test(identity.commit || "")) {
    return `Kaynak bilinmiyor${identity?.reference ? ` · seçilen ${identity.reference}` : ""}`;
  }
  const sha=identity.commit.slice(0,12);
  const changes=identity.dirty === true ? "değişiklik var" : identity.dirty === false ? "değişiklik yok" : "değişiklik durumu bilinmiyor";
  if(identity.kind === "local") return `Yerel klon · ${changes} · ${sha}`;
  if(identity.kind === "feature" && identity.branch) return `Feature · ${identity.branch} · ${sha} · ${changes}`;
  if(identity.kind === "selected" && identity.reference) return `Seçili sürüm · ${identity.reference} · ${sha}`;
  return "Kaynak bilinmiyor";
}
function sourceObservation(identity, prefix) {
  const stamp=Number.isSafeInteger(identity?.observed_unix_ms) && identity.observed_unix_ms >= 0 && identity.observed_unix_ms <= 8640000000000000
    ? ` · gözlem ${new Date(identity.observed_unix_ms).toLocaleTimeString("tr-TR")}` : "";
  return `${prefix}: ${identityLabel(identity)}${stamp}`;
}
// Preview only the selected services, outside fast polling. At most two
// outstanding native requests, stale profile/version results discarded.
function loadSourcePreviews(force=false) {
  const key=previewSignature();
  if (!force && previewKey===key) return;
  const wanted=profile, names=selected();
  previewKey=key;
  sourcePreviews={};
  const generation=++previewGeneration;
  render();
  previewTask=previewTask.catch(()=>{}).then(async()=>{
    if(generation!==previewGeneration)return;
    let next=0;
    const worker=async()=>{
      while(next<names.length && generation===previewGeneration){
        const name=names[next++];
        const identity=await invoke("source_preview",{profile:wanted,service:name}).catch(unknownIdentity);
        if(generation!==previewGeneration || previewSignature()!==key)return;
        sourcePreviews[name]=identity || unknownIdentity();
        // Update only the matching label; avoid rebuilding rows and losing focus
        // as each local observation completes.
        for(const node of $("services").querySelectorAll(".source-preview")){
          if(node.dataset.service!==name)continue;
          const text=sourceObservation(sourcePreviews[name],"Seçim önizlemesi");
          node.textContent=text;
          node.title=`${text} (yalnız yerel önizleme; üretim kanıtı değil)`;
        }
      }
    };
    await Promise.all([worker(),worker()]);

  });
}
function selectProfile(name) {
  profileEpoch++;
  treeRequest++;
  profile = name;
  trees = {};
  sourcePreviews = {};
  previewKey = "";
  previewGeneration++;
}
function invalidateAdoptions(targetProfile, next) {
  for (const attempt of pendingAdoptions.values()) {
    if (attempt.profile === targetProfile && next?.[attempt.service] !== "feature") attempt.cancelled = true;
  }
}
let lastSeq = 0;
const sections = JSON.parse(localStorage.getItem("sections") || "{}"); // bölüm -> açık mı

// Log ve ayar metinleri güvenilmez veridir: her yerde textContent kullanılır.
function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function banner(message) {
  $("banner").textContent = message || "";
  $("banner").hidden = !message;
}

async function call(command, args) {
  try {
    const result = await invoke(command, args);
    banner(data.error);
    return result;
  } catch (e) {
    banner(String(e));
    throw e;
  }
}

/** Profilde kayıt yoksa canlı profil tüm servisleri içerir, yenisi hiçbirini. */
function members() {
  if (data.profiles[profile]) return data.profiles[profile];
  return profile === LIVE ? Object.fromEntries(data.services.map((s) => [s.name, "live"])) : {};
}

async function save(services, targetProfile = profile) {
  invalidateAdoptions(targetProfile, services);
  await call("save_profile", { name: targetProfile, services });
  await refresh();
  await loadTrees();
}

const busy = (status) => status && ["preparing", "starting", "running"].includes(status.state);
// status.profile is the immutable launch source, not the current log destination.
function matchesSelection(status, source, targetProfile, version, branch) {
  if (!busy(status) || status.source !== source) return false;
  if (source === "live") return (status.version || "") === (version || "");
  return status.profile === targetProfile && (!branch || !status.branch || status.branch === branch);
}
// Only pin the exact branch already verified for this selected feature row.
// Missing/blocked metadata and non-feature selections retain their old path.
function startArgs(targetProfile, name, source, tree) {
  const args = { profile: targetProfile, service: name };
  if (source === "feature" && tree?.found === true && !tree.blocked &&
      typeof tree.branch === "string" && tree.branch.length > 0) args.expect = tree.branch;
  return args;
}
const isHidden = (name) => data.hidden.includes(name);
// "off": feature profilinde işareti elle kaldırılmış.
const inProfile = (set, name) => name in set && set[name] !== "off";
// Gizli servis çalışıyorsa durdurulabilsin diye yine görünür.
const shown = (service) => !isHidden(service.name) || busy(data.status[service.name]);
/** Toplu başlatmaya girenler. */
// Profilde kalmış ama artık servis olmayan adlar (ör. libs'e taşınan) atlanır.
const selected = () => data.services.map((s) => s.name).filter((name) => inProfile(members(), name) && !isHidden(name));

function row(service) {
  const { name } = service;
  const targetProfile = profile;
  const set = members();
  const included = inProfile(set, name);
  const source = included ? set[name] : "live";
  const status = data.status[name];
  const version = data.live[name];

  const check = el("input", { type: "checkbox", checked: included, ariaLabel: `${name} profile dahil` });
  check.onchange = () => {
    const next = { ...members() };
    if (check.checked) next[name] = profile !== LIVE && (trees[name]?.found || trees[name]?.blocked) ? "feature" : "live";
    else if (profile === LIVE) delete next[name];
    else next[name] = "off";
    save(next, targetProfile);
  };

  const feature = included && source === "feature";
  const displayedTree = trees[name];
  const tree = feature ? displayedTree : undefined;
  const runsFeature = busy(status) && status.source === "feature";
  const branch = tree?.found ? tree.branch : undefined;

  // Canlı profilde düğme sürümü seçtirir, feature profilinde Canlı/Feature değiştirir.
  const live = version || "Yerel klon";
  const pick = el("button", {
    className: `pick ${source === "feature" ? "feature" : ""}`,
    textContent: profile === LIVE ? live : source === "feature" ? branch || "Feature" : live,
    title: profile === LIVE ? `${live} (sürüm seçmek için tıkla)` : `${source === "feature" ? branch || "Feature" : live} (Canlı / Feature değiştir)`,
  });
  pick.onclick = async () => {
    if (targetProfile === LIVE) return openVersions(name);
    const nextSource = source === "feature" ? "live" : "feature";
    // Capture the displayed selection before the asynchronous profile save.
    const args = startArgs(targetProfile, name, nextSource, displayedTree);
    await save({ ...members(), [name]: nextSource }, targetProfile);
    // Çalışıyorsa yeni kaynaktan aynı portta yeniden başlat. Profil değişse bile
    // tıklamanın ait olduğu işi kullan.
    if (busy(status)) await call("start", args);
  };

  const blocked = tree?.blocked;
  const canAdopt = !!blocked && tree?.adoption_available === true && !busy(status);
  const adoptionKey = JSON.stringify([targetProfile, name]);
  const adoptionPending = pendingAdoptions.has(adoptionKey);
  const missing = tree && !tree.found && !busy(status);

  // Çalışan kaynak, bu profilin istediğinden farklıysa (ör. Canlı'da başka bir feature) açıkça yazılır.
  const other = busy(status) && !matchesSelection(status, feature ? "feature" : "live", targetProfile, version, branch);

  let detail = status ? STATE[status.state] : "kapalı";
  if (status?.detail) detail += ` · ${status.detail}`;
  if (other) detail += " · seçimden farklı (↻ seçimle başlatır)";
  else if (status?.state === "running" && feature && runsFeature && (!branch || !status.branch))
    detail += " · çalışan branch eşleşmesi bilinmiyor";
  if (blocked) detail += ` · ${blocked}`;
  else if (missing) detail += ` · worktree yok: ${tree.dir}`;
  const before = included ? (sourcePreviews[name] ? sourceObservation(sourcePreviews[name], "Seçim önizlemesi") : "Seçim önizlemesi bekleniyor · kaynak bilinmiyor") : "Seçilmedi";
  const sourceLabel=el("span", { className: "source-preview", textContent: before, title: `${before} (yalnız yerel önizleme; üretim kanıtı değil)` });
  sourceLabel.dataset.service=name;
  // Hangi feature'ın çalıştığı ayrı etiketle gösterilir.
  const logContext = status?.log_profile && status.log_profile !== status.profile ? ` · Log bağlamı: ${status.log_profile}` : "";
  const badge = runsFeature
    ? el("span", { className: "badge", textContent: status.profile, title: `Başlatma profili: ${status.profile}${logContext}` })
    : busy(status) ? el("span", { className: "badge", textContent: status.identity?.kind === "local" ? "Yerel klon" : status.identity?.kind === "selected" ? "Seçili sürüm" : "Bilinmiyor", title: `${identityLabel(status.identity)}${logContext}` }) : "";

  const action = el("button", { textContent: canAdopt ? (adoptionPending ? "doğrulanıyor…" : "Worktree doğrula") : blocked && !busy(status) ? "Doğrulama gerekli" : missing ? "Worktree aç" : busy(status) ? "Durdur" : "Başlat", disabled: adoptionPending || (!!blocked && !canAdopt && !busy(status)) });
  action.onclick = async () => {
    if (canAdopt) {
      if (pendingAdoptions.has(adoptionKey)) return;
      const attempt = { profile: targetProfile, service: name, epoch: profileEpoch, cancelled: false };
      pendingAdoptions.set(adoptionKey, attempt);
      // Polling may replace the DOM row without changing the user's target.
      // Explicit navigation (even away and back) or source/status changes
      // invalidate the attempt; the native operation rechecks exact Git identity.
      const selectedStill = () => pendingAdoptions.get(adoptionKey) === attempt && !attempt.cancelled &&
        attempt.epoch === profileEpoch && profile === targetProfile && members()[name] === "feature" &&
        !busy(data.status[name]);
      action.disabled = true;
      action.textContent = "doğrulanıyor…";
      try {
        const candidate = await call("inspect_worktree_adoption", { profile: targetProfile, service: name });
        if (!selectedStill()) return;
        if (candidate.profile !== targetProfile || candidate.service !== name || candidate.skip || !candidate.branch || !candidate.path) {
          banner("Seçili worktree doğrulanamadı; hiçbir kayıt yazılmadı.");
          return;
        }
        if (!confirm(`${targetProfile} / ${name}
Branch: ${candidate.branch}
Yol: ${candidate.path}
Repo: ${candidate.repository || "bilinmiyor"}
Bu mevcut worktree kaydedilsin mi? Kod veya branch değişmez; canlı tabanı kanıtlanmış sayılmaz.`)) return;
        if (!selectedStill()) return;
        await call("adopt_selected_worktree", { profile: targetProfile, service: name,
          branch: candidate.branch, path: candidate.path, repository: candidate.repository ?? null });
        await loadTrees();
      } catch (_) {
        // The banner shows the native failure. Never fall back to another tree.
      } finally {
        if (pendingAdoptions.get(adoptionKey) === attempt) pendingAdoptions.delete(adoptionKey);
        render();
      }
      return;
    }
    if (missing) {
      action.disabled = true;
      action.textContent = "açılıyor…";
      await call("prepare_worktree", { profile: targetProfile, service: name }).catch(() => {});
      render(); // başarısızsa düğme geri gelsin
      return loadTrees();
    }
    await call(busy(status) ? "stop" : "start", busy(status) ? { service: name } : startArgs(targetProfile, name, source, tree));
    refresh();
  };
  const restart = el("button", { disabled: !!blocked, textContent: "↻", title: other ? "Bu profilin seçimiyle yeniden başlat" : "Yeniden başlat", ariaLabel: `${name} yeniden başlat`, hidden: !busy(status) });
  restart.onclick = async () => {
    await call("start", startArgs(targetProfile, name, source, tree));
    refresh();
  };

  let free = "";
  if (status?.blocked_by?.length && status.state === "failed") {
    const who = status.blocked_by.map((o) => `${o.name} (${o.pid})`).join(", ");
    free = el("button", { className: "danger", textContent: "Portu boşalt", title: `Kapatılacak: ${who}` });
    free.onclick = async () => {
      if (!confirm(`${service.port} portunu tutan süreç kapatılsın mı?\n${who}`)) return;
      await call("free_port_and_start", { profile: targetProfile, service: name });
      refresh();
    };
  }

  const title = el("button", { className: "ghost name", textContent: name, title: `${name}: yalnız bunun loglarını göster` });
  title.onclick = () => filterLogs($("serviceFilter").value === name ? "" : name);

  // Gruplu görünümde seçili olmamak servisi geri plana atmaz.
  const dim = !included && !busy(status) && !(profile === LIVE && Object.keys(data.groups).length);

  return el("div", { className: `row ${status?.state || ""} ${dim ? "off" : ""} ${other ? "other" : ""}` },
    check,
    el("span", { className: "dot" }),
    title,
    pick,
    el("span", { className: "muted", textContent: service.port }),
    el("span", { className: "state" },
      sourceLabel,
      el("span", { className: "run-detail" }, badge, el("span", { textContent: detail, title: tree?.found ? `${detail}\n${tree.dir}` : detail }),
        ...(busy(status) ? [el("span", { className: "running-source", textContent: sourceObservation(status.identity, "Başlatılan kaynak"), title: "Başlangıçtaki Git gözlemi; artifact veya üretim kanıtı değildir." })] : []))),
    el("span", { className: "acts" }, free, restart, action));
}

async function startMany(names) {
  const targetProfile = profile;
  const selection = {...members()};
  const branches = {...trees};
  const versions = {...data.live};
  for (const name of names) {
    const status = data.status[name];
    const source = selection[name] === "feature" ? "feature" : "live";
    if (matchesSelection(status, source, targetProfile, versions[name], branches[name]?.branch)) continue;
    await call("start", startArgs(targetProfile, name, source, branches[name])).catch(() => {});
  }
  refresh();
}
async function stopMany(names) {
  await Promise.all(names.map((service) => call("stop", { service })));
  refresh();
}

/** Açılıp kapanabilen bölüm: başlık, düğmeler ve satırlar. Arama varken hep açık. */
function section(key, label, services, actions = []) {
  // "Diğer servisler" açılana kadar kapalı durur.
  const open = Boolean($("serviceSearch").value.trim()) || (sections[key] ?? key !== "others");
  const toggle = el("button", { className: "ghost toggle", textContent: `${open ? "▾" : "▸"} ${label} (${services.length})`, ariaExpanded: String(open) });
  toggle.onclick = () => {
    sections[key] = !open;
    localStorage.setItem("sections", JSON.stringify(sections));
    render();
  };
  return [el("div", { className: "group" }, toggle, el("span", { className: "grow" }), ...actions), ...(open ? services.map(row) : [])];
}

/** Canlı'da gruplar (varsa), yoksa seçililer üstte ve diğerleri ayrı bölümde. */
function serviceList() {
  const query = $("serviceSearch").value.trim().toLowerCase();
  const match = (s) => s.name.toLowerCase().includes(query);
  const found = data.services.filter((s) => shown(s) && match(s));
  const hidden = data.services.filter((s) => !shown(s)).length;
  const note = [];
  if (hidden) {
    const button = el("button", { className: "ghost muted", textContent: `${hidden} servis gizli · göster / düzenle` });
    button.onclick = openLayout;
    note.push(button);
  }

  const groups = profile === LIVE ? Object.entries(data.groups) : [];
  if (groups.length) {
    const sections = groups.flatMap(([group, names]) => {
      const inside = found.filter((s) => names.includes(s.name));
      if (query && !inside.length) return [];
      // Düğmeler arama süzgecinden bağımsız, grubun tamamına işler.
      const all = data.services.filter((s) => names.includes(s.name) && !isHidden(s.name)).map((s) => s.name);
      const running = names.filter((name) => busy(data.status[name]));
      const stop = el("button", { textContent: "Grubu durdur", disabled: !running.length });
      stop.onclick = () => stopMany(running);
      const start = el("button", { className: "primary", textContent: "Grubu başlat", disabled: !all.length });
      start.onclick = () => startMany(all);
      return section(`group:${group}`, group, inside, [stop, start]);
    });
    const rest = found.filter((s) => !groups.some(([, names]) => names.includes(s.name)));
    return [...sections, ...(rest.length ? section("rest", "Grupsuz", rest) : []), ...note];
  }

  const set = members();
  // Çalışan servis kapalı bölümde gözden kaybolmasın.
  const top = (s) => inProfile(set, s.name) || busy(data.status[s.name]);
  const chosen = found.filter(top);
  const others = found.filter((s) => !top(s));
  return [...chosen.map(row), ...libraries(), ...(others.length ? section("others", "Diğer servisler", others) : []), ...note];
}

/** Feature profilinde worktree'si olan kütüphaneler. */
function libraries() {
  const names = Object.keys(trees).filter((n) => (trees[n].found || trees[n].blocked) && !data.services.some((s) => s.name === n));
  if (profile === LIVE || !names.length) return [];
  return [el("div", { className: "section", textContent: "Servislerden önce build edilecek kütüphaneler" }),
    ...names.map((name) => el("div", { className: "row" },
      el("span"), el("span", { className: "dot" }), el("span", { className: "name", textContent: name }),
      el("span"), el("span"),
      el("span", { className: "state", textContent: trees[name].blocked || `⎇ ${trees[name].branch || ""}`, title: trees[name].dir })))];
}

async function loadTrees() {
  const wanted = profile;
  const epoch = profileEpoch;
  const request = ++treeRequest;
  const current = () => wanted === profile && epoch === profileEpoch && request === treeRequest;
  const found = wanted === LIVE ? {} : await invoke("worktrees", { profile: wanted }).catch((e) => { if (current()) banner(String(e)); return null; });
  if (!current() || found === null || JSON.stringify(found) === JSON.stringify(trees)) return;
  trees = found;
  render();
  loadSourcePreviews(true);
}

// Profil adı Jira anahtarına benziyorsa (PROJ-123) üzerine gelince task özeti açılır.
const issues = new Map(); // anahtar -> söz (oturum içi önbellek; asıl önbellek pist tarafında)
const JIRA_KEY = /^[A-Z][A-Z0-9_]+-\d+$/;
let tip = null;
let tipTimer = 0;

function hideTip() {
  clearTimeout(tipTimer);
  tip?.remove();
  tip = null;
}

function tipBody(issue) {
  const meta = [issue.type, issue.status, issue.priority, issue.assignee].filter(Boolean).join(" · ");
  return [
    el("strong", { textContent: issue.summary || issue.key }),
    el("div", { className: "muted", textContent: meta || "—" }),
    ...(issue.stale ? [el("div", { className: "muted", textContent: "Eski kayıt: Jira'ya ulaşılamadı." })] : []),
  ];
}

function hoverIssue(button, key) {
  if (!JIRA_KEY.test(key)) return;
  button.onmouseenter = () => {
    clearTimeout(tipTimer);
    tipTimer = setTimeout(async () => {
      if (!issues.has(key)) issues.set(key, invoke("jira_issue", { key }));
      const pending = issues.get(key);
      hideTip();
      const box = el("div", { className: "tip", role: "tooltip" }, el("span", { className: "muted", textContent: "Yükleniyor…" }));
      const rect = button.getBoundingClientRect();
      box.style.left = `${rect.right + 8}px`;
      box.style.top = `${rect.top}px`;
      document.body.append(box);
      tip = box;
      try {
        box.replaceChildren(...tipBody(await pending));
      } catch (e) {
        issues.delete(key); // hata önbelleğe alınmaz, sonraki hover tekrar dener
        box.replaceChildren(el("span", { className: "muted", textContent: String(e) }));
      }
    }, 300);
  };
  button.onmouseleave = hideTip;
}

function render() {
  hideTip();
  const names = [...new Set([LIVE, ...Object.keys(data.profiles), profile])];
  $("profiles").replaceChildren(...names.map((name) => {
    const button = el("button", { className: `ghost ${name === profile ? "active" : ""}`, textContent: name === LIVE ? "Canlı" : name });
    if (name !== LIVE) hoverIssue(button, name);
    button.onclick = () => { selectProfile(name); render(); loadTrees(); loadSourcePreviews(); };
    return button;
  }));
  $("title").textContent = profile === LIVE ? "Canlı" : profile;
  $("deleteProfile").hidden = profile === LIVE || !data.profiles[profile];
  $("services").replaceChildren(...(data.services.length
    ? serviceList()
    : [el("p", { className: "muted", textContent: "Henüz servis yok. Ayarlar'da repo yolunu yazıp Repoları tara." })]));

  const count = selected().length;
  $("startAll").textContent = `Seçilenleri başlat (${count})`;
  $("startAll").disabled = !count;

  const filter = $("serviceFilter");
  const chosen = filter.value;
  filter.replaceChildren(el("option", { value: "", textContent: "Tüm servisler" }),
    ...data.services.filter(shown).map((s) => el("option", { value: s.name, textContent: s.name })));
  filter.value = data.services.some((s) => s.name === chosen && shown(s)) ? chosen : "";
  // A service may disappear after a snapshot refresh. Its now-reset filter
  // must redraw retained rows, not leave a narrower stale view behind.
  if (filter.value !== chosen) draw(lines, true);
}

async function refresh() {
  const next = await invoke("snapshot").catch((e) => { banner(String(e)); return null; });
  if (!next) return;
  const json = JSON.stringify(next);
  if (json === rendered) return; // değişmediyse çizme: tıklama kaybolmasın
  if (next.error !== data.error) banner(next.error);
  rendered = json;
  for (const attempt of pendingAdoptions.values()) {
    if (next.profiles[attempt.profile]?.[attempt.service] !== "feature" || busy(next.status[attempt.service])) attempt.cancelled = true;
  }
  data = next;
  render();
  loadSourcePreviews();
}

function logVisibility() {
  const service = $("serviceFilter").value;
  const text = $("search").value.toLowerCase();
  const errorsOnly = $("errorsOnly").ariaPressed === "true";
  if (!service && !text && !errorsOnly) return null;
  return (line) => {
    if (service && line.service !== service) return false;
    if (errorsOnly && line.level !== "ERROR" && line.level !== "FATAL") return false;
    return !text || line.text.toLowerCase().includes(text);
  };
}

// Framework satırları aynı servisin kesintisiz blokları olarak katlanır;
// kendi kodumuz, hata başlığı ve "Caused by" daima ayrı satır kalır.
const FRAME = /^\s+(at (java\.|javax\.|jakarta\.|jdk\.|sun\.|org\.springframework|org\.apache|org\.hibernate)|\.\.\. \d+ )/;
const LOG_RENDER_LIMIT = 3000;
const LOG_HISTORY_LIMIT = 6000;
let displayedLogCount = 0;
let missedLogCount = 0; // native polling skipped earlier sequence numbers
let evictedLogCount = 0; // received, then dropped from the browser history
const logCount = new Intl.NumberFormat("tr-TR");
function updateLogWindowStatus(matches) {
  const status = $("logWindowStatus");
  const notes = [];
  if (missedLogCount) notes.push(`Canlı akışta ${logCount.format(missedLogCount)} satır alınamadı`);
  if (evictedLogCount) notes.push(`${logCount.format(evictedLogCount)} eski satır tampon dışında`);
  // Filtering searches retained rows, while the DOM only renders the latest
  // 3000 matches. Count the hidden matches only if that limit can be exceeded.
  if (lines.length > LOG_RENDER_LIMIT && displayedLogCount === LOG_RENDER_LIMIT) {
    const extra = (matches ? lines.reduce((count, line) => count + Number(matches(line)), 0) : lines.length) - displayedLogCount;
    if (extra > 0) notes.push(`Son ${logCount.format(LOG_RENDER_LIMIT)} eşleşme gösteriliyor (${logCount.format(extra)} daha tamponda)`);
  }
  const text = notes.join(" · ");
  if (status.textContent !== text) status.textContent = text;
  status.hidden = !text;
}
const expandedFrames = new Set(); // seq: filtre değişince açılmış satırları hatırla
const logLine = (line) =>
  el("div", { className: `log-line ${line.level} ${FRAME.test(line.text) ? "frame" : ""} ${line.text.startsWith("Caused by") ? "cause" : ""}` },
    el("b", { textContent: `${line.service} ` }), line.text);

function frameLabel(group) {
  const body = group.lastElementChild;
  group.firstElementChild.textContent = `⋯ ${body.childElementCount} framework satırı · ${group.dataset.service}`;
}

function frameGroup(line) {
  const group = el("details", { className: "frame-group", open: expandedFrames.has(line.seq) },
    el("summary", { title: "Framework satırlarını göster / gizle" }),
    el("div", { className: "frame-lines" }));
  group.dataset.service = line.service;
  group.addEventListener("toggle", () => {
    if (!group.isConnected) return;
    for (const row of group.lastElementChild.children) {
      const seq = Number(row.dataset.seq);
      if (group.open) expandedFrames.add(seq);
      else expandedFrames.delete(seq);
    }
  });
  return group;
}

function appendLogRows(log, added) {
  // Arama eşleşmeleri her zaman doğrudan görünür: kullanıcı bir eşleşmeyi
  // incelemek için gizli grubun nerede olduğunu tahmin etmek zorunda kalmaz.
  const searching = Boolean($("search").value);
  const fragment = document.createDocumentFragment();
  let tail = log.lastElementChild;
  for (const line of added) {
    const row = logLine(line);
    row.dataset.seq = line.seq;
    if (FRAME.test(line.text) && !searching) {
      if (!tail?.matches(".frame-group") || tail.dataset.service !== line.service || Number(tail.dataset.lastSeq) + 1 !== line.seq) {
        tail = frameGroup(line);
        fragment.append(tail);
      }
      const alreadyExpanded = expandedFrames.has(line.seq);
      tail.lastElementChild.append(row);
      tail.dataset.lastSeq = line.seq;
      if (alreadyExpanded) tail.open = true;
      if (tail.open) expandedFrames.add(line.seq);
      frameLabel(tail);
    } else {
      fragment.append(row);
      tail = row;
    }
    displayedLogCount++;
  }
  log.append(fragment);
}

function draw(added, reset) {
  const log = $("log");
  const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 40;
  if (reset) {
    // Capture even a just-clicked group whose native toggle event hasn't fired yet.
    for (const group of log.querySelectorAll(".frame-group")) {
      for (const row of group.lastElementChild.children) {
        const seq = Number(row.dataset.seq);
        if (group.open) expandedFrames.add(seq);
        else expandedFrames.delete(seq);
      }
    }
    log.replaceChildren();
    displayedLogCount = 0;
  }
  // A large polling batch need not allocate thousands of soon-to-be-trimmed rows.
  const matches = logVisibility();
  appendLogRows(log, (matches ? added.filter(matches) : added).slice(-LOG_RENDER_LIMIT));

  // Limit RAW rows, not folded DOM groups. If the oldest group straddles the
  // limit, trim its oldest rows and update its count rather than losing the group.
  const oldestSeq = lines[0]?.seq ?? Infinity;
  while (log.firstElementChild) {
    const first = log.firstElementChild;
    const group = first.matches(".frame-group");
    const row = group ? first.lastElementChild.firstElementChild : first;
    if (displayedLogCount <= LOG_RENDER_LIMIT && Number(row.dataset.seq) >= oldestSeq) break;
    row.remove();
    displayedLogCount--;
    if (group) {
      if (first.lastElementChild.childElementCount) frameLabel(first);
      else first.remove();
    }
  }
  for (const seq of expandedFrames) if (seq < oldestSeq) expandedFrames.delete(seq);
  updateLogWindowStatus(matches);
  if (atEnd || reset) log.scrollTop = log.scrollHeight;
}

function filterLogs(service) {
  $("serviceFilter").value = service;
  draw(lines, true);
}
$("log").onclick = (event) => {
  if (event.target.tagName !== "B") return;
  const service = event.target.textContent.trim();
  filterLogs($("serviceFilter").value === service ? "" : service);
};
$("log").onscroll = () => {
  const log = $("log");
  $("toBottom").hidden = log.scrollHeight - log.scrollTop - log.clientHeight < 40;
};
$("toBottom").onclick = () => ($("log").scrollTop = $("log").scrollHeight);

$("serviceSearch").oninput = () => render();

function resizeServices(height) {
  const fitted = Math.max(90, Math.min(height, window.innerHeight - 220));
  $("services").style.height = `${fitted}px`;
  localStorage.setItem("split", fitted);
}
$("split").onpointerdown = (down) => {
  const split = $("split");
  const from = $("services").offsetHeight;
  split.setPointerCapture(down.pointerId);
  split.onpointermove = (move) => resizeServices(from + move.clientY - down.clientY);
  split.onlostpointercapture = () => (split.onpointermove = null);
};
$("split").onkeydown = (event) => {
  const step = { ArrowUp: -40, ArrowDown: 40 }[event.key];
  if (!step) return;
  event.preventDefault();
  resizeServices($("services").offsetHeight + step);
};
if (localStorage.getItem("split")) resizeServices(Number(localStorage.getItem("split")));

async function pull() {
  const added = await invoke("lines", { after: lastSeq }).catch(() => []);
  if (!added.length) return;
  // The native runner returns at most 3000 newest rows. Sequence gaps mark
  // omitted UI records, not lost disk data, and cannot be searched locally.
  missedLogCount += Math.max(0, added[0].seq - lastSeq - 1);
  lastSeq = added[added.length - 1].seq;
  evictedLogCount += Math.max(0, lines.length + added.length - LOG_HISTORY_LIMIT);
  lines = lines.concat(added).slice(-LOG_HISTORY_LIMIT);
  draw(added, false);
}

$("serviceFilter").onchange = $("search").oninput = () => draw(lines, true);
$("errorsOnly").onclick = () => {
  $("errorsOnly").ariaPressed = String($("errorsOnly").ariaPressed !== "true");
  draw(lines, true);
};
$("clear").onclick = () => {
  lines = [];
  missedLogCount = 0;
  evictedLogCount = 0;
  draw(lines, true);
};
$("copyLogs").onclick = async () => {
  // The DOM contains all rendered raw rows, even when folded; exclude labels.
  const text = Array.from($("log").querySelectorAll(".log-line"), (row) => row.textContent).join("\n");
  if (!text) return;
  await copyText(text, $("copyLogs"), "Kopyala");
};
$("refreshSources").onclick = () => loadSourcePreviews(true);
$("copySources").onclick = async () => {
  const rows=Object.entries(data.status).filter(([,status])=>busy(status)).map(([name,status])=>{
    const id=status.identity;
    return `${name} · ${status.profile} · ${STATE[status.state]} · ${sourceObservation(id,"Başlatılan kaynak")}${id?.commit ? ` · HEAD ${id.commit}` : ""}`;
  });
  const text=["Pist · başlangıçtaki yerel kaynak gözlemi (derlenen içerik/üretim kanıtı değildir)",...(rows.length?rows:["Çalışan kaynak yok."])].join("\n");
  await copyText(text,$("copySources"),"Kaynak özeti kopyala");
};
async function copyText(text, button, label) {
  try {
    if (!navigator.clipboard) throw new Error("Clipboard unavailable");
    await navigator.clipboard.writeText(text);
  } catch {
    // Some embedded WebViews do not expose Clipboard API; keep the fallback
    // scoped to this user click and restore focus after selecting the copy buffer.
    const buffer = el("textarea", { value: text, readOnly: true, className: "copy-buffer", ariaLabel: "Kopyalanacak metin" });
    document.body.append(buffer);
    buffer.select();
    let copied = false;
    try { copied = document.execCommand("copy"); }
    catch { /* show a normal failure message below */ }
    finally { buffer.remove(); button.focus(); }
    if (!copied) return banner("Kopyalama başarısız. Metni seçerek kopyalayabilirsiniz.");
  }
  button.textContent = "Kopyalandı";
  setTimeout(() => { button.textContent = label; }, 1500);
}

$("newProfile").onsubmit = async (event) => {
  event.preventDefault();
  const name = $("newName").value.trim();
  if (!name) return;
  if (!data.profiles[name]) await call("save_profile", { name, services: {} });
  selectProfile(name);
  $("newName").value = "";
  rendered = "";
  await refresh();
};
/** Yanlış tıklamaya karşı ikinci tıklama ister. */
function confirmed(button) {
  if (button.textContent === "Emin misin?") return true;
  const label = button.textContent;
  button.textContent = "Emin misin?";
  setTimeout(() => (button.textContent = label), 3000);
  return false;
}
$("deleteProfile").onclick = async () => {
  const button = $("deleteProfile");
  if (!confirmed(button)) return;
  button.textContent = "Profili sil";
  await call("delete_profile", { name: profile });
  selectProfile(LIVE);
  rendered = "";
  await refresh();
};

$("startAll").onclick = () => startMany(selected());
$("stopAll").onclick = () => stopMany(Object.keys(data.status));

// Keep the first/focused service responsive without starting one git process
// per row on constrained Windows desktops. A replaced/closed view drops queued
// work, while in-flight reads settle before a new batch or fetch starts.
const VERSION_WORKERS = 3;
let versionGeneration = 0;
let versionLoad = Promise.resolve();
let versionFetching = false;
function versionRows(focus) {
  const generation = ++versionGeneration;
  const tasks = [];
  const set = members();
  const ordered = data.services.filter(shown).sort((a, b) => inProfile(set, b.name) - inProfile(set, a.name));
  const rows = ordered.map((service) => {
    const saved = data.live[service.name] || "";
    const select = el("select", { ariaLabel: `${service.name} canlı sürümü` },
      el("option", { value: saved, textContent: saved || "Yükleniyor…" }));
    const note = el("span", { textContent: service.name });
    tasks.push({ name: service.name, run: async () => {
      try {
        const versions = await invoke("versions", { service: service.name });
        if (generation !== versionGeneration || !$("versions").open) return;
        const all = saved && !versions.includes(saved) ? [saved, ...versions] : versions;
        select.replaceChildren(el("option", { value: "", textContent: "Repodaki açık hali" }),
          ...all.map((v) => el("option", { value: v, textContent: v })));
        select.value = saved;
        if (service.name === focus) select.focus();
        if (!versions.length) note.textContent = `${service.name}: filtreye uyan tag/branch yok`;
      } catch (e) {
        if (generation !== versionGeneration || !$("versions").open) return;
        note.textContent = `${service.name}: ${e}`;
        select.replaceChildren(el("option", { value: saved, textContent: saved || "Alınamadı" }));
      }
    } });
    select.onchange = async () => {
      await invoke("set_live", { service: service.name, version: select.value })
        .catch((e) => (note.textContent = `${service.name}: ${e}`));
      refresh();
    };
    return el("div", { className: "version" }, note, select);
  });
  $("versionRows").replaceChildren(...(rows.length ? rows
    : [el("p", { textContent: "Henüz servis yok." })]));
  // Prioritize the service the user clicked without changing visible ordering.
  tasks.sort((a, b) => Number(b.name === focus) - Number(a.name === focus));
  versionLoad = versionLoad.then(async () => {
    let next = 0;
    const worker = async () => {
      while (generation === versionGeneration && $("versions").open && next < tasks.length) {
        await tasks[next++].run();
      }
    };
    await Promise.all(Array.from({ length: Math.min(VERSION_WORKERS, tasks.length) }, worker));
  });
  return versionLoad;
}
function openVersions(focus) {
  if (!versionFetching) $("fetchResult").textContent = "";
  if (!$("versions").open) $("versions").showModal();
  if (!versionFetching) versionRows(focus);
}
$("versions").addEventListener("close", () => {
  if (!$("versions").open) ++versionGeneration;
});
$("openVersions").onclick = () => openVersions();
$("fetch").onclick = async () => {
  if (versionFetching) return;
  versionFetching = true;
  $("fetch").disabled = true;
  ++versionGeneration;
  $("versionRows").querySelectorAll("select").forEach(select => { select.disabled = true; });
  $("fetchResult").textContent = "Alınıyor…";
  try {
    // Stop queued reads and wait for the current bounded batch to finish.
    await versionLoad;
    const failed = await invoke("fetch");
    $("fetchResult").textContent = failed.length ? failed.join(" | ") : "Güncel";
  } catch (e) {
    $("fetchResult").textContent = String(e);
  } finally {
    versionFetching = false;
    $("fetch").disabled = false;
    if ($("versions").open) versionRows();
  }
};

async function saveLayout(groups, hidden) {
  try {
    await invoke("save_layout", { groups, hidden });
    $("layoutResult").textContent = "";
  } catch (e) {
    $("layoutResult").textContent = String(e);
  }
  await refresh();
  layoutRows();
}
const toggled = (list, name, on) => (on ? [...new Set([...list, name])] : list.filter((n) => n !== name));

function layoutRows() {
  const groups = Object.keys(data.groups);
  const box = (checked, label, change) => {
    const input = el("input", { type: "checkbox", checked, ariaLabel: label });
    input.onchange = () => change(input.checked);
    return el("td", {}, input);
  };
  const head = groups.map((group) => {
    const remove = el("button", { className: "ghost danger", textContent: "×", title: `${group} grubunu sil` });
    remove.onclick = () => {
      if (!confirmed(remove)) return;
      const next = { ...data.groups };
      delete next[group];
      saveLayout(next, data.hidden);
    };
    return el("th", {}, group, remove);
  });
  const rows = data.services.map(({ name }) => el("tr", {},
    el("td", { textContent: name }),
    box(!isHidden(name), `${name} göster`, (on) => saveLayout(data.groups, toggled(data.hidden, name, !on))),
    ...groups.map((group) => box(data.groups[group].includes(name), `${name}, ${group} grubunda`,
      (on) => saveLayout({ ...data.groups, [group]: toggled(data.groups[group], name, on) }, data.hidden)))));
  $("layoutRows").replaceChildren(el("table", {},
    el("thead", {}, el("tr", {}, el("th", { textContent: "Servis" }), el("th", { textContent: "Göster" }), ...head)),
    el("tbody", {}, ...rows)));
}
function openLayout() {
  $("layoutResult").textContent = "";
  $("layout").showModal();
  layoutRows();
}
$("openLayout").onclick = openLayout;
$("newGroup").onsubmit = async (event) => {
  event.preventDefault();
  const name = $("groupName").value.trim();
  if (!name) return;
  $("groupName").value = "";
  if (!data.groups[name]) await saveLayout({ ...data.groups, [name]: [] }, data.hidden);
};

// Ayarlar: pist.toml form (VS Code ayarları gibi) veya dosya olarak düzenlenir.
// Form değerleri dosyaya işlenirken yorumlar ve dokunulmayan satırlar korunur.
const FIELDS = {
  general: [
    ["workspace", "Çalışma klasörü", "Feature worktree'leri <workspace>/.worktrees altında aranır ve açılır."],
    ["repos", "Repo klasörü", "Ana klonların klasörü. Boşsa <workspace>/repos. Repoları tara buraya bakar."],
    ["java", "Java", "Servisleri çalıştıran ve build eden java. Boşsa PATH'teki java."],
    ["maven_repo", "Maven deposu", "Ortak Maven deposu. Boşsa ~/.m2/repository."],
  ],
  worktree: [
    ["base", "Base", "Yeni branch'in çıkacağı yer, ör. origin/develop. Boşsa origin/HEAD."],
    ["branch", "Branch adı", "{profile} profil adıyla değişir. Boşsa feature/{profile}. Adında profil geçen branch varsa o kullanılır."],
  ],
  versions: [
    ["prefix", "Önek", "Canlı sürümler listesinde yalnız bununla başlayan tag ve branch'ler, ör. release/*."],
    ["sort", "Sıralama", "Yeniden eskiye veya eskiden yeniye.", ["", "newest", "oldest"]],
  ],
  service: [
    ["port", "Port", "Servisin portu; iki servis aynı portu kullanamaz.", "number"],
    ["repo", "Repo", "Klasör adı servis adından farklıysa ana klonun yolu."],
    ["build", "Build komutu", "Boşsa mvn -q -DskipTests package. run varsa yalnız node_modules yokken çalışır."],
    ["jar_dir", "Jar klasörü", "Jar'ın oluştuğu klasör (repoya göre). Boşsa target."],
    ["java", "Java", "Bu servise özel java; build de bu JDK ile yapılır."],
    ["run", "Çalıştırma komutu", "Yazılırsa servis jar değildir (ör. frontend). {port} kullanılabilir."],
    ["base", "Worktree base", "Bu reponun worktree base'i; genel ayarı ezer."],
    ["vmoptions", "vmoptions dosyası", "~/.pist'e göre. Boşsa vm/<servis>.vmoptions."],
    ["env", "Ortam değişkenleri", "Satır başına AD=değer. {port} servisin portuyla değişir.", "env"],
  ],
  lib: [
    ["repo", "Repo", "Ana klonun yolu. Boşsa <repos>/<ad>."],
    ["build", "Build komutu", "Boşsa mvn -q -DskipTests install."],
    ["base", "Worktree base", "Bu reponun worktree base'i; genel ayarı ezer."],
  ],
};
let formValues = null; // form açıkken pist.toml'un değerleri
let vmModel = null;
let settingsDocument = null;
let settingsTarget = "";
let fileText = ""; // Raw bytes decoded by backend; textarea itself normalizes CRLF.
let settingsDirty = false;
let settingsBusy = false;
const settingsViewKey = () => $("target").value ? "vmoptionsView" : "settingsView";
const isForm = () => localStorage.getItem(settingsViewKey()) !== "file";
const markSettingsDirty = () => { settingsDirty = true; $("saveResult").textContent = "Kaydedilmemiş değişiklikler"; };
function setFile(text) { fileText = text; $("content").value = text; }
function currentFile() { return PistVmOptions.rawEdit(fileText, $("content").value); }
function showFileInfo() {
  $("settingsFileInfo").replaceChildren(...(settingsDocument ? [el("code", { textContent: settingsDocument.path }),
    settingsDocument.exists ? " · Yerel dosya" : " · Dosya yok; Kaydet oluşturur"] : []));
}
function setSettingsBusy(on) {
  settingsBusy = on;
  for (const id of ["target", "reloadSettings", "viewForm", "viewFile"]) $(id).disabled = on;
  $("save").disabled = on || !settingsDocument;
  $("scan").hidden = Boolean($("target").value);
  $("scan").disabled = on || !settingsDocument;
  $("form").inert = on;
  $("content").disabled = on || !settingsDocument;
}
$("content").addEventListener("input", markSettingsDirty);
$("form").addEventListener("input", markSettingsDirty);
$("form").addEventListener("change", markSettingsDirty);
$("form").addEventListener("click", (e) => { if (e.target.closest("button")) markSettingsDirty(); });
const discardSettings = () => !settingsDirty || confirm("Kaydedilmemiş ayar değişiklikleri var. Kaydetmeden devam edilsin mi?");

/** Boş alan anahtarı siler. */
function setValue(object, key, value) {
  if (value === "" || value === undefined || (typeof value === "object" && !Object.keys(value).length)) delete object[key];
  else object[key] = value;
}

function field(object, [key, label, help, kind], path) {
  const id = `f-${path}-${key}`.replace(/[^\w-]/g, "_");
  let input;
  if (Array.isArray(kind)) {
    input = el("select", { id }, ...kind.map((v) => el("option", { value: v, textContent: v || "varsayılan" })));
    input.value = object[key] ?? "";
    input.onchange = () => setValue(object, key, input.value);
  } else if (kind === "env") {
    input = el("textarea", { id, spellcheck: false, value: Object.entries(object[key] || {}).map(([k, v]) => `${k}=${v}`).join("\n") });
    input.oninput = () => {
      const env = {};
      for (const line of input.value.split("\n")) {
        const at = line.indexOf("=");
        if (at > 0) env[line.slice(0, at).trim()] = line.slice(at + 1).trim();
      }
      setValue(object, key, env);
    };
  } else {
    input = el("input", { id, type: kind === "number" ? "number" : "text", value: object[key] ?? "", spellcheck: false });
    input.oninput = () => setValue(object, key, kind === "number" && input.value !== "" ? Number(input.value) : input.value);
  }
  return el("div", { className: "field" },
    el("label", { htmlFor: id }, label, el("code", { textContent: path ? `${path}.${key}` : key })),
    el("div", { className: "muted", textContent: help }), input);
}

/** Servis veya kütüphane listesi: her biri açılır kapanır kutu. */
function entries(kind, title, placeholder) {
  const group = formValues[kind] || {};
  const boxes = Object.keys(group).sort().map((name) => {
    const remove = el("button", { className: "ghost danger", textContent: "Kaldır", type: "button" });
    remove.onclick = (event) => { event.preventDefault(); delete group[name]; drawForm(); };
    const port = kind === "services" && group[name].port ? `:${group[name].port}` : "";
    const box = el("details", {},
      el("summary", {}, el("span", { textContent: `${name} ${port}` }), el("span", { className: "grow" }), remove),
      ...FIELDS[kind === "services" ? "service" : "lib"].map((f) => field(group[name], f, `${kind}.${name}`)));
    box.dataset.name = `${kind}.${name}`;
    return box;
  });
  const name = el("input", { placeholder, ariaLabel: `Yeni ${title}` });
  const add = el("button", { textContent: "Ekle", type: "button" });
  add.onclick = () => {
    const id = name.value.trim();
    if (!/^[A-Za-z0-9_][A-Za-z0-9_.-]*$/.test(id)) return ($("saveResult").textContent = "Ad: harf, rakam, - _ .");
    formValues[kind] = { ...group, [id]: group[id] || (kind === "services" ? { port: 8080 } : {}) };
    drawForm([`${kind}.${id}`]);
  };
  return [el("h4", { textContent: title }), ...boxes, el("div", { className: "add" }, name, add)];
}

function drawForm(opened = []) {
  const open = [...$("form").querySelectorAll("details[open]")].map((d) => d.dataset.name).concat(opened);
  const section = (key) => (formValues[key] = formValues[key] || {});
  const scroll = $("form").scrollTop;
  $("form").replaceChildren(
    el("h4", { textContent: "Genel" }), ...FIELDS.general.map((f) => field(formValues, f, "")),
    el("h4", { textContent: "Worktree" }), ...FIELDS.worktree.map((f) => field(section("worktree"), f, "worktree")),
    el("h4", { textContent: "Canlı sürümler" }), ...FIELDS.versions.map((f) => field(section("versions"), f, "versions")),
    ...entries("services", "Servisler", "shopping"),
    ...entries("libs", "Kütüphaneler", "integration"));
  for (const box of $("form").querySelectorAll("details")) {
    if (open.includes(box.dataset.name)) box.open = true;
  }
  $("form").scrollTop = scroll;
}

/** Formdaki değerleri dosya metnine işler. Boş bölümler ([worktree] gibi) yazılmaz. */
async function formToFile() {
  if (vmModel) { setFile(PistVmOptions.render(vmModel)); return; }
  if (!formValues) { setFile(currentFile()); return; }
  for (const key of ["worktree", "versions", "services", "libs"]) setValue(formValues, key, formValues[key]);
  setFile(await invoke("settings_apply", { content: currentFile(), values: formValues }));
}

async function showView() {
  const form = !!settingsDocument && isForm();
  $("views").hidden = !settingsDocument;
  $("viewForm").ariaPressed = String(form);
  $("viewFile").ariaPressed = String(!form);
  vmModel = null;
  formValues = null;
  if (form) {
    try {
      if (settingsTarget) {
        vmModel = PistVmOptions.parse(currentFile());
        PistVmOptions.draw($("form"), vmModel, el, markSettingsDirty);
      } else {
        formValues = await invoke("settings_values", { content: currentFile() });
        drawForm();
      }
    } catch (e) {
      // Dosya bozuksa önce dosyada düzeltilsin.
      formValues = null;
      vmModel = null;
      localStorage.setItem(settingsViewKey(), "file");
      $("saveResult").textContent = `${e} · Dosya görünümünde düzelt.`;
      return showView();
    }
  }
  $("form").hidden = !form;
  $("content").hidden = form;
}

async function switchView(view) {
  if (settingsBusy || !settingsDocument || (view === "form") === isForm()) return;
  setSettingsBusy(true);
  try {
    await formToFile();
    localStorage.setItem(settingsViewKey(), view);
    await showView();
  } catch (e) {
    $("saveResult").textContent = String(e);
  } finally {
    setSettingsBusy(false);
  }
}
$("viewForm").onclick = () => switchView("form");
$("viewFile").onclick = () => switchView("file");

async function loadFile() {
  settingsTarget = $("target").value;
  settingsDocument = null;
  settingsDirty = false;
  vmModel = null;
  formValues = null;
  $("saveResult").textContent = "";
  setSettingsBusy(true);
  try {
    settingsDocument = await invoke("read_settings", { target: settingsTarget });
    setFile(settingsDocument.content);
  } catch (e) {
    setFile("");
    $("saveResult").textContent = String(e);
  }
  showFileInfo();
  try { await showView(); } finally { setSettingsBusy(false); }
}
$("openSettings").onclick = () => {
  $("target").replaceChildren(el("option", { value: "", textContent: "pist.toml (servisler ve env)" }),
    ...data.services.filter((s) => s.jar).map((s) =>
      el("option", { value: s.name, textContent: `${s.name}.vmoptions` })));
  $("settings").showModal();
  loadFile();
};
$("target").onchange = () => {
  if (!discardSettings()) { $("target").value = settingsTarget; return; }
  loadFile();
};
$("reloadSettings").onclick = () => { if (!settingsBusy && discardSettings()) loadFile(); };
$("settings").addEventListener("cancel", (e) => { if (settingsBusy || !discardSettings()) e.preventDefault(); });
$("settings").querySelector('form[method="dialog"]').addEventListener("submit", (e) => { if (settingsBusy || !discardSettings()) e.preventDefault(); });
$("save").onclick = async () => {
  if (settingsBusy || !settingsDocument) return;
  setSettingsBusy(true);
  try {
    await formToFile();
    settingsDocument = await invoke("save_settings", { target: settingsTarget, revision: settingsDocument.revision, content: currentFile() });
    setFile(settingsDocument.content);
    settingsDirty = false;
    showFileInfo();
    $("saveResult").textContent = settingsTarget ? "Kaydedildi · Sonraki başlatmada etkin" : "Kaydedildi";
    refresh();
  } catch (e) {
    $("saveResult").textContent = String(e);
  } finally {
    setSettingsBusy(false);
  }
};
$("scan").onclick = async () => {
  if (settingsBusy || !settingsDocument || settingsTarget) return;
  setSettingsBusy(true);
  try {
    await formToFile();
    const next = await invoke("scan_repos", { content: currentFile() });
    if (next) { setFile(next); settingsDirty = true; }
    if (formValues) await showView();
    $("saveResult").textContent = next ? "Eklendi. Portları kontrol edip Kaydet'e bas." : "Yeni repo bulunamadı.";
  } catch (e) {
    $("saveResult").textContent = String(e);
  } finally {
    setSettingsBusy(false);
  }
};

let ticks = 0;
async function tick() {
  await refresh();
  await pull();
  // Elle açılan/silinen worktree'ler de görünsün.
  if (ticks++ % 8 === 0) await loadTrees();
  setTimeout(tick, 600);
}
tick();
