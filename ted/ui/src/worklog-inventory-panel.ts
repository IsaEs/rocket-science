// Explicit local receipt review; no send, save, remote proof or apply control.
type WorklogInventoryView = {
  date: string;
  revision: string;
  evidence: string;
  full_day_blocked: boolean;
  summary: Record<string, number>;
  saved_minutes: Record<string, number>;
  entries: { issue: string; minutes: number; status: EntryStatus; next_action: string; local_observation_id?: string }[];
};

const worklogInventoryActions: Record<string, { statuses: EntryStatus[]; label: string }> = {
  verify_exact_jira_id_separately: {statuses:["uncertain"], label:"Jira'daki kesin pozitif ID ile ayrı doğrulama"},
  verify_exact_tempo_marker_separately: {statuses:["uncertain","blocked"], label:"Özgün Tempo marker ile ayrı doğrulama"},
  blocked_no_usable_receipt: {statuses:["uncertain","blocked"], label:"Kullanılabilir makbuz yok; ayrı inceleme"},
  recorded_local_observation_review_only: {statuses:["uncertain"], label:"Önceki yerel kanıt kaydı; güncel uzak kanıt değil"},
  recorded_sent_read_only: {statuses:["sent"], label:"Yerel gönderim kaydı; uzak kanıt değil"},
  legacy_sent_unverified: {statuses:["sent"], label:"Eski gönderim kaydı; doğrulanmadı"},
  recorded_not_dispatched_review_only: {statuses:["failed"], label:"Yerel gönderilmedi kaydı; sadece inceleme"},
  recorded_rate_limit_review_only: {statuses:["failed"], label:"Yerel istek sınırı kaydı; sadece inceleme"},
  review_unknown_receipt: {statuses:["failed"], label:"Bilinmeyen makbuz; inceleme"},
  review_saved_draft: {statuses:["draft"], label:"Kaydedilmiş taslak; inceleme"},
};

function worklogInventoryPanel(draft: Draft): HTMLElement {
  const box = h("section", {class:"card", ariaLabel:"Yerel worklog makbuz envanteri"});
  const notice = h("p", {class:"muted small", textContent:"Yalnız ekrandaki kaydedilmiş taslak revizyonunu okur; uzak Jira/Tempo kanıtı veya yeniden gönderme izni değildir."});
  const load = h("button", {type:"button", textContent:"Yerel makbuzları incele"});
  const result = h("div", {role:"status"});
  box.append(h("h3",{textContent:"Makbuz envanteri (salt okuma)"}), notice, load, result);
  load.addEventListener("click", async () => {
    load.disabled = true;
    result.textContent = "Kaydedilmiş kayıtlar okunuyor…";
    try {
      const view = await api<WorklogInventoryView>(`/worklog/${draft.date}/inventory`);
      if (!box.isConnected) return;
      const counts: Record<string, number> = {
        draft:0, sent:0, failed:0, blocked:0, uncertain:0,
        held_jira_id_review:0, held_tempo_marker_review:0, held_no_usable_receipt:0, held_local_observation_review:0,
      };
      const minutes: Record<string, number> = {
        total:0, draft:0, sent_recorded:0, failed:0, blocked:0, uncertain:0, held:0,
      };
      const expected = new Map(draft.entries.map(e => [e.key,e]));
      const seen = new Set<string>();
      if (!view || view.date !== draft.date || view.revision !== draft.revision ||
          view.evidence !== "saved_local_only_not_remote_proof_or_retry_permission" ||
          typeof view.full_day_blocked !== "boolean" ||
          !Array.isArray(view.entries) || view.entries.length !== expected.size || view.entries.length > 1000 ||
          !view.summary || typeof view.summary !== "object" ||
          !view.saved_minutes || typeof view.saved_minutes !== "object" || Array.isArray(view.saved_minutes))
        throw new Error("Inventory mismatch");
      const list = h("ul");
      for (const row of view.entries) {
        const entry = expected.get(row.issue);
        const action = Object.prototype.hasOwnProperty.call(worklogInventoryActions, row.next_action)
          ? worklogInventoryActions[row.next_action] : undefined;
        if (!entry || seen.has(row.issue) || row.minutes !== entry.minutes || row.status !== entry.status ||
            !Number.isInteger(row.minutes) || row.minutes < 0 || row.minutes > 0xffffffff ||
            !action || !action.statuses.includes(row.status)) throw new Error("Inventory row mismatch");
        const recorded = row.next_action === "recorded_local_observation_review_only";
        const localId = entry.receipt?.local_observation?.receipt_id;
        if (recorded ? typeof row.local_observation_id !== "string" ||
            !/^[1-9][0-9]{0,19}$/.test(row.local_observation_id) ||
            BigInt(row.local_observation_id) > 18446744073709551615n ||
            row.local_observation_id !== localId :
            row.local_observation_id !== undefined || localId !== undefined)
          throw new Error("Inventory local observation mismatch");
        seen.add(row.issue);
        counts[row.status]++;
        // At most 1000 u32 durations, hence every sum is a safe JS integer.
        // Read-only totals are never used to decide the day fence.
        minutes.total += row.minutes;
        minutes[row.status === "sent" ? "sent_recorded" : row.status] += row.minutes;
        if (row.next_action === "verify_exact_jira_id_separately") counts.held_jira_id_review++;
        if (row.next_action === "verify_exact_tempo_marker_separately") counts.held_tempo_marker_review++;
        if (row.next_action === "blocked_no_usable_receipt") counts.held_no_usable_receipt++;
        if (recorded) counts.held_local_observation_review++;
        list.append(h("li", {textContent:`${entry.key} · ${entry.minutes} dk · ${action.label}${recorded ? ` (ID ${row.local_observation_id})` : ""}`}));
      }
      const held = counts.blocked + counts.uncertain;
      minutes.held = minutes.blocked + minutes.uncertain;
      if (Object.keys(view.saved_minutes).length !== Object.keys(minutes).length ||
          Object.keys(minutes).some(key => !Number.isSafeInteger(view.saved_minutes[key]) || view.saved_minutes[key] !== minutes[key]))
        throw new Error("Inventory saved minutes mismatch");
      if (view.full_day_blocked !== (held > 0) ||
          Object.keys(counts).some(key => view.summary[key] !== counts[key]) ||
          counts.held_jira_id_review + counts.held_tempo_marker_review + counts.held_no_usable_receipt + counts.held_local_observation_review !== held)
        throw new Error("Inventory summary mismatch");
      result.replaceChildren(
        h("p", {textContent:`Taslak: ${counts.draft} · Gönderildi kaydı: ${counts.sent} · Hata: ${counts.failed} · Ön kontrol engeli: ${counts.blocked} · Belirsiz: ${counts.uncertain}`}),
        h("p", {class:"small", textContent:`Kaydedilmiş süre (uzak kayıt toplamı değil): ${minutes.total} dk · Taslak ${minutes.draft} dk · Gönderildi kaydı ${minutes.sent_recorded} dk · Hata ${minutes.failed} dk · Ön kontrol engeli ${minutes.blocked} dk · Belirsiz ${minutes.uncertain} dk · Engelli/belirsiz toplam ${minutes.held} dk.`}),
        h("p", {class:held ? "warn" : "muted", textContent:held ? `Günün kayıt engeli: ${held} satır. Jira ID incelemesi: ${counts.held_jira_id_review} · Tempo marker incelemesi: ${counts.held_tempo_marker_review} · Kullanılabilir makbuz yok: ${counts.held_no_usable_receipt} · Yerel kanıt kaydı: ${counts.held_local_observation_review}. Engel değişmedi.` : "Kaydedilmiş revizyonda engelli veya belirsiz satır yok; bu bir gönderim izni değildir."}),
        list,
      );
    } catch {
      if (box.isConnected) result.textContent = "Yerel envanter mevcut taslakla doğrulanamadı. Sayfayı yenileyin; hiçbir durum değişmedi.";
    } finally {
      load.disabled = false;
    }
  });
  return box;
}
