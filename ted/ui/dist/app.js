"use strict";
const AI_UI_MAX_BYTES = 4096;
const AI_UI_ACTIONS = {
    open_output: { title: "Output panelini aç", description: "Yalnız yerel işlem geçmişini göster. Terminal, Trace veya Pod logları açıksa değişiklik yapma." },
    close_output: { title: "Output panelini kapat", description: "Yalnız Output panelini kapat. Başka bir paneli veya terminali kapatma." },
    open_agent_manager: { title: "Agent Manager ekranını aç", description: "Yalnız yerel kayıtlı oturum ve süreç kanıtı görünümünü aç. Ajan başlatma, durdurma, devam ettirme veya çıktı paylaşma yok." },
    open_today: { title: "Günüm ekranını aç", description: "Yalnız kayıtlı odak, oturum ve önbellek görünümü. Review, build veya deploy sorgusu başlatma." },
    open_performance: { title: "Performans ekranını aç", description: "Yalnız yerel rapor ekranını aç. Ölçüm, dosya seçimi ya da benchmark başlatma." },
    open_live_agents: { title: "Canlı ajan kayıtlarını göster", description: "Agent Manager yerel envanterinde yalnız doğrulanmış canlı süreç filtresi. Ajan işlemi yok." },
    search_agent_issue: { title: "Jira anahtarına göre ajan kayıtlarını ara", description: "Agent Manager yalnız bu tam anahtarla bağlı yerel oturum ve çalıştırıcı kayıtlarını okur. Jira veya dış arama yok." },
    open_output_errors: { title: "Output hata kayıtlarını göster", description: "Yalnız Output açılır ve sonuç filtresi hatalar olur. Kanal, periyodik ve diğer panel seçimlerine dokunulmaz." },
};
const AI_UI_EXAMPLE = JSON.stringify({ schema_version: 1, actions: [{ action: "open_output" }, { action: "open_agent_manager" }] }, null, 2);
function aiUiBounded(raw) {
    return raw.length <= AI_UI_MAX_BYTES && new TextEncoder().encode(raw).byteLength <= AI_UI_MAX_BYTES
        && raw.trim().length > 0;
}
function aiUiIsAction(value) {
    return typeof value === "string" && Object.prototype.hasOwnProperty.call(AI_UI_ACTIONS, value);
}
function aiUiValidIssue(value) {
    return typeof value === "string" && value.length <= 100 && value.trim() === value && /^[A-Z][A-Z0-9]*-[0-9]*[1-9][0-9]*$/.test(value);
}
function aiUiStepKeys(step, keys) {
    return step.action === "search_agent_issue"
        ? aiUiKeys(step, [...keys, "issue"]) && aiUiValidIssue(step.issue)
        : aiUiKeys(step, keys);
}
function aiUiObject(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}
function aiUiKeys(value, keys) {
    const actual = Object.keys(value).sort(), expected = keys.slice().sort();
    return actual.length === expected.length && actual.every((key, index) => key === expected[index]);
}
function aiUiDecode(value) {
    if (!aiUiObject(value) || !aiUiKeys(value, ["schema_version", "revision", "steps", "effect", "preview_only", "human_review_required", "automatic_execution"])
        || value.schema_version !== 1 || typeof value.revision !== "string" || !/^[0-9a-f]{64}$/.test(value.revision)
        || value.effect !== "local_presentation" || value.preview_only !== true || value.human_review_required !== true
        || value.automatic_execution !== false || !Array.isArray(value.steps) || value.steps.length < 1 || value.steps.length > 3)
        throw new Error("Invalid preview");
    const actions = [];
    for (const step of value.steps) {
        if (!aiUiObject(step) || !aiUiStepKeys(step, ["action", "title", "description"]) || !aiUiIsAction(step.action)
            || actions.some(item => item.action === step.action) || step.title !== AI_UI_ACTIONS[step.action].title
            || step.description !== AI_UI_ACTIONS[step.action].description)
            throw new Error("Invalid preview step");
        actions.push({ action: step.action, ...(aiUiValidIssue(step.issue) ? { issue: step.issue } : {}) });
    }
    return { revision: value.revision, actions };
}
function aiUiSamePlan(a, b) {
    return a.revision === b.revision && a.actions.length === b.actions.length
        && a.actions.every((step, index) => step.action === b.actions[index].action && step.issue === b.actions[index].issue);
}
async function renderAiUiActions() {
    const mount = view;
    const raw = h("textarea", { rows: 9, ariaLabel: "AI arayüz önerisi JSON", spellcheck: false, autocomplete: "off", placeholder: AI_UI_EXAMPLE });
    const previewBtn = h("button", { type: "button", textContent: "Yerel eylem önizle" });
    const example = h("button", { type: "button", textContent: "Örnek JSON" });
    const clear = h("button", { type: "button", textContent: "Temizle" });
    const cancel = h("button", { type: "button", textContent: "İptal" });
    const reviewed = h("input", { type: "checkbox" });
    const status = h("p", { class: "muted small", role: "status" });
    const steps = h("div", { class: "ai-ui-steps" });
    let epoch = 0, pending = false;
    let plan = null;
    let snapshot = "", voiceProposalRaw = "";
    const applied = new Set();
    const clickButtons = new Map();
    /** No generic navigation, arbitrary selector, dynamic dispatch or PTY call.
     * Every admitted action is a fixed local presentation operation. */
    function aiUiApplyOne(step) {
        switch (step.action) {
            case "open_output": return utilityDock.presentOutputOnly(true);
            case "close_output": return utilityDock.presentOutputOnly(false);
            case "open_output_errors":
                if (!utilityDock.presentOutputOnly(true))
                    return false;
                outputPanel.showErrorsOnly();
                return true;
            case "open_agent_manager":
                show("agents");
                return activeScreen === "agents";
            case "open_today":
                show("today");
                return activeScreen === "today";
            case "open_performance":
                show("performance");
                return activeScreen === "performance";
            case "open_live_agents":
                show("agents", false, { state: "live" });
                return activeScreen === "agents";
            case "search_agent_issue":
                if (!aiUiValidIssue(step.issue))
                    return false;
                show("agents", false, { issue: step.issue });
                return activeScreen === "agents";
        }
    }
    function alive(ticket) { return epoch === ticket && status.isConnected && mount.contains(status); }
    function controls() {
        previewBtn.disabled = pending || !aiUiBounded(raw.value);
        cancel.disabled = !pending;
        reviewed.disabled = pending || !plan || !isDesktop;
        for (const [action, btn] of clickButtons)
            btn.disabled = pending || !plan || !isDesktop || !reviewed.checked || applied.has(action);
    }
    function reset() {
        plan = null;
        snapshot = "";
        reviewed.checked = false;
        applied.clear();
        clickButtons.clear();
        steps.replaceChildren();
    }
    function changed(message) {
        ++epoch;
        pending = false;
        reset();
        status.textContent = message;
        controls();
    }
    raw.addEventListener("input", () => {
        voiceProposalRaw = "";
        changed(raw.value.length > AI_UI_MAX_BYTES || new TextEncoder().encode(raw.value).byteLength > AI_UI_MAX_BYTES
            ? "JSON 4096 UTF-8 bayt sınırını aştı. Metin kesilmedi." : "Öneri değişti. Yeniden önizle.");
    });
    example.addEventListener("click", () => { voiceProposalRaw = ""; raw.value = AI_UI_EXAMPLE; changed("Örnek yerleştirildi. Henüz doğrulanmadı veya uygulanmadı."); });
    clear.addEventListener("click", () => { voiceProposalRaw = ""; raw.value = ""; changed("Öneri temizlendi."); });
    cancel.addEventListener("click", () => changed("Yerel önizleme iptal edildi. Hiçbir eylem uygulanmadı."));
    reviewed.addEventListener("change", controls);
    async function preview(input) {
        if (!aiUiBounded(input))
            throw new Error("Proposal too large");
        // Preserve raw JSON, especially duplicate keys. Never JSON.parse model
        // output and re-serialize it before the Rust validator sees it.
        return aiUiDecode(await api("/ai-ui/preview", { method: "POST", body: JSON.stringify({ proposal: input }) }));
    }
    async function handle(step) {
        const action = step.action;
        if (pending || !plan || !reviewed.checked || !isDesktop || applied.has(action) || !plan.actions.includes(step) || raw.value !== snapshot)
            return;
        const ticket = ++epoch, saved = plan, input = snapshot;
        pending = true;
        status.textContent = "Öneri yeniden doğrulanıyor…";
        controls();
        try {
            const fresh = await preview(input);
            if (!alive(ticket))
                return;
            if (!aiUiSamePlan(saved, fresh) || raw.value !== input || !reviewed.checked || plan !== saved) {
                reset();
                status.textContent = "Öneri değişti. Yeniden önizle ve incele.";
                return;
            }
            // Local adapter consumes only the individually clicked action. The
            // preview is not permission to apply other steps or replay later.
            reviewed.checked = false;
            if (!aiUiApplyOne(step)) {
                status.textContent = "Değişiklik yapılmadı. Bu panel işlemi Terminal, Trace veya Pod loglarına dokunmaz.";
                return;
            }
            applied.add(action);
            const btn = clickButtons.get(action);
            if (btn)
                btn.textContent = "Uygulandı";
            if (mount.isConnected)
                status.textContent = "Yalnız seçilen yerel eylem uygulandı. Diğer adımlar çalıştırılmadı.";
        }
        catch {
            if (alive(ticket)) {
                reset();
                status.textContent = "Öneri yeniden doğrulanamadı. Hiçbir eylem uygulanmadı.";
            }
        }
        finally {
            if (alive(ticket)) {
                pending = false;
                controls();
            }
        }
    }
    function draw(p) {
        clickButtons.clear();
        const list = h("ol", { class: "ai-ui-list" });
        for (const step of p.actions) {
            const action = step.action, label = AI_UI_ACTIONS[action], button = h("button", { type: "button", textContent: "Yalnız bu adımı uygula", ariaLabel: "Uygula: " + label.title + (step.issue ? " · " + step.issue : "") });
            button.addEventListener("click", () => void handle(step));
            clickButtons.set(action, button);
            list.append(h("li", { class: "card" }, h("strong", { textContent: label.title }), h("p", { class: "muted small", textContent: label.description }), ...(step.issue ? [h("p", { textContent: "Tam yerel envanter filtresi: " + step.issue })] : []), h("code", { textContent: action }), button));
        }
        steps.replaceChildren(h("h3", { textContent: "Tam eylem önizlemesi · henüz uygulanmadı" }), h("p", { class: "small", textContent: "Revizyon SHA256: " + p.revision }), list, h("p", { class: "muted small", textContent: "Yalnız tek tek, yeniden onaylayarak uygulayabilirsin. Başka ekrana geçersen kalan öneri uygulanmaz." }));
        controls();
    }
    previewBtn.addEventListener("click", () => void (async () => {
        if (pending || !aiUiBounded(raw.value))
            return;
        const ticket = ++epoch, input = raw.value;
        reset();
        pending = true;
        status.textContent = "Yerel öneri doğrulanıyor…";
        controls();
        try {
            const result = await preview(input);
            if (!alive(ticket) || raw.value !== input)
                return;
            snapshot = input;
            plan = result;
            draw(result);
            status.textContent = "Öneri hazır. Yalnız yerel sunum eylemleri; hiçbir adım uygulanmadı.";
        }
        catch {
            if (alive(ticket)) {
                reset();
                status.textContent = "Öneri reddedildi. Yalnız tanımlı eylemler ve birebir JSON şeması geçerli; bilinmeyen/tekrar alan, geçersiz Jira anahtarı ve eylemlere izin yok.";
            }
        }
        finally {
            if (alive(ticket)) {
                pending = false;
                controls();
            }
        }
    })());
    mount.replaceChildren(h("h2", { textContent: "AI · Arayüz eylemleri" }), h("p", { class: "muted", textContent: "Sesli komut veya elle yapıştırılan öneri JSON’u yalnız yerel görünüm değişiklikleri içindir. Model yanıtı otomatik çalıştırılmaz; dış sistem, terminal, dosya ve onay işlemleri yok." }), createVoiceUiInput(mount, () => {
        if (voiceProposalRaw && raw.value === voiceProposalRaw) {
            raw.value = "";
            voiceProposalRaw = "";
            changed("Sesli komut değişti. Önceki ses önerisi iptal edildi.");
        }
    }, proposal => {
        // Do not overwrite a manually entered/reviewed proposal, including one
        // edited while the model request was in progress.
        if (raw.value.trim() !== "")
            return false;
        raw.value = proposal;
        voiceProposalRaw = proposal;
        changed("Model önerisi yalnız önizleme için hazır.");
        previewBtn.click();
        return true;
    }), h("section", { class: "card ai-ui-card" }, h("h3", { textContent: "İzinli yerel eylemler" }), ...Object.entries(AI_UI_ACTIONS).map(([id, label]) => h("p", { class: "small" }, h("code", { textContent: id }), " · ", label.description)), h("p", { class: "small", textContent: "JSON biçimi: schema_version 1, actions dizisi (en çok 3 benzersiz öğe); yalnız search_agent_issue için tam issue anahtarı gereklidir, diğerlerinde ek alan yok. Öneri en çok 4096 UTF-8 bayt." }), raw, h("div", { class: "bar" }, example, previewBtn, cancel, clear), status), h("section", { class: "card ai-ui-card" }, h("h3", { textContent: "İnsan incelemesi" }), h("label", { class: "ai-ui-consent" }, reviewed, "Tüm öneriyi inceledim. Yalnız tıklayacağım tek yerel görünüm eylemine izin veriyorum."), h("p", { class: "muted small", textContent: isDesktop ? "Yerel görünüm değişikliği dışında işlem yok." : "Tarayıcıda yalnız önizleme kullanılabilir. Uygulama için Hangar masaüstünü aç." }), steps));
    controls();
}
const CONFIG_GUIDE = [
    {
        id: "genel", title: "Genel · ilk kurulum",
        description: "Hangar, Radar üzerinden kaynak sistemleri okur; erişim bilgileri Radar'ın kendi config dosyasındadır. OpenShift pod listesi giriş hatası verirse Radar ayarını kontrol edin. Çalışan kullanıcı adı/parola ayarını değiştirmek gerekmez: HTTP Basic challenge desteklenen cluster’larda username ve openshift_oauth.authorize_url / password_ref ile otomatik yenileme, statik token ile ayrı bir seçenektir. Statik token kullanıyorsanız (ör. SSO/MFA nedeniyle kurumun izin verdiği yöntemle alınmış token), Radar settings.json içinde token: ENV:... veya KEYRING:... referansı tanımlayın; aynı kayıtta openshift_oauth kullanmayın. OAuth 403 ise kurumun yetkili giriş yöntemini doğrulayın. Hangar’ı ilgili ENV değerini görecek şekilde yeniden başlatın. Örnek: radar manual ayarlar. Hangar config'i iş kurallarını ve yerel çalışma biçimini belirler.",
        fields: { version: "Config şema sürümü. Zorunlu: 1. Uygulama sürümüyle karıştırmayın." },
        example: `version = 1\n[radar]\nexecutable = "radar"\n[workflows]\ndirectory = "workflows"`,
        note: "Önce Radar ve Hangar aynı sürümden mi, Kurulum teşhisi'nden kontrol edin. Token ve parolayı örneklere veya destek metnine eklemeyin.",
    },
    {
        id: "radar", title: "Radar · bağlantı köprüsü",
        description: "Hangar'ın Jira, Bitbucket, Graylog, Jenkins ve diğer servis komutlarını hangi Radar çalıştırılabilir dosyasıyla çağırdığını belirler.",
        fields: {
            executable: "Zorunlu. 'radar' ise önce Hangar'ın yanındaki radar.exe/binary, sonra PATH denenir; farklı konum için tam yol yazın.",
            timeout_seconds: "Bir Radar işleminin zaman aşımı; 1–600 saniye, varsayılan 60.",
            max_output_bytes: "Radar yanıtındaki azami bayt; 1–67108864, varsayılan 16777216 (16 MiB). Büyük çıktılarda sınırı artırmadan önce filtreleyin.",
            no_daemon: "Varsayılan false; true ise Radar'a --no-daemon ile doğrudan komut yolu kullanılır.",
        },
        example: `[radar]\nexecutable = "radar"\ntimeout_seconds = 60\nno_daemon = false`,
    },
    {
        id: "confluence", title: "Confluence · doküman, ayna, graf ve wiki",
        description: "Radar config'indeki Confluence token'ı kullanılır. Arama ve sayfa okuma talep üzerine; ayna, graf ve wiki işlemleri yereldir.",
        fields: {
            mirror_dir: "İsteğe bağlı ayna klasörü; tam Windows yolu (C:/work/confluence-mirror) veya Radar çalışma dizinine göre göreli yol. Yoksa RADAR_MIRROR_DIR; ikisi de yoksa ayna işlemleri kapalı.",
            allow_push: "Varsayılan false. true yalnız önizleme özetiyle birebir eşleşen, açıkça onaylanmış, sürüm kontrollü push'a izin verir. Force ve ham blok silme yok.",
            allow_local_agent_reads: "Varsayılan false. Sınırlı yerel sayfa/arama alıntısı için açık mutlak mirror_dir ve aynı köke Radar profil opt-in gerekir. STDIO MCP ayrıca --allow-local-mirror başlangıç onayı ister.",
        },
        example: `[confluence]\nmirror_dir = "C:/work/confluence-mirror"\nallow_push = false\nallow_local_agent_reads = false`,
        note: "Hangar MCP: ted mcp --config ted.toml --cwd .; aynı ayarlar, Confluence ve çalışma kokpiti işlemleri. Ayar değişikliği sonrası Hangar ve MCP'yi yeniden başlatın.",
    },
    {
        id: "workflows", title: "İş akışları · yerel dosyalar",
        description: "Hangar CLI'ın tanımlı iş akışı dosyalarını yükleyeceği klasör.",
        fields: {
            directory: "Zorunlu, boş olamaz. Örn. workflows; iş akışı TOML dosyalarının dizini.",
            runner: "Varsayılan false. true ise daemon event/schedule tetikleyicilerini çalıştırır ve ajan sonucu gelen akışları devam ettirir. Dış sisteme yazmaz; yazılacaklar onay kuyruğuna düşer.",
            event_sources: "Runner'ın yoklayabileceği olay kaynakları. Varsayılan [\"bitbucket.pr.assigned_or_updated\"]; jira.assigned ve graylog.error_spike için buraya eklemeniz gerekir.",
            start_agent: "Varsayılan false. true ve [agent] command tanımlıysa bekleyen ajan adımı için komutu arka planda başlatır (yazma yetkisiz bir komut kullanın).",
        },
        example: `[workflows]\ndirectory = "workflows"\nrunner = false\nstart_agent = false\nevent_sources = ["bitbucket.pr.assigned_or_updated"]`,
    },
    {
        id: "jira", title: "Jira · İşler ekranı",
        description: "Kişisel iş listesini ve sprint bilgisini belirler. Jira alan adları kurum şemasına göre değişebilir.",
        fields: {
            jql: "İşler ekranı ve ted issues için Jira sorgusu. Varsayılan atanan, çözümlenmemiş işler (güncellenme sırası). Boş olamaz.",
            limit: "Jira'dan çekilecek iş sınırı; 1–100, varsayılan 50.",
            sprint_field: "Sprint değerini taşıyan custom field ID; varsayılan customfield_10020. Boş bırakırsanız sprint gizlenir.",
            "filters.id": "İşler görünümü için kalıcı, benzersiz küçük harfli ID (örn. test-bekliyor).",
            "filters.label": "Tümü yanında gösterilen filtre adı.",
            "filters.enabled": "Etkin görünüm yalnız seçildiğinde Jira'yı okur; arka planda sorgulanmaz.",
            "filters.jql": "İş veya alt görev JQL; varsayılan Tümü JQL'den bağımsız.",
            "filters.parent_jql": "İsteğe bağlı üst görev koşulu (ORDER BY olmadan); yalnız kesin alt görevlerin üst Jira anahtarlarında sorgulanır. Boşsa normal gruplama.",
            "development.enabled": "Varsayılan false. Yalnız onaylı analiz ve kesin servis/repo eşlemeleriyle salt okunur development-preflight çalışır; Jira oluşturma, yerel bağlama ve Git işlemi yapmaz.",
            "development.site": "Radar aktif Jira profilinin tam normalize edilmiş API adresi, örn. https://jira.example.invalid/rest/api/2; kimlik bilgisi, query veya fragment içermez.",
            "development.project": "Kesin Jira proje anahtarı (varsayılan yok). Bu proje için legacy generic subtasks --approve da engellenir.",
            "development.issue_type": "Jira'daki tam Development Task tür adı; varsayılan Development Task.",
            "development.issue_type_id": "Jira create metadata'dan doğrulanmış sayısal issue type ID (metin olarak); ad ile birlikte eşleşmeli.",
            "development.parent_types": "İzinli kesin üst görev tür adları; varsayılan [Story, Bug].",
            "development.parent_type_ids": "İsteğe bağlı, listedeki tüm üst görev türlerinin gerçek site-specific sayısal ID eşlemesi; verdiğinizde ad ve ID birlikte doğrulanır.",
            "development.service_field": "Jira hizmet alanının kesin alan ID'si; Content Type ile farklı olmalı.",
            "development.content_type_field": "Jira Content Type alanının kesin customfield_ ID'si; metadata'daki adı doğrulanır.",
            "development.services": "Her tam servis için açık eşleme tablosu. Repo releases.repos içindeki PROJECT/repo ile aynı; service_value doğrulanmış metin veya { id = sayısal metin }, content_type_id sayısal option ID, additional_fields isteğe bağlı tür/option doğrulamalı alanlar. Aynı repo/değer iki servise atanamaz.",
        },
        example: `[jira]\njql = "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"\nlimit = 50\n\n[[jira.filters]]\nid = "test-bekliyor"\nlabel = "Testteki işlerim"\nenabled = false\njql = 'assignee = currentUser() AND issuetype = "Development Task"'\nparent_jql = 'issuetype = Story AND status = "Test" AND (assignee != currentUser() OR assignee IS EMPTY)'\n\n[releases.repos]\nalpha = "BT/alpha"\n\n[jira.development]\nenabled = false\nsite = "https://jira.example.invalid/rest/api/2"\nproject = "DEMO"\nissue_type = "Development Task"\nissue_type_id = "101"\nparent_types = ["Story", "Bug"]\nparent_type_ids = { Story = "1", Bug = "2" }\nservice_field = "customfield_12345"\ncontent_type_field = "customfield_12346"\n\n[jira.development.services.alpha]\nrepo = "BT/alpha"\nservice_value = { id = "10" }\ncontent_type_id = "20"`,
        note: "Development örneği sentetiktir ve kapalıdır. Gerçek alan/option kimliklerini ve tam repo eşlemesini kullanıcı doğrulamadan etkinleştirmeyin. Plan çıktısı yazma/onay yetkisi vermez.",
    },
    {
        id: "deploy", title: "Deploy · doğru commit doğrulaması",
        description: "Jira deploy görevlerini Bitbucket dal başıyla karşılaştırır. Jenkins tag modu sürüm sonundaki kod gerçek Git commit'i değilse doğru kaynak commit'i bulmak için kullanılır.",
        fields: {
            enabled: "Deploy izlemeyi etkinleştirir (varsayılan false). Aktifken belirtilen aralıkla kontrol yapılabilir.",
            auto: "Otomatik deploy varsayılanı true. Deploy ekranındaki anahtar bunu geçersiz kılar. Yeni kurulumda false önerilir.",
            interval_seconds: "Deploy kontrol aralığı, 30–86400 saniye; varsayılan 300. Saatlik = 3600.",
            poll_window_start: "Arka plan kontrolünün yerel saat başlangıcı (HH:MM), örn. 08:00. İki sınır da boşsa gün boyu.",
            poll_window_end: "Arka plan kontrolünün hariç bitiş saati (HH:MM), örn. 17:00. Manuel Şimdi kontrol et her zaman çalışır.",
            settle_seconds: "Yeni dal başının sabit kalması gereken süre; 0–3600 saniye, varsayılan 120.",
            attempt_timeout_minutes: "Başlatılan deploy'un sonucu bu sürede bulunamazsa kontrol etmeniz istenir; sonuç netleşene kadar yeniden deploy edilmez. 1–1440 dakika, varsayılan 60.",
            repos: "Dalın aranacağı Bitbucket PROJECT/repo listesi. İzleme açıksa en az bir kayıt gerekir; kurumunuza uygun isimleri girin.",
            branch_pattern: "Dal adı regex'i; {key} Jira anahtarı ile değiştirilir ve zorunludur. Örn. ^epic/{key}([_-].*)?$.",
            service_pattern: "Jira özetinden servis adını alan regex; ilk grup servis, boş değer tüm özet.",
            version_field: "Jira deploy edilmiş sürüm alanının ID'si (customfield_…). İzleme açıkken zorunlu; örnekteki ID'yi kendinize uyarlayın.",
            build_status_field: "Son build sonucunun Jira alan ID'si. İzleme açıksa zorunlu.",
            build_url_field: "Jira'daki job/build numarası içeren Jenkins linkinin alan ID'si. jenkins_tag modunda zorunlu.",
            version_commit_pattern: "Yalnızca version_hash modunda sürüm içindeki 7–40 haneli Git hash'ini yakalayan regex. Jenkins tag modunda kaynak kanıtı değildir.",
            commit_source: "Varsayılan version_hash: sürümdeki hash gerçek Git commit'i olmalı. jenkins_tag: Jira'nın işaret ettiği başarılı Jenkins build'inden deploy tag alır ve Bitbucket refs/tags/<tag> ile gerçek commit'i doğrular.",
            jenkins_base_url: "İsteğe bağlı eski Jenkins ana adresi kısıtı; boş ise Radar aktif profilinden otomatik gelir. Jira’dan kesin build linki alınır.",
            jenkins_retry_seconds: "Başarısız Jenkins kanıt okumasını yeniden deneme aralığı, 600–86400 saniye; varsayılan 1800. Başarılı build kanıtı saklanır.",
            success_values: "Başarılı kabul edilen Jira build durumları; varsayılan [\"success\"]. Harf büyüklüğü önemsiz.",
            running_values: "Devam eden build değerleri (running, pending vb.); bunlarda otomatik deploy bekler.",
            failure_values: "Başarısız build değerleri (failure, failed, error vb.).",
            deploy_transition: "Deploy başlatan Jira geçiş adının regex'i, varsayılan (?i)^deploy$.",
            reset_transition: "Deploy geçişi yoksa önce uygulanacak Jira geçiş regex'i, varsayılan (?i)^back$. Boş değer geçişi kapatır.",
            max_commits: "Bekleyen commit listesi sınırı, 1–100; varsayılan 50.",
            "environments.name": "Benzersiz ortam kısa adı; harf, rakam, - ve _ kullanın. Örn. dev.",
            "environments.label": "Ortama ekranda verilen görünen isim; örn. DEV.",
            "environments.jenkins_target": "Jenkins DeployMethods.deploy satırındaki tam <target> değeri (örn. app-dev); boşsa name kullanılır. Her ortam için ayrı doğrulayın.",
            "environments.jql": "Bu ortamın deploy Jira görevlerini bulan tek satırlık sorgu; zorunlu.",
            "environments.auto": "Bu ortamda otomatik deploy izni; varsayılan true, ayrıca ana otomatik deploy düğmesi de açık olmalıdır.",
            "environments.transition_fields": "Deploy geçişine gönderilecek Jira alanları; örn. { customfield_10004 = { value = \"app-dev\" } }. Dosya görünümünden düzenleyin.",
        },
        example: `[deploy]\nenabled = true\nauto = false\ninterval_seconds = 3600\npoll_window_start = "08:00"\npoll_window_end = "17:00"\nrepos = ["PROJ/service-a"]\nversion_field = "customfield_10001"\nbuild_status_field = "customfield_10002"\nbuild_url_field = "customfield_10003"\ncommit_source = "jenkins_tag"\njenkins_base_url = ""\njenkins_retry_seconds = 1800\n\n[[deploy.environments]]\nname = "dev"\nlabel = "DEV"\njenkins_target = "app-dev"\njql = 'project = PROJ AND issuetype = Deployment'\nauto = false`,
        note: "Form görünümünde commit_source ve build_url_field Kaydet/Doğrula ile birlikte uygulanır; Jenkins ana adresi Radar’dan otomatik alınır (eski override isteğe bağlıdır); mevcut ortam bloklarına kendi jenkins_target değerlerini ekleyin. Otomatik deploy kapalıyken doğrulayın. Kanıt eksik/çelişkili veya tag taşınmışsa otomatik deploy yapılmaz. Jenkins ekranının auto_poll ayarı ayrı bir izleyicidir; deploy tag doğrulaması kendi aralığında yeni build kanıtı okur.",
    },
    {
        id: "jenkins", title: "Jenkins · düşük sorgu yükü",
        description: "Salt okunur build izleyici. Job başlatmaz, durdurmaz veya parametrelemez. Varsayılan manuel kontrol ve talep üzerine log okumasıdır.",
        fields: {
            enabled: "Jenkins ekranını izlemeye açar; varsayılan false. Açmak için en az bir jobs girdisi gerekir.",
            auto_poll: "Varsayılan false: yalnız Şimdi kontrol et. true olursa arka plan sorguları yapılır. Deploy tag kontrolünü kapatmaz.",
            auto_failure_log: "Varsayılan false: konsol yalnız istenince alınır. true başarısız build konsolunu otomatik okur.",
            interval_seconds: "Otomatik izleme aralığı; varsayılan 300, en az 60 (manuel modda en az 10).",
            jobs: "Tam job yolları: [\"team/service-a\"]. Bir klasör verilirse yalnız doğrudan altındaki işler izlenir.",
            notify_failure: "Başarısız/unstable build bildirimi; varsayılan true.",
            notify_recovery: "Hatalı bir iş tekrar başarılı olduğunda bildirim; varsayılan true.",
            notify_success: "Her başarılı build için bildirim; varsayılan false.",
            log_lines: "Konsol kuyruğunda alınan satır sayısı; 1–2000, varsayılan 60.",
            keep_builds: "Yerelde gözlemlenen build geçmişi sayısı; en az 1, varsayılan 10. Uzak geçmişi topluca indirmez.",
        },
        example: `[jenkins]\nenabled = true\nauto_poll = false\nauto_failure_log = false\ninterval_seconds = 300\njobs = ["team/service-a"]`,
        note: "İlk kontrol başlangıç durumunu kaydeder. Her iki otomatik ayarı false bırakmak Jenkins ekranının yükünü azaltır; deploy.enabled=true + jenkins_tag seçiliyse yeni build kanıtı sorguları bundan bağımsızdır.",
    },
    {
        id: "prs", title: "PR’lar · kendi onaylarım ve review",
        description: "Bitbucket PR listesi, onaylayanlar, Sonar durumu ve diff görünümü. Kimliğinizi gerçek Bitbucket kullanıcı slug’ı ile eşleştirin.",
        fields: {
            limit: "PR grubu başına sonuç sınırı; 1–100, varsayılan 50.",
            release_branch_pattern: "Sonar çalışan hedef dal regex'i; varsayılan ^release/. Diğer dallarda Sonar sonucu gösterilmez.",
            sonar_project: "Sonar proje anahtarı şablonu; {project} ve {repo} destekli, varsayılan {repo}. Boş değer Sonar'ı gizler.",
            sonar_branch: "Varsayılan false. true ise hedef dalın Sonar analizi istenir (Developer Edition ve üstü).",
            config_file_pattern: "Config değişikliği sayılan dosya yollarının regex'i (application/bootstrap/values vb.).",
            key_pattern: "PR başlığı veya dalındaki Jira anahtarını bulan regex.",
            user_slug: "Kendi Bitbucket kullanıcı slug’ınız; boş bırakırsanız Onayla gizlenir ve kimliğe bağlı Onayladıklarım filtresi doğru çalışmayabilir. Örn. jane.doe; görünen etiket değil gerçek kullanıcı kimliğini kullanın.",
            review_instructions: "Dış ajana hazırlanan review görevine kopyalanacak ek talimat; token/parola yazmayın.",
            diff_hide_pattern: "Diff'te başlangıçta gizlenecek yolların regex'i (testler). UI anahtarı ile görünür; boş değer hiçbirini gizlemez.",
            review_command: "Kaldırılmış eski anahtar; Hangar artık yok sayar. [agent] command kullanın.",
            review_timeout_seconds: "Kaldırılmış eski anahtar; Hangar yok sayar, dosyadan kaldırılabilir.",
        },
        example: `[prs]\nuser_slug = "jane.doe"\nlimit = 50\nsonar_project = "{repo}"\nsonar_branch = false`,
        note: "Onayladıklarım açık PR'lar içindir; birleştirilmiş PR geçmişi değildir. Reviewer durumu tespit edilemediyse 'bilinmiyor' görünür, onay sayılmaz.",
    },
    {
        id: "pr_gate", title: "PR kuralları · otomatik onay",
        description: "Sadece size atanmış açık PR’lara önceden belirlediğiniz kuralları sırayla uygular. İlk eşleşme karar verir.",
        fields: {
            enabled: "Varsayılan false. true ise en az bir auto_approve kuralı gerekir; PR ekranındaki çalışma anahtarı etkili olabilir.",
            interval_minutes: "PR kontrol aralığı, 1–240 dakika; varsayılan 5.",
            workdays: "ISO günleri, 1=Pzt, 7=Paz; varsayılan [1,2,3,4,5].",
            poll_window_start: "Otomatik onay başlangıcı (yerel saat), varsayılan 08:00.",
            poll_window_end: "Otomatik onay bitişi (hariç), 24:00=gece yarısı; varsayılan 24:00.",
            notify: "Otomatik onay veya yeni hata bildirimi, varsayılan true.",
            limit: "Her kontrolde okunacak PR'lar, 1–100; varsayılan 50.",
            "rules.id": "Kuralın benzersiz ve boş olmayan adı.",
            "rules.target_pattern": "Hedef dal regex'i, boş olamaz.",
            "rules.source_pattern": "İsteğe bağlı kaynak dal regex’i, yazılırsa boş olamaz.",
            "rules.decision": "review: elle incele; auto_approve: koşullar ve Radar güvenlik kontrolleri sağlanırsa otomatik onay.",
            "rules.limits": "Yalnız auto_approve için en çok dosya/satır koşulları. Dosyada inline tablo ile tanımlayın.",
            "rules.limits.max_files": "Değişen dosya sayısı üst sınırı; yoksa dosya sınırı uygulanmaz.",
            "rules.limits.max_changed_lines": "Eklenen + silinen satır üst sınırı; yoksa satır sınırı uygulanmaz.",
            "rules.comment": "En son push sonrası belirli yorumcunun son yorumunu eşleştiren isteğe bağlı koşul.",
            "rules.comment.author_pattern": "Yorum sahibinin slug, kullanıcı veya görünen adına karşı regex.",
            "rules.comment.text_pattern": "Yorum metninin karşılaması gereken regex.",
        },
        example: `[pr_gate]\nenabled = false\ninterval_minutes = 5\nworkdays = [1, 2, 3, 4, 5]\npoll_window_start = "08:00"\npoll_window_end = "24:00"\n\n[[pr_gate.rules]]\nid = "release-manual"\ntarget_pattern = '^release/'\ndecision = "review"\n\n[[pr_gate.rules]]\nid = "small-change"\nsource_pattern = '^bugfix/'\ntarget_pattern = '^epic/'\ndecision = "auto_approve"\nlimits = { max_files = 3, max_changed_lines = 20 }`,
        note: "Önce kapalı ve elle inceleme moduyla deneyin. Radar kapalı/taslak/kendi PR'ınız, çatışma veya başarısız/devam eden build gibi güvenlik kontrollerini ayrıca uygular.",
    },
    {
        id: "epic_pr", title: "Epic PR · salt-okunur teknik inceleme",
        description: "Bir PR'ın teknik durumunu iki kez okur. Jira deploy görevi doğrulanmadığından teknik kontroller başarılı olsa bile allowed=false; onaylamaz, push, merge veya deploy etmez.",
        fields: {
            enabled: "Varsayılan false. true ise en az bir allow girdisi gerekir; kapalıyken her istek reddedilir.",
            min_approvals: "Tam kaynak commit'ini onaylayan farklı reviewer sayısı, 1–10; varsayılan 1.",
            assume_no_drafts: "Varsayılan false: Bitbucket `draft` alanını göndermiyorsa PR reddedilir. Yalnız taslak PR desteği olmayan eski sunucularda true yapın.",
            required_builds: "Başarılı olması gereken build anahtarları. Boşsa kaynak commit için raporlanan tüm build'ler başarılı olmalı ve en az bir build bulunmalı.",
            "allow.environment": "[[deploy.environments]] içindeki bir ortam adı olmak zorunda (serbest metin takma ad yok); prod/production/prd/live sözcüğü içeren adlar her zaman reddedilir.",
            "allow.project": "Bitbucket proje anahtarı.",
            "allow.repo": "Bitbucket repository slug'ı; deploy.repos içinde PROJE/repo olarak listelenmiş olmalı.",
            "allow.deployment_key": "Tam eşleşen etiket; gerçek Jira deploy görevi olarak doğrulanmaz.",
            "allow.epic_ref": "Hedef dal, tam adıyla (örn. epic/example); desen yoktur.",
            "allow.purpose": "Zorunlu ve yalnız \"test\" olabilir: kapı sadece açıkça tanımlı test dağıtımları içindir.",
            "allow.source_repos": "Kaynak dalı fork'tan gelen PR'lar için izinli `PROJE/repo` listesi. Boşsa PR hedefle aynı repodan gelmelidir.",
        },
        example: `[deploy]\nrepos = ["PROJ/app"]\n\n[[deploy.environments]]\nname = "test"\njql = "project = PROJ"\n\n[epic_pr]\nenabled = false\nmin_approvals = 1\n\n[[epic_pr.allow]]\nenvironment = "test"\nproject = "PROJ"\nrepo = "app"\ndeployment_key = "app-a"\nepic_ref = "epic/example"\npurpose = "test"`,
        note: "Teknik kanıt yalnız okunan commit ve an içindir. deployment_mapping_status=unknown; allowed ve git_or_merge_authorized her zaman false. CLI: ted pr epic-check; MCP: ted_epic_pr_check; HTTP: POST /api/epic-pr/check.",
    },
    {
        id: "epic_integration", title: "Epic entegrasyonu · salt-okunur kanıt",
        description: "Live tabanlı bir feature dalı seçili epic dalına gelmeden önce kanıt toplar: kaynak push, taze epic commit'i, tam PR ve çakışma durumu. Hiçbir şey yazmaz, fetch/push/merge etmez; izin listesi boşsa her istek reddedilir.",
        fields: {
            "allow.environment": "Epic'in ait olduğu test/DEV ortamı adı; prod/production/prd/live sözcüğü içeren adlar reddedilir.",
            "allow.project": "Bitbucket proje anahtarı; istek ve PR bu projeye ait olmalı.",
            "allow.repo": "Bitbucket repository slug'ı.",
            "allow.epic_ref": "Seçili epic'in tam dal adı, refs/heads/... biçiminde; desen yoktur.",
            "allow.bitbucket_url": "İsteğe bağlı: güvenilen Bitbucket web adresi (https://host, sonda / yok). Jira geliştirme panelindeki PR adresi bununla başlamıyorsa Jira bağı doğrulanmaz.",
            "allow.origin_url": "Checkout'un güvenilen origin adresi; tam metin olarak karşılaştırılır (benzer son ekli başka yol reddedilir), ext::/fd:: gibi yardımcı taşıma yok.",
        },
        example: `[[epic_integration.allow]]\nenvironment = "test"\nproject = "PROJ"\nrepo = "app"\nepic_ref = "refs/heads/epic/example"\norigin_url = "https://git.example.invalid/scm/PROJ/app.git"`,
        note: "Çıktıda merge_permitted ve integration_eligible her zaman false'tur; Jira alt görev bağı, istekte iki Jira anahtarı ve güvenilen bitbucket_url varsa Jira geliştirme panelinden doğrulanabilir; bu yalnız kanıttır, insan onayı değildir. Öneri her zaman blocked kalır. CLI: ted epic-integration check; MCP: ted_epic_integration_check.",
    },
    {
        id: "worklog", title: "Worklog · günlük süre ve Tempo 429",
        description: "Jira/Tempo iş kayıtlarını hazırlayan günlük zamanlayıcı. Otomatik gönderim gerçek kayıt yazar; önce taslağı inceleyin.",
        fields: {
            backend: "tempo (varsayılan) veya jira; kayıt göndereceğiniz sistem.",
            run_at: "Yerel hazırlama/gönderim saati HH:MM; varsayılan 16:50.",
            auto_send: "Varsayılan true; günün taslağını saatte gönderir. Worklog düğmesi ile kapatılabilir.",
            notify: "Gönderim sonucu masaüstü bildirimi; varsayılan true.",
            workdays: "ISO gün numaraları (1=Pazartesi, 7=Pazar), varsayılan [1, 2, 3, 4, 5]; Dosya görünümünde sayı dizisi düzenlenir.",
            day_minutes: "Günlük hedef toplam dakika; 15–960, varsayılan 480.",
            start: "İlk kaydın yerel başlangıç saati HH:MM; varsayılan 08:00.",
            rounding_minutes: "Dağıtılan iş sürelerinin yuvarlama adımı, 1–60 dakika; varsayılan 15.",
            issue_types: "Worklog kabul eden Jira issue tipleri; varsayılan [\"Sub-task\"]. Kendi şemanızdaki adları yazın.",
            jql: "Worklog adaylarını bulan JQL; {issue_types} ve {date} (YYYY-MM-DD) otomatik doldurulur.",
            bitbucket_commits: "Jira geliştirme panelinden iş ve üst iş ile ilişkili Bitbucket commit'lerini sayar; varsayılan true.",
            commit_authors: "Sayılacak commit'lerin yazar adı/e-posta listesi (büyük/küçük harf duyarsız). Boşsa tüm bağlı commit'ler sayılır.",
            repos: "İsteğe bağlı yerel repo yolları; yapılandırılmış git kullanıcısının commit'leri sayılır.",
            key_pattern: "Yerel commit mesajından Jira iş anahtarını çıkaran regex.",
            default_comment: "İş kaydına varsayılan açıklama; Development.",
            "meeting.issue": "Her gün toplantı yazılacak sabit Jira anahtarı (örn. PROJ-123); issue_type yerine kullanılabilir.",
            "meeting.issue_type": "Sabit anahtar yerine bu tipteki ilk uygun aday işe toplantı kaydı ekler.",
            "meeting.minutes": "Toplantı süresi, varsayılan 30; 0 kapatır ve günlük hedefi aşamaz.",
            "meeting.comment": "Toplantı kaydı açıklaması; varsayılan Meeting.",
            attributes: "Tempo'ya her kayıtta gönderilecek iş nitelikleri; örn. [worklog.attributes] altında _Account_ = \"EXAMPLE\". Dosya görünümünü kullanın.",
        },
        example: `[worklog]\nbackend = "tempo"\nrun_at = "16:50"\nauto_send = false\nworkdays = [1, 2, 3, 4, 5]\nday_minutes = 480\nissue_types = ["Sub-task"]\n\n[worklog.meeting]\nminutes = 30\nissue = "PROJ-123"`,
        note: "Tempo 429'da Hangar Retry-After bekleme süresine uyar; önce gönderilmiş satırları yeniden göndermez. Gecikmiş önceki gün için tarihi seçip bekleme bittikten sonra Kalanları gönder'i kullanın. Bunun için ayrı bir config anahtarı yoktur.",
    },
    {
        id: "daemon", title: "Daemon · yerel UI ve önbellek",
        description: "Yerel Hangar arayüzünün bağlantı noktası, çalışma durumu ve önbellek süresi.",
        fields: {
            port: "Yerel loopback UI/API portu, 1–65535; varsayılan 7878. Farklı portta UI adresi de değişir.",
            state_dir: "Taslaklar, raporlar ve yerel çalışma durumu dizini; varsayılan .ted. Göreli yol config klasörüne göredir. Değiştirirseniz önceki kayıtlar otomatik taşınmaz; Hangar kapalıyken .ted klasörünü kopyalayın, eski oturum dizinlerini koruyun.",
            cache_seconds: "Radar üzerinden okunan listelerin/detayların yeniden kullanılma süresi; varsayılan 300 saniye. Yenile düğmesi yeniden okur.",
        },
        example: `[daemon]\nport = 7878\nstate_dir = ".ted"\ncache_seconds = 300`,
    },
    {
        id: "trace", title: "Trace · Graylog log şeması",
        description: "Log araması, transaction gruplama ve detay alanları için Graylog şema eşlemesi. Kimlik bilgileri Radar ayarlarından gelir.",
        fields: {
            range_seconds: "Göreli varsayılan log aralığı; 60–2592000 saniye, varsayılan 3600.",
            limit: "Stream başına mesaj sayısı, 1–300; varsayılan 300.",
            group_by: "Transaction grubu için sırayla denenecek alan adları; en az bir alan gerekir.",
            type_field: "Request/response/error türünü taşıyan Graylog alanı; varsayılan logType.",
            message_fields: "Mesaj gövdesi için sırayla denenecek alan adları; boş olamaz.",
            summary_fields: "Tek satırlık log özetini oluşturan aday alanlar.",
            chunk_field: "Bölünmüş logların parça sıra alanı; boş = birleştirme kapalı.",
            chunk_key: "Aynı bölünmüş logu tanımlayan ortak alanlar.",
            complete_types: "Transaction tamamlandı sayılan log türleri (feResponse, apiResponse, restResponse).",
            error_types: "Transaction hatalı sayılan log türleri; Graylog seviyesi 0–3 de hatadır.",
            search_fields: "Arama alanı seçenekleri: [{ label = \"Correlation ID\", field = \"correlationId\" }]. Dosya görünümünden düzenlenir.",
            detail_fields: "Detay panelinde gösterilecek label/field eşleme listesi; Dosya görünümünü kullanın.",
            types: "Bilinen log türlerinin value, label, color, direction (in/out/boş) eşleme listesi; Dosyada düzenlenir.",
            "environments.name": "UI'de benzersiz ortam adı.",
            "environments.graylog_environment": "Radar'daki Graylog ortam adı (--graylog-environment). Boşsa Radar varsayılan ortamı kullanır.",
            "environments.mcp_summary": "Varsayılan false; Trace/Analyzer CLI/MCP/HTTP sayısal özetleri için açık ortam/stream seçimi. Ham log ve eski kayıtlar paylaşılmaz.",
            "environments.streams": "Stream ID ve etiket listesi; örn. [{ id = \"000000000000000000000001\", label = \"Uygulama\" }].",
            "environments.streams.id": "Graylog stream kimliği.",
            "environments.streams.label": "Stream için görünen isim.",
        },
        example: `[trace]\nrange_seconds = 3600\nlimit = 300\ngroup_by = ["correlationId"]\n\n[[trace.environments]]\nname = "test"\ngraylog_environment = "test"\nmcp_summary = false\nstreams = [{ id = "000000000000000000000001", label = "Uygulama" }]`,
    },
    {
        id: "analyzer", title: "Analiz · hata örüntüleri",
        description: "Graylog'daki kayıtları hata sınıfı veya istenen alan değerine göre gruplar. Geniş aralıkları kontrollü isteklerle tarar.",
        fields: {
            days: "Varsayılan tarama süresi 3 gün, 1–31.",
            limit: "Radar isteği başına kayıt sayısı, 1–300; varsayılan 300.",
            max_messages: "Tarama boyunca azami mesaj; pozitif, varsayılan 6000. Sınırda kısmi sonuç oluşabilir.",
            max_requests: "Tarama boyunca azami Radar çağrısı; pozitif, varsayılan 80.",
            window_seconds: "İlk tarama zaman penceresi, varsayılan 86400 saniye. Sayfa doluysa pencere küçültülür.",
            min_window_seconds: "En küçük tarama penceresi, >0 ve window_seconds'dan büyük olamaz; varsayılan 60.",
            message_fields: "Stack trace metni aday alanları, boş olamaz.",
            url_fields: "İsteğin URL bilgisi için aday Graylog alanları.",
            ignore: "Sınıf veya mesajında bu metinler bulunan grupları (büyük/küçük harf duyarsız) atlar.",
            "queries.id": "Benzersiz sorgu ID'si; harf, rakam, -, _, . kullanılabilir.",
            "queries.label": "Sorgunun görünür adı (en çok 120 karakter).",
            "queries.query": "Tek satır boş olmayan Graylog sorgusu; en çok 4000 karakter.",
            "queries.description": "Sorgunun açıklaması; en çok 500 karakter.",
            "queries.kind": "exception (varsayılan Java exception sınıfı) veya field (alan değerine göre grup).",
            "queries.group_field": "kind=field için gerekli alan adı; Graylog alanı yoksa mesaj JSON'unda noktalı yol denenir (payload.method).",
            "queries.user": "UI'de eklenen sorgu işareti; kullanıcı sorguları state_dir altında ayrıca tutulur.",
        },
        example: `[analyzer]\ndays = 3\nmax_requests = 40\n\n[[analyzer.queries]]\nid = "errors"\nlabel = "Hatalar"\nquery = "level:[0 TO 3]"\nkind = "exception"`,
    },
    {
        id: "compare", title: "Karşılaştır · konfigürasyon dosyaları",
        description: "Yerel kaynak ve deploy config repolarını karşılaştırır, şablonlarla servis ve ortam yollarını çözer. Gizli değerler varsayılan olarak maskelenir.",
        fields: {
            mask_secrets: "Gizli anahtar/değerleri UI ve CLI'da maskele; varsayılan true, kapatmayın.",
            secret_pattern: "Gizli kabul edilen anahtarların regex'i (password, token gibi).",
            secret_value_pattern: "Anahtarı farklı olsa bile değerdeki kimlik bilgilerini (URL içi user:pass gibi) yakalayan regex.",
            backup: "Eski config uyumu için kabul edilir ancak artık yok sayılır; yazmadan önce doğrulanmış yedek her zaman alınır.",
            story_base: "Story karşılaştırmasında taban Git ref'i; boşsa origin/HEAD, origin/main, origin/master sırayla denenir.",
            roots: "[compare.roots] altında ad = dizin eşlemeleri. {ad} path şablonunda çözümlenir.",
            "environments.id": "Benzersiz ortam ID'si; karşılaştırmalar bunu kullanır.",
            "environments.label": "Ortam görünen ismi.",
            "environments.color": "Ortamın UI rengi (örn. #0969da).",
            "environments.kind": "code (varsayılan, yalnız application) veya config (application ve values).",
            "environments.live": "Canlı taraf etiketi; karşılaştırmalar ayrı grupta gösterilir. Tek başına salt okunur kilit değildir.",
            "environments.ref": "İş ağacı yerine okunacak Git ref'i; örn. origin/main. {live} servis canlı sürüm değeri. Ref kullanılan taraf salt okunurdur.",
            "environments.application": "Application dosya yolu şablonu; {ext} yml, yaml, properties dener.",
            "environments.values": "Config ortamının values yol şablonu; {ext} yml, yaml dener.",
            "comparisons.left": "Sol ortam ID; zorunlu.",
            "comparisons.right": "Sağ ortam ID; zorunlu.",
            "comparisons.file": "application (varsayılan) veya values.",
            "services.id": "Benzersiz servis ID'si.",
            "services.label": "Servis görünen adı.",
            "services.vars": "Yol şablonuna eklenecek değişkenler; örn. { repo = \"order-service\", chart = \"order\" }.",
            "services.enabled": "Servisi karşılaştırmaya dahil et; varsayılan true.",
            "services.repository": "Story kontrolünde Bitbucket repo adı; boşsa vars.repo, sonra servis ID'si.",
            "services.paths": "Servise özel ortam bazlı application/values yol geçersiz kılmaları; Dosya görünümünde düzenlenir.",
        },
        example: `[compare]\nmask_secrets = true\n[compare.roots]\nworkspace = "/path/to/workspace"\ndeploy = "/path/to/deploy-configs"\n\n[[compare.environments]]\nid = "repo"\nkind = "code"\napplication = "{workspace}/{repo}/src/main/resources/application.{ext}"\n\n[[compare.environments]]\nid = "dev"\nkind = "config"\napplication = "{deploy}/dev/{chart}/application.{ext}"\n\n[[compare.comparisons]]\nleft = "repo"\nright = "dev"\n\n[[compare.services]]\nid = "order"\nvars = { repo = "order-service", chart = "order" }`,
    },
    {
        id: "releases", title: "Canlı sürümler · release dalları",
        description: "Canlı sürüm listesini Bitbucket release dallarıyla karşılaştırır. Yalnız elle kontrol yapar, deploy başlatmaz.",
        fields: {
            repos: "Servis adı → Bitbucket PROJECT/repo özel eşlemeleri. Örn. { order = \"PROJ/order-service\" }.",
            default_project: "Özel eşlemesi yoksa PROJECT/servis olarak aranacak proje; varsayılan boş.",
            filter: "Bitbucket dal listeleme metin filtresi, boş olamaz; varsayılan release.",
            branch_pattern: "Release sayılan dal regex'i; varsayılan ^release/.",
            skip_pattern: "Daha yeni release olarak sayılmayacak dal regex'i (test/snapshot/hotfix); boş değer hariç tutmayı kapatır.",
            show_newer: "Servis başına görünür yeni dal sayısı; varsayılan 3.",
        },
        example: `[releases]\ndefault_project = "PROJ"\nrepos = { order = "PROJ/order-service" }\nfilter = "release"\nbranch_pattern = '^release/'\nshow_newer = 3`,
    },
    {
        id: "triage", title: "Triage · Jira iş olgunluğu",
        description: "Dış ajana puanlama işi hazırlayan dosya tabanlı mekanizma. Hangar kendisi model çağırmaz; ted triage submit ile sonuç alınır.",
        fields: {
            jql: "Puanlanacak iş sorgusu; boşsa [jira] jql kullanılır.",
            limit: "İş sayısı sınırı 1–100; varsayılan 50.",
            description_chars: "Her iş için saklanacak açıklama karakter sayısı; varsayılan 2500.",
            comments: "Her iş için alınacak son yorum sayısı, varsayılan 3.",
            rubric: "TASK.md'ye eklenecek isteğe bağlı Markdown değerlendirme kılavuzu; çalışma config dizinine göre göreli yol.",
            readiness: "İzin verilen olgunluk etiketleri (en az bir boş olmayan değer); ready, needs_edit, waiting, blocked varsayılan.",
            acceptance_pattern: "Kabul kriteri veya beklenen davranışı belirten açıklama regex'i.",
        },
        example: `[triage]\nlimit = 30\ndescription_chars = 2500\ncomments = 3\nreadiness = ["ready", "needs_edit", "waiting", "blocked"]`,
    },
    {
        id: "agent", title: "Ajanlar · görev çalıştırıcı ve AI gateway",
        description: "Hangar'ın oluşturduğu görev klasöründe sizin seçtiğiniz komutu çalıştırır; model/kimlik bilgisi yönetimi sizdedir.",
        fields: {
            session_root: "Yeni Claude/Copilot Jira oturumları için repo ve .worktrees ortak üst dizininin tam yolu. Boşsa eski otomatik dizin seçimi; mevcut oturumlar taşınmaz. Klasör güveni sağlayıcıya aittir.",
            command: "Program + argüman dizisi. Boşsa çalıştırıcı kapalı. {dir}, {task}, {run}, {session}, {model} şablonları kullanılabilir. Çalıştırılabilir komut gerçek işlemler yapabilir.",
            name: "UI ve oturum günlüğü etiketi; boşsa program adı.",
            mode: "background (varsayılan, etkileşimsiz çıktı) veya terminal (etkileşimli pencere).",
            auto_run: "Eski config uyumluluğu için okunur fakat yeni kokpit UI'si otomatik model başlatmaz; Claude MCP üzerinden yönetilir.",
            terminal: "Özel terminal başlatıcı argümanları; {dir} ve {script} çözülür. Hangar böyle bir pencerenin kapanışını izleyemez.",
            repos: "Servis adına göre klon kimliği (`[agent.repos.<servis>]`: origin_url, path). Development prompt'u katı `pist worktree --from ... --origin-url` için beklenen URL'yi buradan yazar. origin_url ayarda doğrulanmış sayılır (içindeki kimlik bilgisi atılır, asla gösterilmez); yoksa path klonunun `git remote get-url origin` değeri okunur ve prompt'ta \"ayarla doğrulanmadı\" diye işaretlenir. path yedeği yanlış klona karşı koruma sağlamaz; yalnız ayarlı origin_url sağlar.",
            "ai.text_chat_enabled": "Açık izinle CLI metin sohbeti ve Windows yerel prompt iyileştirmesi; varsayılan kapalı.",
            "ai.base_url": "OpenAI uyumlu gateway URL'si, boşsa entegrasyon kapalı. Mevcut Claude kurulumu bunu gerektirmez.",
            "ai.model": "Varsayılan model; boşsa ilk [[agent.ai.models]] kaydı.",
            "ai.models.name": "Gateway'in gerçek model adı; elle listelenir.",
            "ai.models.token_env": "Model token'ını tutan ortam değişkeninin ADI (örn. TED_AI_TOKEN_MODEL_A); tokenın kendisi değil. Hangar süreci bu değişkeni görmelidir.",
        },
        example: `[agent]\ncommand = ["copilot", "-p", "TASK.md dosyasındaki görevi uygula"]\nname = "Copilot"\nmode = "background"\nauto_run = false\n\n[agent.repos.order]\norigin_url = "https://git.example.invalid/scm/PROJ/order-service.git"\n\n[agent.ai]\ntext_chat_enabled = false\nbase_url = "https://ai.example.invalid/v1"\nmodel = "model-a"\n[[agent.ai.models]]\nname = "model-a"\ntoken_env = "TED_AI_TOKEN_MODEL_A"`,
        note: "Önce güvendiğiniz komutu auto_run=false ile deneyin. Gerçek token değerlerini config, örnek veya ekran görüntüsüne yazmayın.",
    },
    {
        id: "release_notes", title: "Release notes · değişiklik notları",
        description: "Commit aralıklarından Jira anahtarı çıkararak dış ajan için release notes görevi hazırlar. Hangar model çağırmaz.",
        fields: { key_pattern: "Commit mesajında Jira anahtarlarını bulan regex; eşleşen benzersiz iş anahtarlarını çıkarır. Örn. \\b[A-Z][A-Z0-9]+-\\d+\\b." },
        example: `[release_notes]\nkey_pattern = '\\b[A-Z][A-Z0-9]+-\\d+\\b'`,
    },
    {
        id: "update", title: "Güncelleme · sürüm kontrolü",
        description: "Sürüm etiketiyle derlenmiş Hangar'ın yayınlanmış aynı paket içindeki Hangar, Radar ve Pist binary'lerini güncellemesi.",
        fields: {
            enabled: "Varsayılan true: resmi release build'i açılışta ve aralıklı kontrol eder, günceller ve daemon yeniden başlar. false otomatik kontrolü kapatır.",
            interval_hours: "Kontrol aralığı, 1–168 saat; varsayılan 6.",
            auto_prepare: "Yeni sürümü arka planda indirip doğrular; kurmaz. Varsayılan kapalı.",
            auto_install: "Hazırlanmış sürümü yalnız Hangar boştayken kurar ve yeniden açar; açık terminal veya çalışan işlem varsa ertelenir. Varsayılan kapalı.",
            repo: "Yayın kaynağı owner/repo; belirtilmezse çalışan binary'nin yayın kaynağı.",
            base: "GitHub veya aynı URL şemasına sahip güvenilir mirror; varsayılan https://github.com.",
            proxy: "Güncelleme curl proxy adresi; belirtilmezse HTTPS_PROXY kullanılır. Kimlik bilgisi yazmayın.",
        },
        example: `[update]\nenabled = true\ninterval_hours = 6`,
    },
];
function configGuideField(path) {
    if (path.length === 1)
        return CONFIG_GUIDE.find((s) => s.id === "genel")?.fields[path[0]];
    const section = CONFIG_GUIDE.find((s) => s.id === path[0]);
    if (!section)
        return undefined;
    let key = path.slice(1).filter((part) => !/^\d+$/.test(part)).join(".");
    // Dictionary keys are user-defined; use the description of their enclosing map.
    while (key) {
        if (Object.prototype.hasOwnProperty.call(section.fields, key))
            return section.fields[key];
        const dot = key.lastIndexOf(".");
        if (dot < 0)
            break;
        key = key.slice(0, dot);
    }
    return undefined;
}
function cfgSearchText(value) {
    // Both ordinary ASCII key names and Turkish descriptions should be findable.
    return value.toLocaleLowerCase("tr").normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/ı/g, "i");
}
// Shared two-pane workspace layout. Ratios belong to each screen (not each
// record) and are stored locally; focus mode is transient and never reloads data.
let splitSequence = 0;
function adjustableSplit(scope, className, left, right, defaultRatio = 0.40) {
    const storageKey = `ted.split.${scope}.ratio`;
    const min = 0.20;
    const max = 0.75;
    const clamp = (value) => Math.max(min, Math.min(max, value));
    let ratio = defaultRatio;
    try {
        const saved = localStorage.getItem(storageKey);
        if (saved !== null && Number.isFinite(Number(saved)))
            ratio = clamp(Number(saved));
    }
    catch { /* Browser storage may be unavailable; layout remains usable. */ }
    const shell = h("div", { class: "adjustable-shell" });
    shell.dataset.splitScope = scope;
    const group = h("div", { class: `${className} adjustable-split` });
    left.classList.add("split-list-pane");
    right.classList.add("split-detail-pane");
    const id = ++splitSequence;
    if (!left.id)
        left.id = `ted-split-left-${id}`;
    if (!right.id)
        right.id = `ted-split-right-${id}`;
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
        try {
            localStorage.setItem(storageKey, String(ratio));
        }
        catch { /* Optional storage. */ }
    }
    function resetLayout() {
        focused = false;
        ratio = defaultRatio;
        try {
            localStorage.removeItem(storageKey);
        }
        catch { /* Optional storage. */ }
        apply();
    }
    focus.addEventListener("click", () => { focused = !focused; apply(); });
    reset.addEventListener("click", resetLayout);
    handle.addEventListener("dblclick", resetLayout);
    handle.addEventListener("keydown", event => {
        let next = ratio;
        switch (event.key) {
            case "ArrowLeft":
                next -= event.shiftKey ? 0.10 : 0.025;
                break;
            case "ArrowRight":
                next += event.shiftKey ? 0.10 : 0.025;
                break;
            case "Home":
                next = min;
                break;
            case "End":
                next = max;
                break;
            default: return;
        }
        event.preventDefault();
        ratio = clamp(next);
        apply();
        persist();
    });
    let activePointer = null;
    handle.addEventListener("pointerdown", event => {
        if (activePointer !== null || event.button !== 0)
            return;
        event.preventDefault();
        activePointer = event.pointerId;
        handle.focus();
        handle.setPointerCapture(event.pointerId);
        group.classList.add("split-dragging");
    });
    handle.addEventListener("pointermove", event => {
        if (activePointer !== event.pointerId)
            return;
        const rect = group.getBoundingClientRect();
        const available = rect.width - handle.offsetWidth;
        if (available <= 0)
            return;
        ratio = clamp((event.clientX - rect.left - handle.offsetWidth / 2) / available);
        apply();
    });
    function stopDrag(event) {
        if (activePointer !== event.pointerId)
            return;
        activePointer = null;
        group.classList.remove("split-dragging");
        if (handle.hasPointerCapture(event.pointerId))
            handle.releasePointerCapture(event.pointerId);
        persist();
    }
    handle.addEventListener("pointerup", stopDrag);
    handle.addEventListener("pointercancel", stopDrag);
    handle.addEventListener("lostpointercapture", stopDrag);
    apply();
    return shell;
}
class UtilityDock {
    constructor(callbacks) {
        this.callbacks = callbacks;
        this.active = null;
        // Content only: the fixed shared toolbar is not included in this height.
        this.height = 340;
        this.maximized = false;
        this.parkingTerminal = false;
        this.dock = document.getElementById("utility-dock");
        this.panels = {
            output: document.getElementById("output-panel"),
            trace: document.getElementById("trace-panel"),
            pods: document.getElementById("pods-panel"),
        };
        this.toggles = {
            terminal: document.getElementById("desktop-terminal"),
            output: document.getElementById("output-toggle"),
            trace: document.getElementById("trace-toggle"),
            pods: document.getElementById("pods-toggle"),
        };
        this.handle = document.getElementById("utility-resize");
        this.maximize = document.getElementById("utility-maximize");
        this.collapse = document.getElementById("utility-collapse");
        // The status bar mirrors the active tab.
        this.onChange = null;
        try {
            const stored = localStorage.getItem("ted.utility.content-height");
            const legacy = localStorage.getItem("ted.utility.height");
            const height = stored !== null ? Number(stored) : legacy !== null ? Number(legacy) - 32 : 340;
            if (height >= 100 && height <= 900)
                this.height = Math.round(height);
        }
        catch { /* optional layout preference */ }
        for (const id of ["output", "trace", "pods"]) {
            this.toggles[id].addEventListener("click", () => this.select(this.active === id ? null : id));
        }
        this.collapse.addEventListener("click", () => this.select(null));
        this.maximize.addEventListener("click", () => {
            if (this.active === "terminal") {
                this.callbacks.maximizeTerminal(!this.maximized);
            }
            else {
                this.maximized = !this.maximized;
                this.apply();
            }
        });
        this.handle.addEventListener("keydown", e => {
            if (e.key !== "ArrowUp" && e.key !== "ArrowDown")
                return;
            e.preventDefault();
            this.resize(this.contentHeight() + (e.key === "ArrowUp" ? 24 : -24));
            this.persist();
        });
        let pointer = null;
        this.handle.addEventListener("pointerdown", e => {
            if (e.button !== 0)
                return;
            pointer = { id: e.pointerId, y: e.clientY, height: this.contentHeight() };
            this.handle.setPointerCapture(e.pointerId);
        });
        this.handle.addEventListener("pointermove", e => {
            if (pointer?.id === e.pointerId)
                this.resize(pointer.height + pointer.y - e.clientY);
        });
        const end = (e) => {
            if (pointer?.id !== e.pointerId)
                return;
            pointer = null;
            this.persist();
        };
        for (const event of ["pointerup", "pointercancel", "lostpointercapture"])
            this.handle.addEventListener(event, end);
        this.apply();
    }
    contentHeight() { return this.dock.getBoundingClientRect().height - 32; }
    preferredHeight() { return this.height; }
    terminalSelected() { return this.active === "terminal"; }
    activePanel() { return this.active; }
    openTerminal() {
        this.stopPolling(this.active);
        this.active = "terminal";
        this.parkingTerminal = false;
        this.maximized = false;
        this.apply();
    }
    // The native host sends layout-only state; there is no PTY IPC on this page.
    nativeChanged(state) {
        if (state.visible && !state.collapsed && !state.detached) {
            // A stale native resize notification may arrive in flight while
            // Output/Trace is parking the terminal. Do not steal the new tab.
            if (this.parkingTerminal)
                return;
            this.stopPolling(this.active);
            this.active = "terminal";
            this.maximized = state.maximized;
            if (Number.isFinite(state.height) && state.height >= 100 && state.height <= 900 && this.height !== Math.round(state.height)) {
                this.height = Math.round(state.height);
                this.persist();
            }
        }
        else {
            this.parkingTerminal = false;
            if (this.active === "terminal") {
                this.active = null;
                this.maximized = false;
            }
        }
        this.apply();
    }
    select(next) {
        const before = this.active;
        if (before === next)
            return;
        this.stopPolling(before);
        this.active = next;
        if (before === "terminal")
            this.parkingTerminal = true;
        if (before === "terminal" || (next && before === null))
            this.callbacks.hideTerminal();
        // The same restored height is shared, but switching panels leaves
        // maximized mode so the user can see which screen they are working in.
        this.maximized = false;
        this.apply();
        if (next === "output")
            this.callbacks.showOutput(true);
        if (next === "pods")
            this.callbacks.showPods(true);
        if (next === "trace")
            this.callbacks.showTrace();
    }
    /** Manual AI proposal adapter. Only Output can change; never park/hide a
     * terminal or alter a different active panel, even if UI state drifted
     * since the proposal preview. No hideTerminal callback is invoked. */
    presentOutputOnly(open) {
        if (this.parkingTerminal || (this.active !== null && this.active !== "output"))
            return false;
        const next = open ? "output" : null;
        if (this.active === next)
            return true;
        this.stopPolling(this.active);
        this.active = next;
        this.maximized = false;
        this.apply();
        if (open)
            this.callbacks.showOutput(true);
        return true;
    }
    // Live panels (Output, Pod logs) poll only while they are the visible tab.
    stopPolling(panel) {
        if (panel === "output")
            this.callbacks.showOutput(false);
        if (panel === "pods")
            this.callbacks.showPods(false);
    }
    resize(height) {
        this.maximized = false;
        this.height = Math.round(Math.max(100, Math.min(900, height)));
        this.apply();
    }
    persist() {
        try {
            localStorage.setItem("ted.utility.content-height", String(this.height));
        }
        catch { /* optional */ }
    }
    apply() {
        const expanded = this.active !== null;
        this.dock.classList.toggle("utility-open", expanded);
        this.dock.classList.toggle("utility-terminal", this.active === "terminal");
        this.dock.classList.toggle("utility-maximized", expanded && this.maximized);
        document.body.classList.toggle("utility-maximized", expanded && this.maximized);
        this.dock.style.setProperty("--utility-height", this.height + "px");
        for (const id of ["terminal", "output", "trace", "pods"]) {
            const selected = this.active === id;
            if (id !== "terminal")
                this.panels[id].hidden = !selected;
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
    constructor() {
        this.keys = [];
        this.active = "";
        this.cap = 8;
        try {
            const saved = JSON.parse(localStorage.getItem("ted.issue-tabs") ?? "{}");
            if (Array.isArray(saved.keys))
                this.keys = [...new Set(saved.keys.filter((k) => typeof k === "string" && /^[A-Z][A-Z0-9_-]*-\d+$/.test(k) && k.length <= 128))].slice(-this.cap);
            if (typeof saved.active === "string" && this.keys.includes(saved.active))
                this.active = saved.active;
        }
        catch { /* stale preferences are disposable */ }
    }
    current() { return this.active; }
    entries() { return this.keys; }
    open(key) {
        if (!this.keys.includes(key))
            this.keys = [...this.keys, key].slice(-this.cap);
        this.active = key;
        this.persist();
    }
    close(key) {
        const index = this.keys.indexOf(key);
        this.keys = this.keys.filter(k => k !== key);
        if (this.active === key)
            this.active = this.keys[Math.min(index, this.keys.length - 1)] ?? "";
        this.persist();
    }
    clearSelection() { this.active = ""; this.persist(); }
    persist() {
        try {
            localStorage.setItem("ted.issue-tabs", JSON.stringify({ keys: this.keys, active: this.active }));
        }
        catch { /* optional */ }
    }
}
const SHELL_THEMES = [["auto", "Otomatik"], ["light", "Aydınlık"], ["dark", "Koyu"], ["obsidian", "Obsidian"]];
const shellDarkQuery = window.matchMedia("(prefers-color-scheme: dark)");
function shellStored(key) {
    try {
        return localStorage.getItem(key);
    }
    catch {
        return null;
    }
}
function shellStore(key, value) {
    try {
        localStorage.setItem(key, value);
    }
    catch { /* optional preference */ }
}
function shellVariantPref() {
    const saved = shellStored("ted.ui.variant");
    // v0.2 is the default. An explicit stored choice (including "classic") wins;
    // a missing or unrecognised value falls back to the default.
    return saved === "classic" || saved === "workspace" ? saved : "experimental";
}
const SHELL_OPTIONAL_SHORTCUTS = [
    ["prs", "PR'lar"], ["services", "Servisler"], ["confluence", "Dokümanlar"],
    ["worklog", "Worklog"], ["approvals", "Onaylar"],
];
function shellIsWorkspace() { return document.documentElement.dataset.uiVariant === "workspace"; }
function shellIsExperimental() { return document.documentElement.dataset.uiVariant === "experimental" || shellIsWorkspace(); }
function shellDetailedPresentation() {
    return shellIsExperimental() && document.documentElement.dataset.uiInfo === "detail";
}
function applyShellShortcut(id, visible) {
    // A visibility preference, never a navigation permission. The active view
    // and approvals with pending badges remain visible via CSS.
    document.querySelector('#sidebar button[data-view="' + id + '"]')?.setAttribute("data-v02-hide", String(!visible));
}
// The original shell controls remain mounted; only their icon child changes.
// Alternate SVGs live in inert templates, never beside classic glyphs in the DOM.
const shellIconOriginals = new Map();
function applyShellIcons(variant) {
    if (variant !== "classic") {
        for (const source of Array.from(document.querySelectorAll("template[data-shell-icon]"))) {
            const button = document.querySelector(source.dataset.shellIcon);
            if (!button || shellIconOriginals.has(button))
                continue;
            const alternate = source.content.firstElementChild?.cloneNode(true);
            if (!alternate)
                continue;
            let classic = button.querySelector(":scope > svg");
            if (button.id === "command-toggle" || button.id === "command-close")
                classic = button.firstChild;
            // Text-only utility tabs retain their text nodes, adding a decorative icon.
            if (classic)
                classic.replaceWith(alternate);
            else
                button.prepend(alternate);
            shellIconOriginals.set(button, { classic, alternate });
        }
    }
    else {
        for (const { classic, alternate } of shellIconOriginals.values()) {
            if (classic)
                alternate.replaceWith(classic);
            else
                alternate.remove();
        }
        shellIconOriginals.clear();
    }
}
// Move the existing navigation controls, not clones. Their handlers, badges and
// current destination are preserved. Reversing the choice restores the original order.
let workspaceTools = null;
const workspaceNavOrigins = new Map();
function refreshWorkspaceNavigationLabel() {
    if (!workspaceTools)
        return;
    const summary = workspaceTools.querySelector("summary");
    const active = workspaceTools.querySelector("button.tab.active");
    const label = document.querySelector("#workspace-nav .chip.on")?.textContent?.trim() || active?.querySelector(".lbl")?.textContent?.trim();
    if (summary)
        summary.textContent = active && label ? "Araçlar · " + label : "Araçlar";
}
function applyWorkspaceNavigation(enabled) {
    const nav = document.querySelector("#sidebar nav");
    if (!nav)
        return;
    if (enabled && !workspaceTools) {
        const tools = document.createElement("details");
        tools.className = "v3-tools";
        const summary = document.createElement("summary");
        summary.textContent = "Araçlar";
        const items = document.createElement("div");
        items.className = "v3-tools-menu";
        tools.append(summary, items);
        for (const tab of Array.from(nav.querySelectorAll(":scope > button.tab"))) {
            if (["issues", "project"].includes(tab.dataset.view ?? ""))
                continue;
            const origin = document.createComment("classic navigation position");
            tab.before(origin);
            workspaceNavOrigins.set(tab, origin);
            items.append(tab);
        }
        nav.append(tools);
        workspaceTools = tools;
        refreshWorkspaceNavigationLabel();
        items.addEventListener("click", e => { if (e.target.closest("button.tab"))
            tools.open = false; });
        tools.addEventListener("keydown", e => { if (e.key === "Escape") {
            tools.open = false;
            summary.focus();
        } });
    }
    else if (!enabled && workspaceTools) {
        for (const [tab, origin] of workspaceNavOrigins)
            origin.replaceWith(tab);
        workspaceNavOrigins.clear();
        workspaceTools.remove();
        workspaceTools = null;
    }
}
function applyShellVariant(variant = shellVariantPref()) {
    document.documentElement.dataset.uiVariant = variant;
    applyShellIcons(variant);
    applyWorkspaceNavigation(variant === "workspace");
    if (!document.documentElement.dataset.uiInfo) {
        document.documentElement.dataset.uiInfo = shellStored("ted.ui.info") === "detail" ? "detail" : "simple";
    }
    for (const [id] of SHELL_OPTIONAL_SHORTCUTS) {
        const button = document.querySelector('#sidebar button[data-view="' + id + '"]');
        if (!button?.hasAttribute("data-v02-hide"))
            applyShellShortcut(id, shellStored("ted.ui.shortcut." + id) !== "hidden");
    }
}
function shellAppearancePanel() {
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
        const variant = select.value === "experimental" || select.value === "workspace" ? select.value : "classic";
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
        const button = document.querySelector('#sidebar button[data-view="' + id + '"]');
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
const SHELL_ACTION_ICONS = { "plus": "<path d=\"M5 12h14\" />\n  <path d=\"M12 5v14\" />", "refresh-cw": "<path d=\"M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8\" />\n  <path d=\"M21 3v5h-5\" />\n  <path d=\"M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16\" />\n  <path d=\"M8 16H3v5\" />", "external-link": "<path d=\"M15 3h6v6\" />\n  <path d=\"M10 14 21 3\" />\n  <path d=\"M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6\" />", "x": "<path d=\"M18 6 6 18\" />\n  <path d=\"m6 6 12 12\" />" };
function shellIconLabel(button, kind, text, experimentalText = "") {
    if (!shellIsExperimental())
        return;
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
    if (!button.getAttribute("aria-label"))
        button.setAttribute("aria-label", text);
}
function shellThemePref() {
    const saved = shellStored("ted.theme");
    return SHELL_THEMES.some(([id]) => id === saved) ? saved : "auto";
}
function applyShellTheme() {
    const pref = shellThemePref();
    const effective = pref === "auto" ? (shellDarkQuery.matches ? "dark" : "light") : pref;
    const root = document.documentElement;
    root.dataset.theme = effective;
    root.dataset.themePref = pref;
    // The desktop host mirrors the resolved theme into its native footer and terminal dock.
    if (window.__TED_NATIVE_STATUS__ && root.dataset.sentTheme !== effective) {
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
function setShellTheme(theme) {
    shellStore("ted.theme", theme);
    applyShellTheme();
}
function cycleShellTheme() {
    const index = SHELL_THEMES.findIndex(([id]) => id === shellThemePref());
    setShellTheme(SHELL_THEMES[(index + 1) % SHELL_THEMES.length][0]);
}
function setShellSidebar(collapsed) {
    document.body.classList.toggle("sb-collapsed", collapsed);
    document.getElementById("sidebar-toggle")?.setAttribute("aria-pressed", String(!collapsed));
    shellStore("ted.sidebar", collapsed ? "collapsed" : "open");
}
function toggleShellSidebar() {
    setShellSidebar(!document.body.classList.contains("sb-collapsed"));
}
function initShellPrefs() {
    applyShellVariant();
    applyShellTheme();
    shellDarkQuery.addEventListener("change", applyShellTheme);
    document.getElementById("theme-toggle")?.addEventListener("click", cycleShellTheme);
    document.getElementById("sidebar-toggle")?.addEventListener("click", toggleShellSidebar);
    setShellSidebar(shellStored("ted.sidebar") === "collapsed");
    initShellSidebarResize();
    // Native docks may finish loading after the first report: resend twice.
    for (const delay of [2000, 6000])
        window.setTimeout(() => { delete document.documentElement.dataset.sentTheme; applyShellTheme(); }, delay);
    // Animate layout changes only after the first paint, never the initial restore.
    requestAnimationFrame(() => requestAnimationFrame(() => document.body.classList.add("shell-ready")));
    document.getElementById("zen-exit")?.addEventListener("click", () => setShellZen(false));
}
// Sidebar width (drag the right edge, arrows when focused, double click resets).
const SHELL_SIDEBAR_MIN = 150, SHELL_SIDEBAR_MAX = 360, SHELL_SIDEBAR_DEFAULT = 188;
// The width we asked for. The laid-out width lags it while the 140ms grid transition runs,
// so drag-end and arrow keys must start from this target, never from a mid-animation measurement.
let shellSidebarTarget = null;
function setShellSidebarWidth(width, persist) {
    const clamped = Math.round(Math.max(SHELL_SIDEBAR_MIN, Math.min(SHELL_SIDEBAR_MAX, width)));
    shellSidebarTarget = clamped;
    document.body.style.setProperty("--sb-w", clamped + "px");
    if (persist)
        shellStore("ted.sidebar.width", String(clamped));
}
function initShellSidebarResize() {
    const handle = document.getElementById("sidebar-resize");
    if (!handle)
        return;
    const saved = Number(shellStored("ted.sidebar.width"));
    if (saved >= SHELL_SIDEBAR_MIN && saved <= SHELL_SIDEBAR_MAX)
        setShellSidebarWidth(saved, false);
    const current = () => shellSidebarTarget ?? Math.round(document.getElementById("sidebar").getBoundingClientRect().width);
    let drag = null;
    handle.addEventListener("pointerdown", e => {
        if (e.button !== 0)
            return;
        drag = { id: e.pointerId, x: e.clientX, width: current() };
        handle.setPointerCapture(e.pointerId);
        document.body.classList.add("sb-resizing");
    });
    handle.addEventListener("pointermove", e => { if (drag && drag.id === e.pointerId)
        setShellSidebarWidth(drag.width + e.clientX - drag.x, false); });
    const end = (e) => {
        if (!drag || drag.id !== e.pointerId)
            return;
        drag = null;
        document.body.classList.remove("sb-resizing");
        setShellSidebarWidth(current(), true);
    };
    handle.addEventListener("pointerup", end);
    handle.addEventListener("pointercancel", end);
    handle.addEventListener("dblclick", () => { setShellSidebarWidth(SHELL_SIDEBAR_DEFAULT, true); });
    handle.addEventListener("keydown", e => {
        if (e.key !== "ArrowLeft" && e.key !== "ArrowRight")
            return;
        e.preventDefault();
        setShellSidebarWidth(current() + (e.key === "ArrowRight" ? 16 : -16), true);
    });
}
// Focus mode hides the title bar, sidebar, tab strip and status bar; the bottom dock stays put.
function setShellZen(on) {
    document.body.classList.toggle("zen", on);
    const exit = document.getElementById("zen-exit");
    if (exit)
        exit.hidden = !on;
}
function toggleShellZen() { setShellZen(!document.body.classList.contains("zen")); }
// Thin progress line while a user-visible request is in flight. Quick calls never flash it.
let shellBusyCount = 0;
let shellBusyTimer;
function shellBusy(delta) {
    shellBusyCount = Math.max(0, shellBusyCount + delta);
    if (shellBusyCount === 0) {
        window.clearTimeout(shellBusyTimer);
        shellBusyTimer = undefined;
        document.body.classList.remove("busy");
    }
    else if (shellBusyTimer === undefined) {
        shellBusyTimer = window.setTimeout(() => { shellBusyTimer = undefined; if (shellBusyCount > 0)
            document.body.classList.add("busy"); }, 250);
    }
}
// Existing Trace query and detail UI, mounted independently from the workspace.
// ---------- Trace ----------
const RANGES = [["15 dk", 900], ["1 saat", 3600], ["6 saat", 21600], ["24 saat", 86400], ["7 gün", 604800], ["30 gün", 2592000], ["60 gün", 5184000]];
// "All" (no field) searches an id across every field, so it looks back 60 days by default.
const ALL_RANGE = 5184000;
const RECENT_KEY = "ted-trace-recent";
// Bound real DOM work, even when a trace query returns thousands of logs.
const TRACE_PAGE_ROWS = 200;
const trace = {
    config: null,
    result: null,
    hidden: new Set(),
    invert: false,
    closed: new Set(),
    selected: "",
    find: "",
    page: 0,
    format: "pretty",
    value: "",
    field: "",
    env: "",
    streams: new Set(),
    range: 0,
};
function arrow(direction) {
    return direction === "in" ? "←" : direction === "out" ? "→" : "•";
}
function clock(ts) {
    const d = new Date(ts);
    if (Number.isNaN(d.getTime()))
        return ts;
    const pad = (n, w = 2) => String(n).padStart(w, "0");
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
}
function prettyText(text) {
    const t = text.trim();
    if (t.startsWith("{") || t.startsWith("[")) {
        try {
            return JSON.stringify(JSON.parse(t), null, 2);
        }
        catch {
            return text;
        }
    }
    if (t.startsWith("<")) {
        let depth = 0;
        return t
            .replace(/>\s*</g, ">\n<")
            .split("\n")
            .map((line) => {
            if (/^<\//.test(line))
                depth = Math.max(0, depth - 1);
            const out = "  ".repeat(depth) + line;
            if (/^<[^!?/][^>]*[^/]>$/.test(line) && !/<\/[^>]+>$/.test(line))
                depth++;
            return out;
        })
            .join("\n");
    }
    return text;
}
function rememberSearch(value) {
    const list = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    const next = [value, ...list.filter((v) => v !== value)].slice(0, 10);
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
    return next;
}
async function copyText(text, button) {
    try {
        await navigator.clipboard.writeText(text);
        const old = button.textContent;
        button.textContent = "Kopyalandı";
        setTimeout(() => (button.textContent = old), 1200);
    }
    catch {
        button.textContent = "Kopyalanamadı";
    }
}
async function renderTrace(target) {
    if (!trace.config) {
        try {
            trace.config = await api("/trace/config");
            trace.range = trace.field === "" ? ALL_RANGE : trace.config.range_seconds;
            trace.env = trace.config.environments[0]?.name ?? "";
        }
        catch (error) {
            showError(target, error);
            return;
        }
    }
    const cfg = trace.config;
    const value = h("input", { class: "grow", type: "search", value: trace.value, placeholder: "Correlation / transaction id veya Graylog sorgusu", ariaLabel: "Aranacak değer" });
    value.setAttribute("list", "trace-recent");
    const recent = h("datalist", { id: "trace-recent" });
    const fillRecent = (items) => recent.replaceChildren(...items.map((v) => h("option", { value: v })));
    try {
        const stored = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
        if (Array.isArray(stored))
            fillRecent(stored.filter((v) => typeof v === "string"));
    }
    catch { /* optional search history */ }
    const field = h("select", { ariaLabel: "Alan" }, h("option", { value: "", textContent: "All" }), ...cfg.search_fields.map((f) => h("option", { value: f.field, textContent: f.label })));
    field.value = trace.field;
    const env = h("select", { ariaLabel: "Ortam" }, ...(cfg.environments.length ? cfg.environments.map((e) => h("option", { value: e.name, textContent: e.name })) : [h("option", { value: "", textContent: "varsayılan" })]));
    env.value = trace.env;
    const range = h("select", { ariaLabel: "Zaman aralığı" }, ...RANGES.map(([label, s]) => h("option", { value: String(s), textContent: label })));
    if (!RANGES.some(([, s]) => s === trace.range))
        range.prepend(h("option", { value: String(trace.range), textContent: `${Math.round(trace.range / 60)} dk` }));
    range.value = String(trace.range);
    field.addEventListener("change", () => {
        const next = field.value === "" ? ALL_RANGE : cfg.range_seconds;
        if (!RANGES.some(([, s]) => s === next))
            return;
        range.value = String(next);
        trace.range = next;
    });
    const streams = h("details", { class: "streams" });
    const drawStreams = () => {
        const current = cfg.environments.find((e) => e.name === env.value)?.streams ?? [];
        for (const id of [...trace.streams])
            if (!current.some((s) => s.id === id))
                trace.streams.delete(id);
        const summary = h("summary", { textContent: trace.streams.size ? `Stream (${trace.streams.size})` : "Stream (hepsi)" });
        streams.replaceChildren(summary, h("div", { class: "menu" }, current.length === 0 ? h("p", { class: "muted", textContent: "Ayarlarda stream yok; tümünde aranır." }) : null, ...current.map((s) => {
            const box = h("input", { type: "checkbox", checked: trace.streams.has(s.id) });
            box.addEventListener("change", () => {
                if (box.checked)
                    trace.streams.add(s.id);
                else
                    trace.streams.delete(s.id);
                summary.textContent = trace.streams.size ? `Stream (${trace.streams.size})` : "Stream (hepsi)";
            });
            return h("label", {}, box, ` ${s.label || s.id}`);
        })));
    };
    drawStreams();
    env.addEventListener("change", drawStreams);
    const search = h("button", { type: "button", class: "primary", textContent: "Ara" });
    const count = h("span", { class: "muted small" });
    const filterBar = h("div", { class: "bar" });
    const list = h("div", { class: "list lanes" });
    const pagePrev = h("button", { type: "button", textContent: "Önceki", ariaLabel: "Önceki trace sayfası" });
    const pageNext = h("button", { type: "button", textContent: "Sonraki", ariaLabel: "Sonraki trace sayfası" });
    const pageInfo = h("span", { class: "muted small", role: "status", ariaLive: "polite" });
    const pages = h("div", { class: "bar trace-pages", hidden: true }, pagePrev, pageInfo, pageNext);
    const detail = h("div", { class: "panel tdet" });
    const foot = h("p", { class: "muted small" });
    const message = h("div");
    const visible = (log, q) => {
        if (trace.hidden.has(log.log_type) === !trace.invert)
            return false;
        return !q || log.summary.toLowerCase().includes(q) || log.message.toLowerCase().includes(q);
    };
    const draw = () => {
        const r = trace.result;
        if (!r) {
            filterBar.replaceChildren();
            pages.hidden = true;
            list.replaceChildren(h("p", { class: "muted pad", textContent: "Bir değer girip arayın. Sonuçlar işlem (transaction) gruplarıyla gelir." }));
            detail.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir loga tıklayın." }));
            foot.textContent = "";
            count.textContent = "";
            return;
        }
        const types = new Map(r.types.map((t) => [t.value, t]));
        const toggleAll = h("button", { type: "button", class: "chip", textContent: trace.closed.size ? "Hepsini aç" : "Hepsini kapat" });
        toggleAll.addEventListener("click", () => {
            if (trace.closed.size)
                trace.closed.clear();
            else
                r.groups.forEach((g) => trace.closed.add(g.id));
            trace.page = 0;
            draw();
        });
        const find = h("input", { type: "search", value: trace.find, placeholder: "Mesaj veya metot ara", ariaLabel: "Sonuçlarda ara" });
        find.addEventListener("input", () => {
            trace.find = find.value;
            trace.page = 0;
            filtered = null;
            drawList(true);
        });
        const chips = r.types.map((t) => {
            const off = trace.hidden.has(t.value) !== trace.invert;
            const chip = h("button", { type: "button", class: `chip${off ? " off" : ""}`, title: t.value }, `${arrow(t.direction)} ${t.label} `, h("span", { class: "muted", textContent: String(t.count) }));
            if (!off)
                chip.style.cssText = `border-color:${t.color};color:${t.color}`;
            chip.addEventListener("click", () => {
                if (trace.hidden.has(t.value))
                    trace.hidden.delete(t.value);
                else
                    trace.hidden.add(t.value);
                trace.page = 0;
                draw();
            });
            return chip;
        });
        const invert = h("button", { type: "button", class: `chip${trace.invert ? " on" : ""}`, textContent: "Invert", title: "Seçimi tersine çevir" });
        invert.addEventListener("click", () => {
            trace.invert = !trace.invert;
            trace.page = 0;
            draw();
        });
        filterBar.replaceChildren(toggleAll, find, ...chips, invert);
        // Reuse only within this immutable fetched result and filter. No log contents
        // are persisted or transmitted by paging, filtering or opening a detail.
        let filtered = null;
        const drawList = (scrollTop = false) => {
            if (!filtered) {
                const q = trace.find.trim().toLowerCase();
                filtered = r.groups.flatMap((g, i) => {
                    const indices = [];
                    g.logs.forEach((log, index) => { if (visible(log, q))
                        indices.push(index); });
                    return indices.length ? [{ g, i, indices }] : [];
                });
            }
            const logicalRows = filtered.reduce((sum, { g, indices }) => sum + 1 + (trace.closed.has(g.id) ? 0 : indices.length), 0);
            const totalPages = Math.max(1, Math.ceil(logicalRows / TRACE_PAGE_ROWS));
            trace.page = Math.max(0, Math.min(trace.page, totalPages - 1));
            const begin = trace.page * TRACE_PAGE_ROWS, end = Math.min(begin + TRACE_PAGE_ROWS, logicalRows);
            let offset = 0;
            const blocks = filtered.flatMap(({ g, i, indices }) => {
                const closed = trace.closed.has(g.id);
                const length = 1 + (closed ? 0 : indices.length), groupStart = offset;
                offset += length;
                if (offset <= begin || groupStart >= end)
                    return [];
                const from = Math.max(0, begin - groupStart - 1), to = Math.max(0, Math.min(indices.length, end - groupStart - 1));
                const logs = closed ? [] : indices.slice(from, to).map(index => ({ index, log: g.logs[index] }));
                const head = h("div", { class: "tgh", tabIndex: 0 }, h("span", { textContent: closed ? "▶" : "▼" }), h("span", { class: "muted mono small", textContent: `#${i + 1}` }), h("span", { class: "key mono small", textContent: g.id }), h("span", { class: "grow" }), g.error ? pill("ERROR", "failed") : g.complete ? pill("OK Complete", "done") : null, h("span", { class: "muted small", textContent: `${indices.length}/${g.logs.length} log${begin > groupStart ? " · devam" : ""}` }));
                const toggle = () => {
                    if (closed)
                        trace.closed.delete(g.id);
                    else
                        trace.closed.add(g.id);
                    drawList(true);
                };
                head.addEventListener("click", toggle);
                head.addEventListener("keydown", (e) => {
                    if (e.key === "Enter")
                        toggle();
                });
                const rows = closed
                    ? []
                    : logs.map(({ log, index }) => {
                        const t = types.get(log.log_type);
                        const key = `${g.id}\u0000${index}`;
                        const row = h("div", { class: `ev${key === trace.selected ? " sel" : ""}${log.error ? " err" : ""}`, tabIndex: 0 }, h("span", { class: "t", textContent: clock(log.timestamp) }), h("span", { class: "s", textContent: `${arrow(t?.direction ?? "")} ${t?.label ?? log.log_type}` }), h("span", { class: "m", textContent: log.summary || log.message.slice(0, 200), title: log.summary }));
                        row.children[1].style.color = t?.color ?? "";
                        const open = () => {
                            trace.selected = key;
                            trace.format = "pretty";
                            list.querySelector(".ev.sel")?.classList.remove("sel");
                            row.classList.add("sel");
                            drawDetail(g, log);
                        };
                        row.addEventListener("click", open);
                        row.addEventListener("keydown", (e) => {
                            if (e.key === "Enter")
                                open();
                        });
                        return row;
                    });
                const block = h("div", { class: "tg" }, head, ...rows);
                block.style.borderLeft = `3px solid ${g.error ? "var(--bad)" : g.complete ? "var(--ok)" : "var(--line)"}`;
                return [block];
            });
            list.replaceChildren(...(blocks.length ? blocks : [h("p", { class: "muted pad", textContent: r.total ? "Filtreye uyan log yok." : "Sonuç yok." })]));
            if (scrollTop)
                list.scrollTop = 0;
            pageInfo.textContent = logicalRows ? `Sayfa ${trace.page + 1}/${totalPages} · ${filtered.reduce((sum, x) => sum + x.indices.length, 0)} eşleşen log` : "0 eşleşen log";
            pages.hidden = totalPages <= 1;
            pagePrev.disabled = trace.page === 0;
            pageNext.disabled = trace.page >= totalPages - 1;
            pagePrev.onclick = () => { trace.page--; drawList(true); };
            pageNext.onclick = () => { trace.page++; drawList(true); };
        };
        const drawDetail = (g, log) => {
            const t = types.get(log.log_type);
            const chunks = log.chunk === null ? [] : g.logs.filter((l) => l.chunk !== null && l.chunk_key === log.chunk_key).sort((a, b) => (a.chunk ?? 0) - (b.chunk ?? 0));
            const shown = trace.format === "merged" ? prettyText(chunks.map((l) => l.message).join("")) : trace.format === "raw" ? log.message : prettyText(log.message);
            const fmt = (name, label, disabled = false) => {
                const b = h("button", { type: "button", class: `chip${trace.format === name ? " on" : ""}`, textContent: label, disabled });
                b.addEventListener("click", () => {
                    trace.format = name;
                    drawDetail(g, log);
                });
                return b;
            };
            const copyMsg = h("button", { type: "button", textContent: "Kopyala" });
            copyMsg.addEventListener("click", () => void copyText(shown, copyMsg));
            const raw = JSON.stringify(log.fields, null, 2);
            const copyRaw = h("button", { type: "button", textContent: "Kopyala" });
            copyRaw.addEventListener("click", () => void copyText(raw, copyRaw));
            const rows = [
                ["Zaman", log.timestamp],
                ["İşlem", g.id],
                ...cfg.detail_fields.map((f) => [f.label, log.fields[f.field] === undefined ? "" : String(log.fields[f.field])]),
                ["Kaynak", log.source],
            ];
            const heading = h("h2", { textContent: `${arrow(t?.direction ?? "")} ${t?.label ?? log.log_type}` });
            heading.style.color = t?.color ?? "";
            detail.replaceChildren(heading, h("dl", { class: "fields" }, ...rows.filter(([, v]) => v).flatMap(([k, v]) => [h("dt", { textContent: k }), h("dd", { textContent: v })])), h("div", { class: "bar" }, h("b", { textContent: "Mesaj" }), h("span", { class: "grow" }), fmt("pretty", "Biçimli"), fmt("raw", "Ham"), fmt("merged", chunks.length > 1 ? `Parçaları birleştir (${chunks.length})` : "Parçaları birleştir", chunks.length < 2), copyMsg), h("pre", { class: "code", textContent: shown || "(boş)" }), h("div", { class: "bar" }, h("b", { textContent: "Ham veri" }), h("span", { class: "grow" }), copyRaw), h("pre", { class: "code", textContent: raw }));
        };
        drawList();
        const [groupId, index] = trace.selected.split("\u0000");
        const group = r.groups.find(g => g.id === groupId);
        const selected = group?.logs[Number(index)];
        if (group && selected)
            drawDetail(group, selected);
        else
            detail.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir loga tıklayın." }));
        count.textContent = `${r.total} log · ${r.groups.length} işlem${r.truncated ? " · Kısmi sonuç" : ""}`;
        const times = r.groups.flatMap((g) => [g.first, g.last]).map((t) => new Date(t).getTime()).filter((t) => !Number.isNaN(t));
        const span = times.length ? Math.max(...times) - Math.min(...times) : 0;
        foot.textContent = `Sorgu: ${r.query} · süre: ${span < 60000 ? `${(span / 1000).toFixed(1)} sn` : `${Math.floor(span / 60000)} dk ${Math.round((span % 60000) / 1000)} sn`}`;
    };
    const run = async () => {
        if (search.disabled)
            return;
        const v = value.value.trim();
        if (!v) {
            value.focus();
            return;
        }
        Object.assign(trace, { value: v, field: field.value, env: env.value, range: Number(range.value) });
        search.disabled = true;
        search.textContent = "Aranıyor…";
        message.replaceChildren();
        try {
            trace.result = await api("/trace/search", {
                method: "POST",
                body: JSON.stringify({ value: v, field: field.value, environment: env.value, streams: [...trace.streams], range_seconds: Number(range.value) }),
            });
            trace.closed.clear();
            trace.page = 0;
            trace.selected = "";
            fillRecent(rememberSearch(v));
            message.replaceChildren(...trace.result.warnings.map((w) => h("p", { class: "warn", textContent: w })));
            draw();
        }
        catch (error) {
            showError(message, error);
        }
        finally {
            search.disabled = false;
            search.textContent = "Ara";
        }
    };
    search.addEventListener("click", () => void run());
    value.addEventListener("keydown", (e) => {
        if (e.key === "Enter")
            void run();
    });
    target.replaceChildren(h("div", { class: "bar" }, value, recent, field, env, range, streams, search, count), message, filterBar, pages, adjustableSplit("trace", "trace-split", list, detail, 0.5), foot);
    draw();
    if (!trace.result && !target.hidden)
        value.focus();
}
function createOutputPanel(panel, onClose, onActivity = () => { }) {
    const channels = [["all", "Tümü"], ["deploy", "Deploy"], ["radar", "Radar"], ["jira", "Jira"],
        ["jenkins", "Jenkins"], ["bitbucket", "Bitbucket"], ["workflow", "Workflow"], ["ai", "AI"], ["ted", "Hangar"]];
    const picker = h("select", { ariaLabel: "Output kanalı" }, ...channels.map(([value, textContent]) => h("option", { value, textContent })));
    const outcome = h("select", { ariaLabel: "Sonuç filtresi" }, ...[["all", "Tüm sonuçlar"], ["error", "Yalnız hatalar"], ["success", "Yalnız başarılı"], ["network", "Yalnız dış çağrılar"]]
        .map(([value, textContent]) => h("option", { value, textContent })));
    const periodicBox = h("input", { type: "checkbox", checked: false, ariaLabel: "Periyodik kayıtları göster" });
    const latest = h("div", { class: "output-summary", role: "status" });
    const rows = h("div", { class: "output-rows", tabIndex: 0, ariaLabel: "İşlem geçmişi" });
    const detail = h("pre", { class: "output-detail", tabIndex: 0, ariaLabel: "İşlem ayrıntısı", textContent: "Ayrıntı için soldan bir kayıt seçin." });
    let selectedId = -1;
    const follow = h("input", { type: "checkbox", checked: true, ariaLabel: "Otomatik kaydır" });
    const close = h("button", { type: "button", textContent: "Kapat", ariaLabel: "Output kapat" });
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    const stageLabels = {
        local_preflight: "Yerel ön kontrol", awaiting_permission: "Yerel onay bekleniyor", comm_started: "İletişim başladı",
        http_result: "HTTP sonucu alındı", response_validation: "Yanıt doğrulaması"
    };
    const statusLabels = {
        running: "Çalışıyor / cevap bekliyor", success: "Tamamlandı", error: "Hata", cancelled: "Durduruldu", waiting: "Beklemede"
    };
    let snapshot = { active: [], history: [] };
    // Cached diagnostic history remains useful during a daemon outage, but is
    // not evidence of the current state. Reopening also requires a fresh read.
    let freshness = "loading";
    let snapshotAt = null;
    let fingerprint = "";
    let timer;
    let pending;
    let generation = 0;
    const elapsedLabels = new Map();
    const clock = (value) => new Date(value).toLocaleTimeString("tr-TR");
    const snapshotClock = (value) => new Date(value).toLocaleString("tr-TR");
    const duration = (entry) => Math.max(0, (Date.parse(entry.finished_at ?? (freshness !== "fresh" && snapshotAt ? snapshotAt : new Date().toISOString())) - Date.parse(entry.started_at)) / 1000).toFixed(1) + "s";
    const matches = (entry) => (periodicBox.checked || !entry.periodic)
        && (picker.value === "all" || entry.channel === picker.value ||
            (picker.value === "radar" && ["jira", "jenkins", "bitbucket"].includes(entry.channel)))
        && (outcome.value === "all" || (outcome.value === "network" ? !!entry.net : entry.status === outcome.value));
    // Only an actually received status is shown; otherwise the stage says how far it got.
    const netSummary = (entry) => {
        const n = entry.net;
        if (!n)
            return "";
        const parts = [n.sent ? "gönderildi" : "yerel, gönderilmedi"];
        if (n.http_status != null)
            parts.push("HTTP " + n.http_status);
        if (n.error_label)
            parts.push(n.error_label);
        return parts.join(" · ");
    };
    function entryRow(entry) {
        const elapsed = h("span", { textContent: duration(entry) });
        if (!entry.finished_at)
            elapsedLabels.set(entry.id, elapsed);
        const label = [entry.action + (entry.build != null ? " #" + entry.build : ""), entry.issue, entry.environment].filter(Boolean).join(" · ");
        const line = h("div", { class: "output-line output-row output-" + entry.status + (entry.id === selectedId ? " selected" : ""), role: "button", tabIndex: 0 }, h("time", { textContent: clock(entry.started_at) }), h("span", { textContent: entry.channel.toUpperCase() }), h("strong", { textContent: statusLabels[entry.status] ?? entry.status }), h("span", {}, label + " · ", elapsed, entry.net ? " · " + netSummary(entry) : entry.detail ? " · " + entry.detail : ""));
        const choose = () => { selectedId = entry.id; showDetail(entry); rows.querySelectorAll(".output-row.selected").forEach(e => e.classList.remove("selected")); line.classList.add("selected"); };
        line.addEventListener("click", choose);
        line.addEventListener("keydown", e => { if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            choose();
        } });
        return line;
    }
    function showDetail(entry) {
        detail.textContent = [
            `${entry.channel.toUpperCase()} · ${entry.action}${entry.build != null ? " #" + entry.build : ""}`,
            freshness === "fresh" ? "" : `Son alınan kayıt · canlı durum doğrulanmadı (${snapshotAt ? snapshotClock(snapshotAt) : "—"})`,
            `Durum: ${statusLabels[entry.status] ?? entry.status}`,
            `Başladı: ${clock(entry.started_at)}`,
            entry.finished_at ? `Bitti: ${clock(entry.finished_at)} (${duration(entry)})` : `Süre: ${duration(entry)} (${freshness === "fresh" ? "sürüyor" : "son kayıt"})`,
            entry.issue ? `İş: ${entry.issue}` : "", entry.environment ? `Ortam: ${entry.environment}` : "",
            ...(entry.net ? [
                `\nDış çağrı: ${entry.net.source} · ${entry.net.operation}`,
                `İstek kimliği (yerel): ${entry.net.request_id}`,
                `Aşama: ${stageLabels[entry.net.stage] ?? entry.net.stage}`,
                `Gerçek gönderim: ${entry.net.sent ? "evet, iletişim başladı" : "hayır, yalnız yerel"}`,
                `HTTP durumu: ${entry.net.http_status != null ? entry.net.http_status : "alınmadı / bilinmiyor"}`,
                `Hata sınıfı: ${entry.net.error_label ?? "yok"}`,
                "URL, başlık, kimlik bilgisi, istek ve yanıt içeriği kaydedilmez. Otomatik yeniden deneme yok."
            ] : []),
            entry.detail ? `\n${entry.detail}` : ""
        ].filter(Boolean).join("\n");
    }
    function draw() {
        const active = snapshot.active.filter(matches);
        const history = snapshot.history.filter(matches);
        // Never interpret a filter or an unverified snapshot as "nothing running".
        if (freshness !== "fresh") {
            latest.replaceChildren(h("span", { class: freshness === "stale" ? "warn" : "muted", textContent: freshness === "loading" ? "Output güncelleniyor…" : snapshotAt ? "Output güncel değil. Hangar bağlantısı yeniden deneniyor." : "Output bilgisi alınamadı. Hangar bağlantısı yeniden deneniyor." }), ...(snapshotAt ? [h("span", { class: "muted", textContent: "Son alınan kayıt: " + snapshotClock(snapshotAt) + " · canlı durum doğrulanmadı." })] : []));
        }
        else {
            const last = [...history].reverse().find(e => e.status === "success");
            latest.replaceChildren(h("span", { textContent: active.length ? active.length + " işlem sürüyor: " + active.map(e => e.action).join(" · ") :
                    snapshot.active.length ? "Seçili filtrede çalışan işlem yok." : "Şu anda çalışan işlem yok." }), h("span", { class: "muted", textContent: last ? "Son başarılı: " + last.action + " · " + clock(last.finished_at ?? last.started_at) : "Seçili filtrede başarılı işlem yok." }));
        }
        const entries = [...history, ...active];
        const oldScroll = rows.scrollTop;
        elapsedLabels.clear();
        const emptyText = !snapshotAt ? "Output kayıtları henüz doğrulanmadı." :
            snapshot.active.length || snapshot.history.length ? "Seçili filtreye uyan kayıt yok." :
                freshness === "fresh" ? "Henüz kayıt yok. Hangar işlemleri burada görünecek." : "Son alınan kayıtta işlem yok; güncel durum bilinmiyor.";
        rows.replaceChildren(...(entries.length ? entries.map(entryRow) : [h("p", { class: "muted", textContent: emptyText })]));
        rows.scrollTop = follow.checked ? rows.scrollHeight : oldScroll;
        // The selected row follows the newest snapshot; clear it when it left the list or filter.
        const current = entries.find(e => e.id === selectedId);
        if (current)
            showDetail(current);
        else if (selectedId !== -1) {
            selectedId = -1;
            detail.textContent = "Ayrıntı için soldan bir kayıt seçin.";
        }
    }
    async function fetchOutput() {
        if (pending || panel.hidden)
            return;
        const controller = new AbortController();
        pending = controller;
        const seq = generation;
        const timeout = window.setTimeout(() => controller.abort(), 3000);
        try {
            const data = await api("/output", { signal: controller.signal });
            if (seq !== generation || panel.hidden)
                return;
            // Browser footer reuses the visible Output snapshot, so it stays fresh
            // without an extra /activity request or polling a hidden full history.
            const validRows = (entries) => Array.isArray(entries) && entries.every(e => e !== null && typeof e === "object" && Number.isFinite(e.id) && typeof e.channel === "string" && typeof e.action === "string" &&
                typeof e.status === "string" && typeof e.started_at === "string" && Number.isFinite(Date.parse(e.started_at)) &&
                (e.finished_at === null || (typeof e.finished_at === "string" && Number.isFinite(Date.parse(e.finished_at)))));
            const next = JSON.stringify(data);
            const changed = next !== fingerprint || freshness !== "fresh";
            // Identical, previously validated snapshots need no repeat row parsing.
            if (changed && (!validRows(data?.active) || !validRows(data?.history)))
                throw new Error("Invalid Output snapshot");
            onActivity(data.active.map(e => e.action).slice(0, 8));
            snapshotAt = new Date().toISOString();
            freshness = "fresh";
            if (changed) {
                snapshot = data;
                fingerprint = next;
                draw();
            }
            else {
                // No large DOM rebuild for unchanged history: update only live durations.
                for (const entry of data.active) {
                    const elapsed = elapsedLabels.get(entry.id);
                    if (elapsed)
                        elapsed.textContent = duration(entry);
                    if (entry.id === selectedId)
                        showDetail(entry);
                }
            }
        }
        catch {
            if (seq === generation && !panel.hidden && freshness !== "stale") {
                freshness = "stale";
                draw();
            }
        }
        finally {
            clearTimeout(timeout);
            if (pending === controller)
                pending = undefined;
        }
    }
    panel.replaceChildren(h("div", { class: "output-toolbar" }, h("strong", { textContent: "OUTPUT" }), picker, outcome, h("label", {}, periodicBox, "Periyodik"), h("label", {}, follow, "Otomatik kaydır"), h("span", { class: "grow" }), refresh, close), latest, adjustableSplit("output", "output-split", rows, h("div", { class: "output-detail-pane" }, detail), 0.62));
    picker.addEventListener("change", draw);
    outcome.addEventListener("change", draw);
    periodicBox.addEventListener("change", draw);
    refresh.addEventListener("click", () => void fetchOutput());
    close.addEventListener("click", onClose);
    const show = (open) => {
        generation++;
        if (timer !== undefined) {
            clearInterval(timer);
            timer = undefined;
        }
        if (!open) {
            pending?.abort();
            pending = undefined;
            return;
        }
        freshness = "loading";
        draw();
        void fetchOutput();
        timer = window.setInterval(() => void fetchOutput(), 1000);
    };
    // Only the fixed local result selector changes. Other user-selected filters
    // and the normal dock guard remain untouched.
    return { show, showErrorsOnly: () => { outcome.value = "error"; draw(); } };
}
const SYMBOL_KINDS = { class: "sınıf", interface: "arayüz", enum: "enum", record: "record", annotation: "annotation", type: "tip", namespace: "namespace", method: "metot", constructor: "yapıcı", function: "fonksiyon" };
const SYMBOL_MAX = 128;
const SEARCH_MIN = 2, SEARCH_MAX = 256, SEARCH_DEBOUNCE = 300, SEARCH_LIMIT = 100;
const SEARCH_REASONS = { candidates: "aday sınırı", time: "süre doldu", bytes: "bayt sınırı doldu", limit: "sonuç sınırı (" + SEARCH_LIMIT + ")", output: "yanıt sınırı", inventory: "dosya sınırı", per_file: "dosya başına hit sınırı" };
const SEARCH_SKIPPED = { not_regular: "normal olmayan dosya", too_large: "büyük dosya", binary: "ikili dosya", non_utf8: "UTF-8 olmayan dosya", changed_during_read: "okunurken değişen dosya", parse_error: "sözdizimi hatalı dosya", unresolved: "çözülemeyen tanım/dosya" };
function safeHitPath(path) {
    return path.length > 0 && !path.startsWith("/") && !/[\\\u0000:]/.test(path) && !path.split("/").some(p => p === "" || p === "." || p === "..");
}
let projectEditorPromise = null;
function loadProjectEditor() {
    const host = window;
    if (host.TedProjectEditor)
        return Promise.resolve(host.TedProjectEditor);
    if (!projectEditorPromise) {
        projectEditorPromise = new Promise((resolve, reject) => {
            const script = h("script", { src: "/project-editor.js", async: true });
            script.addEventListener("load", () => host.TedProjectEditor ? resolve(host.TedProjectEditor) : reject(new Error("Editör açılamadı")), { once: true });
            script.addEventListener("error", () => { script.remove(); reject(new Error("Editör yüklenemedi")); }, { once: true });
            document.head.append(script);
        }).catch(e => { projectEditorPromise = null; throw e; });
    }
    return projectEditorPromise;
}
function fileTrie(paths) {
    const root = { dirs: new Map(), files: [] };
    for (const path of paths) {
        const parts = path.split("/");
        parts.pop();
        let node = root;
        for (const part of parts) {
            let child = node.dirs.get(part);
            if (!child) {
                child = { dirs: new Map(), files: [] };
                node.dirs.set(part, child);
            }
            node = child;
        }
        node.files.push(path);
    }
    return root;
}
function changeLabel(change) {
    if (change.status === "??")
        return "Yeni";
    if (change.status.includes("D"))
        return "Silindi";
    if (change.status.includes("R"))
        return "Taşındı";
    if (change.status.includes("A"))
        return "Eklendi";
    return "Değişti";
}
class ProjectExplorer {
    constructor(onIssue) {
        this.onIssue = onIssue;
        this.target = null;
        this.editor = null;
        this.syncEditorState = null;
        this.generation = 0;
        this.editorEpoch = 0;
        this.reviewShown = false;
        this.key = "";
        this.selected = null;
        this.inspection = null;
        this.data = null;
        this.mode = "files";
        this.baselines = null;
        this.history = null;
        this.commitDetail = null;
        this.historyBusy = false;
        this.historyError = "";
        this.historyEpoch = 0;
        this.liveSelections = new Map();
        this.filter = "";
        this.searchQuery = "";
        this.searchSymbolMode = false;
        this.symbolKind = "";
        this.symbolResult = null;
        this.searchResult = null;
        this.searchBusy = false;
        this.searchError = "";
        this.searchEpoch = 0;
        this.searchTimer = 0;
        this.searchAbort = null;
        this.searchBody = null;
        this.activeFile = "";
        this.buffers = new Map();
        this.selectedTrees = new Map();
        this.lastFiles = new Map();
        this.expanded = new Map();
        this.header = h("div");
        this.treePane = h("div");
        this.editorPane = h("div");
        this.tabs = h("div");
        this.status = h("div");
        this.identity = h("div");
        this.editorAction = h("div");
        window.addEventListener("beforeunload", e => {
            if ([...this.buffers.values()].some(b => b.draft !== b.base)) {
                e.preventDefault();
                e.returnValue = "";
            }
        });
    }
    /** Open files whose text differs from what was last saved; only this view knows them. */
    unsavedFiles() {
        return [...this.buffers.values()].filter(b => b.draft !== b.base).map(b => b.path);
    }
    dispose() {
        this.generation++;
        this.editorEpoch++;
        this.historyEpoch++;
        this.resetSearch();
        this.editor?.destroy();
        this.editor = null;
        this.syncEditorState = null;
        this.target = null;
    }
    request(action, key = this.key, signal) {
        return api("/project", { method: "POST", body: JSON.stringify({ key, ...action }), signal });
    }
    valid(generation) { return generation === this.generation && Boolean(this.target?.isConnected); }
    mount(target, key) {
        this.dispose();
        this.target = target;
        this.key = key;
        this.selected = null;
        this.inspection = null;
        this.data = null;
        this.activeFile = "";
        this.filter = "";
        this.resetHistory();
        this.resetSearch(true);
        this.header = h("div", { class: "project-header" });
        this.treePane = h("div", { class: "project-tree-pane" });
        this.editorPane = h("div", { class: "project-editor-pane" });
        this.tabs = h("div", { class: "project-file-tabs", ariaLabel: "Açık proje dosyaları" });
        this.status = h("div", { class: "project-message", role: "status" });
        this.identity = h("div", { class: "project-identity" });
        this.editorAction = h("div", { class: "project-editor-action" });
        const tabbar = h("div", { class: "project-editor-tabbar" }, this.tabs, this.editorAction);
        const left = h("section", { class: "project-explorer" }, ...(shellIsWorkspace() ? [this.treePane] : [this.header, this.treePane]));
        const right = h("section", { class: "project-detail" }, tabbar, this.editorPane);
        const split = adjustableSplit("project", "split", left, right, 0.24);
        const tools = split.querySelector(".split-tools");
        if (tools)
            tabbar.append(tools);
        target.replaceChildren(h("div", { class: "project-workbench" }, ...(shellIsWorkspace() ? [this.header] : []), split, h("div", { class: "project-statusbar" }, this.identity, this.status)));
        this.drawHeader();
        this.drawTree();
        this.renderEmpty();
        if (key)
            void this.loadTrees();
    }
    drawHeader() {
        const pick = h("button", { type: "button", class: "project-icon", textContent: "+", ariaLabel: "Jira işi seç", title: "Jira işi seç" });
        shellIconLabel(pick, "plus", "Jira işi seç");
        pick.addEventListener("click", () => {
            const dialog = h("dialog", { class: "project-issue-dialog", ariaLabel: "Jira işi seç" });
            const input = h("input", { type: "search", value: this.key, placeholder: "Jira anahtarı", ariaLabel: "Proje Jira anahtarı" });
            const open = h("button", { type: "button", class: "primary", textContent: "İşi aç" });
            const close = h("button", { type: "button", textContent: "İptal" });
            const selectIssue = () => {
                const key = input.value.trim().toUpperCase();
                if (!/^[A-Z][A-Z0-9]*-\d+$/.test(key)) {
                    this.message("Geçerli Jira anahtarı girin.", true);
                    return;
                }
                dialog.close();
                if (this.target) {
                    this.onIssue(key);
                    this.mount(this.target, key);
                }
            };
            open.addEventListener("click", selectIssue);
            close.addEventListener("click", () => dialog.close());
            input.addEventListener("keydown", e => { if (e.key === "Enter")
                selectIssue(); });
            dialog.addEventListener("close", () => dialog.remove(), { once: true });
            dialog.append(h("h3", { textContent: "Jira işi seç" }), h("div", { class: "bar" }, input, open, close));
            document.body.append(dialog);
            dialog.showModal();
            input.focus();
        });
        const reload = h("button", { type: "button", class: "project-icon", textContent: "⟳", ariaLabel: "Yenile", title: "Worktree ve dosyaları yenile", disabled: !this.key });
        shellIconLabel(reload, "refresh-cw", "Yenile");
        reload.addEventListener("click", () => void this.loadTrees());
        const editor = h("button", { type: "button", class: "project-editor-open", textContent: "↗ VS Code", ariaLabel: "VS Code'da aç", title: "Seçili worktree'yi VS Code'da aç", disabled: !this.selected });
        shellIconLabel(editor, "external-link", "VS Code'da aç", "VS Code");
        editor.addEventListener("click", async () => {
            const tree = this.selected;
            if (!tree)
                return;
            try {
                await this.request({ action: "open_editor", tree: tree.id }, tree.profile);
                this.message("Doğrulanmış worktree VS Code'a gönderildi.");
            }
            catch (e) {
                this.message(String(e), true);
            }
        });
        this.editorAction.replaceChildren(editor);
        this.header.replaceChildren(h("div", { class: "project-title" }, h("strong", { textContent: shellIsExperimental() ? "Proje" : "EXPLORER" }), h("span", { class: "grow" }), pick, reload));
        const select = h("select", { ariaLabel: "Worktree seç", disabled: !this.data?.trees.length }, h("option", { value: "", textContent: this.key ? "Worktree seç…" : "Jira işi seç…" }), ...(this.data?.trees ?? []).map(t => h("option", { value: t.id, textContent: t.service + " · " + t.profile })));
        select.value = this.selected?.id ?? "";
        select.addEventListener("change", () => {
            const tree = this.data?.trees.find(t => t.id === select.value);
            if (tree)
                void this.selectTree(tree);
        });
        if (shellIsWorkspace()) {
            const rows = (this.data?.trees ?? []).map(tree => {
                const choose = h("button", { type: "button", class: "v3-repo-choice", ariaPressed: String(this.selected?.id === tree.id), title: tree.path }, h("strong", { textContent: tree.service }), h("span", { class: "muted small", textContent: tree.profile }), h("code", { textContent: tree.branch }), h("span", { class: "muted small mono", title: tree.head, textContent: tree.head.slice(0, 10) }));
                choose.addEventListener("click", () => { if (this.selected?.id !== tree.id)
                    void this.selectTree(tree); });
                return choose;
            });
            this.header.append(h("section", { class: "v3-repos", ariaLabel: "Doğrulanmış repo ve worktree kayıtları" }, h("div", { class: "v3-repo-caption", textContent: "Repo / worktree · " + (this.key || "İş seçilmedi") }), rows.length ? h("div", { class: "v3-repo-cols", ariaHidden: "true" }, ...['Servis', 'Profil', 'Branch', 'HEAD'].map(textContent => h("span", { textContent }))) : null, ...rows, !rows.length ? h("p", { class: "muted small", textContent: this.key ? "Doğrulanmış repo kaydı bekleniyor." : "Jira işi seçin." }) : null, this.data?.skipped ? h("p", { class: "warn small", textContent: this.data.skipped + " worktree doğrulanamadı." }) : null));
        }
        else
            this.header.append(h("div", { class: "project-worktree" }, select));
        this.drawIdentity();
    }
    drawIdentity() {
        const dirty = [...this.buffers.values()].filter(b => b.draft !== b.base).length;
        const active = this.selected ? this.buffers.get(this.bufferId(this.selected.id, this.activeFile)) : null;
        this.identity.replaceChildren(...compact([
            this.selected ? h("span", { title: this.selected.path, textContent: "⑂ " + this.selected.branch }) : h("span", { textContent: this.key || "İş seçilmedi" }),
            this.selected ? h("code", { title: this.selected.head, textContent: this.selected.head.slice(0, 10) }) : null,
            this.selected ? h("span", { class: "project-status-repo", title: this.selected.path, textContent: this.selected.service + " · " + this.selected.profile }) : null,
            active ? h("span", { textContent: "UTF-8 · " + active.source.line_ending.toUpperCase() }) : null,
            dirty ? h("span", { class: "project-status-dirty", textContent: "● " + dirty + " kaydedilmemiş" }) : null
        ]));
    }
    message(text, error = false) {
        this.status.textContent = text;
        this.status.title = text;
        this.status.classList.toggle("error", error);
    }
    async loadTrees() {
        const gen = ++this.generation;
        this.message("Worktree kayıtları doğrulanıyor…");
        try {
            const result = await this.request({ action: "list" });
            if (!this.valid(gen))
                return;
            this.data = result;
            const wanted = this.selected?.id ?? this.selectedTrees.get(this.key);
            const tree = result.trees.find(t => t.id === wanted) ?? (result.trees.length === 1 ? result.trees[0] : null);
            if (tree) {
                await this.selectTree(tree);
                return;
            }
            this.selected = null;
            this.inspection = null;
            this.editor?.destroy();
            this.editor = null;
            this.activeFile = "";
            this.resetHistory();
            this.drawHeader();
            this.drawTree();
            this.renderEmpty();
            this.message(!result.configured ? "Ayarlar → agent.session_root veya Pist workspace tanımlayın." : !result.trees.length ? (result.skipped ? result.skipped + " worktree bulundu, ancak Git/iş branch ilişkisi doğrulanamadı. Jira alt görevlerini ve branch'leri kontrol edin." : "Bu iş için doğrulanmış worktree yok. Pist'te iş worktree'sini hazırlayın.") : "Bir worktree seçin." + (result.skipped ? " Bazı kayıtlar doğrulanamadı." : ""));
        }
        catch (e) {
            if (this.valid(gen))
                this.message(String(e), true);
        }
    }
    async selectTree(tree) {
        const gen = ++this.generation;
        this.editorEpoch++;
        this.editor?.destroy();
        this.editor = null;
        this.selected = tree;
        this.inspection = null;
        this.activeFile = "";
        this.filter = "";
        this.resetHistory();
        this.resetSearch(true);
        this.selectedTrees.set(this.key, tree.id);
        this.drawHeader();
        this.drawTree();
        this.drawTabs();
        this.renderEmpty();
        this.message("Dosya ve Git değişiklikleri okunuyor…");
        try {
            const result = await this.request({ action: "inspect", tree: tree.id }, tree.profile);
            if (!this.valid(gen))
                return;
            this.selected = result.tree;
            this.inspection = result;
            this.drawHeader();
            this.drawTree();
            this.drawTabs();
            this.message(result.truncated ? "Dosya listesi sınırlandı; aradığınız dosya görünmeyebilir." : "Git durumu yerel olarak okundu.");
            if (this.mode === "live" || this.mode === "commits")
                void this.loadBaselines();
            const last = this.lastFiles.get(tree.id);
            if (last && this.buffers.has(this.bufferId(tree.id, last)))
                await this.openFile(last);
        }
        catch (e) {
            if (this.valid(gen))
                this.message(String(e), true);
        }
    }
    drawTree() {
        const data = this.inspection;
        if (!data) {
            this.treePane.replaceChildren(h("p", { class: "muted", textContent: "Worktree seçildiğinde Explorer ve değişiklikler burada görünür." }));
            return;
        }
        const filter = h("input", { type: "search", value: this.filter, placeholder: "Dosya ara…", ariaLabel: "Proje dosyalarında ara" });
        const files = h("button", { type: "button", class: "chip" + (this.mode === "files" ? " on" : ""), textContent: "Explorer" });
        const changes = h("button", { type: "button", class: "chip" + (this.mode === "changes" ? " on" : ""), textContent: "Changes (" + data.changes.length + ")" });
        const live = h("button", { type: "button", class: "chip" + (this.mode === "live" ? " on" : ""), textContent: "Canlı fark" + (this.history ? " (" + this.history.changes.length + ")" : "") });
        const commits = h("button", { type: "button", class: "chip" + (this.mode === "commits" ? " on" : ""), textContent: "Commitler" + (this.history ? " (" + this.history.commits.length + (this.history.truncated ? "+" : "") + ")" : "") });
        const find = h("button", { type: "button", class: "chip" + (this.mode === "search" ? " on" : ""), textContent: "Kod ara" });
        const toolbar = h("div", { class: "project-list-toolbar" }, files, changes, find, live, commits);
        find.addEventListener("click", () => { this.mode = "search"; this.drawTree(); });
        const content = h("div", { class: "project-file-list" });
        files.addEventListener("click", () => { this.mode = "files"; this.drawTree(); });
        changes.addEventListener("click", () => { this.mode = "changes"; this.drawTree(); });
        live.addEventListener("click", () => this.activateHistory("live"));
        commits.addEventListener("click", () => this.activateHistory("commits"));
        if (this.mode !== "search")
            this.resetSearch();
        if (this.mode === "search") {
            this.treePane.replaceChildren(toolbar, this.searchView());
            return;
        }
        if (this.mode === "live" || this.mode === "commits") {
            this.treePane.replaceChildren(toolbar, this.historyView());
            return;
        }
        filter.addEventListener("input", () => { this.filter = filter.value; drawContent(); });
        const byPath = new Map(data.changes.map(c => [c.path, c]));
        const fileButton = (path, full = false) => {
            const change = byPath.get(path);
            const button = h("button", { type: "button", class: "project-file" + (path === this.activeFile ? " active" : ""), title: path,
                ariaLabel: (this.mode === "changes" ? "Farkı aç: " : "Dosyayı aç: ") + path }, h("span", { class: "project-filename", textContent: full ? path : path.split("/").pop() ?? path }), change ? h("span", { class: "project-change", textContent: changeLabel(change), title: change.status }) : null);
            button.addEventListener("click", () => { if (this.mode === "changes")
                void this.openDiff(path);
            else
                void this.openFile(path); });
            return button;
        };
        const expanded = this.expanded.get(data.tree.id) ?? new Set();
        this.expanded.set(data.tree.id, expanded);
        function drawNode(node, prefix = "") {
            const dirs = [...node.dirs.entries()].sort(([a], [b]) => a.localeCompare(b)).slice(0, 500).map(([name, child]) => {
                const path = prefix + name;
                const details = h("details", { class: "project-folder", open: expanded.has(path) }, h("summary", { textContent: name }));
                const drawChildren = () => { if (details.children.length === 1)
                    details.append(h("div", { class: "project-folder-children" }, ...drawNode(child, path + "/"))); };
                if (details.open)
                    drawChildren();
                details.addEventListener("toggle", () => { if (details.open) {
                    expanded.add(path);
                    drawChildren();
                }
                else
                    expanded.delete(path); });
                return details;
            });
            return [...dirs, ...node.files.sort((a, b) => a.localeCompare(b)).slice(0, 500).map(p => fileButton(p)), ...(node.dirs.size > 500 || node.files.length > 500 ? [h("p", { class: "muted pad", textContent: "Bu klasörde ilk 500 öğe; aramayla daraltın." })] : [])];
        }
        const trie = fileTrie(data.files);
        const drawContent = () => {
            const q = this.filter.trim().toLowerCase();
            if (this.mode === "changes") {
                const shown = data.changes.filter(c => !q || c.path.toLowerCase().includes(q));
                content.replaceChildren(...shown.slice(0, 500).map(c => fileButton(c.path, true)), ...(!shown.length ? [h("p", { class: "muted pad", textContent: "Değişiklik yok." })] : []), ...(shown.length > 500 ? [h("p", { class: "muted pad", textContent: "İlk 500 değişiklik; filtreyle daraltın." })] : []));
                return;
            }
            if (q) {
                const shown = data.files.filter(p => p.toLowerCase().includes(q));
                content.replaceChildren(...shown.slice(0, 250).map(p => fileButton(p, true)), ...(!shown.length ? [h("p", { class: "muted pad", textContent: "Dosya bulunamadı." })] : []), ...(shown.length > 250 ? [h("p", { class: "muted pad", textContent: "İlk 250 eşleşme; aramayı daraltın." })] : []));
                return;
            }
            content.replaceChildren(...(data.files.length ? drawNode(trie) : [h("p", { class: "muted pad", textContent: "Git tarafından görünür dosya yok." })]));
        };
        this.treePane.replaceChildren(toolbar, filter, content);
        drawContent();
    }
    resetSearch(clearQuery = false) {
        this.searchEpoch++;
        window.clearTimeout(this.searchTimer);
        this.searchAbort?.abort();
        this.searchAbort = null;
        this.searchResult = null;
        this.symbolResult = null;
        this.searchBusy = false;
        this.searchError = "";
        this.searchBody = null;
        if (clearQuery)
            this.searchQuery = "";
    }
    searchView() {
        const symbol = this.searchSymbolMode;
        const input = h("input", { type: "search", value: this.searchQuery, placeholder: symbol ? "Sembol adı (sınıf, metot, fonksiyon)…" : "Kodda ara (birebir, büyük/küçük harf duyarlı)…", ariaLabel: symbol ? "Projede sembol ara" : "Proje kodunda ara" });
        const textChip = h("button", { type: "button", class: "chip" + (symbol ? "" : " on"), textContent: "Metin" });
        const symbolChip = h("button", { type: "button", class: "chip" + (symbol ? " on" : ""), textContent: "Sembol" });
        const switchTo = (next) => { if (this.searchSymbolMode === next)
            return; this.searchSymbolMode = next; this.resetSearch(); this.drawTree(); };
        textChip.addEventListener("click", () => switchTo(false));
        symbolChip.addEventListener("click", () => switchTo(true));
        const kind = h("select", { ariaLabel: "Sembol türü" }, h("option", { value: "", textContent: "Tüm türler" }), ...Object.entries(SYMBOL_KINDS).map(([k, v]) => h("option", { value: k, textContent: v, selected: k === this.symbolKind })));
        kind.addEventListener("change", () => { this.symbolKind = kind.value; this.scheduleSearch(0); });
        const body = h("div", { class: "project-file-list project-search-results", role: "region", ariaLabel: "Kod arama sonuçları" });
        this.searchBody = body;
        input.addEventListener("input", () => { this.searchQuery = input.value; this.scheduleSearch(); });
        input.addEventListener("keydown", e => { if (e.key === "Enter") {
            e.preventDefault();
            this.scheduleSearch(0);
        } });
        if (this.searchQuery.trim() && !(symbol ? this.symbolResult : this.searchResult) && !this.searchBusy)
            this.scheduleSearch(0);
        else
            this.drawSearch();
        return h("div", { class: "project-search" }, h("div", { class: "project-list-toolbar" }, textChip, symbolChip, ...(symbol ? [kind] : [])), input, body);
    }
    searchValid(q) {
        if (!q.trim())
            return "";
        if (this.searchSymbolMode) {
            if (/[\u0000-\u001f\u007f\s]/.test(q.trim()))
                return "Sembol adı boşluk veya kontrol karakteri içeremez.";
            if (new TextEncoder().encode(q.trim()).length > SYMBOL_MAX)
                return "Sembol adı en çok " + SYMBOL_MAX + " UTF-8 bayt olabilir.";
            return "";
        }
        if (/[\u0000-\u001f\u007f]/.test(q))
            return "Arama metni tek satır olmalı; kontrol karakteri içeremez.";
        if (new TextEncoder().encode(q).length > SEARCH_MAX)
            return "Arama metni en çok " + SEARCH_MAX + " UTF-8 bayt olabilir.";
        if (q.trim().length < SEARCH_MIN)
            return "En az " + SEARCH_MIN + " karakter yazın.";
        return "";
    }
    scheduleSearch(delay = SEARCH_DEBOUNCE) {
        // A new keystroke invalidates every earlier request: abort + epoch.
        this.searchEpoch++;
        window.clearTimeout(this.searchTimer);
        this.searchAbort?.abort();
        this.searchAbort = null;
        const q = this.searchQuery, problem = this.searchValid(q);
        this.searchResult = null;
        this.symbolResult = null;
        this.searchError = problem;
        this.searchBusy = !problem && Boolean(q.trim());
        this.drawSearch();
        if (!this.searchBusy)
            return;
        const epoch = this.searchEpoch;
        this.searchTimer = window.setTimeout(() => void this.runSearch(q, epoch), delay);
    }
    async runSearch(q, epoch) {
        const tree = this.selected;
        if (!tree || epoch !== this.searchEpoch)
            return;
        const gen = this.generation, abort = new AbortController();
        this.searchAbort = abort;
        try {
            if (this.searchSymbolMode) {
                const body = { action: "search_symbols", tree: tree.id, query: q.trim(), limit: SEARCH_LIMIT };
                if (this.symbolKind)
                    body.kind = this.symbolKind;
                const found = await this.request(body, tree.profile, abort.signal);
                if (!this.valid(gen) || epoch !== this.searchEpoch || this.selected?.id !== tree.id)
                    return;
                if (found.tree?.id !== tree.id)
                    throw new Error("Arama başka bir worktree için döndü; sonuç atıldı.");
                const matches = found.matches.filter(m => safeHitPath(m.path) && Number.isInteger(m.line) && m.line > 0 && typeof m.revision === "string" && typeof m.name === "string");
                const invalid = found.matches.length - matches.length;
                this.symbolResult = { ...found, matches, invalid, complete: found.complete && invalid === 0 };
                this.searchBusy = false;
                this.searchError = "";
                this.drawSearch();
                return;
            }
            const result = await this.request({ action: "search_text", tree: tree.id, query: q, limit: SEARCH_LIMIT }, tree.profile, abort.signal);
            if (!this.valid(gen) || epoch !== this.searchEpoch || this.selected?.id !== tree.id)
                return;
            if (result.tree?.id !== tree.id)
                throw new Error("Arama başka bir worktree için döndü; sonuç atıldı.");
            const matches = result.matches.filter(m => safeHitPath(m.path) && Number.isInteger(m.line) && m.line > 0 && typeof m.revision === "string");
            const invalid = result.matches.length - matches.length;
            // A filtered answer is never presented as complete.
            this.searchResult = { ...result, matches, invalid, complete: result.complete && invalid === 0 };
            this.searchBusy = false;
            this.searchError = "";
        }
        catch (e) {
            if (abort.signal.aborted || !this.valid(gen) || epoch !== this.searchEpoch)
                return;
            this.searchBusy = false;
            this.searchResult = null;
            this.searchError = String(e);
        }
        this.drawSearch();
    }
    drawSearch() {
        const body = this.searchBody;
        if (!body)
            return;
        if (this.searchSymbolMode) {
            this.drawSymbols(body);
            return;
        }
        const result = this.searchResult, parts = [];
        if (!this.searchQuery.trim())
            parts.push(h("p", { class: "muted pad", textContent: "Yalnız .java, .rs, .ts, .tsx dosyalarında, seçili worktree'de aranır. Secret benzeri satırlar gizlenir." }));
        if (this.searchBusy)
            parts.push(h("p", { class: "muted pad", role: "status", textContent: "Aranıyor…" }));
        if (this.searchError)
            parts.push(h("p", { class: "error pad", role: "alert", textContent: this.searchError }));
        if (result) {
            const notes = [];
            const reasons = result.partial_reasons.map(r => SEARCH_REASONS[r] ?? r);
            const skipped = Object.entries(result.skipped).filter(([k, v]) => v > 0 && k in SEARCH_SKIPPED).map(([k, v]) => v + " " + SEARCH_SKIPPED[k]);
            const stale = result.stale.hits + result.unverified.hits;
            const badges = [pill(result.complete ? "Tam" : "Kısmi", result.complete ? "done" : "warn")];
            if (result.invalid)
                badges.push(pill(result.invalid + " geçersiz sonuç atıldı", "warn"));
            if (stale)
                badges.push(pill(stale + " eski/doğrulanamayan sonuç atıldı", "warn"));
            const skippedTotal = Object.entries(result.skipped).filter(([k]) => k in SEARCH_SKIPPED).reduce((a, [, v]) => a + v, 0);
            if (skippedTotal)
                badges.push(pill(skippedTotal + " dosya atlandı", "warn"));
            parts.push(h("div", { class: "project-search-summary" }, h("span", { textContent: result.matches.length + " sonuç" }), ...badges));
            if (!result.complete) {
                notes.push("Arama tamamlanmadı" + (reasons.length ? ": " + reasons.join(", ") : "") + ". " + (result.matches.length ? "" : "Sonuç yok ama bu 'kodda yok' demek değildir. ") + "Aramayı daraltın.");
            }
            if (skipped.length)
                notes.push("Atlanan: " + skipped.join(", ") + ".");
            if (result.stale.files || result.unverified.files)
                notes.push("Taramadan sonra değişen dosyalardaki sonuçlar gösterilmedi.");
            for (const n of notes)
                parts.push(h("p", { class: "warn small pad", textContent: n }));
            if (!result.matches.length && result.complete)
                parts.push(h("p", { class: "muted pad", textContent: "Sonuç bulunamadı." }));
            const tree = this.selected;
            let current = "";
            for (const hit of result.matches) {
                if (hit.path !== current) {
                    current = hit.path;
                    parts.push(h("div", { class: "project-search-file", title: hit.path, textContent: hit.path }));
                }
                const row = h("button", { type: "button", class: "project-search-hit" + (hit.masked ? " masked" : ""), title: hit.path + ":" + hit.line, ariaLabel: "Satırı aç: " + hit.path + ":" + hit.line }, h("span", { class: "project-search-line", textContent: String(hit.line) }), h("span", { class: "project-search-text", textContent: hit.masked ? "satır gizlendi (secret benzeri)" : hit.text.trim() }));
                row.addEventListener("click", () => { if (tree && this.selected?.id === tree.id)
                    void this.openFile(hit.path, false, { line: hit.line, revision: hit.revision }); });
                parts.push(row);
            }
        }
        body.replaceChildren(...parts);
    }
    drawSymbols(body) {
        const result = this.symbolResult, parts = [];
        if (!this.searchQuery.trim())
            parts.push(h("p", { class: "muted pad", textContent: "Java, TypeScript ve TSX dosyalarındaki sınıf, arayüz, enum, metot ve fonksiyon tanımları aranır (referans değil). Sonuçta kaynak metin yoktur." }));
        if (this.searchBusy)
            parts.push(h("p", { class: "muted pad", role: "status", textContent: "Aranıyor…" }));
        if (this.searchError)
            parts.push(h("p", { class: "error pad", role: "alert", textContent: this.searchError }));
        if (result) {
            const reasons = result.partial_reasons.map(r => SEARCH_REASONS[r] ?? r);
            const skipped = Object.entries(result.skipped).filter(([k, v]) => v > 0 && k in SEARCH_SKIPPED).map(([k, v]) => v + " " + SEARCH_SKIPPED[k]);
            const stale = result.stale.hits + result.unverified.hits;
            const badges = [pill(result.complete ? "Tam" : "Kısmi", result.complete ? "done" : "warn")];
            if (result.invalid)
                badges.push(pill(result.invalid + " geçersiz sonuç atıldı", "warn"));
            if (stale)
                badges.push(pill(stale + " eski/doğrulanamayan sonuç atıldı", "warn"));
            if (result.unsupported_language_files)
                badges.push(pill(result.unsupported_language_files + " desteklenmeyen dil dosyası", "warn"));
            parts.push(h("div", { class: "project-search-summary" }, h("span", { textContent: result.matches.length + " sembol" }), ...badges));
            if (!result.complete)
                parts.push(h("p", { class: "warn small pad", textContent: "Arama tamamlanmadı" + (reasons.length ? ": " + reasons.join(", ") : "") + ". " + (result.matches.length ? "" : "Sonuç yok ama bu 'sembol yok' demek değildir. ") + "Aramayı daraltın." }));
            if (skipped.length)
                parts.push(h("p", { class: "warn small pad", textContent: "Atlanan: " + skipped.join(", ") + "." }));
            if (result.unsupported_language_files)
                parts.push(h("p", { class: "muted small pad", textContent: "Yalnız Java/TypeScript/TSX taranır; diğer dillerdeki tanımlar bu sonuçta yoktur." }));
            if (!result.matches.length && result.complete)
                parts.push(h("p", { class: "muted pad", textContent: "Sembol bulunamadı." }));
            const tree = this.selected;
            for (const hit of result.matches) {
                const label = SYMBOL_KINDS[hit.kind] ?? hit.kind;
                const row = h("button", { type: "button", class: "project-search-hit", title: hit.path + ":" + hit.line, ariaLabel: "Sembolü aç: " + hit.name + " " + hit.path + ":" + hit.line }, h("span", { class: "project-search-line", textContent: label }), h("span", { class: "project-search-text", textContent: (hit.container ? hit.container + "." : "") + hit.name + "  " + hit.path + ":" + hit.line + (hit.dirty ? "  (değişmiş)" : "") }));
                row.addEventListener("click", () => { if (tree && this.selected?.id === tree.id)
                    void this.openFile(hit.path, false, { line: hit.line, revision: hit.revision }); });
                parts.push(row);
            }
        }
        body.replaceChildren(...parts);
    }
    /** Any change of history identity (tree, baseline, reload, commit, mode)
     * drops a shown summary and cancels its in-flight request, so its rows can
     * never open evidence from a different snapshot. */
    invalidateReview() {
        this.editorEpoch++;
        if (this.reviewShown) {
            this.reviewShown = false;
            this.editorPane.replaceChildren();
            this.message("");
        }
    }
    resetHistory() {
        this.invalidateReview();
        this.historyEpoch++;
        this.baselines = null;
        this.history = null;
        this.commitDetail = null;
        this.historyBusy = false;
        this.historyError = "";
    }
    activateHistory(mode) {
        if (this.mode !== mode)
            this.invalidateReview();
        this.mode = mode;
        this.drawTree();
        if (this.baselines === null && !this.historyBusy)
            void this.loadBaselines();
    }
    async loadBaselines() {
        const tree = this.selected;
        if (!tree)
            return;
        const gen = this.generation, epoch = ++this.historyEpoch;
        this.historyBusy = true;
        this.historyError = "";
        this.drawTree();
        try {
            const result = await this.request({ action: "baselines", tree: tree.id }, tree.profile);
            if (!this.valid(gen) || epoch !== this.historyEpoch)
                return;
            this.baselines = result.baselines;
            this.historyBusy = false;
            const preferred = this.liveSelections.get(tree.id);
            const selection = result.baselines.find(b => b.key === preferred) ?? (result.baselines.length === 1 ? result.baselines[0] : null);
            this.drawTree();
            if (selection)
                await this.loadHistory(selection.key);
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.historyEpoch) {
                this.historyError = String(e);
                this.historyBusy = false;
                this.drawTree();
            }
        }
    }
    async loadHistory(baseline) {
        const tree = this.selected;
        if (!tree)
            return;
        const gen = this.generation, epoch = ++this.historyEpoch;
        this.invalidateReview();
        this.history = null;
        this.commitDetail = null;
        this.historyError = "";
        this.historyBusy = Boolean(baseline);
        this.editorEpoch++;
        if (!baseline) {
            this.liveSelections.delete(tree.id);
            this.drawTree();
            return;
        }
        this.liveSelections.set(tree.id, baseline);
        this.drawTree();
        try {
            const data = await this.request({ action: "history", tree: tree.id, baseline }, tree.profile);
            if (!this.valid(gen) || epoch !== this.historyEpoch)
                return;
            this.history = data;
            this.historyBusy = false;
            this.drawTree();
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.historyEpoch) {
                this.historyError = String(e);
                this.historyBusy = false;
                this.drawTree();
            }
        }
    }
    historyArgs(history) {
        return { baseline: history.baseline.key, base_sha: history.base_sha, head_sha: history.head_sha };
    }
    async loadCommit(commit) {
        const tree = this.selected, history = this.history;
        if (!tree || !history)
            return;
        const gen = this.generation, epoch = ++this.historyEpoch;
        this.invalidateReview();
        this.commitDetail = null;
        this.historyBusy = true;
        this.historyError = "";
        this.editorEpoch++;
        this.drawTree();
        try {
            const result = await this.request({ action: "history_commit", tree: tree.id, ...this.historyArgs(history), commit }, tree.profile);
            if (!this.valid(gen) || epoch !== this.historyEpoch)
                return;
            this.commitDetail = result;
            this.historyBusy = false;
            this.drawTree();
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.historyEpoch) {
                this.historyError = String(e);
                this.historyBusy = false;
                this.drawTree();
            }
        }
    }
    historyView() {
        const tree = this.selected, history = this.history;
        const container = h("div", { class: "project-history" });
        const selector = h("select", { ariaLabel: "Canlı sürüm seç", disabled: this.historyBusy || !this.baselines?.length }, h("option", { value: "", textContent: "Canlı sürüm seç…" }), ...(this.baselines ?? []).map(b => h("option", { value: b.key, textContent: b.key + " · " + b.reference })));
        selector.value = tree ? this.liveSelections.get(tree.id) ?? "" : "";
        selector.addEventListener("change", () => void this.loadHistory(selector.value));
        const reload = h("button", { type: "button", textContent: "⟳", ariaLabel: "Canlı farkı yenile", disabled: this.historyBusy });
        reload.addEventListener("click", () => { this.resetHistory(); void this.loadBaselines(); });
        const reviewButton = h("button", { type: "button", textContent: "İnceleme özeti", ariaLabel: "PR inceleme özetini aç", disabled: this.historyBusy || !this.history });
        reviewButton.addEventListener("click", () => void this.openReviewSummary(this.mode === "commits" ? this.commitDetail?.commit : undefined));
        container.append(h("div", { class: "project-history-select" }, selector, reload, reviewButton));
        if (this.historyBusy)
            container.append(h("p", { class: "muted pad", textContent: "Yerel Git kanıtı okunuyor…" }));
        if (this.historyError)
            container.append(h("p", { class: "error pad", textContent: this.historyError }));
        if (!this.historyBusy && this.baselines?.length === 0)
            container.append(h("p", { class: "muted pad", textContent: "Bu repo için eşleşen canlı sürüm kaydı yok. Ayarlar → Canlı sürümler ve releases.repos eşlemesini kontrol edin." }));
        if (!history)
            return container;
        container.append(h("div", { class: "project-history-context", title: history.base_sha + " → " + history.head_sha }, h("code", { textContent: history.base_sha.slice(0, 8) }), h("span", { textContent: "→" }), h("code", { textContent: history.head_sha.slice(0, 8) })));
        if (!history.ancestor)
            container.append(h("p", { class: "warn small pad", textContent: "Canlı commit branch atası değil. Fark iki commit'in içerik karşılaştırmasıdır; commitler yalnız branch tarafındandır." }));
        const content = h("div", { class: "project-file-list" });
        const search = h("input", { type: "search", placeholder: "Dosya veya commit ara…", ariaLabel: "Canlı fark ve commitlerde ara" });
        const draw = () => {
            const q = search.value.trim().toLowerCase();
            const fileRows = (rows, commit) => {
                const matches = rows.filter(c => c.path.toLowerCase().includes(q));
                return [...matches.slice(0, 500).map(c => {
                        const button = h("button", { type: "button", class: "project-file", title: c.path, ariaLabel: (commit ? "Commit farkını aç: " : "Canlı farkı aç: ") + c.path }, h("span", { class: "project-filename", textContent: c.path }), h("span", { class: "project-change", textContent: changeLabel(c), title: c.status }));
                        button.addEventListener("click", () => void this.openHistoryDiff(c.path, commit));
                        return button;
                    }), ...(matches.length > 500 ? [h("p", { class: "muted pad", textContent: "İlk 500 dosya; filtreyle daraltın." })] : []), ...(!matches.length ? [h("p", { class: "muted pad", textContent: "Commit edilmiş fark yok." })] : [])];
            };
            if (this.mode === "live") {
                content.replaceChildren(...fileRows(history.changes));
                return;
            }
            if (this.commitDetail) {
                const detail = this.commitDetail;
                const back = h("button", { type: "button", textContent: "← Commitler", class: "ghost" });
                back.addEventListener("click", () => { this.invalidateReview(); this.commitDetail = null; this.historyEpoch++; this.editorEpoch++; this.drawTree(); });
                content.replaceChildren(h("div", { class: "project-history-select" }, back, h("code", { textContent: detail.commit.slice(0, 8), title: detail.commit })), h("p", { class: "muted small pad", textContent: "İlk parent → commit" + (detail.parent ? " · " + detail.parent.slice(0, 8) : " · kök commit") }), ...fileRows(detail.changes, detail.commit));
                return;
            }
            const matches = history.commits.filter(c => (c.sha + " " + c.subject + " " + c.author).toLowerCase().includes(q));
            content.replaceChildren(...matches.map(c => {
                const button = h("button", { type: "button", class: "project-commit", title: c.sha, ariaLabel: "Commit aç: " + c.sha.slice(0, 8) }, h("span", { class: "project-commit-subject", textContent: c.subject || "(mesaj yok)" }), h("span", { class: "muted small", textContent: c.sha.slice(0, 8) + " · " + c.author + " · " + c.date.slice(0, 10) }));
                button.addEventListener("click", () => void this.loadCommit(c.sha));
                return button;
            }), ...(!matches.length ? [h("p", { class: "muted pad", textContent: "Branch'e özgü commit yok." })] : []), ...(history.truncated ? [h("p", { class: "muted pad", textContent: "İlk 100 commit gösteriliyor." })] : []));
        };
        search.addEventListener("input", draw);
        container.append(search, content);
        draw();
        return container;
    }
    async openHistoryDiff(path, commit) {
        const tree = this.selected, history = this.history;
        if (!tree || !history)
            return;
        const gen = this.generation, epoch = ++this.editorEpoch;
        // The summary DOM is replaced right now by a history-bound placeholder
        // (still cleared by invalidateReview) so a pending diff can never leave
        // old summary rows visible under a changed baseline/commit.
        this.reviewShown = true;
        this.editorPane.replaceChildren(h("p", { class: "muted pad", textContent: "Commit farkı okunuyor…" }));
        this.message("Commit farkı okunuyor…");
        try {
            const diff = await this.request({ action: commit ? "commit_diff" : "history_diff", tree: tree.id, ...this.historyArgs(history), path, ...(commit ? { commit } : {}) }, tree.profile);
            if (!this.valid(gen) || epoch !== this.editorEpoch || this.history !== history)
                return;
            const label = commit ? "Commit " + commit.slice(0, 8) : history.base_sha.slice(0, 8) + " → " + history.head_sha.slice(0, 8);
            this.renderDiff(diff, label, undefined, () => void this.openStructuralDiff(tree, history, diff, label, commit));
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.editorEpoch) {
                this.reviewShown = false;
                this.editorPane.replaceChildren();
                this.message(String(e), true);
            }
        }
    }
    async openReviewSummary(commit) {
        const tree = this.selected, history = this.history;
        if (!tree || !history)
            return;
        const gen = this.generation, epoch = ++this.editorEpoch;
        this.reviewShown = true;
        const header = h("div", { class: "bar project-editor-header" }, h("b", { textContent: "İnceleme özeti" }), pill(commit ? "Commit " + commit.slice(0, 8) : "Canlı → HEAD"), h("span", { class: "grow" }));
        const content = h("div", { class: "project-structural", ariaLabel: "İnceleme özeti" }, h("p", { class: "muted", textContent: "Değişmez Git kayıtları okunuyor…" }));
        this.editorPane.replaceChildren(header, content);
        this.message("");
        try {
            const result = await this.request({ action: commit ? "review_commit_summary" : "review_summary", tree: tree.id, ...this.historyArgs(history), ...(commit ? { commit } : {}) }, tree.profile);
            if (!this.valid(gen) || epoch !== this.editorEpoch || this.history !== history || this.selected?.id !== tree.id)
                return;
            if (result.schema !== "ted.review_summary.v1" || result.tree !== tree.id || result.base_sha !== history.base_sha || result.head_sha !== history.head_sha || result.to_sha !== (commit ?? history.head_sha) || !result.uncommitted_excluded)
                throw new Error("İnceleme özetinin Git kanıtı değişti; yenileyin.");
            const reasons = { file_limit: "dosya sınırı", time_limit: "süre sınırı", symbol_limit: "sembol sınırı", incomplete_files: "bazı dosyalar çözümlenemedi", lookup_limit: "test arama sınırı", lookup_failed: "bazı test aramaları doğrulanamadı", file_list_limit: "liste sınırı" };
            const names = { added: "Eklendi", removed: "Silindi", changed: "Değişti", reordered: "Sırası değişti" };
            const hintNames = { symbols_removed: "Silinen sembol var", symbols_changed: "İmza/gövde değişti", unclassified_syntax_changes: "Sembol dışı değişiklik", no_conventional_test_changed_in_diff: "Adına uyan test bu farkta değişmedi" };
            const t = result.totals, sy = t.symbols;
            const notes = [
                h("p", { class: "muted small", textContent: "Yalnız commit edilmiş Git kayıtları · yalnız sözdizimi sembolleri. Test adayları dosya adı eşleşmesidir; kapsama veya etki kanıtı değildir. Ayrıntı için normal Git diff." }),
                h("p", { class: "mono small", textContent: t.files + " dosya · " + t.analyzed_files + " çözümlendi · +" + sy.added + " −" + sy.removed + " ~" + sy.changed + " ↕" + sy.reordered + " · farkta değişen test dosyası: " + t.tests_changed_in_diff }),
                ...(result.status === "partial" ? [h("p", { class: "warn", textContent: "Kısmi sonuç: " + result.partial_reasons.map(r => reasons[r] ?? r).join(", ") })] : [])
            ];
            const rows = result.files.map(f => {
                const open = h("button", { type: "button", class: "project-file", title: f.path, ariaLabel: "Git farkını aç: " + f.path }, h("span", { class: "project-filename", textContent: f.path }), h("span", { class: "project-change", textContent: f.git_status + (f.is_test ? " · test" : "") + (f.status !== "compared" ? " · " + f.status + (f.reason ? " (" + f.reason + ")" : "") : "") }));
                open.addEventListener("click", () => { if (this.history !== history || this.selected?.id !== tree.id || (commit !== undefined && this.commitDetail?.commit !== commit))
                    return; void this.openHistoryDiff(f.path, commit); });
                const symbols = f.symbols.map(sym => { const at = sym.after ?? sym.before; return h("div", { class: "project-structural-row" }, pill(names[sym.change] ?? sym.change), h("b", { class: "mono", textContent: at ? at.name : "?" }), h("span", { class: "muted small", textContent: at ? at.kind + " · L" + at.line + (at.end_line !== at.line ? "–" + at.end_line : "") : "" })); });
                const tests = f.test_candidates.map(c => h("div", { class: "muted small mono", textContent: "test adayı (ad eşleşmesi): " + c.path + " · " + (c.evidence === "changed_in_diff" ? "farkta " + (c.git_status ?? "") + (c.to_sha ? " · " + c.to_sha.slice(0, 8) : "") : "bu revizyonda var · " + (c.revision ?? "").slice(0, 8)) }));
                const lookup = f.test_lookup === "incomplete" ? [h("div", { class: "warn small", textContent: "Test adayı araması tamamlanamadı; yokluk anlamına gelmez." })] : [];
                const hints = f.hints.length ? [h("div", { class: "warn small", textContent: f.hints.map(x => hintNames[x] ?? x).join(" · ") })] : [];
                return h("div", {}, open, ...lookup, ...hints, ...symbols, ...(f.symbols_truncated ? [h("div", { class: "muted small", textContent: "+" + f.symbols_truncated + " sembol daha (sınır)" })] : []), ...tests);
            });
            content.replaceChildren(...notes, ...rows, ...(t.files > t.listed_files ? [h("p", { class: "muted small", textContent: "İlk " + t.listed_files + " dosya listelendi." })] : []));
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.editorEpoch) {
                content.replaceChildren(h("p", { class: "error", textContent: String(e) }), h("p", { class: "muted", textContent: "Normal Git diff kullanılabilir." }));
            }
        }
    }
    async openStructuralDiff(tree, history, diff, label, commit) {
        const gen = this.generation, epoch = ++this.editorEpoch;
        const restore = () => { this.editorEpoch++; this.renderDiff(diff, label, undefined, () => void this.openStructuralDiff(tree, history, diff, label, commit)); };
        const header = h("div", { class: "bar project-editor-header" }, h("b", { class: "mono", textContent: diff.path }), pill("Yapısal fark"), h("span", { class: "grow" }));
        const back = h("button", { type: "button", textContent: "Git diff" });
        back.addEventListener("click", restore);
        header.append(back);
        const content = h("div", { class: "project-structural", ariaLabel: "Yapısal fark sonucu" }, h("p", { class: "muted", textContent: "Değişmez Git kayıtları okunuyor…" }));
        this.editorPane.replaceChildren(header, content);
        this.message("");
        try {
            const result = await this.request({ action: commit ? "structural_commit_diff" : "structural_diff", tree: tree.id, ...this.historyArgs(history), path: diff.path, ...(commit ? { commit } : {}) }, tree.profile);
            if (!this.valid(gen) || epoch !== this.editorEpoch || this.history !== history || this.selected?.id !== tree.id)
                return;
            if (result.tree !== tree.id || result.path !== diff.path || result.base_sha !== history.base_sha || result.head_sha !== history.head_sha || result.to_sha !== (commit ?? history.head_sha) || !result.uncommitted_excluded)
                throw new Error("Yapısal farkın Git kanıtı değişti; yenileyin.");
            const statuses = { compared: "Sözdizimi karşılaştırıldı", layout_only: "Yalnız sözdizimi dışındaki boşluklar değişti", identical_source: "Kaynak metni aynı", partial: "Kısmi sonuç; bazı semboller eşleştirilemedi", unsupported: "Bu dosya türü desteklenmiyor", unknown: "Sözdizimi güvenle karşılaştırılamadı" };
            const changeNames = { added: "Eklendi", removed: "Silindi", changed: "Değişti", reordered: "Sırası değişti" };
            const notes = [
                h("p", { class: "muted small", textContent: "Yalnız commit edilmiş Git kayıtları · çalışma ağacındaki kaydedilmiş/kaydedilmemiş düzenlemeler dahil değil. Davranış veya anlamsal eşdeğerlik kanıtı değildir." }),
                h("p", { class: "mono small", textContent: (result.from_sha ?? "Yok") + " → " + result.to_sha }),
                h("p", { class: result.status === "unknown" || result.status === "partial" || result.status === "unsupported" ? "warn" : "", textContent: statuses[result.status] ?? "Bilinmeyen sonuç" })
            ];
            if (result.source_presence?.before === false)
                notes.push(h("p", { class: "warn small", textContent: "Önce (" + (result.from_sha?.slice(0, 8) ?? "parent yok") + "): Bu revizyonda dosya yok." }));
            if (result.source_presence?.after === false)
                notes.push(h("p", { class: "warn small", textContent: "Sonra (" + result.to_sha.slice(0, 8) + "): Bu revizyonda dosya yok." }));
            notes.push(h("p", { class: "muted small", textContent: "Alanlar, başlangıç blokları ve bazı iç içe/enum sabit gövdeleri ayrı sembol satırı olmayabilir. Üst sınıf veya enum satırını ve Git diff'i inceleyin." }));
            if (result.reason) {
                const reasons = {
                    unsupported_language: "Desteklenmeyen dil", source_limit: "Dosya boyutu sınırı aşıldı", binary_or_non_utf8: "Dosya ikili veya UTF-8 değil",
                    parse_error: "Sözdizimi ayrıştırılamadı", grammar_unavailable: "Dil ayrıştırıcısı kullanılamıyor", parse_time_limit: "Ayrıştırma emniyet süresi aşıldı",
                    node_depth_or_time_limit: "Düğüm, derinlik veya emniyet süresi sınırı aşıldı", symbol_limit: "Sembol sayısı sınırı aşıldı",
                    unclassified_tokens: "Bazı sözdizimi parçaları güvenle sınıflandırılamadı", invalid_tree: "Sözdizimi ağacı geçersiz", parser_busy: "Ayrıştırıcı meşgul; yeniden deneyin"
                };
                const side = result.side === "before" ? "Önce" : result.side === "after" ? "Sonra" : "";
                notes.push(h("p", { class: "muted small", title: result.reason, textContent: (reasons[result.reason] ?? "Bilinmeyen ayrıştırma nedeni") + (side ? " · " + side : "") + (result.line ? " · satır " + result.line : "") }));
            }
            if (result.ambiguous_symbols || result.unsupported_symbol_shape)
                notes.push(h("p", { class: "warn small", textContent: "Belirsiz veya desteklenmeyen imzalar atlandı; Git diff ile inceleyin." }));
            if (result.unclassified_syntax_changes)
                notes.push(h("p", { class: "warn small", textContent: "Semboller dışında sözdizimi değişiklikleri var; Git diff ile inceleyin." }));
            const loc = (at) => at ? h("span", { class: "mono small", title: at.revision + ":" + at.path + ":" + at.line, textContent: "L" + at.line + (at.end_line !== at.line ? "–" + at.end_line : "") + " · " + at.revision.slice(0, 8) }) : h("span", { class: "muted small", textContent: "—" });
            const rows = result.changes.map(change => {
                const at = change.after ?? change.before;
                if (!at)
                    return h("p", { class: "warn", textContent: "Eksik sembol kanıtı" });
                return h("div", { class: "project-structural-row" }, pill(changeNames[change.kind] ?? change.kind), h("div", {}, h("b", { class: "mono", textContent: at.name }), h("div", { class: "muted small", textContent: at.kind + (at.arity === null ? "" : " · " + at.arity + " parametre") + " · " + at.id.slice(0, 8) })), loc(change.before), loc(change.after));
            });
            const candidates = result.rename_candidates ?? [];
            if (candidates.length && (candidates.length > 20 || result.status !== "compared" || !result.source_presence?.before || !result.source_presence?.after || !result.from_sha || !["checked", "truncated"].includes(result.rename_candidate_status ?? "")))
                throw new Error("Yeniden adlandırma adayının Git kanıtı geçersiz.");
            const renameRows = candidates.map(pair => {
                const matches = (at, kind) => result.changes.some(c => c.kind === kind && (() => { const loc = kind === "removed" ? c.before : c.after; return loc?.id === at.id && loc.name === at.name && loc.kind === at.kind && loc.line === at.line && loc.end_line === at.end_line && loc.arity === at.arity && loc.path === at.path && loc.revision === at.revision; })());
                if (!pair.before || !pair.after || pair.before.path !== diff.path || pair.after.path !== diff.path || pair.before.revision !== result.from_sha || pair.after.revision !== result.to_sha || pair.confidence !== "low" || pair.evidence !== "unique_same_scope_exact_declaration_except_name" || !matches(pair.before, "removed") || !matches(pair.after, "added"))
                    throw new Error("Yeniden adlandırma adayının Git kanıtı geçersiz.");
                return h("div", { class: "project-structural-row" }, pill("Olası ad değişimi"), h("div", {}, h("b", { class: "mono", textContent: pair.before.name + " → " + pair.after.name }), h("div", { class: "muted small", textContent: "Düşük güven · ad dışındaki bildirim baytları aynı" })), loc(pair.before), loc(pair.after));
            });
            const renameNotes = renameRows.length ? [h("p", { class: "warn small", textContent: "Yalnız aynı kapsamdaki tekil, değişmemiş gövdeli ad değişimi adayları; silinen/eklenen satırlar korunur. Davranışsal eşdeğerlik veya kesin rename kanıtı değildir." })] : [];
            if (result.rename_candidate_status === "truncated")
                renameNotes.push(h("p", { class: "warn small", textContent: "Ad değişimi adayı sınırı aşıldı; yalnız ilk adaylar gösteriliyor." }));
            content.replaceChildren(...notes, ...renameNotes, ...renameRows, ...rows, ...(rows.length ? [] : [h("p", { class: "muted", textContent: result.status === "compared" ? "Desteklenen sembollerde sınıflandırılmış değişiklik yok; Git diff'i inceleyin." : "Git diff ile satır farklarını inceleyebilirsiniz." })]));
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.editorEpoch) {
                content.replaceChildren(h("p", { class: "error", textContent: String(e) }), h("p", { class: "muted", textContent: "Normal Git diff kullanılabilir." }));
            }
        }
    }
    renderDiff(diff, label, open, structural) {
        this.reviewShown = false;
        this.editor?.destroy();
        this.editor = null;
        this.syncEditorState = null;
        this.activeFile = "";
        this.drawTabs();
        this.drawIdentity();
        const pre = h("pre", { class: "project-diff", ariaLabel: "Git diff" });
        const lines = diff.text.split("\n"), fragment = document.createDocumentFragment();
        for (const line of lines.slice(0, 6000)) {
            const kind = line.startsWith("+") && !line.startsWith("+++") ? " added" : line.startsWith("-") && !line.startsWith("---") ? " removed" : line.startsWith("@@") ? " hunk" : "";
            fragment.append(h("div", { class: "project-diff-line" + kind, textContent: line || " " }));
        }
        pre.append(fragment);
        if (lines.length > 6000)
            pre.append(h("p", { class: "muted", textContent: "İlk 6000 satır gösteriliyor. Tam fark için VS Code'u açın." }));
        const syntax = structural ? h("button", { type: "button", textContent: "Yapısal fark" }) : null;
        if (syntax && structural)
            syntax.addEventListener("click", structural);
        this.editorPane.replaceChildren(h("div", { class: "bar project-editor-header" }, h("b", { class: "mono", textContent: diff.path }), pill(label), h("span", { class: "grow" }), syntax, open ?? null), pre);
        this.message("");
    }
    bufferId(tree, path) { return tree + "\u0000" + path; }
    renderEmpty() {
        this.syncEditorState = null;
        this.editorPane.replaceChildren(h("div", { class: "project-empty" }, h("h3", { textContent: "Dosya veya değişiklik seçin" }), h("p", { class: "muted", textContent: "Yalnız seçili Jira işinin doğrulanmış Git worktree'si. Ana klon, Git metadata ve bağlantılı dosyalar düzenlenemez." })));
    }
    drawTabs() {
        const tree = this.selected;
        if (!tree) {
            this.tabs.replaceChildren();
            return;
        }
        this.tabs.replaceChildren(...[...this.buffers.values()].filter(b => b.tree === tree.id).map(b => {
            const open = h("button", { type: "button", textContent: (b.path.split("/").pop() ?? b.path) + (b.draft !== b.base ? " ●" : ""), title: b.path, ariaLabel: "Dosya sekmesi: " + b.path, ariaPressed: String(b.path === this.activeFile) });
            open.addEventListener("click", () => void this.openFile(b.path));
            const close = h("button", { type: "button", textContent: "×", ariaLabel: "Dosyayı kapat: " + b.path });
            shellIconLabel(close, "x", "Dosyayı kapat: " + b.path);
            close.addEventListener("click", () => {
                if (b.busy)
                    return;
                if (b.draft !== b.base && !confirm("Bu dosyanın kaydedilmemiş değişiklikleri bırakılacak. Kapatılsın mı?"))
                    return;
                this.buffers.delete(this.bufferId(b.tree, b.path));
                if (b.path === this.activeFile) {
                    this.editorEpoch++;
                    this.editor?.destroy();
                    this.editor = null;
                    this.activeFile = "";
                    this.renderEmpty();
                }
                this.drawTabs();
                this.drawHeader();
            });
            return h("div", { class: "project-file-tab" + (b.path === this.activeFile ? " active" : "") }, open, close);
        }));
    }
    async openFile(path, force = false, at) {
        const tree = this.selected;
        if (!tree)
            return;
        const id = this.bufferId(tree.id, path);
        let buffer = this.buffers.get(id);
        // A search hit is only trusted after a fresh read of a clean buffer; dirty or busy buffers are kept and never jumped.
        const protectedBuffer = Boolean(buffer && (buffer.busy || buffer.draft !== buffer.base));
        if (at && buffer && !protectedBuffer)
            force = true;
        if (force && buffer?.draft !== buffer?.base && !confirm("Kaydedilmemiş değişiklikler bırakılacak. Diskten yeniden oku?"))
            return;
        if (!buffer && this.buffers.size >= 8) {
            this.message("En fazla 8 dosya sekmesi. Önce bir sekmeyi kapatın.", true);
            return;
        }
        const gen = this.generation;
        const epoch = ++this.editorEpoch;
        const before = buffer, beforeDraft = buffer?.draft, beforeBase = buffer?.base, beforeSource = buffer?.source;
        let raced = false;
        try {
            if (!buffer || force) {
                this.message("Dosya okunuyor…");
                const source = await this.request({ action: "read", tree: tree.id, path }, tree.profile);
                if (!this.valid(gen) || epoch !== this.editorEpoch)
                    return;
                // While the read was in flight the user may have typed or started a save: never overwrite that buffer.
                const now = this.buffers.get(id);
                if (now !== before || (now && (now.busy || now.draft !== beforeDraft || now.base !== beforeBase || now.source !== beforeSource))) {
                    raced = true;
                    buffer = now;
                    if (!now) {
                        this.message("Dosya okuma sırasında kapatıldı.", true);
                        return;
                    }
                    if (this.activeFile === path && this.editor) {
                        this.message("Dosya okunurken düzenleme başladı; düzenleme korundu, satır gösterilmedi.", true);
                        return;
                    }
                }
                else {
                    const base = source.text.replace(/\r\n/g, "\n");
                    buffer = { key: tree.profile, tree: tree.id, path, source, base, draft: base, busy: false };
                    this.buffers.set(id, buffer);
                }
            }
            if (!this.valid(gen) || epoch !== this.editorEpoch)
                return;
            if (!buffer)
                return;
            this.lastFiles.set(tree.id, path);
            this.activeFile = path;
            this.drawTabs();
            this.drawIdentity();
            this.editor?.destroy();
            this.editor = null;
            const exact = Boolean(at) && !raced && !protectedBuffer && !buffer.busy && buffer.draft === buffer.base && buffer.source.revision === at?.revision;
            this.renderEditor(buffer, gen, epoch, exact ? at?.line : undefined);
            if (at && !exact)
                this.message(protectedBuffer || raced ? "Açık düzenleme korundu; satır gösterilmedi (disk revizyonu farklı olabilir)." : "Dosya arama sonrası değişti; satır gösterilmedi. Aramayı yenileyin.", true);
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.editorEpoch)
                this.message(String(e), true);
        }
    }
    renderEditor(buffer, gen, epoch, line) {
        const save = h("button", { type: "button", class: "primary", textContent: "Kaydet", disabled: !buffer.source.editable || buffer.draft === buffer.base || buffer.busy });
        const reload = h("button", { type: "button", textContent: "Diskten yenile" });
        const state = h("span", { class: "muted small", textContent: buffer.source.editable ? buffer.draft !== buffer.base ? "Kaydedilmemiş değişiklik" : "Diskteki revizyon" : "Salt okunur dosya" });
        const host = h("div", { class: "project-editor-host" }, h("p", { class: "muted pad", textContent: "Editör yükleniyor…" }));
        const update = () => {
            save.disabled = !buffer.source.editable || buffer.draft === buffer.base || buffer.busy;
            state.textContent = buffer.busy ? "Kaydediliyor…" : !buffer.source.editable ? "Salt okunur dosya" : buffer.draft === buffer.base ? "Diskteki revizyon" : "Kaydedilmemiş değişiklik";
        };
        this.syncEditorState = update;
        const doSave = () => void this.saveBuffer(buffer, update);
        save.addEventListener("click", doSave);
        reload.addEventListener("click", () => { if (!buffer.busy)
            void this.openFile(buffer.path, true); });
        this.editorPane.replaceChildren(h("div", { class: "bar project-editor-header" }, h("strong", { class: "mono", textContent: buffer.path }), state, h("span", { class: "grow" }), reload, save), host);
        save.title = "Yalnız disk dosyasını kaydet; commit/push yok. Aynı dosyayı ajan düzenliyorsa önce durdurun.";
        this.message("");
        void loadProjectEditor().then(module => {
            if (!this.valid(gen) || epoch !== this.editorEpoch)
                return;
            host.replaceChildren();
            this.editor = module.mount(host, { path: buffer.path, text: buffer.draft, readOnly: !buffer.source.editable, line, nonce: document.querySelector('meta[name="ted-style-nonce"]')?.content ?? "",
                onChange: text => {
                    const wasDirty = buffer.draft !== buffer.base;
                    buffer.draft = text;
                    update();
                    if (wasDirty !== (buffer.draft !== buffer.base)) {
                        this.drawTabs();
                        this.drawHeader();
                    }
                }, onSave: doSave });
        }).catch(e => {
            if (!this.valid(gen) || epoch !== this.editorEpoch)
                return;
            // A native textarea is a bounded, safe fallback if the lazy bundle fails.
            const fallback = h("textarea", { value: buffer.draft, readOnly: !buffer.source.editable, ariaLabel: "Dosya editörü", class: "project-fallback" });
            fallback.addEventListener("input", () => { buffer.draft = fallback.value; update(); this.drawTabs(); });
            host.replaceChildren(fallback);
            this.message(String(e) + "; temel metin editörü kullanılıyor.", true);
        });
    }
    async saveBuffer(buffer, update) {
        if (buffer.busy || !buffer.source.editable || buffer.draft === buffer.base)
            return;
        if (!confirm(buffer.path + " dosyasını yalnız " + buffer.key + " worktree'sinde kaydet? Git commit/push yapılmaz."))
            return;
        const generation = this.generation;
        const sent = buffer.draft;
        buffer.busy = true;
        update();
        try {
            const result = await this.request({ action: "save", tree: buffer.tree, path: buffer.path, expected_revision: buffer.source.revision, content: sent, confirmed: true }, buffer.key);
            buffer.source = result;
            buffer.base = result.text.replace(/\r\n/g, "\n");
            if (buffer.draft === sent)
                buffer.draft = buffer.base;
            if (this.valid(generation)) {
                this.message("Dosya kaydedildi. Commit veya push yapılmadı.");
                this.drawTabs();
                this.drawHeader();
                const tree = this.selected;
                if (tree?.id === buffer.tree) {
                    try {
                        const inspected = await this.request({ action: "inspect", tree: tree.id }, tree.profile);
                        if (this.valid(generation) && this.selected?.id === tree.id) {
                            this.inspection = inspected;
                            this.selected = inspected.tree;
                            this.drawTree();
                        }
                    }
                    catch { /* save already succeeded; manual refresh remains available */ }
                }
            }
        }
        catch (e) {
            if (this.valid(generation))
                this.message(String(e) + " · Yerel düzenlemen bellekte korunuyor.", true);
        }
        finally {
            buffer.busy = false;
            update();
            if (this.target?.isConnected) {
                if (this.selected?.id === buffer.tree && this.activeFile === buffer.path)
                    this.syncEditorState?.();
                this.drawHeader();
                this.drawTabs();
            }
        }
    }
    async openDiff(path) {
        const tree = this.selected;
        if (!tree)
            return;
        const gen = this.generation;
        const epoch = ++this.editorEpoch;
        this.message("Git farkı okunuyor…");
        try {
            const diff = await this.request({ action: "diff", tree: tree.id, path }, tree.profile);
            if (!this.valid(gen) || epoch !== this.editorEpoch)
                return;
            const open = h("button", { type: "button", textContent: "Dosyayı aç", disabled: this.inspection?.changes.some(c => c.path === path && c.status.includes("D")) ?? false });
            open.addEventListener("click", () => void this.openFile(path));
            this.renderDiff(diff, diff.kind === "untracked" ? "Yeni dosya" : "HEAD → çalışma ağacı", open);
        }
        catch (e) {
            if (this.valid(gen) && epoch === this.editorEpoch)
                this.message(String(e), true);
        }
    }
}
// Local advisory projections. These UI panels consume the same Rust read
// models as CLI/MCP; they do not derive authority, request remote evidence,
// or launch an operation. All data is rendered as text, never HTML.
const LOCAL_UNKNOWN = "Bilinmiyor";
function localRecord(value) {
    if (!value || typeof value !== "object" || Array.isArray(value))
        throw new Error("Yerel kayıt biçimi doğrulanamadı.");
    return value;
}
function localRows(value, limit) {
    if (!Array.isArray(value) || value.length > limit)
        throw new Error("Yerel kayıt kapsamı doğrulanamadı.");
    return value.map(localRecord);
}
function localCount(value) {
    if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0)
        throw new Error("Yerel kayıt sayısı doğrulanamadı.");
    return value;
}
function localText(value) {
    return typeof value === "string" && value.length > 0 && value.length <= 512 ? value : LOCAL_UNKNOWN;
}
function localRevision(value) {
    return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? String(value) : LOCAL_UNKNOWN;
}
function localDigest(value) {
    return typeof value === "string" && /^[a-f0-9]{64}$/.test(value) ? value : LOCAL_UNKNOWN;
}
function localKey(value) {
    return typeof value === "string" && value.length <= 80 && /^[A-Z][A-Z0-9]*-[1-9][0-9]*$/.test(value);
}
function localLabel(value, labels) {
    return typeof value === "string" && Object.prototype.hasOwnProperty.call(labels, value) ? labels[value] : LOCAL_UNKNOWN;
}
const LOCAL_SOURCE_LABELS = {
    recorded: "Kayıt okundu · canlı doğrulanmadı", missing: "Yerel kayıt yok",
    unavailable: "Kayıt erişilemiyor", oversized: "Kayıt sınırı aşıldı",
    changed: "Okuma sırasında değişti", invalid: "Kayıt geçersiz",
};
const LOCAL_COVERAGE_LABELS = {
    recorded_scope: "Kayıt kapsamı", partial: "Eksik / belirsiz kapsam", oversized: "Sınır aşıldı · satırlar gösterilmedi",
};
const LOCAL_ANALYSIS_LABELS = {
    current_recorded: "Yerel onay revizyonu eşleşiyor", missing: "Yerel analiz/onay yok",
    draft: "Yerel taslak", unapproved: "Onay kaydı yok", incomplete: "Eksik taslak / soru çözümü", stale: "Onay revizyonu eski",
    ambiguous: "Belirsiz kayıt", invalid: "Geçersiz kayıt",
};
const LOCAL_BINDING_LABELS = {
    current_recorded: "Yerel bağ eşleşiyor", planning_only: "Sadece plan", incomplete: "Kimlik eksik",
    mismatch: "Kimlik uyuşmuyor", needs_review: "Bağ incelemesi gerekli", ambiguous: "Belirsiz bağ", invalid: "Geçersiz bağ",
};
const LOCAL_STATUS_LABELS = { todo: "Yapılacak (kayıt)", doing: "Sürüyor (kayıt)", done: "Bitti (kayıt)", blocked: "Engelli (kayıt)" };
const LOCAL_SESSION_LABELS = { open_recorded: "Açık kayıt", ended_recorded: "Kapalı kayıt", prepared_recorded: "Hazırlanmış kayıt", unknown: LOCAL_UNKNOWN };
const LOCAL_SCOPE_LABELS = {
    recorded_match_only: "Yerel bağ eşleşiyor", unbound: "Bağ yok", mismatch: "Bağ uyuşmuyor", ambiguous_or_invalid_record: "Belirsiz/geçersiz kayıt", unknown: LOCAL_UNKNOWN,
};
const LOCAL_QUEUE_CATEGORIES = {
    safety_hold: "Önce engeli incele", approval: "Refinement / onay", package_identity_review: "Paket kimliği",
    recorded_progress: "İlerleme doğrulaması", next_action: "Sıradaki inceleme",
};
const LOCAL_QUEUE_ACTIONS = {
    inspect_local_refinement: "Yerel refinement kaydını incele",
    inspect_local_record: "Okunamayan yerel kaydı incele",
    inspect_recorded_blockers: "Kayıtlı engelleri incele",
    inspect_refinement_record: "Refinement kaydını incele",
    inspect_refinement_approval: "Refinement onayını incele",
    verify_approved_session_scope: "Onaylı oturumun kapsamını doğrula",
    inspect_package_binding: "Paket bağını incele",
    inspect_approved_scope_for_packages: "Paketler için onaylı kapsamı incele",
    inspect_development_preflight_requirements: "Development ön koşullarını incele",
    verify_progress_from_authoritative_sources: "İlerlemeyi yetkili kaynaklardan doğrula",
};
const LOCAL_REASON_LABELS = {
    no_local_work_record: "Yerel iş kaydı bulunamadı", local_source_unavailable_or_invalid: "Yerel kaynak doğrulanamadı",
    local_package_blocked: "Yerel pakette engel kayıtlı", same_session_scope_not_observed: "Aynı oturum kapsamı gözlenmedi",
    local_package_scope_not_exact: "Yerel paket kapsamı kesin değil", no_recorded_packages: "Kayıtlı paket yok",
    local_packages_recorded_todo: "Yerel paketler yapılacak olarak kayıtlı",
    local_session_activity_record_at_least_24h_old: "En son yerel oturum kaydı en az 24 saat eski",
    current_progress_not_observed: "Güncel ilerleme gözlenmedi",
    no_local_analysis_record: "Yerel analiz kaydı yok", conflicting_approval_records: "Çelişkili onay kayıtları",
    no_approval_record: "Onay kaydı yok", invalid_recorded_timestamp: "Geçersiz kayıt zamanı",
    approval_revision_or_draft_changed: "Onay revizyonu veya taslak değişti", approval_precedes_draft_update: "Onay, taslak güncellemesinden önce",
    exact_recorded_approval_only: "Yalnızca yerel onay eşleşmesi", incomplete_draft_or_question_resolution: "Taslak / soru çözümü eksik",
    invalid_package_id: "Paket kimliği geçersiz", duplicate_package_id: "Paket kimliği tekrar ediyor",
    execution_identity_empty: "İşlem kimliği yok", duplicate_service_repository_or_child: "Servis/repo/alt iş çakışıyor",
    missing_execution_identity: "İşlem kimliği eksik", no_exact_configured_service_repo: "Ayarda kesin servis/repo eşleşmesi yok",
    invalid_child_or_branch: "Alt iş/branch geçersiz", local_package_binding_review_required: "Yerel paket bağı incelemeye açık",
    exact_local_binding_only: "Yalnızca kesin yerel bağ",
};
function localReason(value) {
    // Unknown vocabulary remains unknown; never surface an unexpected payload
    // as a diagnostic or a success badge.
    return localLabel(value, LOCAL_REASON_LABELS);
}
function localFact(label, value) {
    return h("div", { class: "local-work-fact" }, h("dt", { textContent: label }), h("dd", { textContent: value }));
}
function localFacts(...rows) {
    return h("dl", { class: "local-work-facts" }, ...rows);
}
function localDetails(label, body) {
    return h("details", { class: "local-work-details", ...(shellDetailedPresentation() ? { open: true } : {}) }, h("summary", { textContent: label }), body);
}
function localProjectionHeader(value, schema, scope) {
    const r = localRecord(value);
    if (r.schema !== schema || r.schema_version !== 1 || r.scope !== scope || r.authority !== "none")
        throw new Error("Yerel veri sözleşmesi doğrulanamadı.");
    return r;
}
function renderLocalWorkEvidence(value, key) {
    const r = localProjectionHeader(value, "ted.work-read-model", "exact_local_recorded_story");
    if (r.story !== key)
        throw new Error("Yerel kayıt anahtarı eşleşmedi.");
    const source = localRecord(r.source);
    const sourceLabel = localLabel(source.state, LOCAL_SOURCE_LABELS);
    if (sourceLabel === LOCAL_UNKNOWN)
        throw new Error("Yerel kaynak durumu doğrulanamadı.");
    // This contract has no external authority. If a future server returns
    // something else, do not present it as a live result through this panel.
    const external = localRecord(r.external_facts);
    const externalLabels = [["jira", "Jira"], ["git_checkout_and_worktree", "Git / worktree"], ["pr_review", "PR review"], ["build", "Build"], ["deployed_commit", "Deploy commit"], ["health", "Sağlık"], ["test", "Test"], ["agent_ownership", "Agent sahipliği"]];
    if (externalLabels.some(([name]) => localRecord(external[name]).state !== "unknown"))
        throw new Error("Uzak kanıt sözleşmesi değişti.");
    const panel = h("div", { class: "local-work-evidence" }, h("p", { class: "muted small", textContent: "Yalnızca yerel kayıt gözlemi · canlı doğrulama veya işlem yetkisi değildir." }), localFacts(localFact("Kaynak", sourceLabel), localFact("Gözlem zamanı", localText(r.observed_at))), localDetails("Kaynak kanıtı", localFacts(localFact("Kayıt SHA256", localDigest(source.record_sha256)), localFact("Kaynak güncelliği", source.freshness === "recorded_not_live_verified" ? "Kayıtlı · canlı doğrulanmadı" : LOCAL_UNKNOWN), localFact("Yapılandırma", source.configuration_basis === "loaded_ted_config_not_live_file_proof" ? "Yüklü Hangar ayarı · canlı dosya kanıtı değil" : LOCAL_UNKNOWN))), localDetails("Uzak kanıtlar (bilinmiyor)", localFacts(...externalLabels.map(([, label]) => localFact(label, LOCAL_UNKNOWN)))));
    if (source.state !== "recorded") {
        if (r.data !== null)
            throw new Error("Yerel kaynak ve kayıt kapsamı çelişiyor.");
        panel.append(h("p", { class: "muted", textContent: "Yerel analiz, paket ve oturum durumu doğrulanamadı." }));
        return panel;
    }
    const d = localRecord(r.data), analysis = localRecord(d.analysis);
    const packages = localRows(d.packages, 128), sessions = localRows(d.sessions, 128);
    const packageCount = localCount(d.package_count), sessionCount = localCount(d.session_count);
    if (packages.length > packageCount || sessions.length > sessionCount)
        throw new Error("Yerel kayıt kapsamı çelişiyor.");
    panel.append(localFacts(localFact("Analiz", localLabel(analysis.state, LOCAL_ANALYSIS_LABELS)), localFact("Onay revizyonu", localRevision(analysis.approval_revision)), localFact("Paket bağı", d.binding_review_required === true ? "İnceleme gerekli" : d.binding_review_required === false ? "Yerel inceleme işareti yok" : LOCAL_UNKNOWN), localFact("Oturum kapsamı", localLabel(d.session_coverage, LOCAL_COVERAGE_LABELS))), localDetails("Analiz ve paket revizyonları", localFacts(localFact("Analiz revizyonu", localRevision(analysis.revision)), localFact("Analiz kayıt gerekçesi", localReason(analysis.reason)), localFact("Taslak SHA256", localDigest(analysis.draft_digest)), localFact("Onay taslağı SHA256", localDigest(analysis.approval_draft_digest)), localFact("Paket bağ revizyonu", localRevision(d.package_binding_revision)), localFact("Paket bağ SHA256", localDigest(d.package_binding_digest)), localFact("Aynı oturum", localLabel(analysis.same_session_scope, { not_observed: "Kapsam gözlenmedi", not_applicable: "Uygulanamaz", unknown: LOCAL_UNKNOWN })))));
    const packageBody = h("div", {}, h("p", { class: "muted small", textContent: localLabel(d.package_coverage, LOCAL_COVERAGE_LABELS) + " · " + packages.length + " / " + packageCount + " satır" }));
    for (const p of packages) {
        const pr = localRecord(p.pr);
        const address = pr.state === "recorded_address_only" && typeof pr.project === "string" && typeof pr.repo === "string" && typeof pr.number === "number" ? localText(pr.project) + "/" + localText(pr.repo) + " #" + localRevision(pr.number) : LOCAL_UNKNOWN;
        packageBody.append(h("article", { class: "local-work-row" }, h("strong", { textContent: p.id ? localText(p.id) : "Kayıt satırı " + localRevision(p.record_row) }), localFacts(localFact("Yerel bağ", localLabel(p.binding, LOCAL_BINDING_LABELS)), localFact("Yerel durum", localLabel(p.status_recorded, LOCAL_STATUS_LABELS)), localFact("Gerekçe", localReason(p.reason)), localFact("Servis", localText(p.service)), localFact("Repo", localText(p.repository)), localFact("Alt iş", localText(p.child)), localFact("Branch", localText(p.branch)), localFact("PR adres kaydı (doğrulanmadı)", address))));
    }
    if (!packages.length)
        packageBody.append(h("p", { class: "muted small", textContent: packageCount === 0 && d.package_coverage === "recorded_scope" ? "Yerel kayıtta paket yok." : "Doğrulanabilir paket satırı yok." }));
    const sessionBody = h("div", {}, h("p", { class: "muted small", textContent: localLabel(d.session_coverage, LOCAL_COVERAGE_LABELS) + " · " + sessions.length + " / " + sessionCount + " satır · Canlı süreç durumu değil." }));
    for (const s of sessions)
        sessionBody.append(h("article", { class: "local-work-row" }, h("strong", { textContent: s.record_id ? localText(s.record_id) : "Kayıt satırı " + localRevision(s.record_row) }), localFacts(localFact("Oturum kaydı", localLabel(s.record_state, LOCAL_SESSION_LABELS)), localFact("Kapsam", localLabel(s.scope_state, LOCAL_SCOPE_LABELS)), localFact("Sağlayıcı", localText(s.provider)), localFact("Aşama", localText(s.stage)), localFact("Paket", localText(s.package)), localFact("Son kayıt zamanı", localText(s.last_recorded_at)), localFact("Zaman tutarlılığı", localLabel(s.time_state, { recorded: "Kayıtlı", invalid_timestamp: "Geçersiz zaman", contradictory_chronology: "Çelişkili sıra" })))));
    if (!sessions.length)
        sessionBody.append(h("p", { class: "muted small", textContent: sessionCount === 0 && d.session_coverage === "recorded_scope" ? "Yerel kayıtta oturum yok." : "Doğrulanabilir oturum satırı yok." }));
    panel.append(localDetails("Yerel paket bağları (" + packageCount + ")", packageBody), localDetails("Yerel oturum kayıtları (" + sessionCount + ")", sessionBody));
    return panel;
}
/** Explicit inspection, not another automatic request for every issue navigation. */
function localWorkEvidencePanel(key) {
    const body = h("div", { class: "local-work-body", role: "status" }, h("p", { class: "muted small", textContent: localKey(key) ? "Yerel kanıtı isteğe bağlı getir. Jira / Git / Deploy sorgulanmaz." : "Bu Jira anahtarı yerel modelin kesin kapsam kuralına uymuyor." }));
    const button = h("button", { type: "button", textContent: "Yerel kanıtı getir", disabled: !localKey(key) });
    button.addEventListener("click", async () => {
        button.disabled = true;
        body.replaceChildren(h("p", { class: "muted", textContent: "Yerel kayıt okunuyor…" }));
        try {
            const data = await workspaceRequest({ action: "read_model", key });
            if (!body.isConnected)
                return;
            body.replaceChildren(renderLocalWorkEvidence(data, key));
            button.textContent = "Yerel kanıtı yenile";
        }
        catch {
            if (body.isConnected)
                body.replaceChildren(h("p", { class: "error", textContent: "Yerel kanıt okunamadı veya veri sözleşmesi doğrulanamadı." }));
        }
        finally {
            button.disabled = false;
        }
    });
    return h("section", { class: "local-work-panel", ariaLabel: "Yerel iş kanıtı" }, h("div", { class: "local-work-heading" }, h("h3", { textContent: "Yerel iş kanıtı" }), button), body);
}
function localTodayTitle() {
    return h("div", { class: "day-title" }, h("h2", { textContent: "Önerilen sıradaki işler" }), pill("Yerel öneri"));
}
function localTodayLoading(container, queued = false) {
    container.replaceChildren(localTodayTitle(), h("p", { class: "muted small", role: "status", textContent: queued ? "Yerel iş kapsamı yeniden hazırlanıyor…" : "Yerel iş kapsamı hazırlanıyor…" }));
}
function localTodayFailure(container) {
    container.replaceChildren(localTodayTitle(), h("p", { class: "error", role: "status", textContent: "Yerel iş kapsamı okunamadı. Öneri doğrulanamadı." }));
}
function renderLocalToday(value, keys, open) {
    const r = localProjectionHeader(value, "ted.today-local-queue", "explicit_local_story_keys_only_non_atomic_observations");
    const storyCount = localCount(r.story_count), candidateCount = localCount(r.candidate_count), omittedCount = localCount(r.omitted_count);
    const rows = localRows(r.rows, 5);
    if (storyCount !== keys.length || candidateCount !== storyCount || rows.length !== Math.min(5, storyCount) || omittedCount !== candidateCount - rows.length)
        throw new Error("Öneri kapsamı doğrulanamadı.");
    const seen = new Set();
    let lastPriority = 0, lastKey = "";
    const cards = rows.map(row => {
        const link = localRecord(row.link), evidence = localRecord(row.evidence);
        const key = link.story, priority = localCount(row.priority);
        if (link.kind !== "local_story" || !localKey(key) || !keys.includes(key) || seen.has(key) || priority < 1 || priority > 5 || priority < lastPriority || (priority === lastPriority && key < lastKey) || evidence.remote_progress !== "unknown")
            throw new Error("Öneri kanıtı doğrulanamadı.");
        seen.add(key);
        lastPriority = priority;
        lastKey = key;
        const action = localLabel(row.next_action, LOCAL_QUEUE_ACTIONS), category = localLabel(row.category, LOCAL_QUEUE_CATEGORIES);
        if (action === LOCAL_UNKNOWN || category === LOCAL_UNKNOWN)
            throw new Error("Öneri eylemi tanınmadı.");
        return h("article", { class: "local-work-row" }, h("div", { class: "local-work-heading" }, h("strong", { textContent: key }), pill("Öncelik " + priority + " · " + category)), h("p", { textContent: action }), h("p", { class: "muted small", textContent: localReason(row.reason) + " · Uzak ilerleme: bilinmiyor" }), localDetails("Yerel kanıt", localFacts(localFact("Yerel kaynak", localLabel(evidence.source_state, LOCAL_SOURCE_LABELS)), localFact("Gözlem zamanı", localText(evidence.observed_at)), localFact("Kayıt SHA256", localDigest(evidence.source_sha256)), localFact("Analiz revizyonu", localRevision(evidence.analysis_revision)), localFact("Taslak SHA256", localDigest(evidence.draft_digest)), localFact("Onay revizyonu", localRevision(evidence.approval_revision)), localFact("Onay taslağı SHA256", localDigest(evidence.approval_draft_digest)), localFact("Paket bağı revizyonu", localRevision(evidence.package_binding_revision)), localFact("Paket bağ SHA256", localDigest(evidence.package_binding_digest)), localFact("Paket sayısı", localRevision(evidence.package_count)), localFact("Kayıtlı engel sayısı", localRevision(evidence.blocked_count)), localFact("Son yerel oturum kaydı", localText(evidence.local_session_last_recorded_at)))), open(key, "İşi incele: " + key));
    });
    return h("div", {}, h("p", { class: "muted small", textContent: "Yerel gözlem: " + localText(r.observed_at) + " · " + rows.length + " / " + candidateCount + " öneri" + (omittedCount ? " · " + omittedCount + " kapsam içi iş listede yok" : "") }), ...cards);
}
/** Scope is only the already displayed pin and recent-session keys. */
async function drawLocalToday(container, pins, recent, open) {
    const candidates = [...pins.slice(0, 3), ...recent.slice(0, 5)];
    const keys = [...new Set(candidates.filter(localKey))].sort();
    const invalid = candidates.filter(x => !localKey(x)).length;
    const body = h("div", { role: "status" });
    container.replaceChildren(localTodayTitle(), h("p", { class: "muted small", textContent: "Kapsam: sabitlenen en fazla 3 iş ve ekrandaki en son 5 oturumun benzersiz Jira anahtarları. Otomatik işlem yapılmaz; uzak ilerleme bilinmiyor." }), h("p", { class: "muted small local-today-scope", textContent: keys.length ? keys.join(", ") + (invalid ? " · " + invalid + " geçersiz anahtar kapsam dışı" : "") : invalid ? "Geçerli anahtar yok · " + invalid + " geçersiz kayıt kapsam dışı" : "Henüz kapsamda iş yok." }), body);
    if (!keys.length) {
        body.textContent = "Öneri için bir işi sabitle veya yerel oturum bağla.";
        return;
    }
    body.textContent = "Yerel öneriler okunuyor…";
    try {
        const data = await workspaceRequest({ action: "today_queue", keys });
        if (!body.isConnected)
            return;
        body.replaceChildren(renderLocalToday(data, keys, open));
    }
    catch {
        if (body.isConnected)
            body.replaceChildren(h("p", { class: "error", textContent: "Yerel öneri alınamadı veya kapsam doğrulanamadı." }));
    }
}
function evidenceSessionId(value) {
    return typeof value === "string" && /^s[1-9][0-9]{0,9}$/.test(value);
}
function evidenceDistinct(values, key) {
    const counts = new Map();
    for (const value of values) {
        const id = key(value);
        counts.set(id, (counts.get(id) ?? 0) + 1);
    }
    return values.filter(value => counts.get(key(value)) === 1);
}
function evidenceSessionSelections(values) {
    return evidenceDistinct(values.filter(v => localKey(v.key) && evidenceSessionId(v.session)), v => v.key + "|" + v.session);
}
function evidenceSelect(values, label, placeholder, describe) {
    return h("select", { ariaLabel: label, disabled: !values.length }, h("option", { value: "", textContent: placeholder }), ...values.map((v, i) => h("option", { value: String(i), textContent: describe(v) })));
}
function evidenceChoice(select, values) {
    const v = select.value;
    return /^\d+$/.test(v) ? values[Number(v)] : undefined;
}
function evidenceHeader(value, schema, authority) {
    const result = localRecord(value);
    if (result.schema !== schema || result.schema_version !== 1 || result.authority !== authority)
        throw new Error("Kanıt veri sözleşmesi doğrulanamadı.");
    return result;
}
function evidenceSessionMatches(value, expected) {
    const selection = localRecord(value);
    return selection.key === expected.key && selection.session === expected.session;
}
function evidenceAt(value) {
    if (typeof value !== "string" || value.length > 50 || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(value) || !Number.isFinite(Date.parse(value)))
        return LOCAL_UNKNOWN;
    return value;
}
function evidenceEpoch(value) {
    if (typeof value !== "number" || !Number.isSafeInteger(value) || value <= 0)
        return LOCAL_UNKNOWN;
    const t = new Date(value * 1000);
    return Number.isFinite(t.getTime()) ? t.toISOString() : LOCAL_UNKNOWN;
}
function evidenceSha(value) {
    return typeof value === "string" && /^[a-f0-9]{40}$/.test(value) ? value : LOCAL_UNKNOWN;
}
function evidenceBool(value) {
    return value === true ? "Evet (yerel gözlem)" : value === false ? "Hayır (yerel gözlem)" : LOCAL_UNKNOWN;
}
function evidenceCard(title, content) {
    return h("section", { class: "local-work-panel local-evidence-inspection", ariaLabel: title }, h("h3", { textContent: title }), content);
}
/** A manual read has a per-panel generation; new selection aborts the old
 * browser request, and no detached panel or older generation can render. */
function evidenceReader(button, body, ready) {
    let generation = 0, controller = null;
    const reset = (text = "Kapsamı seçip yerel kanıtı oku.") => {
        generation++;
        controller?.abort();
        controller = null;
        button.disabled = !ready();
        body.replaceChildren(h("p", { class: "muted small", role: "status", textContent: text }));
    };
    const read = async (path, data, render) => {
        if (!ready() || controller)
            return;
        const seq = ++generation, request = new AbortController();
        controller = request;
        button.disabled = true;
        body.replaceChildren(h("p", { class: "muted", role: "status", textContent: "Yerel kanıt okunuyor…" }));
        try {
            const v = await api(path, { method: "POST", body: JSON.stringify(data), signal: request.signal });
            if (seq !== generation || !body.isConnected)
                return;
            body.replaceChildren(render(v));
        }
        catch {
            if (seq === generation && body.isConnected)
                body.replaceChildren(h("p", { class: "error", role: "status", textContent: "Yerel kanıt okunamadı veya kapsam doğrulanamadı." }));
        }
        finally {
            if (seq === generation) {
                controller = null;
                button.disabled = !ready();
            }
        }
    };
    reset();
    return { reset, read };
}
const AUDIT_SELECTION = {
    exact_local_record: "Kesin yerel oturum kaydı", session_missing: "Oturum kaydı bulunamadı", session_ambiguous: "Oturum kimliği belirsiz",
    invalid_work: "İş kaydı geçersiz", work_key_mismatch: "İş kaydı uyuşmuyor", oversized_session_scope: "Oturum sınırı aşıldı",
    work_changed_during_observation: "Gözlem sırasında iş kaydı değişti", ...LOCAL_SOURCE_LABELS,
};
const AUDIT_SOURCE = {
    ...LOCAL_SOURCE_LABELS, not_read: "Okunmadı", recorded_exact_binding: "Yerel kayıt bağı eşleşiyor", binding_mismatch: "Kayıt bağı uyuşmuyor",
    no_link_recorded: "Bağ kayıtlı değil", unknown_legacy_or_unbound: "Eski / bağsız kayıt", ambiguous: "Belirsiz bağ",
    ambiguous_or_invalid_link: "Belirsiz veya geçersiz bağ", invalid_timestamp: "Geçersiz zaman", future_timestamp: "Gelecek tarih · kanıt değil",
    contradictory_timestamps: "Çelişkili zamanlar", contradictory_record: "Çelişkili kayıt", partial_recorded: "Kısmi yerel kayıt",
};
const AUDIT_EVENT_KINDS = {
    session_created_recorded: "Oturum kaydı oluşturuldu", session_activity_recorded: "Oturum etkinliği kaydedildi", session_closed_recorded: "Oturum kaydı kapatıldı",
    native_registration_recorded: "Native kayıt oluşturuldu", native_registration_ended_recorded: "Native kayda bitiş yazıldı",
    legacy_run_started_recorded: "Eski çalıştırıcı başlangıcı kaydedildi", legacy_run_done_recorded: "Eski çalıştırıcıya tamam yazıldı",
    legacy_run_failed_recorded: "Eski çalıştırıcıya hata yazıldı", legacy_run_stopped_recorded: "Eski çalıştırıcıya durduruldu yazıldı", legacy_launcher_returned_recorded: "Eski açıcıya dönüş yazıldı",
};
const AUDIT_EVENT_SOURCES = { "work.json": "İş kaydı", "agent-live record": "Native kayıt kanıtı", "agent-runs record": "Eski çalıştırıcı kaydı" };
const AUDIT_EVIDENCE = {
    session_recorded_metadata: "Kayıt metadata", native_registration_record_not_current_process_proof: "Native kayıt · canlı süreç kanıtı değil",
    legacy_launcher_record_not_current_process_proof: "Açıcı kaydı · canlı süreç kanıtı değil",
};
const ISSUE_EVENT_KINDS = { note: "Not", plan: "Plan", package: "Paket", session: "Oturum", checkpoint: "Checkpoint", analysis: "Analiz", unknown: "Bilinmeyen tür" };
function auditRows(value, cutoff, issue) {
    const rows = localRows(value, issue ? 30 : 7);
    let last = -Infinity;
    return rows.map(row => {
        const at = evidenceAt(row.at), time = Date.parse(at);
        if (at === LOCAL_UNKNOWN || time > Date.parse(cutoff) || time < last)
            throw new Error("Denetim zamanı doğrulanamadı.");
        last = time;
        const kind = localLabel(row.kind, issue ? ISSUE_EVENT_KINDS : AUDIT_EVENT_KINDS);
        const evidence = issue ? "İşe ait eski JSONL metadata · oturum bilinmiyor" : localLabel(row.evidence_kind, AUDIT_EVIDENCE);
        if (issue ? (row.attribution !== "issue_only_session_unknown" || row.evidence_kind !== "legacy_issue_jsonl_metadata" || !Number.isSafeInteger(row.byte_offset) || Number(row.byte_offset) < 0) :
            (kind === LOCAL_UNKNOWN || evidence === LOCAL_UNKNOWN || localLabel(row.source, AUDIT_EVENT_SOURCES) === LOCAL_UNKNOWN))
            throw new Error("Denetim kanıtı doğrulanamadı.");
        return h("li", { class: "local-work-row" }, h("time", { dateTime: at, textContent: at }), h("p", { textContent: kind }), h("p", { class: "muted small", textContent: issue ? evidence + " · byte " + localRevision(row.byte_offset) : localLabel(row.source, AUDIT_EVENT_SOURCES) + " · " + evidence }));
    });
}
function renderSessionAudit(value, selection) {
    const r = evidenceHeader(value, "ted.agent-audit-timeline", "none");
    if (r.issue !== selection.key || r.session !== selection.session || r.scope !== "exact_local_work_session_with_separate_issue_context" ||
        r.live_process !== "unknown_not_probed" || r.ownership !== "unknown_not_verified" ||
        r.owner_transaction_receipt !== "unavailable_runtime_owner_transaction_not_supported" || r.issue_context_limit !== 30)
        throw new Error("Denetim kapsamı uyuşmuyor.");
    const cutoff = evidenceAt(r.observed_at);
    if (cutoff === LOCAL_UNKNOWN)
        throw new Error("Denetim zamanı yok.");
    const source = (name, raw) => {
        const s = localRecord(raw);
        return localFacts(localFact(name, localLabel(s.state, AUDIT_SOURCE)), localFact("Kayıt SHA256", localDigest(s.sha256)));
    };
    const sessionRows = auditRows(r.session_events, cutoff, false);
    const context = localRecord(r.issue_context);
    if (context.attribution !== "issue_only_session_unknown")
        throw new Error("İş bağlamı oturuma atfedilemez.");
    const issueRows = auditRows(context.events, cutoff, true);
    if (r.selection_state !== "exact_local_record" && (sessionRows.length || issueRows.length || r.session_facts !== null))
        throw new Error("Belirsiz oturumda olay kanıtı yok.");
    const node = h("div", {}, localFacts(localFact("Seçilen kayıt", selection.key + " · " + selection.session), localFact("Seçim", localLabel(r.selection_state, AUDIT_SELECTION)), localFact("Gözlem", cutoff), localFact("Canlı süreç / sahiplik", "Bilinmiyor · süreç sorgulanmadı")), h("p", { class: "muted small", textContent: "Kalıcı owner işlem kaydı kullanılamıyor. Yerel kayıt zamanları canlı süreç, çıkış veya yazıcı sahipliği kanıtı değildir." }));
    if (r.session_facts !== null) {
        const f = localRecord(r.session_facts);
        node.append(localFacts(localFact("Kayıtlı sağlayıcı", localLabel(f.provider_recorded, { claude: "Claude", copilot: "Copilot" })), localFact("Yerel oturum kaydı", localLabel(f.record_state, { open_recorded: "Açık kayıt", closed_recorded: "Kapalı kayıt", prepared_recorded: "Hazırlanmış kayıt", unknown: LOCAL_UNKNOWN })), localFact("Zaman tutarlılığı", localLabel(f.chronology, { recorded_order_only: "Yalnız kayıt sırası", unknown_future_timestamps: "Gelecek tarih · bilinmiyor", unknown_invalid_or_contradictory_timestamps: "Geçersiz / çelişkili zamanlar" }))));
    }
    node.append(localDetails("Yerel kaynak kanıtları", h("div", {}, source("İş kaydı", r.work_source), source("Native kayıt", r.native_registration), source("Eski çalıştırıcı", r.legacy_run_receipt))), h("h4", { textContent: "Seçilen oturumun kayıtlı olayları" }), sessionRows.length ? h("ol", { class: "local-evidence-timeline" }, ...sessionRows) : h("p", { class: "muted", textContent: "Doğrulanabilir kayıtlı oturum olayı yok." }), localDetails("İşe ait bağlanmamış olaylar (oturum bilinmiyor)", h("div", {}, h("p", { class: "muted small", textContent: "Eski issue JSONL kayıtları hiçbir oturuma atfedilmez; olay metni gösterilmez." }), localFacts(localFact("Issue kaynak durumu", localLabel(context.state, AUDIT_SOURCE)), localFact("Pencere SHA256", localDigest(context.window_sha256)), localFact("Eski byte'lar kapsam dışı", evidenceBool(context.older_bytes_omitted)), localFact("Eksik son satır", evidenceBool(context.incomplete_last_line)), localFact("Geçersiz satır", localRevision(context.invalid_rows)), localFact("Gelecek tarihli satır", localRevision(context.future_rows)), localFact("Bilinmeyen tür", localRevision(context.unknown_kinds)), localFact("Kapsam dışı kayıt", localRevision(context.omitted_rows))), issueRows.length ? h("ol", { class: "local-evidence-timeline" }, ...issueRows) : h("p", { class: "muted", textContent: "Görüntülenebilir issue olayı yok." }))));
    return node;
}
function localSessionAuditPanel(key, sessions) {
    const selections = evidenceSessionSelections(sessions.map(s => ({ key, session: s.id })));
    const select = evidenceSelect(selections, "Denetlenecek yerel oturum", "Oturum seç", s => s.key + " · " + s.session);
    const button = h("button", { type: "button", textContent: "Yerel denetim kaydını oku" });
    const body = h("div", { class: "local-evidence-result" });
    const reader = evidenceReader(button, body, () => !!evidenceChoice(select, selections));
    select.addEventListener("change", () => reader.reset());
    button.addEventListener("click", () => {
        const selection = evidenceChoice(select, selections);
        if (!selection)
            return;
        void reader.read("/workspace", { action: "agent_audit_timeline", ...selection, limit: 30 }, v => renderSessionAudit(v, selection));
    });
    return evidenceCard("Yerel oturum denetimi", h("div", {}, h("p", { class: "muted small", textContent: "Seçilen işin kayıtlı oturumunu incele. Canlı süreç veya owner doğrulanmaz; kayıt metni gösterilmez." }), h("div", { class: "bar" }, select, button), !selections.length ? h("p", { class: "muted small", textContent: "Benzersiz ve geçerli yerel oturum kimliği yok." }) : null, body));
}
const OVERLAP_STATES = { possible_overlap: "Olası çakışma", disjoint_observed: "Gözlenen staged adlar ayrık", unknown: "Bilinmiyor / doğrulanamadı" };
const OVERLAP_REASONS = {
    incomplete_observation: "Eksik gözlem", different_local_repositories_remote_identity_unknown: "Farklı yerel depolar · uzak kimlik bilinmiyor",
    same_verified_worktree: "Aynı doğrulanmış yerel worktree", same_branch_separate_worktrees: "Aynı branch · ayrı worktree",
    record_changed_between_observations: "İş kaydı gözlemler arasında değişti", staged_name_intersection: "Staged dosya adları kesişiyor",
    staged_names_only_no_writer_exclusivity: "Yalnız staged adlar · yazıcı sahipliği bilinmiyor",
    record_unavailable: "Yerel kayıt yok", invalid_record: "Yerel kayıt geçersiz", unverified_session_package_binding: "Oturum/paket bağı doğrulanamadı",
    unverified_configured_worktree: "Ayarlı worktree doğrulanamadı", git_observation_unavailable_or_changed: "Git gözlemi alınamadı veya değişti",
    verified_configured_linked_worktree_staged_names: "Ayarlı bağlı worktree · staged adlar", staged_names_unavailable_or_partial: "Staged adlar eksik veya bilinmiyor",
};
function renderAgentOverlap(value, left, right) {
    const r = evidenceHeader(value, "ted.agent-overlap", "advisory_only_no_takeover_or_writer_authority");
    const a = localRecord(r.left), b = localRecord(r.right);
    if (!evidenceSessionMatches(a.selection, left) || !evidenceSessionMatches(b.selection, right) || r.coverage !== "two_explicit_sessions_staged_index_vs_head_only_sequential_non_atomic" ||
        r.unstaged_untracked_and_committed_changes !== "not_observed" || r.live_process_and_writer_exclusivity !== "unknown")
        throw new Error("Çakışma kapsamı uyuşmuyor.");
    const label = localLabel(r.state, OVERLAP_STATES);
    if (label === LOCAL_UNKNOWN)
        throw new Error("Bilinmeyen çakışma durumu.");
    if (r.state === "disjoint_observed" && (a.state !== "observed" || b.state !== "observed" || r.staged_overlap_count !== 0 || r.same_verified_local_repository !== true || r.same_verified_worktree !== false || r.same_branch_separate_worktrees !== false))
        throw new Error("Eksik staged ayrıklık kanıtı.");
    if (!Array.isArray(r.staged_overlap_path_sha256) || r.staged_overlap_path_sha256.length > 32 || r.staged_overlap_path_sha256.some(x => localDigest(x) === LOCAL_UNKNOWN))
        throw new Error("Çakışma örnek kapsamı doğrulanamadı.");
    const perSide = (label, o, selection) => localFacts(localFact(label, selection.key + " · " + selection.session), localFact("Yerel kanıt", localLabel(o.state, { observed: "Gözlenen staged adlar", identity_only: "Yalnız kimlik · staged eksik", unknown: "Bilinmiyor" })), localFact("Gerekçe", localLabel(o.reason, OVERLAP_REASONS)), localFact("Kayıtlı iş SHA256", localDigest(o.record_sha256)), localFact("Paket bağı revizyonu", localRevision(o.package_binding_revision)), localFact("Paket bağı SHA256", localDigest(o.package_binding_digest)), localFact("Gözlenen HEAD", evidenceSha(o.head)), localFact("Staged index SHA256", localDigest(o.staged_index_sha256)), localFact("Staged ad sayısı", localRevision(o.staged_path_count)));
    return h("div", {}, h("div", { class: "local-work-heading" }, h("strong", { textContent: label }), pill("Yerel öneri", r.state === "possible_overlap" ? "indeterminate" : "")), h("p", { class: "muted small", textContent: localLabel(r.reason, OVERLAP_REASONS) }), h("p", { class: "warn small", textContent: "Yalnız iki seçilen worktree'nin HEAD'e göre staged adları sıralı gözlenir; atomik değildir. Unstaged, untracked, commit ve uzak durum gözlenmez. Canlı süreç / münhasır yazıcı sahipliği bilinmiyor. Ayrık adlar güvenli devir veya kilit değildir." }), localFacts(localFact("Aynı yerel worktree", evidenceBool(r.same_verified_worktree)), localFact("Aynı yerel repo", evidenceBool(r.same_verified_local_repository)), localFact("Aynı branch · ayrı worktree", evidenceBool(r.same_branch_separate_worktrees)), localFact("Staged ad kesişimi", localRevision(r.staged_overlap_count))), localDetails("İki gözlemin kanıtları", h("div", {}, perSide("Birinci", a, left), perSide("İkinci", b, right))), localDetails("Kesişen adların SHA256 örnekleri", h("div", {}, h("p", { class: "muted small", textContent: "Ham dosya adları gösterilmez · kapsam dışı örnek: " + localRevision(r.staged_overlap_examples_omitted) }), ...r.staged_overlap_path_sha256.map(x => h("p", { class: "mono small", textContent: localDigest(x) })))));
}
function localAgentOverlapPanel(rows) {
    const selections = evidenceSessionSelections(rows.filter(row => row.kind === "workspace_session" && typeof row.issue === "string").map(row => ({ key: row.issue, session: row.id })));
    const describe = (s) => s.key + " · " + s.session;
    const left = evidenceSelect(selections, "Birinci yerel oturum", "Birinci oturumu seç", describe);
    const right = evidenceSelect(selections, "İkinci yerel oturum", "İkinci oturumu seç", describe);
    const button = h("button", { type: "button", textContent: "Staged çakışmayı incele" });
    const body = h("div", { class: "local-evidence-result" });
    const pair = () => { const a = evidenceChoice(left, selections), b = evidenceChoice(right, selections); return a && b && (a.key !== b.key || a.session !== b.session) ? [a, b] : null; };
    const reader = evidenceReader(button, body, () => !!pair());
    for (const select of [left, right])
        select.addEventListener("change", () => reader.reset("İki farklı yerel oturumu seç."));
    button.addEventListener("click", () => { const selected = pair(); if (selected)
        void reader.read("/workspace", { action: "agent_overlap", left: selected[0], right: selected[1] }, v => renderAgentOverlap(v, selected[0], selected[1])); });
    return evidenceCard("Yerel staged çakışma uyarısı", h("div", {}, h("p", { class: "muted small", textContent: "Yalnız bu listede gözlenen benzersiz Jira oturumlarını seç. İki yerel staged gözlemidir, sahiplik veya dosya kilidi değildir." }), h("div", { class: "bar" }, left, right, button), selections.length < 2 ? h("p", { class: "muted small", textContent: "Bu kapsamda iki farklı geçerli oturum yok." }) : null, body));
}
const DEPLOY_EVIDENCE_STATES = { verified: "Yerel kayıt bağı doğrulandı", partial: "Kısmi", mismatch: "Uyuşmuyor", unknown: "Bilinmiyor" };
const DEPLOY_EVIDENCE_REASONS = {
    recorded_deployment_matches_but_tests_and_runtime_unknown: "Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",
    recorded_deployment_mismatch_tests_and_runtime_unknown: "Kayıtlı deploy SHA farklı; test ve canlı sağlık bilinmiyor",
    verified_recorded_deployed_sha_differs_from_expected: "Doğrulanmış kayıtlı deploy SHA beklenenden farklı",
    expected_sha_matches_recorded_exact_build_tag_commit_only: "Yalnız kayıtlı exact build/tag/commit beklenen SHA ile eşleşiyor",
    deployment_record_unavailable: "Deploy yerel kaydı yok", recorded_commit_comparison_incomplete_or_inconsistent: "Commit kıyas eksik veya tutarsız",
    recorded_exact_numbered_build_observation_only: "Yalnız kayıtlı exact numaralı build gözlemi",
    exact_tag_evidence_unavailable: "Exact tag kanıtı yok", linked_build_not_observed: "Bağlı build gözlenmedi", exact_link_not_observed: "Exact bağlantı gözlenmedi",
    linked_build_stale_or_identity_mismatch: "Build kaydı eski veya kimlik uyuşmuyor", linked_build_result_unavailable: "Build sonucu yok",
    exact_job_not_in_configured_watch_scope_or_capped: "Exact job izleme kapsamı dışında veya sınır aşıldı",
    exact_job_not_recorded: "Exact job kaydı yok", exact_job_identity_stale_or_ambiguous: "Job kimliği eski veya belirsiz",
    exact_numbered_build_not_recorded: "Exact numaralı build kayıtlı değil", job_timestamp_unavailable: "Job zamanı yok", exact_build_identity_or_time_invalid: "Build kimliği veya zamanı geçersiz",
    legacy_or_unbound_commit_source: "Eski veya bağsız commit kaynağı", recorded_tag_identity_or_commit_inconsistent: "Tag kimliği veya commit tutarsız",
};
function deployFact(value) { return localRecord(value); }
function deployFactLabel(value) {
    const f = deployFact(value), state = localLabel(f.state, DEPLOY_EVIDENCE_STATES), reason = localLabel(f.reason, DEPLOY_EVIDENCE_REASONS);
    return state + (reason === LOCAL_UNKNOWN ? "" : " · " + reason);
}
function evidenceDeployName(v, spaces = false) {
    return typeof v === "string" && v.length > 0 && v.length <= 100 && v.trim() === v && (spaces ? /^[A-Za-z0-9._ -]+$/ : /^[A-Za-z0-9._-]+$/).test(v);
}
function renderDeployEvidence(value, expected) {
    const r = evidenceHeader(value, "ted.deploy-evidence-summary", "local_recorded_advisory_only_no_deploy_test_or_release_authority"), scope = localRecord(r.scope);
    if (scope.env !== expected.env || scope.key !== expected.key || scope.service !== expected.service || scope.expected_sha !== expected.expected_sha || scope.max_age_seconds !== expected.max_age_seconds ||
        r.coverage !== "selected_task_and_exact_numbered_build_local_snapshots_not_live_or_atomic" || r.release_readiness !== "not_assessed")
        throw new Error("Deploy kapsamı uyuşmuyor.");
    const summary = deployFact(r.summary), d = localRecord(r.deployment), fact = deployFact(d.evidence), tests = localRecord(r.tests), runtime = deployFact(r.runtime_health);
    if (!["partial", "mismatch", "unknown"].includes(String(summary.state)) || d.expected_sha !== expected.expected_sha || deployFact(tests.evidence).state !== "unknown" || runtime.state !== "unknown" ||
        ["run_id", "total", "passed", "failed", "skipped"].some(k => tests[k] !== null))
        throw new Error("Canlı test/sağlık kanıtı bu sözleşmede yok.");
    if (fact.state === "verified" && (d.recorded_deployed_sha !== expected.expected_sha || d.deployed_relation !== "matches_expected" || summary.state !== "partial"))
        throw new Error("Kayıtlı SHA kanıtı çelişkili.");
    if (fact.state === "mismatch" && (evidenceSha(d.recorded_deployed_sha) === LOCAL_UNKNOWN || d.recorded_deployed_sha === expected.expected_sha || d.deployed_relation !== "differs_from_expected" || summary.state !== "mismatch"))
        throw new Error("Kayıtlı SHA uyuşmazlığı çelişkili.");
    const tag = localRecord(r.recorded_tag), linked = localRecord(r.recorded_linked_build), watcher = localRecord(r.exact_jenkins_watcher_build);
    const build = (label, b) => localFacts(localFact(label, deployFactLabel(b.evidence)), localFact("Build numarası", localRevision(b.build_number)), localFact("Kayıtlı sonuç", localLabel(b.outcome, { building: "Build sürüyordu", success: "Başarılı (kayıt)", unstable: "Kararsız (kayıt)", failure: "Başarısız (kayıt)", aborted: "İptal (kayıt)", not_built: "Build olmadı (kayıt)", unknown: LOCAL_UNKNOWN })), localFact("Kontrol zamanı", evidenceEpoch(b.checked_at)));
    const source = (label, raw) => { if (raw === null)
        return localFacts(localFact(label, LOCAL_UNKNOWN)); const s = localRecord(raw); return localFacts(localFact(label, localLabel(s.state, LOCAL_SOURCE_LABELS)), localFact("Kayıt SHA256", localDigest(s.record_sha256)), localFact("Kontrol zamanı", evidenceEpoch(s.checked_at))); };
    return h("div", {}, h("div", { class: "local-work-heading" }, h("strong", { textContent: localLabel(summary.state, DEPLOY_EVIDENCE_STATES) }), pill("Yerel kanıt", summary.state === "mismatch" ? "indeterminate" : "")), h("p", { textContent: deployFactLabel(summary) }), localFacts(localFact("Seçilen görev / ortam / servis", expected.key + " · " + expected.env + " · " + expected.service), localFact("Gözlem", evidenceEpoch(r.evaluated_at)), localFact("Görev kaydı zamanı", evidenceEpoch(r.task_checked_at)), localFact("Yerel kayıt güncelliği", localLabel(r.task_freshness, { within_requested_window: "İstenen 60 dakikalık pencere içinde", stale: "Eski", unknown: LOCAL_UNKNOWN })), localFact("Beklenen tam SHA", expected.expected_sha), localFact("Kaydedilen deploy SHA", evidenceSha(d.recorded_deployed_sha)), localFact("Kaydedilen HEAD", evidenceSha(d.recorded_head_sha)), localFact("Kayıtlı commit karşılaştırma kanıtı", deployFactLabel(fact)), localFact("Bekleyen commit sayısı", localRevision(d.pending_commit_count)), localFact("Test koşusu / sayıları", "Bilinmiyor"), localFact("Canlı sağlık", "Bilinmiyor"), localFact("Release hazır olma", "Değerlendirilmedi")), h("p", { class: "warn small", textContent: "Bu geçmiş yerel kayıt; yeni Jenkins/Jira sorgusu, deploy, test, sağlık veya release onayı değildir." }), localDetails("Kayıtlı tag ve build kanıtları", h("div", {}, localFacts(localFact("Tag kanıtı", deployFactLabel(tag.evidence)), localFact("Build numarası", localRevision(tag.build_number)), localFact("Tag kimliği SHA256", localDigest(tag.observed_tag_sha256)), localFact("Çözümlenen commit SHA256 özeti", localDigest(tag.resolved_tag_sha256)), localFact("Kayıt zamanı", evidenceEpoch(tag.captured_at))), build("Bağlı build", linked), build("Exact izlenen build", watcher))), localDetails("Yerel önbellek kaynakları", h("div", {}, source("Deploy kaydı", r.deploy_source), source("Jenkins kaydı", r.jenkins_source))));
}
const deployCardDigest = (v) => typeof v === "string" && /^[a-f0-9]{64}$/.test(v);
const deployFullSha = (v) => typeof v === "string" && /^[a-fA-F0-9]{40}$/.test(v) && !/^(0{40})$/.test(v);
function deployRecordedIntent(v) {
    if (!v || typeof v !== "object")
        return null;
    const o = v;
    const now = Math.floor(Date.now() / 1000);
    if (!deployFullSha(o.expected_sha) || o.expected_sha !== o.expected_sha.toLowerCase() || !deployCardDigest(o.revision) ||
        typeof o.accepted_at !== "number" || !Number.isSafeInteger(o.accepted_at) || o.accepted_at <= 0 || o.accepted_at > now || now - o.accepted_at > 3600)
        return null;
    return { expected_sha: o.expected_sha, accepted_at: o.accepted_at, revision: o.revision };
}
function deployCardEvidence(item, unique) {
    const details = h("details", { class: "sub deploy-local-evidence" }, h("summary", { textContent: "Yerel deploy kanıtı" }));
    const mount = h("div", { class: "deploy-local-evidence-body" });
    details.append(mount);
    let dispose = null;
    const validScope = unique && localKey(item.key) && evidenceDeployName(item.env) && evidenceDeployName(item.service, true);
    const scopeRevision = deployCardDigest(item.evidence_scope_revision) ? item.evidence_scope_revision : null;
    const intent = scopeRevision && validScope && !item.stale && !item.error ? deployRecordedIntent(item.expected_intent) : null;
    details.addEventListener("toggle", () => {
        if (!details.isConnected)
            return;
        if (!details.open) {
            dispose?.();
            dispose = null;
            mount.replaceChildren();
            return;
        }
        if (mount.childElementCount)
            return;
        const title = item.key + " · " + item.env + " · " + item.service;
        if (!validScope) {
            mount.append(h("section", { class: "local-evidence-inspection", ariaLabel: "Yerel deploy kanıt özeti" }, h("p", { class: "muted small", textContent: title }), h("p", { class: "warn small", textContent: "Görev/ortam kaydı benzersiz veya geçerli değil. Kanıt okunamaz." })));
            return;
        }
        const scope = { env: item.env, key: item.key, service: item.service };
        let useRecorded = !!intent;
        const sha = h("input", { type: "text", ariaLabel: "Beklenen tam commit SHA", placeholder: "Beklenen commit SHA (40 hex)", autocomplete: "off", spellcheck: false });
        const confirmed = h("input", { type: "checkbox", ariaLabel: "Beklenen SHA doğrulandı" });
        const confirmLabel = h("label", { class: "toggle" }, confirmed, " Beklenen commit SHA'yı doğruladım");
        const button = h("button", { type: "button", textContent: "Yerel deploy kanıtını oku" });
        const changeSource = h("button", { type: "button", class: "ghost" });
        const source = h("p", { class: "muted small" });
        const body = h("div", { class: "local-evidence-result" });
        const request = () => {
            const expected = useRecorded ? deployRecordedIntent(intent)?.expected_sha : sha.value;
            return expected && deployFullSha(expected) && (useRecorded || confirmed.checked) ? { ...scope, expected_sha: expected.toLowerCase(), max_age_seconds: 3600 } : null;
        };
        const reader = evidenceReader(button, body, () => details.open && !!request());
        dispose = () => reader.reset();
        const resetInput = () => {
            const valid = deployFullSha(sha.value), invalid = sha.value !== "" && !valid;
            sha.setAttribute("aria-invalid", String(invalid));
            confirmed.checked = false;
            confirmed.disabled = useRecorded || !valid;
            reader.reset(invalid ? "Geçersiz commit SHA: tam 40 onaltılık karakter gir; değer değiştirilmez." : useRecorded ?
                "Kayıtlı hedefle yalnız yerel kanıtı oku." : "Beklenen tam SHA'yı gir ve doğrula.");
        };
        const updateSource = () => {
            confirmLabel.hidden = useRecorded;
            sha.readOnly = useRecorded;
            sha.value = useRecorded ? intent.expected_sha : "";
            source.textContent = useRecorded ?
                "Hangar'ın kabul edilen deploy isteğinde kaydettiği kesin hedef · " + evidenceEpoch(intent.accepted_at) + ". Güncel HEAD, PR merge SHA veya deploy sonucu değildir." :
                "Bu görev için güncel, kesin kayıtlı hedef yok veya başka SHA seçildi. Hedefi task/PR kaydından doğrula; HEAD ve deploy sonucu otomatik kullanılmaz.";
            changeSource.hidden = !intent;
            changeSource.textContent = useRecorded ? "Başka SHA karşılaştır" : "Kayıtlı hedefe dön";
            resetInput();
        };
        sha.addEventListener("input", () => { if (!useRecorded)
            resetInput(); });
        confirmed.addEventListener("change", () => reader.reset("Beklenen SHA'yı doğrula ve yerel kanıtı oku."));
        changeSource.addEventListener("click", () => { if (intent) {
            useRecorded = !useRecorded;
            updateSource();
        } });
        button.addEventListener("click", () => {
            const selected = request();
            if (!selected) {
                reader.reset("Hedef eski veya doğrulanamadı. Kartı yenileyip tekrar seç.");
                return;
            }
            const expectedIntent = useRecorded ? intent : null;
            void reader.read("/deploy/evidence-summary", { ...selected }, v => {
                const result = localRecord(v);
                // The service can be remapped and a new intent recorded while the
                // card is open. Reject a result from any different observation.
                if (result.recorded_scope_revision !== scopeRevision) {
                    // An otherwise valid card can expire while open. Validate the
                    // response envelope but expose only unknown until a fresh redraw.
                    if (scopeRevision && result.recorded_scope_revision === null && localRecord(result.summary).state === "unknown") {
                        renderDeployEvidence(v, selected);
                        return h("p", { class: "warn small", textContent: "Yerel deploy kanıtı bilinmiyor. Kayıt eski veya kapsam artık doğrulanamıyor; kartı yenile." });
                    }
                    throw new Error("Deploy kartı kaydı değişti.");
                }
                if (!scopeRevision && localRecord(result.summary).state !== "unknown")
                    throw new Error("Kayıt kapsamı belirsiz.");
                if (expectedIntent) {
                    const observed = deployRecordedIntent(result.recorded_expected_intent);
                    if (!observed || observed.revision !== expectedIntent.revision ||
                        observed.expected_sha !== selected.expected_sha || observed.accepted_at !== expectedIntent.accepted_at)
                        throw new Error("Kayıtlı hedef değişti.");
                }
                return renderDeployEvidence(v, selected);
            });
        });
        updateSource();
        mount.append(h("section", { class: "local-evidence-inspection", ariaLabel: "Yerel deploy kanıt özeti" }, h("p", { class: "muted small", textContent: title + " · Geçmiş yerel kayıt; uzak kontrol veya deploy yapılmaz." }), source, h("div", { class: "bar" }, sha, changeSource, button), confirmLabel, body));
    });
    return details;
}
const worklogInventoryActions = {
    verify_exact_jira_id_separately: { statuses: ["uncertain"], label: "Jira'daki kesin pozitif ID ile ayrı doğrulama" },
    verify_exact_tempo_marker_separately: { statuses: ["uncertain", "blocked"], label: "Özgün Tempo marker ile ayrı doğrulama" },
    blocked_no_usable_receipt: { statuses: ["uncertain", "blocked"], label: "Kullanılabilir makbuz yok; ayrı inceleme" },
    recorded_local_observation_review_only: { statuses: ["uncertain"], label: "Önceki yerel kanıt kaydı; güncel uzak kanıt değil" },
    recorded_sent_read_only: { statuses: ["sent"], label: "Yerel gönderim kaydı; uzak kanıt değil" },
    legacy_sent_unverified: { statuses: ["sent"], label: "Eski gönderim kaydı; doğrulanmadı" },
    recorded_not_dispatched_review_only: { statuses: ["failed"], label: "Yerel gönderilmedi kaydı; sadece inceleme" },
    recorded_rate_limit_review_only: { statuses: ["failed"], label: "Yerel istek sınırı kaydı; sadece inceleme" },
    review_unknown_receipt: { statuses: ["failed"], label: "Bilinmeyen makbuz; inceleme" },
    review_saved_draft: { statuses: ["draft"], label: "Kaydedilmiş taslak; inceleme" },
};
function worklogInventoryPanel(draft) {
    const box = h("section", { class: "card", ariaLabel: "Yerel worklog makbuz envanteri" });
    const notice = h("p", { class: "muted small", textContent: "Yalnız ekrandaki kaydedilmiş taslak revizyonunu okur; uzak Jira/Tempo kanıtı veya yeniden gönderme izni değildir." });
    const load = h("button", { type: "button", textContent: "Yerel makbuzları incele" });
    const result = h("div", { role: "status" });
    box.append(h("h3", { textContent: "Makbuz envanteri (salt okuma)" }), notice, load, result);
    load.addEventListener("click", async () => {
        load.disabled = true;
        result.textContent = "Kaydedilmiş kayıtlar okunuyor…";
        try {
            const view = await api(`/worklog/${draft.date}/inventory`);
            if (!box.isConnected)
                return;
            const counts = {
                draft: 0, sent: 0, failed: 0, blocked: 0, uncertain: 0,
                held_jira_id_review: 0, held_tempo_marker_review: 0, held_no_usable_receipt: 0, held_local_observation_review: 0,
            };
            const minutes = {
                total: 0, draft: 0, sent_recorded: 0, failed: 0, blocked: 0, uncertain: 0, held: 0,
            };
            const expected = new Map(draft.entries.map(e => [e.key, e]));
            const seen = new Set();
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
                    !action || !action.statuses.includes(row.status))
                    throw new Error("Inventory row mismatch");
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
                if (row.next_action === "verify_exact_jira_id_separately")
                    counts.held_jira_id_review++;
                if (row.next_action === "verify_exact_tempo_marker_separately")
                    counts.held_tempo_marker_review++;
                if (row.next_action === "blocked_no_usable_receipt")
                    counts.held_no_usable_receipt++;
                if (recorded)
                    counts.held_local_observation_review++;
                list.append(h("li", { textContent: `${entry.key} · ${entry.minutes} dk · ${action.label}${recorded ? ` (ID ${row.local_observation_id})` : ""}` }));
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
            result.replaceChildren(h("p", { textContent: `Taslak: ${counts.draft} · Gönderildi kaydı: ${counts.sent} · Hata: ${counts.failed} · Ön kontrol engeli: ${counts.blocked} · Belirsiz: ${counts.uncertain}` }), h("p", { class: "small", textContent: `Kaydedilmiş süre (uzak kayıt toplamı değil): ${minutes.total} dk · Taslak ${minutes.draft} dk · Gönderildi kaydı ${minutes.sent_recorded} dk · Hata ${minutes.failed} dk · Ön kontrol engeli ${minutes.blocked} dk · Belirsiz ${minutes.uncertain} dk · Engelli/belirsiz toplam ${minutes.held} dk.` }), h("p", { class: held ? "warn" : "muted", textContent: held ? `Günün kayıt engeli: ${held} satır. Jira ID incelemesi: ${counts.held_jira_id_review} · Tempo marker incelemesi: ${counts.held_tempo_marker_review} · Kullanılabilir makbuz yok: ${counts.held_no_usable_receipt} · Yerel kanıt kaydı: ${counts.held_local_observation_review}. Engel değişmedi.` : "Kaydedilmiş revizyonda engelli veya belirsiz satır yok; bu bir gönderim izni değildir." }), list);
        }
        catch {
            if (box.isConnected)
                result.textContent = "Yerel envanter mevcut taslakla doğrulanamadı. Sayfayı yenileyin; hiçbir durum değişmedi.";
        }
        finally {
            load.disabled = false;
        }
    });
    return box;
}
// Explicit local preview of performance-budget.py's normalized v1 artifact.
// The JSON is evidence supplied by the user, not a trusted or live measurement.
const performanceReportMaxBytes = 256 * 1024;
const performanceReportRunNames = ["native-01-A.json", "native-02-B.json", "native-03-B.json", "native-04-A.json",
    "native-05-A.json", "native-06-B.json", "native-07-B.json", "native-08-A.json"];
const performanceSoakMetrics = [
    ["soak_terminal_hide", "Terminal gizle"], ["soak_issue_list", "İş listesi"], ["soak_filter", "Filtre"],
    ["soak_clear", "Filtre temizle"], ["soak_today", "Günüm"], ["soak_terminal_show", "Terminal göster"],
    ["soak_terminal_input", "Terminal girdi"],
];
const performanceSingleMetrics = [
    ["startup_first_observed_usable", "İlk kullanılabilir pencere"], ["first_issue_list", "İlk iş listesi"],
    ["filter", "Filtre"], ["clear_filter", "Filtre temizle"], ["today", "Günüm"],
    ["cached_issue_list", "Önbellekli iş listesi"], ["terminal_open_and_start", "Terminal aç / başlat"],
    ["terminal_round_trip", "Terminal gidiş-dönüş"],
];
const performanceResources = [
    ["one_core_cpu_percent_lower_bound", "CPU alt sınırı (% tek çekirdek)"],
    ["private_peak_sampled_mib", "Örneklenen private bytes tepe (MiB)"],
    ["private_last_window_median_mib", "Son pencere private bytes medyan (MiB)"],
    ["working_set_sum_peak_sampled_mib", "Working set toplam tepe (MiB)"],
];
const performanceComparisonReasons = {
    environment_metadata_mismatch: "Ortam meta verileri farklı.",
    non_sequential_process_blocks: "Bloklar ardışık değil.",
    insufficient_process_sample_coverage: "Süreç örnek kapsamı yetersiz.",
};
function perfRequire(condition) { if (!condition)
    throw new Error("Invalid normalized report"); }
function perfRecord(v) { perfRequire(v !== null && typeof v === "object" && !Array.isArray(v)); return v; }
function perfKeys(v, keys) {
    const obj = perfRecord(v);
    perfRequire(Object.keys(obj).length === keys.length && keys.every(k => Object.hasOwnProperty.call(obj, k)));
    return obj;
}
function perfNumber(v, min = 0, max = Number.MAX_SAFE_INTEGER) {
    perfRequire(typeof v === "number" && Number.isFinite(v) && v >= min && v <= max);
    return v;
}
function perfInt(v, min = 0, max = Number.MAX_SAFE_INTEGER) { const n = perfNumber(v, min, max); perfRequire(Number.isInteger(n)); return n; }
function perfDigest(v, len = 64) { perfRequire(typeof v === "string" && v.length === len && /^[0-9a-f]+$/.test(v)); return v; }
function perfEnum(v, allowed) { perfRequire(typeof v === "string" && allowed.includes(v)); return v; }
function perfList(v, max) { perfRequire(Array.isArray(v) && v.length <= max); return v; }
function perfNames(v, allowed) {
    const list = perfList(v, allowed.length).map(x => perfEnum(x, allowed));
    perfRequire(new Set(list).size === list.length);
    return list;
}
function perfSameMembers(a, b) { return a.length === b.length && a.every(x => b.includes(x)); }
function perfQuantiles(v) {
    const o = perfKeys(v, ["sample_count", "p50_ms", "p95_ms"]);
    const q = { sample_count: perfInt(o.sample_count, 1, 32000), p50_ms: perfNumber(o.p50_ms, 0, 3600000), p95_ms: perfNumber(o.p95_ms, 0, 3600000) };
    perfRequire(q.p50_ms <= q.p95_ms);
    return q;
}
function perfTwo(v, max = Number.MAX_SAFE_INTEGER) {
    perfRequire(Array.isArray(v) && v.length === 2);
    return v.map(x => perfNumber(x, 0, max));
}
function perfDelta(v, expected, rounding) {
    const n = perfNumber(v, -Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER);
    perfRequire(Math.abs(n - expected) <= rounding);
    return n;
}
function perfMemory(v) {
    const m = perfKeys(v, ["first_window_median_mib", "last_window_median_mib", "peak_sampled_mib", "growth_percent"]);
    const first = perfNumber(m.first_window_median_mib), last = perfNumber(m.last_window_median_mib), peak = perfNumber(m.peak_sampled_mib);
    perfRequire(first <= peak && last <= peak);
    if (m.growth_percent !== null)
        perfNumber(m.growth_percent, -100);
    return { peak, last };
}
function perfPhase(v, requestedSeconds) {
    const o = perfKeys(v, ["sample_count", "coverage_fraction", "maximum_sample_gap_ms", "actual_seconds", "sampled"]);
    const sample_count = perfInt(o.sample_count, 0, 4000), coverage_fraction = perfNumber(o.coverage_fraction, 0, 1);
    const maximum_sample_gap_ms = o.maximum_sample_gap_ms === null ? null : perfInt(o.maximum_sample_gap_ms, 1);
    const actual_seconds = perfNumber(o.actual_seconds, 0, Number.MAX_SAFE_INTEGER / 1000);
    perfRequire((sample_count < 2) === (maximum_sample_gap_ms === null) && actual_seconds >= requestedSeconds - .1
        && (sample_count >= 2 || coverage_fraction === 0));
    let sampled = null;
    if (o.sampled !== null) {
        const s = perfKeys(o.sampled, ["available", "sample_count", "covered_seconds", "sampled_cpu_seconds_lower_bound",
            "one_core_cpu_percent_lower_bound", "machine_cpu_percent_lower_bound", "working_set_sum", "private_bytes_sum",
            "peak_sampled_process_count", "observed_process_exits", "observer_p95_ms"]);
        perfRequire(s.available === true && s.sample_count === sample_count && sample_count >= 2 && coverage_fraction >= .75
            && maximum_sample_gap_ms !== null && maximum_sample_gap_ms <= 5000);
        const covered = perfNumber(s.covered_seconds, 0, actual_seconds + .01);
        // The adapter rounds coverage to 4 decimals and covered seconds to 2.
        perfRequire(covered > 0 && Math.abs(covered - actual_seconds * coverage_fraction) <= .0051 + actual_seconds * .0000501);
        perfNumber(s.sampled_cpu_seconds_lower_bound);
        perfNumber(s.machine_cpu_percent_lower_bound);
        perfInt(s.peak_sampled_process_count, 1, 128);
        perfInt(s.observed_process_exits);
        perfNumber(s.observer_p95_ms, 0, 3600000);
        const privateBytes = perfMemory(s.private_bytes_sum), workingSet = perfMemory(s.working_set_sum);
        sampled = { cpu: perfNumber(s.one_core_cpu_percent_lower_bound), privatePeak: privateBytes.peak, privateLast: privateBytes.last, workingSetPeak: workingSet.peak };
    }
    return { sample_count, coverage_fraction, maximum_sample_gap_ms, actual_seconds, sampled };
}
function perfRun(v, name, sha, count, extended) {
    const raw = perfRecord(v);
    let keys = ["file", "binary_sha256", "issue_count", "logical_processors", "environment_metadata_sha256", "requested_idle_seconds", "requested_soak_seconds",
        "native_window_first_observed_ms", "ui_metrics", "soak_actions", "soak_actions_per_second", "idle", "soak", "settled_private_mib"];
    const hasTime = Object.hasOwnProperty.call(raw, "started_epoch_ms") || Object.hasOwnProperty.call(raw, "finished_epoch_ms");
    if (hasTime)
        keys = [...keys, "started_epoch_ms", "finished_epoch_ms"];
    const r = perfKeys(raw, keys);
    perfRequire(r.file === name && r.binary_sha256 === sha && r.issue_count === count && r.requested_idle_seconds === (extended ? 60 : 10)
        && r.requested_soak_seconds === (extended ? 1800 : 15) && r.settled_private_mib === null);
    const started_epoch_ms = hasTime ? perfInt(r.started_epoch_ms, 1) : null, finished_epoch_ms = hasTime ? perfInt(r.finished_epoch_ms, 1) : null;
    perfRequire(started_epoch_ms === null || (finished_epoch_ms !== null && finished_epoch_ms > started_epoch_ms));
    const ui = perfKeys(r.ui_metrics, [...performanceSoakMetrics, ...performanceSingleMetrics].map(([k]) => k));
    const soakActions = perfInt(r.soak_actions, 7, 7 * 16000);
    const blockQuantiles = {}, observations = {};
    for (const [k] of performanceSoakMetrics) {
        const q = perfQuantiles(ui[k]);
        perfRequire(q.sample_count === soakActions / 7);
        blockQuantiles[k] = q;
    }
    for (const [k] of performanceSingleMetrics) {
        const obs = perfKeys(ui[k], ["sample_count", "observation_ms", "p50_ms", "p95_ms"]);
        perfRequire(obs.sample_count === 1 && obs.p50_ms === null && obs.p95_ms === null);
        observations[k] = perfNumber(obs.observation_ms, 0, 3600000);
    }
    const idle = perfPhase(r.idle, extended ? 60 : 10), soak = perfPhase(r.soak, extended ? 1800 : 15);
    const soakRate = perfNumber(r.soak_actions_per_second);
    perfRequire(Math.abs(soakRate - soakActions / soak.actual_seconds) <= .00051);
    return { file: name, binary_sha256: sha, issue_count: count, logical_processors: perfInt(r.logical_processors, 1, 4096),
        environment_metadata_sha256: perfDigest(r.environment_metadata_sha256), started_epoch_ms, finished_epoch_ms,
        requested_idle_seconds: extended ? 60 : 10, requested_soak_seconds: extended ? 1800 : 15,
        native_window_first_observed_ms: perfNumber(r.native_window_first_observed_ms, 0, 3600000), soak_actions: soakActions,
        soak_actions_per_second: soakRate, idle, soak, blockQuantiles, observations };
}
function perfComparison(v, runs, missing, identical) {
    const raw = perfRecord(v);
    if (raw.state === "incomplete") {
        const o = perfKeys(raw, ["state", "missing_files", "metrics"]);
        const absent = perfNames(o.missing_files, performanceReportRunNames);
        perfRequire(missing.length > 0 && perfSameMembers(absent, missing) && o.metrics === null);
        return { state: "incomplete", missing: absent };
    }
    perfRequire(missing.length === 0 && runs.length === 4);
    if (raw.state === "incomparable") {
        const o = perfKeys(raw, ["state", "reasons", "metrics"]);
        const reasons = perfNames(o.reasons, Object.keys(performanceComparisonReasons));
        perfRequire(reasons.length > 0 && o.metrics === null);
        return { state: "incomparable", reasons };
    }
    const o = perfKeys(raw, ["state", "reasons", "metrics", "identical_binary_repeatability"]);
    perfRequire(o.state === "matched_artifact_metadata" && Array.isArray(o.reasons) && o.reasons.length === 0 && o.identical_binary_repeatability === identical);
    perfRequire(runs.every(r => r.idle.sampled !== null && r.soak.sampled !== null &&
        r.environment_metadata_sha256 === runs[0].environment_metadata_sha256 && r.logical_processors === runs[0].logical_processors));
    for (let i = 1; i < runs.length; i++) {
        const start = runs[i].started_epoch_ms, prev = runs[i - 1].finished_epoch_ms;
        if (start !== null && prev !== null)
            perfRequire(prev < start);
    }
    const m = perfKeys(o.metrics, ["ui_soak", "single_observations", "native_sampled", "settled_memory_delta_mib"]);
    perfRequire(m.settled_memory_delta_mib === null);
    const soak = perfKeys(m.ui_soak, performanceSoakMetrics.map(([k]) => k));
    const latencies = performanceSoakMetrics.map(([k]) => {
        const m = perfKeys(soak[k], ["A", "B", "B_minus_A_pooled_p95_ms"]);
        const a = perfKeys(m.A, ["pooled", "block_p95_ms"]), b = perfKeys(m.B, ["pooled", "block_p95_ms"]);
        const A = perfQuantiles(a.pooled), B = perfQuantiles(b.pooled);
        perfRequire(A.sample_count === (runs[0].soak_actions + runs[3].soak_actions) / 7 && B.sample_count === (runs[1].soak_actions + runs[2].soak_actions) / 7);
        const av = perfTwo(a.block_p95_ms, 3600000), bv = perfTwo(b.block_p95_ms, 3600000);
        const aq = [runs[0].blockQuantiles[k], runs[3].blockQuantiles[k]], bq = [runs[1].blockQuantiles[k], runs[2].blockQuantiles[k]];
        perfRequire(av[0] === aq[0].p95_ms && av[1] === aq[1].p95_ms && bv[0] === bq[0].p95_ms && bv[1] === bq[1].p95_ms);
        // Nearest-rank quantiles of a union lie between the constituent quantiles.
        for (const key of ["p50_ms", "p95_ms"]) {
            perfRequire(A[key] >= Math.min(aq[0][key], aq[1][key]) && A[key] <= Math.max(aq[0][key], aq[1][key]));
            perfRequire(B[key] >= Math.min(bq[0][key], bq[1][key]) && B[key] <= Math.max(bq[0][key], bq[1][key]));
        }
        return { A, B, delta: perfDelta(m.B_minus_A_pooled_p95_ms, B.p95_ms - A.p95_ms, .011) };
    });
    const single = perfKeys(m.single_observations, performanceSingleMetrics.map(([k]) => k));
    const singles = performanceSingleMetrics.map(([k]) => {
        const o = perfKeys(single[k], ["A_observations_ms", "B_observations_ms", "p95_ms"]);
        perfRequire(o.p95_ms === null);
        const A = perfTwo(o.A_observations_ms, 3600000), B = perfTwo(o.B_observations_ms, 3600000);
        perfRequire(A[0] === runs[0].observations[k] && A[1] === runs[3].observations[k] && B[0] === runs[1].observations[k] && B[1] === runs[2].observations[k]);
        return { A, B, delta: null };
    });
    const n = perfKeys(m.native_sampled, ["idle", "soak"]);
    const resources = (phase) => {
        const p = perfKeys(n[phase], performanceResources.map(([k]) => k));
        return performanceResources.map(([k], index) => {
            const m = perfKeys(p[k], ["A_observations", "B_observations", "B_minus_A_block_median"]);
            const A = perfTwo(m.A_observations), B = perfTwo(m.B_observations);
            const metric = (r) => { const s = r[phase].sampled; return [s.cpu, s.privatePeak, s.privateLast, s.workingSetPeak][index]; };
            perfRequire(A[0] === metric(runs[0]) && A[1] === metric(runs[3]) && B[0] === metric(runs[1]) && B[1] === metric(runs[2]));
            return { A, B, delta: perfDelta(m.B_minus_A_block_median, (B[0] + B[1] - A[0] - A[1]) / 2, .0011) };
        });
    };
    return { state: "matched_artifact_metadata", identical, latencies, singles, native: { idle: resources("idle"), soak: resources("soak") } };
}
// JSON.parse silently takes the last duplicate key. Match the adapter's refusal of ambiguous
// objects, including escaped spellings of the same key, and bound nesting before parsing.
function perfUnambiguousJson(text) {
    const containers = [];
    for (let i = 0; i < text.length; i++) {
        const c = text[i];
        if (c === "{" || c === "[") {
            containers.push(c === "{" ? new Set() : null);
            perfRequire(containers.length <= 32);
        }
        else if (c === "}" || c === "]") {
            perfRequire(containers.length > 0);
            containers.pop();
        }
        else if (c === '"') {
            const start = i++;
            while (i < text.length && text[i] !== '"') {
                if (text[i] === "\\")
                    i++;
                i++;
            }
            perfRequire(i < text.length);
            let after = i + 1;
            while (after < text.length && /[ \r\n\t]/.test(text[after]))
                after++;
            if (text[after] === ":") {
                const keys = containers[containers.length - 1];
                perfRequire(keys instanceof Set);
                const key = JSON.parse(text.slice(start, i + 1));
                perfRequire(typeof key === "string" && !keys.has(key));
                keys.add(key);
            }
        }
    }
    perfRequire(containers.length === 0);
    // Full JSON grammar validation (scanner above only bounds shape and key identity).
    return JSON.parse(text);
}
/** Format validation only: raw-file digests and producer claims are not authenticated here. */
function parsePerformanceReport(text) {
    perfRequire(text.length > 0 && text.length <= performanceReportMaxBytes);
    const report = perfKeys(perfUnambiguousJson(text), ["schema_version", "report_only", "timing_gate", "source_context", "artifact_integrity", "comparison", "runs", "extended_soak", "limits"]);
    perfRequire(report.schema_version === 1 && report.report_only === true && report.timing_gate === null);
    const c = perfKeys(report.source_context, ["reference_commit", "candidate_commit", "reference_sha256", "candidate_sha256", "os", "architecture"]);
    perfRequire(c.os === "Windows");
    const context = { reference_commit: perfDigest(c.reference_commit, 40), candidate_commit: perfDigest(c.candidate_commit, 40),
        reference_sha256: perfDigest(c.reference_sha256), candidate_sha256: perfDigest(c.candidate_sha256), architecture: perfEnum(c.architecture, ["X64", "ARM64"]) };
    const provenance = perfKeys(report.artifact_integrity, ["files", "bundle_sha256", "missing_required_runs", "producer_provenance_verified"]);
    perfRequire(provenance.producer_provenance_verified === false);
    const allowed = ["native-comparison-context.json", ...performanceReportRunNames, "native-extended.json"];
    const files = perfList(provenance.files, 10).map(value => {
        const f = perfKeys(value, ["name", "size_bytes", "sha256"]);
        return { name: perfEnum(f.name, allowed), sha256: perfDigest(f.sha256), size_bytes: perfInt(f.size_bytes, 1, 16 * 1024 * 1024) };
    });
    const names = files.map(f => f.name);
    perfRequire(new Set(names).size === names.length && names.includes(allowed[0]));
    const missing = perfNames(provenance.missing_required_runs, performanceReportRunNames);
    perfRequire(perfSameMembers(missing, performanceReportRunNames.filter(n => !names.includes(n))));
    const runs = perfList(report.runs, 8).map(value => {
        const n = perfEnum(perfRecord(value).file, performanceReportRunNames), i = performanceReportRunNames.indexOf(n);
        return perfRun(value, n, n.endsWith("-A.json") ? context.reference_sha256 : context.candidate_sha256, i < 4 ? 500 : 2000, false);
    }).sort((a, b) => a.file.localeCompare(b.file));
    perfRequire(perfSameMembers(runs.map(r => r.file), performanceReportRunNames.filter(n => names.includes(n))) && new Set(runs.map(r => r.file)).size === runs.length);
    const compare = perfKeys(report.comparison, ["500", "2000"]);
    const identical = context.reference_sha256 === context.candidate_sha256;
    const comparisons = [500, 2000].map((count, i) => {
        const group = performanceReportRunNames.slice(i * 4, i * 4 + 4);
        return perfComparison(compare[String(count)], runs.filter(r => group.includes(r.file)), missing.filter(n => group.includes(n)), identical);
    });
    let extended = null;
    if (report.extended_soak !== null) {
        const e = perfKeys(report.extended_soak, ["state", "comparison", "observation"]);
        perfRequire(names.includes("native-extended.json") && e.state === "candidate_only" && e.comparison === null);
        extended = perfRun(e.observation, "native-extended.json", context.candidate_sha256, 2000, true);
    }
    else
        perfRequire(!names.includes("native-extended.json"));
    // Never render producer-supplied freeform claims. Bound the legacy limits field as well.
    perfRequire(perfList(report.limits, 16).every(x => typeof x === "string" && x.length <= 512));
    return { context, bundle: perfDigest(provenance.bundle_sha256), files, comparisons, runs, extended };
}
function perfValue(n) { return n === null ? "Bilinmiyor" : n.toLocaleString("tr-TR", { maximumFractionDigits: 3 }); }
function perfDate(n) { return n === null || Number.isNaN(new Date(n).getTime()) ? "Bilinmiyor" : new Date(n).toLocaleString("tr-TR", { timeZone: "UTC" }) + " UTC"; }
function perfTable(headers, rows) {
    return h("div", { class: "performance-table-wrap" }, h("table", {}, h("thead", {}, h("tr", {}, ...headers.map(textContent => h("th", { textContent, scope: "col" })))), h("tbody", {}, ...rows.map(row => h("tr", {}, ...row.map((textContent, i) => i === 0 ? h("th", { textContent, scope: "row" }) : h("td", { textContent })))))));
}
function perfObserved(values) { return values.map(perfValue).join(" / "); }
function perfNativeTable(rows) {
    return perfTable(["Ölçüm", "A (2 blok)", "B (2 blok)", "B − A blok medyanı"], rows.map((x, i) => [performanceResources[i][1], perfObserved(x.A), perfObserved(x.B), perfValue(x.delta)]));
}
function perfComparisonCard(count, c) {
    const card = h("section", { class: "performance-card", ariaLabel: count + " iş karşılaştırması" }, h("h2", { textContent: count + " iş · ABBA (10 sn idle / 15 sn soak)" }));
    if (c.state === "incomplete") {
        card.append(h("p", { class: "warn", textContent: "Eksik bloklar · karşılaştırma yok." }), h("p", { textContent: c.missing.join(", ") }));
        return card;
    }
    if (c.state === "incomparable") {
        card.append(h("p", { class: "warn", textContent: "Karşılaştırılamaz · metrik farkı yok." }), h("ul", {}, ...c.reasons.map(r => h("li", { textContent: performanceComparisonReasons[r] }))));
        return card;
    }
    card.append(h("p", { textContent: c.identical ? "A/A · aynı binary, tekrarlanabilirlik gözlemi" : "A/B · farklı binary, keşif amaçlı karşılaştırma" }), h("p", { class: "muted small", textContent: "Raporun ortam meta verileri eşleşiyor (bağımsız doğrulanmadı). Farklar eşik veya hızlanma kanıtı değildir." }), h("h3", { textContent: "Soak kullanıcı işlemleri (ms)" }), perfTable(["İşlem", "A p50 / p95 (n)", "B p50 / p95 (n)", "B − A p95"], c.latencies.map((x, i) => [
        performanceSoakMetrics[i][1], perfObserved([x.A.p50_ms, x.A.p95_ms]) + " (" + x.A.sample_count + ")",
        perfObserved([x.B.p50_ms, x.B.p95_ms]) + " (" + x.B.sample_count + ")", perfValue(x.delta)
    ])), h("details", {}, h("summary", { textContent: "Tek gözlemler (p95 hesaplanmadı)" }), perfTable(["İşlem (ms)", "A (iki gözlem)", "B (iki gözlem)"], c.singles.map((x, i) => [performanceSingleMetrics[i][1], perfObserved(x.A), perfObserved(x.B)]))), h("details", {}, h("summary", { textContent: "Idle örneklenen kaynaklar" }), perfNativeTable(c.native.idle)), h("details", { open: true }, h("summary", { textContent: "Soak örneklenen kaynaklar" }), perfNativeTable(c.native.soak)));
    return card;
}
function perfRunRow(r) {
    const phase = (p) => perfValue(p.coverage_fraction * 100) + "% · " + p.sample_count + " örnek · " + perfValue(p.maximum_sample_gap_ms) + " ms aralık · " + (p.sampled ? "raporlandı" : "kaynak bilinmiyor");
    return [r.file, perfDate(r.started_epoch_ms), perfDate(r.finished_epoch_ms), phase(r.idle), phase(r.soak)];
}
function perfRender(report) {
    const c = report.context;
    const section = h("div", { class: "performance-report" }, h("section", { class: "performance-card" }, h("h2", { textContent: "Kaynak · Windows " + c.architecture }), h("p", { class: "warn", textContent: "Yerel içe aktarım · üretici ve ham dosya kanıtı bağımsız doğrulanmadı. Sentetik fixture; gerçek VDI/üretim ölçümü değil." }), h("dl", { class: "performance-source" }, ...[
        ["A (referans) commit", c.reference_commit], ["A SHA256", c.reference_sha256],
        ["B (aday) commit", c.candidate_commit], ["B SHA256", c.candidate_sha256],
        ["Rapordaki bundle SHA256", report.bundle], ["Ham dosya kayıtları", String(report.files.length)]
    ].flatMap(([k, v]) => [h("dt", { textContent: k }), h("dd", { textContent: v, class: "mono" })])), h("details", {}, h("summary", { textContent: "Rapordaki ham dosya manifesti" }), perfTable(["Dosya", "Bayt", "Bildirilen SHA256"], report.files.map(f => [f.name, String(f.size_bytes), f.sha256])))), perfComparisonCard(500, report.comparisons[0]), perfComparisonCard(2000, report.comparisons[1]), h("section", { class: "performance-card" }, h("h2", { textContent: "Blok kapsamı ve ölçüm zamanı" }), report.runs.length ? perfTable(["Blok", "Başlangıç", "Bitiş", "Idle kapsamı", "Soak kapsamı"], report.runs.map(perfRunRow)) : h("p", { class: "muted", textContent: "ABBA blok gözlemi yok." })), h("section", { class: "performance-card" }, h("h2", { textContent: "Uzun soak · 2.000 iş / 30 dk" }), report.extended ? perfExtended(report.extended) : h("p", { class: "muted", textContent: "Uzun soak raporu yok. Bilinmiyor." })), h("section", { class: "performance-card" }, h("h2", { textContent: "Yorum sınırları" }), h("ul", {}, ...["Zamanlama başarı/başarısızlık kapısı yok. İki blok küçük ve keşif amaçlıdır.",
        "Private bytes fiziksel RAM değildir; Working set toplamında ortak sayfalar birden fazla sayılabilir.",
        "CPU örneklerinden hesaplanan alt sınırdır; kısa ömürlü süreçler ve çıkış CPU’su tam gözlenmez.",
        "Soak son pencere medyanı, yerleşmiş bellek değildir. Soak sonrası settle ölçümü yok; bellek kaçağı sonucu çıkarılmaz.",
        "Ölçüm zamanı eski v1 raporlarında bulunmayabilir. İçe aktarım zamanı ölçümün zamanı değildir."].map(textContent => h("li", { textContent })))));
    return section;
}
function perfExtended(r) {
    const p = r.soak.sampled;
    return h("div", {}, h("p", { textContent: "Sadece aday · A/B karşılaştırması ve fark yok." }), perfTable(["Blok", "Başlangıç", "Bitiş", "Idle kapsamı", "Soak kapsamı"], [perfRunRow(r)]), h("p", { class: "muted", textContent: "Soak süresi: " + perfValue(r.soak.actual_seconds) + " sn · " + r.soak_actions + " işlem · " + perfValue(r.soak_actions_per_second) + " işlem/sn" }), p ? perfTable(["Örneklenen kaynak", "B gözlemi"], performanceResources.map(([, label], i) => [label, perfValue([p.cpu, p.privatePeak, p.privateLast, p.workingSetPeak][i])])) :
        h("p", { class: "warn", textContent: "Kaynak ölçümü bilinmiyor · yetersiz örnek kapsamı." }));
}
async function renderPerformance() {
    const mount = view;
    const input = h("input", { type: "file", accept: ".json,application/json", ariaLabel: "Normalize performans raporu seç" });
    const clear = h("button", { type: "button", textContent: "Raporu temizle", disabled: true });
    const status = h("p", { class: "muted", role: "status", textContent: "Rapor seçilmedi. İçe aktarılan rapor yok." });
    const body = h("div");
    let generation = 0;
    clear.addEventListener("click", () => {
        generation++;
        input.value = "";
        clear.disabled = true;
        status.className = "muted";
        status.textContent = "Rapor temizlendi. İçe aktarılan rapor yok.";
        body.replaceChildren();
    });
    input.addEventListener("change", () => {
        const file = input.files?.[0];
        const version = ++generation;
        body.replaceChildren();
        clear.disabled = false;
        status.className = "muted";
        status.textContent = "Rapor okunuyor…";
        void (async () => {
            try {
                if (!file || file.size === 0 || file.size > performanceReportMaxBytes)
                    throw new Error("size");
                const bytes = await file.arrayBuffer();
                if (bytes.byteLength !== file.size || bytes.byteLength > performanceReportMaxBytes)
                    throw new Error("size");
                const report = parsePerformanceReport(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
                if (version !== generation || !mount.isConnected)
                    return;
                body.replaceChildren(perfRender(report));
                status.textContent = "Rapor biçimi okundu · kaynak doğrulanmadı. İçe aktarım: " + perfDate(Date.now());
            }
            catch {
                if (version !== generation || !mount.isConnected)
                    return;
                status.className = "error";
                status.textContent = "Rapor okunamadı. Normalize v1 JSON seçin (en çok 256 KiB). Hiçbir ölçüm gösterilmiyor.";
            }
            finally {
                if (version === generation && mount.isConnected)
                    input.value = "";
            }
        })();
    });
    mount.append(livePerformancePanel());
    mount.append(h("section", { class: "performance-panel", ariaLabel: "Performans raporu" }, h("h1", { textContent: "Performans raporu" }), h("p", { class: "muted", textContent: "Açıkça seçilen yerel normalize JSON'u yalnız bu ekranda önizler. Dosya yüklenmez, saklanmaz; ağ isteği veya benchmark başlatılmaz." }), h("p", {}, h("code", { textContent: "python3 .github/scripts/performance-budget.py <artifact-directory> > report.json" })), h("div", { class: "bar" }, input, clear), status, body));
}
const livePerfDurationMs = 30000, livePerfIntervalMs = 2000, livePerfMaxSamples = 16;
const livePerfRun = { samples: [], state: "idle", reason: "" };
let livePerfGeneration = 0, livePerfNext;
let livePerfDeadline;
let livePerfRequest = null;
let livePerfRefresh = null;
function livePerfNumber(value) {
    return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
}
function parseLivePerfSample(raw, timerLate) {
    if (!raw || typeof raw !== "object")
        throw new Error("invalid sample");
    const envelope = raw;
    if (envelope.schema_version !== 1 || envelope.scope !== "ted_daemon_process_only" ||
        !envelope.resources || typeof envelope.resources !== "object")
        throw new Error("invalid scope");
    const resource = envelope.resources;
    const elapsed = livePerfNumber(envelope.elapsed_ms);
    if (elapsed === null)
        throw new Error("invalid clock");
    const instance = typeof envelope.instance === "string" && /^[0-9a-f]{64}$/.test(envelope.instance) ? envelope.instance : null;
    const observedAt = typeof resource.observed_at === "string" && resource.observed_at.length <= 40 &&
        Number.isFinite(Date.parse(resource.observed_at)) ? resource.observed_at : null;
    const sampled = (resource.status === "sampled" || resource.status === "partial") && !!instance && !!observedAt;
    return { instance: sampled ? instance : null, elapsed, observedAt: sampled ? observedAt : null,
        cpu: sampled ? livePerfNumber(resource.cpu_time_ms) : null,
        resident: sampled ? livePerfNumber(resource.resident_bytes) : null, timerLate };
}
function livePerfCpu(previous, next) {
    // No deltas across daemon restarts, clock regression or unavailable samples.
    if (!previous || !previous.instance || previous.instance !== next.instance || previous.cpu === null ||
        next.cpu === null || next.cpu < previous.cpu || next.elapsed <= previous.elapsed)
        return null;
    return 100 * (next.cpu - previous.cpu) / (next.elapsed - previous.elapsed);
}
function stopLivePerf(state, reason = "") {
    livePerfGeneration++;
    if (livePerfNext !== undefined)
        clearTimeout(livePerfNext);
    if (livePerfDeadline !== undefined)
        clearTimeout(livePerfDeadline);
    livePerfNext = undefined;
    livePerfDeadline = undefined;
    livePerfRequest?.abort();
    livePerfRequest = null;
    livePerfRun.state = state;
    livePerfRun.reason = reason;
    livePerfRefresh?.();
}
function startLivePerf() {
    if (livePerfRun.state === "running")
        return;
    stopLivePerf("running");
    livePerfRun.samples = [];
    const generation = livePerfGeneration, start = performance.now();
    const alive = () => generation === livePerfGeneration && livePerfRun.state === "running";
    livePerfDeadline = setTimeout(() => { if (alive())
        stopLivePerf("complete"); }, livePerfDurationMs);
    const tick = async (due) => {
        if (!alive())
            return;
        const now = performance.now();
        if (now - start >= livePerfDurationMs || livePerfRun.samples.length >= livePerfMaxSamples) {
            stopLivePerf("complete");
            return;
        }
        const request = new AbortController();
        livePerfRequest = request;
        const timeout = setTimeout(() => request.abort(), Math.min(livePerfIntervalMs, livePerfDurationMs - (now - start)));
        try {
            const raw = await api("/performance/sample", { method: "GET", signal: request.signal, cache: "no-store" });
            if (!alive())
                return;
            if (performance.now() - start >= livePerfDurationMs) {
                stopLivePerf("complete");
                return;
            }
            const sample = parseLivePerfSample(raw, due === null ? null : Math.max(0, now - due));
            livePerfRun.samples.push(sample);
            livePerfRefresh?.();
            if (livePerfRun.samples.length >= livePerfMaxSamples) {
                stopLivePerf("complete");
                return;
            }
            const nextDue = performance.now() + livePerfIntervalMs;
            livePerfNext = setTimeout(() => void tick(nextDue), livePerfIntervalMs);
        }
        catch {
            if (alive())
                stopLivePerf("error", "Örnek alınamadı veya zaman aşımı. Kısmi gözlem korunuyor.");
        }
        finally {
            clearTimeout(timeout);
            if (livePerfRequest === request)
                livePerfRequest = null;
        }
    };
    livePerfRefresh?.();
    void tick(null);
}
window.addEventListener("pagehide", () => { if (livePerfRun.state === "running")
    stopLivePerf("cancelled"); });
function livePerformancePanel() {
    const start = h("button", { type: "button", textContent: "30 sn yerel ölçüm başlat" });
    const cancel = h("button", { type: "button", textContent: "Ölçümü durdur" });
    const clear = h("button", { type: "button", textContent: "Ölçümü temizle" });
    const status = h("p", { role: "status", class: "muted" });
    const results = h("div", { class: "performance-table-wrap" });
    const section = h("section", { class: "performance-panel performance-card live-performance", ariaLabel: "Gerçek yerel gözlem" }, h("h2", { textContent: "Gerçek yerel gözlem · en çok 30 sn" }), h("p", { class: "muted", textContent: "Yalnız Hangar daemon süreci CPU ve yerleşik bellek (Windows Working Set / diğer platform RSS). WebView, terminal, çocuk süreçler, toplam VDI kaynakları ve private bellek dahil değil. Ekranlar arasında geçiş yapabilirsiniz; aynı pencere içinde süre dolana kadar gözlem devam eder. Otomatik iş yükü, dosyaya yazma veya dış ağ isteği yok." }), h("p", { class: "muted", textContent: "CPU: tek mantıksal çekirdek %100, çok çekirdekte aşabilir. Zamanlayıcı gecikmesi tarayıcı/VDI planlamasını da içerir; işlem ya da girdi gecikmesi değildir. Örnek tepe değerleri kesin tepe veya bellek kaçağı kanıtı değildir." }), h("div", { class: "bar" }, start, cancel, clear), status, results);
    const draw = () => {
        start.disabled = livePerfRun.state === "running";
        cancel.disabled = livePerfRun.state !== "running";
        clear.disabled = livePerfRun.state === "running" || livePerfRun.state === "idle";
        const labels = { idle: "Ölçüm başlatılmadı.", running: "Ölçüm yapılıyor.", complete: "Ölçüm tamamlandı.", cancelled: "Ölçüm durduruldu.", error: livePerfRun.reason };
        status.textContent = labels[livePerfRun.state] + " " + livePerfRun.samples.length + " örnek.";
        const value = (n, unit = "") => n !== null ? n.toFixed(1) + unit : "Bilinmiyor";
        const rows = livePerfRun.samples.map((sample, i) => h("tr", {}, h("td", { textContent: sample.observedAt ?? "Bilinmiyor" }), h("td", { textContent: value(livePerfCpu(livePerfRun.samples[i - 1], sample), "%") }), h("td", { textContent: value(sample.resident === null ? null : sample.resident / 1048576, " MiB") }), h("td", { textContent: value(sample.timerLate, " ms") })));
        results.replaceChildren(...(rows.length ? [h("table", {}, h("thead", {}, h("tr", {}, ...["Gözlem (UTC)", "Daemon CPU", "Daemon RSS", "Zamanlayıcı geç kalma"].map(textContent => h("th", { textContent })))), h("tbody", {}, ...rows))] : []));
    };
    start.addEventListener("click", startLivePerf);
    cancel.addEventListener("click", () => { if (livePerfRun.state === "running")
        stopLivePerf("cancelled"); });
    clear.addEventListener("click", () => { if (livePerfRun.state !== "running") {
        livePerfRun.samples = [];
        stopLivePerf("idle");
    } });
    livePerfRefresh = () => { if (section.isConnected)
        draw();
    else
        livePerfRefresh = null; };
    draw();
    return section;
}
function aiReviewInvoke() {
    return window.__TAURI__?.core?.invoke;
}
const aiReviewDigest = (value) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
// UTF-8 always uses at least one byte per UTF-16 code unit. Refuse large
// pasted data before allocating an encoded buffer; never silently truncate.
const aiReviewBytes = (value, limit) => value.length > limit ? limit + 1 : new TextEncoder().encode(value).byteLength;
const AI_REVIEW_TEXT_LIMIT = 16 * 1024;
const AI_REVIEW_JSON_LIMIT = 192 * 1024;
const AI_REVIEW_ANCHOR_LIMIT = 32;
const AI_REVIEW_ANCHOR_BYTES = 256;
function aiReviewTargetMatches(p, t, choice) {
    return t.schema_version === 1 && t.text_chat_enabled === true && aiReviewDigest(t.config_identity)
        && aiReviewDigest(t.target_sha256) && t.draft_revision === p.revision && t.outbound_sha256 === p.outbound_sha256
        && typeof t.canonical_endpoint === "string" && t.canonical_endpoint.startsWith("https://")
        && typeof t.requested_model === "string" && /^[A-Za-z0-9_.:/-]{1,512}$/.test(t.requested_model)
        && (choice === null || t.requested_model === choice)
        && typeof t.token_env === "string" && /^[A-Za-z_][A-Za-z0-9_]{0,127}$/.test(t.token_env);
}
function aiReviewSameTarget(a, b) {
    return a.target_sha256 === b.target_sha256 && a.config_identity === b.config_identity
        && a.requested_model === b.requested_model && a.canonical_endpoint === b.canonical_endpoint
        && a.token_env === b.token_env && a.draft_revision === b.draft_revision
        && a.outbound_sha256 === b.outbound_sha256;
}
// The local Rust selector returns these fixed preflight messages. Match only
// exact known errors and never display raw IPC/config/provider error strings.
function aiReviewTargetHint(error) {
    const message = typeof error === "string" ? error : error instanceof Error ? error.message : "";
    switch (message) {
        case "Prompt model configuration could not be loaded":
            return "Kayıtlı Hangar ayarı okunamadı veya doğrulanamadı. Ayarlar ekranında kaydet ve doğrula.";
        case "Text chat is disabled; enable [agent.ai] text_chat_enabled explicitly":
            return "Metin sohbeti kapalı. Kayıtlı [agent.ai] ayarında text_chat_enabled seçeneğini kontrol et.";
        case "Text chat model is not configured":
            return "Model bulunamadı. Model adını [[agent.ai.models]] kaydıyla birebir eşleştir veya geçerli varsayılan modeli tanımla.";
        case "Text chat model configuration is invalid or ambiguous":
            return "Model kaydı geçersiz veya birden fazla eşleşiyor. Tekil model adı ve token_env ortam değişkeni adını kontrol et (token değeri değil).";
        case "Text chat requires a configured HTTPS base URL without credentials, query or fragment":
            return "[agent.ai] base_url geçerli HTTPS temel adresi olmalı; kimlik bilgisi, sorgu veya parça içermemeli.";
        default:
            return "Kayıtlı AI ayarını ve taslağı kontrol et; ayrıntılı aşama bilgisi için Output ekranında AI kanalına bak.";
    }
}
async function renderPromptReview() {
    const mount = view;
    const invoke = aiReviewInvoke();
    const nativeSendAvailable = !!invoke && /Windows/i.test(navigator.userAgent);
    const title = h("h2", { textContent: "AI · Yazılı prompt çalışma alanı" });
    const intro = h("p", { class: "muted", textContent: "Yalnız elle girilen metni incele. Jira, dosyalar, terminal geçmişi veya seçili oturum okunmaz. Model sonucu bir öneridir, onay veya komut değildir." });
    const availability = h("p", { class: "muted small", textContent: invoke
            ? "Hazırlık, hedef önizleme ve karşılaştırma yerel çalışır. Windows masaüstünde yalnız bir yerel sistem onayıyla modele gönder; uzun metinlerde CLI yolunu kullan."
            : "Yerel önizleme için Hangar masaüstünü aç. Tarayıcıda bu işlemler ve ağ gönderimi kapalı." });
    const original = h("textarea", { rows: 8, spellcheck: false, autocomplete: "off", ariaLabel: "Orijinal prompt", placeholder: "İyileştirmek istediğin metni buraya gir." });
    const anchors = h("textarea", { rows: 3, spellcheck: false, autocomplete: "off", ariaLabel: "Korunacak ifadeler", placeholder: "Her satıra bir birebir korunacak ifade" });
    const model = h("input", { type: "text", spellcheck: false, autocomplete: "off", ariaLabel: "Model adı", placeholder: "Boş: yapılandırılmış varsayılan model" });
    const proposal = h("textarea", { rows: 8, spellcheck: false, autocomplete: "off", ariaLabel: "Önerilen prompt", placeholder: "Herhangi bir kaynaktan aldığın öneriyi elle yapıştır." });
    const status = h("p", { role: "status", class: "muted small" });
    const targetStatus = h("p", { role: "status", class: "muted small", hidden: true });
    const targetHelp = h("p", { id: "prompt-target-help", class: "muted small" });
    const draftOut = h("div", { class: "ai-review-result" });
    const targetOut = h("div", { class: "ai-review-result" });
    const compareOut = h("div", { class: "ai-review-result" });
    const exportOut = h("div", { class: "ai-review-result" });
    const prepare = h("button", { type: "button", textContent: "Yerel önizle" });
    const targetBtn = h("button", { type: "button", textContent: "Model hedefini önizle" });
    targetBtn.setAttribute("aria-describedby", "prompt-target-help");
    const compareBtn = h("button", { type: "button", textContent: "Yerel karşılaştır" });
    const exportBtn = h("button", { type: "button", textContent: "CLI istek JSON'unu hazırla" });
    const improveBtn = h("button", { type: "button", class: "primary", textContent: "Modelden iyileştirme iste" });
    const cancel = h("button", { type: "button", textContent: "Önizlemeyi iptal et" });
    const clear = h("button", { type: "button", textContent: "Temizle" });
    const reviewed = h("input", { type: "checkbox" });
    const reviewLabel = h("label", { class: "ai-review-consent" }, reviewed, "Tam gönderilecek metni ve bu model hedefini inceledim. Gönderim ayrı onay gerektirir.");
    let epoch = 0;
    let pending = false;
    let sending = false;
    let prepared = null;
    let target = null;
    let draft = null;
    function currentDraft() {
        return { original: original.value, protected: anchors.value.split(/\r?\n/).filter(line => line.length > 0) };
    }
    function choice() { return model.value === "" ? null : model.value; }
    function statusText(message, area = "draft") {
        status.textContent = area === "draft" ? message : "";
        targetStatus.textContent = area === "target" ? message : "";
        targetStatus.hidden = area !== "target";
    }
    function targetFailure(error) {
        resetTarget();
        statusText("Model hedefi doğrulanamadı; modele ağ isteği gönderilmedi. " + aiReviewTargetHint(error), "target");
    }
    function alive(ticket) { return ticket === epoch && status.isConnected && mount.contains(status); }
    function textLimit(text) {
        return aiReviewBytes(text, AI_REVIEW_TEXT_LIMIT) <= AI_REVIEW_TEXT_LIMIT
            && text.split(/\r?\n/).length - (text.endsWith("\n") ? 1 : 0) <= 512;
    }
    function anchorsLimit() {
        // Cheap whole-field bound precedes even splitting a huge pasted value.
        if (anchors.value.length > AI_REVIEW_ANCHOR_LIMIT * (AI_REVIEW_ANCHOR_BYTES + 2))
            return false;
        const lines = anchors.value.split(/\r?\n/).filter(line => line.length > 0);
        return lines.length <= AI_REVIEW_ANCHOR_LIMIT
            && lines.every(line => aiReviewBytes(line, AI_REVIEW_ANCHOR_BYTES) <= AI_REVIEW_ANCHOR_BYTES);
    }
    function controls() {
        const valid = textLimit(original.value) && anchorsLimit() && original.value.trim() !== "";
        const busy = pending || sending;
        prepare.disabled = !invoke || busy || !valid;
        targetBtn.disabled = !invoke || busy || !prepared || prepared.possible_credential || aiReviewBytes(model.value, 512) > 512;
        const help = !invoke ? "Hedef önizleme yalnız masaüstünde kullanılabilir."
            : !prepared ? "Önce Taslak bölümünde Yerel önizle işlemini tamamla."
                : prepared.possible_credential ? "Taslakta olası kimlik bilgisi var; metinden çıkar ve yeniden önizle."
                    : aiReviewBytes(model.value, 512) > 512 ? "Model adını 512 UTF-8 bayt veya altına indir."
                        : "";
        targetHelp.textContent = help;
        targetHelp.hidden = !help;
        compareBtn.disabled = !invoke || busy || !prepared || !textLimit(proposal.value) || !proposal.value.trim();
        reviewed.disabled = busy || !prepared || !target || prepared.possible_credential;
        exportBtn.disabled = reviewed.disabled || !reviewed.checked;
        // Backend repeats limits independently; UI gives a clear CLI fallback.
        const compact = original.value.length <= 768 && original.value.split(/\r?\n/).length <= 10;
        improveBtn.disabled = !nativeSendAvailable || exportBtn.disabled || !compact;
        for (const field of [original, anchors, model, proposal])
            field.disabled = sending;
        clear.disabled = sending;
        cancel.disabled = !pending || sending;
    }
    function resetExport() { reviewed.checked = false; exportOut.replaceChildren(); }
    function resetTarget() { target = null; targetOut.replaceChildren(); resetExport(); }
    function resetDraft() {
        prepared = null;
        draft = null;
        draftOut.replaceChildren();
        compareOut.replaceChildren();
        resetTarget();
    }
    function invalidate(message, area = "draft") { ++epoch; pending = false; statusText(message, area); controls(); }
    function textBlock(text) { return h("pre", { class: "ai-review-text", textContent: text }); }
    function detailText(label, value) {
        return h("p", { class: "small" }, h("strong", { textContent: label + " · " }), h("span", { textContent: value }));
    }
    function occurrenceList(rows) {
        const list = h("ul", { class: "ai-review-anchors" });
        for (const item of rows)
            list.append(h("li", {}, h("span", { class: "muted small", textContent: item.kind }), textBlock(item.exact)));
        return h("details", {}, h("summary", { textContent: `Korunan gözlemler (${rows.length})` }), list);
    }
    function drawPrepared(p) {
        draftOut.replaceChildren(h("h3", { textContent: "Tam gönderim önizlemesi (yerel)" }), detailText("Taslak revizyonu", p.revision), detailText("Gönderim SHA256", p.outbound_sha256), p.possible_credential
            ? h("p", { class: "warn", textContent: "Olası kimlik bilgisi tespit edildi. Model hedefi ve gönderim kapalı. Metinden çıkar." })
            : h("p", { class: "muted small", textContent: "Bu tam içerik yalnız açık gönderim onayıyla gönderilir. Bilinmeyen hassas içerikleri de kendin kontrol et." }), textBlock(p.outbound_text), occurrenceList(p.protected_occurrences), h("p", { class: "muted small", textContent: "Korunan sözdizimi anlam eşitliğini kanıtlamaz. Düz servis adlarını ayrıca belirt." }));
    }
    function drawTarget(t) {
        targetOut.replaceChildren(h("h3", { textContent: "Yerel model hedefi · ağa gidilmedi" }), detailText("Model", t.requested_model), detailText("HTTPS hedefi", t.canonical_endpoint), detailText("Ortam değişkeni adı (değer değil)", t.token_env), detailText("Yapılandırma yolu kimliği", t.config_identity), detailText("Hedef SHA256", t.target_sha256), h("p", { class: "muted small", textContent: "Model, hedef, yapılandırma yolu veya taslak değişirse eski gönderim reddedilir. Gerçek bağlantı bu önizlemede doğrulanmaz." }));
    }
    function drawComparison(c) {
        const blocked = c.decision === "blocked";
        compareOut.replaceChildren(h("h3", { textContent: blocked ? "Bloke · korunan içerik değişti" : "İnsan incelemesi gerekli" }), h("p", { class: blocked ? "warn" : "muted small", textContent: blocked
                ? "Bu öneriyi kabul etme: korunan içerik veya güvenlik gözlemi değişti."
                : c.unchanged ? "Metin aynı. Yine de bu otomatik onay değildir." : "Tanınan korunan içerikler eşleşiyor; anlam ve niyeti ayrıca kontrol et." }), ...c.blocked_reasons.map(reason => h("p", { class: "small", textContent: reason })), h("div", { class: "ai-review-pair" }, h("section", {}, h("strong", { textContent: "Orijinal" }), textBlock(c.original)), h("section", {}, h("strong", { textContent: "Öneri · henüz onaylanmadı" }), textBlock(c.proposal))), detailText("Korunan sıra", c.protected_sequence_changed === null ? "Bilinmiyor" : c.protected_sequence_changed ? "Değişti" : "Aynı"), ...c.count_changes.map(change => h("p", { class: "small" }, textBlock(change.anchor.exact), h("span", { textContent: `Orijinal ${change.original_count} → öneri ${change.proposal_count}` }))), h("p", { class: "muted small", textContent: "Bu model önerisi otomatik gönderilmez, kopyalanmaz veya terminale uygulanmaz." }));
    }
    async function local(action, value, selected = null) {
        if (!invoke)
            throw new Error("Yerel masaüstü gerekli");
        const input = JSON.stringify(value);
        if (aiReviewBytes(input, AI_REVIEW_JSON_LIMIT) > AI_REVIEW_JSON_LIMIT)
            throw new Error("Girdi sınırı aşıldı");
        return await invoke("prompt_review_native", { action, input, model: selected });
    }
    async function run(work, area = "draft") {
        if (sending)
            return;
        const ticket = ++epoch;
        pending = true;
        statusText("Yerel inceleme sürüyor…", area);
        controls();
        try {
            await work(ticket);
        }
        catch (error) {
            if (alive(ticket)) {
                if (area === "target")
                    targetFailure(error);
                else
                    statusText("Yerel inceleme yapılamadı. Metin sınırlarını, birebir korunan ifadeleri ve kayıtlı AI ayarını kontrol et.");
            }
        }
        finally {
            if (alive(ticket)) {
                pending = false;
                controls();
            }
        }
    }
    original.addEventListener("input", () => { resetDraft(); invalidate(textLimit(original.value) ? "Taslak değişti. Yeniden önizle." : "Orijinal prompt sınırı aşıldı (16 KiB / 512 satır). Metin kesilmedi."); });
    anchors.addEventListener("input", () => { resetDraft(); invalidate(anchorsLimit() ? "Korunan ifadeler değişti. Yeniden önizle." : "Korunan ifadeler sınırı aşıldı (32 satır, her biri 256 UTF-8 bayt). Metin kesilmedi."); });
    model.addEventListener("input", () => { resetTarget(); invalidate(aiReviewBytes(model.value, 512) <= 512 ? "Model değişti. Hedefi yeniden önizle." : "Model adı 512 UTF-8 bayt sınırını aştı. Metin kesilmedi.", "target"); });
    proposal.addEventListener("input", () => { compareOut.replaceChildren(); invalidate(textLimit(proposal.value) ? "Öneri değişti. Yeniden karşılaştır." : "Öneri sınırı aşıldı (16 KiB / 512 satır). Metin kesilmedi."); });
    reviewed.addEventListener("change", () => { exportOut.replaceChildren(); controls(); });
    cancel.addEventListener("click", () => { resetDraft(); invalidate("Önizleme iptal edildi. Geç sonuçlar gösterilmeyecek."); });
    clear.addEventListener("click", () => {
        original.value = anchors.value = model.value = proposal.value = "";
        resetDraft();
        invalidate("Metinler temizlendi.");
    });
    prepare.addEventListener("click", () => void run(async (ticket) => {
        resetDraft();
        const snapshot = currentDraft();
        const p = await local("prepare", snapshot);
        if (!alive(ticket))
            return;
        if (p.schema_version !== 1 || p.human_review_required !== true || !aiReviewDigest(p.revision)
            || !aiReviewDigest(p.outbound_sha256) || p.original !== snapshot.original
            || JSON.stringify(p.explicit_protected) !== JSON.stringify(snapshot.protected)
            || typeof p.outbound_text !== "string" || aiReviewBytes(p.outbound_text, 64 * 1024) > 64 * 1024
            || typeof p.possible_credential !== "boolean" || !Array.isArray(p.protected_occurrences))
            throw new Error("Invalid local preview");
        draft = snapshot;
        prepared = p;
        drawPrepared(p);
        statusText("Yerel önizleme hazır.");
    }));
    targetBtn.addEventListener("click", () => void run(async (ticket) => {
        const p = prepared, d = draft, selected = choice();
        resetTarget();
        if (!p || !d || p.possible_credential)
            return;
        const t = await local("target", d, selected);
        if (!alive(ticket))
            return;
        if (!aiReviewTargetMatches(p, t, selected))
            throw new Error("Invalid target preview");
        target = t;
        drawTarget(t);
        statusText("Model hedefi hazır. Her iki önizlemeyi incele.", "target");
    }, "target"));
    compareBtn.addEventListener("click", () => void run(async (ticket) => {
        const p = prepared, d = draft, value = proposal.value;
        compareOut.replaceChildren();
        if (!p || !d)
            return;
        const c = await local("compare", { draft: d, expected_revision: p.revision, proposal: value });
        if (!alive(ticket))
            return;
        if (c.schema_version !== 1 || c.human_review_required !== true || c.revision !== p.revision || c.original !== d.original
            || c.proposal !== value || !["blocked", "review_required"].includes(c.decision)
            || !Array.isArray(c.blocked_reasons) || !Array.isArray(c.count_changes))
            throw new Error("Invalid comparison");
        drawComparison(c);
        statusText(c.decision === "blocked" ? "Öneri bloke." : "Karşılaştırma hazır. İnsan incelemesi gerekli.");
    }));
    improveBtn.addEventListener("click", () => {
        const p = prepared, d = draft, t = target, selected = choice();
        if (sending || improveBtn.disabled || !p || !d || !t || !reviewed.checked || p.possible_credential)
            return;
        sending = true;
        const ticket = ++epoch;
        pending = true;
        resetExport();
        compareOut.replaceChildren();
        statusText("Gönderim için hedef yeniden doğrulanıyor…", "target");
        controls();
        void (async () => {
            let sendInvoked = false;
            try {
                const fresh = await local("target", d, selected);
                if (!alive(ticket))
                    return;
                if (!aiReviewTargetMatches(p, fresh, selected) || !aiReviewSameTarget(t, fresh)) {
                    resetTarget();
                    statusText("Model hedefi değişti. Hedefi yeniden önizle ve incele.", "target");
                    return;
                }
                // Native independently derives all digests and the full original,
                // displays the human OS confirmation, and rechecks config afterwards.
                const input = JSON.stringify({ draft: d, expected_revision: p.revision, expected_outbound_sha256: p.outbound_sha256, expected_target_sha256: t.target_sha256 });
                if (!invoke || aiReviewBytes(input, AI_REVIEW_JSON_LIMIT) > AI_REVIEW_JSON_LIMIT)
                    throw new Error("Invalid native input");
                statusText("Sistem onayını bekliyor; onaylanırsa tek model isteği gönderilir.", "target");
                // Only after invoking this boundary might an approved network send
                // have occurred. Earlier target-recheck failures are strictly local.
                sendInvoked = true;
                const result = await invoke("prompt_improve_native", { input, model: selected });
                if (!alive(ticket))
                    return;
                const c = result.comparison;
                if (result.requested_model !== t.requested_model || !c || c.schema_version !== 1 || c.human_review_required !== true
                    || c.revision !== p.revision || c.original !== d.original || typeof c.proposal !== "string" || !textLimit(c.proposal)
                    || !["blocked", "review_required"].includes(c.decision) || !Array.isArray(c.blocked_reasons) || !Array.isArray(c.count_changes))
                    throw new Error("Invalid native proposal");
                proposal.value = c.proposal;
                drawComparison(c);
                statusText(c.decision === "blocked" ? "Model önerisi bloke; kullanma." : "Model önerisi hazır. İnsan incelemesi gerekli.", "target");
            }
            catch (error) {
                if (alive(ticket)) {
                    if (sendInvoked)
                        statusText("Model isteği reddedildi, tamamlanamadı veya yanıt doğrulanamadı. Onay verildiyse veri ulaşmış olabilir. Otomatik yeniden deneme yok. Aşama ve hata sınıfı için Output ekranında AI kanalına bak.", "target");
                    else
                        targetFailure(error);
                }
            }
            finally {
                if (status.isConnected && mount.contains(status)) {
                    sending = false;
                    pending = false;
                    controls();
                }
            }
        })();
    });
    exportBtn.addEventListener("click", () => void run(async (ticket) => {
        const p = prepared, d = draft, t = target, selected = choice();
        exportOut.replaceChildren();
        if (!p || !d || !t || !reviewed.checked || p.possible_credential)
            return;
        // Read the current configured destination again. The eventual CLI also
        // reconstructs all three digests from its own immutable config snapshot.
        const fresh = await local("target", d, selected);
        if (!alive(ticket))
            return;
        if (!aiReviewTargetMatches(p, fresh, selected) || !aiReviewSameTarget(t, fresh)) {
            resetTarget();
            statusText("Model hedefi değişti. Hedefi yeniden önizle ve incele.", "target");
            return;
        }
        const body = JSON.stringify({ draft: d, expected_revision: p.revision, expected_outbound_sha256: p.outbound_sha256, expected_target_sha256: t.target_sha256 }, null, 2);
        const json = h("textarea", { rows: 7, readOnly: true, spellcheck: false, autocomplete: "off", value: body, ariaLabel: "CLI istek JSON" });
        const copy = h("button", { type: "button", textContent: "JSON'u kopyala" });
        copy.addEventListener("click", async () => {
            const copiedAt = epoch;
            try {
                if (!navigator.clipboard)
                    throw new Error("Clipboard unavailable");
                await navigator.clipboard.writeText(json.value);
                if (alive(copiedAt))
                    statusText("JSON kopyalandı. Yalnız kendin dosyaya kaydet ve komutu çalıştır.", "target");
            }
            catch {
                if (alive(copiedAt)) {
                    json.focus();
                    json.select();
                    statusText("JSON seçildi. Ctrl+C ile kopyala.", "target");
                }
            }
        });
        exportOut.append(h("h3", { textContent: "Elle CLI adımı · gönderilmedi" }), h("p", { class: "muted small", textContent: "JSON'u UTF-8 improve.json olarak kaydet. Ayarlar ekranındaki aynı Hangar ayar dosyasının tam yolunu kullan. Bu dosya hassas olabilir; saklama/silme sana ait. Açık --send olmadan gönderim yok." }), json, copy, textBlock(`ted agent prompt improve --config "<aynı Hangar ayar dosyası>" --model=${t.requested_model} --send < improve.json`), h("p", { class: "small", textContent: "PowerShell'de UTF-8 dosya yönlendirmesi için cmd /d /c kullan veya cmd terminalinde çalıştır. Çıktıdaki comparison.proposal metnini elle yukarıya yapıştırıp karşılaştır. Hedef değişirse komut reddedilir; yeniden önizle." }));
        statusText("CLI JSON hazır. Hiçbir veri modele gönderilmedi.", "target");
    }, "target"));
    mount.replaceChildren(title, intro, availability, h("section", { class: "card ai-review-card" }, h("h3", { textContent: "1 · Taslak" }), h("label", {}, h("strong", { textContent: "Orijinal prompt" }), original), h("label", {}, h("span", { textContent: "Korunacak ifadeler (isteğe bağlı; en çok 32 satır, 256 UTF-8 bayt/satır)" }), anchors), h("div", { class: "bar" }, prepare, cancel, clear), status, draftOut), h("section", { class: "card ai-review-card" }, h("h3", { textContent: "2 · İsteğe bağlı model hedefi" }), h("label", {}, h("span", { textContent: "Yapılandırılmış model adı (birebir)" }), model), targetBtn, targetHelp, targetStatus, targetOut, reviewLabel, h("div", { class: "bar" }, improveBtn, exportBtn), h("p", { class: "muted small", textContent: "Windows masaüstünde kısa metinler (en çok 768 karakter / 10 satır) için sistem onayı; daha uzun metinlerde açık CLI adımı. Bir istek, otomatik tekrar yok." }), exportOut), h("section", { class: "card ai-review-card" }, h("h3", { textContent: "3 · Öneriyi karşılaştır (model gerekmez)" }), h("label", {}, h("span", { textContent: "Önerilen prompt (16 KiB / 512 satır)" }), proposal), compareBtn, compareOut), h("details", { class: "card" }, h("summary", { textContent: "Serbest metin sohbeti · mevcut CLI" }), h("p", { textContent: "Yalnız kayıtlı HTTPS kurumsal model; varsayılan kapalı. Serbest sohbet için metnini kendin gözden geçirip UTF-8 dosyaya kaydet; aynı ayarı ve model adını seç." }), textBlock('ted agent chat --config "<Hangar ayar dosyası>" --model <model> --send < reviewed-prompt.txt'), h("p", { class: "muted small", textContent: "Yanıt yalnız metin. Araç, terminal, Jira veya başka işlem otomatik çalışmaz." })));
    controls();
}
function pistContextCard(key, state, clean) {
    const digest = state.package_binding_digest;
    const output = h("div", { class: "pist-context-result", ariaLive: "polite" });
    const msg = h("p", { class: "small muted", role: "status", textContent: "Henüz kontrol edilmedi." });
    const refresh = h("button", { type: "button", textContent: "Pist çalışan kaynaklarını karşılaştır", disabled: !digest });
    let epoch = 0, timer;
    const invalidate = () => {
        epoch++;
        if (timer !== undefined)
            window.clearTimeout(timer);
        timer = undefined;
        output.replaceChildren();
        msg.textContent = "İş bağlamı değişti / gözlem eskidi. Yeniden kontrol edin.";
        refresh.disabled = !digest;
    };
    const reasons = {
        exact_local_launch_observation: "Yerel başlangıç kimliği ve mevcut worktree eşleşti.",
        worktree_branch_mismatch: "Yerel worktree farklı branch'te.",
        running_record_missing: "Bu servise ait çalışan kayıt bulunamadı.",
        not_running: "Pist çalışıyor durumu bildirmedi.",
        running_scope_mismatch: "Çalışan profil veya kaynak türü farklı.",
        launch_identity_missing: "Başlangıç kaynak kimliği eksik (eski Pist olabilir).",
        launch_source_unknown: "Başlangıç kaynak türü doğrulanamadı.",
        launch_identity_stale: "Başlangıç gözlemi eski veya tarih geçersiz; yeniden doğrulanmalı.",
        running_branch_mismatch: "Çalışan branch, beklenen branch değil.",
        running_commit_mismatch: "Başlangıç commit'i mevcut worktree HEAD ile farklı.",
        dirty_or_unverified_source: "Yerel veya başlangıç kaynağında değişiklik var / bilinmiyor.",
        launch_binding_missing: "Başlangıç worktree/klon kimliği eksik.",
        running_checkout_mismatch: "Başlangıç worktree/klon kimliği farklı.",
        worktree_missing: "Beklenen yerel parent worktree bulunamadı.",
        worktree_unverified: "Beklenen yerel worktree/klon bağı doğrulanamadı veya yok.",
        package_binding_unverified: "Paket bağı eksik, belirsiz veya yeniden inceleme gerekiyor.",
        running_record_changed: "Pist kaydı gözlem sırasında değişti.",
        pist_config_unavailable: "Pist ayarı okunamadı.",
        pist_status_unavailable: "Açık Pist penceresinin kontrol kaydı bulunamadı.",
        snapshot_unavailable: "Pist durumu alınamadı veya gözlem sırasında değişti."
    };
    const field = (s) => typeof s === "string" && s.length <= 512 ? s : "—";
    const short = (s) => typeof s === "string" && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(s) ? s.slice(0, 12) : "—";
    refresh.addEventListener("click", async () => {
        invalidate();
        if (!digest || !clean()) {
            msg.textContent = "Önce açık paket/analiz düzenlemelerini tamamlayın.";
            return;
        }
        const ticket = epoch;
        refresh.disabled = true;
        msg.textContent = "Yerel, salt okunur gözlem alınıyor…";
        try {
            const data = await workspaceRequest({ action: "pist_context", key, expected_binding: digest });
            if (ticket !== epoch || !output.isConnected)
                return;
            if (!clean()) {
                invalidate();
                return;
            }
            if (data.schema !== 1 || data.key !== key || data.package_binding_digest !== digest || data.authority !== "observation_only" || data.deploy_proven !== false || data.write_authorized !== false || !Number.isSafeInteger(data.checked_unix_ms) || !Array.isArray(data.rows) || data.rows.length > 16 || data.rows.length !== state.work.packages.length)
                throw new Error("Geçersiz gözlem");
            for (let i = 0; i < data.rows.length; i++) {
                const r = data.rows[i], p = state.work.packages[i];
                if (!r || !["matched", "mismatch", "unknown"].includes(r.status) || !Object.prototype.hasOwnProperty.call(reasons, r.reason) || (r.package !== null && r.package !== p.id) || (r.service !== null && r.service !== p.repo) || (r.expected_branch !== null && r.expected_branch !== p.branch))
                    throw new Error("Geçersiz paket gözlemi");
                if (r.status === "matched" && (r.reason !== "exact_local_launch_observation" || r.expected_branch !== p.branch || r.worktree_branch !== p.branch || r.running_branch !== p.branch || r.running_source !== "feature" || short(r.worktree_commit) === "—" || r.worktree_commit !== r.running_commit))
                    throw new Error("Geçersiz eşleşme");
            }
            const age = Date.now() - data.checked_unix_ms;
            if (age < 0 || age >= 30000) {
                invalidate();
                return;
            }
            msg.textContent = "Kontrol: " + new Date(data.checked_unix_ms).toLocaleTimeString() + " · 30 saniye içinde güncelliğini yitirir.";
            output.replaceChildren(h("table", { class: "issue-package-table" }, h("thead", {}, h("tr", {}, ...["İş / servis", "Beklenen branch / yerel HEAD", "Pist başlangıç kimliği", "Gözlem"].map(textContent => h("th", { textContent })))), h("tbody", {}, ...data.rows.map(r => h("tr", {}, h("td", {}, h("strong", { textContent: field(r.service) }), h("div", { class: "muted small", textContent: key + " · " + field(r.subtask) })), h("td", {}, h("div", { textContent: field(r.expected_branch) }), h("div", { class: "muted small", textContent: field(r.worktree_branch) + " · " + short(r.worktree_commit) })), h("td", {}, h("div", { textContent: field(r.running_branch) }), h("div", { class: "muted small", textContent: field(r.running_source) + " · " + short(r.running_commit) })), h("td", {}, pill(r.status === "matched" ? "Yerel gözlem eşleşti" : r.status === "mismatch" ? "Farklı" : "Bilinmiyor", r.status === "mismatch" ? "blocked" : ""), h("div", { class: "small muted", textContent: reasons[r.reason] })))))));
            timer = window.setTimeout(() => { if (ticket === epoch && output.isConnected)
                invalidate(); }, 30000 - age);
        }
        catch {
            if (ticket === epoch && output.isConnected) {
                output.replaceChildren();
                msg.textContent = "Gözlem alınamadı. İşi yenileyip yeniden deneyin.";
            }
        }
        finally {
            if (ticket === epoch)
                refresh.disabled = false;
        }
    });
    return { element: h("details", { class: "card pist-context", ariaLabel: "Pist çalışan kaynak karşılaştırması" }, h("summary", { textContent: "Pist · çalışan kaynak karşılaştırması" }), h("p", { class: "small muted", textContent: "Yalnız yerel iş bağı ve başlangıçtaki Git gözlemini karşılaştırır. Build, canlı deploy, test veya başlatma onayı değildir. Otomatik işlem yok; Pist --expect kontrolü korunur." }), refresh, msg, output), invalidate };
}
let voiceUiDetectorPromise = null;
function voiceUiDetectorReady() {
    if (typeof VoiceSilenceDetector !== "undefined")
        return Promise.resolve();
    if (voiceUiDetectorPromise)
        return voiceUiDetectorPromise;
    voiceUiDetectorPromise = new Promise((resolve, reject) => {
        const script = document.createElement("script");
        script.src = "/voice-capture.js";
        script.onload = () => typeof VoiceSilenceDetector !== "undefined" ? resolve() : reject(new Error("Local detector missing"));
        script.onerror = () => { script.remove(); reject(new Error("Local detector unavailable")); };
        document.head.append(script);
    }).catch(error => { voiceUiDetectorPromise = null; throw error; });
    return voiceUiDetectorPromise;
}
const VOICE_UI_SETUP_MS = 30000, VOICE_UI_NO_SPEECH_MS = 10000, VOICE_UI_MAX_CAPTURE_MS = 30000;
function voiceUiInvoke() {
    return window.__TAURI__?.core?.invoke;
}
function voiceUiValid(text) {
    return text.trim().length > 0 && text.length <= 768 && text.split(/\r?\n/).length <= 10 && new TextEncoder().encode(text).length <= 3072
        && !/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text);
}
function voiceUiTarget(value) {
    if (!aiUiObject(value) || !aiUiKeys(value, ["schema_version", "requested_model", "canonical_endpoint", "target_sha256", "outbound_text"])
        || value.schema_version !== 1 || typeof value.requested_model !== "string" || !(/^[A-Za-z0-9_.:/-]{1,512}$/).test(value.requested_model)
        || typeof value.canonical_endpoint !== "string" || !value.canonical_endpoint.startsWith("https://")
        || value.canonical_endpoint.length > 2200 || typeof value.target_sha256 !== "string" || !/^[0-9a-f]{64}$/.test(value.target_sha256)
        || typeof value.outbound_text !== "string" || value.outbound_text.length > 8192)
        throw new Error("Invalid voice UI target");
    return value;
}
function voiceUiProposal(value, target, transcript) {
    if (!aiUiObject(value) || !aiUiKeys(value, ["schema_version", "requested_model", "target_sha256", "proposal"])
        || value.schema_version !== 1 || value.requested_model !== target.requested_model || value.target_sha256 !== target.target_sha256)
        throw new Error("Invalid voice UI interpretation");
    if (value.proposal === null)
        return null;
    if (typeof value.proposal !== "string" || !aiUiBounded(value.proposal))
        throw new Error("Invalid voice UI proposal");
    // Defensive UI check; raw response is still sent unchanged to the exact
    // Rust validator before any individual reviewed local presentation.
    const p = JSON.parse(value.proposal);
    if (!aiUiObject(p) || !aiUiKeys(p, ["schema_version", "actions"]) || p.schema_version !== 1 || !Array.isArray(p.actions)
        || p.actions.length !== 1 || !aiUiObject(p.actions[0]) || !aiUiStepKeys(p.actions[0], ["action"]) || !aiUiIsAction(p.actions[0].action))
        throw new Error("Invalid voice UI action");
    if (p.actions[0].action === "search_agent_issue") {
        const explicit = [...new Set(transcript.split(/[^\p{L}\p{N}_-]+/u).filter(aiUiValidIssue))];
        if (explicit.length !== 1 || explicit[0] !== p.actions[0].issue)
            throw new Error("Invalid exact transcript key");
    }
    return value.proposal;
}
function createVoiceUiInput(mount, onInvalidate, onProposal) {
    const invoke = voiceUiInvoke();
    const transcript = h("textarea", { rows: 3, spellcheck: false, autocomplete: "off", ariaLabel: "Sesli arayüz metni", placeholder: "Örnek: Output panelini aç." });
    const listen = h("button", { type: "button", textContent: "Konuş", class: "primary" });
    const stop = h("button", { type: "button", textContent: "Dinlemeyi bitir" });
    const cancel = h("button", { type: "button", textContent: "Sesli komutu iptal et" });
    const preview = h("button", { type: "button", textContent: "AI hedefini önizle" });
    const interpret = h("button", { type: "button", textContent: "Modelden eylem önerisi iste" });
    const status = h("p", { role: "status", class: "muted small" });
    const details = h("div", { class: "ai-ui-voice-target" });
    let generation = 0, take = null, target = null, reviewedText = "", pending = false, sending = false, disposed = false;
    const alive = () => !disposed && mount.isConnected && mount.contains(status);
    const valid = (id) => alive() && id === generation;
    const say = (m) => { if (alive())
        status.textContent = m; };
    const controls = () => {
        listen.disabled = !invoke || pending || take !== null;
        stop.disabled = !take || take.ending || !take.captureActive;
        cancel.disabled = sending || (!take && !pending && !target && !transcript.value);
        preview.disabled = !invoke || pending || take !== null || !voiceUiValid(transcript.value);
        interpret.disabled = !invoke || pending || take !== null || !target || transcript.value !== reviewedText;
        transcript.disabled = take !== null || sending;
    };
    function invalidate() {
        target = null;
        reviewedText = "";
        details.replaceChildren();
        onInvalidate();
    }
    function clearTimer(cur) {
        if (cur.timer !== null)
            window.clearTimeout(cur.timer);
        cur.timer = null;
    }
    function focused() { return document.visibilityState === "visible" && document.hasFocus(); }
    async function release(cur) {
        cur.ending = true;
        cur.captureActive = false;
        clearTimer(cur);
        try {
            if (cur.node)
                cur.node.port.onmessage = null;
        }
        catch { /* closing */ }
        try {
            cur.node?.disconnect();
        }
        catch { /* closing */ }
        try {
            cur.stream?.getTracks().forEach(track => track.stop());
        }
        catch { /* closing */ }
        if (cur.ctx && cur.ctx.state !== "closed")
            try {
                await cur.ctx.close();
            }
            catch { /* closing */ }
    }
    async function cancelTake(cur) {
        // Stop accepting PCM immediately and cancel the exact native epoch even
        // when the AudioContext close promise settles slowly. A late begin after
        // cancellation may still return its epoch; then this runs once more.
        const released = release(cur);
        if (cur.epoch !== null && !cur.nativeCancelled) {
            cur.nativeCancelled = true;
            try {
                await invoke?.("voice_ui_cancel", { epoch: cur.epoch });
            }
            catch { /* stale/cancelled */ }
        }
        await released;
    }
    function abort(message) {
        ++generation;
        pending = false;
        const cur = take;
        take = null;
        if (cur)
            void cancelTake(cur);
        invalidate();
        say(message);
        controls();
    }
    const observer = new MutationObserver(() => {
        if (!mount.isConnected || !mount.contains(status)) {
            dispose();
        }
    });
    function lostFocus() {
        if (take && !take.permissionPending)
            abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
        // A first-use native permission dialog may temporarily blur the page.
        // Nothing is captured until the promise settles and focus is checked again.
    }
    function hidden() {
        if (take && document.visibilityState !== "visible")
            abort("Hangar penceresi gizlendi; ses kaydı iptal edildi.");
    }
    function dispose() {
        if (disposed)
            return;
        disposed = true;
        ++generation;
        observer.disconnect();
        window.removeEventListener("pagehide", dispose);
        window.removeEventListener("blur", lostFocus);
        document.removeEventListener("visibilitychange", hidden);
        const cur = take;
        take = null;
        if (cur)
            void cancelTake(cur);
    }
    window.addEventListener("pagehide", dispose, { once: true });
    window.addEventListener("blur", lostFocus);
    document.addEventListener("visibilitychange", hidden);
    observer.observe(root, { childList: true, subtree: true });
    async function finish(cur) {
        if (take !== cur || cur.ending || !cur.captureActive || cur.epoch === null || !invoke)
            return;
        if (!focused()) {
            abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
            return;
        }
        await release(cur);
        if (!valid(cur.id) || take !== cur)
            return;
        controls();
        say("Yerel ses modeli metni hazırlıyor…");
        try {
            await cur.chain;
            if (!valid(cur.id) || take !== cur)
                return;
            if (!focused()) {
                abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
                return;
            }
            const result = await invoke("voice_ui_stop", { epoch: cur.epoch });
            if (!valid(cur.id) || take !== cur)
                return;
            if (!focused()) {
                abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
                return;
            }
            if (typeof result !== "string" || result.length > 8192)
                throw new Error("Invalid transcript");
            transcript.value = result;
            say(result.trim() ? "Metin hazır. Düzenle, AI hedefini önizle ve modelden öneri iste." : "Konuşma tanınamadı; tekrar dene.");
        }
        catch {
            if (valid(cur.id)) {
                say("Yerel ses tanıma tamamlanamadı. Mikrofonu veya modeli kontrol et.");
            }
            await cancelTake(cur);
        }
        finally {
            if (take === cur) {
                take = null;
                controls();
            }
        }
    }
    async function start() {
        if (!invoke || take || pending || !alive())
            return;
        if (!focused()) {
            say("Hangar penceresini etkinleştirip yeniden dene.");
            return;
        }
        invalidate();
        const cur = { id: ++generation, epoch: null, stream: null, ctx: null, node: null, chain: Promise.resolve(), ending: false, timer: null, speech: false,
            permissionPending: false, captureActive: false, captureStarted: 0, nativeCancelled: false };
        take = cur;
        controls();
        say("Yerel ses modeli kontrol ediliyor…");
        // Setup/permission has its own bounded deadline. No speech timeout is
        // charged until the authorized, focused audio stream actually starts.
        cur.timer = window.setTimeout(() => {
            if (take === cur && !cur.captureActive)
                abort("Mikrofon kurulumu zamanında tamamlanmadı; yeniden dene.");
        }, VOICE_UI_SETUP_MS);
        try {
            const st = await invoke("voice_ui_status", {});
            if (!valid(cur.id) || take !== cur)
                return;
            if (!aiUiObject(st) || st.available !== true || st.installed !== true) {
                abort("Yerel ses modeli hazır değil. Terminal ses ayarından kur; metni elle de girebilirsin.");
                return;
            }
            await voiceUiDetectorReady();
            if (!valid(cur.id) || take !== cur)
                return;
            const epoch = await invoke("voice_ui_begin", {});
            if (typeof epoch !== "number" || !Number.isSafeInteger(epoch) || epoch <= 0)
                throw new Error("Invalid recording epoch");
            cur.epoch = epoch;
            if (!valid(cur.id) || take !== cur) {
                await cancelTake(cur);
                return;
            }
            if (!navigator.mediaDevices?.getUserMedia)
                throw new Error("Microphone unavailable");
            if (!focused()) {
                abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
                return;
            }
            say("Mikrofon izni bekleniyor…");
            cur.permissionPending = true;
            let stream;
            try {
                stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: false, noiseSuppression: true, autoGainControl: true } });
            }
            finally {
                cur.permissionPending = false;
            }
            cur.stream = stream;
            if (!valid(cur.id) || take !== cur) {
                await cancelTake(cur);
                return;
            }
            if (!focused()) {
                abort("Mikrofon izni tamamlandı ancak Hangar penceresi aktif değil; yeniden dene.");
                return;
            }
            cur.ctx = new AudioContext({ sampleRate: 16000 });
            if (cur.ctx.sampleRate !== 16000)
                throw new Error("Unsupported sample rate");
            await cur.ctx.audioWorklet.addModule("/voice-worklet.js");
            if (!valid(cur.id) || take !== cur) {
                await cancelTake(cur);
                return;
            }
            cur.node = new AudioWorkletNode(cur.ctx, "voice-capture");
            const detector = new VoiceSilenceDetector(2000);
            let queued = 0;
            cur.node.port.onmessage = event => {
                if (cur.ending || !cur.captureActive || !valid(cur.id) || take !== cur)
                    return;
                if (!focused()) {
                    abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
                    return;
                }
                const elapsed = performance.now() - cur.captureStarted;
                if (elapsed >= VOICE_UI_MAX_CAPTURE_MS || (!cur.speech && elapsed >= VOICE_UI_NO_SPEECH_MS)) {
                    if (cur.speech)
                        void finish(cur);
                    else
                        abort("Konuşma duyulmadı; yeniden dene.");
                    return;
                }
                const f = event.data;
                if (!(f instanceof Float32Array) || f.length !== 4000) {
                    abort("Ses verisi geçersiz.");
                    return;
                }
                const d = detector.push(f, 16000);
                if (d.speech && !cur.speech) {
                    cur.speech = true;
                    clearTimer(cur);
                    cur.timer = window.setTimeout(() => { if (take === cur && !cur.ending)
                        void finish(cur); }, Math.max(0, VOICE_UI_MAX_CAPTURE_MS - (performance.now() - cur.captureStarted)));
                }
                if (d.noSpeech) {
                    abort("Konuşma duyulmadı; yeniden dene.");
                    return;
                }
                if (queued >= 8) {
                    abort("Ses işleme yetişemedi; yeniden dene.");
                    return;
                }
                const pcm = new Int16Array(f.length);
                for (let i = 0; i < f.length; i++)
                    pcm[i] = Math.max(-1, Math.min(1, f[i])) * 32767;
                ++queued;
                cur.chain = cur.chain.then(async () => {
                    if (!valid(cur.id) || take !== cur)
                        return;
                    if (!focused()) {
                        abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
                        return;
                    }
                    const result = await invoke("voice_ui_push", new Uint8Array(pcm.buffer), { headers: { "x-voice-epoch": String(cur.epoch) } });
                    if (!aiUiObject(result) || typeof result.full !== "boolean")
                        throw new Error("Invalid voice level");
                    if (result.full && !cur.ending)
                        void finish(cur);
                }).catch(() => { if (valid(cur.id) && take === cur)
                    abort("Yerel ses verisi işlenemedi."); }).finally(() => { --queued; });
                say(d.speech ? "Dinleniyor… sessizlikte biter." : "Konuşmaya başla…");
                if (d.stop)
                    void finish(cur);
            };
            await cur.ctx.resume();
            if (!valid(cur.id) || take !== cur) {
                await cancelTake(cur);
                return;
            }
            if (!focused()) {
                abort("Hangar penceresi aktif değil; ses kaydı iptal edildi.");
                return;
            }
            // The active capture starts here, not during the permission prompt.
            clearTimer(cur);
            cur.captureStarted = performance.now();
            cur.captureActive = true;
            cur.timer = window.setTimeout(() => {
                if (take === cur && !cur.ending && !cur.speech)
                    abort("Konuşma duyulmadı; yeniden dene.");
            }, VOICE_UI_NO_SPEECH_MS);
            cur.ctx.createMediaStreamSource(stream).connect(cur.node);
            say("Dinleniyor…");
            controls();
        }
        catch {
            if (valid(cur.id) && take === cur)
                abort("Mikrofon veya yerel ses modeli açılamadı; metni elle de girebilirsin.");
            else
                await cancelTake(cur);
        }
    }
    transcript.addEventListener("input", () => { ++generation; pending = false; invalidate(); say("Metin değişti. AI hedefini yeniden önizle."); controls(); });
    listen.addEventListener("click", () => void start());
    stop.addEventListener("click", () => { if (take)
        void finish(take); });
    cancel.addEventListener("click", () => abort("Sesli komut iptal edildi; eylem uygulanmadı."));
    preview.addEventListener("click", () => {
        if (!invoke || pending || take || !voiceUiValid(transcript.value))
            return;
        invalidate();
        const id = ++generation, text = transcript.value;
        pending = true;
        controls();
        say("AI hedefi yerel doğrulanıyor…");
        void (async () => {
            try {
                const result = voiceUiTarget(await invoke("voice_ui_target_native", { transcript: text, model: null }));
                if (!valid(id) || text !== transcript.value)
                    return;
                target = result;
                reviewedText = text;
                details.replaceChildren(h("p", { textContent: "Model: " + result.requested_model }), h("p", { textContent: "HTTPS hedefi: " + result.canonical_endpoint }), h("details", {}, h("summary", { textContent: "Tam gönderilecek metin" }), h("pre", { textContent: result.outbound_text })));
                say("Hedef önizlendi; ağa gidilmedi. Model yanıtı yalnız eylem önizlemesi olur.");
            }
            catch {
                if (valid(id))
                    say("AI hedefi doğrulanamadı. Mevcut model ayarını ve metni kontrol et.");
            }
            finally {
                if (valid(id)) {
                    pending = false;
                    controls();
                }
            }
        })();
    });
    interpret.addEventListener("click", () => {
        if (!invoke || !target || pending || take || transcript.value !== reviewedText)
            return;
        const id = ++generation, text = reviewedText, saved = target;
        // The actual send is guarded by existing native OS confirmation.
        pending = true;
        sending = true;
        controls();
        say("Yerel gönderim onayı bekleniyor. İptal için sistem onayını reddet.");
        void (async () => {
            try {
                const result = await invoke("voice_ui_interpret_native", { transcript: text, model: null, expectedTarget: saved.target_sha256 });
                if (!valid(id) || target !== saved || transcript.value !== text)
                    return;
                const proposal = voiceUiProposal(result, saved, text);
                target = null;
                reviewedText = "";
                details.replaceChildren();
                if (proposal === null) {
                    say("Tek izinli eylem anlaşılamadı. Metni düzelt veya yeniden konuş.");
                    return;
                }
                if (!onProposal(proposal)) {
                    say("Elle girilen önceki öneri korunuyor. Ses önerisi için önce JSON alanını temizle ve yeniden iste.");
                    return;
                }
                say("Model önerisi gösteriliyor. Eylem kendiliğinden uygulanmaz.");
            }
            catch {
                if (valid(id)) {
                    target = null;
                    reviewedText = "";
                    details.replaceChildren();
                    say("Model isteği reddedildi, tamamlanamadı veya sonuç doğrulanamadı. Ham metin korunuyor. Output AI kanalını kontrol et.");
                }
            }
            finally {
                if (valid(id)) {
                    sending = false;
                    pending = false;
                    controls();
                }
            }
        })();
    });
    const panel = h("section", { class: "card ai-ui-card" }, h("h3", { textContent: "Sesli arayüz komutu" }), h("p", { class: "muted small", textContent: invoke ? "Konuş düğmesi mikrofonu açar. Ses yerelde kalır. Yalnız düzenlenebilir metni onayla mevcut AI modeline gönder; sonuç önizleme olarak kalır." : "Ses ve model yorumu yalnız Hangar masaüstünde kullanılabilir." }), transcript, h("div", { class: "bar" }, listen, stop, cancel, preview, interpret), status, details);
    // Any phase of a voice command (permission, recording, transcribing, a reviewed
    // target, sending, or text in the field) is work an automatic close would lose.
    panel.tedUpdateBusy = () => take !== null || pending || sending || target !== null || transcript.value !== "" || reviewedText !== "";
    controls();
    return panel;
}
/// <reference path="config-guide.ts" />
/// <reference path="split-layout.ts" />
/// <reference path="workspace-shell.ts" />
/// <reference path="shell-prefs.ts" />
/// <reference path="trace-panel.ts" />
/// <reference path="output-panel.ts" />
/// <reference path="project-explorer.ts" />
/// <reference path="local-work-panel.ts" />
/// <reference path="local-evidence-panels.ts" />
/// <reference path="deploy-card-evidence.ts" />
/// <reference path="worklog-inventory-panel.ts" />
/// <reference path="performance-panel.ts" />
/// <reference path="live-performance.ts" />
/// <reference path="prompt-review.ts" />
/// <reference path="pist-context.ts" />
/// <reference path="ai-ui-actions.ts" />
/// <reference path="voice-ui-input.ts" />
// TED local UI. Talks only to the loopback daemon; every API call carries the
// session token the daemon printed at start-up.
class ApiError extends Error {
    constructor(message, status) {
        super(message);
        this.status = status;
    }
}
const TOKEN_KEY = "ted-token";
function sessionToken() {
    const match = /token=([0-9a-f]+)/.exec(location.hash);
    if (match) {
        sessionStorage.setItem(TOKEN_KEY, match[1]);
        history.replaceState(null, "", location.pathname);
    }
    return sessionStorage.getItem(TOKEN_KEY) ?? "";
}
const token = sessionToken();
// Writes on their way to the daemon (a draft save, an approval...) are unfinished
// work and unknown busy state for the update exit check; the update request itself does not count.
let writesInFlight = 0;
async function api(path, init = {}) {
    const headers = new Headers(init.headers);
    headers.set("X-Ted-Token", token);
    if (init.body)
        headers.set("Content-Type", "application/json");
    // Background polling stays out of the progress line.
    const tracked = !/^\/(status|activity|performance\/sample)(\?|\/|$)/.test(path);
    if (tracked)
        shellBusy(1);
    const write = (init.method ?? "GET").toUpperCase() !== "GET" && path !== "/update/apply";
    if (write)
        writesInFlight++;
    try {
        // A busy approval queue or drafts lock answers 503 + Retry-After. Only read requests are
        // repeated automatically; a POST/PUT/DELETE is never resent (a repeated approval or send
        // must be impossible), the message is shown and the user retries on purpose.
        let response = await fetch(`/api${path}`, { ...init, headers });
        const readOnly = (init.method ?? "GET").toUpperCase() === "GET";
        for (let attempt = 0; readOnly && attempt < 3 && response.status === 503 && response.headers.has("Retry-After"); attempt++) {
            await new Promise((resolve) => setTimeout(resolve, 400 * (attempt + 1)));
            response = await fetch(`/api${path}`, { ...init, headers });
        }
        const body = await response.json().catch(() => ({}));
        if (!response.ok) {
            throw new ApiError(String(body.error ?? response.statusText), response.status);
        }
        return body;
    }
    finally {
        if (write)
            writesInFlight--;
        if (tracked)
            shellBusy(-1);
    }
}
function h(tag, props = {}, ...children) {
    const el = document.createElement(tag);
    const { class: className, ...rest } = props;
    if (className)
        el.className = className;
    Object.assign(el, rest);
    for (const child of children) {
        if (child === null || child === undefined || child === false)
            continue;
        el.append(child);
    }
    return el;
}
function compact(items) {
    return items.filter((i) => i !== null && i !== undefined && i !== false);
}
function pill(text, kind = "") {
    return h("span", { class: `pill ${kind}`, textContent: text ?? "-" });
}
function duration(minutes) {
    const hours = Math.floor(minutes / 60);
    const rest = minutes % 60;
    if (hours === 0)
        return `${rest}dk`;
    return rest === 0 ? `${hours}s` : `${hours}s ${rest}dk`;
}
function dayOf(date) {
    const pad = (n) => String(n).padStart(2, "0");
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}
function localDay() {
    return dayOf(new Date());
}
const root = document.getElementById("view");
// Each navigation mounts a distinct view, so stale async results cannot replace another screen.
let view = root;
const statusLine = document.getElementById("status");
const badge = document.getElementById("badge");
function showError(target, error) {
    const message = friendlyError(error instanceof Error ? error.message : String(error));
    target.replaceChildren(h("p", { class: "error", role: "alert", textContent: message }));
}
/// Friendly Turkish text for the raw backend/radar errors users meet most often.
function friendlyError(message) {
    const m = message.trim();
    if (/invalid tempo worklogs/i.test(m))
        return "Tempo yanıtı okunamadı. Ayarlar'daki [worklog] ve radar Tempo bağlantısını kontrol edin, sonra yeniden deneyin.";
    if (/timed? ?out|timeout/i.test(m))
        return "İstek zaman aşımına uğradı. Bağlantıyı kontrol edip yeniden deneyin. (" + m + ")";
    if (/failed to fetch|networkerror/i.test(m))
        return "Hangar daemon'una ulaşılamadı. Uygulamanın çalıştığını kontrol edip sayfayı yenileyin.";
    return m;
}
/// One shared empty/not-configured state: what this screen is, how to enable it, one action.
function emptyState(title, text, ...actions) {
    return h("section", { class: "empty" }, h("h3", { textContent: title }), h("p", { class: "muted", textContent: text }), actions.length ? h("div", { class: "bar" }, ...actions) : null);
}
function openSettingsButton(label = "Ayarlar'ı aç") {
    const b = h("button", { type: "button", class: "primary", textContent: label });
    b.addEventListener("click", () => show("config"));
    return b;
}
// ---------- Issues ----------
/// "5 gün kaldı (3 iş günü)" for a sprint end; negative when it already ended.
function sprintLeft(end) {
    const t = Date.parse(end);
    if (Number.isNaN(t))
        return null;
    const now = new Date();
    const days = Math.ceil((t - now.getTime()) / 86400000);
    let work = 0;
    for (let d = new Date(now); d.getTime() < t; d = new Date(d.getTime() + 86400000)) {
        const wd = d.getDay();
        if (wd !== 0 && wd !== 6)
            work++;
    }
    if (days < 0)
        return { text: "sprint bitti", days };
    if (days === 0)
        return { text: "sprint bugün bitiyor", days };
    return { text: `${days} gün kaldı (${work} iş günü)`, days };
}
function sprintLine(sprint) {
    if (!sprint)
        return "";
    const left = sprint.state === "ACTIVE" || !sprint.state ? sprintLeft(sprint.end) : null;
    return `${sprint.name}${left ? ` · ${left.text}` : ""}${sprint.end ? ` (bitiş ${sprint.end.slice(0, 10)})` : ""}`;
}
let tasks = [];
let triage = null;
let selectedKey = "";
// Scoped issue tab navigation belongs to the mounted issue view, not the default cache.
let openMountedIssueTab = null;
let requestedIssue = "";
const ISSUES_CACHE = "ted.issues.cache";
function morningPanel() {
    const refresh = h("button", { type: "button", textContent: "Sabah işini yenile" });
    const body = h("div", { class: "list" });
    const note = h("p", { class: "muted", role: "status" });
    const panel = h("details", { class: "morning-panel" }, h("summary", { textContent: "Sabah işi" }), h("div", { class: "bar" }, refresh, note), body);
    const states = { clear: "Doğrulandı", action: "Takip et", stale: "Veri güncel değil", unavailable: "Veri yok" };
    let loaded = false;
    const load = async () => {
        if (refresh.disabled)
            return;
        refresh.disabled = true;
        note.textContent = "Kaynaklar okunuyor…";
        body.replaceChildren();
        try {
            const data = await api("/morning");
            body.replaceChildren(...data.decision_rows.map((r) => {
                const seen = r.verified_at == null ? "Doğrulanmadı" : new Date(r.verified_at * 1000).toLocaleString();
                const title = r.url && /^https?:\/\//i.test(r.url)
                    ? h("a", { href: r.url, target: "_blank", rel: "noopener noreferrer", textContent: r.title })
                    : h("strong", { textContent: r.title });
                return h("article", { class: "morning-row" }, title, " ", pill(states[r.state], r.state === "clear" ? "done" : ""), h("p", { class: "muted", textContent: `Kaynak: ${r.source} · Son doğrulama: ${seen}` }), h("p", { textContent: `Engel / durum: ${r.blocker}` }), h("p", { textContent: `Sıradaki adım: ${r.next_action}` }));
            }));
            note.textContent = "Salt okunur özet";
            loaded = true;
        }
        catch {
            note.textContent = "Sabah işi alınamadı; kaynakların güncel durumu bilinmiyor.";
        }
        finally {
            refresh.disabled = false;
        }
    };
    panel.addEventListener("toggle", () => { if (panel.open && !loaded)
        void load(); });
    refresh.addEventListener("click", () => { void load(); });
    return panel;
}
async function renderIssues() {
    if (activeScreen !== 'issues')
        return;
    const target = view;
    const filter = h("input", { class: "grow", type: "search", placeholder: "Ara…", title: "Anahtar, başlık veya duruma göre ara", ariaLabel: "İşleri ara" });
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    const sort = h("select", { ariaLabel: "Sıralama" }, ...[
        ["status", "Duruma göre"],
        ["updated", "Son güncellenen"],
        ["type", "Tipe göre"],
        ["key", "Anahtara göre"],
    ].map(([value, label]) => h("option", { value, textContent: label })));
    sort.value = localStorage.getItem("ted.issues.sort") ?? "status";
    const list = h("div", { class: "list" }, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    const panel = h("div", { class: "panel" }, h("p", { class: "muted", textContent: "Detay için bir işe tıklayın." }));
    const note = h("span", { class: "muted" });
    const sprintNote = h("span", { class: "sprint" });
    const closeDetail = h("button", { type: "button", class: "ghost issue-close-detail", textContent: "Detayı kapat", hidden: true });
    const shownCount = h("span", { class: "muted small" });
    let namedFilters = [];
    let activeFilter = "";
    let scopedTasks = [];
    let scopeState = "ready";
    let scopeError = "";
    let requestEpoch = 0;
    const scopeTabs = h("div", { class: "subtabs issue-scope-tabs", hidden: true, role: "group", ariaLabel: "İş görünümü" });
    const visibleTasks = () => activeFilter ? scopedTasks : tasks;
    const listPane = h("section", { class: "issue-list-pane" }, h("div", { class: "issue-list-heading" }, h("h2", { textContent: "İşlerim" }), shownCount, refresh), scopeTabs, h("div", { class: "bar issue-list-filter" }, filter, sort), h("div", { class: "issue-list-status" }, note, sprintNote), list);
    const split = adjustableSplit(shellIsWorkspace() ? "issues-v3" : "issues", "split", listPane, panel, shellIsWorkspace() ? 0.26 : 0.32);
    split.querySelector(".split-tools").append(closeDetail);
    split.classList.add("no-selection");
    filter.value = localStorage.getItem("ted.issues.filter") ?? "";
    selectedKey = "";
    target.replaceChildren(split);
    closeDetail.addEventListener("click", () => {
        if (!canLeaveIssue())
            return;
        issueTabs.clearSelection();
        renderIssueTabs();
        split.classList.add("no-selection");
        selectedKey = "";
        closeDetail.hidden = true;
        panel.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir işe tıklayın." }));
        draw();
    });
    const drawSprint = () => {
        const seen = new Map();
        for (const t of visibleTasks())
            if (t.sprint && (t.sprint.state === "ACTIVE" || !t.sprint.state))
                seen.set(t.sprint.name, t.sprint);
        sprintNote.replaceChildren(...[...seen.values()].map((sp) => h("span", { class: "pill sprint-pill", textContent: sprintLine(sp), title: "Jira sprint bitiş zamanı" })));
    };
    const openIssue = (t) => {
        if (!canLeaveIssue())
            return;
        issueTabs.open(t.key);
        renderIssueTabs();
        split.classList.remove("no-selection");
        selectedKey = t.key;
        closeDetail.hidden = false;
        draw();
        void showDetail(panel, t);
    };
    openMountedIssueTab = (key) => {
        if (!split.isConnected || activeScreen !== "issues" || !activeFilter)
            return false;
        if (!key) {
            closeDetail.click();
            return true;
        }
        if (selectedKey === key)
            return true;
        // A pinned task outside the chosen scope remains directly addressable by
        // Jira key, without treating it as a member of the scoped list.
        openIssue(visibleTasks().find(t => t.key === key) ?? { key, summary: key, status: "Jira durumu bilinmiyor", status_category: "", issue_type: "", priority: "", updated: "", children: [] });
        return true;
    };
    // The list container survives filter/sort/refresh draws. Keep just two
    // handlers here, not one closure pair per displayed issue. Bind each actual
    // row to its exact task rather than looking it up by a possibly repeated key.
    let rowTasks = new WeakMap();
    const taskForEvent = (event) => {
        const element = event.target instanceof Element
            ? event.target
            : event.target instanceof Node ? event.target.parentElement : null;
        const row = element?.closest(".row");
        if (!(row instanceof HTMLElement) || row.parentElement !== list)
            return undefined;
        // Group headers and descendant interactive controls are not row activation.
        // The row's own tabindex remains available for keyboard Enter.
        const control = element?.closest("button,a[href],input,select,textarea,[contenteditable]:not([contenteditable='false']),[role='button'],[role='link'],[tabindex]");
        if (control && control !== row && row.contains(control))
            return undefined;
        return rowTasks.get(row);
    };
    list.addEventListener("click", event => {
        const task = taskForEvent(event);
        if (task)
            openIssue(task);
    });
    list.addEventListener("keydown", event => {
        if (event.key !== "Enter")
            return;
        const task = taskForEvent(event);
        if (task)
            openIssue(task);
    });
    const draw = () => {
        rowTasks = new WeakMap();
        const q = filter.value.trim().toLowerCase();
        if (activeFilter && scopeState !== "ready") {
            shownCount.textContent = "";
            sprintNote.replaceChildren();
            list.replaceChildren(h("p", {
                class: scopeState === "error" ? "error" : "muted",
                role: "status",
                textContent: scopeState === "loading" ? "Filtre yükleniyor…" : scopeError,
            }));
            return;
        }
        const shown = sortTasks(visibleTasks().filter((t) => !q || [t.key, t.summary, t.status, t.issue_type].some((v) => v.toLowerCase().includes(q))), sort.value);
        drawSprint();
        shownCount.textContent = String(shown.length) + " iş";
        if (shown.length === 0) {
            list.replaceChildren(h("p", { class: "muted", textContent: "Gösterilecek iş yok." }));
            return;
        }
        let group = "";
        list.replaceChildren(...shown.flatMap((t) => {
            const row = h("div", { class: `row${t.key === selectedKey ? " selected" : ""}`, tabIndex: 0 }, h("span", { class: "key", textContent: t.key }), h("span", { class: `type ${typeClass(t.issue_type)}`, textContent: t.issue_type || "-", title: t.issue_type }), h("span", { class: "summary", textContent: t.summary || "(başlık yok)" }), pill(t.status, t.status_category), !activeFilter && scoreBadge(t.key), t.children.length > 0 &&
                h("span", {
                    class: "sub",
                    textContent: t.children.map((c) => `${c.key} · ${c.status}`).join("   "),
                }));
            rowTasks.set(row, t);
            if (sort.value === "status") {
                const category = t.status_category || "new";
                if (category !== group) {
                    group = category;
                    const label = category === "indeterminate" ? "Devam eden" : category === "done" ? "Tamamlanan" : "Yapılacak";
                    return [h("div", { class: "grp", textContent: label }), row];
                }
            }
            return [row];
        }));
    };
    function drawScopeTabs() {
        scopeTabs.hidden = namedFilters.length === 0;
        scopeTabs.replaceChildren(...[{ id: "", label: "Tümü" }, ...namedFilters].map(f => {
            const b = h("button", { type: "button", class: `chip${activeFilter === f.id ? " on" : ""}`,
                textContent: f.label, disabled: refresh.disabled });
            b.setAttribute("aria-pressed", String(activeFilter === f.id));
            b.addEventListener("click", () => {
                if (activeFilter === f.id || refresh.disabled || !canLeaveIssue())
                    return;
                issueTabs.clearSelection();
                renderIssueTabs();
                split.classList.add("no-selection");
                selectedKey = "";
                closeDetail.hidden = true;
                panel.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir işe tıklayın." }));
                activeFilter = f.id;
                // Custom views have no persisted/cache fallback; never substitute Tümü.
                scopedTasks = [];
                scopeState = activeFilter ? "loading" : "ready";
                draw();
                void load();
            });
            return b;
        }));
    }
    function setNamedFilters(value) {
        if (!Array.isArray(value))
            return;
        namedFilters = value.filter((f) => Boolean(f) &&
            typeof f.id === "string" && /^[a-z][a-z0-9_-]{0,39}$/.test(f.id) &&
            typeof f.label === "string" && f.label.length > 0).slice(0, 12);
        drawScopeTabs();
    }
    // The last default list is shown at once. Named filters never use this
    // cache or the global task/triage state, including when a query fails.
    const load = async (fresh = false) => {
        const epoch = ++requestEpoch;
        const scope = activeFilter;
        refresh.disabled = true;
        drawScopeTabs();
        if (scope) {
            scopeState = "loading";
            scopedTasks = [];
            note.textContent = "";
            draw();
            try {
                const got = await api("/issues?filter=" + encodeURIComponent(scope));
                if (!split.isConnected || epoch !== requestEpoch || scope !== activeFilter)
                    return;
                if (got.filter !== scope || !Array.isArray(got.tasks))
                    throw new Error("Filtre yanıtının kapsamı doğrulanamadı.");
                scopedTasks = got.tasks;
                scopeState = "ready";
                draw();
                note.textContent = `Güncellendi ${new Date().toTimeString().slice(0, 5)}`;
            }
            catch (error) {
                if (!split.isConnected || epoch !== requestEpoch || scope !== activeFilter)
                    return;
                scopeState = "error";
                scopeError = `Filtre alınamadı: ${error instanceof Error ? error.message : String(error)}`;
                scopedTasks = [];
                draw();
            }
            finally {
                if (epoch === requestEpoch) {
                    refresh.disabled = false;
                    drawScopeTabs();
                }
            }
            return;
        }
        note.textContent = tasks.length > 0 ? "Güncelleniyor…" : "";
        try {
            const got = await api(fresh ? "/issues?refresh=1" : "/issues");
            if (!target.isConnected || !split.isConnected || epoch !== requestEpoch || activeFilter)
                return;
            tasks = got.tasks;
            triage = got.triage ?? null;
            setNamedFilters(got.filters ?? []);
            localStorage.setItem(ISSUES_CACHE, JSON.stringify({ tasks }));
            draw();
            const selected = tasks.find(t => t.key === selectedKey);
            const title = panel.querySelector("h2");
            if (selected && title?.textContent === selectedKey)
                title.textContent = selected.summary;
            note.textContent = `Güncellendi ${new Date().toTimeString().slice(0, 5)}`;
        }
        catch (error) {
            if (tasks.length === 0)
                showError(list, error);
            else
                note.textContent = `Güncellenemedi: ${error instanceof Error ? error.message : String(error)}`;
            // Even if the base Jira query fails, configured view names are local.
            try {
                const names = await api("/issues?list_filters=1");
                if (split.isConnected && epoch === requestEpoch && !activeFilter)
                    setNamedFilters(names.filters);
            }
            catch { /* keep the base query's actionable error */ }
        }
        finally {
            if (epoch === requestEpoch) {
                refresh.disabled = false;
                drawScopeTabs();
            }
        }
    };
    if (tasks.length === 0) {
        try {
            tasks = JSON.parse(localStorage.getItem(ISSUES_CACHE) ?? "{}").tasks ?? [];
        }
        catch {
            tasks = [];
        }
    }
    if (tasks.length > 0)
        draw();
    filter.addEventListener("input", () => { localStorage.setItem("ted.issues.filter", filter.value); draw(); });
    sort.addEventListener("change", () => {
        localStorage.setItem("ted.issues.sort", sort.value);
        draw();
    });
    refresh.addEventListener("click", () => void load(true));
    // A pinned/previous session's issue must open even when Jira is unavailable or
    // it no longer matches the current assigned-issues filter.
    const wanted = requestedIssue || issueTabs.current();
    requestedIssue = "";
    if (wanted) {
        openIssue(tasks.find(t => t.key === wanted) ?? { key: wanted, summary: wanted, status: "Jira durumu bilinmiyor", status_category: "", issue_type: "", priority: "", updated: "", children: [] });
    }
    await load();
}
// Score from the last agent triage run (`ted triage submit`), if any.
function scoreBadge(key) {
    const s = triage?.items[key];
    if (!s)
        return false;
    const level = s.score >= 85 ? "ok" : s.score >= 70 ? "mid" : s.score >= 50 ? "warn" : "bad";
    return h("span", { class: `score ${level}`, textContent: `${s.score} · ${s.readiness}`, title: s.missing.join("\n") || s.note });
}
function typeClass(issueType) {
    const t = issueType.toLowerCase();
    if (/bug|hata/.test(t))
        return "bug";
    if (/story|hikaye/.test(t))
        return "story";
    if (/epic/.test(t))
        return "epic";
    return "task";
}
// In progress first, then to do, then done; inside a group the most recently updated first.
const STATUS_ORDER = { indeterminate: 0, new: 1, done: 2 };
function sortTasks(items, by) {
    const newest = (a, b) => b.updated.localeCompare(a.updated);
    const keyOrder = (a, b) => {
        const [pa, na] = a.key.split("-");
        const [pb, nb] = b.key.split("-");
        return pa.localeCompare(pb) || Number(nb) - Number(na);
    };
    const status = (t) => STATUS_ORDER[t.status_category] ?? 1;
    const compare = {
        status: (a, b) => status(a) - status(b) || newest(a, b),
        updated: newest,
        type: (a, b) => a.issue_type.localeCompare(b.issue_type, "tr") || status(a) - status(b) || newest(a, b),
        key: keyOrder,
    };
    return [...items].sort(compare[by] ?? compare.status);
}
function devStatusKind(status) {
    return status === "MERGED" ? "done" : status === "DECLINED" ? "failed" : "indeterminate";
}
// Development done for a task (and its sub-tasks): the linked pull requests in any state,
// each opening the same file diff as the PR screen.
async function loadDev(box, task) {
    box.replaceChildren(h("p", { class: "muted", textContent: "Geliştirme yükleniyor…" }));
    try {
        const keys = task.children.map((c) => c.key).join(",");
        const report = await api(`/issues/${encodeURIComponent(task.key)}/dev${keys ? `?with=${encodeURIComponent(keys)}` : ""}`);
        if (report.prs.length === 0) {
            box.replaceChildren(h("p", { class: "muted", textContent: "Bu işe bağlı PR yok; geliştirme yapılmamış olabilir." }), ...report.warnings.map((w) => h("p", { class: "warn", textContent: w })));
            return report;
        }
        box.replaceChildren(...report.prs.map((p) => {
            const diffBox = h("div", { class: "prdiff" });
            diffBox.hidden = true;
            const open = h("button", { type: "button", textContent: "Farkı göster", disabled: !p.can_diff });
            if (!p.can_diff)
                open.title = "Bitbucket adresi çözülemedi";
            let loaded = false;
            open.addEventListener("click", () => {
                diffBox.hidden = !diffBox.hidden;
                open.textContent = diffBox.hidden ? "Farkı göster" : "Farkı gizle";
                if (!diffBox.hidden && !loaded) {
                    loaded = true;
                    diffBox.replaceChildren(h("p", { class: "muted", textContent: "Diff yükleniyor…" }));
                    void loadDiff(`/prs/${encodeURIComponent(p.project)}/${encodeURIComponent(p.repo)}/${p.id}`, diffBox);
                }
            });
            return h("div", { class: "devpr" }, h("div", { class: "bar" }, pill(p.status, devStatusKind(p.status)), h("span", { class: "key", textContent: `${p.repo || "-"} #${p.id}` }), h("span", { class: "grow", textContent: p.title }), open), h("div", { class: "meta" }, h("span", { class: "mono", textContent: `${p.from || "?"} → ${p.to || "?"}` }), p.author && h("span", { textContent: p.author }), p.updated && h("span", { textContent: p.updated.slice(0, 16).replace("T", " ") }), h("span", { textContent: p.issues.join(", ") }), p.url && h("a", { href: p.url, target: "_blank", rel: "noreferrer", textContent: "Bitbucket'ta aç" })), diffBox);
        }), ...report.warnings.map((w) => h("p", { class: "warn", textContent: w })));
        return report;
    }
    catch (error) {
        showError(box, error);
        return null;
    }
}
function triageBlock(key) {
    const s = triage?.items[key];
    if (!s)
        return [];
    const when = (triage?.submitted_at ?? "").slice(0, 16).replace("T", " ");
    return [
        h("h3", { textContent: "Puanlama" }),
        h("div", { class: "meta" }, scoreBadge(key), h("span", { class: "muted", textContent: `run ${triage?.run} · ${when}` })),
        s.note && h("p", { textContent: s.note }),
        s.missing.length > 0 && h("ul", {}, ...s.missing.map((m) => h("li", { textContent: m }))),
        s.escapes.length > 0 && h("p", { class: "muted", textContent: "Analizden kaçanlar:" }),
        s.escapes.length > 0 && h("ul", {}, ...s.escapes.map((m) => h("li", { textContent: m }))),
    ];
}
function jiraTitleLink(label, key, url) {
    if (url) {
        try {
            const target = new URL(url);
            if ((target.protocol === "https:" || target.protocol === "http:") && !target.username && !target.password && !target.search && !target.hash && target.pathname.endsWith("/browse/" + encodeURIComponent(key))) {
                return h("a", { class: "jira-header-link", href: target.href, target: "_blank", rel: "noopener noreferrer", title: key + " · Jira’da aç", textContent: label });
            }
        }
        catch { /* A missing/malformed self URL leaves safe plain text. */ }
    }
    return h("span", { textContent: label });
}
// Map only explicit workflow labels. An unfamiliar status is not a completed
// step or permission to proceed. The stage indicator is navigation, not a gate.
function workspaceStage(status) {
    const value = status.trim().toLowerCase();
    if (["open", "backlog", "to do", "analysis", "refinement", "ready for refinement", "ready for development"].includes(value))
        return 0;
    if (["development", "in development"].includes(value))
        return 1;
    if (["code review", "review", "in review"].includes(value))
        return 2;
    if (["development done", "ready for deploy", "deploy"].includes(value))
        return 3;
    if (["ready to test", "ready for test", "test", "testing", "in test"].includes(value))
        return 4;
    return null;
}
const WORKSPACE_STAGES = ["Refinement", "Development", "Review", "Deploy", "Test"];
function workspaceStageOverview(task, navigate, openTest) {
    const row = h("ol", { class: "v3-stages", ariaLabel: "Jira iş akışı" });
    const title = h("h3", { class: "v3-stage-title" });
    const note = h("p", { class: "muted small", role: "status" });
    const action = h("button", { type: "button", class: "primary v3-main-action" });
    let next = 0, test = false, packages = null;
    let stageTitle = "", stageAction = "";
    const refreshAction = () => {
        // Package counts describe recorded statuses, never per-package executable readiness.
        title.textContent = stageTitle + (packages?.counts ? " · " + packages.counts : packages ? "" : " · Paket durumu doğrulanmadı");
        action.textContent = packages?.allBlocked ? "Engeli incele" : packages?.needsInspection ? "Paketleri incele" : packages ? stageAction : "Yerel kayıtları incele";
    };
    action.addEventListener("click", () => {
        if (packages?.allBlocked || packages?.needsInspection)
            packages.inspect();
        else if (!packages)
            navigate(4);
        else if (test)
            openTest();
        else
            navigate(next);
    });
    const refreshPackages = (value) => { packages = value; refreshAction(); };
    const refresh = (status, source) => {
        const stage = workspaceStage(status);
        row.replaceChildren(...WORKSPACE_STAGES.map((name, index) => {
            const button = h("button", { type: "button", textContent: name, title: name + " kapsamını incele" });
            button.addEventListener("click", () => index === 4 ? openTest() : navigate(index < 2 ? 1 : index === 2 ? 2 : 3));
            return h("li", { class: index === stage ? "current" : "", ...(index === stage ? { ariaCurrent: "step" } : {}) }, button);
        }));
        stageTitle = stage === null ? "Aşama doğrulanmadı" : WORKSPACE_STAGES[stage];
        note.textContent = source + ": " + (status || "Bilinmiyor") + " · Bu etiket deploy veya test kanıtı değildir.";
        next = stage === 2 ? 2 : stage === 3 ? 3 : stage === 4 ? 0 : stage === null ? 4 : 1;
        stageAction = stage === 0 ? "Refinement’i aç" : stage === 1 ? "Development’ı aç" : stage === 2 ? "PR’ları incele" : stage === 3 ? "Deploy durumunu incele" : stage === 4 ? "Test kapsamını incele" : "Yerel kayıtları incele";
        // The test stage links to the existing Jira details/child test tasks, not a fabricated test runner.
        test = stage === 4;
        refreshAction();
    };
    refresh(task.status, "Jira liste durumu");
    const records = h("button", { type: "button", class: "ghost v3-records", textContent: "Oturumlar / paketler" });
    records.addEventListener("click", () => navigate(4));
    return { element: h("section", { class: "v3-current-stage" }, h("div", { class: "v3-stage-navigation" }, row, records), h("div", { class: "v3-current-heading" }, h("div", {}, title, note), action)), refresh, refreshPackages };
}
async function showDetail(panel, task, back) {
    projectIssueKey = task.key;
    const experimental = shellIsExperimental();
    const v3 = shellIsWorkspace();
    // What the list already knows is shown immediately; Jira's full detail fills in below.
    const backLink = back ? h("button", { type: "button", textContent: `← ${back.key}` }) : null;
    backLink?.addEventListener("click", () => { if (canLeaveIssue())
        void showDetail(panel, back); });
    const keyHead = h("span", {}, jiraTitleLink(task.key, task.key, task.browse_url));
    const titleHead = h("h2", {}, jiraTitleLink(task.summary, task.key, task.browse_url));
    const head = [
        ...(backLink ? [backLink] : []),
        h("div", { class: "meta" }, keyHead, h("span", { textContent: task.issue_type }), task.sprint && h("span", { class: "pill sprint-pill", textContent: sprintLine(task.sprint) })),
        titleHead,
        h("div", { class: "meta" }, pill(task.status, task.status_category), task.priority && h("span", { textContent: `Öncelik: ${task.priority}` })),
    ];
    const devBox = h("div");
    const workBox = h("div", { class: "issue-section" });
    const analysisBox = h("div", { class: "issue-section" });
    const workSummary = h("div", { class: "issue-work-summary" });
    const deployBox = h("div");
    const overview = h("div", { class: "issue-section" });
    const prSection = h("div", { class: "issue-section" }, devBox);
    const deploySection = h("div", { class: "issue-section" }, deployBox);
    const focus = h("button", { type: "button", textContent: "Günüm'e sabitle" });
    const focusMsg = h("span", { class: "muted small", role: "status" });
    focus.addEventListener("click", async () => { focus.disabled = true; try {
        await workspaceRequest({ action: "focus_add", key: task.key });
        focusMsg.textContent = "Günüm'e eklendi";
    }
    catch (e) {
        focusMsg.textContent = String(e);
    }
    finally {
        focus.disabled = false;
    } });
    const body = h("div", {}, h("p", { class: "muted", textContent: `${task.key} ayrıntıları yükleniyor…` }));
    const workEvidence = localWorkEvidencePanel(task.key);
    const detailDisclosure = h("details", { class: "v3-disclosure", open: !v3 }, h("summary", { textContent: "Jira açıklaması, alt görevler ve yorumlar" }), body);
    const evidenceDisclosure = h("details", { class: "v3-disclosure" }, h("summary", { textContent: "Yerel iş kanıtı" }), workEvidence);
    const stageOverview = v3 ? workspaceStageOverview(task, index => select(index), () => { detailDisclosure.open = true; detailDisclosure.querySelector("summary")?.focus(); }) : null;
    if (v3)
        overview.append(stageOverview.element, workSummary, detailDisclosure, evidenceDisclosure);
    else
        overview.append(workSummary, workEvidence, body);
    const tabs = h("div", { class: "issue-section-tabs", role: "tablist", ariaLabel: "İş ayrıntıları" });
    const sections = [
        [v3 ? "İş durumu" : "Özet", overview], [experimental ? "Refinement / Development" : "Analiz / Development", analysisBox], [v3 ? "Review" : "PR'lar", prSection], ["Deploy", deploySection], [v3 ? "Oturumlar / paketler" : "Oturumlar", workBox],
    ];
    let devRequest = null;
    const getDev = () => devRequest ?? (devRequest = loadDev(devBox, task).then(report => { if (!report)
        devRequest = null; return report; }));
    let deployLoaded = false;
    const buttons = [];
    const select = (index) => {
        sections.forEach(([, section], i) => {
            section.hidden = i !== index;
            buttons[i].setAttribute("aria-selected", String(i === index));
            buttons[i].tabIndex = i === index ? 0 : -1;
        });
        if (index === 2)
            void getDev();
        if (index === 3 && !deployLoaded) {
            deployLoaded = true;
            void drawIssueDeploy(deployBox, getDev, () => { deployLoaded = false; select(3); });
        }
    };
    sections.forEach(([label, section], index) => {
        const id = "issue-section-" + task.key + "-" + index;
        section.id = id;
        section.setAttribute("role", "tabpanel");
        const button = h("button", { type: "button", role: "tab", textContent: label, id: id + "-tab" });
        button.setAttribute("aria-controls", id);
        section.setAttribute("aria-labelledby", button.id);
        button.addEventListener("click", () => select(index));
        button.addEventListener("keydown", e => {
            if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key))
                return;
            e.preventDefault();
            const next = e.key === "Home" ? 0 : e.key === "End" ? buttons.length - 1 : (index + (e.key === "ArrowLeft" ? -1 : 1) + buttons.length) % buttons.length;
            select(next);
            buttons[next].focus();
        });
        tabs.append(button);
        buttons.push(button);
    });
    const project = h("button", { type: "button", class: experimental ? "issue-project-link" : "primary", textContent: "Projeyi aç" });
    project.addEventListener("click", () => { if (canLeaveIssue()) {
        projectIssueKey = task.key;
        show("project", true);
    } });
    const headerActions = h("div", { class: "issue-header-actions" }, project, focus, focusMsg);
    panel.replaceChildren(h("div", { class: "issue-detail-head" }, h("div", {}, ...head), headerActions), tabs, ...sections.map(([, section]) => section));
    select(0);
    void drawWork(task.key, workBox, analysisBox, workSummary, false, stageOverview?.refreshPackages);
    try {
        const d = await api(`/issues/${encodeURIComponent(task.key)}`);
        if (selectedKey !== (back ?? task).key || !body.isConnected)
            return;
        if (v3) {
            stageOverview?.refresh(d.status ?? "", "Jira ayrıntısı");
            // Test work is visible directly; no claim or mutation of test state.
            if (workspaceStage(d.status ?? "") === 4)
                detailDisclosure.open = true;
        }
        if (d.browse_url) {
            keyHead.replaceChildren(jiraTitleLink(task.key, task.key, d.browse_url));
            titleHead.replaceChildren(jiraTitleLink(task.summary, task.key, d.browse_url));
        }
        const mine = new Set(task.children.map((c) => c.key));
        const comments = d.comments.map((c) => h("div", {}, h("div", { class: "meta", textContent: `${c.author ?? "-"} · ${(c.created ?? "").slice(0, 16).replace("T", " ")}` }), wikiBlock(c.body)));
        const commentsSection = experimental && comments.length ? [h("details", { class: "issue-comments-disclosure", open: shellDetailedPresentation() }, h("summary", { textContent: "Son yorumlar (" + comments.length + ")" }), ...comments)] : [...(comments.length ? [h("h3", { textContent: "Son yorumlar" })] : []), ...comments];
        body.replaceChildren(...compact([
            h("div", { class: "meta" }, d.assignee && h("span", { textContent: `Atanan: ${d.assignee}` }), d.updated && h("span", { textContent: `Güncellendi: ${d.updated.slice(0, 16).replace("T", " ")}` })),
            d.parent &&
                h("p", { class: "muted", textContent: `Üst iş: ${d.parent.key} ${d.parent.summary ?? ""} (${d.parent.status ?? "-"})` }),
            ...triageBlock(task.key),
            d.subtasks.length > 0 && h("h3", { textContent: "Alt görevler" }),
            d.subtasks.length > 0 &&
                h("table", {}, ...d.subtasks.map((s) => {
                    const row = h("tr", { class: "clickable", tabIndex: 0, title: "Ayrıntıyı ve PR'ları aç" }, h("td", { class: "key", textContent: s.key + (mine.has(s.key) ? " ★" : "") }), h("td", { textContent: s.summary ?? "" }), h("td", {}, pill(s.status)));
                    const open = () => {
                        if (!canLeaveIssue())
                            return;
                        const sub = {
                            key: s.key,
                            browse_url: s.browse_url,
                            summary: s.summary ?? "",
                            status: s.status ?? "",
                            status_category: "",
                            issue_type: "Alt görev",
                            priority: "",
                            updated: "",
                            children: [],
                        };
                        void showDetail(panel, sub, task);
                    };
                    row.addEventListener("click", open);
                    row.addEventListener("keydown", (e) => {
                        if (e.key === "Enter")
                            open();
                    });
                    return row;
                })),
            h("h3", { textContent: "Açıklama" }),
            wikiBlock(d.description, "Açıklama yok."),
            ...commentsSection,
        ]));
    }
    catch (error) {
        showError(body, error);
        if (v3) {
            detailDisclosure.open = true;
            stageOverview?.refresh("", "Jira ayrıntısı okunamadı");
        }
    }
}
function workspaceRequest(data) { return api("/workspace", { method: "POST", body: JSON.stringify(data) }); }
function projectMemoryCard(key) {
    const section = h("section", { class: "project-memory", ariaLabel: "Proje belleği" });
    const button = h("button", { type: "button", class: "ghost", textContent: "Yerel kanıt özetini oku" });
    const result = h("div", { class: "project-memory-result" });
    const status = h("p", { class: "muted small", role: "status", textContent: "Yalnız bu işin kayıtları; canlı süreç, Git/PR onayı veya yetki kanıtı değil. Not ve oturum içerikleri dahil edilmez." });
    const states = { recorded: "Kayıt okundu", missing: "Kayıt yok", unavailable: "Okunamadı", oversized: "Boyut sınırı", changed: "Okurken değişti; yeniden oku", invalid: "Geçersiz kayıt" };
    const kinds = { note: "Not", plan: "Plan", package: "Paket", session: "Oturum", checkpoint: "Kontrol noktası", analysis: "Analiz", unknown: "Bilinmeyen" };
    button.addEventListener("click", async () => {
        button.disabled = true;
        result.replaceChildren();
        status.textContent = "Yerel kayıt özeti okunuyor…";
        try {
            const r = await workspaceRequest({ action: "project_memory", key, limit: 12 });
            if (!section.isConnected)
                return;
            if (r.schema_version !== 1 || r.key !== key)
                throw new Error("Beklenmeyen kayıt özeti");
            const w = r.work.data, hist = r.history.data;
            status.textContent = "Kayıt kanıtı · canlı süreç, Git veya PR doğrulaması değil" + (r.partial ? " · Kısmi kayıt / sınır aşıldı" : "");
            const stateText = (state) => Object.prototype.hasOwnProperty.call(states, state) ? states[state] : "Bilinmiyor";
            const kindText = (kind) => Object.prototype.hasOwnProperty.call(kinds, kind) ? kinds[kind] : "Bilinmeyen";
            const recordedLabels = { todo: "Yapılacak", doing: "Sürüyor (kayıt)", done: "Tamamlandı (kayıt)", blocked: "Engelli (kayıt)", open_recorded: "Açık kayıt", prepared_recorded: "Hazır kayıt", ended_recorded: "Kapanış kaydı", unknown: "Bilinmiyor" };
            const recordedLabel = (value) => Object.prototype.hasOwnProperty.call(recordedLabels, value) ? recordedLabels[value] : "Bilinmiyor";
            const bindings = w ? h("details", {}, h("summary", { textContent: "Paket / oturum kayıt kanıtı" }), ...(w.packages ?? []).map(p => h("div", { class: "project-memory-event" }, h("strong", { textContent: p.id }), pill(recordedLabel(p.status)), p.subtask ? h("span", { textContent: p.subtask }) : null, p.pr_link_recorded ? h("span", { class: "muted small", textContent: "PR bağlantısı kayıtlı" }) : null)), ...(w.sessions ?? []).map(s => h("div", { class: "project-memory-event" }, h("strong", { textContent: s.id }), h("span", { textContent: s.provider_recorded || "Sağlayıcı bilinmiyor" }), s.stage ? h("span", { textContent: s.stage === "analysis" ? "Analiz" : s.stage === "development" ? "Development" : "Bilinmiyor" }) : null, pill(recordedLabel(s.record_status)), s.package ? h("span", { textContent: s.package }) : null, s.checkpoint_recorded ? h("span", { class: "muted small", textContent: "Kontrol noktası kayıtlı" }) : null, s.next_action_recorded ? h("span", { class: "muted small", textContent: "Sıradaki adım kayıtlı" }) : null)), w.omitted_packages + w.omitted_sessions > 0 ? h("p", { class: "muted small", textContent: "Sınır nedeniyle gösterilmeyen paket/oturum: " + (w.omitted_packages + w.omitted_sessions) }) : null) : null;
            result.append(h("div", { class: "day-signal" }, h("strong", { textContent: "İş kaydı · " + stateText(r.work.state) }), w ? h("p", { class: "small", textContent: w.package_records + " paket · " + w.session_records + " oturum kaydı · " + w.invalid_records + " geçersiz alan/satır" }) : null, w?.analysis ? h("p", { class: "small", textContent: "Analiz r" + w.analysis.revision + " · " + (w.analysis.current_approval ? "Güncel onay kaydı" : "Güncel onay yok") + (w.analysis.approval_revision !== null ? " · Onay r" + w.analysis.approval_revision : "") + (w.analysis.open_questions ? " · Açık soru var" : "") }) : null, w ? h("p", { class: "muted small", textContent: "work.json SHA-256: " + w.record_sha256.slice(0, 12) + "…" }) : null, bindings), h("div", { class: "day-signal" }, h("strong", { textContent: "Zaman çizelgesi · " + stateText(r.history.state) }), hist ? h("p", { class: "muted small", textContent: (hist.older_bytes_omitted ? "Yalnız son dosya bölümü. " : "") + (hist.omitted_rows ? "Son " + hist.events.length + " kayıt gösteriliyor. " : "") + (hist.invalid_rows + hist.unknown_kinds > 0 ? "Geçersiz/bilinmeyen satır: " + (hist.invalid_rows + hist.unknown_kinds) + ". " : "") + (hist.incomplete_last_line ? "Son satır tamamlanmamış." : "") }) : null, ...(hist?.events ?? []).map(e => h("div", { class: "project-memory-event" }, h("time", { class: "muted small", dateTime: e.at, textContent: e.at }), h("span", { textContent: kindText(e.kind) }), h("span", { class: "muted small", textContent: "@" + e.byte_offset })))));
        }
        catch (e) {
            if (section.isConnected)
                showError(status, e);
        }
        finally {
            button.disabled = false;
        }
    });
    section.append(h("div", { class: "session-head" }, h("h3", { textContent: "Proje belleği" }), button), status, result);
    return section;
}
function openWorkspaceIssue(key) { if (activeScreen === "issues" && selectedKey === key && root.querySelector(".issue-section-tabs"))
    return; requestedIssue = key; show("issues"); }
function copilotHandoffForm(key, s, reload, blocked = false, guard) {
    const panel = h("section", { class: "session-handoff", hidden: true, ariaLabel: "Claude aktarım önizlemesi" });
    const body = h("div", {}), msg = h("p", { class: "small", role: "status" }), notice = h("p", { class: "muted small", role: "status", hidden: true });
    const panelId = "claude-handoff-" + key + "-" + s.id;
    panel.id = panelId;
    const button = h("button", { type: "button", class: "primary", textContent: "Claude’a aktar", disabled: blocked,
        title: blocked ? "Güncel development analiz onayı gerekli." : "Yerel özetin önizlemesini aç; Claude başlatılmaz.", ariaExpanded: "false" });
    button.setAttribute("aria-controls", panelId);
    const cancel = h("button", { type: "button", class: "ghost", textContent: "Önizlemeyi kapat" });
    let generation = 0, working = false, invalidated = false;
    const unavailable = () => blocked || invalidated || !!guard?.blocked();
    const active = (version) => generation === version && panel.isConnected && !panel.hidden;
    const current = (version) => active(version) && !unavailable();
    const close = (focus = true) => { generation++; working = false; panel.hidden = true; button.setAttribute("aria-expanded", "false"); body.replaceChildren(); msg.replaceChildren(); cancel.disabled = false; button.disabled = unavailable(); if (focus)
        button.focus(); };
    const invalidate = (reason) => { close(false); notice.textContent = reason; notice.hidden = false; };
    const refresh = () => {
        if (unavailable()) {
            invalidate("Güncel development onayı doğrulanamadı. Analizi yenile veya kaydedilmemiş değişiklikleri gider.");
        }
        else
            button.disabled = working;
    };
    guard?.subscribe(refresh);
    refresh();
    cancel.addEventListener("click", () => close());
    const busy = (value) => { working = value; button.disabled = value || unavailable(); cancel.disabled = value; };
    const fresh = async (version) => {
        if (!current(version))
            throw new Error("Güncel development onayını doğrula.");
        if (guard)
            await guard.verify(() => current(version));
        if (!current(version))
            throw new Error("Aktarım önizlemesi geçersizleşti.");
    };
    const deny = (version, e) => {
        if (!active(version))
            return;
        if (guard) {
            invalidated = true;
            invalidate("Development aktarımı durduruldu: " + (e instanceof Error ? e.message : String(e)) + " Analizi yenile ve yeniden incele.");
        }
        else
            showError(msg, e);
    };
    button.addEventListener("click", async () => {
        if (unavailable() || working)
            return;
        if (!panel.hidden) {
            close();
            return;
        }
        const version = ++generation;
        panel.hidden = false;
        button.setAttribute("aria-expanded", "true");
        working = true;
        button.disabled = true;
        notice.hidden = true;
        body.replaceChildren();
        msg.textContent = "Yerel aktarım özeti hazırlanıyor…";
        try {
            await fresh(version);
            if (!current(version))
                return;
            const draft = await workspaceRequest({ action: "handoff_preview", key, source_id: s.id });
            if (!current(version))
                return;
            msg.replaceChildren();
            if (draft.source_id !== s.id || (guard && (draft.source_external_id !== s.external_id || draft.cwd !== s.cwd)))
                throw new Error("Aktarım kaydı değişti; önizlemeyi yeniden aç.");
            if (draft.existing_claude_id) {
                body.replaceChildren(h("p", { textContent: "Aktarım zaten bağlı: Claude · " + draft.existing_claude_id + ". İlgili Claude kartından devam et." }));
                return;
            }
            if (!draft.cwd || !draft.source_external_id) {
                if (guard)
                    throw new Error("Development oturum kimliği veya özgün dizin eksik.");
                const missingId = h("input", { value: draft.source_external_id, readOnly: !!draft.source_external_id, placeholder: "Copilot session ID", ariaLabel: "Bu kaydın Copilot ID’si" });
                const missingCwd = h("input", { value: draft.cwd || "", readOnly: !!draft.cwd, placeholder: "Orijinal çalışma dizini (tam yol)", ariaLabel: "Bu kaydın çalışma dizini" });
                const complete = h("button", { type: "button", class: "primary", textContent: "Bu Copilot kaydını tamamla" });
                complete.addEventListener("click", async () => {
                    if (!current(version))
                        return;
                    complete.disabled = true;
                    busy(true);
                    try {
                        await workspaceRequest({ action: "copilot_attach", key, record_id: s.id, external_id: missingId.value.trim(), cwd: missingCwd.value.trim() });
                        if (current(version))
                            reload();
                    }
                    catch (e) {
                        if (current(version)) {
                            showError(msg, e);
                            complete.disabled = false;
                            busy(false);
                        }
                    }
                });
                body.replaceChildren(h("p", { class: "muted", textContent: "Bu eski Copilot kaydının eksik ID/dizin bilgisini tamamla. Mevcut notlar ve özgün kayıt korunur." }), h("div", { class: "bar" }, missingId, missingCwd, complete));
                return;
            }
            if (!draft.expected_preview || !(/^[0-9a-f]{64}$/).test(draft.expected_preview))
                throw new Error("Kaynak kaydı veya çalışma dizini doğrulanamadı; önizlemeyi yenile.");
            const expectedPreview = draft.expected_preview;
            const summary = h("textarea", { rows: 9, maxLength: 20000, ariaLabel: "Claude aktarım metni" });
            summary.value = draft.suggested_context;
            const reviewed = h("input", { type: "checkbox" });
            const save = h("button", { type: "button", class: "primary", textContent: "Yeni Claude kaydı oluştur", disabled: true });
            let saving = false;
            const check = () => { save.disabled = saving || !reviewed.checked || !summary.value.trim() || new TextEncoder().encode(summary.value).length > 20000; };
            reviewed.addEventListener("change", check);
            summary.addEventListener("input", () => { reviewed.checked = false; check(); });
            save.addEventListener("click", async () => {
                if (!current(version) || save.disabled)
                    return;
                saving = true;
                busy(true);
                summary.readOnly = true;
                reviewed.disabled = true;
                check();
                try {
                    await fresh(version);
                    if (!current(version))
                        return;
                    await workspaceRequest({ action: "handoff_create", key, source_id: s.id, context: summary.value, confirmed: reviewed.checked, expected_preview: expectedPreview });
                    if (current(version))
                        reload();
                }
                catch (e) {
                    if (current(version)) {
                        if (guard)
                            deny(version, e);
                        else {
                            showError(msg, e);
                            saving = false;
                            busy(false);
                            summary.readOnly = false;
                            reviewed.disabled = false;
                            reviewed.checked = false;
                            check();
                        }
                    }
                }
            });
            body.replaceChildren(h("p", { class: "muted small session-path", textContent: "Çalışma dizini: " + draft.cwd }), h("p", { class: "muted small", textContent: "Copilot ile Claude farklı oturumlardır. Yerel kayıt önerisini düzenle, istersen Copilot’un özetini buraya yapıştır. Gizli bilgileri çıkar. Hangar bu metni hiçbir servise otomatik göndermez." }), summary, h("label", { class: "handoff-check" }, reviewed, h("span", { textContent: "Metni ve dizini gözden geçirdim; yeni bir Claude UUID’si oluşturulsun." })), save);
        }
        catch (e) {
            if (active(version))
                deny(version, e);
        }
        finally {
            if (current(version)) {
                working = false;
                button.disabled = unavailable();
            }
        }
    });
    panel.append(h("div", { class: "session-head" }, h("strong", { textContent: "Claude aktarım önizlemesi" }), cancel), h("p", { class: "muted small", textContent: "Yalnız yerel özet ve ayrı oturum kaydı hazırlanır. Claude’u açmak ve onaylı metni göndermek ayrı, manuel adımlardır." }), body, msg);
    return { button, panel, notice };
}
function savedHandoff(key, s, reload) {
    const data = s.handoff;
    if (!data)
        return null;
    const summary = h("textarea", { rows: 6, readOnly: true, ariaLabel: "Onaylanan aktarım metni" });
    summary.value = data.context;
    const copy = h("button", { type: "button", textContent: "Aktarım metnini kopyala" });
    const status = h("p", { class: "small", role: "status" });
    copy.addEventListener("click", async () => { try {
        if (!navigator.clipboard)
            throw new Error("Pano kullanılamıyor");
        await navigator.clipboard.writeText(data.context);
        status.textContent = "Kopyalandı. Claude terminaline kendin yapıştırıp gönder.";
    }
    catch {
        summary.focus();
        summary.select();
        status.textContent = "Metin seçildi. Ctrl+C ile kopyala.";
    } });
    const retry = h("button", { type: "button", textContent: "İlk açılışı yeniden hazırla" });
    retry.addEventListener("click", async () => {
        if (!confirm("Yalnızca Claude ilk açılışta başarısız olduysa, konuşma hiç oluşmadıysa ve önceki terminal kapalıysa kullan. Aynı yeni Claude UUID ile tekrar başlangıç hazırlansın mı?"))
            return;
        retry.disabled = true;
        try {
            await workspaceRequest({ action: "handoff_retry", key, id: s.id, external_id: s.external_id, confirmed: true });
            reload();
        }
        catch (e) {
            showError(status, e);
            retry.disabled = false;
        }
    });
    return h("details", { class: "session-handoff", open: !data.launched }, h("summary", { textContent: "Copilot · " + data.source_record_id + " üzerinden aktarım" }), h("p", { class: "muted small session-path", textContent: "Kaynak Copilot ID: " + data.source_external_id }), h("p", { class: "muted small", textContent: "Aşağıdaki onaylanmış yerel metni kopyala, Claude terminaline kendin yapıştır. Otomatik gönderim yapılmaz." }), summary, h("div", { class: "bar" }, copy, data.launched ? retry : null), status);
}
function sessionCard(key, s, reload, analysisReady = true, developmentGuard) {
    const shell = h("div", { class: "session-card" });
    const copilot = s.agent.toLowerCase().includes("copilot");
    const claude = !copilot && s.agent.toLowerCase().includes("claude");
    const launchable = (claude || copilot) && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(s.external_id);
    const provider = copilot ? "Copilot" : "Claude";
    const status = s.ended_at ? pill("Kayıt kapalı") : pill("Açık kayıt · canlı durum bilinmiyor", "indeterminate");
    const msg = h("div", { class: "small", role: "status" });
    const blocked = s.analysis_session?.stage === "development" && !analysisReady;
    const handoff = copilot ? copilotHandoffForm(key, s, reload, blocked || s.analysis_session?.stage === "development" && !developmentGuard, developmentGuard) : null;
    const resume = h("button", { type: "button", class: "primary", textContent: s.analysis_session?.stage === "analysis" ? "Analiz terminalini aç" : s.analysis_session?.stage === "development" ? "Development terminalini aç" : s.handoff ? "Claude’da aç" : s.cli_prepared === false ? "Yeni " + provider + " oturumu" : "Devam et", disabled: !launchable || blocked });
    const copy = h("button", { type: "button", textContent: "Oturum ID kopyala", disabled: !s.external_id });
    copy.addEventListener("click", () => { if (!navigator.clipboard) {
        msg.textContent = s.external_id;
        return;
    } void navigator.clipboard.writeText(s.external_id).then(() => { msg.textContent = "ID kopyalandı"; }, () => { msg.textContent = s.external_id; }); });
    resume.addEventListener("click", async () => {
        resume.disabled = true;
        try {
            const spec = await workspaceRequest({ action: "resume_info", key, id: s.id });
            msg.replaceChildren(h("div", { class: "mono", textContent: spec.cwd || "Çalışma dizini bilinmiyor. Aynı ID'yi aşağıdan orijinal klasörle bağlayın." }), h("pre", { class: "code", textContent: [spec.program, ...spec.args].join(" ") }), ...(spec.initial_prompt ? [h("p", { class: "muted small", textContent: "İlk açılış yönergesi: canlı sürüm başlangıç referansını doğrula." }), h("details", {}, h("summary", { textContent: "İlk açılış yönergesi (harici terminal için kopyalanabilir)" }), h("textarea", { readOnly: true, rows: 5, value: spec.initial_prompt, ariaLabel: "İlk açılış yönergesi" }))] : []));
            if (window.__TED_DESKTOP__ && spec.cwd) {
                msg.append(h("p", { textContent: "Hangar terminal panelinden oturumu açın." }));
                openNativeTerminal("/__ted_terminal?key=" + encodeURIComponent(key) + "&id=" + encodeURIComponent(s.id));
            }
            else if (spec.can_launch && confirm(spec.new_session ? "Aynı dizinde yeni, ayrılmış " + provider + " oturumu başlatılsın mı? Özet otomatik gönderilmez." : "Bu " + provider + " oturumu aynı çalışma dizininde bir terminalde açılsın mı? Yeni session oluşturulmaz.")) {
                const r = await workspaceRequest({ action: "resume", key, id: s.id, confirmed: true });
                if (r.launched) {
                    msg.append(h("p", { textContent: provider + " terminali açıldı." }));
                    if (spec.new_session)
                        reload();
                }
            }
        }
        catch (e) {
            showError(msg, e);
        }
        finally {
            resume.disabled = false;
        }
    });
    const close = h("button", { type: "button", textContent: "Kaydı kapat", disabled: !!s.ended_at });
    close.addEventListener("click", async () => { if (!confirm("Sadece Hangar oturum kaydı kapanır; sağlayıcı sohbeti silinmez veya durdurulmaz."))
        return; try {
        await workspaceRequest({ action: "session_end", key, id: s.id });
        reload();
    }
    catch (e) {
        showError(msg, e);
    } });
    shell.append(...compact([h("div", { class: "session-head" }, h("strong", { textContent: s.agent + " · " + s.id }), status),
        h("div", { class: "session-id mono", textContent: s.external_id || "Harici ID yok" }),
        h("div", { class: "meta" }, h("span", { textContent: "Son kayıt: " + (s.last_seen_at || s.ended_at || s.started_at).slice(0, 16).replace("T", " ") }), s.package && h("span", { textContent: "Paket " + s.package }), s.repo && h("span", { textContent: s.repo }), s.branch && h("span", { textContent: s.branch })),
        s.cwd ? h("p", { class: "muted small session-path", textContent: s.cwd }) : h("p", { class: "muted small", textContent: "Orijinal dizin kayıtlı değil (eski kayıt)." }),
        s.checkpoint ? h("p", { textContent: s.checkpoint }) : null, s.next_action ? h("p", { class: "session-next", textContent: "Sıradaki: " + s.next_action }) : null,
        s.note ? h("details", {}, h("summary", { textContent: "Eski oturum notu" }), h("p", { textContent: s.note })) : null,
        savedHandoff(key, s, reload),
        s.analysis_session?.source_record_id ? h("p", { class: "muted small", textContent: "Bağlı analiz oturumu: " + s.analysis_session.source_record_id }) : null,
        s.analysis_session ? analysisRetry(key, s, reload) : s.cli_prepared === true ? cliRetry(key, s, reload) : null,
        blocked ? h("p", { class: "muted small", textContent: "Güncel analizi onaylayana kadar development yeniden açılamaz." }) : null,
        h("div", { class: "bar" }, launchable ? resume : null, handoff?.button, copy, close, s.url && /^https?:\/\//i.test(s.url) ? h("a", { href: s.url, target: "_blank", rel: "noopener noreferrer", textContent: "Oturumu aç" }) : null), handoff?.panel, handoff?.notice, msg]));
    if (shellIsWorkspace()) {
        // The exact session identity and recovery controls remain inspectable, while
        // the primary terminal operation and any warning stay in the main flow.
        const tech = h("details", { class: "v3-disclosure" }, h("summary", { textContent: "Oturum kimliği ve kayıt işlemleri" }));
        const identity = Array.from(shell.querySelectorAll(":scope > .session-id, :scope > .meta"));
        for (const node of identity)
            tech.append(node);
        if (s.cwd) {
            const cwdInfo = shell.querySelector(":scope > .session-path");
            if (cwdInfo)
                tech.append(cwdInfo);
        }
        const recordActions = h("div", { class: "bar" }, copy, close);
        tech.append(recordActions);
        shell.insertBefore(tech, msg);
    }
    return shell;
}
const ANALYSIS_FIELDS = [
    ["problem", "Amaç / problem", "Neyi çözmemiz gerekiyor?"],
    ["requirements", "Gereksinimler / iş kuralları", "Kapsam, iş kuralları, kapsam dışı davranışlar"],
    ["acceptance_criteria", "Kabul kriterleri", "Doğrulanabilir beklenen sonuçlar ve senaryolar"],
    ["assumptions", "Varsayımlar", "Doğrulanması gereken varsayımlar"],
    ["open_questions", "Açık sorular", "Çözülemeyen ve karar gerektiren noktalar"],
    ["decisions_risks", "Kararlar / riskler", "Alınan kararlar, riskler ve bağımlılıklar"],
];
const emptyAnalysis = () => ({ revision: 0, draft: { problem: "", requirements: "", acceptance_criteria: "", assumptions: "", open_questions: "", decisions_risks: "" }, updated_at: null, approval: null });
function recordedAnalysisApproval(state) {
    const legacy = state.approval, same = state.same_session_approval;
    if ((legacy && same) || legacy?.same_session || (same && !same.same_session))
        return null;
    return legacy ?? same ?? null;
}
function analysisReady(state) {
    const a = recordedAnalysisApproval(state);
    return !!a && a.revision === state.revision && ANALYSIS_FIELDS.every(([k]) => a.draft[k] === state.draft[k]) &&
        !!state.draft.problem.trim() && !!state.draft.requirements.trim() && !!state.draft.acceptance_criteria.trim() &&
        (!state.draft.open_questions.trim() || a.accepted_questions && !!a.question_reason.trim());
}
function cliRetry(key, s, reload) {
    const msg = h("p", { class: "small", role: "status" });
    const button = h("button", { type: "button", textContent: "İlk açılışı yeniden hazırla" });
    button.addEventListener("click", async () => {
        if (!confirm("Yalnız ilk açılış başarısız olduysa, konuşma oluşmadıysa ve eski terminal kapalıysa kullan. Aynı UUID yeniden hazırlansın mı?"))
            return;
        button.disabled = true;
        try {
            await workspaceRequest({ action: "session_retry", key, id: s.id, external_id: s.external_id, confirmed: true });
            reload();
        }
        catch (e) {
            showError(msg, e);
            button.disabled = false;
        }
    });
    return h("div", { class: "bar" }, button, msg);
}
function providerPicker(label, choice = "claude") {
    const select = h("select", { ariaLabel: label }, h("option", { value: "claude", textContent: "Claude CLI" }), h("option", { value: "copilot", textContent: "Copilot CLI" }));
    select.value = choice;
    return select;
}
function analysisRetry(key, s, reload) {
    if (!s.analysis_session?.launched)
        return null;
    const msg = h("p", { class: "small", role: "status" });
    const button = h("button", { type: "button", textContent: "İlk açılışı yeniden hazırla" });
    button.addEventListener("click", async () => {
        if (!confirm("İlk CLI açılışı başarısız olduysa, konuşma hiç oluşmadıysa ve önceki terminal kapalıysa aynı UUID ile tekrar hazırlamak istiyor musun?"))
            return;
        button.disabled = true;
        try {
            await workspaceRequest({ action: "analysis_retry", key, id: s.id, external_id: s.external_id, confirmed: true });
            reload();
        }
        catch (e) {
            showError(msg, e);
            button.disabled = false;
        }
    });
    return h("div", { class: "bar" }, button, msg);
}
function analysisPrompt(key, stage, provider = "Claude", gate) {
    const preview = h("textarea", { rows: 7, readOnly: true, ariaLabel: stage === "analysis" ? provider + " analiz yönergesi" : "Onaylı development yönergesi", hidden: true });
    const msg = h("p", { class: "small", role: "status" });
    const prepare = h("button", { type: "button", textContent: stage === "analysis" ? "Analiz yönergesini göster" : "Onaylı özeti göster" });
    const copy = h("button", { type: "button", textContent: "Yönergeyi kopyala", disabled: true });
    const valid = (token) => !gate || (gate.allowed() && gate.generation() === token && prepare.isConnected);
    prepare.addEventListener("click", async () => {
        const token = gate?.generation();
        if (!valid(token))
            return;
        prepare.disabled = true;
        try {
            const info = await workspaceRequest({ action: "analysis_get", key });
            if (!valid(token))
                return;
            const text = stage === "analysis" ? info.analysis_prompt : info.development_prompt;
            if (!text)
                throw new Error(info.development_error || "Güncel analiz onayı yok; önce revizyonu onaylayın.");
            preview.value = text;
            preview.hidden = false;
            copy.disabled = false;
            msg.textContent = "Metni kontrol et, " + provider + " terminaline kendin yapıştır. Hangar otomatik göndermez.";
        }
        catch (e) {
            preview.value = "";
            preview.hidden = true;
            copy.disabled = true;
            showError(msg, e);
        }
        finally {
            prepare.disabled = false;
        }
    });
    copy.addEventListener("click", async () => {
        const token = gate?.generation();
        if (!valid(token))
            return;
        if (stage === "development") {
            try {
                const fresh = await workspaceRequest({ action: "analysis_get", key });
                if (!valid(token))
                    return;
                if (!fresh.development_prompt || fresh.development_prompt !== preview.value) {
                    preview.hidden = true;
                    preview.value = "";
                    copy.disabled = true;
                    msg.textContent = "Onaylı analiz değişti. Yönergeyi yeniden gösterip incele.";
                    return;
                }
            }
            catch (e) {
                showError(msg, e);
                return;
            }
        }
        if (!valid(token))
            return;
        try {
            if (!navigator.clipboard)
                throw new Error("Pano kullanılamıyor");
            await navigator.clipboard.writeText(preview.value);
            msg.textContent = "Kopyalandı. " + provider + " terminaline yapıştırıp kendin gönder.";
        }
        catch {
            preview.focus();
            preview.select();
            msg.textContent = "Metin seçildi, Ctrl+C ile kopyalayabilirsin.";
        }
    });
    return h("div", { class: "analysis-prompt" }, h("div", { class: "bar" }, prepare, copy), preview, msg);
}
// The native approval and analysis_get remain the authorities. The
// continuation button only previews/copies the approved instructions for the
// already bound analysis record; it never opens a process or sends input.
function sameBindingMatches(a, b) {
    return !!a && !!b && a.record_id === b.record_id && a.provider === b.provider && a.external_id === b.external_id &&
        a.cwd === b.cwd && a.canonical_cwd === b.canonical_cwd && (a.repo ?? "") === (b.repo ?? "") && (a.branch ?? "") === (b.branch ?? "");
}
function sameSessionPrompt(key, state, record, candidate, draftDigest, bindingDigest, blocked) {
    const provider = candidate.binding.provider === "copilot" ? "Copilot" : "Claude";
    const start = h("button", { type: "button", class: "primary", textContent: "Aynı oturumda development’a devam et" });
    const copy = h("button", { type: "button", textContent: "Yönergeyi kopyala", disabled: true });
    const preview = h("textarea", { rows: 7, readOnly: true, hidden: true, ariaLabel: "Onaylı development yönergesi" });
    const msg = h("p", { class: "small", role: "status" });
    let busy = false, generation = 0;
    const clear = (message) => { preview.hidden = true; preview.value = ""; copy.disabled = true; msg.textContent = message; };
    const refresh = () => {
        const unavailable = blocked();
        start.disabled = busy || unavailable;
        copy.disabled = busy || unavailable || preview.hidden;
        if (unavailable) {
            // Dirty→clean must not resurrect a request or preview previously invalidated.
            generation++;
            clear("Analiz veya hedef önizlemesi değişti. Güncel onayı yeniden doğrula.");
        }
    };
    const currentAction = (token) => token === generation && start.isConnected && !blocked();
    const fresh = async (token) => {
        if (!currentAction(token))
            throw new Error("Önce güncel analizi doğrula.");
        const info = await workspaceRequest({ action: "analysis_get", key });
        if (!currentAction(token))
            throw new Error("Onaylı yönerge isteği geçersizleşti. Yeniden gösterip incele.");
        const current = recordedAnalysisApproval(info.analysis);
        if (info.ready !== true || info.development_mode !== "same_session" || info.package_bindings_need_review !== false ||
            info.analysis.revision !== state.revision || info.draft_digest !== draftDigest || info.package_binding_digest !== bindingDigest ||
            !analysisReady(info.analysis) || current?.revision !== record.revision || current.reviewed_at !== record.reviewed_at ||
            current.accepted_questions !== record.accepted_questions || current.question_reason !== record.question_reason ||
            !sameBindingMatches(current?.same_session, record.same_session) ||
            info.same_session_candidate?.fingerprint !== candidate.fingerprint ||
            !sameBindingMatches(info.same_session_candidate?.binding, candidate.binding) || !info.development_prompt)
            throw new Error(info.development_error || "Onaylı analiz veya aynı oturum hedefi değişti. Analizi yenile ve yeniden incele.");
        return info.development_prompt;
    };
    start.addEventListener("click", async () => {
        if (busy || blocked())
            return;
        const token = generation;
        busy = true;
        clear("");
        refresh();
        try {
            const text = await fresh(token);
            if (!currentAction(token))
                return;
            preview.value = text;
            preview.hidden = false;
            msg.textContent = "Onaylı yönerge hazır. " + provider + " analiz terminalindeki aynı konuşmaya kendin yapıştırıp gönder; yeni oturum açılmaz.";
        }
        catch (e) {
            if (currentAction(token)) {
                clear("");
                showError(msg, e);
            }
        }
        finally {
            busy = false;
            refresh();
        }
    });
    copy.addEventListener("click", async () => {
        if (busy || blocked() || preview.hidden)
            return;
        const shown = preview.value, token = generation;
        busy = true;
        refresh();
        try {
            const text = await fresh(token);
            if (!currentAction(token))
                return;
            if (preview.hidden || preview.value !== shown || text !== shown) {
                clear("Onaylı yönerge değişti; yeniden gösterip incele.");
                return;
            }
            // OS clipboard is manual and cannot be retracted once dispatched;
            // never start it from an invalidated or read-behind preview.
            try {
                if (!navigator.clipboard)
                    throw new Error("Pano kullanılamıyor");
                await navigator.clipboard.writeText(shown);
                if (currentAction(token))
                    msg.textContent = "Kopyalandı. Özgün " + provider + " analiz terminaline kendin yapıştırıp gönder.";
            }
            catch {
                if (currentAction(token) && !preview.hidden && preview.value === shown) {
                    preview.focus();
                    preview.select();
                    msg.textContent = "Metin seçildi, Ctrl+C ile kopyala.";
                }
            }
        }
        catch (e) {
            if (currentAction(token)) {
                clear("");
                showError(msg, e);
            }
        }
        finally {
            busy = false;
            refresh();
        }
    });
    return { element: h("div", { class: "analysis-prompt" }, h("div", { class: "bar" }, start, copy), preview, msg), refresh };
}
// A post-approval *preview*, never a target-authority mutation. Existing
// approval modes cannot be reassigned safely until the durable writer fence
// can prove the old target has no pending/live/unknown dispatch. A prepared
// session's launched=false is not that proof (launch may precede its write).
function postApprovalTargetPreview(mode, sessions, ready, showCurrent = () => { }) {
    const selected = h("select", { ariaLabel: "Development hedefi önizlemesi" }, h("option", { value: "same_session", textContent: "Aynı analiz oturumu" + (mode === "same_session" ? " · onaylı hedef" : " · alternatif") }), h("option", { value: "new_session", textContent: "Ayrı development oturumu" + (mode === "new_session" ? " · onaylı hedef" : " · alternatif") }));
    selected.value = mode;
    const body = h("div", { class: "small", role: "status" });
    const render = () => {
        const choice = selected.value;
        const targets = sessions.filter(s => s.analysis_session?.stage === (choice === "same_session" ? "analysis" : "development"));
        const target = targets.length === 1 ? targets[0] : undefined;
        const alternative = choice !== mode;
        showCurrent(!alternative);
        const exact = target && target.cwd && (target.agent === "Claude" || target.agent === "Copilot") &&
            /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(target.external_id) &&
            sessions.filter(s => s.id === target.id).length === 1 && sessions.filter(s => s.external_id.toLowerCase() === target.external_id.toLowerCase()).length === 1;
        const status = alternative ? "Alternatif önizleme · onaylı hedef değişmedi" : ready ? "Mevcut onaylı hedef" : "Mevcut hedef · güncel doğrulama gerekli";
        body.replaceChildren(...compact([h("strong", { textContent: status }),
            h("p", { class: "muted small session-path", textContent: exact ? target.agent + " · " + target.id + " · " + target.external_id + " · " + target.cwd :
                    choice === "new_session" && targets.length === 0 ? "Ayrı development kaydı henüz yok; bu önizleme kayıt oluşturmaz." : "Özgün oturum kimliği/dizini doğrulanabilir kayıt olarak görünmüyor." }),
            alternative ? h("p", { class: "muted small", textContent: "Hedef değişikliği şu an bloke: önceki oturumun bekleyen, çalışan veya belirsiz yazıcısı olmadığı doğrulanmalı ve yeni hedef ayrıca yerel olarak onaylanmalı. Hazırlanmış görünen kayıt da bunu kanıtlamaz. Mevcut onay ve tüm oturum kayıtları korunuyor." }) : null,
            h("p", { class: "muted small", textContent: "Bu seçim yalnız önizlemedir; mevcut onay, terminal, yönerge ve kayıt değişmez. Kayıt, çalışan süreç veya geçmiş kanıtı değildir." })]));
    };
    selected.addEventListener("change", render);
    render();
    return h("div", { class: "analysis-review analysis-target-preview" }, h("label", {}, h("strong", { textContent: "Development hedefi · önizleme" }), selected), body);
}
const analysisViews = new Map();
function analysisPanel(key, work, reload, bindingPending = false, verifiedReady, developmentError, candidate, draftDigest, bindingDigest, invalidateReadiness = () => { }, contentReviewDigest) {
    const state = work.analysis ?? emptyAnalysis();
    const approved = analysisReady(state);
    const record = recordedAnalysisApproval(state);
    const approvalConflict = !!(state.approval || state.same_session_approval) && !record;
    const same = record?.same_session;
    const ready = !approvalConflict && approved && !bindingPending && (verifiedReady ?? !same);
    const source = work.sessions.find(s => s.analysis_session?.stage === "analysis");
    const development = work.sessions.find(s => s.analysis_session?.stage === "development");
    const content = state.content_approvals?.[(state.content_approvals?.length ?? 0) - 1];
    const deferredContent = !record && !development && !approvalConflict;
    const contentReady = deferredContent && !!content && !!contentReviewDigest && /^[0-9a-f]{64}$/.test(contentReviewDigest) && content.revision === state.revision && content.package_digest === bindingDigest && ANALYSIS_FIELDS.every(([k]) => content.draft[k] === state.draft[k]);
    const needsContent = deferredContent && !contentReady;
    const sourceProvider = source?.agent === "Copilot" ? "copilot" : source?.agent === "Claude" ? "claude" : null;
    const sameEligible = !!candidate && !!sourceProvider && candidate.binding.provider === sourceProvider && candidate.binding.record_id === source?.id && candidate.binding.external_id === source?.external_id && candidate.binding.cwd === source?.cwd && !!candidate.binding.canonical_cwd && (candidate.binding.repo ?? "") === (source?.repo ?? "") && (candidate.binding.branch ?? "") === (source?.branch ?? "") && !source?.ended_at && !source?.package && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(candidate.binding.external_id) && /^[0-9a-f]{64}$/.test(candidate.fingerprint);
    const msg = h("div", { class: "small", role: "status" });
    let draftDirty = () => false;
    let continuationStale = false;
    let continuationBlocked = () => false, refreshContinuation = () => { }, refreshDevelopmentHandoff = () => { };
    const refreshActions = () => { refreshContinuation(); refreshDevelopmentHandoff(); };
    const refresh = h("button", { type: "button", textContent: "Analizi yenile" });
    refresh.addEventListener("click", () => { if (draftDirty() && !confirm("Kaydedilmemiş analiz taslağı değişiklikleri var. Yenileyip bu değişiklikleri bırakmak istiyor musun?"))
        return; reload(true); });
    const section = h("section", { class: "analysis-workspace", ariaLabel: "Analiz ve development" }, h("div", { class: "session-head" }, h("h3", { textContent: "Analiz → Development" }), pill(ready ? "Onaylı · r" + state.revision : approved ? (bindingPending ? "Onaylı analiz · paket bağı bekliyor" : "Onaylı analiz · hedef doğrulanamadı") : contentReady ? "İçerik onaylı · hedef bekliyor" : source ? "Analiz · r" + state.revision : "Analiz bekliyor"), refresh), h("p", { class: "muted small", textContent: "Ayrı Jira analiz işi gerekmiyor. Seçtiğin ajanla iş kurallarını ve kabul kriterlerini birlikte çıkar; sonuçları burada inceleyip onayla." }), h("div", { class: "analysis-steps" }, h("span", { class: approved ? "analysis-step done" : "analysis-step active", textContent: "1  Analiz" }), h("span", { class: ready ? "analysis-step active" : "analysis-step", textContent: "2  Development" })));
    if (!source) {
        const paths = [...new Set(work.sessions.flatMap(s => s.cwd ? [s.cwd] : []))];
        const input = h("input", { type: "text", placeholder: "İsteğe bağlı: farklı yerel dizin (tam yol)", ariaLabel: "Analiz çalışma dizini", value: "" });
        const suggestions = h("datalist", { id: "analysis-cwd-" + key }, ...paths.map(p => h("option", { value: p })));
        input.setAttribute("list", suggestions.id);
        const provider = providerPicker("Analiz sağlayıcısı");
        const start = h("button", { type: "button", class: "primary", textContent: "Analizi başlat" });
        start.addEventListener("click", async () => {
            start.disabled = true;
            try {
                const cwd = input.value.trim();
                await workspaceRequest({ action: "analysis_start", key, provider: provider.value, ...(cwd ? { cwd } : {}) });
                reload();
            }
            catch (e) {
                showError(msg, e);
                start.disabled = false;
            }
        });
        section.append(h("div", { class: "bar analysis-start" }, provider, start, h("span", { class: "muted small", textContent: "Varsayılan: ayarlardaki ortak proje kökü; yoksa kayıtlı dizin veya Jira iş klasörü." })), h("details", {}, h("summary", { textContent: "Farklı çalışma dizini seç (isteğe bağlı)" }), input, suggestions));
    }
    else {
        const sourceLabel = source.agent + " analiz oturumu";
        const sourcePrompt = analysisPrompt(key, "analysis", source.agent), sourceCard = sessionCard(key, source, reload);
        if (shellIsWorkspace() && approved && !same)
            section.append(h("details", { class: "v3-disclosure" }, h("summary", { textContent: "Önceki " + sourceLabel }), sourcePrompt, sourceCard));
        else
            section.append(h("h4", { textContent: sourceLabel }), sourcePrompt, sourceCard);
    }
    if (source || work.analysis) {
        const fields = new Map();
        const labels = [];
        const view = analysisViews.get(key) ?? { step: 0 };
        analysisViews.set(key, view);
        const form = h("div", { class: "analysis-fields" });
        const steps = h("div", { class: "analysis-wizard-steps", ariaLabel: "Analiz adımları" });
        const stepInfo = h("span", { class: "muted small", ariaLive: "polite" });
        const saveStatus = h("span", { class: "analysis-save-status", role: "status", ariaLabel: "Analiz kayıt durumu" });
        let saving = false, remoteChanged = false;
        const copyLocal = h("button", { type: "button", textContent: "Yerel taslağı kopyala" });
        const localExport = h("textarea", { rows: 8, readOnly: true, hidden: true, ariaLabel: "Kaydedilmemiş yerel taslak kopyası" });
        const conflictActions = h("div", { class: "analysis-conflict-actions", hidden: true }, h("p", { class: "muted small", textContent: "Yenilemeden önce kendi düzenlemelerini kopyalayabilir, güncel taslakla karşılaştırabilirsin." }), copyLocal, localExport);
        const prev = h("button", { type: "button", textContent: "Önceki adım" });
        const next = h("button", { type: "button", class: "primary", textContent: "Sonraki adım" });
        const stepBtns = [];
        for (const [k, label, hint] of ANALYSIS_FIELDS) {
            const input = h("textarea", { rows: 10, placeholder: hint, ariaLabel: label, maxLength: 12000 });
            input.value = state.draft[k];
            fields.set(k, input);
            const row = h("label", {}, h("span", { textContent: label + (["problem", "requirements", "acceptance_criteria"].includes(k) ? " *" : "") }), h("small", { class: "muted analysis-field-hint", textContent: hint }), input);
            labels.push(row);
            form.append(row);
            const index = labels.length - 1;
            const stepButton = h("button", { type: "button", class: "analysis-wizard-step", textContent: (index + 1) + ". " + label, ariaLabel: "Adım " + (index + 1) + ": " + label });
            stepButton.addEventListener("click", () => { if (!saving) {
                view.step = index;
                renderStep();
            } });
            steps.append(stepButton);
            stepBtns.push(stepButton);
        }
        const details = h("details", { class: "analysis-draft", open: !ready }, h("summary", {}, h("span", { textContent: "Analiz taslağı · r" + state.revision }), saveStatus), h("p", { class: "muted small", textContent: "Adımları tek tek incele. MCP ile kaydedilen taslak otomatik güncellenir; kendi kaydedilmemiş düzenlemelerin korunur." }), steps, stepInfo, form);
        const save = h("button", { type: "button", class: "analysis-save-button primary", textContent: "Analizi kaydet", disabled: true });
        const review = h("input", { type: "checkbox", ariaLabel: "Güncel analizi inceledim" });
        const accept = h("input", { type: "checkbox", ariaLabel: "Açık soruları kabul et" });
        const reason = h("textarea", { rows: 2, maxLength: 4000, ariaLabel: "Açık sorularla devam etme gerekçesi", placeholder: "Hangi riskle/varsayımla devam ediyoruz?" });
        if (contentReady && content) {
            accept.checked = content.accepted_questions;
            accept.disabled = true;
            reason.value = content.question_reason;
            reason.readOnly = true;
        }
        const questionReview = h("div", { class: "analysis-questions" }, h("label", { class: "handoff-check" }, accept, h("span", { textContent: "Açık sorularla devam etmeyi bilinçli kabul ediyorum." })), reason);
        const devProvider = providerPicker("Development sağlayıcısı", same?.provider ?? ((development ?? source)?.agent.toLowerCase().includes("copilot") ? "copilot" : "claude"));
        const lockedMode = same ? "same_session" : development ? "new_session" : null;
        devProvider.disabled = lockedMode !== null;
        const sameOption = h("option", { value: "same_session", textContent: "Aynı analiz oturumunda devam et" });
        const newOption = h("option", { value: "new_session", textContent: "Yeni development oturumu" });
        const devMode = h("select", { ariaLabel: "Development oturum seçimi" }, sameOption, newOption);
        devMode.value = lockedMode ?? (sameEligible ? "same_session" : "new_session");
        devMode.disabled = lockedMode !== null;
        devProvider.hidden = needsContent;
        devMode.hidden = needsContent;
        const modeHint = h("p", { class: "muted small session-path", role: "status" });
        modeHint.hidden = needsContent;
        const syncDevMode = () => {
            const canSame = sameEligible && devProvider.value === sourceProvider;
            sameOption.disabled = !canSame && !same;
            if (!lockedMode && !canSame)
                devMode.value = "new_session";
            modeHint.textContent = devMode.value === "same_session" ? (candidate && sameEligible ? "Özgün analiz hedefi: " + candidate.binding.record_id + " · " + candidate.binding.external_id + " · " + candidate.binding.cwd + " · Kanonik: " + candidate.binding.canonical_cwd + ". Yalnız onaylı metni mevcut terminale sen gönderirsin; yeni oturum açılmaz." : "Aynı analiz oturumu hedefi doğrulanamadı; Analizi yenile ile kontrol et.") : "Özgün analiz dizininde ayrı UUID hazırlanır; sağlayıcı farklıysa bu seçenek zorunludur.";
        };
        const approve = h("button", { type: "button", class: "primary", textContent: "Development’a geç", disabled: true });
        const hint = h("p", { class: "muted small", role: "status" });
        const draftValue = () => Object.fromEntries([...fields].map(([k, f]) => [k, f.value]));
        const dirty = () => ANALYSIS_FIELDS.some(([k]) => draftValue()[k] !== state.draft[k]);
        draftDirty = dirty;
        continuationBlocked = () => saving || remoteChanged || dirty() || continuationStale;
        copyLocal.addEventListener("click", async () => {
            const draft = draftValue();
            localExport.value = ANALYSIS_FIELDS.map(([key, label]) => label + ":\n" + draft[key]).join("\n\n");
            localExport.hidden = false;
            try {
                if (!navigator.clipboard)
                    throw new Error("Pano kullanılamıyor");
                await navigator.clipboard.writeText(localExport.value);
                msg.textContent = "Yerel taslak kopyalandı. Güncel revizyonu yenileyip karşılaştırabilirsin.";
            }
            catch {
                localExport.focus();
                localExport.select();
                msg.textContent = "Yerel taslak seçildi. Ctrl+C ile kopyalayıp saklayabilirsin.";
            }
        });
        function renderStep() {
            const draft = draftValue();
            labels.forEach((label, i) => label.hidden = i !== view.step);
            stepBtns.forEach((b, i) => {
                const [k, label] = ANALYSIS_FIELDS[i];
                const filled = !!draft[k].trim();
                b.textContent = (filled ? "✓ " : "") + (i + 1) + ". " + label;
                b.classList.toggle("active", i === view.step);
                b.disabled = saving;
                if (i === view.step)
                    b.setAttribute("aria-current", "step");
                else
                    b.removeAttribute("aria-current");
            });
            const filled = ANALYSIS_FIELDS.filter(([k]) => draft[k].trim()).length;
            stepInfo.textContent = "Adım " + (view.step + 1) + "/" + labels.length + " · " + filled + "/" + labels.length + " dolu";
            prev.disabled = saving || view.step === 0;
            next.disabled = saving || view.step === labels.length - 1;
            next.textContent = dirty() && !remoteChanged ? "Kaydet ve ilerle" : "Sonraki adım";
        }
        prev.addEventListener("click", () => { if (!saving && view.step > 0) {
            view.step--;
            renderStep();
        } });
        const saveDraft = async (nextStep) => {
            if (saving || remoteChanged || !dirty())
                return;
            const submitted = draftValue();
            saving = true;
            update();
            try {
                const saved = await workspaceRequest({ action: "analysis_save", key, expected_revision: state.revision, draft: submitted });
                if (!saved.analysis || saved.analysis.revision !== state.revision + 1 || ANALYSIS_FIELDS.some(([k]) => saved.analysis.draft[k] !== submitted[k]))
                    throw new Error("Kaydetme yanıtı doğrulanamadı; yerel taslağı saklayıp Analizi yenile ile kontrol et.");
                if (!section.isConnected)
                    return;
                if (nextStep !== undefined)
                    view.step = nextStep;
                // The acknowledged write is authoritative: show the new revision without
                // waiting for the additional workspace GET. A later GET failure cannot
                // leave controls locked or resurrect the previous approval.
                section.replaceWith(analysisPanel(key, saved, reload, bindingPending, undefined, undefined, candidate, undefined, undefined, invalidateReadiness));
                reload();
            }
            catch (e) {
                if (section.isConnected)
                    showError(msg, e);
            }
            finally {
                saving = false;
                if (section.isConnected)
                    update();
            }
        };
        next.addEventListener("click", () => { if (!saving && view.step < labels.length - 1) {
            if (dirty() && !remoteChanged)
                void saveDraft(view.step + 1);
            else {
                view.step++;
                renderStep();
            }
        } });
        const update = () => {
            const draft = draftValue(), changed = dirty(), hasQuestions = !!draft.open_questions.trim(), required = !!draft.problem.trim() && !!draft.requirements.trim() && !!draft.acceptance_criteria.trim();
            const wasBlocked = section.dataset.readinessBlocked === "true";
            section.dataset.dirty = String(changed);
            section.dataset.readinessBlocked = String(changed || saving || remoteChanged);
            if (wasBlocked || changed || saving || remoteChanged)
                invalidateReadiness("Analiz düzenleme durumu değişti; önceki gözlem kaldırıldı. Güncel kapsamı yeniden oku.");
            const persisted = state.revision > 0;
            saveStatus.dataset.state = saving ? "saving" : remoteChanged ? "conflict" : changed ? "dirty" : persisted ? "saved" : "empty";
            saveStatus.textContent = saving ? "Kaydediliyor…" : remoteChanged ? "Ajan güncelledi · yerel taslak kaydedilmedi" : changed ? "Kaydedilmemiş değişiklikler" : persisted ? "✓ Kaydedildi · r" + state.revision : "Henüz kaydedilmedi";
            save.textContent = saving ? "Kaydediliyor…" : !changed && persisted ? "Kaydedildi" : "Analizi kaydet";
            save.dataset.state = saveStatus.dataset.state;
            save.classList.toggle("primary", changed && !remoteChanged && !saving);
            save.disabled = saving || remoteChanged || !changed;
            refresh.disabled = saving;
            for (const field of fields.values())
                field.readOnly = saving;
            conflictActions.hidden = !remoteChanged;
            if (!remoteChanged)
                localExport.hidden = true;
            questionReview.hidden = !hasQuestions;
            syncDevMode();
            approve.textContent = needsContent ? "Analiz içeriğini onayla" : devMode.value === "same_session" ? "Aynı oturumda development’a geç" : "Yeni development oturumu onayla";
            refreshActions();
            approve.disabled = !draftDigest || !bindingDigest || !window.__TAURI__?.core?.invoke || approvalConflict || saving || remoteChanged || !source || changed || approved || !required || !review.checked || (!needsContent && devMode.value === "same_session" && !sameEligible) || (hasQuestions && (!accept.checked || !reason.value.trim()));
            hint.textContent = !window.__TAURI__?.core?.invoke ? "Development onayı yalnız Hangar masaüstünün yerel onay penceresinde verilir." : approvalConflict ? "Çelişkili analiz onay kayıtları; development bloke." : changed ? "Onaylamadan önce değişiklikleri kaydet." : !required ? "Amaç, gereksinimler ve kabul kriterleri gerekli." : approved ? (bindingPending ? "Analiz onayı korundu; paket bağlarını yeniden incele." : "Bu revizyon onaylandı.") : needsContent ? "Güncel analizi onayla; development hedefini sonraki adımda seçebilirsin." : contentReady ? "Analiz içeriği onaylandı. Aynı veya ayrı development hedefini ayrıca inceleyip onayla." : "Development’a geçmeden önce güncel taslağı incele.";
            renderStep();
        };
        for (const field of fields.values())
            field.addEventListener("input", () => { review.checked = false; if (!contentReady)
                accept.checked = false; update(); });
        review.addEventListener("change", update);
        accept.addEventListener("change", update);
        reason.addEventListener("input", update);
        devProvider.addEventListener("change", () => { if (!lockedMode)
            devMode.value = devProvider.value === sourceProvider && sameEligible ? "same_session" : "new_session"; review.checked = false; update(); });
        devMode.addEventListener("change", () => { review.checked = false; update(); });
        save.addEventListener("click", () => void saveDraft());
        approve.addEventListener("click", async () => {
            approve.disabled = true;
            try {
                const invoke = window.__TAURI__?.core?.invoke;
                if (!invoke || !draftDigest || !bindingDigest || !review.checked)
                    throw new Error("Onay için güncel taslağı Hangar masaüstünde incele.");
                const questions = !!state.draft.open_questions.trim();
                const common = { expected_revision: state.revision, expected_draft_digest: draftDigest, expected_package_digest: bindingDigest, accept_questions: questions && accept.checked, question_reason: questions ? reason.value : "" };
                msg.textContent = "Yerel onay penceresinde r" + state.revision + " taslak özetini doğrula: " + draftDigest;
                if (needsContent)
                    await invoke("analysis_approve_content_native", { key, review: common });
                else {
                    const exact = { ...common, expected_content_digest: contentReady ? contentReviewDigest : null, expected_same_session: devMode.value === "same_session" && candidate ? candidate.fingerprint : null, provider: devProvider.value, mode: devMode.value };
                    await invoke("analysis_approve_native", { key, review: exact });
                }
                reload();
            }
            catch (e) {
                showError(msg, e);
                update();
            }
        });
        details.append(conflictActions, h("div", { class: "bar analysis-wizard-controls" }, prev, next, h("span", { class: "analysis-action-spacer" }), save));
        section.append(details);
        if (record) {
            section.append(h("div", { class: "analysis-review-summary" }, h("strong", { textContent: (approved ? "Onaylı analiz" : "Önceki onay · geçersiz") + " · r" + record.revision }), h("p", { class: "muted small", textContent: record.reviewed_at }), record.accepted_questions ? h("p", { textContent: "Açık soru kabul gerekçesi: " + record.question_reason }) : null));
        }
        if (contentReady && content)
            section.append(h("div", { class: "analysis-review-summary" }, h("strong", { textContent: "Onaylı analiz içeriği · r" + content.revision }), h("p", { class: "muted small", textContent: "Development hedefi henüz seçilmedi. " + content.reviewed_at })));
        if (!approved)
            section.append(h("div", { class: "analysis-review" }, h("label", { class: "handoff-check" }, review, h("span", { textContent: "Bu kaydedilmiş revizyonu, iş kurallarını ve kabul kriterlerini inceledim." })), questionReview, hint, devProvider, devMode, modeHint, approve, h("p", { class: "muted small", textContent: needsContent ? "Bu işlem yalnız analiz içeriğini onaylar. Hedef, terminal, development yönergesi veya Jira işlemi oluşturmaz." : "Bu işlem yalnız yerel onay ve seçilen development kaydını hazırlar; Jira geçişi, terminal başlatma veya otomatik gönderim yapmaz." })));
        update();
        // Local MCP saves can happen as the user chats. Never overwrite unsaved form input.
        const poll = async () => {
            if (!section.isConnected)
                return;
            if (saving || section.closest("[hidden]")) {
                window.setTimeout(() => void poll(), 4500);
                return;
            }
            try {
                const live = await workspaceRequest({ action: "analysis_get", key });
                if (!section.isConnected)
                    return;
                if (!saving && (live.analysis.revision !== state.revision || (live.draft_digest ?? null) !== (draftDigest ?? null) || (live.content_review_digest ?? null) !== (contentReviewDigest ?? null) || (live.package_binding_digest ?? null) !== (bindingDigest ?? null) || live.ready !== ready || live.development_error !== developmentError && !!(live.development_error || developmentError) || JSON.stringify(recordedAnalysisApproval(live.analysis)) !== JSON.stringify(record) || (!!(live.analysis.approval || live.analysis.same_session_approval) && !recordedAnalysisApproval(live.analysis)) !== approvalConflict || (live.same_session_candidate?.fingerprint ?? null) !== (candidate?.fingerprint ?? null) || (development && !same && (live.development_mode !== "new_session" || live.package_bindings_need_review !== bindingPending)) || (same && (live.development_mode !== "same_session" || live.package_bindings_need_review !== bindingPending || ((!!live.same_session_candidate || !!candidate) && !sameBindingMatches(live.same_session_candidate?.binding, candidate?.binding)))))) {
                    // Invalidate immediately even on a clean form, before asynchronous
                    // reload. A failed reload must not revive this old panel or request.
                    continuationStale = true;
                    refreshActions();
                    if (draftDirty()) {
                        remoteChanged = true;
                        msg.textContent = "Ajan taslağı güncelledi. Kaydedilmemiş düzenlemelerin korunuyor; değerlendirmek için Analizi yenile.";
                        update();
                    }
                    else {
                        reload();
                        return;
                    }
                }
            }
            catch {
                if (development?.agent === "Copilot") {
                    continuationStale = true;
                    refreshDevelopmentHandoff();
                }
            }
            window.setTimeout(() => void poll(), 4500);
        };
        window.setTimeout(() => void poll(), 4500);
    }
    if (bindingPending)
        section.append(h("p", { class: "muted small", textContent: "Paket bağları eksik, belirsiz veya değişti. İş planı ve paketler bölümünde her development paketi için servis, benzersiz alt görev ve alt görev anahtarını içeren branch tamamlanıp onaylanmadan development açılamaz." }));
    if (same) {
        const continuation = h("section", { class: "analysis-continuation" }, h("h4", { textContent: "Aynı analiz oturumunda development" }), h("p", { class: "muted small session-path", textContent: "Onay hedefi: " + same.provider + " · " + same.record_id + " · " + same.external_id + " · " + same.cwd + " · " + same.canonical_cwd }), h("p", { class: "muted small", textContent: "Onaylı geliştirme yönergesini göster/kopyala, aynı açık analiz terminalinde devam et. Hangar terminal açmaz veya metni otomatik göndermez; oturumun açık olduğu ve sohbet geçmişi doğrulanmış sayılmaz." }));
        const currentActions = h("div", {});
        if (approved && record)
            continuation.append(postApprovalTargetPreview("same_session", work.sessions, ready && verifiedReady === true, current => { currentActions.hidden = !current; refreshContinuation(); }));
        continuation.append(currentActions);
        if (ready && verifiedReady === true && record && candidate && sameEligible && sameBindingMatches(same, candidate.binding) && draftDigest && bindingDigest && /^[0-9a-f]{64}$/.test(draftDigest) && /^[0-9a-f]{64}$/.test(bindingDigest)) {
            const action = sameSessionPrompt(key, state, record, candidate, draftDigest, bindingDigest, () => continuationBlocked() || currentActions.hidden);
            refreshContinuation = action.refresh;
            currentActions.append(action.element);
            refreshContinuation();
        }
        else
            currentActions.append(h("p", { class: "muted small", textContent: developmentError || (bindingPending ? "Paket bağlarını yeniden incele." : "Development yönergesi için güncel analiz ve özgün oturum hedefini doğrula.") + " Analiz kaydı korunur." }));
        // Keep this explicit continuation next to the original analysis session,
        // before the optionally collapsed analysis draft, not below all six fields.
        const draft = section.querySelector(".analysis-draft");
        section.insertBefore(continuation, draft);
    }
    else if (development) {
        section.append(h("h4", { textContent: development.agent + " development oturumu" }));
        const currentActions = h("div", {});
        let previewGeneration = 0;
        if (approved && record)
            section.append(postApprovalTargetPreview("new_session", work.sessions, ready && verifiedReady === true, current => { if (currentActions.hidden === current)
                previewGeneration++; currentActions.hidden = !current; }));
        if (ready)
            currentActions.append(analysisPrompt(key, "development", development.agent, { generation: () => previewGeneration, allowed: () => !currentActions.hidden }));
        const expectedSource = development;
        const sourceMatches = (sessions) => {
            const matches = sessions.filter(s => s.analysis_session?.stage === "development");
            if (matches.length !== 1 || sessions.filter(s => s.id === expectedSource.id).length !== 1)
                return false;
            const s = matches[0];
            return s.id === expectedSource.id && s.agent === expectedSource.agent && s.external_id === expectedSource.external_id && s.cwd === expectedSource.cwd && s.repo === expectedSource.repo && s.branch === expectedSource.branch && s.package === expectedSource.package && s.ended_at === expectedSource.ended_at && s.analysis_session?.source_record_id === expectedSource.analysis_session?.source_record_id;
        };
        const approvalMatches = (observed) => {
            const a = recordedAnalysisApproval(observed);
            return !!record && !!a && !a.same_session && analysisReady(observed) && observed.revision === state.revision && a.revision === record.revision && a.reviewed_at === record.reviewed_at && a.accepted_questions === record.accepted_questions && a.question_reason === record.question_reason && ANALYSIS_FIELDS.every(([k]) => observed.draft[k] === state.draft[k] && a.draft[k] === record.draft[k]);
        };
        const guard = { blocked: () => !ready || verifiedReady !== true || !record || !draftDigest || !bindingDigest || !(/^[0-9a-f]{64}$/.test(draftDigest) && /^[0-9a-f]{64}$/.test(bindingDigest)) || !sourceMatches(work.sessions) || development.agent !== "Copilot" || !development.cwd || !(/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(development.external_id)) || continuationBlocked(),
            subscribe: refresh => { refreshDevelopmentHandoff = refresh; },
            verify: async (current) => {
                // Exact sequential local observations, NOT an atomic backend reservation.
                // Never dispatch from a stale/dirty or replaced UI generation.
                const info = await workspaceRequest({ action: "analysis_get", key });
                if (!current() || info.ready !== true || info.development_mode !== "new_session" || info.package_bindings_need_review !== false || info.draft_digest !== draftDigest || info.package_binding_digest !== bindingDigest || !approvalMatches(info.analysis))
                    throw new Error(info.development_error || "Güncel development onayı veya paket bağı değişti.");
                const observed = await api(`/work/${encodeURIComponent(key)}`);
                if (!current() || observed.development_ready !== true || observed.package_bindings_need_review !== false || observed.draft_digest !== draftDigest || observed.package_binding_digest !== bindingDigest || !observed.work.analysis || !approvalMatches(observed.work.analysis) || !sourceMatches(observed.work.sessions))
                    throw new Error("Development onayı, paket bağı veya kaynak oturum değişti.");
            } };
        currentActions.append(sessionCard(key, development, reload, ready, guard));
        section.append(currentActions);
    }
    else if (approved && record) {
        section.append(postApprovalTargetPreview("new_session", work.sessions, false));
    }
    section.append(msg);
    return section;
}
// A work box is the lifetime of one issue tab; WeakMap avoids accumulating
// listeners when analysis/work are re-rendered independently.
const workReadinessInvalidators = new WeakMap();
const workspacePackageRefreshGeneration = new WeakMap();
const PACKAGE_STATUSES = [["todo", "Yapılacak"], ["doing", "Sürüyor"], ["done", "Bitti"], ["blocked", "Engelli"]];
/// Plan, work packages and agent sessions of a story (recorded with `ted work ...`).
async function drawWork(key, box, analysisBox, summary, discardAnalysisDraft = false, refreshPackages) {
    const reload = (discardDraft = false) => drawWork(key, box, analysisBox, summary, discardDraft, refreshPackages);
    const generation = (workspacePackageRefreshGeneration.get(box) ?? 0) + 1;
    if (refreshPackages)
        workspacePackageRefreshGeneration.set(box, generation);
    const currentPackageRead = () => !refreshPackages || workspacePackageRefreshGeneration.get(box) === generation;
    refreshPackages?.(null);
    const invalidateReadiness = (message, hard = false) => workReadinessInvalidators.get(box)?.(message, hard);
    invalidateReadiness("İş kaydı yenileniyor.", true);
    try {
        const state = await api(`/work/${encodeURIComponent(key)}`);
        const { work, plan, events, draft_digest: draftDigest, content_review_digest: contentReviewDigest, package_binding_digest: bindingDigest, package_bindings_need_review: bindingPending, development_ready, development_error, same_session_candidate } = state;
        if (!box.isConnected || !currentPackageRead())
            return;
        // A session refresh must not replace edits in the other visible section.
        if (discardAnalysisDraft || !analysisBox.querySelector("[data-dirty=true]")) {
            analysisBox.replaceChildren(analysisPanel(key, work, discard => void reload(discard), !!bindingPending, development_ready, development_error, same_session_candidate, draftDigest, bindingDigest, invalidateReadiness, contentReviewDigest));
        }
        const readiness = bindingPending ? "Paket bağları inceleme bekliyor" : work.analysis ? analysisReady(work.analysis) ? (development_ready === false ? "Onaylı analiz · hedef doğrulanamadı" : "Onaylı analiz") : "Analiz sürüyor" : "Analiz bekliyor";
        const sessionCount = work.sessions.length;
        const latestSession = [...work.sessions].reverse().find(s => !s.ended_at && s.next_action?.trim());
        const resumeLatest = h("button", { type: "button", class: "primary", textContent: "Oturumları aç" });
        resumeLatest.addEventListener("click", () => box.parentElement?.querySelector('[role=tab][aria-controls="' + box.id + '"]')?.click());
        const renderV3PackageSummary = () => {
            const blocked = work.packages.filter(p => p.status === "blocked");
            const todo = work.packages.filter(p => p.status === "todo").length;
            const doing = work.packages.filter(p => p.status === "doing").length;
            const done = work.packages.filter(p => p.status === "done").length;
            const unknown = work.packages.length - blocked.length - todo - doing - done;
            const counts = [todo ? todo + " yapılacak" : "", doing ? doing + " sürüyor" : "", done ? done + " bitti" : "", blocked.length ? blocked.length + " paket engelli" : "", unknown ? unknown + " durumu bilinmiyor" : ""].filter(Boolean).join(" · ");
            const allBlocked = work.packages.length > 0 && blocked.length === work.packages.length;
            const rows = work.packages.map(p => h("div", { class: "v3-package-row", role: "group", tabIndex: -1, ariaLabel: "Paket " + p.id + " · " + p.title }, h("strong", { textContent: p.title }), h("span", { class: "muted small", textContent: [p.repo, p.branch].filter(Boolean).join(" · ") || "Repo / branch kayıtlı değil" }), pill(PACKAGE_STATUSES.find(([status]) => status === p.status)?.[1] ?? "Bilinmiyor", p.status === "blocked" ? "blocked" : p.status === "done" ? "done" : ""), p.note ? h("p", { class: "v3-package-note " + (p.status === "blocked" ? "warn" : "muted small"), textContent: p.note }) : null));
            const packages = h("details", { class: "v3-disclosure", open: summary.querySelector("details.v3-disclosure")?.open ?? false }, h("summary", { textContent: `İş paketleri (${work.packages.length})` }), ...rows);
            summary.replaceChildren(h("section", { class: "v3-work-checks", ariaLabel: "Yerel çalışma kaydı" }, h("div", { class: "v3-check-row" }, h("strong", { textContent: "Refinement" }), h("span", { class: bindingPending ? "warn" : "", textContent: readiness })), h("div", { class: "v3-check-row" }, h("strong", { textContent: "İş paketleri" }), h("span", { textContent: `${work.packages.length} kayıt${counts ? " · " + counts : ""}` })), h("p", { class: "muted small", textContent: "Paket durumları yerel kayıt; development hazırlığı veya çalıştırma yetkisi değildir." }), h("div", { class: "v3-check-row" }, h("strong", { textContent: "Oturumlar" }), h("span", { textContent: `${sessionCount} kayıt` }), sessionCount ? resumeLatest : null), latestSession ? h("p", { class: "v3-next-record", textContent: "Sonraki adım (" + latestSession.agent + " kaydı): " + latestSession.next_action }) : null, development_error ? h("p", { class: "warn", role: "status", textContent: development_error }) : null, ...blocked.map(p => h("p", { class: "warn", textContent: "Engelli paket: " + p.title + (p.note ? " · " + p.note : "") }))), packages);
            refreshPackages?.({ counts, allBlocked, needsInspection: unknown > 0 && todo + doing === 0, inspect: () => {
                    if (!packages.isConnected)
                        return;
                    packages.open = true;
                    const index = work.packages.findIndex(p => allBlocked ? p.status === "blocked" : !PACKAGE_STATUSES.some(([status]) => status === p.status));
                    (rows[index] ?? packages.querySelector("summary"))?.focus();
                } });
            resumeLatest.classList.remove("primary");
        };
        if (shellIsWorkspace())
            renderV3PackageSummary();
        else
            summary.replaceChildren(latestSession ? h("div", { class: "issue-next-action" }, h("strong", { textContent: "Sıradaki adım" }), h("span", { textContent: latestSession.next_action ?? "" }), h("span", { class: "muted small", textContent: "· " + latestSession.agent + " kaydı" })) : h("div", { class: "issue-next-action muted" }, h("strong", { textContent: "Sıradaki adım" }), h("span", { textContent: "Yerel kayıtta belirtilmedi." })), h("div", { class: "issue-summary-line" }, pill(readiness), h("span", { textContent: `${work.packages.length} iş paketi · ${sessionCount} oturum kaydı` }), sessionCount ? resumeLatest : null), ...(work.packages.length ? [h("table", { class: "issue-package-table" }, h("thead", {}, h("tr", {}, ...["Paket / repo", "Branch", "Durum", "PR"].map(textContent => h("th", { textContent })))), h("tbody", {}, ...work.packages.map(p => h("tr", {}, h("td", {}, h("b", { textContent: p.title }), h("div", { class: "muted small", textContent: p.repo || "Repo kayıtlı değil" })), h("td", { class: "mono", textContent: p.branch || "—" }), h("td", {}, pill(PACKAGE_STATUSES.find(([status]) => status === p.status)?.[1] ?? p.status, p.status === "done" ? "done" : "")), h("td", {}, p.pr_url && /^https?:\/\//i.test(p.pr_url) ? h("a", { href: p.pr_url, target: "_blank", rel: "noopener noreferrer", textContent: "PR" }) : "—")))))] : []));
        let pendingStatusWrites = 0, statusWriteFailed = false;
        const msg = h("div");
        const note = h("input", { type: "text", placeholder: "Not ekle…", ariaLabel: "Not" });
        const addNote = h("button", { type: "button", textContent: "Ekle" });
        addNote.addEventListener("click", async () => {
            if (!note.value.trim())
                return;
            addNote.disabled = true;
            try {
                await api(`/work/${encodeURIComponent(key)}/notes`, { method: "POST", body: JSON.stringify({ text: note.value }) });
                await reload();
            }
            catch (e) {
                showError(msg, e);
                addNote.disabled = false;
            }
        });
        const sid = h("input", { type: "text", placeholder: "Claude session UUID", ariaLabel: "Claude session UUID" });
        const cwd = h("input", { type: "text", placeholder: "Orijinal çalışma dizini (tam yol)", ariaLabel: "Orijinal çalışma dizini" });
        const attach = h("button", { type: "button", textContent: "Oturumu bağla", class: "primary" });
        attach.addEventListener("click", async () => {
            attach.disabled = true;
            try {
                await workspaceRequest({ action: "session_attach", key, external_id: sid.value.trim(), cwd: cwd.value.trim() });
                await reload();
            }
            catch (e) {
                showError(msg, e);
                attach.disabled = false;
            }
        });
        const copilotId = h("input", { type: "text", placeholder: "Copilot session ID", ariaLabel: "Copilot session ID" });
        const copilotCwd = h("input", { type: "text", placeholder: "Orijinal çalışma dizini (tam yol)", ariaLabel: "Copilot çalışma dizini" });
        const copilotAttach = h("button", { type: "button", textContent: "Copilot oturumunu bağla" });
        copilotAttach.addEventListener("click", async () => {
            copilotAttach.disabled = true;
            try {
                await workspaceRequest({ action: "copilot_attach", key, external_id: copilotId.value.trim(), cwd: copilotCwd.value.trim() });
                await reload();
            }
            catch (e) {
                showError(msg, e);
                copilotAttach.disabled = false;
            }
        });
        const sessionProvider = providerPicker("Yeni oturum sağlayıcısı");
        const newCwd = h("input", { type: "text", placeholder: "Farklı çalışma dizini (isteğe bağlı)", ariaLabel: "Yeni oturum çalışma dizini" });
        const prepareSession = h("button", { type: "button", textContent: "Yeni CLI oturumu hazırla" });
        prepareSession.addEventListener("click", async () => {
            prepareSession.disabled = true;
            try {
                const cwd = newCwd.value.trim();
                await workspaceRequest({ action: "session_prepare", key, provider: sessionProvider.value, ...(cwd ? { cwd } : {}) });
                await reload();
            }
            catch (e) {
                showError(msg, e);
                prepareSession.disabled = false;
            }
        });
        const sessions = h("section", { class: "session-section" }, h("div", { class: "session-head" }, h("h3", { textContent: "Claude ve Copilot oturumları" }), pill(String(work.sessions.filter(s => !s.analysis_session).length) + " kayıt")), h("p", { class: "muted small", textContent: "Sohbet geçmişleri kendi sağlayıcılarında kalır. Hangar oturum bağlantılarını ve yalnız onayladığın aktarım metnini saklar." }), h("div", { class: "bar" }, sessionProvider, prepareSession), h("details", { class: "session-attach" }, h("summary", { textContent: "Farklı çalışma dizini (isteğe bağlı)" }), newCwd), ...[...work.sessions].reverse().filter(s => !s.analysis_session).map(s => sessionCard(key, s, () => void reload())), h("details", { class: "session-attach" }, h("summary", { textContent: "Mevcut Claude oturumu bağla / eski dizini tamamla" }), h("div", { class: "bar" }, sid, cwd, attach)), h("details", { class: "session-attach" }, h("summary", { textContent: "Mevcut Copilot oturumunu bağla / eski dizini tamamla" }), h("div", { class: "bar" }, copilotId, copilotCwd, copilotAttach)));
        const readinessCard = workflowReadinessPanel(key, state, () => !analysisBox.querySelector("[data-readiness-blocked=true], [data-dirty=true]") && !box.querySelector("[data-readiness-dirty=true]"));
        const pistContext = pistContextCard(key, state, () => !analysisBox.querySelector("[data-readiness-blocked=true], [data-dirty=true]") && !box.querySelector("[data-readiness-dirty=true]"));
        if (work.packages.length)
            summary.append(pistContext.element);
        workReadinessInvalidators.set(box, (message, hard) => { readinessCard.invalidate(message, hard); pistContext.invalidate(); });
        const advanced = h("details", { class: "adv", open: shellIsWorkspace() ? true : work.sessions.length > 0 || events.length > 0 || work.packages.length > 0 || Boolean(plan) }, h("summary", { textContent: "Oturumlar, plan ve zaman çizelgesi" }), sessions, localSessionAuditPanel(key, work.sessions), h("h3", { textContent: "İş planı ve paketler" }), readinessCard.element, h("p", { class: "small" }, filesLink(`work/${key}`)), ...(bindingPending && bindingDigest ? [(() => {
                const review = h("button", { type: "button", textContent: "Paket bağlarını onayla", disabled: !work.analysis || !analysisReady(work.analysis) });
                review.addEventListener("click", async () => {
                    const list = work.packages.map(p => `${p.id} · ${!p.repo && !p.branch && !p.subtask ? "Yalnız planlama (çalıştırılmaz)" : `${p.subtask || "?"} · ${p.repo || "?"} · ${p.branch || "?"}`}`).join("\n");
                    if (!confirm("Bu güncel paket bağlarını inceledim ve onaylıyorum:\n" + list))
                        return;
                    review.disabled = true;
                    invalidateReadiness("Paket bağları yeniden onaylanıyor.", true);
                    try {
                        await workspaceRequest({ action: "package_review", key, expected_binding: bindingDigest, confirm_binding: true });
                        await reload();
                    }
                    catch (e) {
                        showError(msg, e);
                        review.disabled = false;
                    }
                });
                return h("div", { class: "bar" }, h("span", { class: "muted small", textContent: "Analiz onayı korunur; yalnız güncel paket bağları yeniden incelenir." }), review);
            })()] : []), ...(plan ? [h("details", {}, h("summary", { textContent: `Plan${work.plan_updated_at ? ` (${work.plan_updated_at.slice(0, 16).replace("T", " ")})` : ""}` }), h("pre", { class: "mono", textContent: plan }))] : []), ...(work.packages.length
            ? [
                h("table", {}, ...work.packages.map((p) => {
                    const sel = h("select", { ariaLabel: "Durum" }, ...(shellIsWorkspace() && !PACKAGE_STATUSES.some(([status]) => status === p.status) ? [h("option", { value: "", textContent: "Bilinmiyor", selected: true, disabled: true })] : []), ...PACKAGE_STATUSES.map(([v, l]) => h("option", { value: v, textContent: l, selected: v === p.status })));
                    sel.addEventListener("change", () => {
                        // The status write is asynchronous and existing UI does not reload.
                        // Prior branch-absence/readiness evidence must not survive it.
                        invalidateReadiness("Paket durumu değişti.", true);
                        const status = sel.value;
                        if (refreshPackages) {
                            pendingStatusWrites++;
                            refreshPackages(null);
                            sel.disabled = true;
                        }
                        api(`/work/${encodeURIComponent(key)}/packages/${encodeURIComponent(p.id)}`, { method: "POST", body: JSON.stringify({ status }) }).then(() => {
                            if (refreshPackages && sel.isConnected && currentPackageRead()) {
                                p.status = status;
                                sel.disabled = false;
                                pendingStatusWrites--;
                                if (!pendingStatusWrites && !statusWriteFailed)
                                    renderV3PackageSummary();
                            }
                        }).catch((e) => {
                            showError(msg, e);
                            if (refreshPackages && sel.isConnected && currentPackageRead()) {
                                pendingStatusWrites--;
                                statusWriteFailed = true;
                                sel.disabled = false;
                                sel.value = p.status;
                                summary.replaceChildren(h("p", { class: "warn", textContent: "Paket durum değişikliği doğrulanamadı; kaydı yenileyin." }));
                                refreshPackages(null);
                            }
                        });
                    });
                    const branch = h("input", { type: "text", value: p.branch, ariaLabel: `Paket ${p.id} branch`, placeholder: "Alt görev anahtarını içeren branch" });
                    const unique = work.packages.filter(q => q.repo.toLowerCase() === p.repo.toLowerCase()).length === 1 && work.packages.filter(q => q.subtask?.toLowerCase() === p.subtask?.toLowerCase()).length === 1;
                    const planningOnly = !p.repo && !p.branch && !p.subtask;
                    const canBind = !!bindingDigest && !!p.repo && !!p.subtask && unique && p.subtask !== key;
                    const bind = h("button", { type: "button", textContent: "Branch bağla", disabled: true });
                    branch.disabled = !canBind;
                    branch.addEventListener("input", () => { bind.disabled = !canBind || !branch.value.trim() || branch.value.trim() === p.branch; branch.dataset.readinessDirty = String(branch.value !== p.branch); invalidateReadiness("Paket branch düzenleme durumu değişti; önceki gözlem kaldırıldı."); });
                    bind.addEventListener("click", async () => {
                        const next = branch.value.trim();
                        if (!confirm(`${p.id} · ${p.subtask} · ${p.repo}\n${p.branch || "(bağ yok)"} → ${next}\nBu yerel branch bağını değiştirmeyi onaylıyor musun? Development yeniden paket incelemesi gerektirecek.`))
                            return;
                        bind.disabled = true;
                        invalidateReadiness("Paket branch bağı değişiyor.", true);
                        try {
                            await api(`/work/${encodeURIComponent(key)}/packages/${encodeURIComponent(p.id)}`, { method: "POST", body: JSON.stringify({ branch: next, expected_binding: bindingDigest, expected_subtask: p.subtask, expected_repo: p.repo, confirm_binding: true }) });
                            await reload();
                        }
                        catch (e) {
                            showError(msg, e);
                            bind.disabled = false;
                        }
                    });
                    return h("tr", {}, h("td", { class: "key", textContent: p.id }), h("td", {}, h("b", { textContent: p.title }), h("p", { class: "muted small", textContent: [p.repo, p.subtask, p.branch].filter(Boolean).join(" · ") }), h("details", {}, h("summary", { textContent: "Branch bağı" }), h("div", { class: "bar" }, branch, bind), !canBind ? h("p", { class: "muted small", textContent: planningOnly ? "Yalnız planlama · alt görev, branch veya development oturumu açılmaz." : "Bağ için güncel kayıt, benzersiz servis ve kayıtlı alt görev gerekir." }) : null)), h("td", {}, sel), h("td", {}, p.pr_url ? h("a", { href: p.pr_url, target: "_blank", rel: "noreferrer", textContent: "PR" }) : null));
                })),
            ]
            : []), h("section", { class: "work-timeline", ariaLabel: "Zaman çizelgesi" }, h("h4", { textContent: "Zaman çizelgesi" }), h("div", { class: "bar work-timeline-note" }, note, addNote), events.length
            ? h("ol", { class: "work-timeline-list" }, ...[...events].reverse().map((e) => h("li", { class: "work-timeline-row" }, h("div", { class: "work-timeline-meta" }, h("time", { class: "work-timeline-time", dateTime: e.at, textContent: e.at.slice(0, 16).replace("T", " ") }), h("span", { class: "work-timeline-kind", textContent: e.kind })), h("p", { class: "work-timeline-text", textContent: e.text }))))
            : h("p", { class: "muted small", textContent: "Henüz kayıt yok." })));
        box.replaceChildren(projectMemoryCard(key), advanced, msg);
    }
    catch (error) {
        if (!currentPackageRead())
            return;
        refreshPackages?.(null);
        showError(box, error);
        const existingAnalysis = analysisBox.querySelector(".analysis-workspace");
        if (existingAnalysis) {
            // A failed refresh must preserve the last acknowledged worksheet or local draft.
            let warning = existingAnalysis.querySelector(".analysis-refresh-error");
            if (!warning) {
                warning = h("p", { class: "small error analysis-refresh-error", role: "status" });
                existingAnalysis.append(warning);
            }
            warning.textContent = "Analiz ekranı yenilenemedi; mevcut taslak korunuyor. Analizi yenile ile tekrar deneyin.";
        }
        else
            showError(analysisBox, error);
        summary.replaceChildren(h("p", { class: "muted", textContent: "Yerel çalışma kayıtları okunamadı." }));
    }
}
// ---------- Worklog ----------
let worklogDay = localDay();
const TIMER_KEY = "ted.timer";
const POMODORO_CHOICES = [15, 20, 25, 30, 45];
const WORK_START_HOUR = 8;
const WORK_END_HOUR = 17;
function loadTimer() {
    const fresh = { key: "", mode: "pomodoro", minutes: 25, clock: { start: null, acc: 0, began: null } };
    try {
        const saved = JSON.parse(localStorage.getItem(TIMER_KEY) ?? "null");
        return saved ? { ...fresh, ...saved, clock: { ...fresh.clock, ...saved.clock } } : fresh;
    }
    catch {
        return fresh;
    }
}
let timer = loadTimer();
let timerMessage = null;
let timerClock = null;
let timerRedraw = null;
let sessionsRefresh = null;
let knownKeys = [];
let draftApi = null;
const saveTimer = () => localStorage.setItem(TIMER_KEY, JSON.stringify(timer));
const elapsedSec = (c) => c.acc + (c.start === null ? 0 : Math.max(0, (Date.now() - c.start) / 1000));
const clockText = (sec) => {
    const whole = Math.max(0, Math.floor(sec));
    const pad = (n) => String(n).padStart(2, "0");
    return whole >= 3600 ? `${Math.floor(whole / 3600)}:${pad(Math.floor(whole / 60) % 60)}:${pad(whole % 60)}` : `${pad(Math.floor(whole / 60))}:${pad(whole % 60)}`;
};
const shownSec = () => (timer.mode === "pomodoro" ? timer.minutes * 60 - elapsedSec(timer.clock) : elapsedSec(timer.clock));
const timerIdle = () => timer.clock.start === null && timer.clock.acc === 0;
function resetClock() {
    timer.clock = { start: null, acc: 0, began: null };
    saveTimer();
}
async function recordTimer(sec) {
    const began = timer.clock.began ?? Date.now() - sec * 1000;
    const key = timer.key;
    const kind = timer.mode;
    const date = dayOf(new Date(began));
    resetClock();
    try {
        await api(`/sessions/${date}`, {
            method: "POST",
            body: JSON.stringify({ key, kind, started_at: new Date(began).toISOString(), duration_sec: Math.max(1, Math.round(sec)) }),
        });
        timerMessage = { text: `${key}: ${duration(Math.max(1, Math.round(sec / 60)))} kaydedildi.`, kind: "ok" };
    }
    catch (error) {
        timerMessage = { text: `Oturum kaydedilemedi: ${error.message}`, kind: "error" };
    }
    timerRedraw?.();
    sessionsRefresh?.();
}
// One ticker for the whole page: the timer keeps running while other tabs are open.
setInterval(() => {
    const c = timer.clock;
    if (c.start === null)
        return;
    if (timer.mode === "pomodoro" && elapsedSec(c) >= timer.minutes * 60) {
        c.acc = timer.minutes * 60;
        c.start = null;
        saveTimer();
        document.title = "✔ Hangar";
        void recordTimer(timer.minutes * 60);
        return;
    }
    if (timerClock && document.contains(timerClock))
        timerClock.textContent = clockText(shownSec());
}, 1000);
function drawTimer(host) {
    const keyInput = h("input", { class: "key-input", placeholder: "PROJ-123", value: timer.key, size: 14 });
    keyInput.setAttribute("list", "wl-keys");
    keyInput.addEventListener("change", () => {
        timer.key = keyInput.value.trim().toUpperCase();
        saveTimer();
    });
    const keys = h("datalist", { id: "wl-keys" }, ...knownKeys.map((k) => h("option", { value: k, label: titled(k) })));
    const picked = h("div", { class: "muted small", textContent: summaries.get(timer.key) ?? "" });
    keyInput.addEventListener("input", () => {
        picked.textContent = summaries.get(keyInput.value.trim().toUpperCase()) ?? "";
    });
    const clock = h("div", { class: "clock", textContent: clockText(shownSec()) });
    timerClock = clock;
    const running = timer.clock.start !== null;
    const modeButton = (mode, label) => {
        const b = h("button", { type: "button", class: `chip ${timer.mode === mode ? "on" : ""}`, textContent: label, disabled: !timerIdle() && timer.mode !== mode });
        b.addEventListener("click", () => {
            timer.mode = mode;
            saveTimer();
            drawTimer(host);
        });
        return b;
    };
    const start = h("button", { type: "button", class: "primary", textContent: running ? "Duraklat" : timerIdle() ? "Başlat" : "Devam" });
    start.addEventListener("click", () => {
        const c = timer.clock;
        if (running) {
            c.acc = elapsedSec(c);
            c.start = null;
        }
        else {
            timer.key = keyInput.value.trim().toUpperCase();
            if (!/^[A-Z][A-Z0-9]*-\d+$/.test(timer.key)) {
                timerMessage = { text: "Önce geçerli bir Jira anahtarı girin.", kind: "error" };
                drawTimer(host);
                return;
            }
            c.start = Date.now();
            c.began ?? (c.began = c.start);
            timerMessage = null;
            document.title = "Hangar";
        }
        saveTimer();
        drawTimer(host);
    });
    const record = h("button", { type: "button", textContent: "Bitir ve kaydet", disabled: elapsedSec(timer.clock) < 1 });
    record.addEventListener("click", () => {
        const sec = elapsedSec(timer.clock);
        timer.clock.acc = sec;
        timer.clock.start = null;
        void recordTimer(sec);
    });
    const reset = h("button", { type: "button", textContent: "Sıfırla", disabled: timerIdle() });
    reset.addEventListener("click", () => {
        resetClock();
        drawTimer(host);
    });
    const durations = timer.mode === "pomodoro"
        ? h("div", { class: "bar" }, ...POMODORO_CHOICES.map((m) => {
            const b = h("button", { type: "button", class: `chip ${timer.minutes === m ? "on" : ""}`, textContent: `${m}dk`, disabled: !timerIdle() });
            b.addEventListener("click", () => {
                timer.minutes = m;
                saveTimer();
                drawTimer(host);
            });
            return b;
        }))
        : null;
    host.replaceChildren(h("h3", { textContent: "Zamanlayıcı" }), h("div", { class: "bar" }, keyInput, keys), picked, h("div", { class: "bar" }, modeButton("pomodoro", "Pomodoro"), modeButton("stopwatch", "Kronometre")), clock, ...compact([durations]), h("div", { class: "bar" }, start, record, reset), ...compact([timerMessage ? h("p", { class: timerMessage.kind, textContent: timerMessage.text }) : null]));
}
function css(el, text) {
    el.style.cssText = text;
    return el;
}
const summaries = new Map();
const titled = (key) => (summaries.get(key) ? `${key} · ${summaries.get(key)}` : key);
function drawTimeline(host, sessions, logged) {
    const spans = sessions.map((s) => {
        const from = new Date(s.started_at);
        const startMin = from.getHours() * 60 + from.getMinutes();
        return { s, startMin, endMin: Math.min(1440, startMin + Math.max(s.duration_sec / 60, 4)) };
    });
    const jira = logged.flatMap((l) => (l.start_minute === null ? [] : [{ l, startMin: l.start_minute, endMin: Math.min(1440, l.start_minute + Math.max(l.minutes, 4)) }]));
    const all = [...spans, ...jira];
    const lo = Math.floor(Math.min(WORK_START_HOUR * 60, ...all.map((x) => x.startMin)) / 60) * 60;
    const hi = Math.ceil(Math.max(WORK_END_HOUR * 60, ...all.map((x) => x.endMin)) / 60) * 60;
    const pct = (min) => `${((min - lo) / (hi - lo)) * 100}%`;
    const width = (from, to) => `${(((to - from) / (hi - lo)) * 100).toFixed(2)}%`;
    const track = h("div", { class: "track" });
    for (let m = lo; m <= hi; m += 60) {
        track.append(css(h("span", { class: "tick", textContent: String(m / 60).padStart(2, "0") }), `left:${pct(m)}`));
    }
    const jiraLane = h("div", { class: "lane" });
    for (const { l, startMin, endMin } of jira) {
        jiraLane.append(css(h("div", { class: "blk jira", title: `${l.key}${l.summary ? ` · ${l.summary}` : ""} · ${duration(l.minutes)}${l.comment ? `\n${l.comment}` : ""}` }), `left:${pct(startMin)};width:${width(startMin, endMin)}`));
    }
    const lane = h("div", { class: "lane" });
    for (const { s, startMin, endMin } of spans) {
        lane.append(css(h("div", {
            class: `blk ${s.kind}${s.applied ? " applied" : ""}`,
            title: `${titled(s.key)} · ${new Date(s.started_at).toTimeString().slice(0, 5)} · ${duration(Math.round(s.duration_sec / 60))}`,
        }), `left:${pct(startMin)};width:${width(startMin, endMin)}`));
    }
    const total = sessions.reduce((n, s) => n + s.duration_sec, 0);
    host.replaceChildren(h("h3", { textContent: "Gün çizelgesi" }), h("div", { class: "muted small", textContent: "Jira'da girilmiş" }), jiraLane, h("div", { class: "muted small", textContent: "Zamanlayıcı" }), lane, track, h("p", { class: "muted small", textContent: sessions.length === 0 ? "Bu gün kayıtlı oturum yok." : `${sessions.length} oturum · ${duration(Math.round(total / 60))}` }));
}
function drawLogged(host, logged, error) {
    const total = (logged ?? []).reduce((n, l) => n + l.minutes, 0);
    host.replaceChildren(h("h3", { textContent: logged ? `Jira'da girilmiş · ${duration(total)}` : "Jira'da girilmiş" }), ...(error ? [h("p", { class: "warn small", textContent: error })] : []), ...(logged && logged.length === 0 && !error ? [h("p", { class: "muted small", textContent: "Bu gün için kayıt yok." })] : []), ...(logged ?? []).map((l) => h("div", { class: "srow" }, h("span", { class: "key", textContent: l.key }), h("span", { class: "grow small", textContent: l.summary || summaries.get(l.key) || l.comment }), h("span", { class: "muted small nowrap", textContent: `${l.start_minute === null ? "" : `${String(Math.floor(l.start_minute / 60)).padStart(2, "0")}:${String(l.start_minute % 60).padStart(2, "0")} · `}${duration(l.minutes)}` }))));
}
function drawSessions(host, sessions, reload) {
    const message = h("p", { class: "small" });
    const rows = sessions.map((s) => {
        const from = new Date(s.started_at);
        const to = new Date(from.getTime() + s.duration_sec * 1000);
        const hhmm = (d) => d.toTimeString().slice(0, 5);
        const add = h("button", { type: "button", class: "small-btn", textContent: s.applied ? "Eklendi" : "Taslağa ekle", disabled: s.applied });
        add.addEventListener("click", async () => {
            if (!draftApi || draftApi.date !== worklogDay) {
                message.className = "error small";
                message.textContent = "Önce bu gün için taslak hazırlayın.";
                return;
            }
            add.disabled = true;
            try {
                await draftApi.add(s.key, Math.max(1, Math.round(s.duration_sec / 60)));
                await api(`/sessions/${worklogDay}/${s.id}/apply`, { method: "POST" });
                reload();
            }
            catch (error) {
                message.className = "error small";
                message.textContent = String(error.message);
                add.disabled = false;
            }
        });
        const del = h("button", { type: "button", class: "ghost", textContent: "×", title: "Oturumu sil" });
        del.addEventListener("click", async () => {
            del.disabled = true;
            try {
                await api(`/sessions/${worklogDay}/${s.id}`, { method: "DELETE" });
                reload();
            }
            catch (error) {
                message.className = "error small";
                message.textContent = String(error.message);
                del.disabled = false;
            }
        });
        return h("div", { class: "srow" }, h("span", { class: `dot ${s.kind}` }), h("span", { class: "key", textContent: s.key, title: titled(s.key) }), h("span", { class: "muted small", textContent: `${summaries.get(s.key) ? `${summaries.get(s.key)} · ` : ""}${hhmm(from)}–${hhmm(to)} · ${duration(Math.max(1, Math.round(s.duration_sec / 60)))}` }), add, del);
    });
    host.replaceChildren(h("h3", { textContent: "Oturumlar" }), ...(rows.length ? rows : [h("p", { class: "muted small", textContent: "Henüz oturum yok." })]), message);
}
async function renderWorklog() {
    if (activeScreen !== 'worklog')
        return;
    const target = view;
    draftApi = null;
    const goto = (date) => {
        worklogDay = date || localDay();
        void renderWorklog();
    };
    const shift = (days) => {
        const d = new Date(`${worklogDay}T12:00:00`);
        d.setDate(d.getDate() + days);
        goto(dayOf(d));
    };
    const day = h("input", { type: "date", value: worklogDay });
    day.addEventListener("change", () => goto(day.value));
    const prev = h("button", { type: "button", textContent: "‹", title: "Önceki gün" });
    prev.addEventListener("click", () => shift(-1));
    const next = h("button", { type: "button", textContent: "›", title: "Sonraki gün" });
    next.addEventListener("click", () => shift(1));
    const today = h("button", { type: "button", textContent: "Bugün", disabled: worklogDay === localDay() });
    today.addEventListener("click", () => goto(localDay()));
    const body = h("div", { class: "wl-main" }, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    const timerHost = h("section", { class: "card" });
    const timelineHost = h("section", { class: "card" });
    const loggedHost = h("section", { class: "card" });
    const sessionsHost = h("section", { class: "card" });
    const settings = await api("/settings").catch(() => null);
    const toggles = [];
    if (settings) {
        const toggle = (name, label) => {
            const box = h("input", { type: "checkbox", checked: Boolean(settings[name]) });
            box.addEventListener("change", async () => {
                box.disabled = true;
                try {
                    Object.assign(settings, await api("/settings", { method: "PUT", body: JSON.stringify({ ...settings, [name]: box.checked }) }));
                    void refreshStatus();
                }
                catch (error) {
                    box.checked = Boolean(settings[name]);
                    showError(body, error);
                }
                box.disabled = false;
            });
            toggles.push(h("label", { class: "toggle" }, box, ` ${label}`));
        };
        toggle("auto_send", `${statusCache?.run_at ?? ""}'da otomatik gönder`);
        toggle("notify", "Bildirim göster");
    }
    target.replaceChildren(h("div", { class: "bar" }, prev, day, next, today, h("span", { class: "grow" }), ...toggles), h("div", { class: "wl" }, h("aside", { class: "wl-side" }, timerHost, timelineHost, loggedHost, sessionsHost), body));
    let logged = [];
    let sessions = [];
    const redrawDay = () => {
        drawTimeline(timelineHost, sessions, logged);
        drawSessions(sessionsHost, sessions, () => void reload());
    };
    const reload = async () => {
        try {
            sessions = (await api(`/sessions/${worklogDay}`)).sessions;
            redrawDay();
        }
        catch (error) {
            showError(sessionsHost, error);
        }
    };
    drawLogged(loggedHost, null, null);
    void api(`/worklog/${worklogDay}/logged`)
        .then((data) => {
        logged = data.logged;
        for (const l of logged)
            if (l.summary)
                summaries.set(l.key, l.summary);
        drawLogged(loggedHost, logged, null);
        redrawDay();
    })
        .catch((error) => drawLogged(loggedHost, [], `Jira kayıtları okunamadı: ${friendlyError(error.message)}`));
    timerRedraw = () => drawTimer(timerHost);
    sessionsRefresh = () => void reload();
    drawTimer(timerHost);
    void reload();
    if (knownKeys.length === 0) {
        void api("/issues")
            .then(({ tasks }) => {
            for (const t of tasks) {
                summaries.set(t.key, t.summary);
                for (const c of t.children)
                    summaries.set(c.key, c.summary);
            }
            knownKeys = [...summaries.keys()];
            redrawDay();
            if (document.contains(timerHost) && timerIdle())
                drawTimer(timerHost);
        })
            .catch(() => undefined);
    }
    await loadDraft(body);
}
async function loadDraft(body) {
    try {
        drawDraft(body, await api(`/worklog/${worklogDay}`));
    }
    catch (error) {
        if (error instanceof ApiError && error.status === 404) {
            draftApi = null;
            const prepare = h("button", { type: "button", class: "primary", textContent: "Taslak hazırla" });
            prepare.addEventListener("click", () => void prepareDraft(body, prepare));
            body.replaceChildren(h("p", { class: "muted", textContent: "Bu gün için taslak yok." }), prepare);
        }
        else {
            showError(body, error);
        }
    }
}
async function prepareDraft(body, button) {
    button.disabled = true;
    button.textContent = "Hazırlanıyor…";
    try {
        drawDraft(body, await api(`/worklog/${worklogDay}/prepare`, { method: "POST" }));
        void refreshStatus();
    }
    catch (error) {
        showError(body, error);
    }
}
function confirmWorklogPreview(detail, observeOnly = false) {
    return new Promise(resolve => {
        const dialog = h("dialog", { class: "worklog-preview-dialog", ariaLabel: "Kesin worklog önizlemesi" });
        const cancel = h("button", { type: "button", textContent: "İptal" });
        const apply = h("button", { type: "button", class: "primary", textContent: observeOnly ? "Sadece mevcut kaydı doğrula" : "Bu kayıtları onayla ve gönder" });
        cancel.addEventListener("click", () => dialog.close("cancel"));
        apply.addEventListener("click", () => dialog.close("confirmed"));
        dialog.addEventListener("close", () => { const ok = dialog.returnValue === "confirmed"; dialog.remove(); resolve(ok); }, { once: true });
        dialog.append(h("h3", { textContent: "Kesin worklog önizlemesi" }), h("pre", { textContent: detail }), h("div", { class: "bar" }, cancel, apply));
        document.body.append(dialog);
        dialog.showModal();
        cancel.focus();
    });
}
// A fresh observation is deliberately separate from save/send, including
// the old observe-only blocked-send action. It never changes row or draft.
function worklogProofControl(draft, entry, onRecorded) {
    const backend = entry.receipt?.payload?.backend;
    if (!(backend === "jira" || backend === "tempo") ||
        !((entry.status === "uncertain" && entry.receipt?.outcome === "attempted") ||
            (entry.status === "blocked" && entry.receipt?.outcome === "blocked")))
        return null;
    const box = h("div", { class: "worklog-proof" });
    const result = h("div", { class: "muted", role: "status" });
    if (entry.receipt?.local_observation) {
        box.append(h("p", { class: "muted", textContent: `Önceki yerel kanıt kaydı (ID ${entry.receipt.local_observation.receipt_id}). Günün gönderim engeli korunuyor; güncel uzak kanıt veya gönderim izni değil.` }));
        return box;
    }
    const id = h("input", { type: "text", size: 10, maxLength: 20, inputMode: "numeric",
        ariaLabel: "Jira worklog ID", placeholder: "Worklog ID", value: entry.receipt?.id ?? "" });
    const check = h("button", { type: "button", textContent: "Kaydı doğrula (salt okuma)" });
    const record = h("button", { type: "button", textContent: "Yerel kanıtı kaydet (native onay)", hidden: true });
    let observed = null;
    id.addEventListener("input", () => { observed = null; record.hidden = true; });
    record.addEventListener("click", async () => {
        const invoke = window.__TAURI__?.core?.invoke;
        if (!invoke || !observed)
            return;
        const exact = observed;
        record.disabled = true;
        check.disabled = true;
        id.disabled = true;
        try {
            await invoke("worklog_record_evidence_native", { request: exact.request, expectedId: exact.id });
            result.textContent = "Yerel kanıt kaydedildi. Günün gönderim engeli korunuyor; yeniden gönderme yok.";
            observed = null;
            record.hidden = true;
            check.hidden = true;
            id.hidden = true;
            if (entry.receipt)
                entry.receipt.local_observation = { receipt_id: exact.id, reviewed_at: "" };
            onRecorded();
        }
        catch {
            result.textContent = "Yerel kanıt kaydı sonucu doğrulanamadı. Günün gönderim engeli korunuyor; kaydı yenileyin.";
            observed = null;
            record.hidden = true;
        }
        finally {
            record.disabled = false;
            check.disabled = false;
            id.disabled = false;
        }
    });
    check.addEventListener("click", async () => {
        observed = null;
        record.hidden = true;
        const jiraId = id.value.trim();
        if (backend === "jira" && !/^[1-9][0-9]{0,19}$/.test(jiraId)) {
            result.textContent = "Jira'daki pozitif worklog ID girin.";
            return;
        }
        check.disabled = true;
        id.disabled = true;
        result.textContent = "Kanıt okunuyor…";
        try {
            const request = { date: draft.date, issue: entry.key, revision: draft.revision,
                ...(backend === "jira" ? { jira_id: jiraId } : {}) };
            const view = await api(`/worklog/${draft.date}/reconcile/preview`, { method: "POST", body: JSON.stringify(request) });
            if (view.date !== draft.date || view.issue !== entry.key || view.revision !== draft.revision ||
                view.backend !== backend || view.status !== entry.status || view.full_day_blocked !== true ||
                view.apply_available !== false || view.retry_allowed !== false)
                throw new Error("Kanıt sonucu eşleşmedi");
            if (view.outcome === "positive" && typeof view.receipt_id === "string" && /^[1-9][0-9]{0,19}$/.test(view.receipt_id) &&
                (backend === "tempo" || view.receipt_id === jiraId)) {
                const plan = view.review_plan;
                const pendingReview = entry.status === "uncertain" && view.diagnosis === "exact_positive_observation" &&
                    plan?.action === "record_positive_observation_only" && plan.unchanged_status === "uncertain" &&
                    plan.native_confirmation_required === true && plan.local_write_available === false &&
                    plan.remote_write_available === false && plan.day_unlock_available === false;
                const blockedReview = entry.status === "blocked" && view.diagnosis === "exact_positive_preflight_blocked" && plan === null;
                if (!pendingReview && !blockedReview)
                    throw new Error("İnceleme önerisi eşleşmedi");
                // The separate native confirmation (desktop only) records the observation locally.
                if (pendingReview && window.__TAURI__?.core?.invoke) {
                    observed = { request, id: view.receipt_id };
                    record.hidden = false;
                }
                result.replaceChildren(h("div", { textContent: `Uzak kayıt doğrulandı (ID ${view.receipt_id}). Yerel durum değişmedi; yeniden gönderme izni yok.` }), h("div", { textContent: pendingReview
                        ? "İnceleme önerisi: yalnızca gözlemi kaydetme. Ayrı yerel native onay gerekli (masaüstü); uzak yazma ve günün kilidini açma yok. Günün gönderim engeli sürüyor."
                        : "Ön kontrol engeli devam ediyor; mevcut kayıt ayrı incelenmeli." }));
            }
            else if (view.outcome === "unknown" && view.receipt_id === null && view.review_plan === null) {
                const description = view.diagnosis === "remote_facts_unverified" ? "Mevcut uzak kayıt kesin doğrulanamadı."
                    : view.diagnosis === "proof_unavailable" ? "Kanıt okuması tamamlanamadı veya uyumlu değil."
                        : view.diagnosis === "proof_binding_mismatch" ? "Kanıt mevcut kayıtla eşleşmedi." : null;
                if (!description)
                    throw new Error("Kanıt tanısı eşleşmedi");
                result.textContent = `${description} Durum değişmedi; yeniden göndermeyin.`;
            }
            else
                throw new Error("Kanıt sonucu eşleşmedi");
        }
        catch {
            result.textContent = "Kanıt doğrulanamadı; gerekirse kaydı yenileyin. Yerel durum değişmedi.";
        }
        finally {
            check.disabled = false;
            id.disabled = false;
        }
    });
    if (backend === "jira")
        box.append(id);
    box.append(check, result, record);
    return box;
}
function drawDraft(body, draft) {
    const rows = [];
    const total = h("span", { class: "total" });
    const message = h("p");
    const tbody = h("tbody");
    const updateTotal = () => {
        const sum = rows.filter((r) => !r.removed).reduce((n, r) => n + (Number(r.minutes.value) || 0), 0);
        const logged = sum + draft.already_logged_minutes;
        total.textContent = `Toplam ${duration(logged)} / hedef ${duration(draft.target_minutes)}`;
        total.className = `total ${logged === draft.target_minutes ? "" : "warn"}`;
    };
    const addRow = (entry) => {
        const locked = entry.status !== "draft";
        const minutes = h("input", { class: "min", type: "number", min: "0", step: "15", value: String(entry.minutes), disabled: locked });
        const comment = h("input", { class: "comment", value: entry.comment, disabled: locked, maxLength: 4000 });
        const record = { entry, minutes, comment, removed: false };
        rows.push(record);
        const remove = h("button", { type: "button", textContent: "Sil", disabled: locked });
        const tr = h("tr", {}, h("td", { class: "key", textContent: entry.key }), h("td", {}, entry.meeting ? pill("toplantı", "meeting") : null, h("span", { textContent: ` ${entry.summary}` }), h("div", {
            class: "muted",
            textContent: [entry.issue_type, entry.parent ? `${entry.parent} ${entry.parent_summary ?? ""}`.trim() : "", entry.commits ? `${entry.commits} commit` : ""]
                .filter(Boolean)
                .join(" · "),
        })), h("td", {}, minutes), h("td", {}, comment, entry.error ? h("div", { class: "error", textContent: entry.error }) : null, entry.note ? h("div", { class: "muted", textContent: entry.note }) : null), h("td", {}, pill(entry.status === "sent" ? "gönderildi" : entry.status === "failed" ? "hata" : entry.status === "uncertain" ? "belirsiz; tekrar gönderme" : entry.status === "blocked" ? "ön kontrol engeli; POST yok" : "taslak", entry.status)), h("td", {}, remove, worklogProofControl(draft, entry, () => { busy(isBusy); message.textContent = "Yerel kanıt kaydedildi; günün gönderim engeli korunuyor."; })));
        remove.addEventListener("click", () => {
            record.removed = true;
            tr.remove();
            updateTotal();
        });
        minutes.addEventListener("input", updateTotal);
        tbody.append(tr);
    };
    for (const e of draft.entries)
        if (e.summary)
            summaries.set(e.key, e.summary);
    draft.entries.forEach(addRow);
    const newKey = h("input", { placeholder: "PROJ-123", size: 12 });
    const add = h("button", { type: "button", textContent: "Satır ekle" });
    add.addEventListener("click", () => {
        const key = newKey.value.trim().toUpperCase();
        if (!/^[A-Z][A-Z0-9]*-\d+$/.test(key)) {
            message.className = "error";
            message.textContent = "Geçerli bir Jira anahtarı girin.";
            return;
        }
        if (rows.some((r) => !r.removed && r.entry.key === key)) {
            message.className = "error";
            message.textContent = `${key} zaten listede.`;
            return;
        }
        addRow({ key, summary: "", minutes: 0, comment: "", commits: 0, from_jira: false, status: "draft" });
        newKey.value = "";
        updateTotal();
    });
    const edits = () => rows
        .filter((r) => !r.removed)
        .map((r) => ({ key: r.entry.key, minutes: Number(r.minutes.value) || 0, comment: r.comment.value }));
    const save = h("button", { type: "button", textContent: "Kaydet" });
    const hasBlocked = draft.entries.some(e => e.status === "blocked");
    const send = h("button", { type: "button", class: "primary", textContent: hasBlocked ? "Engelli kaydı yeniden kontrol et" : draft.entries.some(e => e.status === "failed") ? "Kalanları gönder" : "Gönder" });
    const hasSent = draft.entries.some((e) => e.status !== "draft");
    const hasUncertain = draft.entries.some(e => e.status === "uncertain");
    const hasLocalEvidence = () => draft.entries.some(e => !!e.receipt?.local_observation);
    const rebuild = h("button", { type: "button", textContent: "Yeniden hazırla", disabled: hasSent });
    const cooldown = () => Math.max(0, (draft.retry_not_before ?? 0) * 1000 - Date.now());
    let isBusy = false;
    let unresolvedSend = false;
    const busy = (on) => {
        isBusy = on;
        save.disabled = add.disabled = on;
        send.disabled = on || hasUncertain || hasLocalEvidence() || unresolvedSend || cooldown() > 0;
        rebuild.disabled = on || hasSent || unresolvedSend || cooldown() > 0;
    };
    const remaining = draft.entries.filter(e => e.status !== "sent" && e.minutes > 0).length;
    const cooldownNote = h("p", { class: "wl-cooldown warn", hidden: !cooldown() });
    const updateCooldown = () => {
        const ms = cooldown();
        cooldownNote.hidden = ms === 0;
        if (ms > 0) {
            const dt = new Date((draft.retry_not_before ?? 0) * 1000);
            cooldownNote.textContent = `Sunucu istek sınırı (429). ${remaining} kayıt gönderilmeyi bekliyor. Yeniden deneme: ${Number.isFinite(dt.getTime()) ? dt.toLocaleString("tr-TR") : "sunucunun bekleme süresi sonunda"}. Gönderilen kayıtlar tekrarlanmayacak.`;
            setTimeout(() => { if (body.contains(send)) {
                updateCooldown();
                busy(isBusy);
            } }, Math.min(ms + 100, 60000));
        }
    };
    updateCooldown();
    if (hasUncertain) {
        message.className = "error";
        message.textContent = "Önceki gönderimin sonucu belirsiz. Bu günün tüm yeni gönderimleri, Jira/Tempo kaydı güvenli biçimde uzlaştırılana kadar durduruldu. Tekrar gönderme veya taslağı silme.";
    }
    if (hasBlocked && !hasUncertain) {
        message.className = "warn";
        message.textContent = "Ön kontrolde gönderim yapılmadı. Yalnız engelli kaydın aynı içeriği yeniden kontrol edilebilir; önceki çelişkili marker için yeni kayıt açılamaz. Diğer kayıtlar bekler.";
    }
    busy(false);
    const persist = () => api(`/worklog/${draft.date}`, { method: "PUT", body: JSON.stringify({ entries: edits(), revision: draft.revision }) });
    save.addEventListener("click", async () => {
        busy(true);
        try {
            drawDraft(body, await persist());
        }
        catch (error) {
            message.className = "error";
            message.textContent = String(error.message);
            busy(false);
        }
    });
    send.addEventListener("click", async () => {
        if (cooldown() > 0 || hasLocalEvidence())
            return;
        const pending = edits().filter((e) => e.minutes > 0 && rows.find((r) => r.entry.key === e.key)?.entry.status !== "sent");
        if (pending.length === 0) {
            message.className = "muted";
            message.textContent = "Gönderilecek kayıt yok.";
            return;
        }
        busy(true);
        let dispatching = false;
        try {
            const saved = await persist();
            const preview = await api(`/worklog/${draft.date}/preview`);
            const detail = preview.entries.map(e => `${e.backend} · ${e.context.profile} · ${e.context.actor} · ${e.context.site}\n${e.issue} · ${e.date} ${e.start} ${e.utc_offset || "(sunucu yerel saati)"} · ${e.minutes} dk\n${e.comment} ${e.marker}\n${JSON.stringify(e.attributes)}`).join("\n\n");
            if (!preview.entries.length || !await confirmWorklogPreview(preview.observe_only ? "Sadece mevcut marker doğrulanacak; yeni kayıt gönderilmeyecek.\n\n" + detail : detail, preview.observe_only)) {
                drawDraft(body, saved);
                return;
            }
            dispatching = true;
            drawDraft(body, await api(`/worklog/${draft.date}/send`, { method: "POST", body: JSON.stringify({ expected: preview.expected, confirmed: true }) }));
            void refreshStatus();
        }
        catch (error) {
            if (dispatching) {
                unresolvedSend = true;
                try {
                    const latest = await api(`/worklog/${draft.date}`);
                    drawDraft(body, latest);
                    body.prepend(h("p", { class: "error", textContent: String(error.message) }));
                    return;
                }
                catch { /* show original failure; stale revision cannot authorize another send */ }
            }
            message.className = "error";
            message.textContent = String(error.message);
            busy(false);
        }
    });
    rebuild.addEventListener("click", () => void prepareDraft(body, rebuild));
    // Lets a tracked timer session add its minutes to this draft.
    draftApi = {
        date: draft.date,
        add: async (key, minutes) => {
            const existing = rows.find((r) => !r.removed && r.entry.key === key);
            if (existing) {
                if (existing.entry.status !== "draft")
                    throw new Error(`${key} daha önce gönderilmeye çalışılmış; satır kilitli.`);
                existing.minutes.value = String((Number(existing.minutes.value) || 0) + minutes);
            }
            else {
                addRow({ key, summary: "", minutes, comment: "", commits: 0, from_jira: false, status: "draft" });
            }
            updateTotal();
            drawDraft(body, await persist());
        },
    };
    body.replaceChildren(h("div", { class: "wl-draft-header" }, h("div", {}, h("h2", { textContent: "Worklog taslağı" }), h("p", { class: "muted small", textContent: `Hazırlandı: ${draft.prepared_at.slice(0, 16).replace("T", " ")} · daha önce girilmiş: ${duration(draft.already_logged_minutes)}` })), h("div", { class: "bar inline" }, pill(`${draft.entries.filter(e => e.status === "sent").length} gönderildi`, "done"), pill(`${remaining} bekliyor`, remaining ? "indeterminate" : ""))), cooldownNote, worklogInventoryPanel(draft), ...draft.warnings.map((w) => h("p", { class: "warn", textContent: w })), h("div", { class: "wl-table-scroll", tabIndex: 0, ariaLabel: "Worklog kayıtları" }, h("table", { class: "wl-table" }, h("colgroup", {}, ...["wl-key", "wl-summary", "wl-mins", "wl-comment", "wl-status", "wl-remove"].map(c => h("col", { class: c }))), h("thead", {}, h("tr", {}, ...["İş", "Başlık", "Dakika", "Açıklama", "Durum", ""].map(t => h("th", { textContent: t })))), tbody)), h("div", { class: "bar wl-add" }, newKey, add), h("div", { class: "bar wl-actions" }, total, h("span", { class: "grow" }), rebuild, save, send), message);
    updateTotal();
}
// ---------- Live versions ----------
// Same list pist shows under "Canlı sürümler"; radar keeps it in a shared file.
async function renderLive() {
    if (activeScreen !== 'live')
        return;
    const target = view;
    const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    target.replaceChildren(body);
    const message = h("p", {});
    const save = async (service, reference, button) => {
        button.disabled = true;
        message.className = "";
        message.textContent = "";
        try {
            const live = await api(`/live/${encodeURIComponent(service)}`, {
                method: "PUT",
                body: JSON.stringify({ reference }),
            });
            draw(live);
        }
        catch (error) {
            message.className = "error";
            message.textContent = String(error.message);
            button.disabled = false;
        }
    };
    let check = await api("/releases/check").catch(() => null);
    let current = null;
    const checkButton = h("button", { type: "button", textContent: "Güncelliği kontrol et" });
    checkButton.addEventListener("click", async () => {
        checkButton.disabled = true;
        checkButton.textContent = "Kontrol ediliyor…";
        message.className = "";
        message.textContent = "";
        try {
            check = await api("/releases/check", { method: "POST" });
        }
        catch (error) {
            message.className = "error";
            message.textContent = String(error.message);
        }
        checkButton.disabled = false;
        checkButton.textContent = "Güncelliği kontrol et";
        if (current)
            draw(current);
    });
    const STATUS = {
        current: ["güncel", "ok"],
        outdated: ["yeni release var", "warn"],
        not_found: ["branch bulunamadı", "bad"],
        not_branch: ["branch değil, atlandı", "muted"],
        no_repo: ["repo tanımsız", "muted"],
        error: ["hata", "bad"],
    };
    const freshness = (service, reference) => {
        const c = check?.services.find((s) => s.service === service);
        if (!c)
            return h("span", { class: "muted", textContent: "-" });
        if (c.live !== reference)
            return h("span", { class: "muted", textContent: "değişti, tekrar kontrol et" });
        const [label, cls] = STATUS[c.status] ?? [c.status, "muted"];
        const extra = c.status === "outdated" ? `: ${c.newer.join(", ")}${c.newer_count > c.newer.length ? ` (+${c.newer_count - c.newer.length})` : ""}` : "";
        return h("span", { class: cls, textContent: label + extra, title: c.error ?? c.repo ?? "" });
    };
    const draw = (live) => {
        current = live;
        const rows = Object.entries(live.services).map(([service, reference]) => {
            const input = h("input", { class: "ref", value: reference, title: reference, ariaLabel: `${service} canlı sürümü` });
            const set = h("button", { type: "button", textContent: "Kaydet" });
            const remove = h("button", { type: "button", class: "ghost", textContent: "Sil" });
            set.addEventListener("click", () => void save(service, input.value.trim(), set));
            remove.addEventListener("click", () => void save(service, "", remove));
            return h("tr", {}, h("td", { class: "key", textContent: service }), h("td", { class: "ref" }, input), h("td", {}, freshness(service, reference)), h("td", { class: "actions" }, set, remove));
        });
        const newService = h("input", { placeholder: "servis" });
        const newRef = h("input", { class: "grow ref", placeholder: "origin/release/…" });
        const add = h("button", { type: "button", textContent: "Ekle" });
        add.addEventListener("click", () => void save(newService.value.trim(), newRef.value.trim(), add));
        body.replaceChildren(h("div", { class: "bar" }, h("span", { class: "muted grow", textContent: `pist ve radar ile ortak liste: ${live.path}` }), check && h("span", { class: "muted", textContent: `Son kontrol: ${check.checked_at.slice(0, 16).replace("T", " ")}` }), checkButton), h("p", { class: "muted small", textContent: "Yeni Jira işlerinde ajan yönergesi, doğru servis ve ortam kaydını seçip başlangıç commit SHA’sını doğrulamayı ister. Örn. order-dev ve order-test ayrı kayıtlar olabilir. Liste otomatik deploy kanıtı değildir; Hangar mevcut işlere dokunmaz." }), rows.length === 0
            ? h("p", { class: "muted", textContent: "Liste boş." })
            : h("table", { class: "live" }, h("thead", {}, h("tr", {}, ...["Servis", "Tag / branch", "Güncellik", ""].map((t) => h("th", { textContent: t })))), h("tbody", {}, ...rows)), h("div", { class: "bar" }, newService, newRef, add), message);
    };
    try {
        draw(await api("/live?refresh=1"));
    }
    catch (error) {
        showError(body, error);
    }
}
const MASK = "••••••";
const cmp = {
    tab: "dashboard",
    overview: null,
    service: "",
    comparison: "",
    mode: "key",
    filter: "diff",
    find: "",
};
function envLabel(o, id) {
    const e = o?.environments.find((x) => x.id === id);
    return e ? e.label || e.id : id;
}
function subTabs(items, current, pick) {
    return h("div", { class: "bar subtabs" }, ...items.map(([id, label]) => {
        const b = h("button", { type: "button", class: `chip${id === current ? " on" : ""}`, textContent: label });
        b.addEventListener("click", () => pick(id));
        return b;
    }));
}
async function renderCompare() {
    if (activeScreen !== 'compare')
        return;
    const target = view;
    const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    const tabs = [
        ["story", "Story kontrolü"],
        ["dashboard", "Dashboard"],
        ["diff", "Karşılaştır"],
        ["history", "Geçmiş"],
        ["exclusions", "İstisnalar"],
        ["settings", "Ayarlar"],
    ];
    target.replaceChildren(subTabs(tabs, cmp.tab, (id) => {
        cmp.tab = id;
        void renderCompare();
    }), body);
    try {
        if (cmp.tab === "diff")
            await drawDiff(body);
        else if (cmp.tab === "story")
            await drawStory(body);
        else if (cmp.tab === "history")
            await drawHistory(body);
        else if (cmp.tab === "exclusions")
            await drawExclusions(body);
        else if (cmp.tab === "settings")
            await drawCompareSettings(body);
        else
            await drawDashboard(body);
    }
    catch (error) {
        showError(body, error);
    }
}
function openDiff(service, comparison) {
    cmp.service = service;
    cmp.comparison = comparison;
    cmp.tab = "diff";
    void renderCompare();
}
function cellContent(cell) {
    if (!cell)
        return h("span", { class: "muted", textContent: "-" });
    if (cell.error)
        return h("span", { class: "error", textContent: "hata", title: cell.error });
    if (cell.state === "missing_both")
        return h("span", { class: "muted", textContent: "dosya yok" });
    const s = cell.summary;
    const parts = compact([
        !cell.left_exists && h("span", { class: "warn", textContent: "sol yok " }),
        !cell.right_exists && h("span", { class: "warn", textContent: "sağ yok " }),
        s.changed > 0 && h("span", { class: "d-changed", textContent: `~${s.changed} ` }),
        s.removed > 0 && h("span", { class: "d-removed", textContent: `−${s.removed} ` }),
        s.added > 0 && h("span", { class: "d-added", textContent: `+${s.added} ` }),
        s.excluded > 0 && h("span", { class: "muted", textContent: `⊘${s.excluded}` }),
    ]);
    if (cell.state === "same")
        return h("span", { class: "ok", textContent: "✓ aynı" });
    return parts.length ? h("span", {}, ...parts) : h("span", { class: "warn", textContent: "karşılaştırılamadı" });
}
async function drawDashboard(body) {
    const o = await api("/compare/overview");
    cmp.overview = o;
    if (o.services.length === 0 || o.comparisons.length === 0) {
        body.replaceChildren(emptyState("Karşılaştırma tanımlı değil", "Ortam config'lerini yan yana görmek için ted.toml içinde [compare] ortamlarını, karşılaştırmalarını ve servislerini tanımlayın. Ayarlar > Kılavuz bölümünde hazır örnek var.", openSettingsButton()));
        return;
    }
    let diffs = 0;
    let missing = 0;
    let clean = 0;
    for (const row of Object.values(o.cells))
        for (const c of Object.values(row)) {
            diffs += c.summary.total;
            if (!c.complete)
                missing++;
            else if (c.state === "same")
                clean++;
        }
    const kpi = (label, value, kind = "") => h("div", { class: `kpi ${kind}` }, h("b", { textContent: String(value) }), h("span", { textContent: label }));
    const groups = [
        ["Application", (c) => c.file === "application" && !c.live],
        ["Application · LIVE", (c) => c.file === "application" && c.live],
        ["Values", (c) => c.file === "values" && !c.live],
        ["Values · LIVE", (c) => c.file === "values" && c.live],
    ];
    const matrices = groups.flatMap(([title, match]) => {
        const cols = o.comparisons.filter(match);
        if (cols.length === 0)
            return [];
        return [
            h("h3", { textContent: title }),
            h("table", { class: "matrix" }, h("thead", {}, h("tr", {}, h("th", { textContent: "Servis" }), ...cols.map((c) => h("th", { textContent: c.label })))), h("tbody", {}, ...o.services.map((s) => h("tr", {}, h("td", { class: "key", textContent: s.label }), ...cols.map((c) => {
                const td = h("td", { class: "cell", tabIndex: 0, title: `${s.label} · ${c.label}` }, cellContent(o.cells[s.id]?.[c.id]));
                td.addEventListener("click", () => openDiff(s.id, c.id));
                td.addEventListener("keydown", (e) => {
                    if (e.key === "Enter")
                        openDiff(s.id, c.id);
                });
                return td;
            }))))),
        ];
    });
    const branches = o.branches.length
        ? h("div", { class: "panel-lite" }, h("h3", { textContent: "Karşılaştırılan branch'ler" }), ...o.branches.map((e) => h("div", { class: "branchrow" }, h("b", { textContent: envLabel(o, e.env) }), ...e.branches.map((b) => h("span", { class: "pill", textContent: `⎇ ${b.branch} (${b.services.length})`, title: b.services.join(", ") })))))
        : null;
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    refresh.addEventListener("click", () => void renderCompare());
    body.replaceChildren(...compact([
        h("div", { class: "kpis" }, kpi("servis", o.services.length), kpi("karşılaştırma", o.comparisons.length), kpi("açık fark", diffs, diffs ? "warn" : ""), kpi("aynı", clean, "ok"), kpi("eksik dosya", missing, missing ? "bad" : ""), h("span", { class: "grow" }), refresh),
        h("p", { class: "muted small", textContent: "~ farklı · − yalnız solda · + yalnız sağda · ⊘ istisna. Hücreye tıklayınca karşılaştırma açılır." }),
        ...matrices,
        branches,
    ]));
}
function fileBox(f, side, d, panel) {
    const g = f.git;
    const readOnly = !!f.reference;
    const base = `/compare/git/${encodeURIComponent(d.service)}/${encodeURIComponent(d.comparison)}/${side}`;
    const act = async (body, button) => {
        button.disabled = true;
        try {
            const r = await api(base, { method: "POST", body: JSON.stringify(body) });
            cmp.overview = null;
            await renderCompare();
            view.firstElementChild?.after(h("p", { class: "ok", textContent: r.message }));
        }
        catch (error) {
            showError(panel, error);
            button.disabled = false;
        }
    };
    const dialog = async (kind) => {
        panel.replaceChildren(h("p", { class: "muted", textContent: "Git bilgisi okunuyor…" }));
        let st;
        try {
            st = await api(base);
        }
        catch (error) {
            showError(panel, error);
            return;
        }
        const cancel = h("button", { type: "button", textContent: "Vazgeç" });
        cancel.addEventListener("click", () => panel.replaceChildren());
        const ok = h("button", { type: "button", class: "primary" });
        const box = h("div", { class: "panel confirm" }, h("h3", { textContent: `${envLabel(cmp.overview, f.env)} · ${st.root}` }));
        if (kind === "checkout") {
            const sel = h("select", {}, h("optgroup", { label: "Yerel" }, ...st.local.map((b) => h("option", { value: b, textContent: b }))), h("optgroup", { label: "origin" }, ...st.remote.map((b) => h("option", { value: b, textContent: b }))));
            if (st.branch)
                sel.value = st.branch;
            ok.textContent = "Branch değiştir";
            ok.disabled = st.changes.length > 0;
            ok.addEventListener("click", () => void act({ action: "checkout", branch: sel.value }, ok));
            box.append(h("p", { class: "muted small", textContent: "Checkout aynı repoyu kullanan IDE ve diğer ekranları da etkiler. origin seçilirse yerel takip branch'i açılır." }), ...compact([st.changes.length > 0 && h("p", { class: "warn", textContent: `${st.changes.length} commitlenmemiş/takipsiz dosya var; branch değiştirilemez (otomatik stash yok).` })]), h("div", { class: "bar" }, sel, h("span", { class: "grow" }), cancel, ok));
        }
        else if (kind === "branch") {
            const name = h("input", { class: "grow", placeholder: "feature/PROJ-123-config" });
            ok.textContent = "Branch aç";
            ok.addEventListener("click", () => void act({ action: "branch", branch: name.value.trim() }, ok));
            box.append(h("p", { class: "muted small", textContent: `Şu anki commit'ten (${st.branch ?? "detached"}) yeni branch açılır; değişiklikler yeni branch'e taşınır.` }), h("div", { class: "bar" }, name, cancel, ok));
        }
        else if (kind === "stash") {
            const checks = st.changes.map(([code, path]) => {
                const c = h("input", { type: "checkbox", checked: true });
                c.dataset.path = path;
                return h("label", { class: "mono small" }, c, ` ${code} ${path}`);
            });
            const msg = h("input", { class: "grow", placeholder: "Stash mesajı (isteğe bağlı)" });
            ok.textContent = "Stash'le";
            ok.disabled = st.changes.length === 0 || st.conflicts;
            ok.addEventListener("click", () => {
                const picked = checks.map((l) => l.querySelector("input")).filter((c) => c.checked).map((c) => c.dataset.path ?? "");
                void act({ action: "stash", message: msg.value, files: picked.length === checks.length ? [] : picked }, ok);
            });
            const list = st.stashes.map((x) => {
                const apply = h("button", { type: "button", class: "small-btn", textContent: "Uygula", title: "Stash'i uygular, stash saklanır" });
                const pop = h("button", { type: "button", class: "small-btn", textContent: "Uygula ve sil", title: "Temiz uygulanırsa stash silinir; conflict olursa saklanır" });
                const drop = h("button", { type: "button", class: "small-btn", textContent: "Sil" });
                apply.addEventListener("click", () => void act({ action: "stashapply", index: x.index, pop: false }, apply));
                pop.addEventListener("click", () => void act({ action: "stashapply", index: x.index, pop: true }, pop));
                let armed = false;
                drop.addEventListener("click", () => {
                    if (!armed) {
                        armed = true;
                        drop.textContent = "Emin misin?";
                        return;
                    }
                    void act({ action: "stashdrop", index: x.index }, drop);
                });
                return h("div", { class: "bar" }, h("span", { class: "mono small grow", textContent: `stash@{${x.index}} ${x.message}` }), apply, pop, drop);
            });
            box.append(...compact([
                st.conflicts && h("p", { class: "error", textContent: "Çözülmemiş conflict var; önce çözün." }),
                st.changes.length === 0 && h("p", { class: "muted", textContent: "Stash'lenecek değişiklik yok." }),
                h("div", { class: "checks" }, ...checks),
                h("div", { class: "bar" }, msg, cancel, ok),
                h("h4", { textContent: `Stash'ler (${st.stashes.length})` }),
                st.stashes.length === 0 && h("p", { class: "muted", textContent: "Stash yok." }),
                h("p", { class: "muted small", textContent: "Takipsiz dosyalar da stash'lenir. Uygulama conflict çıkarırsa stash silinmez; Conflict düğmesinden çözün." }),
            ]), ...list);
        }
        else if (kind === "conflicts") {
            const area = h("div");
            const label = "Gelen";
            const openFile = async (file) => {
                area.replaceChildren(h("p", { class: "muted", textContent: "Okunuyor…" }));
                let v;
                try {
                    v = await api(`${base}/conflict?file=${encodeURIComponent(file)}`);
                }
                catch (error) {
                    showError(area, error);
                    return;
                }
                const picks = [];
                const parts = v.segments.map((seg) => {
                    if (seg.kind === "text")
                        return h("pre", { class: "mono small muted", textContent: seg.lines.join("\n") });
                    const idx = picks.length;
                    picks.push("ours");
                    const radios = [["ours", "Bizim"], ["theirs", label], ["both", "İkisi (bizim, gelen)"], ["bothreversed", "İkisi (gelen, bizim)"], ["neither", "Hiçbiri"]].map(([val, text]) => {
                        const r = h("input", { type: "radio", name: `blk-${file}-${idx}`, checked: val === "ours" });
                        r.addEventListener("change", () => (picks[idx] = val));
                        return h("label", { class: "small" }, r, ` ${text} `);
                    });
                    return h("div", { class: "panel" }, h("div", { class: "split" }, h("div", {}, h("b", { textContent: "Bizim (mevcut)" }), h("pre", { class: "mono small d-removed", textContent: seg.ours.join("\n") || "(boş)" })), h("div", {}, h("b", { textContent: label }), h("pre", { class: "mono small d-added", textContent: seg.theirs.join("\n") || "(boş)" }))), h("div", { class: "bar" }, ...radios));
                });
                const save = h("button", { type: "button", class: "primary", textContent: "Çözümü kaydet" });
                save.addEventListener("click", () => void act({ action: "resolveblocks", file, choices: picks }, save));
                area.replaceChildren(h("h4", { class: "mono", textContent: file }), ...parts, h("div", { class: "bar" }, h("span", { class: "grow" }), save));
            };
            const rows = st.conflict_files.map((file) => {
                const mine = h("button", { type: "button", class: "small-btn", textContent: "Hepsi bizim" });
                const theirs = h("button", { type: "button", class: "small-btn", textContent: `Hepsi ${label.toLowerCase()}` });
                const blocks = h("button", { type: "button", class: "small-btn", textContent: "Blokları çöz" });
                mine.addEventListener("click", () => void act({ action: "resolvefile", file, take: "ours" }, mine));
                theirs.addEventListener("click", () => void act({ action: "resolvefile", file, take: "theirs" }, theirs));
                blocks.addEventListener("click", () => void openFile(file));
                return h("div", { class: "bar" }, h("span", { class: "mono small grow", textContent: file }), blocks, mine, theirs);
            });
            box.append(...compact([
                st.operation && h("p", { class: "warn", textContent: `Devam eden işlem: ${st.operation}` }),
                rows.length === 0 && h("p", { class: "muted", textContent: "Çözülmemiş conflict yok." }),
            ]), ...rows, area, h("p", { class: "muted small", textContent: "Çözülen dosya git'e eklenir ama commitlenmez; Commit düğmesiyle commitleyin. Gizli değerler maskeli gösterilir ve dosyadan olduğu gibi alınır." }), h("div", { class: "bar" }, cancel));
        }
        else {
            const rel = (f.path ?? "").replace(/\\/g, "/");
            const checks = st.changes.map(([code, path]) => {
                const c = h("input", { type: "checkbox", checked: rel.endsWith("/" + path) });
                c.dataset.path = path;
                return h("label", { class: "mono small" }, c, ` ${code} ${path}`);
            });
            const msg = h("input", { class: "grow", placeholder: "Commit mesajı" });
            const protectedBranch = /^(master|main|develop|release\/.*)$/.test(st.branch ?? "");
            ok.textContent = "Commit";
            ok.disabled = st.changes.length === 0 || st.conflicts || !st.branch;
            ok.addEventListener("click", () => {
                const files = checks.map((l) => l.querySelector("input")).filter((c) => c.checked).map((c) => c.dataset.path ?? "");
                void act({ action: "commit", files, message: msg.value }, ok);
            });
            box.append(...compact([
                st.changes.length === 0 && h("p", { class: "muted", textContent: "Değişiklik yok." }),
                !st.branch && h("p", { class: "warn", textContent: "Detached HEAD: önce branch açın." }),
                st.conflicts && h("p", { class: "error", textContent: "Çözülmemiş conflict var." }),
                protectedBranch && h("p", { class: "warn", textContent: `Dikkat: ${st.branch} korumalı bir branch olabilir.` }),
                h("div", { class: "checks" }, ...checks),
                h("p", { class: "muted small", textContent: "Yalnız seçilen dosyalar commitlenir; push yapılmaz." }),
                h("div", { class: "bar" }, msg, cancel, ok),
            ]));
        }
        panel.replaceChildren(box);
    };
    const buttons = g.root && !readOnly
        ? h("div", { class: "bar inline" }, ...[
            ["Fetch", (b) => void act({ action: "fetch" }, b)],
            ["Branch değiştir", () => void dialog("checkout")],
            ["Branch aç", () => void dialog("branch")],
            ["Stash", () => void dialog("stash")],
            ["Conflict", () => void dialog("conflicts")],
            ["Commit", () => void dialog("commit")],
        ].map(([label, fn]) => {
            const b = h("button", { type: "button", class: "small-btn", textContent: label });
            b.addEventListener("click", () => fn(b));
            return b;
        }))
        : null;
    const gitLine = h("div", { class: "small" });
    const drawGit = (g) => {
        gitLine.replaceChildren(g.branch || g.commit ? `⎇ ${g.branch ?? "(detached)"}@${g.commit ?? "?"}` : "git deposu değil", readOnly ? h("span", { class: "muted", textContent: " · git ref'inden okunur (salt okunur)" }) : "", g.ahead ? ` ↑${g.ahead}` : "", g.behind ? ` ↓${g.behind}` : "", g.dirty ? h("span", { class: "warn", textContent: " · commitlenmemiş değişiklik" }) : "");
    };
    drawGit(g);
    // ahead/behind and "dirty" need git processes: fetch them after the diff is on screen.
    if (g.root)
        void api(`/compare/gitdetail/${encodeURIComponent(d.service)}/${encodeURIComponent(d.comparison)}/${side}`)
            .then((full) => {
            if (gitLine.isConnected)
                drawGit(full);
        })
            .catch(() => { });
    return h("div", { class: "filebox" }, h("div", {}, h("b", { textContent: envLabel(cmp.overview, f.env) }), " ", f.format ? pill(f.format) : null, f.exists ? null : pill("dosya yok", "failed")), h("div", { class: "mono small path", textContent: f.path ?? "(yol tanımlı değil)", title: f.path ?? "" }), gitLine, ...f.errors.map((e) => h("div", { class: "error small", textContent: e })), buttons);
}
async function drawDiff(body) {
    // Only the pickers are needed here: the cheap index, not the whole overview.
    if (!cmp.overview)
        cmp.overview = await api("/compare/index");
    const o = cmp.overview;
    if (!cmp.service)
        cmp.service = o.services[0]?.id ?? "";
    if (!cmp.comparison)
        cmp.comparison = o.comparisons[0]?.id ?? "";
    const service = h("select", { ariaLabel: "Servis" }, ...o.services.map((s) => h("option", { value: s.id, textContent: s.label })));
    service.value = cmp.service;
    const comparison = h("select", { ariaLabel: "Karşılaştırma" }, ...o.comparisons.map((c) => h("option", { value: c.id, textContent: `${c.label}${c.file === "values" ? " · values" : ""}` })));
    comparison.value = cmp.comparison;
    const reload = () => {
        cmp.service = service.value;
        cmp.comparison = comparison.value;
        void renderCompare();
    };
    service.addEventListener("change", reload);
    comparison.addEventListener("change", reload);
    const content = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    body.replaceChildren(h("div", { class: "bar" }, service, comparison), content);
    if (!cmp.service || !cmp.comparison) {
        content.replaceChildren(h("p", { class: "muted", textContent: "Ayarlarda servis veya karşılaştırma yok." }));
        return;
    }
    const d = await api(`/compare/diff/${encodeURIComponent(cmp.service)}/${encodeURIComponent(cmp.comparison)}`);
    const selected = new Set();
    const message = h("div");
    const counts = {
        all: d.rows.length,
        diff: d.summary.total,
        removed: d.summary.removed,
        added: d.summary.added,
        excluded: d.summary.excluded,
    };
    const matches = (r) => {
        const q = cmp.find.trim().toLowerCase();
        if (q && !r.key.toLowerCase().includes(q) && !(r.left?.value ?? "").toLowerCase().includes(q) && !(r.right?.value ?? "").toLowerCase().includes(q))
            return false;
        switch (cmp.filter) {
            case "all":
                return true;
            case "diff":
                return r.status !== "same" && !r.excluded_by;
            case "excluded":
                return !!r.excluded_by;
            default:
                return r.status === cmp.filter && !r.excluded_by;
        }
    };
    const filterChips = h("span", { class: "bar inline" });
    const table = h("div");
    const bulk = h("span", { class: "bar inline" });
    const find = h("input", { type: "search", value: cmp.find, placeholder: "Anahtar veya değer ara", ariaLabel: "Ara" });
    find.addEventListener("input", () => {
        cmp.find = find.value;
        drawRows();
    });
    const modes = h("span", { class: "bar inline" });
    const drawControls = () => {
        filterChips.replaceChildren(...[["all", "Hepsi"], ["diff", "Farklı"], ["removed", "Sadece solda"], ["added", "Sadece sağda"], ["excluded", "İstisna"]].map(([id, label]) => {
            const b = h("button", { type: "button", class: `chip${cmp.filter === id ? " on" : ""}` }, `${label} `, h("span", { class: "muted", textContent: String(counts[id]) }));
            b.addEventListener("click", () => {
                cmp.filter = id;
                drawControls();
                drawRows();
            });
            return b;
        }));
        modes.replaceChildren(...[["key", "Anahtar"], ["line", "Satır"]].map(([id, label]) => {
            const b = h("button", { type: "button", class: `chip${cmp.mode === id ? " on" : ""}`, textContent: label });
            b.addEventListener("click", () => {
                cmp.mode = id;
                drawControls();
                drawRows();
            });
            return b;
        }));
        const toRight = h("button", { type: "button", textContent: `Seçilenleri → ${envLabel(o, d.right.env)}`, disabled: selected.size === 0 });
        const toLeft = h("button", { type: "button", textContent: `← ${envLabel(o, d.left.env)}`, disabled: selected.size === 0 });
        toRight.addEventListener("click", () => confirmMove("right", [...selected]));
        toLeft.addEventListener("click", () => confirmMove("left", [...selected]));
        bulk.replaceChildren(h("span", { class: "muted small", textContent: `${selected.size} seçili` }), toRight, toLeft);
    };
    const addExclusion = async (key) => {
        const list = await api("/compare/exclusions");
        list.push({ id: "", pattern: key, kind: "glob", service: d.service, comparison: d.comparison, ignore: "all", note: "", enabled: true });
        await api("/compare/exclusions", { method: "PUT", body: JSON.stringify(list) });
        cmp.overview = null;
        void renderCompare();
    };
    const drawRows = () => {
        if (cmp.mode === "line") {
            table.replaceChildren(lineView(d, message, o));
            return;
        }
        const rows = d.rows.filter(matches);
        if (rows.length === 0) {
            table.replaceChildren(h("p", { class: "muted", textContent: !d.complete ? "Dosyalardan biri yok veya okunamadı; bu bir eşitlik sonucu değildir." : d.summary.total === 0 && cmp.filter === "diff" ? "Fark yok." : "Filtreye uyan anahtar yok." }));
            return;
        }
        const all = h("input", { type: "checkbox", ariaLabel: "Hepsini seç" });
        all.checked = rows.filter((r) => r.movable).every((r) => selected.has(r.key));
        all.addEventListener("change", () => {
            rows.filter((r) => r.movable && r.status !== "same").forEach((r) => (all.checked ? selected.add(r.key) : selected.delete(r.key)));
            drawControls();
            drawRows();
        });
        table.replaceChildren(h("table", { class: "diff" }, h("thead", {}, h("tr", {}, h("th", {}, all), h("th", { textContent: "Anahtar" }), h("th", { textContent: envLabel(o, d.left.env) }), h("th", {}), h("th", { textContent: envLabel(o, d.right.env) }), h("th", {}))), h("tbody", {}, ...rows.map((r) => {
            const box = h("input", { type: "checkbox", checked: selected.has(r.key), disabled: !r.movable, ariaLabel: `${r.key} seç` });
            box.addEventListener("change", () => {
                if (box.checked)
                    selected.add(r.key);
                else
                    selected.delete(r.key);
                drawControls();
            });
            const right = h("button", { type: "button", class: "ghost", textContent: "→", title: `${envLabel(o, d.right.env)} tarafına taşı`, disabled: !r.movable || r.status === "same" });
            const left = h("button", { type: "button", class: "ghost", textContent: "←", title: `${envLabel(o, d.left.env)} tarafına taşı`, disabled: !r.movable || r.status === "same" });
            right.addEventListener("click", () => confirmMove("right", [r.key]));
            left.addEventListener("click", () => confirmMove("left", [r.key]));
            const ex = h("button", { type: "button", class: "ghost", textContent: "⊘", title: r.excluded_by ? "İstisnada" : "İstisnaya ekle", disabled: !!r.excluded_by || r.status === "same" });
            ex.addEventListener("click", () => void addExclusion(r.key).catch((e) => showError(message, e)));
            const val = (side) => h("td", { class: `val${side ? "" : " none"}`, textContent: side ? side.value : "—", title: side ? `satır ${side.line}` : "yok" });
            return h("tr", { class: `st-${r.status}${r.excluded_by ? " excluded" : ""}` }, h("td", {}, box), h("td", { class: "mono key", textContent: r.key, title: r.movable ? r.key : "Liste öğesi: elle düzenleyin" }), val(r.left), h("td", { class: "nowrap" }, right, left), val(r.right), h("td", {}, ex));
        }))));
    };
    const confirmMove = (to, keys) => {
        const src = to === "right" ? "left" : "right";
        const rows = d.rows.filter((r) => keys.includes(r.key));
        const inputs = new Map();
        const dialog = h("div", { class: "panel confirm" }, h("h3", { textContent: `${rows.length} anahtar ${envLabel(o, d[src].env)} → ${envLabel(o, d[to].env)}` }), h("p", { class: "muted small", textContent: `Hedef dosya: ${d[to].path ?? "-"}. Önce yedek alınır ve doğrulanır; Geçmiş'ten geri alınabilir. Kaynakta olmayan anahtar yalnız bu onayla hedeften silinir.` }), h("table", {}, h("thead", {}, h("tr", {}, ...["Anahtar", "Şimdiki", "Yeni değer"].map((t) => h("th", { textContent: t })))), h("tbody", {}, ...rows.map((r) => {
            const source = r[src];
            const current = r[to];
            if (!source)
                return h("tr", {}, h("td", { class: "mono", textContent: r.key }), h("td", { textContent: current?.value ?? "—" }), h("td", { class: "d-removed", textContent: "silinecek" }));
            const masked = source.value === MASK;
            const input = h("input", { class: "grow", value: masked ? "" : source.value, placeholder: masked ? "boş bırakılırsa kaynaktaki gizli değer kopyalanır" : "" });
            const original = input.value;
            inputs.set(r.key, input);
            input.dataset.original = original;
            return h("tr", {}, h("td", { class: "mono", textContent: r.key }), h("td", { class: "val", textContent: current?.value ?? "—" }), h("td", {}, input));
        }))));
        const deletes = rows.filter((r) => !r[src]).length;
        const ok = h("button", { type: "button", class: "primary", textContent: deletes ? `Taşı ve ${deletes} anahtarı sil` : "Taşı" });
        const cancel = h("button", { type: "button", textContent: "Vazgeç" });
        const note = h("div");
        dialog.append(h("div", { class: "bar" }, h("span", { class: "grow" }), cancel, ok), note);
        cancel.addEventListener("click", () => dialog.remove());
        ok.addEventListener("click", async () => {
            const overrides = {};
            for (const [key, input] of inputs)
                if (input.value !== input.dataset.original && input.value !== "")
                    overrides[key] = input.value;
            ok.disabled = true;
            try {
                const entry = await api("/compare/apply", { method: "POST", body: JSON.stringify({ service: d.service, comparison: d.comparison, to, keys, overrides, allow_delete: deletes > 0 }) });
                cmp.overview = null;
                await renderCompare();
                view.firstElementChild?.after(h("p", { class: "ok", textContent: `${entry.keys.length} anahtar yazıldı (${entry.file}). Geçmiş'ten geri alabilirsiniz.` }));
            }
            catch (error) {
                showError(note, error);
                ok.disabled = false;
            }
        });
        message.replaceChildren(dialog);
        dialog.scrollIntoView({ block: "nearest" });
    };
    drawControls();
    drawRows();
    content.replaceChildren(h("div", { class: "files" }, fileBox(d.left, "left", d, message), h("div", { class: "vs", textContent: "↔" }), fileBox(d.right, "right", d, message)), h("div", { class: "bar" }, filterChips, find, h("span", { class: "grow" }), modes), h("div", { class: "bar" }, bulk), message, table);
}
const mergeDrafts = new Map();
const items = (lines) => lines.map((x) => (x.src ? { s: x.src.s, i: x.src.i } : { t: x.t }));
const sideDirty = (m, side) => JSON.stringify(items(m[side])) !== m.base[side];
/** Aligned line diff: common prefix/suffix are trimmed, the middle uses an LCS table. Paired delete+add runs become "mod". */
function alignLines(a, b) {
    let p = 0;
    while (p < a.length && p < b.length && a[p].k === b[p].k)
        p++;
    let q = 0;
    while (q < a.length - p && q < b.length - p && a[a.length - 1 - q].k === b[b.length - 1 - q].k)
        q++;
    const n = a.length - p - q;
    const m = b.length - p - q;
    if (n * m > 6000000)
        return null;
    const w = m + 1;
    const t = new Uint32Array((n + 1) * w);
    for (let i = n - 1; i >= 0; i--)
        for (let j = m - 1; j >= 0; j--)
            t[i * w + j] = a[p + i].k === b[p + j].k ? t[(i + 1) * w + j + 1] + 1 : Math.max(t[(i + 1) * w + j], t[i * w + j + 1]);
    const rows = [];
    for (let i = 0; i < p; i++)
        rows.push({ l: i, r: i, cls: "", h: -1 });
    let i = 0;
    let j = 0;
    while (i < n || j < m) {
        if (i < n && j < m && a[p + i].k === b[p + j].k) {
            rows.push({ l: p + i, r: p + j, cls: "", h: -1 });
            i++;
            j++;
            continue;
        }
        const dels = [];
        const adds = [];
        while ((i < n || j < m) && !(i < n && j < m && a[p + i].k === b[p + j].k)) {
            if (j >= m || (i < n && t[(i + 1) * w + j] >= t[i * w + j + 1]))
                dels.push(p + i++);
            else
                adds.push(p + j++);
        }
        for (let k = 0; k < Math.max(dels.length, adds.length); k++)
            rows.push({ l: dels[k] ?? null, r: adds[k] ?? null, cls: dels[k] != null && adds[k] != null ? "mod" : dels[k] != null ? "del" : "add", h: -1 });
    }
    for (let k = 0; k < q; k++)
        rows.push({ l: a.length - q + k, r: b.length - q + k, cls: "", h: -1 });
    return rows;
}
function lineView(d, message, o) {
    const key = `${d.service}|${d.comparison}`;
    const toLines = (f, side) => (f.exists ? f.lines : []).map((t, i) => {
        const hash = f.secret_lines[i];
        return { t, k: hash ? `${t}\0${hash}` : t, src: { s: side, i }, secret: !!hash };
    });
    let m = mergeDrafts.get(key);
    if (!m || m.hashes.left !== d.left.hash || m.hashes.right !== d.right.hash) {
        const left = toLines(d.left, "left");
        const right = toLines(d.right, "right");
        m = { left, right, base: { left: JSON.stringify(items(left)), right: JSON.stringify(items(right)) }, hashes: { left: d.left.hash, right: d.right.hash }, undo: [], redo: [], cur: -1, edit: false, onlyDiffs: localStorage.getItem("ted.compare.hideSame") !== "0", open: new Set() };
        mergeDrafts.set(key, m);
    }
    const state = m;
    const writable = { left: d.left.exists && !d.left.reference, right: d.right.exists && !d.right.reference };
    const root = h("div", { class: "mg", tabIndex: 0 });
    const bar = h("div", { class: "bar mg-bar" });
    const grid = h("div", { class: "mg-grid" });
    const scroll = h("div", { class: "mg-scroll" }, grid);
    const map = h("div", { class: "mg-map" });
    const status = h("div", { class: "muted small" });
    let rows = [];
    let hunks = [];
    const snap = () => ({ left: state.left.slice(), right: state.right.slice() });
    const checkpoint = () => {
        state.undo.push(snap());
        if (state.undo.length > 300)
            state.undo.shift();
        state.redo = [];
        state.open.clear();
    };
    const insertAt = (side, row) => {
        const key2 = side === "left" ? "l" : "r";
        for (let i = row - 1; i >= 0; i--)
            if (rows[i][key2] != null)
                return rows[i][key2] + 1;
        return 0;
    };
    const span = (hk, side) => {
        const key2 = side === "left" ? "l" : "r";
        let start = null;
        let count = 0;
        for (let i = hk.s; i <= hk.e; i++)
            if (rows[i][key2] != null) {
                if (start == null)
                    start = rows[i][key2];
                count++;
            }
        return { start: start ?? insertAt(side, hk.s), count };
    };
    const copyHunk = (hi, dir) => {
        const from = dir === "right" ? "left" : "right";
        const a = span(hunks[hi], from);
        const b = span(hunks[hi], dir);
        checkpoint();
        state[dir].splice(b.start, b.count, ...state[from].slice(a.start, a.start + a.count));
        paint();
    };
    const copyLine = (ri, dir) => {
        const from = dir === "right" ? "left" : "right";
        const row = rows[ri];
        const f = from === "left" ? row.l : row.r;
        const t = dir === "left" ? row.l : row.r;
        checkpoint();
        if (f != null && t != null)
            state[dir][t] = state[from][f];
        else if (f != null)
            state[dir].splice(insertAt(dir, ri), 0, state[from][f]);
        else if (t != null)
            state[dir].splice(t, 1);
        paint();
    };
    const copyAll = (dir) => {
        const from = dir === "right" ? "left" : "right";
        checkpoint();
        state[dir] = state[from].map((x) => ({ ...x }));
        paint();
    };
    const goto = (i) => {
        if (!hunks.length)
            return;
        state.cur = (i + hunks.length) % hunks.length;
        paint(true);
    };
    const save = async () => {
        const body = { service: d.service, comparison: d.comparison, left_hash: d.left.hash, right_hash: d.right.hash, left: sideDirty(state, "left") ? items(state.left) : undefined, right: sideDirty(state, "right") ? items(state.right) : undefined };
        try {
            await api("/compare/save-lines", { method: "POST", body: JSON.stringify(body) });
            mergeDrafts.delete(key);
            cmp.overview = null;
            await renderCompare();
            view.firstElementChild?.after(h("p", { class: "ok", textContent: "Satırlar kaydedildi. Geçmiş'ten geri alabilirsiniz." }));
        }
        catch (error) {
            showError(message, error);
        }
    };
    const undo = () => {
        const s = state.undo.pop();
        if (!s)
            return;
        state.redo.push(snap());
        state.left = s.left;
        state.right = s.right;
        paint();
    };
    const redo = () => {
        const s = state.redo.pop();
        if (!s)
            return;
        state.undo.push(snap());
        state.left = s.left;
        state.right = s.right;
        paint();
    };
    const btn = (text, title, fn, extra = "", disabled = false) => {
        const b = h("button", { type: "button", class: `small-btn ${extra}`, textContent: text, title, disabled });
        b.addEventListener("click", fn);
        return b;
    };
    const inline = (a, b) => {
        const n = Math.min(a.length, b.length);
        let p = 0;
        while (p < n && a[p] === b[p])
            p++;
        let q = 0;
        while (q < n - p && a[a.length - 1 - q] === b[b.length - 1 - q])
            q++;
        return [p, q];
    };
    const textCell = (side, idx, other, cls) => {
        if (idx == null)
            return [h("span", { class: "no" }), h("div", { class: "tx pad" })];
        const ln = state[side][idx];
        const cell = h("div", { class: "tx" });
        if (cls === "mod" && other && !ln.secret && !other.secret) {
            const [p, q] = inline(ln.t, other.t);
            const mid = ln.t.slice(p, ln.t.length - q);
            cell.append(ln.t.slice(0, p), mid ? h("mark", { textContent: mid }) : "", ln.t.slice(ln.t.length - q));
        }
        else
            cell.textContent = ln.t || " ";
        if (state.edit && writable[side] && !ln.secret) {
            cell.contentEditable = "plaintext-only";
            cell.spellcheck = false;
            cell.addEventListener("focus", () => (cell.dataset.before = ln.t));
            cell.addEventListener("blur", () => {
                const text = (cell.textContent ?? "").replace(/[\r\n]+/g, " ");
                if (text === (cell.dataset.before ?? ln.t) || text === ln.t)
                    return;
                checkpoint();
                state[side][idx] = { t: text, k: text, src: null, secret: false };
                paint();
            });
        }
        return [h("span", { class: "no", textContent: String(idx + 1) }), cell];
    };
    const paint = (reveal = false) => {
        const aligned = alignLines(state.left, state.right);
        if (!aligned) {
            grid.replaceChildren(h("p", { class: "muted", textContent: "Dosyalar satır görünümü için çok büyük; anahtar görünümünü kullanın." }));
            return;
        }
        rows = aligned;
        hunks = [];
        for (let i = 0; i < rows.length; i++) {
            if (!rows[i].cls)
                continue;
            const start = i;
            while (i + 1 < rows.length && rows[i + 1].cls)
                i++;
            hunks.push({ s: start, e: i });
            for (let k = start; k <= i; k++)
                rows[k].h = hunks.length - 1;
        }
        if (state.cur >= hunks.length)
            state.cur = hunks.length - 1;
        const keep = new Uint8Array(rows.length);
        rows.forEach((r, i) => {
            if (r.cls)
                for (let k = Math.max(0, i - 3); k <= Math.min(rows.length - 1, i + 3); k++)
                    keep[k] = 1;
        });
        const out = [];
        for (let i = 0; i < rows.length; i++) {
            if (state.onlyDiffs && !keep[i] && !state.open.has(i)) {
                let j = i;
                while (j < rows.length && !keep[j])
                    j++;
                const start = i;
                const fold = h("div", { class: "mg-fold", textContent: `⋯ ${j - i} aynı satır gizlendi, göster`, title: "Bu bloğu aç" });
                fold.addEventListener("click", () => {
                    // opening a block shows exactly its rows: remember them by index
                    for (let k = start; k < j; k++)
                        state.open.add(k);
                    paint();
                });
                out.push(fold);
                i = j - 1;
                continue;
            }
            const r = rows[i];
            const first = !!r.cls && hunks[r.h].s === i;
            const multi = !!r.cls && hunks[r.h].e > hunks[r.h].s;
            const lt = r.l != null ? state.left[r.l] : null;
            const rt = r.r != null ? state.right[r.r] : null;
            const gut = h("div", { class: "gut" });
            if (r.cls) {
                const add = (text, title, fn, on) => gut.append(on ? btn(text, title, fn, "mg-b") : h("i"));
                add("⇐", "Bloğu sola kopyala", () => copyHunk(r.h, "left"), writable.left && first);
                add("‹", "Yalnız bu satırı sola kopyala", () => copyLine(i, "left"), writable.left && multi);
                add("›", "Yalnız bu satırı sağa kopyala", () => copyLine(i, "right"), writable.right && multi);
                add("⇒", "Bloğu sağa kopyala", () => copyHunk(r.h, "right"), writable.right && first);
            }
            const row = h("div", { class: `mg-row ${r.cls}${r.cls && r.h === state.cur ? " cur" : ""}` }, ...textCell("left", r.l, rt, r.cls), gut, ...textCell("right", r.r, lt, r.cls));
            if (first)
                row.dataset.hunk = String(r.h);
            out.push(row);
        }
        const head = (f, side) => h("div", { class: "mg-h" }, h("b", { textContent: envLabel(o, f.env) }), f.reference ? h("span", { class: "muted small", textContent: ` ⎇ ${f.reference.name}` }) : null, !writable[side] ? h("span", { class: "pill", textContent: "salt okunur" }) : null, sideDirty(state, side) ? h("span", { class: "warn", textContent: " ● kaydedilmedi" }) : null);
        grid.replaceChildren(h("div", { class: "mg-row mg-head" }, head(d.left, "left"), h("div", { class: "gut" }), head(d.right, "right")), ...out);
        const total = rows.length || 1;
        map.replaceChildren(...hunks.map((hk, i) => {
            const s = h("span", { class: `${i === state.cur ? "cur" : ""}` });
            s.style.top = `${(hk.s / total) * 100}%`;
            s.style.height = `max(3px, ${((hk.e - hk.s + 1) / total) * 100}%)`;
            s.addEventListener("click", () => goto(i));
            return s;
        }));
        const dirty = ["left", "right"].filter((s) => sideDirty(state, s));
        bar.replaceChildren(btn("▲", "Önceki fark (Alt+↑)", () => goto(state.cur - 1), "", !hunks.length), btn("▼", "Sonraki fark (Alt+↓)", () => goto(state.cur + 1), "", !hunks.length), h("span", { class: "muted small", textContent: hunks.length ? `${state.cur >= 0 ? state.cur + 1 : "–"} / ${hunks.length} fark` : "✓ Fark yok" }), btn("Tümü ⇒", "Soldaki dosyanın tamamını sağa kopyala", () => copyAll("right"), "", !writable.right || !hunks.length), btn("⇐ Tümü", "Sağdaki dosyanın tamamını sola kopyala", () => copyAll("left"), "", !writable.left || !hunks.length), btn("✎ Düzenle", "Satırları yerinde düzenle", () => {
            state.edit = !state.edit;
            paint();
        }, state.edit ? "on" : "", !writable.left && !writable.right), btn("≡ Aynı satırları gizle", "Değişmemiş satırları katla / hepsini göster (seçim hatırlanır)", () => {
            state.onlyDiffs = !state.onlyDiffs;
            state.open.clear();
            localStorage.setItem("ted.compare.hideSame", state.onlyDiffs ? "1" : "0");
            paint();
        }, state.onlyDiffs ? "on" : ""), btn("↶", "Geri al (Ctrl+Z)", undo, "", !state.undo.length), btn("↷", "Yinele (Ctrl+Y)", redo, "", !state.redo.length), h("span", { class: "grow" }), ...(dirty.length
            ? [
                btn("Taslağı at", "Kaydedilmemiş değişiklikleri at", () => {
                    mergeDrafts.delete(key);
                    void renderCompare();
                }),
                btn(`Kaydet${dirty.length > 1 ? " (2 dosya)" : ""}`, "Ctrl+S — önce yedek alınır, Geçmiş'ten geri alınır", () => void save(), "primary"),
            ]
            : []));
        const cnt = (c) => rows.filter((r) => r.cls === c).length;
        status.textContent = `${state.left.length} / ${state.right.length} satır · − ${cnt("del")} yalnız solda · + ${cnt("add")} yalnız sağda · ~ ${cnt("mod")} farklı · Alt+↑↓ fark · Ctrl+Z/Y · Ctrl+S`;
        if (reveal)
            grid.querySelector(`[data-hunk="${state.cur}"]`)?.scrollIntoView({ block: "center" });
    };
    root.addEventListener("keydown", (e) => {
        if (e.target instanceof HTMLElement && e.target.isContentEditable)
            return;
        if (e.altKey && e.key === "ArrowDown")
            goto(state.cur + 1);
        else if (e.altKey && e.key === "ArrowUp")
            goto(state.cur - 1);
        else if (e.altKey && e.key === "ArrowRight" && state.cur >= 0 && writable.right)
            copyHunk(state.cur, "right");
        else if (e.altKey && e.key === "ArrowLeft" && state.cur >= 0 && writable.left)
            copyHunk(state.cur, "left");
        else if (e.ctrlKey && e.key.toLowerCase() === "z")
            undo();
        else if (e.ctrlKey && e.key.toLowerCase() === "y")
            redo();
        else if (e.ctrlKey && e.key.toLowerCase() === "s" && (sideDirty(state, "left") || sideDirty(state, "right")))
            void save();
        else
            return;
        e.preventDefault();
    });
    // Both files live in one scrolling grid, so they always scroll together.
    root.append(bar, h("div", { class: "mg-wrap" }, scroll, map), status);
    paint();
    return root;
}
async function drawHistory(body) {
    const list = await api("/compare/history");
    if (list.length === 0) {
        body.replaceChildren(h("p", { class: "muted", textContent: "Henüz taşıma yapılmadı." }));
        return;
    }
    const message = h("div");
    body.replaceChildren(message, h("table", {}, h("thead", {}, h("tr", {}, ...["Zaman", "Servis", "Yön", "Anahtarlar", "Dosya", ""].map((t) => h("th", { textContent: t })))), h("tbody", {}, ...list.map((e) => {
        // Writes to one file are undone newest first.
        const newer = list.some((x) => x.file === e.file && !x.undone && x.id !== e.id && x.at > e.at);
        const undo = h("button", { type: "button", textContent: e.undone ? "Geri alındı" : "Geri al", disabled: e.undone || newer, title: newer ? "Bu dosyada daha yeni bir işlem var; önce onu geri alın" : "" });
        undo.addEventListener("click", async () => {
            undo.disabled = true;
            try {
                await api(`/compare/history/${encodeURIComponent(e.id)}/undo`, { method: "POST" });
                cmp.overview = null;
                void renderCompare();
            }
            catch (error) {
                showError(message, error);
                message.scrollIntoView({ block: "center" });
                undo.disabled = false;
            }
        });
        return h("tr", { class: e.undone ? "muted" : "" }, h("td", { class: "nowrap", textContent: e.at.slice(0, 19).replace("T", " ") }), h("td", { textContent: e.service }), h("td", { class: "nowrap", textContent: `${envLabel(cmp.overview, e.from)} → ${envLabel(cmp.overview, e.to)}` }), h("td", {}, ...(e.keys.length ? e.keys.map((k) => h("div", { class: "mono small", textContent: `${k.action === "deleted" ? "− " : ""}${k.key}${k.edited ? " (düzenlendi)" : ""}` })) : [h("div", { class: "muted small", textContent: "satır görünümünden kayıt" })])), h("td", { class: "mono small path", textContent: e.file, title: e.file }), h("td", {}, undo));
    }))));
}
async function drawExclusions(body) {
    const list = await api("/compare/exclusions");
    const shown = { count: 20 };
    const message = h("div");
    const tbody = h("tbody");
    const draw = () => {
        tbody.replaceChildren(...list.slice(0, shown.count).map((e, i) => {
            const input = (name, cls = "") => {
                const el = h("input", { class: cls, value: e[name] });
                el.addEventListener("input", () => (e[name] = el.value));
                return el;
            };
            const select = (name, options) => {
                const el = h("select", {}, ...options.map(([v, t]) => h("option", { value: v, textContent: t })));
                el.value = e[name];
                el.addEventListener("change", () => (e[name] = el.value));
                return el;
            };
            const on = h("input", { type: "checkbox", checked: e.enabled });
            on.addEventListener("change", () => (e.enabled = on.checked));
            const del = h("button", { type: "button", class: "ghost", textContent: "Sil" });
            del.addEventListener("click", () => {
                list.splice(i, 1);
                draw();
            });
            return h("tr", {}, h("td", {}, on), h("td", {}, input("pattern", "mono grow")), h("td", {}, select("kind", [["glob", "glob"], ["regex", "regex"]])), h("td", {}, input("service")), h("td", {}, input("comparison")), h("td", {}, select("ignore", [["all", "tüm fark"], ["value", "yalnız değer"]])), h("td", {}, input("note")), h("td", {}, del));
        }));
        more.hidden = list.length <= shown.count;
    };
    const more = h("button", { type: "button", textContent: "Daha fazla göster" });
    more.addEventListener("click", () => {
        shown.count += 20;
        draw();
    });
    const add = h("button", { type: "button", textContent: "Ekle" });
    add.addEventListener("click", () => {
        list.unshift({ id: "", pattern: "", kind: "glob", service: "*", comparison: "*", ignore: "all", note: "", enabled: true });
        draw();
    });
    const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
    save.addEventListener("click", async () => {
        save.disabled = true;
        try {
            const saved = await api("/compare/exclusions", { method: "PUT", body: JSON.stringify(list.filter((e) => e.pattern.trim())) });
            list.splice(0, list.length, ...saved);
            cmp.overview = null;
            message.replaceChildren(h("p", { class: "ok", textContent: "Kaydedildi." }));
            draw();
        }
        catch (error) {
            showError(message, error);
        }
        save.disabled = false;
    });
    body.replaceChildren(h("p", { class: "muted small", textContent: "glob: ** her şey, * nokta hariç, ? tek karakter. regex anahtarla ya da 'anahtar: değer' ile eşleşir. Servis/karşılaştırma için * hepsi demek." }), h("div", { class: "bar" }, add, h("span", { class: "grow" }), save), message, h("table", {}, h("thead", {}, h("tr", {}, ...["Açık", "Desen", "Tür", "Servis", "Karşılaştırma", "Yok say", "Not", ""].map((t) => h("th", { textContent: t })))), tbody), more);
    draw();
}
async function drawCompareSettings(body) {
    const c = await api("/compare/config");
    const table = (head, rows) => h("table", {}, h("thead", {}, h("tr", {}, ...head.map((t) => h("th", { textContent: t })))), h("tbody", {}, ...rows.map((r) => h("tr", {}, ...r.map((v) => h("td", {}, v))))));
    body.replaceChildren(h("p", { class: "muted small", textContent: "Bu ayarlar ted.toml [compare] bölümünden okunur; değiştirip daemon'ı yeniden başlatın. İstisnalar ve geçmiş ekrandan yönetilir." }), h("p", {}, `Gizli değerleri maskele: ${c.mask_secrets ? "açık" : "kapalı"} · Yazmadan önce yedek: ${c.backup ? "açık" : "kapalı"}`), h("h3", { textContent: "Kökler" }), table(["Ad", "Klasör"], Object.entries(c.roots).map(([k, v]) => [`{${k}}`, v])), h("h3", { textContent: "Ortamlar" }), table(["Id", "Ad", "Tür", "LIVE", "Application", "Values"], c.environments.map((e) => [e.id, e.label, e.kind === "config" ? "config repo" : "kod repo", e.live ? "LIVE" : "", e.application, e.values])), h("h3", { textContent: "Karşılaştırmalar" }), table(["Sol", "Sağ", "Dosya"], c.comparisons.map((x) => [x.left, x.right, x.file ?? "application"])), h("h3", { textContent: "Servisler" }), table(["Id", "Ad", "Aktif", "Değişkenler"], c.services.map((s) => [s.id, s.label, s.enabled === false ? "pasif" : "aktif", Object.entries(s.vars ?? {}).map(([k, v]) => `${k}=${v}`).join(", ")])));
}
const storyState = { key: "", report: null, selected: 0 };
async function drawStory(body) {
    if (!cmp.overview)
        cmp.overview = await api("/compare/overview").catch(() => null);
    const key = h("input", { value: storyState.key, placeholder: "PROJ-123", ariaLabel: "Story anahtarı", size: 14 });
    const run = h("button", { type: "button", class: "primary", textContent: "Kontrol et" });
    const info = h("span", { class: "muted small" });
    const out = h("div");
    body.replaceChildren(h("div", { class: "bar" }, key, run, info), out);
    const draw = () => {
        const r = storyState.report;
        if (!r) {
            out.replaceChildren(h("p", { class: "muted", textContent: "Bir story anahtarı girin: commit'ler, değişen repolar ve story'de eklenen/değişen config anahtarlarının ortamlarda olup olmadığı gösterilir." }));
            return;
        }
        const subs = r.issue.subtasks ?? [];
        const openSubs = subs.filter((s) => !/done|closed|resolved|kapalı|tamam/i.test(s.status ?? ""));
        info.replaceChildren(`${r.issue.summary ?? ""} · `, pill(r.issue.status), ` · ${subs.length} sub-task · ${r.repos.length} repo`);
        const commits = r.repos.reduce((n, x) => n + x.commits.length, 0);
        const keyRows = r.configs.reduce((n, c) => n + c.rows.length, 0);
        const missing = r.configs.reduce((n, c) => n + c.rows.filter((x) => x.missing.length).length, 0);
        const items = [
            ...r.repos.map((repo) => ({
                title: repo.repository,
                sub: `${repo.commits.length} commit${repo.service ? ` · servis ${repo.service}` : ""}`,
                badge: ["", repo.service ? "config izleniyor" : "repo"],
                draw: () => [
                    h("h2", { textContent: repo.repository }),
                    h("h3", { textContent: "Commit'ler" }),
                    ...repo.commits.map((c) => h("div", { class: "mono small" }, h("a", { href: c.url, target: "_blank", rel: "noreferrer", textContent: c.id.slice(0, 10) }), ` ${c.issue} · ${c.author} · ${c.timestamp.slice(0, 16).replace("T", " ")} · ${c.message}`)),
                ],
            })),
            ...r.configs.map((c) => {
                const miss = c.rows.filter((x) => x.missing.length).length;
                return {
                    title: `Config: ${c.service}`,
                    sub: c.note ?? `${c.file ?? ""} · ${c.rows.length} anahtar · ${c.branch ?? ""}`,
                    badge: c.note ? ["failed", "kontrol edilemedi"] : miss ? ["failed", `${miss} anahtar ortamda eksik`] : ["done", "tamam"],
                    draw: () => {
                        const open = h("button", { type: "button", textContent: "Karşılaştır ekranında aç" });
                        const firstCmp = cmp.overview?.comparisons.find((x) => x.left === c.code_env && x.file === "application");
                        open.disabled = !firstCmp;
                        open.addEventListener("click", () => firstCmp && openDiff(c.service, firstCmp.id));
                        const copy = h("button", { type: "button", textContent: "Raporu kopyala" });
                        const text = [`${r.issue.key} ${c.service} config kontrolü (${c.branch} ← ${c.base})`, ...c.rows.map((x) => `- ${x.key} (${x.change})${x.missing.length ? `: ${x.change === "removed" ? "hâlâ var" : "eksik"} → ${x.missing.map((e) => envLabel(cmp.overview, e)).join(", ")}` : ": tamam"}`)].join("\n");
                        copy.addEventListener("click", () => void copyText(text, copy));
                        return compact([
                            h("h2", { textContent: `Config: ${c.service}` }),
                            h("div", { class: "meta" }, h("span", { class: "mono", textContent: c.file ?? "" }), c.branch ? h("span", { textContent: `⎇ ${c.branch}` }) : null, c.base ? h("span", { textContent: `base: ${c.base}` }) : null),
                            c.note ? h("p", { class: "warn", textContent: c.note }) : null,
                            c.rows.length === 0 && !c.note ? h("p", { class: "muted", textContent: "Story'de config anahtarı eklenmemiş veya değişmemiş." }) : null,
                            c.rows.length > 0 &&
                                h("table", { class: "diff" }, h("thead", {}, h("tr", {}, ...["Anahtar", "base", "story", ...c.envs.map((e) => envLabel(cmp.overview, e))].map((t) => h("th", { textContent: t })))), h("tbody", {}, ...c.rows.map((x) => h("tr", { class: `st-${x.change === "added" ? "added" : x.change === "removed" ? "removed" : "changed"}` }, h("td", { class: "mono key", textContent: `${x.change === "removed" ? "− " : x.change === "added" ? "+ " : "~ "}${x.key}` }), h("td", { class: "val", textContent: x.base ?? "—" }), h("td", { class: "val", textContent: x.story ?? "—" }), ...c.envs.map((e) => {
                                    const v = x.envs[e];
                                    const bad = x.missing.includes(e);
                                    return h("td", { class: `val${bad ? " error" : ""}`, textContent: v ?? (bad ? "eksik" : "—") });
                                }))))),
                            h("div", { class: "bar" }, copy, h("span", { class: "grow" }), open),
                        ]);
                    },
                };
            }),
            {
                title: "Sub-task'lar",
                sub: subs.map((s) => `${s.key} ${s.status ?? ""}`).join(" · ") || "yok",
                badge: openSubs.length ? ["indeterminate", `${openSubs.length} açık`] : ["done", "hepsi kapalı"],
                draw: () => [
                    h("h2", { textContent: "Sub-task'lar" }),
                    h("table", {}, ...subs.map((s) => h("tr", {}, h("td", { class: "key", textContent: s.key }), h("td", { textContent: s.summary ?? "" }), h("td", {}, pill(s.status))))),
                ],
            },
        ];
        const list = h("div", { class: "list" });
        const panel = h("div", { class: "panel" });
        const select = (i) => {
            storyState.selected = i;
            list.querySelectorAll(".row").forEach((el, j) => el.classList.toggle("selected", i === j));
            panel.replaceChildren(...items[i].draw());
        };
        list.replaceChildren(...items.map((it, i) => {
            const title = h("b", { textContent: it.title });
            const sub = h("span", { class: "sub", textContent: it.sub });
            title.style.gridColumn = "1 / 3";
            sub.style.gridColumn = "1 / 4";
            const row = h("div", { class: "row", tabIndex: 0 }, title, pill(it.badge[1], it.badge[0]), sub);
            row.addEventListener("click", () => select(i));
            row.addEventListener("keydown", (e) => {
                if (e.key === "Enter")
                    select(i);
            });
            return row;
        }));
        const card = (n, label, bad = false) => h("div", { class: `kpi${bad ? " bad" : ""}` }, h("b", { textContent: String(n) }), h("span", { textContent: label }));
        out.replaceChildren(...r.warnings.map((w) => h("p", { class: "warn", textContent: w })), h("div", { class: "kpis" }, card(r.repos.length, "repo değişti"), card(commits, "commit"), card(keyRows, "config anahtarı eklendi/değişti"), card(missing, "ortamda eksik", missing > 0)), adjustableSplit("story-compare", "split", list, panel, 0.40));
        const preferred = items.findIndex((it) => it.title.startsWith("Config:"));
        select(Math.min(storyState.selected || Math.max(preferred, 0), items.length - 1));
    };
    const go = async () => {
        const k = key.value.trim().toUpperCase();
        if (!/^[A-Z][A-Z0-9]*-\d+$/.test(k)) {
            key.focus();
            return;
        }
        storyState.key = k;
        storyState.selected = 0;
        run.disabled = true;
        run.textContent = "Kontrol ediliyor…";
        try {
            storyState.report = await api(`/compare/story/${encodeURIComponent(k)}`);
            draw();
        }
        catch (error) {
            showError(out, error);
        }
        finally {
            run.disabled = false;
            run.textContent = "Kontrol et";
        }
    };
    run.addEventListener("click", () => void go());
    key.addEventListener("keydown", (e) => {
        if (e.key === "Enter")
            void go();
    });
    draw();
    if (storyState.key && !storyState.report)
        void go();
}
const GATE_STATUS = {
    approved: ["Onaylandı", "done"],
    waiting: ["Bekliyor", ""],
    would_approve: ["Onaylanacak", ""],
    review: ["Review", ""],
    skipped: ["Atlandı", ""],
    failed: ["Hata", "failed"],
};
/// Auto-approve panel on the PR screen: switch, rules, last run and history.
async function drawGate(box) {
    const gate = await api("/pr-gate").catch(() => null);
    if (!gate || !gate.available) {
        box.replaceChildren();
        return;
    }
    const box_ = h("input", { type: "checkbox", checked: gate.on });
    box_.addEventListener("change", async () => {
        box_.disabled = true;
        try {
            const s = await api("/settings");
            await api("/settings", { method: "PUT", body: JSON.stringify({ ...s, pr_gate: box_.checked }) });
        }
        catch (error) {
            box_.checked = !box_.checked;
            showError(box, error);
        }
        box_.disabled = false;
    });
    const run = h("button", { type: "button", textContent: "Şimdi kontrol et" });
    run.addEventListener("click", async () => {
        run.disabled = true;
        run.textContent = "Kontrol ediliyor…";
        try {
            await api("/pr-gate/run", { method: "POST" });
            await drawGate(box);
        }
        catch (error) {
            showError(box, error);
            run.disabled = false;
            run.textContent = "Şimdi kontrol et";
        }
    });
    const ruleText = (r) => [
        `hedef ${r.target_pattern}`,
        r.source_pattern ? `kaynak ${r.source_pattern}` : "",
        r.comment ? `${r.comment.author_pattern} yorumu ${r.comment.text_pattern}` : "",
        r.limits?.max_files != null ? `≤${r.limits.max_files} dosya` : "",
        r.limits?.max_changed_lines != null ? `≤${r.limits.max_changed_lines} satır` : "",
    ]
        .filter(Boolean)
        .join(", ");
    const schedule = gate.schedule;
    const dayLabels = ["", "Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];
    const window = schedule ? `${schedule.workdays.map(d => dayLabels[d] ?? "?").join(", ")} · ${schedule.start}–${schedule.end === "24:00" ? "00:00 (gece)" : schedule.end} · yerel saat` : "";
    const rules = gate.rules.filter((r) => r.decision === "auto_approve").map((r) => r.id).join(", ");
    const ruleList = h("ol", { class: "small" }, ...gate.rules.map((r) => h("li", {}, h("b", { textContent: r.id }), ` → ${r.decision === "auto_approve" ? "otomatik onay" : "review"}: ${ruleText(r)}`)));
    const checked = gate.state.checked_at ? `son kontrol ${ago(Date.parse(gate.state.checked_at))} önce` : "henüz kontrol edilmedi";
    const items = gate.state.items.filter((i) => i.status !== "approved" || i.approved_at);
    const today = new Date().toDateString();
    const approvedToday = gate.state.history.filter((x) => x.source !== "manual" && x.approved && new Date(x.at).toDateString() === today).length;
    const rows = items.map((i) => h("div", { class: "row" }, h("span", { class: "key", textContent: `#${i.id}` }), h("span", { textContent: i.title }), pill(GATE_STATUS[i.status][0], GATE_STATUS[i.status][1]), h("span", { class: "sub", textContent: `${i.repo} · ${i.author} · ${i.from} → ${i.to}${i.message ? ` · ${i.message}` : ""}` })));
    const history = gate.state.history.filter(x => x.source !== "manual" && x.source !== "observed").slice(0, 30).map((x) => h("div", { class: "row" }, h("span", { class: "key", textContent: `#${x.id}` }), h("span", { textContent: `${x.repo}: ${x.title}` }), pill(x.approved ? "Onaylandı" : "Onaylanmadı", x.approved ? "done" : "failed"), h("span", { class: "sub", textContent: `${ago(Date.parse(x.at))} önce · → ${x.to}${x.approved ? "" : ` · ${x.message}`}` })));
    box.replaceChildren(h("details", { class: "gate" }, h("summary", {}, h("b", { textContent: "Otomatik onay " }), h("span", { class: "muted small", textContent: `${gate.on ? "açık" : "kapalı"} · ${rules} · ${checked} · bugün ${approvedToday} onay` })), h("div", { class: "bar" }, h("label", { class: "toggle" }, box_, ` Her ${gate.interval_minutes} dk'da kurala uyan PR'ları onayla`), h("span", { class: "grow" }), run), schedule ? h("p", { class: "muted small", textContent: window + (schedule.allowed_now ? " · zaman aralığı açık" : " · zaman aralığı dışında, otomatik onay duraklatıldı") + ". Tekil manuel PR onayı her zaman kullanılabilir." }) : null, gate.error ? h("p", { class: "error", textContent: gate.error }) : null, h("details", {}, h("summary", { class: "small", textContent: "Kurallar (ilk eşleşen kazanır)" }), ruleList), h("p", { class: "muted small", textContent: "radar onaydan önce PR'ın açık, taslak olmadığını, sizin açmadığınızı, conflict olmadığını ve build'lerin geçtiğini kontrol eder; geçmeyenler sonraki kontrolde tekrar denenir. Yorum yazılmaz, decline yapılmaz." }), h("div", { class: "list" }, ...(rows.length ? rows : [h("p", { class: "muted pad", textContent: "Kurala uyan açık PR yok." })])), history.length ? h("details", {}, h("summary", { textContent: "Onay geçmişi" }), h("div", { class: "list" }, ...history)) : null));
}
const REVIEW_GROUPS = ["Benden review bekleyen", "Onayladıklarım", "Benim açtıklarım"];
const REVIEW_LABEL = {
    approved: ["Onayladı", "done"],
    needs_work: ["Değişiklik istedi", "failed"],
    waiting: ["Bekliyor", ""],
    unknown: ["Durum bilinmiyor", ""],
};
function approvalPill(p) {
    return p.reviewers_known
        ? pill(`Onay ${p.approvals}/${p.reviewers}`, p.reviewers > 0 && p.approvals === p.reviewers ? "done" : "")
        : pill("Onay bilgisi yok");
}
function myApprovalText(p) {
    switch (p.approval_source) {
        case "automatic": return "✓ Otomatik onaylandı";
        case "historical_automatic": return "✓ Otomatik onay kaydı var";
        case "manual": return "✓ Sen onayladın";
        default: return "✓ Hesabın onaylı";
    }
}
function myApprovalTitle(p) { return p.approval_source === "historical_automatic" ? "Hangar geçmişinde otomatik onay var; son commit’in onay kaynağı kesin doğrulanmadı." : p.approval_source === "unknown" || !p.approval_source ? "Bitbucket hesabın onaylı; onay yöntemi bilinmiyor." : ""; }
function reviewerNames(p) {
    const approved = (p.review_people ?? []).filter(r => r.status === "approved");
    return approved.map(r => r.is_me ? `${r.name} (Sen)` : r.name).join(", ");
}
function reviewSummary(p) {
    const people = p.review_people ?? [];
    const ordered = [...people].sort((a, b) => Number(b.is_me) - Number(a.is_me) || Number(b.status === "approved") - Number(a.status === "approved"));
    const entries = ordered.map(r => {
        const [label, kind] = REVIEW_LABEL[r.status];
        return h("li", { class: "pr-person" }, h("span", { class: "pr-person-name", textContent: r.name }), r.is_me ? pill("Sen", "indeterminate") : null, !r.assigned ? h("span", { class: "muted small", textContent: "Katılımcı" }) : null, pill(label, kind));
    });
    return h("section", { class: "pr-reviewers", ariaLabel: "Review durumu" }, h("div", { class: "pr-reviewers-header" }, h("h3", { textContent: "Reviewer’lar" }), approvalPill(p)), p.my_review === "approved" ? h("p", { class: "pr-self-approved", title: myApprovalTitle(p), textContent: myApprovalText(p) }) : null, entries.length ? h("ul", { class: "pr-people" }, ...entries) :
        h("p", { class: "muted small", textContent: p.reviewers_known ? "Atanmış reviewer yok." : "Bitbucket reviewer bilgisi göndermedi." }), p.my_review == null && p.group !== "Benim açtıklarım"
        ? h("p", { class: "muted small", textContent: "Kendi durumun belirlenemediğinde Ayarlar’daki Bitbucket kullanıcı adını kontrol et." }) : null);
}
const prState = { list: [], group: "", find: "", selected: "" };
function ago(ms) {
    if (!ms)
        return "";
    const m = Math.round((Date.now() - ms) / 60000);
    return m < 60 ? `${m} dk` : m < 1440 ? `${Math.round(m / 60)} sa` : `${Math.round(m / 1440)} gün`;
}
async function renderPrs() {
    if (activeScreen !== 'prs')
        return;
    const target = view;
    const list = h("div", { class: "list" }, h("p", { class: "muted pad", textContent: "Yükleniyor…" }));
    const panel = h("div", { class: "panel" }, h("p", { class: "muted", textContent: "Detay için bir PR seçin." }));
    const chips = h("span", { class: "bar inline" });
    const find = h("input", { class: "grow", type: "search", value: prState.find, placeholder: "Repo, başlık, Jira veya reviewer ara", ariaLabel: "PR ara" });
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    const gateBox = h("div", {});
    const split = adjustableSplit("prs", "split", list, panel, 0.40);
    split.classList.toggle("no-selection", !prState.selected);
    void drawGate(gateBox);
    target.replaceChildren(gateBox, h("p", { class: "muted small", textContent: "Sonar pipeline'da yalnız release branch'lerinde çalışır: PR için \"geçti\" denmez, hedef release branch'in son analizi bilgi olarak gösterilir." }), h("div", { class: "bar" }, chips, find, refresh), split);
    const key = (p) => `${p.project}/${p.repo}/${p.id}`;
    const draw = () => {
        const groups = REVIEW_GROUPS;
        chips.replaceChildren(...["", ...groups].map((g) => {
            const n = prState.list.filter((p) => !g || p.group === g).length;
            const b = h("button", { type: "button", class: `chip${prState.group === g ? " on" : ""}` }, `${g || "Hepsi"} `, h("span", { class: "muted", textContent: String(n) }));
            b.addEventListener("click", () => {
                prState.group = g;
                draw();
            });
            return b;
        }));
        const q = prState.find.trim().toLowerCase();
        const shown = prState.list.filter((p) => (!prState.group || p.group === prState.group) && (!q || [p.repo, p.title, p.issue ?? "", p.author, ...(p.review_people ?? []).map(r => r.name)].some((v) => v.toLowerCase().includes(q))));
        let last = "";
        const rows = [];
        for (const p of shown) {
            if (p.group !== last) {
                rows.push(h("div", { class: "grp", textContent: p.group }));
                last = p.group;
            }
            const row = h("div", { class: `row pr-row${key(p) === prState.selected ? " selected" : ""}`, tabIndex: 0 }, h("span", { class: "key", textContent: `#${p.id}` }), h("span", { class: "pr-title", textContent: p.title }), approvalPill(p), h("span", { class: "sub", textContent: `${p.repo} · ${p.author} · ${ago(p.updated)} önce · ${p.from} → ${p.to}` }), h("div", { class: "pr-list-review" }, p.my_review === "approved" ? h("span", { title: myApprovalTitle(p) }, pill(myApprovalText(p), "done")) : null, p.my_review === "needs_work" ? pill("Değişiklik istedin", "failed") : null, h("span", { class: "muted small", textContent: reviewerNames(p) ? `Onaylayan: ${reviewerNames(p)}` : p.reviewers_known ? "Henüz onaylayan yok" : "Review bilgisi yok" })));
            const open = () => {
                prState.selected = key(p);
                split.classList.remove("no-selection");
                draw();
                void showPr(panel, p, () => load(true));
            };
            row.addEventListener("click", open);
            row.addEventListener("keydown", (e) => {
                if (e.key === "Enter")
                    open();
            });
            rows.push(row);
        }
        list.replaceChildren(...(rows.length ? rows : [h("p", { class: "muted pad", textContent: "PR yok." })]));
    };
    find.addEventListener("input", () => {
        prState.find = find.value;
        draw();
    });
    const load = async (fresh = false) => {
        refresh.disabled = true;
        try {
            prState.list = await api(fresh ? "/prs?refresh=1" : "/prs");
            draw();
            const sel = prState.list.find((p) => key(p) === prState.selected);
            if (sel) {
                split.classList.remove("no-selection");
                void showPr(panel, sel, () => load(true), fresh);
            }
            else {
                prState.selected = "";
                split.classList.add("no-selection");
                panel.dataset.prRequest = "";
                panel.replaceChildren(h("p", { class: "muted", textContent: "Detay için bir PR seçin." }));
            }
        }
        catch (error) {
            showError(list, error);
        }
        refresh.disabled = false;
    };
    refresh.addEventListener("click", () => void load(true));
    await load();
}
function buildPill(builds) {
    if (builds.length === 0)
        return pill("Build: yok");
    const states = builds.map((b) => b[1]);
    if (states.some((s) => s === "FAILED" || s === "ERROR"))
        return pill("Build: kırık", "failed");
    if (states.some((s) => s === "INPROGRESS"))
        return pill("Build: çalışıyor", "indeterminate");
    return pill("Build: geçti", "done");
}
function sonarPill(s) {
    if (!s)
        return null;
    if (!s.applies) {
        const p = pill("Sonar: bu hedefte çalışmaz");
        p.title = "Pipeline Sonar'ı yalnız release branch'lerinde çalıştırır";
        return p;
    }
    const status = s.error ? "okunamadı" : s.status === "OK" ? "temiz" : s.status ? `${s.status}` : "analiz yok";
    const p = pill(`Sonar · ${s.branch} son analiz: ${status}`, s.status === "OK" ? "" : s.status ? "failed" : "");
    p.title = `PR'ın değil, hedef release branch'in son analizi (${s.project})${s.error ? ` · ${s.error}` : ""}`;
    return p;
}
let prRequest = 0;
async function showPr(panel, p, refreshList, fresh = false) {
    const request = String(++prRequest);
    panel.dataset.prRequest = request;
    const base = `/prs/${encodeURIComponent(p.project)}/${encodeURIComponent(p.repo)}/${p.id}`;
    panel.replaceChildren(h("p", { class: "muted", textContent: `#${p.id} yükleniyor…` }));
    let d;
    try {
        d = await api(fresh ? `${base}?refresh=1` : base);
    }
    catch (error) {
        if (panel.dataset.prRequest === request)
            showError(panel, error);
        return;
    }
    if (panel.dataset.prRequest !== request)
        return;
    const diffBox = h("div", { class: "prdiff" }, h("p", { class: "muted", textContent: "Diff yükleniyor…" }));
    const draftBox = h("div");
    const note = h("div", { ariaLive: "polite" });
    const story = h("a", { href: "#", textContent: "Story kontrolünde aç" });
    story.addEventListener("click", (e) => {
        e.preventDefault();
        storyState.key = d.item.issue ?? p.issue ?? "";
        storyState.report = null;
        cmp.tab = "story";
        show("compare");
    });
    const approve = h("button", { type: "button", textContent: "Onayla" });
    approve.hidden = !d.can_approve;
    approve.addEventListener("click", async () => {
        approve.disabled = true;
        note.textContent = "Onay önkontrolü yapılıyor…";
        const current = () => activeScreen === "prs" && panel.isConnected && panel.dataset.prRequest === request;
        try {
            const preview = await api(`${base}/approve-preview`);
            if (!current())
                return;
            if (!preview.eligible) {
                // Build/merge warnings are advisory for manual review; the exact
                // backend identity/reviewer rejection—not a generic message—is useful.
                const failed = (preview.validation.checks ?? []).filter(c => c.status === "fail" && c.name !== "builds" && c.name !== "merge").map(c => c.detail);
                const reason = failed.filter(v => typeof v === "string" && v.trim().length > 0);
                showError(note, new Error("Onay gönderilmedi. " + (reason.length ? [...new Set(reason)].join(" · ") :
                    (preview.message ? preview.message + " · " : "") + "Radar bağlantısını ve Ayarlar’daki Bitbucket kullanıcı adını kontrol edip PR'ı yenileyin.")));
                return;
            }
            if (preview.already_approved) {
                note.textContent = "Bitbucket onayı gözlemlendi; yeni onay gönderilmedi.";
                return;
            }
            const i = preview.identity;
            const checks = (preview.validation.checks ?? []).map(c => `${c.name}: ${c.status} · ${c.detail}`).join("\n");
            if (!confirm(`Bitbucket manuel onay (merge yok)\n${i.project}/${i.repo} #${i.pr} · ${i.actor}\n${i.from}: ${i.source}\n${i.to}: ${i.target}\n${checks}\nBu kesin revizyonu onaylıyor musun?`)) {
                note.textContent = "Onay iptal edildi; Bitbucket'a gönderilmedi.";
                return;
            }
            if (!current())
                return;
            const result = await api(`${base}/approve`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ expected: preview.expected, confirmed: true }) });
            if (!current())
                return;
            if (result.dispatched === true) {
                note.textContent = result.revision_verified ? "Onay gönderildi" : "Onay gönderimi doğrulandı; revizyon kanıtı eksik";
                await refreshList();
            }
            else {
                // Keep the rejection/observation visible; a refresh previously erased it.
                note.textContent = result.message ?? "Yeni onay gönderilmedi";
            }
        }
        catch (error) {
            if (current())
                showError(note, error);
        }
        finally {
            approve.disabled = false;
        }
    });
    panel.replaceChildren(...compact([
        h("h2", { textContent: d.item.title || p.title }),
        h("div", { class: "meta" }, h("span", { textContent: `${p.repo} #${p.id}` }), h("span", { class: "mono", textContent: `${p.from} → ${p.to}` }), (d.item.issue ?? p.issue) ? h("span", { textContent: `Story ${d.item.issue ?? p.issue}` }) : null, p.url ? h("a", { href: p.url, target: "_blank", rel: "noreferrer", textContent: "Bitbucket'ta aç" }) : null),
        h("div", { class: "bar checks-row" }, buildPill(d.builds), sonarPill(d.sonar), d.config_files.length ? pill("Kural: config değişikliği", "indeterminate") : pill("Kurallar: tamam", "done"), approvalPill(d.item)),
        reviewSummary({ ...d.item, group: p.group }),
        d.can_approve && h("section", { class: "pr-reviewers", ariaLabel: "Manuel PR onayı" }, h("div", { class: "pr-reviewers-header" }, h("h3", { textContent: "Manuel onay" }), approve), h("p", { class: "muted small", textContent: "Yorum veya review taslağı gerekmez. Yalnız Bitbucket onayı verir; merge yapmaz." }), note),
        d.config_files.length > 0 && h("p", { class: "warn" }, `Config dosyası değişti (${d.config_files.join(", ")}); ortam config'lerini kontrol edin. `, (d.item.issue ?? p.issue) ? story : null),
        d.description && h("details", {}, h("summary", { textContent: "Açıklama" }), h("div", { class: "desc", textContent: d.description })),
        h("h3", { textContent: `Değişen dosyalar (${d.files.length})` }),
        diffBox,
        h("h3", { textContent: "Review taslağı" }),
        draftBox,
    ]));
    void loadDiff(base, diffBox);
    void drawDrafts(base, d, draftBox);
}
let diffHide = null;
function diffHidePattern() {
    diffHide ?? (diffHide = api("/prs-diff-filter")
        .then((r) => (r.pattern ? new RegExp(r.pattern) : null))
        .catch(() => null));
    return diffHide;
}
async function loadDiff(base, box) {
    try {
        const all = await api(`${base}/diff`);
        if (all.length === 0) {
            box.replaceChildren(h("p", { class: "muted", textContent: "Diff boş." }));
            return;
        }
        // Test files (configurable `[prs] diff_hide_pattern`) are hidden until asked for.
        const hide = await diffHidePattern();
        const hidden = hide ? all.filter((f) => hide.test(f.path)).length : 0;
        const showAll = h("input", { type: "checkbox", id: `all-${Math.random().toString(36).slice(2)}` });
        const toggle = h("label", { class: "muted small" }, showAll, ` Test dosyalarını da göster (${hidden} gizli)`);
        let files = hide && hidden < all.length ? all.filter((f) => !hide.test(f.path)) : all;
        let sel = 0;
        const listEl = h("div", { class: "flist" });
        const code = h("div", { class: "lines" });
        const draw = () => {
            listEl.replaceChildren(...files.map((f, i) => {
                const el = h("div", { class: i === sel ? "sel" : "", textContent: f.path.split("/").pop() ?? f.path, title: f.path, tabIndex: 0 });
                const select = () => { sel = i; draw(); listEl.children[i]?.focus(); };
                el.setAttribute("role", "button");
                el.setAttribute("aria-pressed", String(i === sel));
                el.addEventListener("click", select);
                el.addEventListener("keydown", (event) => { if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    select();
                } });
                return el;
            }));
            code.replaceChildren(h("div", { class: "ln hunk" }, h("span", { class: "no" }), h("span", { textContent: files[sel].path })), ...files[sel].hunks.flatMap((hunk) => [
                h("div", { class: "ln hunk" }, h("span", { class: "no", textContent: "…" }), h("span", { textContent: "" })),
                ...hunk.map((l) => h("div", { class: `ln ${l.kind === "+" ? "st-added" : l.kind === "-" ? "st-removed" : ""}` }, h("span", { class: "no", textContent: String(l.line) }), h("span", { textContent: `${l.kind} ${l.text}` }))),
            ]));
        };
        showAll.addEventListener("change", () => {
            files = hide && !showAll.checked && hidden < all.length ? all.filter((f) => !hide.test(f.path)) : all;
            sel = 0;
            draw();
        });
        draw();
        box.replaceChildren(...compact([hidden > 0 && toggle, adjustableSplit("pr-diff", "difflayout", listEl, code, 0.27)]));
    }
    catch (error) {
        showError(box, error);
    }
}
async function drawDrafts(base, d, box) {
    let drafts;
    try {
        drafts = await api(`${base}/drafts`);
    }
    catch (error) {
        showError(box, error);
        return;
    }
    const msg = h("div");
    let previewVersion = 0, previewVisible = false;
    const invalidatePreview = () => { previewVersion++; if (previewVisible) {
        msg.replaceChildren();
        previewVisible = false;
    } };
    const taskBox = h("div", { class: "small" });
    const showTask = (t) => {
        if (!t) {
            taskDir = "";
            return taskBox.replaceChildren();
        }
        taskDir = t.dir;
        if (window.__TED_DESKTOP__) {
            const open = h("button", { type: "button", class: "primary", textContent: "Claude’da incele", title: "Bu görevin ayrı Claude oturumu terminal panelinde açılır; başlatmayı orada onayla." });
            open.addEventListener("click", () => { openNativeTerminal("/__ted_terminal?review=" + encodeURIComponent(t.id)); });
            taskButtons.replaceChildren(open, h("span", { class: "muted", textContent: "Aynı göreve özel Claude oturumu; yorumlar yalnız yerel taslak olarak kaydedilir." }));
        }
        else {
            taskButtons.replaceChildren(h("span", { class: "muted", textContent: "Claude oturumunu Hangar masaüstünden açabilir veya bu görev klasöründe harici ajan çalıştırabilirsin." }));
        }
        const waiting = t.status === "waiting";
        taskBox.replaceChildren(h("p", { class: waiting ? "warn" : "muted", textContent: waiting ? "Ajan sonucu bekleniyor. Harici ajan TASK.md'yi okuyup result.json yazar ve `ted review submit` çalıştırır." : `Son istek tamamlandı (${t.drafts} taslak).` }), h("p", { class: "mono", textContent: t.dir }), ...(waiting ? [h("p", { class: "mono", textContent: `ted review --config <ted.toml> submit ${t.id}` })] : []), ...(t.head && t.head !== d.head ? [h("p", { class: "warn", textContent: "Bu inceleme görevi eski bir PR commit’ine ait; güncel inceleme için yeniden taslak iste." })] : []), taskButtons, agentBox, ...t.last_errors.map((e) => h("p", { class: "error", textContent: e })));
    };
    const agentBox = h("div");
    const showRun = (run) => agentBox.replaceChildren(agentRunView(run));
    const taskButtons = h("span", { class: "bar" });
    let taskDir = "";
    void api("/agent").then((a) => {
        const last = a.runs.find((r) => r.dir === taskDir);
        if (last)
            showRun(last);
    }, () => undefined);
    const gen = h("button", { type: "button", textContent: "Taslak iste" });
    gen.title = "ted yapay zekayı çağırmaz; ajan için görev dosyaları yazar. Sonucu harici ajan gönderir.";
    gen.addEventListener("click", async () => {
        invalidatePreview();
        gen.disabled = true;
        try {
            showTask(await api(`${base}/drafts/task`, { method: "POST" }));
        }
        catch (error) {
            showError(msg, error);
        }
        gen.disabled = false;
        updatePublish();
    });
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    refresh.addEventListener("click", async () => {
        invalidatePreview();
        try {
            drafts = await api(`${base}/drafts`);
            showTask(await api(`${base}/drafts/task`));
            draw();
        }
        catch (error) {
            showError(msg, error);
        }
    });
    void api(`${base}/drafts/task`).then(showTask, () => undefined);
    const checks = [];
    const list = h("div");
    const publish = h("button", { type: "button", class: "primary" });
    const save = () => api(`${base}/drafts`, { method: "PUT", body: JSON.stringify(drafts) });
    const updatePublish = () => {
        const n = checks.filter((c) => c.checked).length;
        publish.textContent = `Seçilenleri yayınla (${n})`;
        publish.disabled = n === 0;
    };
    const draw = () => {
        invalidatePreview();
        checks.length = 0;
        list.replaceChildren(...(drafts.drafts.length
            ? drafts.drafts.map((x, i) => {
                const c = h("input", { type: "checkbox", checked: !x.published && x.severity !== "Not", disabled: x.published, ariaLabel: "Yayınla" });
                c.dataset.i = String(i);
                c.addEventListener("change", () => { invalidatePreview(); updatePublish(); });
                checks.push(c);
                const t = h("textarea", { value: x.text, disabled: x.published, rows: 3 });
                t.addEventListener("input", () => { invalidatePreview(); updatePublish(); });
                t.addEventListener("change", () => {
                    x.text = t.value;
                    void save().catch((e) => showError(msg, e));
                });
                return h("div", { class: "draft" }, c, h("div", {}, h("div", { class: "meta" }, h("span", { class: x.severity === "Önemli" ? "error" : x.severity === "Öneri" ? "warn" : "muted", textContent: x.severity }), h("span", { class: "mono", textContent: `${x.path}${x.line ? `:${x.line}` : ""}` }), x.published ? pill("yayınlandı", "done") : null), t));
            })
            : [h("p", { class: "muted", textContent: "Henüz taslak yok. \"Taslak iste\" ajan için görev dosyaları yazar." })]));
        if (drafts.head && drafts.head !== d.head && drafts.drafts.length)
            list.prepend(h("p", { class: "warn small", textContent: "Taslaklar PR'ın eski bir commit'ine göre üretildi." }));
        updatePublish();
    };
    publish.addEventListener("click", async () => {
        const indexes = checks.filter((c) => c.checked).map((c) => Number(c.dataset.i));
        invalidatePreview();
        const version = previewVersion;
        publish.disabled = true;
        try {
            // Show exactly what the server would post, including effective anchor and
            // rendered text. Selection/edit races are rejected by the preview token.
            const preview = await api(`${base}/drafts/publish-preview`, { method: "POST", body: JSON.stringify({ indexes }) });
            if (version !== previewVersion)
                return;
            previewVisible = true;
            const send = h("button", { type: "button", class: "primary", textContent: "Bu yorumları onayla ve gönder" });
            const cancel = h("button", { type: "button", textContent: "Vazgeç" });
            cancel.addEventListener("click", () => { invalidatePreview(); updatePublish(); });
            send.addEventListener("click", async () => {
                if (version !== previewVersion)
                    return;
                previewVisible = false;
                send.disabled = true;
                cancel.disabled = true;
                publish.disabled = true;
                try {
                    const r = await api(`${base}/drafts/publish`, {
                        method: "POST", body: JSON.stringify({ indexes: preview.indexes, expected: preview.expected, confirmed: true }),
                    });
                    drafts = r.drafts;
                    draw();
                    msg.replaceChildren(...(r.errors.length ? r.errors.map((e) => h("p", { class: "error", textContent: e })) : [h("p", { class: "ok", textContent: "Yayınlandı." })]));
                }
                catch (error) {
                    showError(msg, error);
                    // Earlier comments may have been confirmed before a later head/read
                    // failure. Reload the saved published flags; never blindly replay.
                    try {
                        drafts = await api(`${base}/drafts`);
                        draw();
                    }
                    catch {
                        updatePublish();
                    }
                }
            });
            msg.replaceChildren(h("section", { class: "draft-preview" }, h("h3", { textContent: `Bitbucket yorum önizlemesi · ${preview.project}/${preview.repo} #${preview.pr}` }), h("p", { class: "mono small", textContent: `Kaynak: ${preview.head} · Hedef: ${preview.target}` }), ...preview.comments.map((c) => h("div", { class: "draft" }, h("div", { class: "mono small", textContent: c.path ? `${c.path}${c.line ? `:${c.line} ${c.line_type}` : ""}` : "PR geneli" }), h("pre", { class: "desc", textContent: c.text }))), h("p", { class: "warn small", textContent: "Yalnız yukarıdaki metinler Bitbucket PR'a gönderilecek. Gönderim belirsiz kalırsa uzak sistemi kontrol et; tekrar gönderme." }), h("div", { class: "bar" }, cancel, send)));
        }
        catch (error) {
            if (version !== previewVersion)
                return;
            showError(msg, error);
            updatePublish();
        }
    });
    draw();
    box.replaceChildren(h("div", { class: "bar" }, gen, refresh, h("span", { class: "muted small", textContent: "Yalnız seçtiklerin yayınlanır; düzenlemeler kaydedilir." })), taskBox, list, h("div", { class: "bar" }, h("span", { class: "grow" }), publish), msg);
}
const RUN_STATUS = {
    running: ["çalışıyor", "indeterminate"], done: ["bitti", "done"], failed: ["hata", "failed"], stopped: ["durduruldu", ""], launched: ["terminal açıldı", ""],
};
function runSummary(r) {
    const secs = r.duration_secs ?? (r.status === "running" ? Math.max(0, Math.round((Date.now() - new Date(r.started_at).getTime()) / 1000)) : null);
    const dur = secs === null ? "" : secs >= 60 ? ` · ${Math.floor(secs / 60)} dk ${secs % 60} sn` : ` · ${secs} sn`;
    const code = r.exit_code === null ? "" : ` · çıkış ${r.exit_code}`;
    return `${r.started_at.slice(0, 16).replace("T", " ")}${dur}${code} · ${r.mode === "terminal" ? "terminal" : "arka plan"}`;
}
/// One run: status line, stop button and the output, refreshed while it runs.
function agentRunView(initial, onChange) {
    const box = h("div", { class: "agentrun" });
    const head = h("div", { class: "meta" });
    const cmd = h("p", { class: "mono small", textContent: initial.command.join(" ") });
    const out = h("pre", { class: "mono agentlog" });
    const stop = h("button", { type: "button", textContent: "Durdur" });
    const note = h("p", { class: "muted small" });
    let run = initial;
    let offset = 0;
    let timer;
    const paint = () => {
        const [label, kind] = RUN_STATUS[run.status];
        head.replaceChildren(h("strong", { textContent: run.name }), pill(label, kind), h("span", { class: "muted", textContent: runSummary(run) }), ...(run.story ? [h("span", { class: "muted", textContent: run.story })] : []), ...(run.status === "running" ? [stop] : []));
        note.textContent = run.error ?? (run.mode === "terminal" ? "Çıktı terminal penceresinde; pencere kapanınca sonuç buraya yazılır." : "");
    };
    const poll = async () => {
        if (!document.contains(box))
            return;
        try {
            const r = await api(`/agent/runs/${encodeURIComponent(run.id)}/log?from=${offset}`);
            const wasRunning = run.status === "running";
            run = r.run;
            if (r.text) {
                const atEnd = out.scrollTop + out.clientHeight >= out.scrollHeight - 20;
                out.textContent += r.text;
                if (atEnd)
                    out.scrollTop = out.scrollHeight;
            }
            offset = r.next;
            paint();
            if (wasRunning && run.status !== "running")
                onChange?.();
        }
        catch (e) {
            note.textContent = e instanceof Error ? e.message : String(e);
        }
        if (run.status === "running")
            timer = window.setTimeout(() => void poll(), 1000);
    };
    stop.addEventListener("click", () => {
        stop.disabled = true;
        api(`/agent/runs/${encodeURIComponent(run.id)}/stop`, { method: "POST" }).catch((e) => (note.textContent = String(e)));
    });
    paint();
    box.replaceChildren(head, cmd, note, ...(initial.mode === "background" ? [out] : []));
    void poll();
    box.addEventListener("remove", () => window.clearTimeout(timer));
    return box;
}
async function renderLegacyAgents() {
    if (activeScreen !== 'agents')
        return;
    const target = view;
    const body = h("div", { class: "agents" }, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    target.replaceChildren(body);
    try {
        const st = await api("/agent");
        const list = h("div", { class: "list" });
        const draw = (runs, open) => {
            list.replaceChildren(...(runs.length
                ? runs.map((r, i) => {
                    const d = h("details", {}, h("summary", {}, `${r.name} · ${r.dir.split(/[\\/]/).slice(-2).join("/")} · `, pill(RUN_STATUS[r.status][0], RUN_STATUS[r.status][1]), ` ${runSummary(r)}`));
                    d.open = r.id === open || (!open && i === 0 && r.status === "running");
                    let filled = false;
                    const fill = () => {
                        if (filled || !d.open)
                            return;
                        filled = true;
                        d.append(h("p", { class: "mono small", textContent: r.dir }), filesLink(r.dir), agentRunView(r));
                    };
                    d.addEventListener("toggle", fill);
                    fill();
                    return d;
                })
                : [h("p", { class: "muted pad", textContent: "Henüz ajan çalıştırılmadı. Görev klasörü yazılınca (Taslak iste, ted work prepare) buradan veya `ted agent run <klasör>` ile başlatılır." })]));
        };
        const reload = async (open) => draw((await api("/agent")).runs, open);
        const refresh = h("button", { type: "button", textContent: "Yenile" });
        refresh.addEventListener("click", () => void reload());
        const back = h("button", { type: "button", textContent: "Agent Manager’a dön" });
        back.addEventListener("click", () => void renderAgents());
        body.replaceChildren(h("div", { class: "bar" }, back, h("span", { class: "muted small", textContent: "Eski Hangar çalışma geçmişi · Yeni işler Claude/Copilot MCP üzerinden yönetilir." }), h("span", { class: "grow" }), refresh), list);
        draw(st.runs);
    }
    catch (error) {
        showError(body, error);
    }
}
const inventoryKinds = {
    workspace_session: "Jira oturumu", review_task: "PR inceleme görevi", legacy_run: "Eski çalıştırıcı kaydı", workflow_context: "Workflow bağlamı",
};
const liveStates = { live: "Canlı (doğrulandı)", recorded: "Yalnız kayıt", unknown: "Bilinmiyor" };
const liveReasons = {
    process_verified: "İşletim sistemi süreci ve başlangıç zamanını Hangar kaydıyla doğruladı",
    live_shared_worktree: "Doğrulandı · aynı worktree’de birden fazla canlı oturum var",
    no_process_evidence: "Bu kayıt için süreç kanıtı yok",
    ended_by_ted: "Hangar süreci bitirdi",
    process_not_found: "Kayıtlı süreç artık çalışmıyor",
    pid_reused: "PID başka bir süreç tarafından kullanılıyor · eski kayıt canlı sayılmaz",
    evidence_mismatch: "Kanıt bu kayıtla (sağlayıcı/iş/worktree/UUID) eşleşmiyor",
    evidence_unreadable: "Kanıt dosyası okunamadı veya geçersiz",
    process_claimed_twice: "Aynı süreç iki oturuma bağlanmış · canlı sayılmaz",
    probe_unavailable: "İşletim sistemi süreci doğrulayamadı",
    evidence_directory_unsafe: "Kanıt klasörü bağlantılı veya okunamıyor · canlı sayılmaz",
    evidence_changed: "Kanıt okuma sırasında değişti · canlı sayılmaz",
    uniqueness_unverified: "Kanıt klasörü tam taranamadı · çakışma dışlanamadığı için canlı sayılmaz",
};
const inventoryStatus = {
    record_closed: "Kayıt kapalı", record_open: "Kayıt açık", record_conflict: "Çelişkili açılış kaydı", prepared: "Ayrılmış / hazırlanmış",
    launch_recorded: "Başlatma kaydedilmiş", review_task_record: "İnceleme kaydı",
    recorded_running: "Eski kayıt: çalışıyor", recorded_launched: "Eski kayıt: başlatılmış",
    recorded_done: "Eski kayıt: tamam", recorded_failed: "Eski kayıt: başarısız", recorded_stopped: "Eski kayıt: durduruldu",
    triggered: "Tetiklendi", collecting: "Topluyor", deciding: "Karar bekliyor", drafting: "Taslak", awaiting_approval: "Onay bekliyor",
    acting: "İşlem kaydı", done: "Tamam", failed: "Başarısız", skipped: "Atlandı", abandoned: "Vazgeçildi",
};
function inventoryCard(row) {
    const provider = row.recorded_provider === "claude" ? "Claude" : row.recorded_provider === "copilot" ? "Copilot" : "Bilinmiyor";
    const role = row.role === "analysis" ? "Analiz" : row.role === "development" ? "Development" : row.role === "reviewer" ? "Reviewer" : "Tanımlı değil";
    const identity = row.identity === "ambiguous_native_uuid" ? "Aynı UUID birden fazla gözlemlenen kayıtta" : row.native_session_id ? "Kayıtlı native UUID" : row.identity === "not_bound" ? "Oturum bağlı değil" : row.identity === "opaque_or_unsupported" ? "Eski / desteklenmeyen kimlik" : row.identity === "unverified_binding" ? "Bağlama doğrulanamadı" : "Native kimlik bilinmiyor";
    const head = h("summary", {}, inventoryKinds[row.kind] + " · " + (row.issue ?? (row.review ? row.review.repo + " PR #" + row.review.number : row.workflow ?? row.id)) + " · ", pill(liveStates[row.liveness.state] ?? row.liveness.state, row.liveness.state === "live" ? "done" : row.liveness.state === "unknown" ? "warn" : ""), pill(inventoryStatus[row.record_status] ?? row.record_status, "indeterminate"));
    const items = [];
    const field = (label, value) => { if (value)
        items.push(h("div", { class: "sub" }, h("strong", { textContent: label + ": " }), h("span", { textContent: value }))); };
    field("Canlı durum kanıtı", liveReasons[row.liveness.reason] ?? row.liveness.reason);
    if (row.liveness.evidence)
        field("Süreç / son gözlem", "PID " + row.liveness.evidence.pid + " · " + (row.liveness.observed_at ? new Date(row.liveness.observed_at).toLocaleString("tr-TR") : "gözlenmedi"));
    const sample = row.resources;
    if (row.liveness.state === "live" && sample?.observed_at) {
        field("Süreç kaynakları (tek PID)", [
            "Toplam CPU: " + (sample.cpu_time_ms == null ? "Bilinmiyor" : (sample.cpu_time_ms / 1000).toLocaleString("tr-TR", { maximumFractionDigits: 3 }) + " sn"),
            "RAM (resident): " + (sample.resident_bytes == null ? "Bilinmiyor" : (sample.resident_bytes / 1048576).toLocaleString("tr-TR", { maximumFractionDigits: 1 }) + " MiB"),
            new Date(sample.observed_at).toLocaleString("tr-TR")
        ].join(" · "));
    }
    else
        field("Süreç kaynakları", "Bilinmiyor · doğrulanmış ölçüm yok");
    field("Kayıt kimliği", row.id);
    field("Kayıtlı sağlayıcı / rol", provider + " / " + role);
    field("Oturum kimliği", identity + (row.native_session_id ? " · " + row.native_session_id : ""));
    field("Kaydedilen dizin (worktree doğrulanmadı)", row.recorded_cwd);
    field("Kaydedilen repo / branch", [row.recorded_repo, row.recorded_branch].filter(Boolean).join(" · "));
    if (row.package) {
        field("İş paketi", [row.package.title ?? row.package.id, row.package.subtask, row.package.status].filter(Boolean).join(" · "));
        field("Paket repo / branch", [row.package.repo, row.package.branch].filter(Boolean).join(" · "));
    }
    if (row.review) {
        field("PR kanıtı", row.review.project + "/" + row.review.repo + " #" + row.review.number + " · " + row.review.head);
        field("Yerel sonuç", row.task_result === "local_drafts_submitted" ? "Taslak sonucu kaydedilmiş (" + row.review.drafts + ") · yayın onayı değildir" : "Yerel inceleme sonucu bekleniyor");
    }
    if (row.analysis) {
        field("Analiz revizyonu", "r" + row.analysis.revision + " · " + (row.analysis.current_approval ? "Güncel revizyon onaylı" : "Güncel onay yok") + (row.analysis.open_questions ? " · Açık soru kaydı var" : ""));
    }
    if (row.untrusted_data) {
        items.push(h("p", { class: "warn small", textContent: "Ajanın yazdığı güvenilmeyen veri · talimat ya da işlem onayı değildir." }));
        field("Son checkpoint", row.untrusted_data.checkpoint);
        field("Sonraki adım", row.untrusted_data.next_action);
    }
    field("Bağlı çalıştırıcı", row.linked_run_id);
    field("Bağlı Jira oturum kaydı", row.linked_workspace_record_id);
    field("Kayıt zamanı", row.created_at ? new Date(row.created_at).toLocaleString("tr-TR") : null);
    field("Son kaydedilen olay", row.last_recorded_at ? new Date(row.last_recorded_at).toLocaleString("tr-TR") : null);
    return h("details", { class: "session-card" }, head, ...items);
}
async function renderAgents(initial) {
    if (activeScreen !== "agents")
        return;
    const target = view;
    const body = h("div", { class: "agents" });
    const filter = h("input", { type: "search", placeholder: "Tam Jira anahtarı (örn. DEMO-1)", ariaLabel: "Jira iş filtresi" });
    const live = h("select", { ariaLabel: "Canlı durum" }, h("option", { value: "", textContent: "Tüm durumlar" }), ...Object.entries(liveStates).map(([value, textContent]) => h("option", { value, textContent })));
    if (initial?.issue && aiUiValidIssue(initial.issue))
        filter.value = initial.issue;
    if (initial?.state === "live")
        live.value = "live";
    const kind = h("select", { ariaLabel: "Kayıt kaynağı" }, h("option", { value: "", textContent: "Tüm kayıt kaynakları" }), ...Object.entries(inventoryKinds).map(([value, textContent]) => h("option", { value, textContent })));
    const refresh = h("button", { type: "button", textContent: "Yenile / filtrele" });
    const old = h("button", { type: "button", textContent: "Eski çalışma geçmişi" });
    old.addEventListener("click", () => void renderLegacyAgents());
    const info = h("p", { class: "muted small", textContent: "Hangar’da kaydedilmiş oturum ve iş kanıtları. “Canlı” yalnız Hangar’ın başlattığı native oturumun işletim sisteminde şu an doğrulanmış süreci demektir (PID + süreç başlangıç zamanı); eski PID/UUID veya başka işe ait kanıt canlı sayılmaz. Yalnız doğrulanmış tek PID için anlık RAM ve birikimli CPU zamanı okunabilir; çocuk süreçler, CPU yüzdesi ve token maliyeti ölçülmez. UUID tekilliği küresel doğrulanmıyor. Bu ekran yalnız okur. Oturum açma/devam etme mevcut Jira veya PR terminal akışındadır." });
    const filterNote = h("p", { class: "muted small" });
    const warning = h("div", { role: "status" });
    const overlapSlot = h("div");
    const list = h("div", { class: "list" });
    body.append(h("div", { class: "bar" }, h("strong", { textContent: "Agent Manager" }), h("span", { class: "grow" }), old), info, h("div", { class: "bar" }, filter, kind, live, refresh), filterNote, warning, overlapSlot, list);
    target.replaceChildren(body);
    let generation = 0;
    let queriedIssue = "";
    const inputIssue = () => filter.value.trim().toUpperCase();
    const updateFilterNote = () => {
        const scope = queriedIssue
            ? "Tam Jira filtresi yalnız kayıtlı Jira bağı olan oturum/çalıştırıcı kayıtlarını kapsar; inceleme ve workflow bağları tahmin edilmez. Sorgulanan: " + queriedIssue + "."
            : "";
        const pending = inputIssue() !== queriedIssue
            ? " Jira filtresi henüz uygulanmadı; sonuç kapsamı: " + (queriedIssue || "tüm Jira işleri") + ". Enter veya Yenile / filtrele ile uygula."
            : "";
        filterNote.textContent = (scope + pending).trim();
    };
    const load = async () => {
        const seq = ++generation;
        const q = new URLSearchParams();
        queriedIssue = inputIssue();
        if (queriedIssue)
            q.set("issue", queriedIssue);
        if (kind.value)
            q.set("kind", kind.value);
        if (live.value)
            q.set("state", live.value);
        updateFilterNote();
        warning.replaceChildren();
        overlapSlot.replaceChildren();
        list.replaceChildren(h("p", { class: "muted", textContent: "Kayıtlar okunuyor…" }));
        try {
            const data = await api("/agent/inventory" + (q.size ? "?" + q.toString() : ""));
            if (seq !== generation || !body.isConnected)
                return;
            const capped = (data.coverage ?? []).filter(c => c.enumeration_capped || c.record_cap_reached || c.byte_cap_reached || c.row_cap_reached);
            warning.replaceChildren(h("p", { class: "muted small", textContent: data.rows.length + " kayıt gösteriliyor" + (data.partial ? " · Kısmi sonuç" : "") }), ...(data.latest_records_complete === false ? [h("p", { class: "warn", textContent: "En yeni kayıtların tümü doğrulanamadı; yalnız gözlemlenebilen kayıtlar sıralanır." })] : []), ...capped.map(c => h("p", { class: "warn small", textContent: inventoryKinds[c.kind] + " · " + c.enumerated + " dizin girdisi, " + c.selected_records + " kayıt seçildi · kaynak tarama sınırı" })), ...data.warnings.map(textContent => h("p", { class: "warn small", textContent })));
            overlapSlot.replaceChildren(localAgentOverlapPanel(data.rows));
            const complete = data.partial === false && data.latest_records_complete === true && capped.length === 0;
            list.replaceChildren(...(data.rows.length ? data.rows.map(inventoryCard) : [h("p", { class: complete ? "muted" : "warn", textContent: complete
                        ? "Bu kapsamda Hangar kayıtlı oturum veya görev yok."
                        : "Bu sorguda kayıt gözlenmedi; tarama tamamlanmadığı için kayıt bulunmadığı doğrulanamadı. Daha dar filtreyle yeniden oku." })]));
        }
        catch (error) {
            if (seq === generation)
                showError(list, error);
        }
    };
    refresh.addEventListener("click", () => void load());
    filter.addEventListener("input", updateFilterNote);
    filter.addEventListener("keydown", event => { if (event.key === "Enter")
        void load(); });
    kind.addEventListener("change", () => void load());
    live.addEventListener("change", () => void load());
    await load();
}
const checkDeployTask = (i) => api(`/deploy/${encodeURIComponent(i.env)}/${encodeURIComponent(i.key)}/check`, { method: "POST" });
const PHASES = {
    failed: ["Başarısız", "failed", 0],
    error: ["Doğrulama hatası", "indeterminate", 1],
    pending: ["Deploy bekliyor", "indeterminate", 2],
    deploying: ["Deploy ediliyor", "indeterminate", 3],
    building: ["Build sürüyor", "indeterminate", 4],
    unknown: ["Doğrulanamadı", "", 5],
    up_to_date: ["Güncel", "done", 6],
};
function deployDisplayPhase(i) {
    if (i.stale)
        return ["Eski · doğrulanamadı", "indeterminate", 1];
    const b = i.linked_build;
    if (i.phase === "building" && b && !b.error && b.building === false && b.result) {
        return ["Jira / Jenkins uyuşmazlığı", "indeterminate", PHASES.building[2]];
    }
    return PHASES[i.phase];
}
// A PR target can be matched to a monitored deployment branch, but that does
// not prove that the issue's commit is deployed. No guessed service mapping.
async function drawIssueDeploy(box, getDev, retry) {
    box.replaceChildren(h("p", { class: "muted", textContent: "Hedef ortam kanıtı okunuyor…" }));
    const refresh = h("button", { type: "button", textContent: "Durumu oku" });
    refresh.addEventListener("click", retry);
    const go = h("button", { type: "button", textContent: "Deploy ekranını aç" });
    go.addEventListener("click", () => show("deploy"));
    try {
        const [report, initial] = await Promise.all([getDev(), api("/deploy")]);
        let data = initial;
        let checking = null;
        let message = "";
        const branch = (value) => value.replace(/^refs\/heads\//, "");
        const paint = () => {
            if (!box.isConnected)
                return;
            const matched = report ? data.state.items.filter(i => i.repo && i.branch && report.prs.some(p => (i.repo === p.project + "/" + p.repo) && branch(i.branch) === branch(p.to))) : [];
            const rows = matched.map(i => {
                const id = i.env + "/" + i.key;
                const check = h("button", { type: "button", disabled: checking !== null || !data.enabled, textContent: checking === id ? "Kontrol ediliyor…" : "Görevi kontrol et" });
                check.addEventListener("click", async () => {
                    if (checking !== null)
                        return;
                    checking = id;
                    message = "";
                    paint();
                    try {
                        data = await checkDeployTask(i);
                        message = data.checked?.errors.join("\n") ?? "";
                    }
                    catch (error) {
                        message = error instanceof Error ? error.message : String(error);
                    }
                    finally {
                        checking = null;
                        paint();
                    }
                });
                return h("tr", {}, h("td", { textContent: i.env }), h("td", { textContent: i.service + " · " + i.repo + " · " + i.key }), h("td", { class: "mono", textContent: i.branch || "—" }), h("td", {}, pill(deployDisplayPhase(i)[0], deployDisplayPhase(i)[1]), i.checked_at ? h("div", { class: "muted small", textContent: new Date(i.checked_at * 1000).toLocaleString("tr-TR") }) : null, i.error ? h("div", { class: "error small", textContent: i.error }) : null), h("td", {}, check));
            });
            refresh.disabled = checking !== null;
            box.replaceChildren(h("div", { class: "bar" }, refresh, go), h("p", { class: "muted small", textContent: "Yalnız PR hedefiyle birebir eşleşen izlenen repo/branch gösterilir. Bu, işin commit'inin deploy edildiğinin kanıtı değildir." }), h("p", { class: "muted small", textContent: data.state.checked_at === null ? "Toplu doğrulama yok." : "Son toplu doğrulama: " + new Date(data.state.checked_at * 1000).toLocaleString("tr-TR") }), ...(message ? [h("p", { class: "error", textContent: message })] : []), ...(matched.length ? [h("table", {}, h("thead", {}, h("tr", {}, ...["Ortam", "Servis / repo", "Hedef branch", "Durum", "Kontrol"].map(textContent => h("th", { textContent })))), h("tbody", {}, ...rows))] : [h("p", { class: "muted", textContent: !report ? "PR kanıtı okunamadı." : !data.enabled ? "Deploy izleme kapalı." : "Bu işe ait doğrulanmış PR hedefiyle eşleşen ortam kaydı yok." })]));
        };
        paint();
    }
    catch (error) {
        showError(box, error);
        box.append(h("div", { class: "bar" }, refresh, go));
    }
}
const deployOpen = new Set();
const deployDetailsOpen = new Set();
let deployOnlyAction = false;
const DEPLOY_COMPACT_PREF = "ted.deploy.compact";
let deployCompact = false;
try {
    deployCompact = localStorage.getItem(DEPLOY_COMPACT_PREF) === "1";
}
catch { /* optional display preference */ }
// This opens TED's existing read-only Jira issue view; that view supplies the
// validated external Jira URL. Never invent a browse URL from a Git ref.
function deployIssueLink(key) {
    if (!/^[A-Z][A-Z0-9]*-\d+$/.test(key))
        return h("span", { textContent: key });
    const link = h("button", { type: "button", class: "linkish deploy-issue-link", textContent: key, title: key + " Jira işini aç" });
    link.addEventListener("click", () => openWorkspaceIssue(key));
    return link;
}
async function renderDeploy() {
    if (activeScreen !== 'deploy')
        return;
    const target = view;
    const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    const info = h("span", { class: "muted small" });
    const refresh = h("button", { type: "button", textContent: "Şimdi kontrol et" });
    const auto = h("input", { type: "checkbox" });
    const only = h("input", { type: "checkbox", checked: deployOnlyAction });
    const compactCards = h("input", { type: "checkbox", checked: deployCompact });
    target.replaceChildren(h("div", { class: "bar" }, h("label", { class: "toggle" }, auto, " Otomatik deploy"), h("label", { class: "toggle" }, only, " Yalnız aksiyon gerekenler"), h("label", { class: "toggle" }, compactCards, " Küçük kartlar"), h("span", { class: "grow" }), info, refresh), body);
    let data = null;
    let checkingId = null;
    let fullBusy = false;
    let deploying = false;
    const busy = () => fullBusy || checkingId !== null || deploying;
    const short = (c) => (c ? c.slice(0, 8) : "-");
    const secAgo = (t) => (t ? ago(t * 1000) : "");
    const draw = () => {
        if (!data)
            return;
        auto.checked = data.auto;
        const frequency = data.interval_seconds === 3600 ? "saatte bir" : `${Math.round(data.interval_seconds / 60)} dk'da bir`;
        const window = data.poll_window_start && data.poll_window_end ? ` · ${data.poll_window_start}–${data.poll_window_end}` : "";
        refresh.disabled = busy();
        info.textContent = deploying ? "deploy başlatılıyor…" : fullBusy ? "kontrol ediliyor…" : (data.state.checked_at ? `son toplu kontrol ${secAgo(data.state.checked_at)} önce` : "henüz toplu kontrol edilmedi") + " · " + frequency + window;
        if (!data.enabled) {
            body.replaceChildren(emptyState("Deploy takibi kapalı", "Merge edilen PR'ların hangi ortama gittiğini izlemek için ted.toml içinde [deploy] enabled = true yapın. Örnek: ted.example.toml.", openSettingsButton()));
            return;
        }
        const out = data.state.errors.map((e) => h("p", { class: "error", textContent: e }));
        // Ambiguity is determined before filtering, not just among visible cards.
        const scopeCounts = new Map();
        for (const i of data.state.items) {
            const scope = JSON.stringify([i.env, i.key]);
            scopeCounts.set(scope, (scopeCounts.get(scope) ?? 0) + 1);
        }
        const envCounts = new Map();
        for (const env of data.environments)
            envCounts.set(env.name, (envCounts.get(env.name) ?? 0) + 1);
        for (const env of data.environments) {
            const items = data.state.items
                .filter((i) => i.env === env.name && (!deployOnlyAction || i.phase !== "up_to_date"))
                .sort((a, b) => PHASES[a.phase][2] - PHASES[b.phase][2] || b.pending_count - a.pending_count || a.service.localeCompare(b.service));
            out.push(h("div", { class: "grp", textContent: `${env.label} · ${items.length}${env.auto ? "" : " · otomatik deploy kapalı"}` }));
            out.push(h("div", { class: deployCompact && items.length ? "deploy-compact-grid" : "list" }, ...(items.length ? items.map(i => card(i, scopeCounts.get(JSON.stringify([i.env, i.key])) === 1 && envCounts.get(i.env) === 1)) : [h("p", { class: "muted pad", textContent: "Görev yok." })])));
        }
        body.replaceChildren(...out);
    };
    const card = (i, unique) => {
        const id = `${i.env}/${i.key}`;
        const [label, kind] = deployDisplayPhase(i);
        const open = deployOpen.has(id);
        const lines = [];
        const epicKey = /^(?:refs\/heads\/)?epic\/([A-Z][A-Z0-9]*-\d+)(?:[_-][^/]+)?$/.exec(i.branch ?? "")?.[1];
        // The backend's task key remains authoritative for task check/deploy.
        // If a custom branch mapping differs, label the branch's Jira task separately.
        const otherEpic = epicKey && epicKey !== i.key ? epicKey : null;
        lines.push(h("div", { class: "sub deploy-identity" }, deployCompact ? null : deployIssueLink(i.key), `${deployCompact ? "" : " · "}${i.status}${i.repo ? ` · ${i.repo}` : ""}${i.branch ? ` · ⎇ ${i.branch}` : ""}`, !deployCompact && otherEpic ? h("span", {}, " · Epic işi: ", deployIssueLink(otherEpic)) : null, i.checked_at ? ` · görev kontrolü ${secAgo(i.checked_at)} önce` : ""));
        if (i.head)
            lines.push(h("div", { class: "sub" }, `${i.verification_required ? "Doğrulanan commit" : "deploy"}: ${short(i.deployed)} → branch: ${short(i.head)}${i.pending_count ? ` · ${i.pending_count}${i.pending_more ? "+" : ""} commit bekliyor` : ""}`));
        if (i.deploy_tag)
            lines.push(h("div", { class: "sub" }, "Jenkins → Git tag: ", h("code", { textContent: i.deploy_tag })));
        if (i.verification_required && i.verification_error)
            lines.push(h("div", { class: "sub warn", textContent: `Doğrulanamadı: ${i.verification_error}. Otomatik deploy kapalı.` }));
        lines.push(h("div", { class: "sub" }, `${i.stale ? "Önceki (doğrulanmamış) " : ""}Deployed version: ${i.version ?? "—"} · Jira build: ${i.build_status ?? "—"} `, i.build_url && safeHref(i.build_url) ? h("a", { href: safeHref(i.build_url) ?? "", target: "_blank", rel: "noopener noreferrer", textContent: "build" }) : null));
        if (i.linked_build) {
            const b = i.linked_build;
            const state = b.error ? `Doğrulanamadı: ${b.error}` : b.building ? "Çalışıyor" : b.result ?? "Bilinmiyor";
            lines.push(h("div", { class: "sub", textContent: `Jira linkindeki Jenkins #${b.number}: ${state} · kontrol ${secAgo(b.checked_at)} önce` }));
            if (!b.error && b.building === false && b.result)
                lines.push(h("div", { class: "sub warn", textContent: "Jira hâlâ build sürüyor diyor. Link önceki build'e ait olabilir; yeni deploy Jira güncellenene kadar engelli." }));
        }
        if (i.error)
            lines.push(h("div", { class: "sub error", textContent: i.error }));
        if (i.attempt)
            lines.push(h("div", { class: "sub warn", textContent: `${i.attempt.auto ? "Otomatik deploy" : "Deploy"} ${secAgo(i.attempt.at)} önce ${i.attempt.unconfirmed ? "gönderildi, Jira'dan cevap alınamadı" : "başlatıldı"} (${short(i.attempt.target)}); ${i.attempt.needs_review ? "sonucu bulunamadı. Jira'yı kontrol edin; deploy bittiyse kapatın. O zamana kadar yeni deploy başlatılmaz" : "toplu kontrol sonucu bekleniyor"}` }));
        if (i.last)
            lines.push(h("div", { class: `sub ${i.last.ok || i.phase === "up_to_date" ? "" : "error"}`, textContent: `${i.phase === "up_to_date" && !i.last.ok ? "Önceki deneme" : "Son deploy"}${i.last.auto ? " (otomatik)" : ""} ${secAgo(i.last.at)} önce · ${short(i.last.target)} · ${i.last.message}` }));
        if (open && i.pending.length) {
            lines.push(h("ul", { class: "sub" }, ...i.pending.map((c) => h("li", {}, h("code", { textContent: short(c.id) }), ` ${c.message} `, h("span", { class: "muted", textContent: `${c.author}${c.time ? ` · ${ago(c.time)} önce` : ""}` })))));
        }
        const evidence = deployCardEvidence(i, unique);
        lines.push(evidence);
        const actions = [];
        const check = h("button", { type: "button", class: "ghost", disabled: busy(), textContent: checkingId === id ? "Kontrol ediliyor…" : "Görevi kontrol et" });
        check.addEventListener("click", async () => {
            if (busy())
                return;
            checkingId = id;
            draw();
            let failure = null;
            try {
                data = await checkDeployTask(i);
                if (data.checked?.errors.length)
                    failure = new Error(data.checked.errors.join("\n"));
            }
            catch (error) {
                failure = error;
            }
            finally {
                checkingId = null;
                draw();
                if (failure)
                    alertError(failure);
            }
        });
        actions.push(check);
        if (i.pending.length) {
            const b = h("button", { type: "button", class: "ghost", textContent: open ? "Commitleri gizle" : "Commitler" });
            b.addEventListener("click", () => {
                if (open)
                    deployOpen.delete(id);
                else
                    deployOpen.add(id);
                draw();
            });
            actions.push(b);
        }
        if (i.attempt?.needs_review) {
            const b = h("button", { type: "button", disabled: busy(), textContent: "Deploy bitti, kapat" });
            b.addEventListener("click", () => void resolveDeploy(i));
            actions.push(b);
        }
        if (i.head && !i.attempt && i.phase !== "building" && !i.error) {
            const needs = i.phase === "pending" || i.phase === "failed" || i.phase === "unknown";
            const b = h("button", { type: "button", class: needs ? "" : "ghost", disabled: busy(), textContent: i.pending_count ? `Deploy (${i.pending_count})` : needs ? "Deploy" : "Yeniden deploy" });
            b.addEventListener("click", () => void deployNow(i));
            actions.push(b);
        }
        if (deployCompact) {
            // Keep the summary short. All evidence and deploy controls remain in the
            // expanded card, so compact mode never encourages hidden-warning actions.
            const details = h("details", { class: "deploy-compact-details", open: deployDetailsOpen.has(id) }, h("summary", { textContent: "Ayrıntılar" }), h("div", { class: "deploy-detail-body" }, ...lines, h("div", { class: "actions" }, ...actions.slice(1))));
            details.addEventListener("toggle", () => {
                if (!details.isConnected)
                    return;
                if (details.open)
                    deployDetailsOpen.add(id);
                else {
                    deployDetailsOpen.delete(id);
                    evidence.open = false;
                }
            });
            return h("div", { class: "row deploy deploy-compact-card" }, h("div", { class: "deploy-card-head" }, h("span", { class: "key", textContent: i.service }), pill(label, kind)), h("div", { class: "sub deploy-identity" }, deployIssueLink(i.key), otherEpic ? h("span", {}, " · Epic işi: ", deployIssueLink(otherEpic)) : null, ` · ${i.status}${i.pending_count ? ` · ${i.pending_count}${i.pending_more ? "+" : ""} commit bekliyor` : ""}`), i.error || i.verification_error || i.attempt || (i.last && !i.last.ok && i.phase !== "up_to_date") ?
                h("div", { class: "sub warn", textContent: "Ayrıntılarda doğrulama veya deploy uyarısı var." }) : null, h("div", { class: "actions" }, check), details);
        }
        return h("div", { class: "row deploy" }, h("span", { class: "key", textContent: i.service }), pill(label, kind), h("span", { class: "actions" }, ...actions), ...lines);
    };
    const resolveDeploy = (i) => confirm(`${i.service} · ${i.env}: önceki deploy kapatılsın mı?\n\nÖnce Jira ${i.key} üzerinde deploy'un sürmediğini kontrol edin. Kapatınca görev yeniden deploy edilebilir.`)
        ? postDeploy(i, "/resolve") : undefined;
    const deployNow = async (i) => {
        if (busy())
            return;
        const list = i.pending.slice(0, 8).map((c) => `• ${c.message}`).join("\n");
        if (!confirm(`${i.service} · ${i.env} deploy edilsin mi?\n\nJira ${i.key} üzerinden deploy geçişi tetiklenecek.${i.verification_required && (!i.deployed || i.verification_error) ? "\nUyarı: Mevcut deploy doğrulanamadı; bu elle tetiklenen bir deploy olacak." : ""}\n${i.branch ?? ""} @ ${short(i.head)}${list ? `\n\n${list}` : ""}`))
            return;
        await postDeploy(i, "");
    };
    const postDeploy = async (i, action) => {
        if (busy())
            return;
        deploying = true;
        draw();
        let failure = null;
        try {
            data = await api(`/deploy/${encodeURIComponent(i.env)}/${encodeURIComponent(i.key)}${action}`, { method: "POST" });
        }
        catch (error) {
            failure = error;
        }
        finally {
            deploying = false;
            draw();
            if (failure)
                alertError(failure);
        }
    };
    const alertError = (error) => {
        body.prepend(h("p", { class: "error", textContent: error instanceof Error ? error.message : String(error) }));
    };
    auto.addEventListener("change", async () => {
        auto.disabled = true;
        try {
            const settings = await api("/settings");
            const saved = await api("/settings", { method: "PUT", body: JSON.stringify({ ...settings, auto_deploy: auto.checked }) });
            if (data)
                data.auto = Boolean(saved.auto_deploy);
            draw();
        }
        catch (error) {
            auto.checked = !auto.checked;
            alertError(error);
        }
        auto.disabled = false;
    });
    only.addEventListener("change", () => {
        deployOnlyAction = only.checked;
        draw();
    });
    compactCards.addEventListener("change", () => {
        deployCompact = compactCards.checked;
        try {
            localStorage.setItem(DEPLOY_COMPACT_PREF, deployCompact ? "1" : "0");
        }
        catch { /* optional display preference */ }
        draw();
    });
    refresh.addEventListener("click", async () => {
        if (!data || busy())
            return;
        fullBusy = true;
        draw();
        let failure = null;
        try {
            data = await api("/deploy/refresh", { method: "POST" });
        }
        catch (error) {
            failure = error;
        }
        finally {
            fullBusy = false;
            draw();
            if (failure)
                alertError(failure);
        }
    });
    try {
        data = await api("/deploy");
        draw();
    }
    catch (error) {
        showError(body, error);
    }
}
// ---------- Shell ----------
let statusCache = null;
async function refreshStatus() {
    try {
        statusCache = await api("/status");
        setConnection(true);
        showPendingApprovals(statusCache.pending_approvals ?? 0);
        badge.hidden = !statusCache.draft_unsent;
        statusLine.textContent = statusCache.scheduler_error
            ? `Worklog hatası: ${statusCache.scheduler_error}`
            : statusCache.auto_send
                ? `Worklog ${statusCache.run_at}'da girilir · ${statusCache.backend}`
                : `Worklog taslağı ${statusCache.run_at}'da hazırlanır, gönderim sizde · ${statusCache.backend}`;
        statusLine.className = statusCache.scheduler_error ? "error" : "";
        if (statusCache.version) {
            // The running build is always visible, so a stale background TED is easy to spot.
            statusLine.textContent += ` · Hangar ${statusCache.version}`;
            const logo = document.querySelector("header > strong");
            if (logo)
                logo.setAttribute("title", `Hangar ${statusCache.version}`);
            document.title = `Hangar ${statusCache.version}`;
        }
        // A half-finished update is never reopened or retried by itself, so say so here.
        statusLine.title = statusCache.update_attention ?? "";
        if (statusCache.update_attention) {
            statusLine.textContent += " · Güncelleme tamamlanamadı: Ayarlar > Güncellemeler";
            statusLine.className = "error";
        }
    }
    catch (error) {
        statusLine.textContent =
            error instanceof ApiError && error.status === 401
                ? "Oturum anahtarı yok: daemon'ın yazdığı adresi açın."
                : "Daemon'a ulaşılamıyor.";
        statusLine.className = "error";
        setConnection(false);
    }
}
// ---------- Status bar ----------
// Bottom bar: daemon connection, running operations (Output), pending approvals, active dock tab.
const sbConn = document.getElementById("sb-conn");
const sbOps = document.getElementById("sb-ops");
const sbApprovals = document.getElementById("sb-approvals");
const sbPanel = document.getElementById("sb-panel");
// Browser uses the HTML footer; the actual native shell owns a separate,
// nonprivileged status child. Simulated desktop/browser pages keep the footer.
const nativeStatus = Boolean(window.__TED_NATIVE_STATUS__);
document.documentElement.classList.toggle("ted-native-status", nativeStatus);
function setConnection(ok) {
    sbConn.textContent = ok ? "● Daemon bağlı" : "● Daemon yok";
    sbConn.className = "sb-item " + (ok ? "sb-ok" : "sb-bad");
}
function showPendingApprovals(pending) {
    sbApprovals.hidden = !pending;
    sbApprovals.textContent = `${pending} onay bekliyor`;
    // Activity-bar style badge on the sidebar entry (hidden from the accessible name).
    const tab = document.querySelector('#sidebar [data-view="approvals"]');
    if (tab) {
        tab.querySelector(".tab-badge")?.remove();
        if (pending > 0)
            tab.append(h("span", { class: "tab-badge", ariaHidden: "true", textContent: pending > 99 ? "99+" : String(pending) }));
    }
}
// Names of running operations only (no history). One request at a time, bounded by a timeout,
// and none while the Output tab shows the same data or the window is hidden.
let dockActive = null;
let opsPending = false;
let opsGeneration = 0;
function paintOps(active) {
    if (nativeStatus)
        return;
    const names = active.slice(0, 8);
    sbOps.textContent = names.length ? `${names.length} işlem sürüyor: ${names.join(" · ")}` : "Çalışan işlem yok";
    sbOps.classList.toggle("sb-busy", names.length > 0);
}
async function refreshOps() {
    if (nativeStatus || opsPending || dockActive === "output" || document.hidden)
        return;
    const seq = opsGeneration;
    opsPending = true;
    const controller = new AbortController();
    const timeout = window.setTimeout(() => controller.abort(), 3000);
    try {
        const out = await api("/activity", { signal: controller.signal });
        // A response started before opening Output must not replace its newer data.
        if (seq === opsGeneration && dockActive !== "output")
            paintOps(out.active);
    }
    catch { /* the connection indicator already reports the daemon state */ }
    finally {
        window.clearTimeout(timeout);
        opsPending = false;
    }
}
const panelNames = { terminal: "Terminal", output: "Output", trace: "Trace", pods: "Pod logları" };
const JENKINS_OUTCOMES = {
    failure: ["Başarısız", "failed", 0],
    unstable: ["Kararsız", "failed", 1],
    building: ["Çalışıyor", "indeterminate", 2],
    aborted: ["İptal", "", 3],
    not_built: ["Çalışmadı", "", 4],
    unknown: ["Bilinmiyor", "", 5],
    success: ["Başarılı", "done", 6],
};
const jenkinsOpen = new Set();
let jenkinsOnlyProblems = false;
async function renderJenkins() {
    if (activeScreen !== 'jenkins')
        return;
    const target = view;
    const body = h("div", {}, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    const info = h("span", { class: "muted small" });
    const refresh = h("button", { type: "button", textContent: "Şimdi kontrol et" });
    const only = h("input", { type: "checkbox", checked: jenkinsOnlyProblems });
    target.replaceChildren(h("div", { class: "bar" }, h("label", { class: "toggle" }, only, " Yalnız sorunlular"), h("span", { class: "grow" }), info, refresh), body);
    let data = null;
    const logs = new Map();
    const minutes = (s) => (s >= 60 ? `${Math.floor(s / 60)} dk ${s % 60} sn` : `${s} sn`);
    const rank = (j) => JENKINS_OUTCOMES[j.builds[0]?.outcome ?? "unknown"][2];
    const draw = () => {
        if (!data)
            return;
        info.textContent = `${data.state.checked_at ? `son kontrol ${ago(data.state.checked_at * 1000)} önce` : "henüz kontrol edilmedi"} · ${data.auto_poll ? `${Math.round(data.interval_seconds / 60)} dk'da bir` : "manuel kontrol"}`;
        if (!data.enabled) {
            body.replaceChildren(emptyState("Jenkins izleme kapalı", "Build durumlarını görmek için ted.toml içinde [jenkins] enabled = true yapın. Jenkins yalnız okunur; build tetiklenmez.", openSettingsButton()));
            return;
        }
        const jobs = data.state.jobs
            .filter((j) => !jenkinsOnlyProblems || rank(j) < 2 || j.error)
            .sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
        const out = data.state.errors.map((e) => h("p", { class: "error", textContent: e }));
        out.push(h("div", { class: "list" }, ...(jobs.length ? jobs.map(card) : [h("p", { class: "muted pad", textContent: "Job yok." })])));
        body.replaceChildren(...out);
    };
    const card = (job) => {
        const last = job.builds[0];
        const [label, kind] = JENKINS_OUTCOMES[last?.outcome ?? "unknown"];
        const open = jenkinsOpen.has(job.name);
        const lines = [];
        if (last) {
            lines.push(h("div", { class: "sub" }, `#${last.number} · ${last.started ? `${ago(last.started * 1000)} önce` : ""}${last.outcome === "building" ? "" : ` · ${minutes(last.duration_seconds)}`} `, last.url && safeHref(last.url) ? h("a", { href: safeHref(last.url) ?? "", target: "_blank", rel: "noopener noreferrer", textContent: "aç" }) : null));
        }
        if (job.error)
            lines.push(h("div", { class: "sub error", textContent: job.error }));
        if (open) {
            lines.push(h("ul", { class: "sub" }, ...job.builds.map((b) => h("li", {}, `#${b.number} · ${JENKINS_OUTCOMES[b.outcome][0]}${b.outcome === "building" ? "" : ` · ${minutes(b.duration_seconds)}`}`))));
            const failed = job.builds.find((b) => b.outcome === "failure" || b.outcome === "unstable");
            const text = failed ? logs.get(`${job.name}/${failed.number}`) : undefined;
            if (text !== undefined)
                lines.push(h("pre", { class: "sub", textContent: text }));
        }
        const actions = [];
        const details = h("button", { type: "button", class: "ghost", textContent: open ? "Gizle" : "Ayrıntı" });
        details.addEventListener("click", () => {
            if (open)
                jenkinsOpen.delete(job.name);
            else {
                jenkinsOpen.add(job.name);
                const failed = job.builds.find((b) => b.outcome === "failure" || b.outcome === "unstable");
                if (failed && job.failure_log?.build === failed.number)
                    logs.set(`${job.name}/${failed.number}`, job.failure_log.lines);
                else if (failed && !logs.has(`${job.name}/${failed.number}`))
                    void loadLog(job, failed.number);
            }
            draw();
        });
        actions.push(details);
        return h("div", { class: "row deploy" }, h("span", { class: "key", textContent: job.name }), pill(label, kind), h("span", { class: "actions" }, ...actions), ...lines);
    };
    const loadLog = async (job, build) => {
        const key = `${job.name}/${build}`;
        logs.set(key, "Log yükleniyor…");
        try {
            const r = await api(`/jenkins/log?job=${encodeURIComponent(job.name)}&build=${build}`);
            logs.set(key, r.log);
        }
        catch (error) {
            logs.set(key, error instanceof Error ? error.message : String(error));
        }
        draw();
    };
    only.addEventListener("change", () => {
        jenkinsOnlyProblems = only.checked;
        draw();
    });
    refresh.addEventListener("click", async () => {
        refresh.disabled = true;
        try {
            data = await api("/jenkins/refresh", { method: "POST" });
            draw();
        }
        catch (error) {
            body.replaceChildren(h("p", { class: "error", textContent: error instanceof Error ? error.message : String(error) }));
        }
        refresh.disabled = false;
    });
    try {
        data = await api("/jenkins");
        draw();
    }
    catch (error) {
        body.replaceChildren(h("p", { class: "error", textContent: error instanceof Error ? error.message : String(error) }));
    }
}
function daySignal(title, badge, action, detail, subtitle) {
    return h("article", { class: "day-signal" }, h("div", { class: "day-signal-head" }, h("div", { class: "day-signal-title" }, h("strong", { textContent: title }), subtitle ? h("span", { class: "muted small", textContent: subtitle }) : null), h("div", { class: "day-signal-actions" }, badge, action)), detail ? h("p", { class: "small day-signal-detail", textContent: detail }) : null);
}
function dayDeployBadge(phase) {
    // Share the Deploy screen vocabulary, including its fail-closed unknown label.
    const [label, kind] = Object.prototype.hasOwnProperty.call(PHASES, phase) ? PHASES[phase] : PHASES.unknown;
    return pill(label, kind);
}
async function renderDay() {
    if (activeScreen !== 'today')
        return;
    const target = view;
    const day = h("div", { class: "daydesk" });
    const focus = h("section", { class: "day-card" });
    const sessions = h("section", { class: "day-card" });
    const signals = h("section", { class: "day-card", ariaLabel: "Bekleyen kararlar" });
    const localQueue = h("section", { class: "day-card local-today-queue", ariaLabel: "Yerel öneri kuyruğu" });
    const msg = h("p", { class: "muted small", role: "status" });
    const refresh = h("button", { type: "button", textContent: "Yerel durumu yenile" });
    day.append(h("div", { class: "day-hero" }, h("div", {}, h("p", { class: "muted small", textContent: new Date().toLocaleDateString("tr-TR", { weekday: "long", day: "numeric", month: "long", year: "numeric" }) }), h("h1", { textContent: "Günüm" }), h("p", { class: "muted", textContent: "Üç odak işi. Bekleyen kararlar. Kaldığın yerden devam." })), refresh), h("div", { class: "day-grid" }, h("div", { class: "day-side" }, focus, localQueue), h("div", { class: "day-side" }, signals, sessions)), morningPanel(), msg);
    target.replaceChildren(day);
    const pin = h("input", { placeholder: "Jira anahtarı (örn. PROJ-123)", ariaLabel: "Odak Jira anahtarı", type: "text" });
    const add = h("button", { type: "button", textContent: "Sabitle", class: "primary" });
    const pick = h("button", { type: "button", textContent: "Jira işlerine git" });
    pick.addEventListener("click", () => show("issues"));
    const result = h("div");
    const signalMsg = h("p", { class: "muted", role: "status", textContent: "Review ve build kaynakları henüz sorgulanmadı." });
    const fetchSignals = h("button", { type: "button", textContent: "Review ve build sinyallerini getir" });
    fetchSignals.addEventListener("click", async () => {
        fetchSignals.disabled = true;
        signalMsg.textContent = "Kaynaklar okunuyor…";
        result.replaceChildren();
        try {
            const r = await workspaceRequest({ action: "morning" });
            if (!document.contains(day))
                return;
            // Keep sources with required actions or unavailable evidence, not clear Jira task rows.
            const rows = r.decision_rows.filter(x => x.state !== "clear" && (x.source !== "Jira" || x.state === "unavailable" || x.state === "stale"));
            // Keep the counted snapshot available in this panel. Expanding it must not
            // fetch another snapshot or drop a later source's unavailable evidence.
            const previewLimit = 8;
            const card = (x) => daySignal(x.title, pill(x.state === "action" ? "Takip et" : "Veri doğrulanmadı", x.state === "action" ? "indeterminate" : ""), x.url && /^https?:\/\//i.test(x.url) ? h("a", { href: x.url, target: "_blank", rel: "noopener noreferrer", class: "day-signal-action", textContent: "Kaynağı aç" }) : null, x.blocker, x.source + " · " + x.next_action);
            const records = h("div", { id: "day-decision-results", role: "region", ariaLabel: "Review ve build kayıtları" }, ...rows.slice(0, previewLimit).map(card));
            if (rows.length > previewLimit) {
                const hiddenCounts = new Map();
                for (const row of rows.slice(previewLimit))
                    hiddenCounts.set(row.source, (hiddenCounts.get(row.source) || 0) + 1);
                const hiddenSummary = "Gizli kaynaklar: " + Array.from(hiddenCounts, ([source, count]) => `${source}: ${count}`).join(" · ");
                const shown = h("p", { class: "muted small", role: "status" });
                const hiddenInfo = h("p", { class: "muted small", textContent: hiddenSummary });
                const toggle = h("button", { type: "button" });
                toggle.setAttribute("aria-controls", records.id);
                const controls = h("div", {}, shown, toggle);
                let expanded = false;
                const updatePage = () => {
                    shown.textContent = `${expanded ? rows.length : previewLimit}/${rows.length} gösteriliyor`;
                    toggle.textContent = expanded ? `İlk ${previewLimit} kaydı göster` : `Kalan ${rows.length - previewLimit} kaydı göster`;
                    toggle.setAttribute("aria-expanded", String(expanded));
                    if (expanded)
                        hiddenInfo.remove();
                    else
                        controls.append(hiddenInfo);
                };
                toggle.addEventListener("click", () => {
                    expanded = !expanded;
                    if (expanded)
                        records.append(...rows.slice(previewLimit).map(card));
                    else
                        while (records.childElementCount > previewLimit)
                            records.lastElementChild.remove();
                    updatePage();
                });
                updatePage();
                result.replaceChildren(controls, records);
            }
            else
                result.replaceChildren(records);
            signalMsg.textContent = rows.length ? rows.length + " sinyal · " + new Date().toLocaleTimeString("tr-TR") : "Kaynakların döndürdüğü acil sinyal yok.";
        }
        catch (e) {
            signalMsg.textContent = String(e);
        }
        finally {
            fetchSignals.disabled = false;
        }
    });
    let cached = tasks;
    if (!cached.length) {
        try {
            cached = (JSON.parse(localStorage.getItem(ISSUES_CACHE) || "{}").tasks ?? []);
        }
        catch {
            cached = [];
        }
    }
    const title = (key) => cached.find(t => t.key === key)?.summary || "Jira başlığı henüz okunmadı";
    const open = (key, label = "İşi aç") => { const b = h("button", { type: "button", class: "linkish", textContent: label }); b.addEventListener("click", () => openWorkspaceIssue(key)); return b; };
    let refreshing = false, redrawPending = false;
    const draw = async () => {
        // A focus mutation can complete while an older overview is in flight.
        // Coalesce successful edits, but never render/enqueue the superseded scope.
        if (refreshing) {
            redrawPending = true;
            localTodayLoading(localQueue, true);
            return;
        }
        refreshing = true;
        refresh.disabled = true;
        localTodayLoading(localQueue);
        try {
            const data = await workspaceRequest({ action: "overview" });
            if (!day.isConnected || redrawPending)
                return;
            focus.replaceChildren(h("div", { class: "day-title" }, h("h2", { textContent: "Odak işlerim" }), pill(data.focus.length + "/3")), h("p", { class: "muted small", textContent: "Sıralamayı sen belirlersin. Hangar başka bir işi sessizce öne almaz." }), ...data.focus.map((key, index) => {
                const info = data.focus_sessions.find(s => s.key === key);
                const rm = h("button", { type: "button", class: "ghost", textContent: "Kaldır", ariaLabel: key + " odaktan kaldır" });
                rm.addEventListener("click", async () => { try {
                    await workspaceRequest({ action: "focus_remove", key });
                    await draw();
                }
                catch (e) {
                    showError(msg, e);
                } });
                return h("article", { class: "focus-item" }, h("div", { class: "session-head" }, h("span", { class: "focus-number", textContent: String(index + 1) }), h("strong", { textContent: key }), rm), h("h3", { textContent: title(key) }), info?.next_action ? h("p", { class: "session-next", textContent: "Sıradaki: " + info.next_action }) : h("p", { class: "muted small", textContent: "Sıradaki adım henüz kaydedilmedi." }), open(key));
            }), ...(data.focus.length ? [] : [h("p", { class: "muted", textContent: "Bugün hangi üç iş önemli? Jira anahtarıyla sabitle veya İşler ekranından seç." })]), h("div", { class: "bar" }, pin, add), pick);
            add.disabled = data.focus.length >= 3;
            sessions.replaceChildren(h("div", { class: "day-title" }, h("h2", { textContent: "Son oturumlar" }), pill(data.session_count + " kayıt")), h("p", { class: "muted small", textContent: "Son kayıtlar; Claude'un canlı process durumu değildir." }), ...data.sessions.slice(0, 5).map(s => h("article", { class: "day-session" }, h("div", { class: "session-head" }, open(s.key, s.key), pill(s.ended_at ? "Kapalı kayıt" : "Açık kayıt")), h("strong", { textContent: title(s.key) }), h("p", { class: "muted small", textContent: s.agent + (s.analysis_stage === "analysis" ? " · Analiz" : s.analysis_stage === "development" ? " · Development" : "") + " · " + s.last_seen_at.slice(0, 16).replace("T", " ") }), s.next_action ? h("p", { textContent: "Sıradaki: " + s.next_action }) : null)), ...(data.sessions.length ? [] : [h("p", { class: "muted", textContent: "Jira işinin altında bir Claude veya Copilot oturumu bağladığında burada görünür." })]));
            const dep = data.deploy;
            signals.replaceChildren(h("div", { class: "day-title" }, h("h2", { textContent: "Bekleyen kararlar" }), pill("Manuel", "indeterminate")), h("h3", { textContent: "Deploy önbelleği" }), h("p", { class: "muted small day-signal-meta", textContent: !dep.enabled ? "Deploy izleme kapalı." : !dep.fresh ? "Güncel deploy kanıtı yok; Servisler'den doğrula." : dep.checked_at && Number.isFinite(dep.checked_at) ? "Son kontrol: " + new Date(dep.checked_at * 1000).toLocaleString("tr-TR", { dateStyle: "short", timeStyle: "medium" }) : "Son kontrol zamanı bilinmiyor." }), ...(dep.enabled && dep.fresh ? dep.items.map(r => {
                const action = open(r.key);
                action.classList.add("day-signal-action");
                action.setAttribute("aria-label", "İşi aç: " + r.key);
                return daySignal(r.env + " · " + r.service, dayDeployBadge(r.phase), action, r.detail, r.key);
            }) : []), ...(dep.enabled && dep.fresh && !dep.items.length ? [h("p", { class: "muted small", textContent: "Son önbellekte aksiyon gerektiren deploy yok." })] : []), h("h3", { textContent: "Review / Build" }), fetchSignals, signalMsg, result);
            msg.textContent = data.warnings.join(" · ");
            void drawLocalToday(localQueue, data.focus, data.sessions.slice(0, 5).map(s => s.key), open);
        }
        catch (e) {
            if (day.isConnected && !redrawPending) {
                localTodayFailure(localQueue);
                showError(msg, e);
            }
        }
        finally {
            refreshing = false;
            refresh.disabled = false;
            if (redrawPending) {
                redrawPending = false;
                if (day.isConnected)
                    void draw();
            }
        }
    };
    add.addEventListener("click", async () => { if (!pin.value.trim())
        return; try {
        await workspaceRequest({ action: "focus_add", key: pin.value.trim().toUpperCase() });
        pin.value = "";
        await draw();
    }
    catch (e) {
        showError(msg, e);
    } });
    refresh.addEventListener("click", () => void draw());
    await draw();
}
// Primary destinations are one click away; only service/settings tools have sub-navigation.
const navGroups = {
    today: [], issues: [], project: [], prs: [], worklog: [], approvals: [], confluence: [], files: [],
    services: [["deploy", "Deploy"], ["jenkins", "Jenkins"], ["compare", "Karşılaştır"], ["errors", "Hata Takibi · Analiz"]],
    config: [["config", "Ayarlar"], ["live", "Canlı sürümler"], ["agents", "Agent Manager"], ["performance", "Performans"], ["prompt-review", "AI · Prompt"], ["ai-ui-actions", "AI · Arayüz eylemleri"]],
};
let activeScreen = "today";
let projectIssueKey = "";
const projectExplorer = new ProjectExplorer(key => { projectIssueKey = key; issueTabs.open(key); renderIssueTabs(); });
// A settings form may hold drafts not yet reflected in the TOML textarea.
// Track edits conservatively for the lifetime of the mounted form; reloading
// the saved config establishes a new baseline, including dynamic controls.
let configEditRevision = 0;
let configExitReady;
let manualUpdateExit;
for (const type of ["input", "change"])
    document.addEventListener(type, () => {
        if (activeScreen === "config")
            configEditRevision++;
    }, true);
function configAllowsManualUpdate() {
    return activeScreen === "config" && configExitReady?.() === true;
}
// Text the person typed lives only in its field until it is sent or saved, and
// a field cannot tell us which save (if any) has happened. So every edit is
// remembered (programmatic events count too: failing closed is the safe side)
// and an edited field keeps the screen busy until it is mounted anew, even when
// it is empty again: emptying a saved text is a change too. Choices (select,
// checkbox, radio) may be half of an unsent form and count the same way.
const TEXT_FIELD_TYPES = new Set(["", "text", "search", "url", "email", "tel", "password", "number", "date", "time", "datetime-local", "month", "week"]);
const editedFields = new WeakSet();
let choiceEdited = false;
const textField = (el) => el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && TEXT_FIELD_TYPES.has(el.type));
for (const type of ["input", "change"])
    document.addEventListener(type, event => {
        const el = event.target;
        if (textField(el))
            editedFields.add(el);
        else if (el instanceof HTMLSelectElement || el instanceof HTMLInputElement)
            choiceEdited = true;
    }, true);
function unsentInput() {
    if (choiceEdited || writesInFlight > 0)
        return true;
    // Voice input keeps its own phases (permission, recording, transcribing,
    // sending, ready draft), some of which leave the field empty or disabled.
    for (const card of Array.from(document.querySelectorAll(".ai-ui-card")))
        if (card.tedUpdateBusy?.() === true)
            return true;
    for (const el of Array.from(document.querySelectorAll("textarea, input"))) {
        // The terminal's hidden input forwards keys to its process and is fenced natively.
        if (el.classList.contains("xterm-helper-textarea"))
            continue;
        if (!textField(el))
            continue;
        // A half-typed number reads as an empty value but is still typed text.
        if (el.validity?.badInput || editedFields.has(el))
            return true;
        // Text written by code (a voice transcript, a generated draft) fires no
        // event, but it is not the markup's own value either: it counts too.
        // A disabled field still holds its text.
        if (el.value !== "" && !el.readOnly && el.value !== el.defaultValue)
            return true;
    }
    return false;
}
// One switch for the whole widening beyond the read-only Files screen.
const UPDATE_WIDEN_BEYOND_FILES = true;
// Screens whose state this check understands. A screen not listed here is
// treated as unknown, and unknown never allows the app to close itself.
const UPDATE_KNOWN_SCREENS = new Set(["today", "issues", "project", "prs", "worklog", "approvals", "confluence", "files", "deploy", "jenkins", "compare", "errors", "live", "agents", "performance", "prompt-review", "ai-ui-actions"]);
function updateEditorClean() {
    // A write on its way to the daemon (an autosave, an approval...) is lost by a
    // close on any screen, Files and Settings included. Only the update request
    // itself is not counted (see api()).
    if (writesInFlight > 0)
        return false;
    // Compare drafts live in memory whichever screen is showing, and their cells
    // are contenteditable="plaintext-only", so both are checked explicitly.
    for (const draft of mergeDrafts.values())
        if (sideDirty(draft, "left") || sideDirty(draft, "right"))
            return false;
    if (projectExplorer.unsavedFiles().length || root.querySelector(".analysis-workspace[data-dirty=true]") || document.querySelector('dialog[open], [contenteditable]:not([contenteditable="false"])'))
        return false;
    // The file viewer is read-only and always safe to close.
    if (activeScreen === "files")
        return !!view.querySelector(".filedesk");
    // Settings hold a draft that is not flagged anywhere else: closing needs the
    // explicit second click, same mounted view, and the still-current clean
    // baseline. A background update cannot close it.
    if (activeScreen === "config")
        return configAllowsManualUpdate() && manualUpdateExit?.view === view && performance.now() < manualUpdateExit.until;
    // Every other known screen: closing is fine as long as nothing the person
    // typed or chose is still waiting to be sent or saved.
    return UPDATE_WIDEN_BEYOND_FILES && UPDATE_KNOWN_SCREENS.has(activeScreen) && view.isConnected && !unsentInput();
}
// Only the actual native dashboard receives this exact-attempt challenge.
window.__tedGuardUpdateExit = async (attempt) => {
    const invoke = window.__TAURI__?.core?.invoke;
    if (!invoke)
        return;
    const clean = updateEditorClean();
    manualUpdateExit = undefined;
    if (!clean) {
        await invoke("update_editor_exit_native", { attempt, clean: false });
        return;
    }
    const inert = document.body.inert;
    document.body.inert = true;
    let accepted = false;
    const block = (event) => { event.preventDefault(); event.stopImmediatePropagation(); };
    const events = ["keydown", "beforeinput", "paste", "pointerdown", "click", "drop"];
    for (const type of events)
        window.addEventListener(type, block, true);
    try {
        accepted = await invoke("update_editor_exit_native", { attempt, clean: true }) === true;
    }
    finally {
        if (!accepted) {
            document.body.inert = inert;
            for (const type of events)
                window.removeEventListener(type, block, true);
        }
    }
};
const issueTabs = new IssueTabHistory();
const issueTabsElement = document.getElementById("issue-tabs");
function canLeaveIssue() {
    return !root.querySelector(".analysis-workspace[data-dirty=true]") || confirm("Kaydedilmemiş analiz değişiklikleri var. Bu işten ayrılmak istiyor musun?");
}
function renderIssueTabs() {
    issueTabsElement.hidden = !["issues", "project"].includes(activeScreen) || !issueTabs.entries().length;
    issueTabsElement.replaceChildren(...issueTabs.entries().map(key => {
        const selected = key === issueTabs.current();
        const open = h("button", { type: "button", textContent: key, ariaPressed: String(selected), title: key });
        open.addEventListener("click", () => { if (activeScreen === "project") {
            projectIssueKey = key;
            issueTabs.open(key);
            show("project", true);
        }
        else if (!openMountedIssueTab?.(key))
            openWorkspaceIssue(key); });
        const close = h("button", { type: "button", textContent: "×", ariaLabel: key + " sekmesini kapat" });
        close.addEventListener("click", () => {
            if (selected && !canLeaveIssue())
                return;
            issueTabs.close(key);
            if (selected) {
                if (activeScreen === "project") {
                    projectIssueKey = issueTabs.current();
                    show("project", true);
                }
                else if (!openMountedIssueTab?.(issueTabs.current())) {
                    requestedIssue = issueTabs.current();
                    show("issues", true);
                }
            }
            else
                renderIssueTabs();
        });
        const tabElement = h("div", { class: "issue-tab" + (selected ? " active" : "") }, open, close);
        // Middle click closes a tab, like an editor.
        tabElement.addEventListener("mousedown", e => { if (e.button === 1)
            e.preventDefault(); });
        tabElement.addEventListener("auxclick", e => { if (e.button === 1) {
            e.preventDefault();
            close.click();
        } });
        return tabElement;
    }));
}
function show(name, leaveConfirmed = false, agentInitial) {
    if (name === "services")
        name = "deploy";
    if (!leaveConfirmed && !canLeaveIssue()) {
        requestedIssue = "";
        return;
    }
    if (activeScreen === "project")
        projectExplorer.dispose();
    if (name === "confluence" && activeScreen !== "confluence")
        cfTab = "tree";
    manualUpdateExit = undefined;
    configExitReady = undefined;
    choiceEdited = false;
    activeScreen = name;
    if (name === "project" && projectIssueKey)
        issueTabs.open(projectIssueKey);
    const group = Object.keys(navGroups).find(k => k === name || navGroups[k].some(([id]) => id === name)) ?? "issues";
    document.querySelectorAll("button.tab").forEach(b => {
        const selected = b.dataset.view === group;
        b.classList.toggle("active", selected);
        if (selected)
            b.setAttribute("aria-current", "page");
        else
            b.removeAttribute("aria-current");
    });
    const secondary = document.getElementById("workspace-nav");
    secondary.replaceChildren(...navGroups[group].map(([id, label]) => {
        const btn = h("button", { type: "button", class: "chip" + (id === name ? " on" : ""), textContent: label });
        btn.addEventListener("click", () => show(id));
        return btn;
    }));
    secondary.hidden = navGroups[group].length === 0;
    refreshWorkspaceNavigationLabel();
    renderIssueTabs();
    const views = { project: async () => projectExplorer.mount(view, projectIssueKey || issueTabs.current()), today: renderDay, deploy: renderDeploy, jenkins: renderJenkins, worklog: renderWorklog, live: renderLive, errors: renderAnalyzer, files: renderFiles, approvals: renderApprovals, confluence: renderConfluence, compare: renderCompare, prs: renderPrs, agents: () => renderAgents(agentInitial), config: renderConfig, performance: renderPerformance, "prompt-review": renderPromptReview, "ai-ui-actions": renderAiUiActions };
    view = h("div", { class: "screen-view" });
    root.replaceChildren(view);
    root.scrollTop = 0;
    void (views[name] ?? renderIssues)();
}
document.querySelectorAll("button.tab").forEach(b => b.addEventListener("click", () => show(b.dataset.view ?? "issues")));
const desktopTerminal = document.getElementById("desktop-terminal");
const isDesktop = Boolean(window.__TED_DESKTOP__);
function openNativeTerminal(url = "/__ted_terminal") {
    utilityDock.openTerminal();
    const height = utilityDock.preferredHeight();
    window.location.href = url + (url.includes("?") ? "&" : "?panel=show&") + "height=" + height;
}
if (isDesktop) {
    desktopTerminal.hidden = false;
    desktopTerminal.addEventListener("click", () => utilityDock.terminalSelected() ? utilityDock.select(null) : openNativeTerminal());
}
function paletteFuzzy(query, text) {
    if (!query)
        return [];
    const hay = text.toLocaleLowerCase("tr"), needle = query.toLocaleLowerCase("tr");
    const at = hay.indexOf(needle);
    if (at >= 0)
        return Array.from({ length: needle.length }, (_, i) => at + i);
    const hits = [];
    let from = 0;
    for (const ch of needle) {
        if (ch === " ")
            continue;
        const found = hay.indexOf(ch, from);
        if (found < 0)
            return null;
        hits.push(found);
        from = found + 1;
    }
    // Scattered letters are not a match: the hits must stay reasonably close together.
    return hits.length > 1 && hits[hits.length - 1] - hits[0] + 1 > hits.length * 2 + 1 ? null : hits;
}
function paletteScore(hits, textLength) {
    if (!hits.length)
        return 0;
    const span = hits[hits.length - 1] - hits[0] + 1;
    return span * 4 + hits[0] + textLength / 20 - (hits.every((h, i) => i === 0 || h === hits[i - 1] + 1) ? 30 : 0);
}
function paletteLabel(text, hits) {
    const out = h("span", { class: "pk-label" });
    const marked = new Set(hits);
    let run = "", on = false;
    const flush = () => { if (!run)
        return; out.append(on ? h("mark", { textContent: run }) : document.createTextNode(run)); run = ""; };
    Array.from(text).forEach((ch, i) => { const m = marked.has(i); if (m !== on) {
        flush();
        on = m;
    } run += ch; });
    flush();
    return out;
}
function setupCommandPalette() {
    const dialog = document.getElementById("command-palette");
    const query = document.getElementById("command-query");
    const results = document.getElementById("command-results");
    results.setAttribute("role", "listbox");
    const hint = h("div", { class: "pk-foot", textContent: "↑↓ gezin · Enter seç · Esc kapat · > yazarak komutlar" });
    dialog.append(hint);
    const screens = [
        ["Günüm", "today", "Alt+1"], ["İşler", "issues", "Alt+2"], ["Proje / Explorer", "project", "Alt+3"], ["PR'lar", "prs", "Alt+4"],
        ["Deploy / Servisler", "deploy", "Alt+5"], ["Jenkins", "jenkins"], ["Hata Takibi · Analiz", "errors"], ["Karşılaştır", "compare"],
        ["Worklog", "worklog", "Alt+6"], ["Onaylar", "approvals", "Alt+7"], ["Dokümanlar", "confluence", "Alt+8"], ["Dosyalar", "files", "Alt+9"],
        ["Ayarlar", "config", "Ctrl+,"], ["Canlı sürümler", "live"], ["AI · Prompt", "prompt-review"], ["AI · Arayüz eylemleri", "ai-ui-actions"],
    ];
    const screenItems = screens.map(([label, id, key]) => ({ label, group: "Ekranlar", hint: key, run: () => show(id) }));
    const panelItems = [
        { label: "Pod logları", group: "Paneller", run: () => utilityDock.select("pods") },
        { label: "Trace", group: "Paneller", run: () => utilityDock.select("trace") },
        { label: "Output", group: "Paneller", run: () => utilityDock.select("output") },
        ...(isDesktop ? [{ label: "Terminal", group: "Paneller", run: () => openNativeTerminal() }] : []),
    ];
    const commandItems = [
        { label: "Kenar çubuğunu aç/kapat", group: "Komutlar", hint: "Ctrl+B", run: toggleShellSidebar },
        { label: "Alt paneli aç/kapat", group: "Komutlar", hint: "Ctrl+J", run: () => utilityDock.select(utilityDock.activePanel() === null ? lastDockPanel : null) },
        { label: "Odak modu (Zen) aç/kapat", group: "Komutlar", hint: "Ctrl+Alt+Z", run: toggleShellZen },
        { label: "Tema: sıradakine geç", group: "Komutlar", run: cycleShellTheme },
        ...SHELL_THEMES.map(([id, name]) => ({ label: "Tema: " + name, group: "Komutlar", run: () => setShellTheme(id) })),
    ];
    const draw = () => {
        const raw = query.value, commandsOnly = raw.trimStart().startsWith(">"), q = (commandsOnly ? raw.trimStart().slice(1) : raw).trim();
        let searchable = tasks;
        if (!searchable.length) {
            try {
                searchable = JSON.parse(localStorage.getItem(ISSUES_CACHE) ?? "{}").tasks ?? [];
            }
            catch { /* optional cache */ }
        }
        let pool;
        if (commandsOnly)
            pool = [...commandItems, ...screenItems.map(i => ({ ...i, group: "Git" })), ...panelItems];
        else {
            pool = [...screenItems, ...panelItems];
            if (q)
                pool.push(...commandItems);
            else {
                const recent = issueTabs.entries().slice().reverse().map(key => ({ label: key + " · " + (searchable.find(t => t.key === key)?.summary ?? "Jira işi"), group: "Son açılanlar", run: () => openWorkspaceIssue(key) }));
                pool = [...recent.slice(0, 5), ...pool];
            }
            pool.push(...searchable.filter(t => q && [t.key, t.summary].some(v => paletteFuzzy(q, v)))
                .slice(0, 40).map(t => ({ label: t.key + " · " + t.summary, group: "İşler", run: () => openWorkspaceIssue(t.key) })));
            const key = raw.trim().toUpperCase();
            if (/^[A-Z][A-Z0-9_-]*-\d+$/.test(key) && !searchable.some(t => t.key === key))
                pool.unshift({ label: key + " · Jira işini aç", group: "İşler", run: () => openWorkspaceIssue(key) });
        }
        const scored = pool.map((item, order) => { const hits = paletteFuzzy(q, item.label); return hits ? { item, hits, order, score: paletteScore(hits, item.label.length) } : null; })
            .filter((m) => m !== null);
        if (q)
            scored.sort((x, y) => x.score - y.score || x.order - y.order);
        const shown = (q ? scored.slice(0, 30) : scored);
        const nodes = [];
        let lastGroup = "";
        shown.forEach(({ item, hits }, i) => {
            if (!q && item.group !== lastGroup) {
                nodes.push(h("div", { class: "pk-group", role: "presentation", textContent: item.group }));
            }
            lastGroup = item.group;
            const btn = h("button", { type: "button", role: "option", id: "pk-" + i, class: "pk-item" }, paletteLabel(item.label, hits), ...(q && item.group !== "Ekranlar" ? [h("span", { class: "pk-kind", textContent: item.group })] : []), ...(item.hint ? [h("kbd", { textContent: item.hint })] : []));
            btn.addEventListener("click", () => { dialog.close(); item.run(); });
            btn.addEventListener("mousemove", () => setActive(i));
            nodes.push(btn);
        });
        results.replaceChildren(...nodes, ...(shown.length ? [] : [h("p", { class: "muted pad", textContent: "Eşleşme yok." })]));
        active = -1;
        setActive(0);
    };
    let active = -1;
    const options = () => Array.from(results.querySelectorAll("button.pk-item"));
    const setActive = (index) => {
        const list = options();
        if (!list.length) {
            query.removeAttribute("aria-activedescendant");
            return;
        }
        active = Math.max(0, Math.min(index, list.length - 1));
        list.forEach((b, i) => { b.classList.toggle("active", i === active); b.setAttribute("aria-selected", String(i === active)); });
        query.setAttribute("aria-activedescendant", list[active].id);
        list[active].scrollIntoView({ block: "nearest" });
    };
    const open = (prefix = "") => { if (dialog.open)
        return; query.value = prefix; draw(); dialog.showModal(); query.focus(); };
    document.getElementById("command-toggle").addEventListener("click", () => open());
    document.getElementById("command-close").addEventListener("click", () => dialog.close());
    query.addEventListener("input", draw);
    dialog.addEventListener("keydown", e => {
        if (e.key === "Escape") {
            e.preventDefault();
            dialog.close();
        }
        else if (e.key === "Enter") {
            e.preventDefault();
            options()[Math.max(active, 0)]?.click();
        }
        else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            const n = options().length;
            if (n)
                setActive(e.key === "ArrowDown" ? (active + 1) % n : (active - 1 + n) % n);
        }
    });
    document.addEventListener("keydown", e => {
        const mod = e.ctrlKey || e.metaKey;
        if (mod && e.key.toLowerCase() === "k") {
            e.preventDefault();
            open();
        }
        else if (mod && e.shiftKey && e.key.toLowerCase() === "p") {
            e.preventDefault();
            if (dialog.open) {
                query.value = ">";
                draw();
            }
            else
                open(">");
        }
    });
}
const outputPanel = createOutputPanel(document.getElementById("output-panel"), () => utilityDock.select(null), paintOps);
const showOutput = outputPanel.show;
const showPods = createPodsPanel(document.getElementById("pods-panel"), () => utilityDock.select(null));
let traceMounted = false;
const tracePanel = document.getElementById("trace-panel");
const utilityDock = new UtilityDock({
    showOutput, showPods,
    showTrace: () => {
        if (traceMounted)
            return;
        traceMounted = true;
        tracePanel.replaceChildren(h("p", { class: "muted", textContent: "Trace ayarları yükleniyor…" }));
        void renderTrace(tracePanel).then(() => {
            if (!tracePanel.querySelector("input")) {
                traceMounted = false;
                const retry = h("button", { type: "button", textContent: "Trace'i yeniden aç" });
                retry.addEventListener("click", () => { utilityDock.select(null); utilityDock.select("trace"); });
                tracePanel.append(retry);
            }
        });
    },
    hideTerminal: () => { if (isDesktop)
        window.location.href = "/__ted_terminal?panel=hide"; },
    maximizeTerminal: maximized => { if (isDesktop)
        window.location.href = "/__ted_terminal?panel=" + (maximized ? "maximize" : "restore"); },
});
// The native host reports layout only, including after same-webview re-docking.
const nativeDockWindow = window;
window.addEventListener("ted:native-dock-layout", () => { if (nativeDockWindow.__TED_NATIVE_DOCK__)
    utilityDock.nativeChanged(nativeDockWindow.__TED_NATIVE_DOCK__); });
if (isDesktop && nativeDockWindow.__TED_NATIVE_DOCK__)
    utilityDock.nativeChanged(nativeDockWindow.__TED_NATIVE_DOCK__);
setupCommandPalette();
initShellPrefs();
// Editor-style shortcuts. Alt+digit (not Ctrl) because browsers reserve Ctrl+digit for their own tabs.
let lastDockPanel = "output";
const shellViewOrder = ["today", "issues", "project", "prs", "services", "worklog", "approvals", "confluence", "files"];
shellViewOrder.forEach((view, i) => {
    const tab = document.querySelector("#sidebar [data-view=\"" + view + "\"]");
    if (tab)
        tab.title = (tab.textContent ?? "").trim() + " (Alt+" + (i + 1) + ")";
});
document.addEventListener("keydown", e => {
    if (e.defaultPrevented || e.shiftKey)
        return;
    const mod = e.ctrlKey || e.metaKey;
    if (mod && !e.altKey && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleShellSidebar();
    }
    else if (mod && !e.altKey && e.key.toLowerCase() === "j") {
        e.preventDefault();
        const active = utilityDock.activePanel();
        if (active === "output" || active === "trace" || active === "pods") {
            lastDockPanel = active;
            utilityDock.select(null);
        }
        else if (active === null)
            utilityDock.select(lastDockPanel);
    }
    else if (mod && e.altKey && e.key.toLowerCase() === "z") {
        e.preventDefault();
        toggleShellZen();
    }
    else if (e.key === "Escape" && document.body.classList.contains("zen") && !document.querySelector("dialog[open]"))
        setShellZen(false);
    else if (mod && !e.altKey && e.key === ",") {
        e.preventDefault();
        show("config");
    }
    else if (e.altKey && !mod && /^[1-9]$/.test(e.key) && shellViewOrder[Number(e.key) - 1]) {
        e.preventDefault();
        show(shellViewOrder[Number(e.key) - 1]);
    }
});
let reportedPanel = null;
let panelSignal;
utilityDock.onChange = active => {
    const was = dockActive;
    dockActive = active;
    if (was !== active)
        opsGeneration++;
    if (was === "output" && active !== "output")
        void refreshOps();
    sbPanel.textContent = active ? "Alt panel: " + panelNames[active] : "";
    if (nativeStatus && active !== reportedPanel) {
        if (panelSignal !== undefined)
            window.clearTimeout(panelSignal);
        // UtilityDock may just have requested a native park; send the bounded
        // panel enum as a separate deferred navigation, not an overlapping one.
        panelSignal = window.setTimeout(() => {
            reportedPanel = dockActive;
            window.location.href = "/__ted_status_panel?panel=" + (dockActive ?? "none");
        }, 50);
    }
};
sbOps.addEventListener("click", () => utilityDock.select("output"));
sbApprovals.addEventListener("click", () => show("approvals"));
if (nativeStatus) {
    window.addEventListener("ted:status-open-output", () => utilityDock.select("output"));
    window.addEventListener("ted:status-open-approvals", () => show("approvals"));
}
else {
    void refreshOps();
    setInterval(() => void refreshOps(), 5000);
}
void refreshStatus();
setInterval(() => void refreshStatus(), 60000);
show(shellIsWorkspace() ? "issues" : "today");
const analyzerState = {
    config: null,
    query: "",
    env: "",
    days: 0,
    from: "",
    to: "",
    streams: new Set(),
    job: "",
    result: null,
    report: null,
    selected: "",
    find: "",
    hideExamined: false,
    poll: 0,
};
const AN_DAYS = [1, 3, 7, 14, 31];
const AN_STATUS = { new: "Yeni", "in-progress": "Üzerinde çalışılıyor", done: "Bitti" };
function anSpark(daily) {
    const days = Object.keys(daily).sort();
    const max = Math.max(1, ...Object.values(daily));
    const box = h("span", { class: "spark", title: days.map((d) => `${d}: ${daily[d]}`).join("\n") });
    for (const d of days.slice(-14)) {
        const bar = h("i");
        bar.style.height = `${Math.max(2, Math.round((daily[d] / max) * 16))}px`;
        box.append(bar);
    }
    return box;
}
function fill(percent) {
    const el = h("i");
    el.style.width = `${percent}%`;
    return el;
}
function anDate(ts) {
    const d = new Date(ts);
    if (Number.isNaN(d.getTime()))
        return ts;
    const pad = (n) => String(n).padStart(2, "0");
    return `${pad(d.getDate())}.${pad(d.getMonth() + 1)} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
async function renderAnalyzer() {
    if (activeScreen !== 'errors')
        return;
    const target = view;
    const st = analyzerState;
    if (!st.config) {
        try {
            const config = await api("/analyzer/config");
            if (!target.isConnected)
                return;
            st.config = config;
            st.query = st.config.queries[0]?.id ?? "";
            st.days = st.config.days;
            st.env = st.config.environments[0]?.name ?? "";
        }
        catch (error) {
            showError(target, error);
            return;
        }
    }
    const cfg = st.config;
    if (!cfg.queries.some((q) => q.id === st.query))
        st.query = cfg.queries[0]?.id ?? "";
    const query = h("select", { ariaLabel: "Sorgu" }, ...cfg.queries.map((q) => h("option", { value: q.id, textContent: q.user ? `${q.label} (benim)` : q.label, title: q.description })));
    query.value = st.query;
    const addQuery = h("button", { type: "button", class: "ghost icon-btn", textContent: "+", title: "Yeni sorgu ekle", ariaLabel: "Yeni sorgu ekle" });
    addQuery.addEventListener("click", () => openQueryForm(null));
    const queryInfo = h("div", { class: "qinfo" });
    const queryForm = h("div", { class: "qform", hidden: true });
    const current = () => cfg.queries.find((q) => q.id === st.query);
    const reloadQueries = async () => {
        cfg.queries = (await api("/analyzer/config")).queries;
        void renderAnalyzer();
    };
    const drawQueryInfo = () => {
        const q = current();
        const parts = [];
        if (q) {
            parts.push(h("div", {}, h("span", { class: "muted small", textContent: q.kind === "exception" ? "İstisna sınıfına göre" : `${q.group_field} alanına göre` }), " ", h("code", { textContent: q.query })), q.description ? h("div", { class: "muted small", textContent: q.description }) : null);
            if (q.user) {
                const edit = h("button", { type: "button", class: "small-btn", textContent: "Düzenle" });
                edit.addEventListener("click", () => openQueryForm(q));
                const del = h("button", { type: "button", class: "small-btn", textContent: "Sil" });
                del.addEventListener("click", async () => {
                    if (!confirm(`"${q.label}" sorgusu silinsin mi?`))
                        return;
                    await api(`/analyzer/queries/${q.id}`, { method: "DELETE" }).catch((e) => showError(body, e));
                    await reloadQueries();
                });
                parts.push(h("div", { class: "bar" }, edit, del));
            }
            else {
                parts.push(h("div", { class: "muted small", textContent: "Ayar dosyasındaki sorgu burada değiştirilemez." }));
            }
        }
        queryInfo.replaceChildren(...compact(parts));
    };
    const openQueryForm = (editing) => {
        const label = h("input", { value: editing?.label ?? "", placeholder: "Ad (örn. Sistem hataları)", ariaLabel: "Sorgu adı" });
        const text = h("input", { class: "grow", value: editing?.query ?? "", placeholder: "Graylog sorgusu (örn. logType:error AND errorType:SYSTEM_ERR)", ariaLabel: "Graylog sorgusu" });
        const description = h("input", { class: "grow", value: editing?.description ?? "", placeholder: "Açıklama (isteğe bağlı)", ariaLabel: "Açıklama" });
        const kind = h("select", { ariaLabel: "Gruplama" }, h("option", { value: "exception", textContent: "İstisna sınıfına göre" }), h("option", { value: "field", textContent: "Alan değerine göre" }));
        kind.value = editing?.kind ?? "exception";
        const field = h("input", { value: editing?.group_field ?? "", placeholder: "Alan (log alanı veya JSON yolu, örn. method)", ariaLabel: "Gruplama alanı" });
        const syncField = () => (field.hidden = kind.value !== "field");
        kind.addEventListener("change", syncField);
        syncField();
        const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
        const cancelForm = h("button", { type: "button", textContent: "Vazgeç" });
        const message = h("span", { class: "error small" });
        cancelForm.addEventListener("click", () => (queryForm.hidden = true));
        save.addEventListener("click", async () => {
            try {
                const saved = await api("/analyzer/queries", {
                    method: "POST",
                    body: JSON.stringify({ id: editing?.id ?? "", label: label.value, query: text.value, description: description.value, kind: kind.value, group_field: kind.value === "field" ? field.value : "" }),
                });
                st.query = saved.id;
                await reloadQueries();
            }
            catch (error) {
                message.textContent = error instanceof Error ? error.message : String(error);
            }
        });
        queryForm.replaceChildren(h("div", { class: "bar" }, label, text), h("div", { class: "bar" }, description), h("div", { class: "bar" }, kind, field, save, cancelForm, message));
        queryForm.hidden = false;
    };
    query.addEventListener("change", () => {
        st.query = query.value;
        queryForm.hidden = true;
        drawQueryInfo();
    });
    const env = h("select", { ariaLabel: "Ortam" }, ...(cfg.environments.length ? cfg.environments.map((e) => h("option", { value: e.name, textContent: e.name })) : [h("option", { value: "", textContent: "varsayılan" })]));
    env.value = st.env;
    const days = h("select", { ariaLabel: "Aralık" }, ...AN_DAYS.map((d) => h("option", { value: String(d), textContent: `Son ${d} gün` })));
    if (!AN_DAYS.includes(st.days))
        days.prepend(h("option", { value: String(st.days), textContent: `Son ${st.days} gün` }));
    days.value = String(st.days);
    days.addEventListener("change", () => (st.days = Number(days.value)));
    const from = h("input", { type: "date", value: st.from, ariaLabel: "Başlangıç tarihi", title: "İsteğe bağlı: belirli bir tarih aralığı (UTC)" });
    const to = h("input", { type: "date", value: st.to, ariaLabel: "Bitiş tarihi" });
    from.addEventListener("change", () => (st.from = from.value));
    to.addEventListener("change", () => (st.to = to.value));
    const streams = h("details", { class: "streams" });
    const drawStreams = () => {
        const current = cfg.environments.find((e) => e.name === env.value)?.streams ?? [];
        for (const id of [...st.streams])
            if (!current.some((s) => s.id === id))
                st.streams.delete(id);
        const label = () => (st.streams.size ? `Stream (${st.streams.size})` : "Stream (hepsi)");
        const summary = h("summary", { textContent: label() });
        streams.replaceChildren(summary, h("div", { class: "menu" }, current.length === 0 ? h("p", { class: "muted", textContent: "Ayarlarda stream yok; tümünde taranır." }) : null, ...current.map((s) => {
            const box = h("input", { type: "checkbox", checked: st.streams.has(s.id) });
            box.addEventListener("change", () => {
                if (box.checked)
                    st.streams.add(s.id);
                else
                    st.streams.delete(s.id);
                summary.textContent = label();
            });
            return h("label", {}, box, ` ${s.label || s.id}`);
        })));
    };
    drawStreams();
    env.addEventListener("change", () => {
        st.env = env.value;
        drawStreams();
    });
    const run = h("button", { type: "button", class: "primary", textContent: "Analiz et" });
    const cancel = h("button", { type: "button", textContent: "İptal", hidden: true });
    const progress = h("span", { class: "muted small" });
    const body = h("div");
    const reports = h("details", { class: "streams" });
    const stopPolling = () => {
        window.clearTimeout(st.poll);
        st.poll = 0;
    };
    const finish = (job) => {
        run.disabled = false;
        cancel.hidden = true;
        if (job.error) {
            progress.textContent = "";
            body.replaceChildren(h("p", { class: "error", textContent: job.error }));
            return;
        }
        st.result = job.result ?? null;
        st.report = null;
        st.selected = "";
        progress.textContent = "";
        drawBody();
    };
    const pollJob = async () => {
        try {
            const job = await api(`/analyzer/jobs/${st.job}`);
            if (job.done)
                return finish(job);
            const p = job.progress;
            if (p)
                progress.textContent = p.phase === "analyzing" ? "Gruplanıyor…" : `${p.windows_done}/${p.windows_estimate} pencere · ${p.messages} mesaj`;
        }
        catch (error) {
            run.disabled = false;
            cancel.hidden = true;
            return showError(body, error);
        }
        st.poll = window.setTimeout(() => void pollJob(), 700);
    };
    run.addEventListener("click", async () => {
        stopPolling();
        const request = { query_id: st.query, environment: st.env, streams: [...st.streams] };
        if (st.from && st.to) {
            request.from = `${st.from}T00:00:00Z`;
            request.to = `${st.to}T23:59:59Z`;
        }
        else {
            request.days = st.days;
        }
        run.disabled = true;
        cancel.hidden = false;
        progress.textContent = "Başlıyor…";
        try {
            st.job = (await api("/analyzer/run", { method: "POST", body: JSON.stringify(request) })).id;
            void pollJob();
        }
        catch (error) {
            run.disabled = false;
            cancel.hidden = true;
            progress.textContent = "";
            showError(body, error);
        }
    });
    cancel.addEventListener("click", () => void api(`/analyzer/jobs/${st.job}/cancel`, { method: "POST" }).catch(() => undefined));
    const loadReports = async () => {
        try {
            const list = await api("/analyzer/reports");
            reports.replaceChildren(h("summary", { textContent: `Kayıtlı raporlar (${list.length})` }), h("div", { class: "menu wide" }, list.length === 0 ? h("p", { class: "muted", textContent: "Henüz rapor yok." }) : null, ...list.map((r) => {
                const open = h("button", { type: "button", class: "linklike", textContent: r.name });
                open.addEventListener("click", async () => {
                    try {
                        st.report = await api(`/analyzer/reports/${r.id}`);
                        st.result = null;
                        st.selected = "";
                        reports.open = false;
                        drawBody();
                    }
                    catch (error) {
                        showError(body, error);
                    }
                });
                const del = h("button", { type: "button", class: "small-btn", textContent: "Sil", title: "Raporu sil" });
                del.addEventListener("click", async () => {
                    if (!confirm(`"${r.name}" silinsin mi?`))
                        return;
                    await api(`/analyzer/reports/${r.id}`, { method: "DELETE" }).catch((e) => showError(body, e));
                    if (st.report?.id === r.id) {
                        st.report = null;
                        drawBody();
                    }
                    void loadReports();
                });
                return h("div", { class: "rrow" }, open, pill(AN_STATUS[r.status], r.status === "done" ? "done" : ""), h("span", { class: "muted small", textContent: `${r.examined}/${r.groups}` }), del);
            })));
        }
        catch (error) {
            reports.replaceChildren(h("summary", { textContent: "Kayıtlı raporlar" }), h("p", { class: "error", textContent: String(error) }));
        }
    };
    const drawBody = () => {
        const data = st.report ?? st.result;
        if (!data) {
            body.replaceChildren(h("p", { class: "muted", textContent: "Sorguyu ve aralığı seçip Analiz et'e basın. Sonuç, istisna sınıfına göre gruplanır." }));
            return;
        }
        const report = st.report;
        const groups = data.groups;
        const isExamined = (g) => !!report?.examined[g.key];
        const info = h("p", { class: "muted small" });
        const stats = "stats" in data ? data.stats : null;
        info.textContent = `${data.query_label} · ${anDate(data.from)} – ${anDate(data.to)} · ${data.scanned} mesaj tarandı, ${groups.length} grup` + ("ignored" in data && data.ignored ? `, ${data.ignored} yok sayıldı` : "") + (stats ? ` · ${stats.requests} istek, ${(stats.took_ms / 1000).toFixed(1)} sn` : "");
        const notes = [];
        if (stats?.partial)
            notes.push(h("p", { class: "warn small", textContent: `Tarama yarım kaldı: ${stats.reason}. Aralığı daraltın.` }));
        if ("warnings" in data)
            for (const w of data.warnings)
                notes.push(h("p", { class: "warn small", textContent: w }));
        const find = h("input", { type: "search", class: "grow", value: st.find, placeholder: "Sınıf, mesaj veya URL ara", ariaLabel: "Gruplarda ara" });
        const list = h("div", { class: "list" });
        const detail = h("div", { class: "panel tdet" });
        const bar = h("div", { class: "bar" }, find);
        if (report) {
            const hide = h("button", { type: "button", class: `chip${st.hideExamined ? " on" : ""}`, textContent: "Bakılanları gizle" });
            hide.addEventListener("click", () => {
                st.hideExamined = !st.hideExamined;
                hide.classList.toggle("on", st.hideExamined);
                drawList();
            });
            const status = h("select", { ariaLabel: "Durum" }, ...Object.keys(AN_STATUS).map((s) => h("option", { value: s, textContent: AN_STATUS[s] })));
            status.value = report.status;
            status.addEventListener("change", async () => {
                report.status = (await api(`/analyzer/reports/${report.id}`, { method: "PATCH", body: JSON.stringify({ status: status.value }) })).status;
                void loadReports();
            });
            bar.append(hide, status);
        }
        else if (st.result) {
            const name = h("input", { placeholder: "Rapor adı (isteğe bağlı)", ariaLabel: "Rapor adı" });
            const save = h("button", { type: "button", textContent: "Raporu kaydet" });
            save.addEventListener("click", async () => {
                try {
                    st.report = await api("/analyzer/reports", { method: "POST", body: JSON.stringify({ job: st.job, name: name.value }) });
                    st.result = null;
                    void loadReports();
                    drawBody();
                }
                catch (error) {
                    showError(detail, error);
                }
            });
            bar.append(name, save);
        }
        const match = (g) => {
            const q = st.find.trim().toLowerCase();
            if (st.hideExamined && isExamined(g))
                return false;
            return !q || g.key.toLowerCase().includes(q) || g.messages.some((m) => m.toLowerCase().includes(q)) || g.urls.some((u) => u.toLowerCase().includes(q));
        };
        const drawDetail = () => {
            const g = groups.find((x) => x.key === st.selected);
            if (!g) {
                detail.replaceChildren(h("p", { class: "muted", textContent: "Soldan bir grup seçin." }));
                return;
            }
            const copy = h("button", { type: "button", class: "small-btn", textContent: "Kopyala" });
            copy.addEventListener("click", () => void copyText(g.occurrences[0]?.samples[0]?.full_message ?? g.key, copy));
            const parts = [
                h("h2", { textContent: g.key.split(".").pop() ?? g.key, title: g.key }),
                h("div", { class: "meta" }, h("span", { textContent: g.key }), h("span", { textContent: `${g.count} kez` }), h("span", { textContent: `${anDate(g.first)} → ${anDate(g.last)}` }), anSpark(g.daily), copy),
            ];
            if (report) {
                const box = h("input", { type: "checkbox", checked: isExamined(g) });
                box.addEventListener("change", async () => {
                    const updated = await api(`/analyzer/reports/${report.id}`, { method: "PATCH", body: JSON.stringify({ key: g.key, examined: box.checked }) });
                    report.examined = updated.examined;
                    drawList();
                });
                const note = h("textarea", { rows: 3, value: report.notes[g.key] ?? "", placeholder: "Not (kök neden, bilet, karar…)", ariaLabel: "Not" });
                note.addEventListener("change", async () => {
                    const updated = await api(`/analyzer/reports/${report.id}`, { method: "PATCH", body: JSON.stringify({ key: g.key, note: note.value }) });
                    report.notes = updated.notes;
                });
                parts.push(h("label", { class: "small" }, box, " İncelendi"), note);
            }
            if (g.frames.length) {
                parts.push(h("h3", { textContent: "Stack (ilk kareler)" }), h("pre", { class: "code", textContent: g.frames.slice(0, 12).map((f) => `at ${f.method}${f.file ? ` (${f.file}${f.line ? `:${f.line}` : ""})` : ""}`).join("\n") }));
            }
            if (g.caused_by.length)
                parts.push(h("h3", { textContent: "Caused by" }), h("pre", { class: "code", textContent: g.caused_by.join("\n") }));
            parts.push(h("h3", { textContent: `Ayrı oluşumlar (${g.occurrences.length})` }));
            for (const o of g.occurrences) {
                const sample = o.samples[0];
                parts.push(h("details", { class: "occ" }, h("summary", {}, pill(String(o.count)), ` ${o.message ?? "(mesaj yok)"}`, o.url ? h("span", { class: "muted small", textContent: `  ${o.url}` }) : null), h("p", { class: "muted small", textContent: `${anDate(o.first)} → ${anDate(o.last)}${sample?.source ? ` · ${sample.source}` : ""}` }), sample ? h("pre", { class: "code", textContent: sample.full_message }) : null));
            }
            detail.replaceChildren(...compact(parts));
        };
        const drawList = () => {
            const shown = groups.filter(match);
            const max = Math.max(1, ...groups.map((g) => g.count));
            list.replaceChildren(...(shown.length === 0 ? [h("p", { class: "muted", textContent: groups.length ? "Eşleşen grup yok." : "Bu aralıkta eşleşen hata yok." })] : []), ...shown.map((g) => {
                const row = h("div", { class: `agrp${g.key === st.selected ? " selected" : ""}${isExamined(g) ? " examined" : ""}`, tabIndex: 0 }, h("div", { class: "top" }, h("strong", { textContent: g.key.split(".").pop() ?? g.key, title: g.key }), pill(String(g.count))), h("div", { class: "muted small", textContent: g.messages[0] ?? g.key }), h("div", { class: "bottom" }, h("span", { class: "bar1" }, fill(Math.round((g.count / max) * 100))), anSpark(g.daily), h("span", { class: "muted small", textContent: anDate(g.last) })));
                const select = () => {
                    st.selected = g.key;
                    drawList();
                    drawDetail();
                };
                row.addEventListener("click", select);
                row.addEventListener("keydown", (e) => {
                    if (e.key === "Enter")
                        select();
                });
                return row;
            }));
        };
        find.addEventListener("input", () => {
            st.find = find.value;
            drawList();
        });
        drawList();
        drawDetail();
        body.replaceChildren(info, ...notes, bar, h("div", { class: "split" }, list, detail));
    };
    run.disabled = run.disabled || !st.query;
    target.replaceChildren(h("div", { class: "bar" }, query, addQuery, env, streams, days, from, "–", to, run, cancel, progress, reports), queryInfo, queryForm, body);
    drawQueryInfo();
    drawBody();
    void loadReports();
    if (st.job && !st.result && !st.report) {
        // Come back to a scan that was still running when the tab was left.
        run.disabled = true;
        cancel.hidden = false;
        void pollJob();
    }
}
// ---------- Jira wiki markup ----------
// Jira Data Center returns descriptions and comments as wiki markup. This renders the
// common subset with DOM nodes only (no innerHTML), so issue text can never inject markup.
function wikiBlock(text, empty = "") {
    const box = h("div", { class: "desc wiki" });
    let source = (text ?? "").replace(/\r\n?/g, "\n");
    // HTML that arrived entity-escaped (&lt;p&gt;…) is decoded once, then sanitised like any HTML.
    if (!looksLikeHtml(source) && /&lt;\/?(p|div|br|span|strong|b|ul|ol|li|table|tr|td|a)\b/i.test(source)) {
        source = new DOMParser().parseFromString(source, "text/html").body.textContent ?? source;
    }
    if (!source.trim()) {
        box.append(empty);
        return box;
    }
    box.append(...(looksLikeHtml(source) ? htmlNodes(source) : wikiBlocks(source.split("\n"))));
    return box;
}
// Some Jira setups (rich-text editor plugins, imported issues, e-mail handlers) store
// descriptions and comments as HTML. It is parsed inertly with DOMParser (no scripts run,
// nothing is attached to the page) and rebuilt from an allow-list of tags: attributes are
// dropped except a checked http(s)/mailto href, so issue text can never inject markup.
const HTML_HINT = /<\/?(p|div|br|span|strong|b|em|i|u|s|ul|ol|li|table|tbody|thead|tr|td|th|h[1-6]|a|font|pre|code|blockquote|img|hr)\b[^>]*>/i;
function looksLikeHtml(text) {
    return HTML_HINT.test(text) && !/\{html\}/i.test(text);
}
const HTML_KEEP = {
    p: "p", div: "div", span: "span", br: "br", hr: "hr",
    b: "strong", strong: "strong", i: "em", em: "em", u: "u", s: "s", strike: "s", del: "s", ins: "u",
    sub: "sub", sup: "sup", code: "code", tt: "code", kbd: "code", pre: "pre", blockquote: "blockquote", cite: "cite",
    ul: "ul", ol: "ol", li: "li", dl: "dl", dt: "dt", dd: "dd",
    table: "table", thead: "thead", tbody: "tbody", tfoot: "tfoot", tr: "tr", th: "th", td: "td", caption: "caption",
    h1: "h3", h2: "h3", h3: "h4", h4: "h5", h5: "h6", h6: "h6",
    font: "span", center: "div", section: "div", article: "div", header: "div", footer: "div", main: "div",
};
const HTML_DROP = new Set(["script", "style", "iframe", "object", "embed", "noscript", "template", "head", "title", "meta", "link", "svg", "math", "form", "input", "button", "select", "textarea"]);
function htmlNodes(html) {
    const doc = new DOMParser().parseFromString(html, "text/html");
    return Array.from(doc.body.childNodes).flatMap(cleanNode);
}
function cleanNode(node) {
    if (node.nodeType === Node.TEXT_NODE)
        return [document.createTextNode(node.textContent ?? "")];
    if (node.nodeType !== Node.ELEMENT_NODE)
        return [];
    const el = node;
    const tag = el.tagName.toLowerCase();
    if (HTML_DROP.has(tag))
        return [];
    const children = () => Array.from(el.childNodes).flatMap(cleanNode);
    if (tag === "a") {
        const href = safeHref(el.getAttribute("href") ?? "");
        const inner = children();
        return [href ? h("a", { href, target: "_blank", rel: "noreferrer" }, ...inner) : h("span", {}, ...inner)];
    }
    if (tag === "img") {
        const name = (el.getAttribute("alt") || el.getAttribute("src") || "görsel").split("/").pop() ?? "görsel";
        return [h("span", { class: "muted", textContent: `[görsel: ${name}]` })];
    }
    if (tag === "table")
        return [h("table", { class: "wiki-table" }, ...children())];
    const mapped = HTML_KEEP[tag];
    if (!mapped)
        return children(); // unknown wrapper: keep its content only
    const out = document.createElement(mapped);
    if (mapped === "th" || mapped === "td") {
        for (const attr of ["colspan", "rowspan"]) {
            const v = Number(el.getAttribute(attr));
            if (Number.isInteger(v) && v > 1 && v < 50)
                out.setAttribute(attr, String(v));
        }
    }
    out.append(...children());
    return [out];
}
function wikiBlocks(lines) {
    const out = [];
    let para = [];
    const flush = () => {
        if (para.length) {
            const p = h("p");
            para.forEach((line, i) => {
                if (i > 0)
                    p.append(h("br"));
                p.append(...wikiInline(line));
            });
            out.push(p);
            para = [];
        }
    };
    for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        const trimmed = line.trim();
        const fence = /^\{(code|noformat|quote|panel|html)(?::[^}]*)?\}(.*)$/.exec(trimmed);
        if (fence) {
            flush();
            const kind = fence[1];
            const body = [];
            let rest = fence[2];
            const close = `{${kind}}`;
            let j = i;
            for (;;) {
                const end = rest.indexOf(close);
                if (end >= 0) {
                    if (rest.slice(0, end))
                        body.push(rest.slice(0, end));
                    break;
                }
                if (j > i || rest)
                    body.push(rest);
                j++;
                if (j >= lines.length)
                    break;
                rest = lines[j];
            }
            i = j;
            if (kind === "html") {
                out.push(h("div", {}, ...htmlNodes(body.join("\n"))));
            }
            else if (kind === "code" || kind === "noformat") {
                out.push(h("pre", {}, h("code", { textContent: body.join("\n").replace(/^\n+|\n+$/g, "") })));
            }
            else {
                const inner = wikiBlocks(body);
                out.push(kind === "quote" ? h("blockquote", {}, ...inner) : h("div", { class: "panel" }, ...inner));
            }
            continue;
        }
        if (!trimmed) {
            flush();
            continue;
        }
        const heading = /^h([1-6])\.\s+(.*)$/.exec(trimmed);
        if (heading) {
            flush();
            const level = Math.min(6, Number(heading[1]) + 2);
            out.push(h(`h${level}`, {}, ...wikiInline(heading[2])));
            continue;
        }
        if (/^bq\.\s/.test(trimmed)) {
            flush();
            out.push(h("blockquote", {}, ...wikiInline(trimmed.slice(3).trim())));
            continue;
        }
        if (/^-{4,}$/.test(trimmed)) {
            flush();
            out.push(h("hr"));
            continue;
        }
        if (/^[*#-]+\s/.test(trimmed)) {
            flush();
            const items = [];
            while (i < lines.length && /^[*#-]+\s/.test(lines[i].trim()))
                items.push(lines[i++].trim());
            i--;
            // a top-level switch between bullets and numbers starts a new list
            let group = [];
            for (const item of items) {
                if (group.length && (item[0] === "#") !== (group[0][0] === "#")) {
                    out.push(wikiList(group));
                    group = [];
                }
                group.push(item);
            }
            out.push(wikiList(group));
            continue;
        }
        if (trimmed.startsWith("|")) {
            flush();
            const rows = [];
            while (i < lines.length && lines[i].trim().startsWith("|"))
                rows.push(lines[i++].trim());
            i--;
            out.push(wikiTable(rows));
            continue;
        }
        para.push(line);
    }
    flush();
    return out;
}
function wikiList(items) {
    const root = { el: null };
    const stack = [];
    for (const item of items) {
        const m = /^([*#-]+)\s+(.*)$/.exec(item);
        if (!m)
            continue;
        const markers = m[1].replace(/-/g, "*");
        while (stack.length > markers.length || (stack.length && stack[stack.length - 1].marker !== markers.slice(0, stack.length)))
            stack.pop();
        while (stack.length < markers.length) {
            const marker = markers.slice(0, stack.length + 1);
            const list = h(marker.endsWith("#") ? "ol" : "ul");
            const parent = stack[stack.length - 1];
            if (parent) {
                const last = parent.el.lastElementChild ?? parent.el.appendChild(h("li"));
                last.append(list);
            }
            else if (!root.el) {
                root.el = list;
            }
            else {
                root.el.append(list);
            }
            stack.push({ marker, el: list });
        }
        stack[stack.length - 1].el.append(h("li", {}, ...wikiInline(m[2])));
    }
    return root.el ?? h("ul");
}
function wikiTable(rows) {
    const table = h("table", { class: "wiki-table" });
    for (const row of rows) {
        const tr = h("tr");
        const cells = row.replace(/\|+\s*$/, "").split(/(\|\|?)/);
        // split keeps the separators: ["", "||", "a", "||", "b"]
        for (let k = 1; k < cells.length; k += 2) {
            const header = cells[k] === "||";
            const content = (cells[k + 1] ?? "").trim();
            tr.append(h(header ? "th" : "td", {}, ...wikiInline(content)));
        }
        table.append(tr);
    }
    return table;
}
const WIKI_INLINE = /\{\{(.+?)\}\}|\[([^\]|]+)\|([^\]]+)\]|\[(~[^\]]+|https?:\/\/[^\]\s]+|mailto:[^\]\s]+)\]|!([^!\s][^!]*?)!|\{color:([#a-zA-Z0-9]+)\}([\s\S]*?)\{color\}|(https?:\/\/[^\s<>"\]|]+)|\\\\|(?<![\w*])\*(?!\s)([^*]+?)(?<!\s)\*(?![\w*])|(?<![\w_])_(?!\s)([^_]+?)(?<!\s)_(?![\w_])|(?<![\w-])-(?![\s-])([^-]+?)(?<![\s-])-(?![\w-])|(?<![\w+])\+(?!\s)([^+]+?)(?<!\s)\+(?![\w+])|\?\?(.+?)\?\?|\^([^^\s]+)\^|(?<!\w)~([^~\s]+)~/g;
function safeHref(url) {
    return /^(https?:\/\/|mailto:)/i.test(url.trim()) ? url.trim() : null;
}
function wikiLink(label, url) {
    const href = safeHref(url);
    const children = typeof label === "string" ? [label] : label;
    return href ? h("a", { href, target: "_blank", rel: "noreferrer" }, ...children) : h("span", {}, ...children);
}
function wikiInline(text) {
    const out = [];
    let last = 0;
    WIKI_INLINE.lastIndex = 0;
    const source = text.replace(/\\([*_\-+^~{}[\]|!?])/g, "\u0000$1");
    const plain = (s) => document.createTextNode(s.replace(/\u0000/g, ""));
    const matches = [...source.matchAll(WIKI_INLINE)];
    for (const m of matches) {
        const at = m.index ?? 0;
        if (at < last)
            continue;
        if (at > last)
            out.push(plain(source.slice(last, at)));
        last = at + m[0].length;
        const [, mono, label, url, bare, image, color, colored, auto, bold, italic, strike, under, cite, sup, sub] = m;
        if (mono !== undefined)
            out.push(h("code", { textContent: mono.replace(/\u0000/g, "") }));
        else if (label !== undefined) {
            const target = url.trim();
            out.push(target.startsWith("~") ? h("span", { class: "mention", textContent: "@" + target.slice(1) }) : wikiLink(wikiInline(label), target));
        }
        else if (bare !== undefined)
            out.push(bare.startsWith("~") ? h("span", { class: "mention", textContent: "@" + bare.slice(1) }) : wikiLink(bare, bare));
        else if (image !== undefined) {
            const name = image.split("|")[0].trim();
            out.push(safeHref(name) ? wikiLink(`[görsel: ${name}]`, name) : h("span", { class: "muted", textContent: `[ek: ${name}]` }));
        }
        else if (color !== undefined) {
            const span = h("span", {}, ...wikiInline(colored));
            span.style.color = color;
            out.push(span);
        }
        else if (auto !== undefined)
            out.push(wikiLink(auto, auto));
        else if (m[0] === "\\\\")
            out.push(h("br"));
        else if (bold !== undefined)
            out.push(h("strong", {}, ...wikiInline(bold)));
        else if (italic !== undefined)
            out.push(h("em", {}, ...wikiInline(italic)));
        else if (strike !== undefined)
            out.push(h("s", {}, ...wikiInline(strike)));
        else if (under !== undefined)
            out.push(h("u", {}, ...wikiInline(under)));
        else if (cite !== undefined)
            out.push(h("cite", {}, ...wikiInline(cite)));
        else if (sup !== undefined)
            out.push(h("sup", { textContent: sup }));
        else if (sub !== undefined)
            out.push(h("sub", { textContent: sub }));
    }
    if (last < source.length)
        out.push(plain(source.slice(last)));
    return out;
}
const DOCTOR_STATUS = {
    ready: "Hazır",
    present: "Bulundu",
    missing: "Bulunamadı",
    invalid: "Geçersiz",
    changed: "Ayar değişti; yeniden başlatın",
    unavailable: "Doğrulanamadı",
    timeout: "Zaman aşımı",
    not_checked: "Kontrol edilmedi",
    not_configured: "Yapılandırılmamış",
    missing_username: "Kullanıcı adı eksik",
    missing_token: "Token eksik",
    invalid_url: "Adres geçersiz",
    invalid_selection: "Varsayılan seçim geçersiz",
    invalid_oauth: "OAuth ayarı eksik veya geçersiz",
    reachable: "Erişilebildi",
    reachable_empty: "Bağlantı doğrulandı, atanmış iş yok",
    access_denied: "Erişim reddedildi",
};
const DOCTOR_SERVICES = {
    jira: "Jira", confluence: "Confluence", bitbucket: "Bitbucket", sonarqube: "SonarQube",
    fortify: "Fortify", jenkins: "Jenkins", openshift: "OpenShift", graylog: "Graylog",
};
const UPDATE_STATE = {
    unknown: ["Henüz kontrol edilmedi", ""],
    up_to_date: ["Güncel", "done"],
    available: ["Yeni sürüm hazır", "indeterminate"],
    deferred: ["Ertelendi", "indeterminate"],
    installed_restart_needed: ["Kuruldu, yeniden açın", "done"],
    partial: ["Kısmen güncellendi", "failed"],
    failed: ["Başarısız", "failed"],
};
const TOOL_NAMES = { ted: "Hangar", radar: "Radar", pist: "Pist" };
const TOOL_RESULTS = {
    current: "Güncel", available: "Yeni sürüm var", installed: "Kuruldu",
    restart_needed: "Kuruldu, yeniden açın",
};
function updatesPanel() {
    const body = h("div", { ariaLive: "polite" });
    const check = h("button", { type: "button", textContent: "Güncellemeleri kontrol et" });
    const install = h("button", { type: "button", class: "primary", textContent: "İndir ve kur", hidden: true });
    const prepare = h("button", { type: "button", textContent: "Paketi önceden indir", hidden: true });
    // Only offered when a well-formed older package sits in the download cache.
    const reprepare = h("button", { type: "button", textContent: "Eski paketi doğrula, değiştir ve yeniden indir", hidden: true });
    const staleNote = h("div", { class: "small", hidden: true });
    const apply = h("button", { type: "button", class: "primary", textContent: "Güvenli güncelle ve yeniden aç", hidden: true });
    const resolve = h("button", { type: "button", textContent: "Kurulu sürümü doğrula ve kaydı kapat", hidden: true });
    const folder = h("button", { type: "button", class: "ghost", textContent: "İndirme klasörünü aç" });
    // The folder's path stays on screen, selectable, whether or not Explorer opened.
    const folderNote = h("div", { class: "small", hidden: true });
    const flags = h("div", { class: "small" });
    let armed;
    // The release the person was shown; installing names exactly this tag.
    let shownRelease = null;
    let shownStale = null;
    const disarm = () => {
        window.clearTimeout(armed);
        armed = undefined;
        install.textContent = "İndir ve kur";
        apply.textContent = "Güvenli güncelle ve yeniden aç";
    };
    const draw = (status) => {
        disarm();
        const [label, tone] = UPDATE_STATE[status.state] ?? UPDATE_STATE.unknown;
        const host = status.terminal_host;
        const hostText = !host || host.state === "none"
            ? "Çalışan terminal hostu yok."
            : host.state === "unknown"
                ? "Terminal hostu durumu okunamadı; açık terminal olabilir. Güncelleme ertelenir."
                : host.state === "incompatible"
                    ? `Terminal hostu (${host.host_version ?? "?"}) bu sürümle uyumsuz; açık terminal olabilir.`
                    : !host.live_known
                        ? "Terminal hostu çalışıyor; açık terminal sayısı okunamadı."
                        : host.live_sessions === 0 && host.spawn_admission_fenced !== true
                            ? "Eski terminal hostu başlatma kilidini desteklemiyor; kendiliğinden kapanmasını bekleyin. Güncelleme ertelenir."
                            : host.survives_app_exit !== true && host.live_sessions > 0
                                ? `Terminal hostu çalışıyor (${host.live_sessions} açık terminal) ama Hangar'dan bağımsız kalacağı doğrulanmadı: terminaller Hangar ile birlikte kapanabilir. Açık terminal varken güncelleme ertelenir.`
                                : `Terminal hostu çalışıyor: ${host.live_sessions} açık terminal. Windows üzerinde terminal koruması henüz doğrulanmadı.`;
        const notes = status.notes_url && status.notes_url.startsWith("https://")
            ? h("a", { href: status.notes_url, target: "_blank", rel: "noopener noreferrer", textContent: "Sürüm notları" })
            : null;
        const digest = (s) => typeof s === "string" && /^[a-f0-9]{64}$/.test(s);
        shownRelease = status.state === "available" && status.latest && digest(status.manifest_sha256) && digest(status.source_id) && digest(status.target_digest)
            ? { tag: status.latest, manifest_sha256: status.manifest_sha256, source_id: status.source_id, target_digest: status.target_digest } : null;
        // Conservative first migration: an open native desktop cannot prove
        // that legacy terminals survive. The backend also enforces the lock.
        install.hidden = shownRelease === null || isDesktop;
        // The desktop cannot replace itself: a hidden helper installs after it exits,
        // through the same reviewed-release and guard path, and reopens Hangar.
        apply.hidden = shownRelease === null || !isDesktop || status.apply_pending === true;
        prepare.hidden = shownRelease === null;
        const stale = status.prepared_stale;
        // The replacement names the exact cached file that is shown here.
        shownStale = stale?.receipt ?? null;
        reprepare.hidden = shownRelease === null || !stale;
        const leftover = status.prepared_leftover;
        staleNote.hidden = !stale && !leftover;
        staleNote.textContent = [
            stale ? (stale.same_tag
                ? `Önbellekte ${stale.tag} için onaylanan sürümle eşleşmeyen bir paket var; üzerine yazılmadı. Normal kurulum paketi kendisi indirir. Düğme, eski paketi doğrular, kenara alır, yenisini indirir ve yalnız kimliği kanıtlanan eski dosyayı siler.`
                : `Önbellekte başka bir sürümün (${stale.tag}) paketi var; üzerine yazılmadı. Normal kurulum paketi kendisi indirir. Düğme, eski paketi doğrular, kenara alır, yenisini indirir ve yalnız kimliği kanıtlanan eski dosyayı siler.`) : "",
            leftover ? `Önceki paket dosyası silinmeden duruyor (silme bu platformda doğrulanmadı veya dosya doğrulanan haliyle eşleşmedi). Elle inceleyin: ${leftover}` : "",
        ].filter(Boolean).join(" ");
        const toggle = (key, text, on) => {
            const box = h("input", { type: "checkbox", checked: on === true });
            box.addEventListener("change", async () => {
                box.disabled = true;
                try {
                    const file = await api("/config");
                    const r = await api("/config/apply", { method: "POST", body: JSON.stringify({ text: file.text, changes: [{ path: ["update", key], value: box.checked }] }) });
                    await api("/config", { method: "PUT", body: JSON.stringify({ text: r.text, restart: true }) });
                }
                catch (error) {
                    box.checked = !box.checked;
                    showError(body, error);
                }
                finally {
                    box.disabled = false;
                }
            });
            return h("label", { class: "row" }, box, h("span", { textContent: " " + text }));
        };
        flags.replaceChildren(toggle("auto_prepare", "Yeni sürümü arka planda indir ve doğrula", status.auto_prepare), toggle("auto_install", "Hazırlanan sürümü Hangar boştayken kur ve yeniden aç (açık terminal, kaydedilmemiş metin, açık pencere, çalışan işlem veya belirsiz durumda ertelenir)", status.auto_install));
        resolve.hidden = status.apply_stuck !== true;
        // What the last attempt reported. A stuck record must not hide it: the
        // reason (and where the backup is) differs between these states.
        const lastAttempt = status.apply?.state === "rollback_failed" ? `Geri alma başarısız, Hangar yeniden açılmadı: ${status.apply.detail ?? ""}`
            : status.apply?.state === "partial" ? `Paket kurulumu yarım kaldı; kurtarma kaydı korundu ve Hangar yeniden açılmadı. Kaydı inceleyin: ${status.apply.detail ?? ""}`
                : status.apply?.state === "unverified" ? `Kurulum doğrulanamadı; yedek ve kayıt korundu. Hangar'ın yeniden açılıp açılmadığı ayrıntıda yazar. Kurulu sürümü doğrulayın: ${status.apply.detail ?? ""}`
                    : null;
        const applyText = status.apply_stuck ? "Önceki güncelleme yarım kalmış olabilir ve sonucu doğrulanamıyor; yeni güncelleme bekletiliyor, yedek korunuyor. Doğrulama yalnız diskteki dosyaları kayıtla karşılaştırır, dosya değiştirmez." + (lastAttempt ? " " + (status.apply_is_current === false ? "Önceki bir denemenin kaydı (bekleyen istekle eşleşmiyor): " : "") + lastAttempt : "")
            : status.apply_pending ? "Güncelleme başlatıldı; Hangar kapanıp yeniden açılacak."
                : status.apply?.state === "done" ? `Son güncelleme tamamlandı: ${status.apply.tag}.`
                    : status.apply?.state === "rolled_back" ? `Yeni sürüm çalışmadı, önceki sürüme geri dönüldü: ${status.apply.detail ?? ""}`
                        : lastAttempt ? lastAttempt
                            : status.apply?.state === "failed" ? `Son güncelleme yapılmadı, mevcut sürüm korundu (geri alma uygulandı): ${status.apply.detail ?? "bilinmeyen neden"}`
                                : null;
        if (status.prepared_cache)
            prepare.textContent = "İndirilen paketi doğrula";
        else
            prepare.textContent = "Paketi önceden indir";
        body.replaceChildren(...compact([
            h("div", { class: "srow" }, h("div", { class: "grow" }, h("strong", { textContent: "Kurulu Hangar" }), h("div", { class: "muted small", textContent: status.installed_version || "Bilinmiyor" }), h("div", { class: "muted small", textContent: "Çalışan Hangar: " + (status.running_version || "Bilinmiyor") })), pill(label, tone)),
            h("div", { class: "srow" }, h("div", { class: "grow" }, h("strong", { textContent: "Son yayın" }), h("div", { class: "muted small", textContent: status.latest ?? "Bilinmiyor" })), ...compact([notes])),
            status.manifest_sha256 ? h("p", { class: "muted small", textContent: "SHA256SUMS: " + status.manifest_sha256 }) : null,
            status.target_digest ? h("p", { class: "muted small", textContent: "Paket hedef özeti: " + status.target_digest }) : null,
            status.target_paths?.length ? h("ul", { class: "small" }, ...status.target_paths.map(([tool, path]) => h("li", { textContent: `${TOOL_NAMES[tool] ?? tool}: ${path}` }))) : null,
            status.checked_at ? h("p", { class: "muted small", textContent: "Son kontrol: " + new Date(status.checked_at).toLocaleString("tr-TR") }) : null,
            status.detail ? h("p", { class: "small", textContent: status.detail }) : null,
            applyText ? h("p", { class: "small", textContent: applyText }) : null,
            status.prepared_cache ? h("p", { class: "small", textContent: `Önceden indirilen paket kaydı: ${status.prepared_cache.tag} · ${status.prepared_cache.tools.join(", ")} · ${(status.prepared_cache.bytes / 1048576).toFixed(1)} MiB. Kurulumdan önce dosyalar yeniden doğrulanır.` }) : null,
            status.tools.length
                ? h("ul", { class: "small" }, ...status.tools.map((t) => h("li", {}, h("span", { textContent: `${TOOL_NAMES[t.tool] ?? t.tool}: ${TOOL_RESULTS[t.result] ?? t.result.replace(/^failed: /, "Başarısız: ")}` }), t.installed_version ? h("div", { class: "muted small", textContent: `Diskte: ${t.installed_version} · Çalışan sürüm: ${t.running_tag ?? "Bilinmiyor"}` }) : null)))
                : null,
            status.state === "installed_restart_needed"
                ? h("p", { class: "small", textContent: "Yeni sürüm kuruldu. Açık terminalleri kontrol edin; terminal koruması doğrulanmadan yeniden başlatmayın." })
                : null,
            h("p", { class: "muted small", textContent: hostText }),
            isDesktop ? h("p", { class: "small", textContent: "Güvenli güncelleme: açık terminal, çalışan işlem veya belirsiz terminal durumu varsa ertelenir; oturumlar kapatılmaz. Uygun olduğunda Hangar kapanır, paket doğrulanarak kurulur ve Hangar yeniden açılır. Hata olursa önceki sürüm geri yüklenir ve Hangar o sürümle açılır. CLI gerekmez." }) : null,
            flags,
            h("p", { class: "muted small", textContent: "Önceden indirme açık terminalleri etkilemez; kurulum veya yeniden başlatma yapmaz. Kurulum yalnızca yayımlanmış sürümü ve SHA256SUMS özetini doğruladıktan sonra yapılır; kendiliğinden kurulmaz ve yeniden başlatılmaz. Çevrimdışıysanız kontrol başarısız olur ve mevcut sürüm çalışmaya devam eder." }),
        ]));
    };
    const load = async (path, method, payload) => {
        check.disabled = true;
        install.disabled = true;
        prepare.disabled = true;
        reprepare.disabled = true;
        apply.disabled = true;
        try {
            draw(await api(path, method === "POST"
                ? { method, ...(payload === undefined ? {} : { body: JSON.stringify(payload) }) }
                : undefined));
        }
        catch (error) {
            if (path === "/update/apply")
                manualUpdateExit = undefined;
            disarm();
            shownRelease = null;
            install.hidden = true;
            prepare.hidden = true;
            reprepare.hidden = true;
            apply.hidden = true;
            showError(body, error);
        }
        finally {
            check.disabled = false;
            install.disabled = false;
            prepare.disabled = false;
            reprepare.disabled = false;
            apply.disabled = false;
        }
    };
    check.addEventListener("click", () => {
        disarm();
        body.replaceChildren(h("p", { class: "muted", textContent: "Yayınlar kontrol ediliyor…" }));
        void load("/update/check", "POST");
    });
    prepare.addEventListener("click", () => {
        disarm();
        if (!shownRelease)
            return;
        const selected = shownRelease;
        body.replaceChildren(h("p", { class: "muted", textContent: "Paket indiriliyor; kurulum yapılmıyor…" }));
        void load("/update/prepare", "POST", selected);
    });
    reprepare.addEventListener("click", () => {
        disarm();
        if (!shownRelease || !shownStale)
            return;
        const selected = { release: shownRelease, stale_receipt: shownStale };
        body.replaceChildren(h("p", { class: "muted", textContent: "Eski paket doğrulanıyor, sonra yenisi indiriliyor; kurulum yapılmıyor…" }));
        void load("/update/reprepare", "POST", selected);
    });
    // Installing replaces ted.exe: a second click within a few seconds confirms.
    install.addEventListener("click", () => {
        if (armed === undefined) {
            install.textContent = "Emin misiniz? Tekrar tıklayın";
            armed = window.setTimeout(disarm, 6000);
            return;
        }
        disarm();
        if (!shownRelease)
            return;
        const confirmed = shownRelease;
        body.replaceChildren(h("p", { class: "muted", textContent: "İndiriliyor, özet ve sürüm doğrulanıyor…" }));
        void load("/update/install", "POST", confirmed);
    });
    apply.addEventListener("click", () => {
        if (armed === undefined) {
            apply.textContent = "Emin misiniz? Tekrar tıklayın";
            armed = window.setTimeout(disarm, 6000);
            return;
        }
        disarm();
        if (!shownRelease)
            return;
        const confirmed = shownRelease;
        // Unsaved editor text lives only in this window and would be lost on close.
        const unsaved = projectExplorer.unsavedFiles();
        if (unsaved.length) {
            body.replaceChildren(h("p", { class: "warn", textContent: "Kaydedilmemiş dosyalar var: " + unsaved.join(", ") + ". Kaydedin veya kapatın, sonra tekrar deneyin." }));
            return;
        }
        if (!configAllowsManualUpdate()) {
            body.replaceChildren(h("p", { class: "warn", textContent: "Ayarlar taslağı veya açık düzenleme var. Kaydedin ve Ayarları diskten yeniden yükleyin, sonra güncellemeyi tekrar deneyin." }));
            return;
        }
        manualUpdateExit = { view, until: performance.now() + 20000 };
        body.replaceChildren(h("p", { class: "muted", textContent: "Güncelleme isteniyor; Hangar kapanıp yeniden açılacak…" }));
        void load("/update/apply", "POST", confirmed);
    });
    resolve.addEventListener("click", () => { disarm(); void load("/update/resolve", "POST"); });
    folder.addEventListener("click", () => {
        void api("/update/open-folder", { method: "POST" })
            .then((r) => { folderNote.hidden = false; folderNote.className = "small"; folderNote.textContent = `İndirme klasörü: ${r.path ?? ""}`; })
            .catch((error) => {
            folderNote.hidden = false;
            folderNote.className = "small error";
            folderNote.textContent = friendlyError(error instanceof Error ? error.message : String(error));
        });
    });
    const section = h("section", { class: "card" }, h("h2", { textContent: "Güncellemeler" }), h("div", { class: "bar" }, check, prepare, reprepare, install, apply, resolve, folder), staleNote, folderNote, body);
    void load("/update", "GET");
    return section;
}
function doctorPanel() {
    const local = h("div", { ariaLive: "polite" });
    const remote = h("div", { ariaLive: "polite" });
    const jiraCheck = h("div", { ariaLive: "polite" }, h("p", { class: "muted small", textContent: "Jira bağlantısı: Henüz denenmedi." }));
    const checkJira = h("button", { type: "button", class: "primary", textContent: "Yalnız Jira bağlantısını dene" });
    const checkLocal = h("button", { type: "button", textContent: "Yerel kontrolü yenile" });
    const checkRemote = h("button", { type: "button", class: "ghost", textContent: "Jira / Jenkins bağlantısını dene" });
    const ready = (state) => ["ready", "present", "reachable", "reachable_empty"].includes(state);
    const attention = (state) => !ready(state) && state !== "not_configured";
    const row = (label, state, detail) => h("div", { class: "srow" }, h("div", { class: "grow" }, h("strong", { textContent: label }), detail ? h("div", { class: "muted small", textContent: detail }) : null), pill(DOCTOR_STATUS[state] ?? "Bilinmiyor", ready(state) ? "done" : attention(state) ? "failed" : ""));
    const serviceRow = (service) => {
        const name = DOCTOR_SERVICES[service.name] ?? service.name;
        const target = service.instance
            ? `${name} · ${service.instance}`
            : service.status === "invalid_selection" ? `${name} · Varsayılan seçim` : name;
        return row(target, service.status, service.status === "missing_token" || service.status === "invalid_oauth" ? "Radar’da bu bağlantının kimlik bilgisini kontrol edin." : undefined);
    };
    const refresh = async () => {
        checkLocal.disabled = true;
        local.replaceChildren(h("p", { class: "muted", textContent: "Yerel kurulum kontrol ediliyor…" }));
        try {
            const data = await api("/doctor");
            const jira = data.radar_services.find(service => service.name === "jira");
            const otherServices = data.radar_services.filter(service => service.name !== "jira");
            const primaryTools = data.tools.filter(tool => tool.name === "ted" || tool.name === "radar");
            const otherTools = data.tools.filter(tool => !primaryTools.includes(tool));
            local.replaceChildren(h("div", { class: "card" }, h("h3", { textContent: "İlk iş için yerel kurulum" }), ...primaryTools.map(tool => row(tool.name.toUpperCase(), tool.status, tool.version ?? undefined)), row("Hangar ayarları", data.ted_config), row("Radar ayarları", data.radar_config), jira ? serviceRow(jira) : row("Jira ayarı", "not_checked"), h("details", {}, h("summary", { textContent: "Pist, iş akışı ve diğer servislerin yerel durumu" }), ...otherTools.map(tool => row(tool.name.toUpperCase(), tool.status, tool.version ?? undefined)), row("İş akışı dizini", data.workflows), row("Pist ayar dosyası", data.pist_config), ...otherServices.filter(service => attention(service.status)).map(serviceRow), ...otherServices.filter(service => !attention(service.status)).map(serviceRow))));
        }
        catch (error) {
            showError(local, error);
        }
        finally {
            checkLocal.disabled = false;
        }
    };
    checkLocal.addEventListener("click", () => void refresh());
    checkJira.addEventListener("click", async () => {
        checkJira.disabled = checkRemote.disabled = true;
        jiraCheck.replaceChildren(h("p", { class: "muted", textContent: "Salt okunur Jira kontrolü…" }));
        try {
            const result = await api("/doctor/jira", { method: "POST" });
            jiraCheck.replaceChildren(serviceRow(result));
        }
        catch {
            jiraCheck.replaceChildren(row("Jira", "unavailable"));
        }
        finally {
            checkJira.disabled = checkRemote.disabled = false;
        }
    });
    checkRemote.addEventListener("click", async () => {
        checkRemote.disabled = checkJira.disabled = true;
        remote.replaceChildren(h("p", { class: "muted", textContent: "Salt okunur bağlantı kontrolü yapılıyor…" }));
        try {
            const rows = await api("/doctor/connections", { method: "POST" });
            const jira = rows.find(service => service.name === "jira");
            if (jira)
                jiraCheck.replaceChildren(serviceRow(jira));
            remote.replaceChildren(h("div", { class: "card" }, h("h3", { textContent: "Canlı bağlantı kontrolü" }), ...rows.map(serviceRow)));
        }
        catch (error) {
            showError(remote, error);
        }
        finally {
            checkRemote.disabled = checkJira.disabled = false;
        }
    });
    const section = h("section", { class: "card" }, h("h2", { textContent: "Kurulum teşhisi" }), h("p", { class: "muted small", textContent: "İlk Jira işini açmak için yalnız Hangar, Radar ve Jira ayarı gerekir. Yerel kontrol bağlantı veya token geçerliliğini kanıtlamaz." }), h("div", { class: "bar" }, checkLocal, checkJira), jiraCheck, h("details", {}, h("summary", { textContent: "Diğer kurulum kontrolleri" }), h("p", { class: "muted small", textContent: "Birlikte canlı kontrol, Jira ve yapılandırılmış ilk Jenkins işini okur." }), checkRemote, remote), local);
    void refresh();
    return section;
}
function claudeMcpPanel() {
    const box = h("section", { class: "card claude-mcp-setup", ariaLabel: "Claude CLI MCP kurulumu" });
    const rows = h("div", { class: "claude-mcp-rows" }), status = h("p", { class: "muted small", role: "status" });
    const check = h("button", { type: "button", textContent: "MCP kayıtlarını denetle" });
    const apply = h("button", { type: "button", class: "primary", textContent: "Eksik MCP’leri yapılandır", disabled: true });
    let current = null;
    const labels = { missing: "Eksik", configured: "Yapılandırılmış", conflict: "Mevcut kayıt korunuyor", unavailable: "Hazır değil" };
    function draw(preview) {
        current = preview;
        apply.disabled = !preview.can_apply;
        rows.replaceChildren(...compact([
            h("p", { class: "muted small session-path", textContent: "Claude CLI: " + (preview.claude || "CLI programı bulunamadı") }),
            preview.blocker ? h("p", { class: "error", textContent: preview.blocker }) : null,
            ...preview.rows.map(row => h("article", { class: "claude-mcp-row" }, h("div", { class: "session-head" }, h("strong", { textContent: row.name.toUpperCase() }), pill(labels[row.status], row.status === "configured" ? "done" : row.status === "conflict" ? "indeterminate" : "")), h("p", { class: "small", textContent: row.detail }), row.config_hint ? h("p", { class: "muted small session-path", textContent: "Araç ayar yolu: " + row.config_hint }) : null, row.spec ? h("details", {}, h("summary", { textContent: "Önerilen sabit komut ve argümanlar" }), h("pre", { class: "claude-mcp-spec", textContent: JSON.stringify(row.spec, null, 2) })) : null)),
        ]));
    }
    check.addEventListener("click", async () => {
        current = null;
        apply.disabled = true;
        check.disabled = true;
        status.textContent = "Yalnız Hangar/Radar/Pist kayıtları okunuyor…";
        try {
            draw(await api("/config/claude-mcp"));
            status.textContent = "Yerel yapılandırma okundu. Sunucular başlatılmadı; bağlantı denetlenmedi.";
        }
        catch (e) {
            showError(status, e);
        }
        finally {
            check.disabled = false;
        }
    });
    apply.addEventListener("click", async () => {
        const plan = current;
        if (!plan?.can_apply)
            return;
        const names = plan.rows.filter(r => r.status === "missing").map(r => r.name.toUpperCase()).join(", ");
        if (!confirm(names + " eksik MCP kayıtları yalnız Claude CLI kullanıcı kapsamına eklensin mi? Farklı veya proje kayıtları değiştirilmez."))
            return;
        apply.disabled = check.disabled = true;
        status.textContent = "Claude CLI kullanıcı kayıtları ekleniyor…";
        try {
            const result = await api("/config/claude-mcp", { method: "POST", body: JSON.stringify({ preview_id: plan.preview_id, confirmed: true }) });
            draw(result.preview);
            status.textContent = (result.added.length ? "Eklenen: " + result.added.join(", ") + ". " : "Yeni kayıt eklenmedi. ") + (result.issues.length ? result.issues.join(" ") : "Yapılandırma doğrulandı.") + " Yeni Claude oturumu aç veya mevcut oturumu normal şekilde yeniden aç. Bağlantı/model kontrolü yapılmadı.";
        }
        catch (e) {
            current = null;
            apply.disabled = true;
            showError(status, e);
        }
        finally {
            check.disabled = false;
        }
    });
    box.append(h("h2", { textContent: "Claude CLI · MCP kurulumu" }), h("p", { textContent: "Hangar, Radar ve Pist’in yerel STDIO araçlarını Claude CLI’ye ekle. Yalnız kullanıcı kapsamına, eksik sabit kayıtlar eklenir; diğer sunucular ve kurum/proje ayarları korunur." }), h("p", { class: "muted small", textContent: "Çalışan Hangar’ın kaydedilmiş ayar yolu ve çalışma dizini kullanılır. Token/parola kopyalanmaz; sunucular başlatılmaz. Kullanıcı kapsamındaki araçlar yeni Claude oturumlarında görünür." }), h("div", { class: "bar" }, check, apply), rows, status);
    return box;
}
async function renderConfig() {
    if (activeScreen !== 'config')
        return;
    const target = view;
    configExitReady = undefined;
    manualUpdateExit = undefined;
    const configBaseline = configEditRevision;
    const appearance = shellAppearancePanel();
    target.replaceChildren(appearance, h("p", { class: "muted", textContent: "Yükleniyor…" }));
    let file;
    try {
        file = await api("/config");
        if (!target.isConnected)
            return;
    }
    catch (error) {
        showError(target, error);
        target.prepend(appearance);
        return;
    }
    let saved = "";
    const editor = h("textarea", { spellcheck: false });
    editor.value = file.text;
    // A textarea normalizes CRLF to LF; compare against what it actually holds, or a hand-written Windows file looks edited on open.
    saved = editor.value;
    const crlf = file.text.includes("\r\n");
    editor.rows = 32;
    editor.style.fontFamily = "ui-monospace, monospace";
    editor.style.whiteSpace = "pre";
    const msg = h("p", { class: "muted small", role: "status" });
    const jump = h("select", {});
    const fillSections = (sections) => {
        jump.replaceChildren(h("option", { value: "", textContent: "Bölüme git…" }), ...sections.map((s) => h("option", { value: s, textContent: s })));
    };
    fillSections(file.sections);
    const jumpTo = (name) => {
        if (!name)
            return;
        const match = new RegExp(`^\\[\\[?${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}[\\].]`, "m").exec(editor.value);
        if (match) {
            editor.focus();
            editor.setSelectionRange(match.index, match.index);
            const line = editor.value.slice(0, match.index).split("\n").length - 1;
            editor.scrollTop = Math.max(0, line * 19 - 40);
        }
        else {
            editor.focus();
            editor.setSelectionRange(editor.value.length, editor.value.length);
            editor.scrollTop = editor.scrollHeight;
            say(`[${name}] bölümü dosyada yok. Kılavuzdaki örneği mevcut ayarlara ekleyebilirsiniz; otomatik eklenmedi.`);
        }
        jump.value = "";
    };
    jump.addEventListener("change", () => jumpTo(jump.value));
    const say = (text, cls = "muted small") => {
        msg.className = cls;
        msg.textContent = text;
    };
    const check = h("button", { type: "button", textContent: "Doğrula" });
    const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
    const saveRestart = h("button", { type: "button", textContent: "Kaydet ve yeniden başlat" });
    const reload = h("button", { type: "button", class: "ghost", textContent: "Diskten yeniden yükle" });
    const support = h("button", { type: "button", class: "ghost", textContent: "Destek paketi oluştur" });
    support.addEventListener("click", async () => {
        support.disabled = true;
        try {
            const r = await api("/support/bundle", { method: "POST" });
            say(`Destek paketi hazır: ${r.path} (radar, ted, pist hata logları + sürümler + gizli bilgisi maskelenmiş ayarlar; hiçbir yere gönderilmedi).`, "ok small");
        }
        catch (error) {
            fail(error);
        }
        support.disabled = false;
    });
    const buttons = [check, save, saveRestart, reload];
    const busy = (on) => buttons.forEach((b) => (b.disabled = on));
    const fail = (error) => say(error instanceof Error ? error.message : String(error), "error");
    const body = (restart) => JSON.stringify({ text: editor.value, restart });
    const formBox = h("div", { class: "cfgform" });
    const formFind = h("input", { type: "search", class: "grow", placeholder: "Ayarlarda ara (bölüm, anahtar, açıklama)", ariaLabel: "Ayarlarda ara" });
    const guideSearch = h("input", { type: "search", class: "grow", placeholder: "Kılavuzda ara (örn. jenkins_tag, 429, user_slug)", ariaLabel: "Config kılavuzunda ara" });
    const guideBox = h("div", { class: "cfg-guide" });
    const guideCount = h("span", { class: "muted small", ariaLive: "polite" });
    const guideBar = h("div", { class: "bar" }, guideSearch, guideCount);
    const guideIntro = h("section", { class: "card cfg-intro" }, h("h2", { textContent: "Config kullanım kılavuzu" }), h("p", { textContent: "Her ayarın amacı, geçerli değerleri ve örnekleri. Bu sayfa çevrimdışı çalışır; mevcut config’i değiştirmez." }), h("p", { class: "small muted", textContent: "Örnekler tam config değil, TOML parçalarıdır. Mevcut bölümle birleştirin; aynı başlığı ikinci defa yazmayın. Gerçek alan ID, repo, URL ve ortam isimlerinizi kullanın. Bağlı alanları ve tablo/dizi yapılarını Dosya görünümünde birlikte düzenleyin, Doğrula ve sonra Kaydet ve yeniden başlat ile uygulayın." }));
    const guide = h("div", {}, guideIntro, guideBar, guideBox);
    const addPanel = h("section", { class: "card cfg-add-panel", hidden: true, ariaLabel: "Yeni ayar ekle" });
    const addToggle = h("button", { type: "button", class: "primary", textContent: "+ Ayar ekle", ariaExpanded: "false", disabled: true });
    const formBar = h("div", { class: "bar" }, formFind, addToggle, h("button", { type: "button", class: "ghost", textContent: "Config kullanım kılavuzu", onclick: () => setMode("guide") }));
    const formIntro = h("p", { class: "muted small", textContent: "Form yalnız tanımlı ayarları gösterir. + Ayar ekle ile henüz tanımlanmamış alanları veya yeni kural/ortam kayıtlarını seç. Ekleme yalnız taslağı değiştirir; Kaydet ile diske yazılır. Kılavuz her alanı açıklar." });
    const openGuideSection = (section) => {
        guideSearch.value = section;
        setMode("guide");
        guideIntro.scrollIntoView({ block: "start" });
    };
    const drawGuide = () => {
        const q = cfgSearchText(guideSearch.value.trim());
        const sections = CONFIG_GUIDE.filter((s) => !q || cfgSearchText([s.id, s.title, s.description, s.note ?? "", s.example ?? "", ...Object.entries(s.fields).flat()].join(" ")).includes(q));
        guideCount.textContent = `${sections.length} / ${CONFIG_GUIDE.length} bölüm`;
        guideBox.replaceChildren(...sections.map((s) => {
            const entries = Object.entries(s.fields);
            const parentMatch = !q || cfgSearchText(`${s.id} ${s.title} ${s.description} ${s.note ?? ""}`).includes(q);
            const matches = parentMatch ? entries : entries.filter(([key, desc]) => cfgSearchText(`${s.id}.${key} ${desc}`).includes(q));
            const fields = matches.length ? matches : entries;
            const copy = h("button", { type: "button", textContent: "Örneği kopyala" });
            const copied = h("span", { class: "muted small", ariaLive: "polite" });
            copy.addEventListener("click", async () => {
                try {
                    await navigator.clipboard.writeText(s.example ?? "");
                    copied.textContent = "Örnek kopyalandı; config değişmedi.";
                }
                catch {
                    copied.textContent = "Kopyalama izni yok; örnek metnini seçerek kopyalayın.";
                }
            });
            const editSection = h("button", { type: "button", class: "ghost", textContent: "Dosyada aç" });
            editSection.addEventListener("click", () => {
                setMode("file");
                if (s.id === "genel") {
                    editor.focus();
                    editor.setSelectionRange(0, 0);
                    editor.scrollTop = 0;
                }
                else
                    jumpTo(s.id);
                editor.scrollIntoView({ block: "nearest" });
            });
            return h("details", { class: "cfg-guide-section", open: Boolean(q) || s.id === "deploy" }, h("summary", {}, h("strong", { textContent: s.title }), h("code", { textContent: s.id === "genel" ? "version" : `[${s.id}]` }), h("span", { class: "muted small", textContent: `${fields.length} ayar` })), h("div", { class: "cfg-guide-content" }, h("p", { textContent: s.description }), s.note ? h("p", { class: "cfg-guide-note", textContent: s.note }) : null, h("dl", { class: "cfg-guide-fields" }, ...fields.flatMap(([key, desc]) => [
                h("dt", { textContent: s.id === "genel" ? key : `${s.id}.${key}` }), h("dd", { textContent: desc }),
            ])), s.example ? h("div", { class: "cfg-example" }, h("div", { class: "bar" }, h("strong", { textContent: "Örnek TOML · değişiklik yapmaz" }), h("span", { class: "grow" }), copy, editSection, copied), h("pre", { textContent: s.example })) : null));
        }), ...(sections.length ? [] : [h("p", { class: "muted", textContent: "Kılavuzda eşleşen ayar yok." })]));
    };
    guideSearch.addEventListener("input", drawGuide);
    let formFields = [];
    // Blur/change and immediate Save must be serialized; previously a save could
    // submit the old text while the asynchronous form edit was still in flight.
    let editQueue = Promise.resolve();
    let editFailed = false;
    let saving = false;
    const applyChanges = (changes) => {
        if (saving)
            return Promise.resolve(false);
        configEditRevision++;
        let ok = false;
        editQueue = editQueue.then(async () => {
            try {
                const r = await api("/config/apply", { method: "POST", body: JSON.stringify({ text: editor.value, changes }) });
                editor.value = r.text;
                editFailed = false;
                ok = true;
                say("Kaydedilmemiş değişiklik var.");
            }
            catch (error) {
                editFailed = true;
                fail(error);
            }
        });
        return editQueue.then(() => ok);
    };
    const edit = async (field, value) => {
        if (await applyChanges([{ path: field.path, value }])) {
            field.value = field.kind === "toml" ? value.$toml : value;
            field.default = false;
        }
        else
            drawForm();
    };
    // Every documented field can be discovered, even when absent from the
    // example template. Complex values remain typed TOML and are validated by Rust.
    const arrays = {
        "pr_gate.rules": 'id = ""\ntarget_pattern = ""\ndecision = "review"',
        "deploy.environments": 'name = ""\nlabel = ""\njql = ""\nauto = false',
        "trace.environments": 'name = ""\ngraylog_environment = ""\nstreams = []',
        "analyzer.queries": 'id = ""\nlabel = ""\nquery = ""\nkind = "exception"',
        "compare.environments": 'id = ""\nlabel = ""\nkind = "code"\napplication = ""',
        "compare.comparisons": 'left = ""\nright = ""',
        "compare.services": 'id = ""\nlabel = ""\nvars = {}',
        "agent.ai.models": 'name = ""\ntoken_env = ""',
    };
    const addSearch = h("input", { type: "search", placeholder: "Eksik ayar, bölüm veya kural ara", ariaLabel: "Eksik ayar ara" });
    const choices = h("div", { class: "cfg-add-options" });
    const addEditor = h("div", { class: "cfg-add-editor" });
    const samePath = (a, b) => a.length === b.length && a.every((p, i) => p === b[i]);
    const prefix = (a, b) => a.length <= b.length && a.every((p, i) => p === b[i]);
    const normalized = (p) => p.filter(x => !/^\d+$/.test(x)).join(".");
    const buildChoices = () => {
        const actual = formFields.filter(f => !f.default), out = [];
        const add = (path, description) => {
            if (actual.some(f => prefix(f.path, path) || prefix(path, f.path)) || out.some(c => samePath(c.path, path)))
                return;
            if (deploySourceKeys.includes(path[path.length - 1]) && path[0] === "deploy")
                return;
            const field = formFields.find(f => samePath(f.path, path)) ?? formFields.find(f => normalized(f.path) === normalized(path));
            out.push({ path, label: path.join("."), description, field });
        };
        for (const f of formFields.filter(f => f.default))
            add(f.path, configGuideField(f.path) ?? f.comment);
        for (const [name, entry] of Object.entries(arrays)) {
            const path = name.split(".");
            out.push({ path: [...path, "+"], label: name + " · Yeni kayıt", description: "Yeni tablo dizisi kaydı. Mevcut kayıtlar korunur.", entry });
        }
        for (const group of CONFIG_GUIDE)
            for (const [key, description] of Object.entries(group.fields)) {
                const path = group.id === "genel" ? [key] : [group.id, ...key.split(".")];
                const arr = Object.keys(arrays).map(a => a.split(".")).find(a => prefix(a, path));
                if (arr) {
                    if (path.length === arr.length)
                        continue;
                    const indices = [...new Set(actual.filter(f => prefix(arr, f.path) && /^\d+$/.test(f.path[arr.length] ?? "")).map(f => f.path[arr.length]))];
                    for (const i of indices)
                        add([...arr, i, ...path.slice(arr.length)], description);
                }
                else
                    add(path, description);
            }
        return out.sort((a, b) => a.label.localeCompare(b.label));
    };
    const addPrRule = (choice) => {
        const field = (name, type = "text") => h("input", { type, ariaLabel: name, placeholder: name });
        const id = field("Kural ID"), target = field("Hedef branch regex"), source = field("Kaynak branch regex (isteğe bağlı)");
        const decision = h("select", { ariaLabel: "Kural kararı" }, h("option", { value: "review", textContent: "review · manuel" }), h("option", { value: "auto_approve", textContent: "auto_approve" }));
        const files = field("En fazla dosya", "number"), lines = field("En fazla değişen satır", "number");
        files.min = lines.min = "0";
        const author = field("Yorum sahibi regex (isteğe bağlı)"), comment = field("Yorum metni regex (isteğe bağlı)");
        const limits = h("div", { class: "bar", hidden: true }, files, lines);
        decision.addEventListener("change", () => { limits.hidden = decision.value !== "auto_approve"; });
        const add = h("button", { type: "button", class: "primary", textContent: "Taslağa ekle" });
        add.addEventListener("click", async () => {
            if (!id.value.trim() || !target.value.trim()) {
                say("Kural ID ve hedef regex gerekli.", "error");
                return;
            }
            if (Boolean(author.value.trim()) !== Boolean(comment.value.trim())) {
                say("Yorum koşulu için hem yazar hem metin regex'i gerekli.", "error");
                return;
            }
            const raw = ["id = " + JSON.stringify(id.value.trim()), "target_pattern = " + JSON.stringify(target.value), "decision = " + JSON.stringify(decision.value)];
            if (source.value.trim())
                raw.push("source_pattern = " + JSON.stringify(source.value));
            if (author.value.trim())
                raw.push("comment = { author_pattern = " + JSON.stringify(author.value) + ", text_pattern = " + JSON.stringify(comment.value) + " }");
            if (decision.value === "auto_approve") {
                const parts = [[files, "max_files"], [lines, "max_changed_lines"]];
                const given = parts.filter(([i]) => i.value !== "");
                if (given.some(([i]) => !Number.isSafeInteger(Number(i.value)) || Number(i.value) < 0)) {
                    say("Limitler negatif olmayan tam sayı olmalı.", "error");
                    return;
                }
                if (given.length)
                    raw.push("limits = { " + given.map(([i, k]) => k + " = " + Number(i.value)).join(", ") + " }");
            }
            add.disabled = true;
            if (await applyChanges([{ path: choice.path, value: { $table: raw.join("\n") } }])) {
                addEditor.replaceChildren();
                await loadForm();
                say("Kural taslağa eklendi; otomatik onay anahtarı değiştirilmedi.", "ok small");
            }
            else
                add.disabled = false;
        });
        addEditor.replaceChildren(h("strong", { textContent: "Yeni PR kuralı" }), h("p", { class: "small muted", textContent: "İlk eşleşen kural kazanır; yeni kural listenin sonuna eklenir. Varsayılan manuel review." }), h("div", { class: "bar" }, id, target, source, decision), limits, h("details", {}, h("summary", { textContent: "Yorum koşulu (isteğe bağlı)" }), h("div", { class: "bar" }, author, comment)), h("div", { class: "bar" }, add));
        id.focus();
    };
    const showAddChoice = (choice) => {
        if (choice.path.join(".") === "pr_gate.rules.+") {
            addPrRule(choice);
            return;
        }
        const kind = choice.entry !== undefined ? "entry" : choice.field?.kind ?? "toml";
        let input;
        if (kind === "entry" || kind === "toml" || kind === "list") {
            input = h("textarea", { rows: kind === "entry" ? 6 : 3, ariaLabel: "Yeni ayar değeri", spellcheck: false, value: choice.entry ?? "" });
            input.placeholder = kind === "toml" ? 'TOML değeri: örn. "metin", true, 123, [] veya {}' : kind === "list" ? "Her satıra bir değer" : "";
        }
        else if (kind === "bool") {
            input = h("select", { ariaLabel: "Yeni ayar değeri" }, h("option", { value: "", textContent: "Değer seç…" }), h("option", { value: "true", textContent: "true" }), h("option", { value: "false", textContent: "false" }));
        }
        else {
            input = h("input", { type: kind === "int" || kind === "float" ? "number" : "text", ariaLabel: "Yeni ayar değeri", placeholder: choice.field?.value !== undefined ? String(choice.field.value) : "" });
            if (kind === "float")
                input.step = "any";
        }
        const add = h("button", { type: "button", class: "primary", textContent: "Taslağa ekle" });
        add.addEventListener("click", async () => {
            const raw = input.value;
            if (!raw.trim() && kind !== "string" && kind !== "list") {
                say("Önce bir değer girin.", "error");
                return;
            }
            const value = kind === "entry" ? { $table: raw } : kind === "toml" ? { $toml: raw } : kind === "list" ? raw.split("\n").map(s => s.trim()).filter(Boolean) : kind === "bool" ? raw === "true" : kind === "int" || kind === "float" ? Number(raw) : raw;
            add.disabled = true;
            if (await applyChanges([{ path: choice.path, value }])) {
                addEditor.replaceChildren();
                await loadForm();
                say("Ayar taslağa eklendi; henüz diske kaydedilmedi.", "ok small");
            }
            else
                add.disabled = false;
        });
        addEditor.replaceChildren(h("strong", { textContent: choice.label }), h("p", { class: "small muted", textContent: choice.description }), input, h("div", { class: "bar" }, add));
        input.focus();
    };
    const drawAddChoices = () => {
        if (addPanel.hidden)
            return;
        const q = cfgSearchText(addSearch.value.trim());
        const list = buildChoices().filter(c => !q || cfgSearchText(c.label + " " + c.description).includes(q));
        choices.replaceChildren(...list.map(c => h("button", { type: "button", class: "ghost cfg-add-choice", textContent: "+ " + c.label, onclick: () => showAddChoice(c) })), ...(list.length ? [] : [h("p", { class: "muted small", textContent: "Eşleşen eksik ayar yok." })]));
    };
    addSearch.addEventListener("input", drawAddChoices);
    addToggle.addEventListener("click", () => {
        addPanel.hidden = !addPanel.hidden;
        addToggle.setAttribute("aria-expanded", String(!addPanel.hidden));
        if (!addPanel.hidden) {
            drawAddChoices();
            addSearch.focus();
        }
        else {
            addEditor.replaceChildren();
        }
    });
    addPanel.append(h("p", { class: "muted small", textContent: "Bir ayar veya yeni kayıt seç. Örnek değerler kendiliğinden kaydedilmez." }), addSearch, choices, addEditor);
    const control = (f) => {
        if (f.kind === "toml") {
            const input = h("textarea", { rows: 3, spellcheck: false, value: String(f.value ?? ""), ariaLabel: f.path.join(".") });
            input.addEventListener("change", () => void edit(f, { $toml: input.value }));
            return input;
        }
        if (f.kind === "bool") {
            const box = h("input", { type: "checkbox", checked: f.value === true });
            box.addEventListener("change", () => void edit(f, box.checked));
            return box;
        }
        if (f.kind === "list") {
            const area = h("textarea", { rows: Math.max(2, f.value.length + 1), spellcheck: false });
            area.value = f.value.join("\n");
            area.addEventListener("change", () => void edit(f, area.value.split("\n").map((x) => x.trim()).filter(Boolean)));
            return area;
        }
        const input = h("input", { type: f.kind === "string" ? "text" : "number", class: "grow", spellcheck: false, ariaLabel: f.path.join(".") });
        if (f.kind === "float")
            input.step = "any";
        input.value = String(f.value ?? "");
        input.addEventListener("change", () => {
            if (f.kind === "string")
                return void edit(f, input.value);
            const n = Number(input.value);
            if (input.value.trim() === "" || Number.isNaN(n))
                return say("Sayı girin.", "error");
            void edit(f, n);
        });
        return input;
    };
    // These values form one validated contract. Missing example values must not
    // look like actual saved inputs; submit the group in one apply transaction.
    const deploySourceKeys = ["commit_source", "build_url_field", "jenkins_base_url"];
    const deploySourceField = (f) => f.section === "deploy" && deploySourceKeys.includes(f.key);
    // Group draft survives a form redraw/search; never silently discard a selection.
    let deployDraft = null;
    const flushDeploySource = async () => {
        await editQueue;
        if (editFailed)
            throw new Error("Önce başarısız form değişikliğini düzeltin.");
        if (!deployDraft)
            return;
        const values = deployDraft;
        if (values[0] === "jenkins_tag" && !values[1])
            throw new Error("jenkins_tag için Jira build bağlantısının alan ID’si gerekli.");
        const r = await api("/config/apply", { method: "POST", body: JSON.stringify({ text: editor.value, changes: deploySourceKeys.map((key, i) => ({ path: ["deploy", key], value: values[i] })) }) });
        editor.value = r.text;
        for (const [i, key] of deploySourceKeys.entries()) {
            const f = formFields.find(f => f.section === "deploy" && f.key === key);
            if (f) {
                f.value = values[i];
                f.default = false;
            }
        }
        if (deployDraft === values)
            deployDraft = null;
        say("Kaydedilmemiş değişiklik var.");
    };
    const deploySourceGroup = () => {
        const value = (key) => {
            const field = formFields.find(f => f.section === "deploy" && f.key === key);
            return deployDraft?.[deploySourceKeys.indexOf(key)] ?? (field && !field.default ? String(field.value ?? "") : "");
        };
        const source = h("select", { ariaLabel: "Deploy commit_source" }, h("option", { value: "version_hash", textContent: "version_hash" }), h("option", { value: "jenkins_tag", textContent: "jenkins_tag" }));
        source.value = value("commit_source") || "version_hash";
        const field = h("input", { type: "text", ariaLabel: "Deploy build_url_field", placeholder: "Gerçek Jira alan ID'si", value: value("build_url_field") });
        const base = h("input", { type: "text", ariaLabel: "Deploy jenkins_base_url", placeholder: "Otomatik: Radar aktif profili", value: value("jenkins_base_url") });
        const notice = h("p", { class: "small muted", role: "status" });
        const update = () => {
            const tag = source.value === "jenkins_tag";
            field.required = tag;
            notice.textContent = tag && !field.value.trim() ? "jenkins_tag için Jira build bağlantısının alan ID’si gerekli." : "Jenkins adresi boşsa Radar’dan alınır. Kaydet ve yeniden başlat ile etkinleştirilir.";
        };
        const changed = () => { deployDraft = [source.value, field.value.trim(), base.value.trim()]; update(); say("Kaydedilmemiş değişiklik var."); };
        source.addEventListener("change", changed);
        field.addEventListener("input", changed);
        base.addEventListener("input", changed);
        update();
        return h("div", { class: "card", ariaLabel: "Deploy commit kaynağı" }, h("label", { class: "cfgrow" }, h("span", { textContent: "commit_source" }), source), h("label", { class: "cfgrow" }, h("span", { textContent: "build_url_field" }), field), h("details", { open: !!base.value }, h("summary", { textContent: "Eski Jenkins adresi kısıtı (isteğe bağlı)" }), h("label", { class: "cfgrow" }, h("span", { textContent: "jenkins_base_url" }), base)), notice);
    };
    const jiraFilterField = (f) => f.path[0] === "jira" && f.path[1] === "filters";
    const jiraFilterManager = () => {
        const section = h("fieldset", { ariaLabel: "İşler filtreleri" }, h("legend", { textContent: "İşler filtreleri" }), h("p", { class: "muted small", textContent: "Tümü korunur. Etkin filtreler yalnız İşler ekranında seçilince sorgulanır; Kaydet ve yeniden başlat ile uygulanır." }));
        const keys = [...new Set(formFields.filter(f => jiraFilterField(f) && !f.default).map(f => f.path[2]))];
        const labels = {
            id: "Filtre kimliği", label: "Filtre adı", jql: "İş / alt görev JQL",
            parent_jql: "Üst iş JQL (isteğe bağlı, ORDER BY olmadan)", enabled: "Etkin",
        };
        for (const index of keys) {
            const field = (key) => formFields.find(f => f.path.join(".") === `jira.filters.${index}.${key}`);
            const group = h("fieldset", {}, h("legend", { textContent: String(field("label")?.value ?? "Filtre") }));
            for (const key of ["id", "label", "jql", "parent_jql", "enabled"]) {
                const current = field(key);
                const f = current ?? { path: ["jira", "filters", index, key], section: `jira.filters[${index}]`, key,
                    kind: key === "enabled" ? "bool" : "string", value: key === "enabled" ? false : "", default: true, comment: "" };
                const input = key === "enabled" ? h("input", { type: "checkbox", checked: f.value === true })
                    : h("input", { type: "text", class: "grow", value: String(f.value ?? ""), spellcheck: false, ariaLabel: labels[key],
                        maxLength: key === "jql" || key === "parent_jql" ? 2048 : key === "id" ? 40 : 80 });
                input.addEventListener("change", async () => {
                    await edit(f, key === "enabled" ? input.checked : input.value);
                    if (!f.default && !current && !formFields.some(old => old.path.join(".") === f.path.join(".")))
                        formFields.push(f);
                });
                group.append(h("label", { class: "cfgrow" }, h("span", { class: "k", textContent: labels[key] }), input));
            }
            const remove = h("button", { type: "button", class: "ghost", textContent: "Filtreyi taslaktan kaldır" });
            remove.addEventListener("click", async () => {
                if (!confirm("Bu filtreyi ayar taslağından kaldırın mı?"))
                    return;
                remove.disabled = true;
                if (await applyChanges([{ path: ["jira", "filters", index], value: null }]))
                    await loadForm();
                else
                    remove.disabled = false;
            });
            group.append(remove);
            section.append(group);
        }
        const newName = h("input", { type: "text", ariaLabel: "Yeni filtre adı", placeholder: "Örn. Testteki işlerim", maxLength: 80 });
        const usedIds = new Set(formFields.filter(f => jiraFilterField(f) && f.key === "id" && !f.default).map(f => String(f.value)));
        let n = 1;
        while (usedIds.has("filter-" + n))
            n++;
        const newId = h("input", { type: "text", ariaLabel: "Yeni filtre kimliği", value: "filter-" + n, maxLength: 40, spellcheck: false });
        const child = h("input", { type: "text", ariaLabel: "Yeni iş / alt görev JQL", placeholder: 'assignee = currentUser() AND issuetype = "Development Task"', maxLength: 2048, spellcheck: false });
        const parent = h("input", { type: "text", ariaLabel: "Yeni üst iş JQL", placeholder: 'issuetype = Story AND status = "Test" AND (assignee != currentUser() OR assignee IS EMPTY)', maxLength: 2048, spellcheck: false });
        const enabled = h("input", { type: "checkbox", checked: true });
        const add = h("button", { type: "button", textContent: "Filtreyi taslağa ekle" });
        add.addEventListener("click", async () => {
            if (!newName.value.trim() || !newId.value.trim() || !child.value.trim()) {
                say("Filtre adı, kimliği ve iş JQL gerekli.", "error");
                return;
            }
            const raw = ["id = " + JSON.stringify(newId.value.trim()), "label = " + JSON.stringify(newName.value.trim()),
                "jql = " + JSON.stringify(child.value), "parent_jql = " + JSON.stringify(parent.value), "enabled = " + String(enabled.checked)].join("\n");
            add.disabled = true;
            if (await applyChanges([{ path: ["jira", "filters", "+"], value: { $table: raw } }])) {
                await loadForm();
                say("Filtre taslağa eklendi; kaydedilmedi.", "ok small");
            }
            else
                add.disabled = false;
        });
        section.append(h("fieldset", {}, h("legend", { textContent: "Yeni filtre" }), h("label", { class: "cfgrow" }, h("span", { class: "k", textContent: "Filtre adı" }), newName), h("label", { class: "cfgrow" }, h("span", { class: "k", textContent: "Filtre kimliği" }), newId), h("label", { class: "cfgrow" }, h("span", { class: "k", textContent: "İş / alt görev JQL" }), child), h("label", { class: "cfgrow" }, h("span", { class: "k", textContent: "Üst iş JQL (isteğe bağlı, ORDER BY olmadan)" }), parent), h("label", { class: "cfgrow" }, h("span", { class: "k", textContent: "Etkin" }), enabled), add));
        return section;
    };
    const drawForm = () => {
        const q = cfgSearchText(formFind.value.trim());
        const shown = formFields.filter((f) => !jiraFilterField(f) && (!f.default || deploySourceField(f)) && (!q || cfgSearchText(`${f.section} ${f.key} ${f.comment} ${configGuideField(f.path) ?? ""}`).includes(q)));
        const sections = [...new Set(shown.map((f) => f.section))];
        const showJiraFilters = !q || cfgSearchText("jira filters İşler filtreleri JQL üst görev alt görev").includes(q)
            || formFields.some(f => jiraFilterField(f) && cfgSearchText(String(f.value ?? "")).includes(q));
        formBox.replaceChildren(...(showJiraFilters ? [jiraFilterManager()] : []), ...(shown.length === 0 && !showJiraFilters ? [h("div", { class: "bar" }, h("p", { class: "muted", textContent: "Tanımlı eşleşen ayar yok." }), h("button", { type: "button", class: "ghost", textContent: "+ Eksik ayarlarda ara", onclick: () => { addPanel.hidden = false; addToggle.setAttribute("aria-expanded", "true"); addSearch.value = formFind.value; drawAddChoices(); addSearch.focus(); } }))] : []), ...sections.map((sec) => h("fieldset", {}, h("legend", { textContent: sec || "genel" }), h("button", { type: "button", class: "ghost small cfg-section-help", textContent: "Bölüm kılavuzu", onclick: () => openGuideSection(sec.split(/[.[]/)[0] || "genel") }), ...(sec === "deploy" && shown.some(deploySourceField) ? [deploySourceGroup()] : []), ...shown
            .filter((f) => f.section === sec && !deploySourceField(f))
            .map((f) => h("label", { class: `cfgrow${f.default ? " isdefault" : ""}` }, h("span", { class: "k", textContent: f.key, title: f.path.join(".") }), control(f), h("span", { class: "small c" }, f.default ? h("span", { class: "cfg-example-label", textContent: "Örnek · dosyada yok" }) : null, h("span", { textContent: configGuideField(f.path) ?? (f.comment || "Bu anahtar için kılavuzda açıklama yok.") }), f.comment && configGuideField(f.path) ? h("span", { class: "muted cfg-file-comment", textContent: f.comment }) : null))))));
    };
    formFind.addEventListener("input", drawForm);
    const loadForm = async () => {
        addToggle.disabled = true;
        try {
            formFields = (await api("/config/fields", { method: "POST", body: JSON.stringify({ text: editor.value, restart: false }) })).fields;
            say(editor.value === saved ? "" : "Kaydedilmemiş değişiklik var.");
            drawForm();
            drawAddChoices();
        }
        catch (error) {
            fail(error);
            setMode("file");
        }
        finally {
            addToggle.disabled = false;
        }
    };
    const modeBar = h("span", { class: "subtabs" });
    const setMode = (mode) => {
        if (saving)
            return;
        if (mode !== "form" && deployDraft) {
            saving = true;
            busy(true);
            formBox.inert = addPanel.inert = true;
            void flushDeploySource().then(() => { saving = false; busy(false); formBox.inert = addPanel.inert = false; setMode(mode); }, error => { fail(error); saving = false; busy(false); formBox.inert = addPanel.inert = false; });
            return;
        }
        localStorage.setItem("ted.config.mode", mode);
        modeBar.replaceChildren(...[["form", "Form"], ["file", "Dosya"], ["guide", "Kılavuz"]].map(([id, label]) => {
            const b = h("button", { type: "button", class: `chip${id === mode ? " on" : ""}`, textContent: label });
            b.setAttribute("aria-pressed", String(id === mode));
            b.addEventListener("click", () => setMode(id));
            return b;
        }));
        const isForm = mode === "form";
        formIntro.hidden = formBar.hidden = formBox.hidden = !isForm;
        if (!isForm) {
            addPanel.hidden = true;
            addToggle.setAttribute("aria-expanded", "false");
        }
        editor.hidden = jump.hidden = hint.hidden = mode !== "file";
        guide.hidden = mode !== "guide";
        for (const button of [check, save, saveRestart, reload, support])
            button.hidden = mode === "guide";
        if (isForm)
            void loadForm();
        if (mode === "guide")
            drawGuide();
    };
    editor.addEventListener("keydown", (e) => {
        if (e.key === "Tab" && !e.shiftKey) {
            e.preventDefault();
            editor.setRangeText("  ", editor.selectionStart, editor.selectionEnd, "end");
            editor.dispatchEvent(new Event("input"));
        }
        else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
            e.preventDefault();
            void doSave(false);
        }
    });
    check.addEventListener("click", async () => {
        if (saving)
            return;
        saving = true;
        busy(true);
        formBox.inert = addPanel.inert = true;
        editor.readOnly = true;
        try {
            await flushDeploySource();
            const r = await api("/config/validate", { method: "POST", body: body(false) });
            fillSections(r.sections);
            say("Geçerli.", "ok small");
        }
        catch (error) {
            fail(error);
        }
        saving = false;
        busy(false);
        formBox.inert = addPanel.inert = false;
        editor.readOnly = false;
    });
    const doSave = async (restart) => {
        if (saving)
            return;
        saving = true;
        busy(true);
        formBox.inert = addPanel.inert = true;
        editor.readOnly = true;
        try {
            await flushDeploySource();
            const text = crlf ? editor.value.replace(/\r?\n/g, "\r\n") : editor.value;
            const r = await api("/config", { method: "PUT", body: JSON.stringify({ text, restart }) });
            saved = editor.value;
            fillSections(r.sections);
            if (r.requires_reopen) {
                say("Kaydedildi. Port veya state_dir değişti; açık ajanları korumak için Hangar'ı kendin kapatıp yeniden aç. Eski kayıtlar taşınmadı.", "warn small");
            }
            else if (r.restarting) {
                const previous = r.runtime_id ?? file.runtime_id;
                say("Kaydedildi. Hangar ayarları yeniden yükleniyor; terminal oturumları açık kalacak.");
                let changed = false;
                for (let i = 0; i < 40; i++) {
                    await new Promise(resolve => setTimeout(resolve, 750));
                    try {
                        const fresh = await api("/config", { signal: AbortSignal.timeout(2000) });
                        if (fresh.runtime_id && fresh.runtime_id !== previous && fresh.text === text) {
                            file = fresh;
                            changed = true;
                            break;
                        }
                    }
                    catch { /* Listener is temporarily unavailable during reload. */ }
                }
                if (!changed)
                    throw new Error("Ayar kaydedildi fakat yeniden yükleme doğrulanamadı. Hangar durumunu kontrol edin.");
                say("Kaydedildi ve Hangar yeniden yüklendi. Terminal oturumları korunuyor.", "ok small");
                void refreshStatus();
            }
            else
                say("Kaydedildi. Değişiklikler yeniden başlatılınca geçerli olur.", "ok small");
        }
        catch (error) {
            fail(error);
        }
        finally {
            saving = false;
            busy(false);
            formBox.inert = addPanel.inert = false;
            editor.readOnly = false;
        }
    };
    save.addEventListener("click", () => void doSave(false));
    saveRestart.addEventListener("click", () => void doSave(true));
    reload.addEventListener("click", () => {
        if ((editor.value !== saved || deployDraft) && !confirm("Kaydedilmemiş değişiklikler silinsin mi?"))
            return;
        void renderConfig();
    });
    editor.addEventListener("input", () => { editFailed = false; say(editor.value === saved ? "" : "Kaydedilmemiş değişiklik var."); });
    const hint = h("p", { class: "muted small", textContent: "Yorumlar korunur. Kaydetmeden önce dosya doğrulanır; geçersizse yazılmaz. Önceki hâl config-backups/ klasörüne yedeklenir (son 10). Ctrl+S kaydeder." });
    target.replaceChildren(appearance, h("div", { class: "bar" }, h("strong", { textContent: "ted.toml" }), modeBar, h("span", { class: "muted small", textContent: file.path }), h("span", { class: "grow" }), jump, check, save, saveRestart, reload, support), msg, formIntro, formBar, addPanel, formBox, guide, editor, hint, updatesPanel(), claudeMcpPanel(), doctorPanel());
    const lastMode = localStorage.getItem("ted.config.mode");
    setMode(lastMode === "file" || lastMode === "guide" ? lastMode : "form");
    configExitReady = () => view === target && target.isConnected && configEditRevision === configBaseline && editor.value === saved && !deployDraft && !saving && !editFailed && addPanel.hidden;
}
let filesPath = "";
let filesOpen = "";
/// A task folder path (absolute or relative) -> path relative to the state folder.
function stateRelative(path) {
    const parts = path.split(/[\\/]/).filter(Boolean);
    const at = parts.findIndex((p) => ["review-tasks", "work", "agent-runs"].includes(p));
    return at < 0 ? "" : parts.slice(at).join("/");
}
/// Link that opens the Dosyalar tab at a task folder.
function filesLink(path) {
    const link = h("button", { type: "button", class: "linkish", textContent: "Dosyaları gör" });
    link.addEventListener("click", () => {
        filesPath = stateRelative(path);
        filesOpen = "";
        show("files");
    });
    return link;
}
function fileSize(bytes) {
    return bytes < 1024 ? `${bytes} B` : bytes < 1048576 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1048576).toFixed(1)} MB`;
}
function fileTime(seconds) {
    return seconds ? new Date(seconds * 1000).toLocaleString("tr-TR", { dateStyle: "short", timeStyle: "short" }) : "-";
}
function inlineMd(text) {
    const out = [];
    const re = /`([^`]+)`|\*\*([^*]+)\*\*/g;
    let last = 0;
    for (let m = re.exec(text); m; m = re.exec(text)) {
        if (m.index > last)
            out.push(text.slice(last, m.index));
        out.push(m[1] !== undefined ? h("code", { textContent: m[1] }) : h("strong", { textContent: m[2] }));
        last = m.index + m[0].length;
    }
    if (last < text.length)
        out.push(text.slice(last));
    return out;
}
/// Small Markdown renderer (headings, lists, code fences, tables, paragraphs); text only, no HTML.
function renderMarkdown(src) {
    const root = h("div", { class: "md" });
    const lines = src.replace(/\r\n/g, "\n").split("\n");
    let i = 0;
    const startsBlock = (l) => /^(#{1,6}\s|```|\s*[-*]\s|\s*\d+[.)]\s|\|)/.test(l);
    while (i < lines.length) {
        const line = lines[i];
        if (!line.trim()) {
            i++;
        }
        else if (line.startsWith("```")) {
            const code = [];
            for (i++; i < lines.length && !lines[i].startsWith("```"); i++)
                code.push(lines[i]);
            i++;
            root.append(h("pre", { class: "code", textContent: code.join("\n") }));
        }
        else if (/^#{1,6}\s/.test(line)) {
            const level = Math.min(line.match(/^#+/)[0].length + 1, 6);
            root.append(h(`h${level}`, {}, ...inlineMd(line.replace(/^#+\s+/, ""))));
            i++;
        }
        else if (/^\s*([-*]|\d+[.)])\s/.test(line)) {
            const ordered = /^\s*\d/.test(line);
            const list = h(ordered ? "ol" : "ul");
            for (; i < lines.length && /^\s*([-*]|\d+[.)])\s/.test(lines[i]); i++)
                list.append(h("li", {}, ...inlineMd(lines[i].replace(/^\s*([-*]|\d+[.)])\s+/, ""))));
            root.append(list);
        }
        else if (line.startsWith("|")) {
            const rows = [];
            for (; i < lines.length && lines[i].startsWith("|"); i++) {
                if (/^\|[\s:|-]+\|?\s*$/.test(lines[i]))
                    continue;
                rows.push(lines[i].replace(/^\||\|\s*$/g, "").split("|").map((c) => c.trim()));
            }
            const table = h("table", { class: "md-table" });
            rows.forEach((r, n) => table.append(h("tr", {}, ...r.map((c) => h(n === 0 ? "th" : "td", {}, ...inlineMd(c))))));
            root.append(table);
        }
        else {
            const para = [];
            for (; i < lines.length && lines[i].trim() && !startsBlock(lines[i]); i++)
                para.push(lines[i]);
            root.append(h("p", {}, ...inlineMd(para.join(" "))));
        }
    }
    return root;
}
function fileViewer(file) {
    const name = file.path.split("/").pop() ?? "";
    const lower = name.toLowerCase();
    const raw = () => h("pre", { class: "code filetext", textContent: file.text });
    if (file.binary)
        return h("p", { class: "muted", textContent: "İkili dosya; gösterilemiyor." });
    if (lower.endsWith(".md"))
        return renderMarkdown(file.text);
    if (lower.endsWith(".json")) {
        try {
            return h("pre", { class: "code filetext", textContent: JSON.stringify(JSON.parse(file.text), null, 2) });
        }
        catch {
            return raw();
        }
    }
    if (lower.endsWith(".jsonl")) {
        const pretty = file.text
            .split("\n")
            .filter((l) => l.trim())
            .map((l) => {
            try {
                return JSON.stringify(JSON.parse(l));
            }
            catch {
                return l;
            }
        })
            .join("\n");
        return h("pre", { class: "code filetext", textContent: pretty });
    }
    return raw();
}
async function renderApprovals() {
    if (activeScreen !== 'approvals')
        return;
    const target = view;
    const list = h("div", { class: "approvals" });
    const msg = h("p", { class: "muted small", role: "status" });
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    const trigger = h("section", { class: "card", hidden: true });
    target.replaceChildren(h("div", { class: "bar" }, h("h1", { textContent: "Onaylar" }), h("span", { class: "grow" }), refresh), h("p", { class: "muted", textContent: "Manuel kartlar açık onayını bekler. Otomatik kartlar belirtilen süre dolmadan iptal edilebilir; düzenlersen manuel olur. Göndermeden önce tam metni kontrol et." }), trigger, msg, list);
    const risk = { low: "düşük", medium: "orta", high: "yüksek" };
    const action = { comment_only: "yalnız yorum", approve: "onaylanabilir", none: "işlem yok" };
    const statusText = { pending: "Bekliyor", sending: "Gönderiliyor", sent: "Gönderildi", rejected: "Reddedildi", failed: "Hata" };
    async function draw() {
        refresh.disabled = true;
        try {
            const all = await api("/approvals");
            msg.textContent = all.pending ? `${all.pending} onay bekliyor.` : "Bekleyen onay yok.";
            const details = await Promise.all(all.approvals.slice(0, 30).map((a) => api(`/approvals/${encodeURIComponent(a.id)}`).catch(() => ({ approval: a, expected: null, blocked_reason: "Önizleme okunamadı; tekrar yenile.", drafts: { drafts: [] } }))));
            list.replaceChildren(...details.map(({ approval: a, drafts, expected, blocked_reason }) => {
                const open = a.status === "pending" || a.status === "failed";
                const actionable = open && !!expected && !a.uncertain;
                const send = h("button", { type: "button", class: "primary", textContent: "Gönder", disabled: !actionable });
                const held = a.status === "pending" && !!a.send_at && a.snapshot?.length === 64;
                const legacyHeld = a.status === "pending" && !!a.send_at && a.snapshot?.length !== 64;
                const reject = h("button", { type: "button", textContent: held ? "İptal et" : "Reddet", disabled: !open });
                const out = h("p", { class: "muted small", role: "status" });
                const edit = h("button", { type: "button", textContent: "Düzenle", disabled: !actionable });
                const body = h("div", { class: "approval-body" });
                const showBody = () => {
                    body.replaceChildren(...(a.kind === "jira_comment" && a.text ? [h("p", { class: "small", textContent: a.text })] : []), ...drafts.drafts.map((d) => h("p", { class: d.published ? "muted small" : "small" }, pill(d.severity), ` ${d.path ? `${d.path}:${d.line}` : "PR geneli"} · ${d.text}${d.published ? " (gönderildi)" : ""}`)));
                };
                showBody();
                edit.addEventListener("click", () => {
                    if (!actionable || !expected)
                        return;
                    const fields = [];
                    const jira = h("textarea", { rows: 5, maxLength: 20000, ariaLabel: "Jira yorumu" });
                    jira.value = a.text ?? "";
                    const save = h("button", { type: "button", class: "primary", textContent: "Kaydet" });
                    const cancel = h("button", { type: "button", textContent: "Vazgeç" });
                    const rows = a.kind === "jira_comment" ? [jira] : drafts.drafts.flatMap((d, index) => {
                        if (d.published)
                            return [];
                        const area = h("textarea", { rows: 3, maxLength: 20000, ariaLabel: `Yorum: ${d.path || "PR geneli"}` });
                        area.value = d.text;
                        const del = h("input", { type: "checkbox", ariaLabel: "Bu yorumu sil" });
                        fields.push({ index, area, del });
                        return [h("div", { class: "approval-edit" }, h("p", { class: "muted small", textContent: `${d.severity} · ${d.path ? `${d.path}:${d.line}` : "PR geneli"}` }), area, h("label", { class: "small" }, del, " Sil"))];
                    });
                    body.replaceChildren(...rows, h("div", { class: "bar" }, save, cancel));
                    edit.disabled = send.disabled = reject.disabled = true;
                    cancel.addEventListener("click", () => { showBody(); edit.disabled = send.disabled = reject.disabled = false; out.textContent = ""; });
                    save.addEventListener("click", async () => {
                        save.disabled = true;
                        const payload = a.kind === "jira_comment"
                            ? { expected, text: jira.value }
                            : { expected, drafts: fields.map((f) => f.del.checked ? { index: f.index, delete: true } : { index: f.index, text: f.area.value }) };
                        try {
                            await api(`/approvals/${encodeURIComponent(a.id)}/edit`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload) });
                            await draw();
                        }
                        catch (e) {
                            showError(out, e);
                            save.disabled = false;
                        }
                    });
                });
                send.addEventListener("click", async () => {
                    if (!actionable || !expected)
                        return;
                    const n = drafts.drafts.filter((d) => !d.published).length;
                    const what = a.kind === "jira_comment" ? `Jira'da ${a.issue} issue'suna yorum eklenecek.` : `${n} yorum Bitbucket'ta ${a.project}/${a.repo} #${a.pr}, commit ${a.head} üzerine eklenecek.`;
                    if (!confirm(`${what} Görünen önizleme onaylansın mı?`))
                        return;
                    send.disabled = reject.disabled = true;
                    try {
                        await api(`/approvals/${encodeURIComponent(a.id)}/approve`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ expected, confirmed: true }) });
                        await draw();
                    }
                    catch (e) {
                        showError(out, e);
                        send.disabled = !actionable;
                        reject.disabled = !open;
                    }
                });
                reject.addEventListener("click", async () => {
                    send.disabled = reject.disabled = true;
                    try {
                        await api(`/approvals/${encodeURIComponent(a.id)}/reject`, { method: "POST" });
                        await draw();
                    }
                    catch (e) {
                        showError(out, e);
                        send.disabled = !actionable;
                        reject.disabled = !open;
                    }
                });
                return h("section", { class: "card" }, h("div", { class: "bar" }, h("strong", { textContent: a.kind === "jira_comment" ? `Jira yorumu · ${a.issue}` : `${a.project}/${a.repo} #${a.pr}` }), pill(statusText[a.status] ?? a.status, a.status === "failed" ? "bad" : a.status === "pending" ? "warn" : ""), pill(`risk: ${risk[a.risk_level] ?? a.risk_level}`), pill(`öneri: ${action[a.suggested_action] ?? a.suggested_action}`), h("span", { class: "grow" }), ...(open ? [edit, send, reject] : [])), h("p", { textContent: a.summary }), ...(a.kind === "bitbucket_review" ? [h("p", { class: "muted small", title: a.head, textContent: `Commit: ${a.head || "doğrulanamadı"}` })] : []), ...(expected ? [h("p", { class: "muted small", title: expected, textContent: `Önizleme: ${expected.slice(0, 12)}…` })] : []), ...(open && blocked_reason ? [h("p", { class: "warn", textContent: blocked_reason })] : []), ...(legacyHeld ? [h("p", { class: "warn", textContent: "Eski otomatik kart; yalnız açıkça onaylanan geçerli önizlemeyle gönderilir." })] : []), ...(held ? [h("p", { class: "warn", textContent: `Otomatik gönderilecek: ${new Date(a.send_at).toLocaleTimeString("tr-TR", { hour: "2-digit", minute: "2-digit" })}. Göndermek istemiyorsan önce İptal et.` })] : []), ...(a.error ? [h("p", { class: "error", textContent: a.error })] : []), body, ...(a.jira_reply_draft ? [h("p", { class: "muted small", textContent: `Jira yanıt taslağı ayrı bir onay olarak kuyrukta: ${a.jira_reply_draft}` })] : []), out);
            }));
        }
        catch (e) {
            showError(list, e);
        }
        finally {
            refresh.disabled = false;
        }
    }
    refresh.addEventListener("click", () => void draw());
    await drawTriggers(trigger, draw);
    await draw();
}
/// Start buttons for workflows that have a `manual` trigger (the inputs are a JSON object).
async function drawTriggers(box, after) {
    try {
        const t = await api("/workflow/triggers");
        if (!t.triggers.length && !t.errors.length)
            return;
        box.hidden = false;
        const result = h("p", { class: "muted small", role: "status" });
        const inputs = h("textarea", { rows: 3, ariaLabel: "Girdiler (JSON)", placeholder: '{"project":"PRJ","repo":"svc","pr":12}' });
        inputs.value = "{}";
        box.replaceChildren(h("h2", { textContent: "Elle başlat" }), ...(t.runner ? [] : [h("p", { class: "warn", textContent: "ted.toml içinde [workflows] runner kapalı; açmadan başlatılamaz." })]), ...t.errors.map((e) => h("p", { class: "error small", textContent: e })), h("p", { class: "muted small", textContent: "Girdiler ${event.alan} olarak iş akışına geçer. Aynı girdiyle ikinci kez başlatırsan aynı çalışma tekrar kullanılır." }), inputs, h("div", { class: "bar" }, ...t.triggers.map((x) => {
            const b = h("button", { type: "button", textContent: `${x.workflow} · ${x.trigger}`, disabled: !t.runner });
            b.addEventListener("click", async () => {
                let parsed;
                try {
                    parsed = JSON.parse(inputs.value || "{}");
                }
                catch {
                    result.textContent = "Girdiler geçerli bir JSON değil.";
                    return;
                }
                if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
                    result.textContent = "Girdiler bir JSON nesnesi olmalı.";
                    return;
                }
                b.disabled = true;
                try {
                    const r = await api("/workflow/trigger", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ trigger: x.trigger, workflow: x.workflow, inputs: parsed }) });
                    result.textContent = r.runs.map((run) => `${run.workflow}: ${run.already_ran ? "bu girdi için zaten çalışmıştı" : run.status}${run.waiting_on ? ` (${run.waiting_on} bekleniyor)` : ""}`).join(" · ");
                    await after();
                }
                catch (e) {
                    showError(result, e);
                }
                finally {
                    b.disabled = false;
                }
            });
            return b;
        })), result);
    }
    catch (e) {
        box.hidden = false;
        showError(box, e);
    }
}
async function renderFiles() {
    if (activeScreen !== 'files')
        return;
    const target = view;
    const crumbs = h("nav", { class: "filedesk-crumbs", ariaLabel: "Klasör yolu" });
    const filter = h("input", { type: "search", placeholder: "Bu klasörde filtrele…", ariaLabel: "Dosya adına göre filtrele" });
    const list = h("div", { class: "filedesk-list" });
    const count = h("span", { class: "muted small", role: "status" });
    const current = h("h2", { class: "filedesk-heading" });
    const locationInfo = h("p", { class: "muted small", role: "status" });
    const viewer = h("section", { class: "filedesk-card filedesk-viewer", ariaLabel: "Dosya önizlemesi", tabIndex: -1 });
    const up = h("button", { type: "button", textContent: "↑ Üst klasör" });
    const refresh = h("button", { type: "button", textContent: "Yenile" });
    const open = h("button", { type: "button", textContent: "Klasörü aç", title: "İşletim sisteminin dosya yöneticisinde aç" });
    const desk = h("div", { class: "filedesk" }, h("section", { class: "filedesk-banner" }, h("div", {}, h("p", { class: "filedesk-kicker", textContent: "Hangar çalışma alanı" }), h("h1", { textContent: "Dosyalar" }), h("p", { class: "muted", textContent: "Hangar’ın oluşturduğu çalışma dosyalarını, inceleme notlarını ve analiz çıktılarını tek yerden aç." })), h("div", { class: "filedesk-actions" }, up, refresh, open)), crumbs, locationInfo, adjustableSplit("files", "filedesk-grid", h("section", { class: "filedesk-card", ariaLabel: "Klasör içeriği" }, h("div", { class: "filedesk-cardhead" }, current, count), h("div", { class: "filedesk-search" }, filter), list), viewer, 0.36));
    target.replaceChildren(desk);
    let entries = [];
    let timer;
    let dirEpoch = 0;
    let fileEpoch = 0;
    const idle = () => viewer.replaceChildren(h("div", { class: "filedesk-cardhead" }, h("h2", { class: "filedesk-heading", textContent: "Önizleme" }), pill("Salt okunur")), h("div", { class: "filedesk-empty" }, h("span", { class: "filedesk-icon", ariaHidden: "true", textContent: "▤" }), h("strong", { textContent: "İncelemek için bir dosya seç" }), h("p", { class: "muted", textContent: "Markdown, JSON ve log dosyaları burada açılır." })));
    up.addEventListener("click", () => go(filesPath.split("/").slice(0, -1).join("/")));
    refresh.addEventListener("click", () => void loadDir());
    open.addEventListener("click", async () => {
        open.disabled = true;
        try {
            await api("/files/open", { method: "POST", body: JSON.stringify({ path: filesPath }) });
            locationInfo.textContent = "Klasör dosya yöneticisinde açıldı.";
        }
        catch (err) {
            locationInfo.textContent = err instanceof Error ? err.message : "Klasör açılamadı.";
        }
        finally {
            open.disabled = false;
        }
    });
    filter.addEventListener("input", paintList);
    function go(path) {
        filesPath = path;
        filesOpen = "";
        filter.value = "";
        locationInfo.textContent = "";
        void loadDir();
    }
    function paintPath() {
        const parts = filesPath.split("/").filter(Boolean);
        up.disabled = parts.length === 0;
        current.textContent = parts[parts.length - 1] ?? "Çalışma dizini";
        const items = [h(parts.length ? "button" : "span", { class: parts.length ? "linkish" : "filedesk-current", textContent: "Çalışma dizini" })];
        if (parts.length)
            items[0].addEventListener("click", () => go(""));
        parts.forEach((part, i) => {
            items.push(h("span", { class: "muted", ariaHidden: "true", textContent: "/" }));
            if (i === parts.length - 1) {
                items.push(h("span", { class: "filedesk-current", ariaCurrent: "page", textContent: part }));
            }
            else {
                const crumb = h("button", { type: "button", class: "linkish", textContent: part });
                crumb.addEventListener("click", () => go(parts.slice(0, i + 1).join("/")));
                items.push(crumb);
            }
        });
        crumbs.replaceChildren(...items);
    }
    function paintList() {
        const term = filter.value.trim().toLocaleLowerCase("tr");
        const shown = entries.filter((e) => e.name.toLocaleLowerCase("tr").includes(term));
        count.textContent = term ? `${shown.length} / ${entries.length} öğe` : `${entries.length} öğe`;
        if (!shown.length) {
            list.replaceChildren(h("p", { class: "muted filedesk-listmessage", textContent: term ? "Aramana uyan öğe yok." : "Bu klasör henüz boş." }));
            return;
        }
        list.replaceChildren(...shown.map((entry) => {
            const path = filesPath ? `${filesPath}/${entry.name}` : entry.name;
            const ext = /\.([a-z0-9]{1,8})$/i.exec(entry.name)?.[1].toUpperCase();
            const row = h("button", { type: "button", class: "filedesk-row", ariaPressed: entry.dir ? null : String(path === filesOpen), title: entry.name }, h("span", { class: `filedesk-icon${entry.dir ? " folder" : ""}`, ariaHidden: "true", textContent: entry.dir ? "▰" : "▤" }), h("span", { class: "filedesk-name" }, h("strong", { textContent: entry.name }), h("span", { class: "muted small", textContent: entry.dir ? "Klasör" : `${ext ?? "Dosya"} · ${fileSize(entry.size)}` })), h("span", { class: "muted small filedesk-date", textContent: fileTime(entry.modified) }));
            row.dataset.filePath = path;
            row.addEventListener("click", () => entry.dir ? go(path) : void loadFile(path, true));
            return row;
        }));
    }
    async function loadFile(path, focus = false) {
        window.clearTimeout(timer);
        const request = ++fileEpoch;
        filesOpen = path;
        for (const button of Array.from(list.querySelectorAll("button[aria-pressed]"))) {
            button.setAttribute("aria-pressed", String(button.dataset.filePath === path));
        }
        const live = /\.(log|jsonl)$/i.test(path);
        const title = h("h2", { class: "filedesk-heading", textContent: path.split("/").pop() ?? path });
        const meta = h("div", { class: "meta filedesk-filemeta", role: "status" });
        const content = h("div", { class: "filedesk-content" }, h("p", { class: "muted", textContent: "Dosya okunuyor…" }));
        const close = h("button", { type: "button", textContent: "Kapat", ariaLabel: "Önizlemeyi kapat" });
        close.addEventListener("click", () => {
            window.clearTimeout(timer);
            ++fileEpoch;
            filesOpen = "";
            paintList();
            idle();
            Array.from(list.querySelectorAll("button")).find((b) => b.dataset.filePath === path)?.focus();
        });
        viewer.replaceChildren(h("div", { class: "filedesk-cardhead" }, title, close), meta, content);
        if (focus && window.matchMedia("(max-width: 780px)").matches) {
            viewer.focus({ preventScroll: true });
            viewer.scrollIntoView({ block: "nearest" });
        }
        const valid = () => document.contains(viewer) && request === fileEpoch;
        const draw = async () => {
            if (!valid())
                return;
            try {
                const file = await api(`/files/read?path=${encodeURIComponent(path)}`);
                if (!valid())
                    return;
                const box = content.querySelector(".filetext");
                const atEnd = !box || box.scrollTop + box.clientHeight >= box.scrollHeight - 20;
                const previousTop = box?.scrollTop ?? 0;
                const previousLeft = box?.scrollLeft ?? 0;
                content.replaceChildren(fileViewer(file));
                meta.replaceChildren(h("span", { textContent: fileSize(file.size) }), h("span", { textContent: fileTime(file.modified) }), ...(file.truncated ? [pill("Son 512 KB", "indeterminate")] : []), ...(live ? [pill("Canlı · 3 sn")] : []));
                const fresh = content.querySelector(".filetext");
                if (fresh && live) {
                    fresh.scrollTop = atEnd ? fresh.scrollHeight : previousTop;
                    fresh.scrollLeft = previousLeft;
                }
            }
            catch (err) {
                if (valid())
                    showError(content, err);
            }
            if (live && valid())
                timer = window.setTimeout(() => void draw(), 3000);
        };
        await draw();
    }
    async function loadDir() {
        window.clearTimeout(timer);
        ++fileEpoch;
        const request = ++dirEpoch;
        const path = filesPath;
        const selected = filesOpen;
        entries = [];
        filter.disabled = refresh.disabled = true;
        paintPath();
        idle();
        count.textContent = "";
        list.replaceChildren(h("p", { class: "muted filedesk-listmessage", textContent: "Klasör okunuyor…" }));
        const valid = () => document.contains(desk) && request === dirEpoch;
        try {
            const result = await api(`/files?path=${encodeURIComponent(path)}`);
            if (!valid())
                return;
            entries = result.entries;
            if (selected && !entries.some((e) => !e.dir && selected === (path ? `${path}/${e.name}` : e.name)))
                filesOpen = "";
            paintList();
            if (filesOpen)
                void loadFile(filesOpen);
        }
        catch (err) {
            if (valid())
                showError(list, err);
        }
        finally {
            if (valid())
                filter.disabled = refresh.disabled = false;
        }
    }
    await loadDir();
}
function cfObj(v) { return v !== null && typeof v === "object" && !Array.isArray(v) ? v : {}; }
function cfRows(v) { return Array.isArray(v) ? v.map(cfObj) : []; }
function cfText(v) { return typeof v === "string" || typeof v === "number" || typeof v === "boolean" ? String(v) : ""; }
let cfTab = "tree";
const cfTreeOpen = new Set();
const cfTreeClosedRoots = new Set();
// Build the page tree from status rows (parent chain = ancestors). Ancestors that
// are not in the mirror but sit between mirrored pages become "missing" nodes.
function cfBuildTree(rows) {
    const byId = new Map();
    for (const r of rows) {
        const id = cfText(r.id);
        byId.set(id, { id, title: cfText(r.title) || id, space: cfText(r.space), version: cfText(r.version), dirty: typeof r.dirty === "boolean" ? r.dirty : null, remoteAhead: r.remote_ahead === true, missing: false, children: [] });
    }
    const roots = [];
    const attached = new Set();
    const attach = (child, parent) => {
        if (attached.has(child.id))
            return;
        // Inconsistent ancestry must not create a cyclic DOM tree.
        if (parent) {
            const stack = [child];
            while (stack.length) {
                const candidate = stack.pop();
                if (candidate === parent) {
                    parent = null;
                    break;
                }
                stack.push(...candidate.children);
            }
        }
        attached.add(child.id);
        (parent ? parent.children : roots).push(child);
    };
    for (const r of rows) {
        const node = byId.get(cfText(r.id));
        const anc = cfRows(r.ancestors).map(a => ({ id: cfText(a.id), title: cfText(a.title) }));
        let k = -1;
        for (let i = anc.length - 1; i >= 0; i--)
            if (byId.has(anc[i].id) && !byId.get(anc[i].id).missing) {
                k = i;
                break;
            }
        if (k < 0) {
            attach(node, null);
            continue;
        }
        let parent = byId.get(anc[k].id);
        for (let i = k + 1; i < anc.length; i++) {
            let gap = byId.get(anc[i].id);
            if (!gap) {
                gap = { id: anc[i].id, title: anc[i].title || anc[i].id, space: parent.space, version: "", dirty: false, remoteAhead: false, missing: true, children: [] };
                byId.set(gap.id, gap);
            }
            attach(gap, parent);
            parent = gap;
        }
        attach(node, parent);
    }
    const sort = (list) => { list.sort((a, b) => a.title.localeCompare(b.title, "tr")); list.forEach(n => sort(n.children)); };
    sort(roots);
    return roots;
}
// Render Confluence storage XHTML as a readable page. The content is untrusted:
// it is parsed inertly and rebuilt from an allowlist (no attributes except
// http(s) hrefs, no scripts, styles, classes, images or macros).
const CF_BLOCKS = new Set(["p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "blockquote", "pre", "code", "table", "thead", "tbody", "tr", "th", "td", "strong", "b", "em", "i", "u", "s", "del", "sub", "sup", "br", "hr", "span", "a"]);
function cfRenderStorage(storage) {
    const doc = new DOMParser().parseFromString("<root>" + storage.replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, (_m, t) => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")) + "</root>", "application/xml");
    const out = h("div", { class: "cf-rendered" });
    if (doc.querySelector("parsererror") || !doc.documentElement) {
        out.append(h("p", { class: "muted", textContent: "Sayfa görüntülenemedi; Markdown veya ham sekmesine bakın." }));
        return out;
    }
    const walk = (src, dst) => {
        src.childNodes.forEach(n => {
            if (n.nodeType === Node.TEXT_NODE) {
                dst.appendChild(document.createTextNode(n.textContent ?? ""));
                return;
            }
            if (!(n instanceof Element))
                return;
            const tag = n.localName.toLowerCase(), qname = n.tagName.toLowerCase();
            if (qname === "ac:link") {
                const page = n.getElementsByTagName("ri:page")[0], att = n.getElementsByTagName("ri:attachment")[0];
                const body = n.getElementsByTagName("ac:plain-text-link-body")[0]?.textContent || n.getElementsByTagName("ac:link-body")[0]?.textContent || "";
                const target = page?.getAttribute("ri:content-title") || att?.getAttribute("ri:filename") || "";
                dst.appendChild(h("span", { class: "cf-ilink", title: "Confluence bağlantısı", textContent: (body || target || "bağlantı") }));
                return;
            }
            if (qname === "ac:structured-macro") {
                const name = n.getAttribute("ac:name") || "makro";
                const rich = n.getElementsByTagName("ac:rich-text-body")[0];
                const box = h("div", { class: "cf-macro" }, h("b", { textContent: name }));
                if (rich)
                    walk(rich, box);
                else {
                    const plain = n.getElementsByTagName("ac:plain-text-body")[0];
                    if (plain?.textContent)
                        box.append(h("pre", { class: "code", textContent: plain.textContent }));
                }
                dst.appendChild(box);
                return;
            }
            if (!CF_BLOCKS.has(tag) || qname.includes(":")) {
                walk(n, dst);
                return;
            }
            const el = document.createElement(tag);
            if (tag === "a") {
                const href = n.getAttribute("href") || "";
                if (/^https?:\/\//i.test(href)) {
                    el.setAttribute("href", href);
                    el.setAttribute("rel", "noopener noreferrer");
                }
            }
            walk(n, el);
            dst.appendChild(el);
        });
    };
    walk(doc.documentElement, out);
    return out;
}
// Local Markdown is untrusted. A deliberately small text-only reader keeps
// headings and fenced blocks legible without evaluating HTML/links/macros.
// Bound the number of DOM nodes; the actual Markdown tab remains available.
function cfRenderLocalMarkdown(markdown) {
    const out = h("div", { class: "cf-local-document" });
    const prefix = markdown.slice(0, 128 * 1024);
    const lines = prefix.split(/\r?\n/);
    let fenced = false, code = [], paragraph = [];
    const flush = () => {
        if (paragraph.length)
            out.append(h("p", { textContent: paragraph.join("\n") }));
        paragraph = [];
    };
    const codeFlush = () => { out.append(h("pre", { textContent: code.join("\n") })); code = []; };
    for (const line of lines.slice(0, 1000)) {
        if (/^\s*```/.test(line)) {
            flush();
            if (fenced)
                codeFlush();
            fenced = !fenced;
            continue;
        }
        if (fenced) {
            code.push(line);
            continue;
        }
        const heading = /^(#{1,6})\s+(.+)$/.exec(line);
        if (heading) {
            flush();
            const title = document.createElement("h" + heading[1].length);
            title.textContent = heading[2];
            out.append(title);
        }
        else if (!line.trim())
            flush();
        else
            paragraph.push(line);
    }
    flush();
    if (fenced)
        codeFlush();
    if (prefix.length < markdown.length || lines.length > 1000)
        out.append(h("p", { class: "muted small", textContent: "Okuma görünümü sınırlı; kalan metin Markdown sekmesinde." }));
    return out;
}
async function renderConfluence() {
    if (activeScreen !== 'confluence')
        return;
    const target = view;
    const area = h("div", { class: "cf-desk" });
    const tabs = subTabs([["tree", "Yerel belgeler"], ["search", "Uzak arama"], ["mirror", "Ayna / güncelleme"], ["graph", "Gelişmiş Graf & Wiki"]], cfTab || "tree", id => { cfTab = id; void renderConfluence(); });
    target.replaceChildren(h("section", { class: "cf-head" }, h("div", {}, h("h2", { textContent: "Confluence" }), h("p", { class: "muted", textContent: "Dokümanları bul, Markdown aynanı yönet, Jira ve sayfa bağlantılarını keşfet." })), pill("Yerel öncelikli", "indeterminate")), tabs, area);
    let busy = false;
    let latest = 0;
    let config = { mirror_configured: false, mirror_dir: "", allow_push: false, allow_local_agent_reads: false };
    const info = h("p", { class: "muted", textContent: "Ayna ayarları denetleniyor…" });
    const controls = h("div", { class: "cf-controls" });
    const results = h("section", { class: "cf-results", ariaLabel: "Sonuçlar", ariaLive: "polite" }, h("p", { class: "muted", textContent: "Bir işlem seçin. Arka planda Confluence sorgusu yapılmaz." }));
    const detail = h("section", { class: "cf-detail", ariaLabel: "Sayfa ayrıntısı" }, h("p", { class: "muted", textContent: "Bir sayfayı seçerek içeriğini okuyun." }));
    const context = h("aside", { class: "cf-context", ariaLabel: "Belge bağlamı" }, h("p", { class: "muted", textContent: "Bağlantıları görmek için belge seçin." }));
    if (cfTab === "tree") {
        area.classList.add("cf-workspace");
        area.append(info, controls, h("div", { class: "cf-local-layout" }, results, detail, context));
    }
    else
        area.append(info, controls, adjustableSplit("confluence", "cf-split", results, detail, 0.40));
    function input(placeholder, value = "", type = "text") {
        return h("input", { type, placeholder, value, ariaLabel: placeholder, class: "cf-input" });
    }
    function button(label, handler, primary = false) {
        const b = h("button", { type: "button", textContent: label, class: primary ? "primary" : "" });
        b.addEventListener("click", handler);
        return b;
    }
    function row(...nodes) { return h("div", { class: "bar cf-bar" }, ...nodes); }
    function heading(title, subtitle) {
        return h("div", { class: "cf-result-head" }, h("h3", { textContent: title }), subtitle ? h("span", { class: "muted small", textContent: subtitle }) : null);
    }
    function kpis(pairs) {
        return h("div", { class: "kpis" }, ...pairs.map(([label, value]) => h("div", { class: "kpi" }, h("b", { textContent: cfText(value) || "—" }), h("span", { textContent: label }))));
    }
    function items(list, render, empty = "Sonuç yok.") {
        return h("div", { class: "cf-list" }, ...(list.length ? list.map(render) : [h("p", { class: "muted", textContent: empty })]));
    }
    function raw(res) {
        return h("details", { class: "cf-raw" }, h("summary", { textContent: "Radar JSON ayrıntısı" }), h("pre", { class: "code", textContent: JSON.stringify(res, null, 2) }));
    }
    function card(title, line, ...extra) {
        return h("div", { class: "cf-row" }, h("div", { class: "cf-row-main" }, h("strong", { textContent: title || "—" }), h("div", { class: "muted small", textContent: line })), ...extra);
    }
    function openPage(id) {
        void run({ action: "read", id }, detail, data => {
            const storage = cfText(cfObj(cfObj(data.body).storage).value);
            const markdown = cfText(data.body_markdown) || "(İçerik boş)";
            const page = h("div", { class: "cf-page" }, storage ? cfRenderStorage(storage) : h("p", { class: "muted", textContent: "(İçerik boş)" }));
            const aiView = h("div", {}, h("p", { class: "muted small", textContent: "Yapay zekaya verilen temiz bağlam: sayfanın Markdown hali." }), h("pre", { class: "cf-document", textContent: markdown }));
            const rawView = h("pre", { class: "code", textContent: storage || "(Ham içerik yok)" });
            const views = [["page", "Sayfa", page], ["ai", "AI bağlamı (Markdown)", aiView], ["raw", "Ham storage", rawView]];
            const body = h("div", { class: "cf-view" });
            const bar = h("div", { class: "bar cf-bar", role: "tablist" });
            const show = (id) => {
                views.forEach(([key, , el]) => { el.hidden = key !== id; });
                Array.from(bar.children).forEach((b, i) => b.setAttribute("aria-selected", String(views[i][0] === id)));
            };
            views.forEach(([key, label, el]) => { const b = button(label, () => show(key)); b.setAttribute("role", "tab"); bar.append(b); body.append(el); });
            show("page");
            detail.replaceChildren(heading(cfText(data.title) || "Sayfa", "ID " + id + " · " + cfText(cfObj(data.space).key) + " · v" + cfText(cfObj(data.version).number)), bar, body);
        });
    }
    function pageButton(id) { return /^\d+$/.test(id) ? button("Oku", () => openPage(id)) : null; }
    function dirtyBadge(v) {
        return v === true ? pill("Yerel değişiklik", "indeterminate") : v === false ? pill("Temiz", "done") : pill("Durum belirsiz", "failed");
    }
    function evidence(data) {
        const partial = data.complete === false;
        const what = cfText(data.issue_count);
        return h("p", { class: partial ? "warn small" : "muted small", textContent: partial ? "Kısmi yerel sonuç" + (what && what !== "0" ? " · " + what + " okuma sorunu" : " · çıktı/sınır") + ". Eksik kayıtlar temiz veya güncel sayılmaz."
                : "Yerel ayna · Uzak sürüm doğrulanmadı" });
    }
    function localPageButton(id, navigate = openLocalPage) {
        return /^\d{1,30}$/.test(id) ? button("Yerelde oku", () => navigate(id)) : null;
    }
    function localSearch(term, navigate = openLocalPage, restore) {
        if (!term) {
            showError(results, "Arama terimi girin.");
            return;
        }
        void run({ action: "find", term, limit: 100 }, results, data => {
            const hits = cfRows(data.hits);
            results.replaceChildren(heading("Yerel eşleşmeler", hits.length + " kayıt"), evidence(data), ...(restore ? [button("Ağaca dön", restore)] : []), items(hits, r => card(cfText(r.title), "ID " + cfText(r.id) + " · Satır " + cfText(r.line), h("pre", { class: "cf-snippet", textContent: cfText(r.text) + (r.text_truncated === true ? " … [kesildi]" : "") }), localPageButton(cfText(r.id), navigate))));
        });
    }
    // A selected page is the anchor for all contextual reads. Text-derived
    // references are observations of the local Markdown, not verified remote links.
    let contextSelection = "";
    let localCatalog = new Map();
    function renderContext(id, data, navigate) {
        if (cfTab !== "tree" || contextSelection !== id || !context.isConnected)
            return;
        const markdown = cfText(data.markdown).slice(0, 128 * 1024);
        const known = new Set();
        const localRefs = [];
        const addLocal = (key, label) => {
            if (!/^\d{1,30}$/.test(key) || key === id || known.has(key) || known.size >= 60)
                return;
            known.add(key);
            const r = localCatalog.get(key);
            localRefs.push(r ? button(cfText(r.title) || label || key, () => navigate(key)) :
                h("span", { class: "muted small", textContent: (label || "Sayfa " + key) + " · yerel listede doğrulanmadı" }));
        };
        for (const item of [...cfRows(data.ancestors), ...cfRows(data.children)].slice(0, 60))
            addLocal(cfText(item.id), cfText(item.title));
        for (const match of markdown.matchAll(/(?:pageId=|\/pages\/)([0-9]{1,30})(?![0-9])/g))
            addLocal(match[1], "");
        const jira = [...new Set(markdown.match(/\b[A-Z][A-Z0-9_]{1,19}-[1-9][0-9]{0,14}\b/g) ?? [])].slice(0, 40);
        const graph = h("div", { class: "cf-context-group" });
        const wiki = h("div", { class: "cf-context-group" });
        const graphOut = h("div", { class: "cf-context-links" });
        const wikiOut = h("div", { class: "cf-context-links" });
        graph.append(h("h4", { textContent: "Graf · bağlı sayfalar" }), h("p", { class: "muted small", textContent: "Mevcut yerel grafı oku; oluşturmaz veya ağ kullanmaz. Güncelliği doğrulanmadı." }), button("Yerel grafı incele", () => void run({ action: "graph_neighbors", id, depth: 1 }, graphOut, g => {
            if (contextSelection !== id || !graphOut.isConnected)
                return;
            const nodes = cfRows(g.nodes), edges = cfRows(g.edges), start = cfText(g.start);
            if (start !== "page:" + id) {
                showError(graphOut, "Graf seçili sayfaya ait değil.");
                return;
            }
            const pages = nodes.filter(n => cfText(n.type) === "page" && cfText(n.id) !== start && /^page:\d{1,30}$/.test(cfText(n.id)));
            const js = nodes.filter(n => cfText(n.type) === "jira");
            graphOut.replaceChildren(h("p", { class: "muted small", textContent: "Kayıtlı graf · ilişkiler güncel olmayabilir" }), ...(pages.length ? pages.slice(0, 40).map(n => {
                const key = cfText(n.id).slice(5), title = cfText(n.title) || key;
                const links = edges.filter(e => [cfText(e.from), cfText(e.to)].includes(cfText(n.id))).slice(0, 3).map(e => cfText(e.type));
                return h("div", {}, localCatalog.has(key) ? button(cfText(localCatalog.get(key)?.title) || title, () => navigate(key)) : h("span", { textContent: title + " · yerelde doğrulanmadı" }), h("small", { class: "muted", textContent: links.join(" · ") }));
            }) : [h("p", { class: "muted", textContent: "Kayıtlı komşu sayfa yok." })]), ...js.slice(0, 40).map(n => h("span", { class: "cf-context-ref", textContent: cfText(n.key) || cfText(n.id) })), ...(pages.length > 40 || js.length > 40 ? [h("p", { class: "muted small", textContent: "İlk 40 kayıt gösteriliyor." })] : []));
        })), graphOut);
        wiki.append(h("h4", { textContent: "Wiki · kaynak uyarıları" }), h("p", { class: "muted small", textContent: "Notların kaynak sürümlerindeki uyarıları gösterir; sağlıklı notların tam listesi değildir." }), button("Wiki kaynaklarını incele", () => void run({ action: "wiki_lint" }, wikiOut, w => {
            if (contextSelection !== id || !wikiOut.isConnected)
                return;
            const issues = cfRows(w.issues).filter(r => cfText(r.page_id) === id);
            wikiOut.replaceChildren(...(issues.length ? issues.slice(0, 40).map(r => h("div", { class: "cf-context-note" }, h("strong", { textContent: cfText(r.note) }), h("p", { class: "muted small", textContent: cfText(r.message) }))) :
                [h("p", { class: "muted", textContent: "Bu sayfaya ait kaynak uyarısı bulunmadı; ilgili sağlıklı notlar bilinmiyor." })]), ...(issues.length > 40 ? [h("p", { class: "muted small", textContent: "İlk 40 uyarı gösteriliyor." })] : []));
        })), wikiOut);
        context.replaceChildren(h("h3", { textContent: "Belge bağlamı" }), h("p", { class: "muted small", textContent: cfText(data.title) + " · ID " + id }), h("div", { class: "cf-context-group" }, h("h4", { textContent: "Yerel bağlantılar" }), h("div", { class: "cf-context-links" }, ...(localRefs.length ? localRefs : [h("p", { class: "muted small", textContent: "Görünür bağlantı yok." })]))), h("div", { class: "cf-context-group" }, h("h4", { textContent: "Jira referansları" }), h("div", { class: "cf-context-links" }, ...(jira.length ? jira.map(key => h("span", { class: "cf-context-ref", textContent: key })) : [h("p", { class: "muted small", textContent: "Metinde Jira anahtarı bulunmadı." })])), h("p", { class: "muted small", textContent: "Yerel metinden · Jira durumu sorgulanmadı." })), graph, wiki);
    }
    function openLocalPage(id, navigate, onRefresh) {
        const select = navigate ?? ((next) => openLocalPage(next));
        contextSelection = id;
        if (cfTab === "tree")
            context.replaceChildren(h("p", { class: "muted", textContent: "Belge bağlamı okunuyor…" }));
        void run({ action: "show", id }, detail, data => {
            if (cfText(data.id) !== id) {
                showError(detail, "Sayfa kimliği eşleşmedi.");
                context.replaceChildren(h("p", { class: "warn", textContent: "Bağlam doğrulanamadı." }));
                return;
            }
            renderContext(id, data, select);
            const crumbs = cfRows(data.ancestors).map(a => cfText(a.title)).filter(Boolean);
            const kids = cfRows(data.children);
            const dirty = data.dirty !== false;
            const markdown = cfText(data.markdown) || "(Boş sayfa)";
            const head = h("div", { class: "cf-treehead" }, heading(cfText(data.title) || "Yerel sayfa", "ID " + id + " · " + cfText(data.space) + " · v" + cfText(data.version)), h("p", { class: "muted small", textContent: crumbs.length ? crumbs.join(" › ") : "Kök sayfa" }), row(dirtyBadge(data.dirty), cfText(data.pulled_at) ? h("span", { class: "muted small", textContent: "Çekildi: " + new Date(Number(data.pulled_at) * 1000).toLocaleString("tr-TR") }) : h("span")), evidence(data));
            const view = h("div", { class: "cf-view" });
            const showDocument = () => { view.replaceChildren(cfRenderLocalMarkdown(markdown)); };
            const showMarkdown = () => { view.replaceChildren(h("pre", { class: "cf-document", textContent: markdown })); };
            const showDiff = () => void run({ action: "diff", id }, view, d => {
                const lines = cfRows(d.lines);
                view.replaceChildren(heading(d.too_large === true || d.complete === false ? "Yerel fark (kısmi / doğrulanamadı)" : d.changed === true ? "Yerel fark" : "Fark yok", "+" + cfText(d.added) + " −" + cfText(d.removed)), evidence(d), d.too_large === true ? h("p", { class: "muted", textContent: "Sayfa fark göstermek için çok büyük; fark hesaplanmadı." }) : h("pre", { class: "cf-diff" }, ...lines.map(l => h("div", { class: "cf-d" + (l.op === "+" ? " add" : l.op === "-" ? " del" : ""), textContent: (l.op === "=" ? "  " : cfText(l.op) + " ") + cfText(l.text) }))));
            });
            let lastExcerptRevision = "";
            const excerpt = (start, count = 40, cursor) => void run({ action: "local_page", page_id: id, start_line: start, line_count: count }, view, d => {
                if (cfText(d.page_id) !== id || Number(d.start_line) !== start) {
                    showError(view, "Alıntı sayfası veya başlangıç satırı eşleşmedi.");
                    return;
                }
                const lines = cfRows(d.lines);
                const version = cfText(d.version), hash = cfText(d.content_sha256);
                if (!/^\d+$/.test(version) || !/^[0-9a-f]{64}$/i.test(hash)) {
                    showError(view, "Alıntı kaynak sürümü doğrulanamadı.");
                    return;
                }
                const revision = version + ":" + hash.toLowerCase();
                const changed = !!lastExcerptRevision && lastExcerptRevision !== revision;
                const history = cursor?.revision === revision && cursor.count === count ? cursor.starts : [];
                lastExcerptRevision = revision;
                const citation = "Yerel ayna · sayfa " + cfText(d.page_id) + " · v" + cfText(d.version) + " · SHA256 " + cfText(d.content_sha256);
                const text = citation + "\n" + lines.map(l => cfText(l.line) + ": " + cfText(l.excerpt) + (l.excerpt_truncated === true ? " … [kesildi]" : "")).join("\n");
                const next = Number(d.next_line);
                const area = h("textarea", { class: "cf-excerpt", readOnly: true, value: text, ariaLabel: "Sınırlı ajan alıntısı" });
                const message = h("span", { class: "muted small" });
                const copy = button("Alıntıyı kopyala", () => { void (async () => { try {
                    await navigator.clipboard.writeText(text);
                    message.textContent = "Kopyalandı. Ajanınıza kendiniz yapıştırın.";
                }
                catch {
                    area.focus();
                    area.select();
                    message.textContent = "Metin seçildi. Ctrl+C ile kopyalayın.";
                } })(); });
                const total = Number(d.total_lines);
                if (!Number.isSafeInteger(total) || total < 0) {
                    showError(view, "Alıntı satır sınırı doğrulanamadı.");
                    return;
                }
                const startInput = input("Başlangıç satırı", String(start), "number");
                startInput.min = "1";
                startInput.max = String(Math.min(1000000, Math.max(1, total)));
                startInput.step = "1";
                const countInput = input("Satır sayısı (1–100)", String(count), "number");
                countInput.min = "1";
                countInput.max = "100";
                countInput.step = "1";
                const rangeMessage = h("span", { class: "warn small", role: "status" });
                const jump = () => {
                    const first = startInput.valueAsNumber, size = countInput.valueAsNumber;
                    if (!Number.isInteger(first) || first < 1 || first > Number(startInput.max) || !Number.isInteger(size) || size < 1 || size > 100) {
                        rangeMessage.textContent = "Geçerli başlangıç satırı ve 1–100 arası satır sayısı girin.";
                        return;
                    }
                    excerpt(first, size);
                };
                const labelRange = row(h("label", {}, "Başlangıç ", startInput), h("label", {}, "Satır sayısı ", countInput), button("Aralığı oku", jump), rangeMessage);
                const previous = history[history.length - 1] ?? Math.max(1, start - count);
                const pageRange = row(copy, message, ...(start > 1 ? [button(history.length ? "Önceki okunan aralık" : "Önceki aralık (yaklaşık)", () => excerpt(previous, count, { revision, count, starts: history.slice(0, -1) }))] : []), ...(Number.isInteger(next) && next === start + lines.length && next > start && next <= Math.min(1000000, total) ?
                    [button("Sonraki " + count + " satır", () => excerpt(next, count, { revision, count, starts: [...history, start].slice(-256) }))] : []));
                view.replaceChildren(heading("Sınırlı yerel ajan alıntısı", "Satır " + start + " · " + cfText(d.total_lines) + " toplam"), evidence(d), dirtyBadge(d.dirty), ...(changed ? [h("p", { class: "warn small", textContent: "Yerel sayfa sürümü veya içeriği değişti; önceki aralık geçmişi sıfırlandı. Eski alıntılarla birleştirmeyin." })] : []), labelRange, area, pageRange);
            });
            const refreshLocal = (children) => {
                if (!confirm(children ? "Alt sayfalar dahil (en çok 3 derinlik) ağdan çekilecek; yerel değişiklikler korunur. Devam?" : (dirty ? "Yerel değişiklik korunur; sayfa atlanabilir. Devam?" : "Bu sayfa ağdan güncellenecek. Devam?")))
                    return;
                void run({ action: "pull", id, depth: children ? 3 : 0, children }, view, d => {
                    view.replaceChildren(heading("Güncelleme raporu"), kpis([["Çekildi", cfRows(d.pulled).length], ["Korundu", cfRows(d.skipped).length], ["Hata", cfRows(d.failed).length]]), raw(d));
                    if (onRefresh)
                        setTimeout(onRefresh, 0);
                });
            };
            const actions = row(button("Sayfa", showDocument), button("Markdown", showMarkdown), button("Fark", showDiff), ...(config.allow_local_agent_reads ? [button("AI alıntısı (yerel)", () => excerpt(1))] : []), ...(cfTab === "tree" ? [] : [button("Push önizleme", () => pushPreview(id, view)), button("Bu sayfayı güncelle", () => refreshLocal(false)), button("Alt sayfalarla güncelle", () => refreshLocal(true))]));
            const childBar = kids.length ? h("div", { class: "cf-children" }, h("div", { class: "muted small", textContent: "Alt sayfalar (" + kids.length + ")" }), row(...kids.map(k => button(cfText(k.title), () => select(cfText(k.id)))))) : null;
            showDocument();
            detail.replaceChildren(head, actions, ...(childBar ? [childBar] : []), view);
        });
    }
    async function run(body, target, draw) {
        if (busy || !document.contains(area))
            return;
        busy = true;
        const request = ++latest;
        const active = () => document.contains(area) && latest === request;
        // Keep the request scope stable (including the search text and selectors),
        // and restore pre-existing disabled controls rather than enabling everything.
        const fields = Array.from(area.querySelectorAll("button,input,select,textarea"))
            .map(el => ({ el, disabled: el.disabled }));
        fields.forEach(({ el }) => el.disabled = true);
        target.replaceChildren(h("p", { class: "muted", role: "status", textContent: "Radar çalışıyor…" }));
        try {
            const data = await api("/confluence", { method: "POST", body: JSON.stringify(body) });
            if (active()) {
                draw(data);
                target.append(h("p", { class: "muted small", textContent: "Son işlem: " + new Date().toLocaleTimeString("tr-TR") }));
            }
        }
        catch (err) {
            if (active()) {
                showError(target, err);
                if (body.action === "show" && cfTab === "tree")
                    context.replaceChildren(h("p", { class: "warn", textContent: "Yerel belge okunamadı; bağlam gösterilemiyor." }));
            }
        }
        finally {
            busy = false;
            if (active())
                fields.forEach(({ el, disabled }) => el.disabled = disabled);
        }
    }
    function listResult(title, list, render, data) {
        results.replaceChildren(heading(title, list.length + " kayıt"), items(list, render), raw(data));
    }
    function search(query, limit = 50) {
        void run({ action: "search", cql: query, limit }, results, data => listResult("Arama sonuçları", cfRows(data.results), r => {
            const id = cfText(r.id);
            return card(cfText(r.title), "ID " + id + " · " + cfText(cfObj(r.space).key) + " · v" + cfText(cfObj(r.version).number), pageButton(id));
        }, data));
    }
    function pushPreview(id0, target) {
        void run({ action: "push_preview", id: id0 }, target, data => {
            const id = cfText(data.id), fingerprint = cfText(data.preview_sha256);
            target.replaceChildren(heading("Gönderim önizlemesi", cfText(data.status)), h("p", { textContent: cfText(data.title) || cfText(data.message) }), kpis([["Temel sürüm", data.base_version], ["Blok", data.blocks], ["Korunan ham blok", data.raw_kept]]), h("pre", { class: "cf-document", textContent: cfText(data.preview_markdown) || cfText(data.message) }), h("details", { class: "cf-raw" }, h("summary", { textContent: "Gönderilecek XHTML (metin)" }), h("pre", { class: "code", textContent: cfText(data.preview_storage) })), raw(data));
            if (data.status === "dry-run" && /^[0-9a-f]{64}$/.test(fingerprint)) {
                if (config.allow_push)
                    target.append(button("Onayla ve Confluence'a gönder", () => { if (confirm("ID " + id + " sayfasına bu önizlemenin içeriği gönderilsin mi? Yereldeki page.md'yi incelemiş olmalısınız. Değişmiş içerik/sürüm reddedilir."))
                        void run({ action: "push", id, preview_sha256: fingerprint, confirmed: true }, target, d => target.replaceChildren(heading("Gönderildi", "Yeni sürüm " + cfText(d.new_version)), raw(d))); }, true));
                else
                    target.append(h("p", { class: "muted", textContent: "Gerçek gönderim kapalı: [confluence].allow_push = true yapıp Hangar'ı yeniden başlatın. Önizleme hiçbir şeyi göndermez." }));
            }
        });
    }
    config = await api("/confluence/config").catch(() => config);
    if (!document.contains(area))
        return;
    info.textContent = config.mirror_configured ? "Ayna: " + config.mirror_dir + " · " + (config.allow_push ? "Onaylı gönderim açık" : "Uzak yazma kapalı") : "Ayna yolu yok. Ayarlar → Kılavuz → Confluence: mirror_dir veya RADAR_MIRROR_DIR. Doküman arama bağımsız çalışır.";
    if (cfTab === "search") {
        const term = input("Doküman adı / kelime");
        const cql = input("Gelişmiş CQL", 'type = page AND text ~ "payment"');
        const pageId = input("Sayfa ID");
        const space = input("Space anahtarı");
        const doSearch = () => { const value = term.value.trim(); if (value)
            search('type = page AND text ~ "' + value.replace(/\\/g, "\\\\").replace(/"/g, '\\"') + '"'); };
        term.addEventListener("keydown", e => { if (e.key === "Enter")
            doSearch(); });
        controls.append(row(term, button("Ara", doSearch, true), pageId, button("Sayfa oku", () => openPage(pageId.value.trim()))), row(cql, button("CQL çalıştır", () => search(cql.value.trim()))), row(space, button("Space sayfaları", () => { const key = space.value.trim(); if (/^[A-Za-z0-9~_-]+$/.test(key))
            search('type = page AND space = "' + key + '"');
        else
            showError(results, "Geçerli space anahtarı girin."); }), button("Space ayrıntısı", () => void run({ action: "space", key: space.value.trim() }, detail, data => detail.replaceChildren(heading(cfText(data.name) || cfText(data.key), cfText(data.type)), raw(data)))), button("Space listesi", () => void run({ action: "spaces", limit: 100 }, results, data => listResult("Space listesi", cfRows(data.results), r => card(cfText(r.name), cfText(r.key), button("Sayfalar", () => { const key = cfText(r.key); if (/^[A-Za-z0-9~_-]+$/.test(key))
            search('type = page AND space = "' + key + '"'); })), data)))));
    }
    else if (cfTab === "tree") {
        const filter = input("Belge adı, ID veya içerik");
        filter.type = "search";
        const space = h("select", { ariaLabel: "Yerel space" });
        const rootFilter = h("select", { ariaLabel: "Yerel kök proje" });
        let rows = [], localStatus = {};
        let selected = "", mode = "tree", maxVisible = 200;
        let roots = [], showingHits = false;
        const treeBox = h("div", { class: "cf-tree", role: "tree", ariaLabel: "Confluence sayfa ağacı" });
        const count = h("p", { class: "muted small", textContent: "Yerel liste okunuyor…" });
        const option = (value, label) => h("option", { value, textContent: label });
        const rootOf = (r) => cfText(r.path).replace(/\\/g, "/").split("/")[0] || "";
        function fillFilters() {
            const oldSpace = space.value, oldRoot = rootFilter.value;
            const spaces = [...new Set(rows.map(r => cfText(r.space)).filter(Boolean))].sort();
            space.replaceChildren(option("", "Tüm space'ler"), ...spaces.map(x => option(x, x)));
            space.value = spaces.includes(oldSpace) ? oldSpace : "";
            const effectiveSpace = space.value;
            const projects = [...new Set(rows.filter(r => !effectiveSpace || cfText(r.space) === effectiveSpace).map(rootOf).filter(Boolean))].sort();
            rootFilter.replaceChildren(option("", "Tüm kökler"), ...projects.map(x => option(x, x)));
            if (projects.includes(oldRoot))
                rootFilter.value = oldRoot;
        }
        const inScope = (r) => (!space.value || cfText(r.space) === space.value) && (!rootFilter.value || rootOf(r) === rootFilter.value);
        const matchesFilter = (id, title, q) => !q || title.toLocaleLowerCase("tr").includes(q) || (/^\d+$/.test(q) && id === q);
        function draw() {
            if (showingHits)
                return;
            const scoped = rows.filter(inScope);
            roots = cfBuildTree(scoped);
            const q = filter.value.trim().toLocaleLowerCase("tr");
            const shown = (n) => matchesFilter(n.id, n.title, q) || n.children.some(shown);
            let visible = 0, limited = false;
            const nodeEl = (n, depth) => {
                if (visible >= maxVisible || depth > 64) {
                    limited = true;
                    return null;
                }
                visible++;
                const kids = n.children.filter(shown);
                const open = !!q || (depth === 0 ? !cfTreeClosedRoots.has(n.id) : cfTreeOpen.has(n.id));
                const toggle = h("button", { type: "button", class: "cf-toggle", ariaLabel: kids.length ? (open ? "Daralt" : "Genişlet") : "Alt sayfa yok", textContent: kids.length ? (open ? "▾" : "▸") : "·", disabled: !kids.length });
                toggle.addEventListener("click", () => {
                    if (depth === 0) {
                        if (cfTreeClosedRoots.has(n.id))
                            cfTreeClosedRoots.delete(n.id);
                        else
                            cfTreeClosedRoots.add(n.id);
                    }
                    else if (cfTreeOpen.has(n.id))
                        cfTreeOpen.delete(n.id);
                    else
                        cfTreeOpen.add(n.id);
                    draw();
                });
                const label = h("button", { type: "button", class: "cf-node" + (n.id === selected ? " on" : ""), title: n.missing ? "Bu üst sayfa aynada yok." : "v" + n.version + " · " + n.space, textContent: n.title, disabled: n.missing });
                if (!n.missing)
                    label.addEventListener("click", () => showPage(n.id));
                if (n.id === selected)
                    label.setAttribute("aria-current", "page");
                const marks = [];
                if (n.missing)
                    marks.push(pill("çekilmemiş", "failed"));
                if (n.dirty === true)
                    marks.push(pill("Yerel değişiklik", "indeterminate"));
                if (!n.missing && n.dirty === null)
                    marks.push(pill("Durum belirsiz", "failed"));
                if (depth === 0 && n.space)
                    marks.push(h("span", { class: "muted small", textContent: n.space }));
                const line = h("div", { class: "cf-treerow" }, toggle, label, ...marks);
                line.style.paddingLeft = Math.min(depth, 12) * 12 + "px";
                const li = h("div", { class: "cf-treeitem", role: "treeitem", ariaExpanded: kids.length ? String(open) : "", ariaLevel: String(depth + 1) }, line);
                if (open && kids.length) {
                    const group = h("div", { role: "group" });
                    for (const k of kids) {
                        const child = nodeEl(k, depth + 1);
                        if (!child)
                            break;
                        group.append(child);
                    }
                    li.append(group);
                }
                return li;
            };
            const matching = scoped.filter(r => matchesFilter(cfText(r.id), cfText(r.title), q));
            const fragment = document.createDocumentFragment();
            if (mode === "tree") {
                treeBox.setAttribute("role", "tree");
                for (const n of roots.filter(shown)) {
                    const el = nodeEl(n, 0);
                    if (!el)
                        break;
                    fragment.append(el);
                }
            }
            else {
                treeBox.setAttribute("role", "list");
                for (const r of matching.slice(0, maxVisible)) {
                    const id = cfText(r.id);
                    const label = button(cfText(r.title) || id, () => showPage(id));
                    if (id === selected)
                        label.setAttribute("aria-current", "page");
                    fragment.append(h("div", { role: "listitem", class: "cf-doc-row" }, label, h("span", { class: "muted small", textContent: cfText(r.space) + " · ID " + id + " · v" + cfText(r.version) }), dirtyBadge(r.dirty)));
                }
                limited = matching.length > maxVisible;
            }
            if (!fragment.childNodes.length)
                fragment.append(h("p", { class: "muted", textContent: rows.length ? "Filtreye uyan sayfa yok." : "Bu yerel listede belge yok." }));
            treeBox.replaceChildren(fragment);
            if (limited)
                treeBox.append(maxVisible < 2000 ? button("Daha fazla göster", () => { maxVisible += 200; draw(); }, false) : h("p", { class: "muted small", textContent: "Görünüm sınırı: 2.000. Space, kök veya arama ile daraltın." }));
            count.textContent = matching.length + " belge" + (limited ? " · görünüm sınırlı" : "") + (localStatus.complete === false ? " · liste kısmi" : "");
        }
        function clearSelection(message = "Belge kapsamı değişti; tekrar belge seçin.") {
            selected = "";
            contextSelection = "";
            detail.replaceChildren(h("p", { class: "muted", textContent: message }));
            context.replaceChildren(h("p", { class: "muted", textContent: "Bağlantıları görmek için belge seçin." }));
        }
        function showPage(id) {
            const r = localCatalog.get(id);
            if (busy || !r)
                return;
            // A local cross-scope link explicitly widens navigation before selecting.
            const widened = !inScope(r);
            if (widened) {
                space.value = "";
                rootFilter.value = "";
                filter.value = "";
                fillFilters();
                clearSelection();
                restoreTree();
            }
            selected = id;
            if (!showingHits) {
                // A reader/context link may select a document hidden by the active title filter.
                if (!matchesFilter(id, cfText(r.title), filter.value.trim().toLocaleLowerCase("tr")))
                    filter.value = "";
                revealAncestors(r);
                draw();
                if (widened)
                    count.textContent += " · bağlantı için kapsam genişletildi";
            }
            openLocalPage(id, showPage);
        }
        function revealAncestors(r) {
            cfRows(r.ancestors).forEach(a => {
                const id = cfText(a.id);
                cfTreeOpen.add(id);
                cfTreeClosedRoots.delete(id);
            });
        }
        function restoreTree() {
            showingHits = false;
            results.replaceChildren(evidence(localStatus), count, treeBox);
            draw();
        }
        function returnToBrowse() {
            // A content match need not occur in the title. Restore the browsable
            // catalogue, keeping the project/space and chosen document, not the query.
            if (showingHits) {
                filter.value = "";
                const r = localCatalog.get(selected);
                if (r && inScope(r))
                    revealAncestors(r);
            }
            restoreTree();
        }
        async function reload() {
            if (busy)
                return;
            showingHits = false;
            clearSelection("Yerel liste yenileniyor; tekrar belge seçin.");
            rows = [];
            localStatus = {};
            localCatalog.clear();
            results.replaceChildren(treeBox);
            await run({ action: "status", remote: false }, treeBox, data => {
                // Invalid or duplicate ID is not a selectable local identity.
                const seen = new Set(), duplicate = new Set();
                const candidates = cfRows(data.pages).filter(r => /^\d{1,30}$/.test(cfText(r.id)));
                for (const r of candidates) {
                    const id = cfText(r.id);
                    if (seen.has(id))
                        duplicate.add(id);
                    seen.add(id);
                }
                rows = candidates.filter(r => !duplicate.has(cfText(r.id)));
                localCatalog = new Map(rows.map(r => [cfText(r.id), r]));
                localStatus = duplicate.size ? { ...data, complete: false } : data;
                if (!config.mirror_configured)
                    info.textContent = "Yerel ayna Radar üzerinden okunuyor · uzak sürümler kontrol edilmedi.";
                fillFilters();
                restoreTree();
            });
            if (!rows.length && !localStatus.source)
                context.replaceChildren(h("p", { class: "muted", textContent: "Yerel bağlam yüklenemedi." }));
        }
        const searchLocal = () => {
            const term = filter.value.trim();
            if (!term || busy)
                return;
            const requestedSpace = space.value, requestedRoot = rootFilter.value;
            showingHits = true;
            void run({ action: "find", term, limit: 100 }, results, data => {
                const scopedChanged = space.value !== requestedSpace || rootFilter.value !== requestedRoot;
                if (scopedChanged || filter.value.trim() !== term) {
                    // Even programmatic scope changes cannot reinterpret a delayed result.
                    if (scopedChanged) {
                        clearSelection();
                        fillFilters();
                    }
                    restoreTree();
                    count.textContent += " · eski arama sonucu gösterilmedi";
                    return;
                }
                const hits = cfRows(data.hits);
                const scopedHits = hits.filter(r => localCatalog.has(cfText(r.id)) && inScope(localCatalog.get(cfText(r.id))));
                results.replaceChildren(heading("Yerel eşleşmeler", scopedHits.length + " kayıt"), evidence(data), ...(scopedHits.length < hits.length ? [h("p", { class: "muted small", textContent: "Yerel katalog/proje kapsamı dışında kalan sonuçlar gizlendi." })] : []), button("Listeye dön", returnToBrowse), items(scopedHits, r => card(cfText(r.title), "Satır " + cfText(r.line), h("pre", { class: "cf-snippet", textContent: cfText(r.text) + (r.text_truncated === true ? " … [kesildi]" : "") }), localPageButton(cfText(r.id), showPage))));
            });
        };
        filter.addEventListener("input", () => { if (!busy) {
            maxVisible = 200;
            restoreTree();
        } });
        filter.addEventListener("keydown", e => { if (e.key === "Enter")
            searchLocal(); });
        space.addEventListener("change", () => { if (!busy) {
            clearSelection();
            rootFilter.value = "";
            fillFilters();
            restoreTree();
        } });
        rootFilter.addEventListener("change", () => { if (!busy) {
            clearSelection();
            restoreTree();
        } });
        controls.append(row(filter, button("İçerikte ara", searchLocal), button("Yerel listeyi yenile", () => void reload(), true)), row(space, rootFilter, button("Ağaç", () => { mode = "tree"; returnToBrowse(); }), button("Liste", () => { mode = "list"; returnToBrowse(); })));
        // The config summary may lack Radar's own selected profile/environment root.
        // Attempt exactly one *local* status read; report errors without falling back remotely.
        await reload();
    }
    else if (cfTab === "mirror") {
        const pid = input("Sayfa ID");
        const term = input("Aynada metin ara");
        const depth = input("Derinlik 1–3", "1", "number");
        depth.min = "1";
        depth.max = "3";
        const children = h("input", { type: "checkbox" });
        const state = (remote) => void run({ action: "status", remote }, results, data => {
            const pages = cfRows(data.pages);
            results.replaceChildren(heading(remote ? "Ayna ve uzak sürümler" : "Yerel ayna"), ...(remote ? [] : [evidence(data)]), kpis([["Sayfa", data.total], ["Yerel değişiklik", data.dirty], ["Belirsiz", data.dirty_unknown ?? "—"], ["Uzakta ileride", remote ? data.remote_ahead : "Kontrol edilmedi"]]), items(pages, r => {
                const id = cfText(r.id);
                const marks = [dirtyBadge(r.dirty), r.remote_error ? pill("Uzak sürüm okunamadı", "failed") : r.remote_ahead === true ? pill("Uzakta yeni sürüm", "indeterminate") : null];
                return card(cfText(r.title), "ID " + id + " · v" + cfText(r.version) + " · " + cfText(r.path), ...marks, localPageButton(id), button("ID seç", () => { pid.value = id; }));
            }), raw(data));
        });
        controls.append(row(button("Yerel durum", () => state(false), true), button("Uzak sürümleri kontrol et", () => { if (confirm("Aynadaki her sayfa için Confluence sürümü okunacak. Devam?"))
            state(true); })), row(term, button("Yerelde ara", () => localSearch(term.value.trim()))), row(pid, h("label", { class: "toggle" }, children, "Alt sayfaları da çek"), depth, button("Aynaya çek", () => {
            if (children.checked && !confirm("Alt sayfalar dahil ağdan çekilecek; yerel değişiklikler korunur. Devam?"))
                return;
            void run({ action: "pull", id: pid.value.trim(), children: children.checked, depth: children.checked ? Number(depth.value) : 0 }, results, data => {
                const pulled = cfRows(data.pulled), skipped = cfRows(data.skipped), failed = cfRows(data.failed);
                results.replaceChildren(heading("Aynaya çekme raporu"), kpis([["Çekildi", pulled.length], ["Yerel değişiklik korundu", skipped.length], ["Hata", failed.length]]), ...[["Çekildi", pulled], ["Atlandı", skipped], ["Hata", failed]].map(([label, rows]) => h("section", {}, h("h4", { textContent: String(label) }), items(rows, r => card(cfText(r.title) || cfText(r.id), cfText(r.reason) || cfText(r.path), localPageButton(cfText(r.id)))))), raw(data));
            });
        }, true), button("Push önizleme", () => pushPreview(pid.value.trim(), results))), row(button("Eski ayna taşıma önizlemesi", () => void run({ action: "migrate_preview" }, results, data => {
            results.replaceChildren(heading("Taşıma önizlemesi"), h("p", { textContent: cfText(data.note) }), items(cfRows(data.pages), r => card(cfText(r.path), cfText(r.status))), raw(data), button("Yerel taşımayı uygula", () => { if (confirm("Eski ayna yerel olarak dönüştürülsün mü? page.legacy.md yedekleri oluşturulur."))
                void run({ action: "migrate_apply", confirmed: true }, results, d => results.replaceChildren(heading("Taşıma sonucu"), raw(d))); }));
        }))));
    }
    else {
        const from = input("Düğüm / sayfa ID");
        const to = input("Hedef düğüm / sayfa ID");
        const depth = input("Derinlik 1–3", "1", "number");
        depth.min = "1";
        depth.max = "3";
        // Graph reads are derived from the retained legacy snapshot. Its source
        // revisions/generation are not verified by Radar. Keep that limitation in
        // the visible result, not only in the collapsed raw JSON.
        const graphNotice = () => h("p", { class: "warn small", textContent: "Kayıtlı yerel graf · Kaynak sürümleri, graf üretimi ve uzak güncellik doğrulanmadı. Sonuçlar kanıt değil, araştırma adaylarıdır." });
        const nodeLabel = (r) => cfText(r.title) || cfText(r.key) || cfText(r.host) || cfText(r.id);
        const nodeKind = (r) => {
            switch (cfText(r.type)) {
                case "page": return "Sayfa";
                case "section": return "Bölüm";
                case "jira": return "Jira referansı";
                case "site": return "Dış kaynak";
                default: return "Düğüm türü belirsiz";
            }
        };
        const graphNode = (r) => {
            const id = cfText(r.id), kind = cfText(r.type);
            const meta = [nodeKind(r), id];
            if (kind === "page") {
                if (cfText(r.space))
                    meta.push(cfText(r.space));
                if (cfText(r.version))
                    meta.push("Kayıtlı v" + cfText(r.version));
            }
            if (typeof r.distance === "number" && Number.isInteger(r.distance) && r.distance >= 0)
                meta.push(r.distance === 0 ? "Başlangıç" : r.distance + " adım");
            const pageId = kind === "page" && /^page:\d{1,30}$/.test(id) ? id.slice(5)
                : kind === "section" && /^\d{1,30}$/.test(cfText(r.page)) && id.startsWith("section:" + cfText(r.page) + "#") ? cfText(r.page) : "";
            return card(nodeLabel(r), meta.join(" · "), localPageButton(pageId));
        };
        function graphList(title, rows, render, data, note) {
            results.replaceChildren(heading(title, rows.length + " kayıt"), graphNotice(), ...(note ? [h("p", { class: "muted small", textContent: note })] : []), items(rows, render, "Kayıtlı grafta gösterilecek sonuç yok."), raw(data));
        }
        function graphEdges(nodes, edges) {
            const names = new Map(nodes.map(r => [cfText(r.id), nodeLabel(r)]));
            const relationship = (kind) => {
                switch (kind) {
                    case "parent_of": return "Üst sayfa ilişkisi";
                    case "contains": return "Bölüm içerir";
                    case "links_to": return "Sayfaya bağlantı verir";
                    case "mentions_jira": return "Jira anahtarını anıyor";
                    case "links_site": return "Dış kaynağa bağlantı verir";
                    default: return "İlişki türü belirsiz";
                }
            };
            return items(edges, r => {
                const f = cfText(r.from), t = cfText(r.to);
                return card((names.get(f) || f) + " → " + (names.get(t) || t), relationship(cfText(r.type)), h("small", { class: "muted", textContent: f + " → " + t }));
            }, "Kayıtlı bağlantı yok.");
        }
        const projects = input("Jira proje anahtarları (isteğe bağlı)");
        controls.append(h("p", { class: "muted small", textContent: "Graf, yerel aynadaki sayfa, bölüm ve metin referanslarından oluşur. Wiki ise türetilmiş notların kaynak uyarılarını denetler; uzak Confluence/Jira durumunu doğrulamaz." }), row(projects, button("Grafı oluştur", () => void run({ action: "graph_build", jira_projects: projects.value.split(",").map(x => x.trim().toUpperCase()).filter(Boolean) }, results, data => results.replaceChildren(heading("Graf oluşturuldu"), graphNotice(), kpis([["Düğüm", data.nodes], ["Bağlantı", data.edges], ["Aynada olmayan bağlantı", data.broken_links]]), raw(data))), true), button("Yetim sayfalar", () => void run({ action: "graph_orphans" }, results, data => graphList("Kayıtlı grafta yetim sayfalar", cfRows(data.pages), graphNode, data, "Yalnız sayfadan sayfaya bağlantılar dikkate alınır; üst-alt sayfa ilişkileri sayılmaz."))), button("Kırık / eksik bağlantılar", () => void run({ action: "graph_broken_links" }, results, data => graphList("Graf oluşturulurken aynada olmayan bağlantılar", cfRows(data.links), r => card(cfText(r.from_title), cfText(r.target_title) || cfText(r.target_id), localPageButton(cfText(r.from))), data, "Uzak sayfanın bulunmadığı veya silindiği anlamına gelmez.")))), row(from, depth, button("Komşuları bul", () => void run({ action: "graph_neighbors", id: from.value.trim(), depth: Number(depth.value) }, results, data => {
            const nodes = cfRows(data.nodes), edges = cfRows(data.edges);
            results.replaceChildren(heading("Kayıtlı graf komşuları"), graphNotice(), h("p", { class: "muted small", textContent: "Başlangıç: " + cfText(data.start) + " · İlişkiler iki yönde taranır; oklar kayıtlı bağlantı yönünü gösterir." }), kpis([["Düğüm", nodes.length], ["Bağlantı", edges.length]]), items(nodes, graphNode), h("h4", { textContent: "Bağlantılar" }), graphEdges(nodes, edges), raw(data));
        })), to, button("En kısa yol", () => void run({ action: "graph_path", from: from.value.trim(), to: to.value.trim() }, results, data => graphList(data.found === true ? "Kayıtlı grafta en kısa yol" : data.found === false ? "Kayıtlı grafta yol bulunamadı" : "Yol sonucu belirsiz", cfRows(data.path), graphNode, data, "İlişkiler iki yönde taranır. Yol, yönlü bir bağımlılık veya uzak sistemde yol bulunmadığının kanıtı değildir.")))), row(button("Wiki iskeleti", () => void run({ action: "wiki_init" }, results, data => results.replaceChildren(heading("Wiki iskeleti"), h("p", { textContent: cfText(data.wiki) }), raw(data)))), ...[["wiki_lint", "Wiki denetle"], ["wiki_stale", "Bayat notlar"]].map(([action, label]) => button(label, () => void run({ action }, results, data => results.replaceChildren(heading(label), h("p", { class: "muted small", textContent: "Yerel not ve kaynak sürümü denetimi · Uzak güncellik veya notların doğruluğu doğrulanmadı." }), ...(action === "wiki_stale" ? [h("p", { class: "muted small", textContent: "Sayaçlar tüm denetimi, liste yalnız bayat uyarıları gösterir." })] : []), kpis([["Hata", data.errors], ["Uyarı", data.warnings], ["Bayat", data.stale]]), items(cfRows(data.issues), r => card(cfText(r.note), cfText(r.message) + (r.page_id ? " · kaynak sayfa " + cfText(r.page_id) + ": nottaki sürüm v" + cfText(r.note_version) + ", aynadaki v" + cfText(r.mirror_version) : ""), pill(cfText(r.severity), r.severity === "error" ? "failed" : "indeterminate"), localPageButton(cfText(r.page_id))), "Bu yerel sonuçta uyarı yok; not doğruluğu doğrulanmadı."), raw(data)))))));
    }
}
function createPodsPanel(panel, onClose) {
    let namespace = "";
    let selected = "";
    let rows = [];
    let warnings = [];
    let partial = false;
    let listError = "";
    let listRequested = false, listPending = false, logPending = false, groupPending = false;
    let timer;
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
    let logAbort, groupAbort, podAbort;
    const q = (extra) => new URLSearchParams({ namespace, ...extra }).toString();
    // Pod names end in <replicaset hash>-<id>; the service is the rest.
    const serviceOf = (pod) => pod.replace(/-[a-z0-9]{6,10}-[a-z0-9]{4,6}$/, "");
    const stale = (e) => e instanceof DOMException && e.name === "AbortError";
    function stopSelected() {
        window.clearTimeout(timer);
        timer = undefined;
        logSeq++;
        groupSeq++;
        logAbort?.abort();
        groupAbort?.abort();
    }
    function stopAll() {
        stopSelected();
        podSeq++;
        podAbort?.abort();
    }
    const noGroup = () => h("p", { class: "muted small", textContent: "Exception grupları seçili pod'un servisi için gösterilir." });
    const selectedRow = () => rows.find(p => p.name === selected);
    const containersOf = (p) => [...p.containers, ...(p.optional_containers ?? [])];
    function configureContainers(row, preferred) {
        const regular = row?.containers ?? [];
        const optional = row?.optional_containers ?? [];
        containerSelect.replaceChildren(h("option", { value: "", textContent: row ? "Container seçin" : "Container (varsayılan)" }), ...regular.map(name => h("option", { value: name, textContent: name })), ...optional.map(name => h("option", { value: name, textContent: `${name} (init/ephemeral)` })));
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
    function clearSelection() {
        stopSelected();
        selected = "";
        logPending = false;
        groupPending = false;
        configureContainers(undefined);
        logBox.textContent = "Soldan bir pod seçin.";
        groups.replaceChildren(noGroup());
    }
    async function loadLogs() {
        window.clearTimeout(timer);
        timer = undefined;
        logAbort?.abort();
        const pod = selected;
        const row = selectedRow();
        if (!pod || !row || !opened)
            return;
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
            const r = await api(`/pods/logs?${q({ pod, tail: tail.value, ...(container ? { container } : {}) })}`, { signal: controller.signal });
            if (seq !== logSeq)
                return;
            logPending = false;
            const atEnd = logBox.scrollTop + logBox.clientHeight >= logBox.scrollHeight - 20;
            logBox.textContent = r.logs || "(boş)";
            if (atEnd)
                logBox.scrollTop = logBox.scrollHeight;
        }
        catch (e) {
            if (seq !== logSeq || stale(e))
                return;
            logPending = false;
            follow.checked = false;
            logBox.textContent = `Canlı takip durduruldu. Düzeltip Logu yenile ile tekrar deneyin veya Canlı takip'i yeniden açın.
${String(e)}`;
            return;
        }
        if (follow.checked && seq === logSeq && opened)
            timer = window.setTimeout(() => void loadLogs(), 3000);
    }
    async function loadGroups() {
        groupAbort?.abort();
        const pod = selected;
        if (!pod || !opened)
            return;
        const seq = ++groupSeq;
        groupPending = true;
        const controller = new AbortController();
        groupAbort = controller;
        groups.replaceChildren(h("p", { class: "muted small", textContent: "Taranıyor…" }));
        try {
            const r = await api(`/pods/exceptions?${q({ services: serviceOf(pod), tail: "1000" })}`, { signal: controller.signal });
            if (seq !== groupSeq)
                return;
            groupPending = false;
            groups.replaceChildren(h("p", { class: "muted small", textContent: `${serviceOf(pod)}: ${r.total} kayıt, ${r.groups.length} grup` }), ...r.groups.map((g) => h("div", { class: "card" }, h("strong", { textContent: `${g.count}× ${g.class}` }), h("div", { class: "mono small", textContent: g.signature }), h("div", { class: "muted small", textContent: g.last ? `son: ${g.last}` : "" }))));
        }
        catch (e) {
            if (seq === groupSeq && !stale(e)) {
                groupPending = false;
                showError(groups, e);
            }
        }
    }
    function drawList() {
        const counts = rows.length
            ? `${rows.length} pod · ${rows.filter((p) => p.phase !== "Running").length} Running değil · ${rows.filter((p) => (p.restarts ?? 0) > 0).length} restart'lı`
            : partial || listError || listPending ? "Tam pod listesi henüz doğrulanmadı." : "Pod yok.";
        summary.textContent = [
            listPending ? "Pod'lar yükleniyor…" : "",
            counts,
            listError ? `Pod listesi alınamadı; önceki liste güncel olmayabilir. ${listError}` : "",
            partial ? `Kısmi liste: ${warnings.join(" ") || "Bazı kayıtlar doğrulanamadı."}` : "",
        ].filter(Boolean).join(" · ");
        list.replaceChildren(...(rows.length
            ? rows.map((p) => {
                const restarts = p.restarts === null ? " · restart bilinmiyor" : p.restarts ? ` · ${p.restarts} restart` : "";
                const b = h("button", { type: "button", class: `linkish${p.name === selected ? " active" : ""}`, textContent: `${p.name} · ${p.phase}${restarts}` });
                b.addEventListener("click", () => select(p.name));
                return b;
            })
            : [h("p", { class: "muted pad", textContent: listPending ? "Pod'lar yükleniyor…" : listError ? "Pod listesi alınamadı." : partial ? "Doğrulanabilen pod yok; liste eksik." : "Pod yok." })]));
    }
    function select(pod) {
        const row = rows.find(p => p.name === pod);
        if (!row)
            return;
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
    async function loadPods() {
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
            const r = await api(`/pods?${q({})}`, { signal: controller.signal });
            if (seq !== podSeq)
                return;
            rows = r.pods;
            warnings = r.warnings ?? [];
            partial = r.complete === false || warnings.length > 0;
            listPending = false;
            const row = selectedRow();
            if (selected && !row) {
                clearSelection();
            }
            else if (row) {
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
        }
        catch (e) {
            if (seq === podSeq && !stale(e)) {
                listPending = false;
                listError = String(e);
                drawList();
            }
        }
    }
    panel.replaceChildren(h("div", { class: "output-toolbar" }, h("strong", { textContent: "POD LOGLARI" }), ns, reload, h("span", { class: "grow" }), h("label", {}, follow, "Canlı takip (3 sn)"), containerSelect, tail, retryLog, close), summary, split);
    reload.addEventListener("click", () => void loadPods());
    ns.addEventListener("keydown", (e) => { if (e.key === "Enter")
        void loadPods(); });
    follow.addEventListener("change", () => {
        if (follow.checked)
            void loadLogs();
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
        if (!open)
            return;
        ns.value = namespace;
        if (listPending || (listRequested && !rows.length))
            void loadPods();
        if (selected && (follow.checked || logPending))
            void loadLogs();
        if (selected && groupPending)
            void loadGroups();
    };
}
function readinessIdentifier(value, max) {
    return typeof value === "string" && value.length <= max && /^[A-Za-z0-9][A-Za-z0-9_.-]*$/.test(value) && !value.includes("..");
}
function readinessSha(value) {
    return typeof value === "string" && /^(?:[a-fA-F0-9]{40}|[a-fA-F0-9]{64})$/.test(value) && /[1-9a-fA-F]/.test(value);
}
function readinessRef(value) {
    if (!value.startsWith("refs/heads/") || value.length > 512 || value.includes(".."))
        return false;
    const branch = value.slice("refs/heads/".length), lower = branch.toLowerCase();
    return !["main", "master", "develop", "development", "trunk", "default", "release"].includes(lower) && !lower.startsWith("release/") &&
        branch.split("/").every(part => part.length > 0 && /^[A-Za-z0-9_.-]+$/.test(part) && !part.startsWith(".") && !part.endsWith(".") && !part.endsWith(".lock"));
}
function readinessSnapshot(key, state) {
    const analysis = state.work.analysis;
    if (!localKey(key) || state.development_ready !== true || state.package_bindings_need_review !== false || !analysis || !analysisReady(analysis) ||
        !Number.isSafeInteger(analysis.revision) || analysis.revision < 0 || localDigest(state.draft_digest) === LOCAL_UNKNOWN || localDigest(state.package_binding_digest) === LOCAL_UNKNOWN ||
        state.work.packages.length > 128)
        return null;
    const packages = state.work.packages;
    const selections = packages.filter(p => readinessIdentifier(p.id, 80) && readinessIdentifier(p.repo, 80) && localKey(p.subtask) && p.subtask !== key &&
        typeof p.branch === "string" && p.branch.length <= 200 && readinessRef("refs/heads/" + p.branch) &&
        !p.branch.startsWith("-") && new RegExp("(?:^|[^A-Z0-9])" + p.subtask + "(?:$|[^A-Z0-9])").test(p.branch.toUpperCase()) &&
        (p.status === "doing" || p.status === "todo") && p.pr_url === "" && packages.filter(q => q.id === p.id).length === 1 &&
        packages.filter(q => q.repo.toLowerCase() === p.repo.toLowerCase()).length === 1 && packages.filter(q => q.subtask?.toLowerCase() === p.subtask?.toLowerCase()).length === 1)
        .map(p => ({ package: p.id, service: p.repo, child: p.subtask, branch: p.branch, status: p.status }));
    return { key, revision: analysis.revision, draft: state.draft_digest, binding: state.package_binding_digest, selections };
}
function readinessMatches(expected, actual, selection) {
    return !!actual && actual.key === expected.key && actual.revision === expected.revision && actual.draft === expected.draft && actual.binding === expected.binding &&
        actual.selections.some(p => p.package === selection.package && p.service === selection.service && p.child === selection.child && p.branch === selection.branch && p.status === selection.status);
}
function readinessTarget(live, environment, ref, sha) {
    if (!readinessIdentifier(live, 128) || !readinessIdentifier(environment, 80) || environment.toLowerCase().split(/[^a-z0-9]+/).some(w => ["prod", "production", "prd", "live"].includes(w)) ||
        !readinessRef(ref) || (sha !== "" && !readinessSha(sha)))
        return null;
    return { live_key: live, environment, epic_ref: ref, ...(sha ? { expected_epic_sha: sha.toLowerCase() } : {}) };
}
function readinessRender(value, s, p, t) {
    const r = localRecord(value);
    const yes = ["jira_exact_child_rechecked", "epic_target_configured", "origin_verified", "local_live_snapshot_matches", "remote_refs_rechecked", "evidence_complete", "pr_required_before_epic_integration"];
    const no = ["epic_local_object_verified", "task_branch_advertised", "epic_conflict_checked", "deployment_proven", "jira_create_authorized", "worktree_preparation_authorized", "branch_creation_authorized", "merge_authorized", "deploy_authorized", "push_authorized", "provider_launch_authorized", "write_authorized", "apply_supported"];
    const repo = typeof r.repo === "string" ? r.repo.split("/") : [];
    const id = (v) => typeof v === "string" && /^[1-9][0-9]{0,79}$/.test(v);
    const ref = (v) => typeof v === "string" && v.length <= 512 && /^[A-Za-z0-9][A-Za-z0-9_./-]*$/.test(v) && !v.includes("..");
    if (r.contract !== 1 || r.scope !== "pre_branch_read_only_evidence" || r.status !== "exact_observations_match" || r.key !== s.key || r.package !== p.package || r.service !== p.service || r.subtask !== p.child || r.feature_ref !== "refs/heads/" + p.branch ||
        r.analysis_revision !== s.revision || r.draft_digest !== s.draft || r.package_binding_digest !== s.binding || r.live_key !== t.live_key || r.epic_environment !== t.environment || r.epic_ref !== t.epic_ref ||
        r.observation_consistency !== "sequential_rechecked_not_atomic_or_reserved" || yes.some(k => r[k] !== true) || no.some(k => r[k] !== false) ||
        repo.length !== 2 || !repo.every(x => readinessIdentifier(x, 160)) || !id(r.jira_development_type_id) || !id(r.jira_content_type_id) || !id(r.subtask_id) || typeof r.jira_parent_type_id_verified !== "boolean" ||
        !readinessSha(r.epic_sha) || !readinessSha(r.live_commit_sha) || !readinessSha(r.remote_live_object_sha) || (t.expected_epic_sha !== undefined && r.epic_sha.toLowerCase() !== t.expected_epic_sha) ||
        !ref(r.configured_live_ref) || !ref(r.remote_live_ref) || evidenceAt(r.live_observed_at) === LOCAL_UNKNOWN || localDigest(r.work_snapshot_digest) === LOCAL_UNKNOWN || localDigest(r.jira_evidence_digest) === LOCAL_UNKNOWN || localRevision(r.package_binding_revision) === LOCAL_UNKNOWN)
        throw new Error("Kanıt kapsamı uyuşmuyor.");
    return h("div", {}, h("strong", { textContent: "Okuma anında kesin gözlemler eşleşti (salt okunur)" }), h("p", { class: "warn small", textContent: "Yalnız belirtilen okuma anının tarihsel gözlemidir; güncel karar için yeniden oku. Canlı kayıt deploy kanıtı değildir. Epic SHA yalnız uzak ref ilanıdır; yerel merge/çakışma, test ve canlı sağlık henüz doğrulanmadı. Epic öncesi PR gerekir. Gözlem atomik değildir; branch/worktree oluşturma, Jira yazma, push, merge, deploy ve ajan başlatma yetkisi vermez." }), localFacts(localFact("Alt görev", p.child), localFact("Servis / repo", p.service + " · " + r.repo), localFact("Development ID", r.jira_development_type_id), localFact("Content Type ID", r.jira_content_type_id), localFact("Parent type ID doğrulandı", r.jira_parent_type_id_verified ? "Evet" : "Bilinmiyor"), localFact("Feature ref", "refs/heads/" + p.branch), localFact("Live ref", r.remote_live_ref), localFact("Live commit SHA", r.live_commit_sha), localFact("Epic ref", t.epic_ref), localFact("Epic SHA", r.epic_sha), localFact("Gözlem zamanı", evidenceAt(r.live_observed_at))), localDetails("Bağ ve gözlem özetleri", localFacts(localFact("Analiz revizyonu", String(s.revision)), localFact("Analiz SHA256", s.draft), localFact("Paket bağı revizyonu", String(r.package_binding_revision)), localFact("Paket bağı SHA256", s.binding), localFact("İş kaydı SHA256", String(r.work_snapshot_digest)), localFact("Jira kanıtı SHA256", String(r.jira_evidence_digest)), localFact("Ayarlı live ref", r.configured_live_ref), localFact("Uzak live nesne SHA", r.remote_live_object_sha))));
}
function workflowReadinessPanel(key, state, scopeClean) {
    const section = h("section", { class: "local-work-panel local-evidence-inspection", ariaLabel: "Branch öncesi iş akışı kanıtı" }, h("h3", { textContent: "Branch öncesi iş akışı kanıtı" }), h("p", { class: "muted small", textContent: "Güncel onaylı paketten servis/alt görev ve branch bağını seç. Tam ayarlı canlı anahtarı, üretim dışı ortam ve Epic ref gir. Yalnız düğmeye basıldığında Jira ve Git salt okunur gözlenir; hiçbir kayıt ya da ref değiştirilmez." }));
    const s = readinessSnapshot(key, state);
    if (!s || !s.selections.length) {
        section.append(h("p", { class: "muted small", textContent: "Güncel onaylı, benzersiz alt görev/servis/branch bağı olan ve PR'ı henüz açılmamış paket bulunamadı." }));
        return { element: section, invalidate: () => { } };
    }
    const select = evidenceSelect(s.selections, "Branch öncesi paket", "Paket seç", p => `${p.package} · ${p.service} · ${p.child} · ${p.branch}`);
    const live = h("input", { type: "text", ariaLabel: "Live kayıt anahtarı", placeholder: "Ayarlı live kayıt anahtarı" });
    const env = h("input", { type: "text", ariaLabel: "Epic ortamı", placeholder: "Ayarlı üretim dışı ortam" });
    const epic = h("input", { type: "text", ariaLabel: "Epic tam ref", placeholder: "refs/heads/epic/..." });
    const sha = h("input", { type: "text", ariaLabel: "Önceki Epic SHA (isteğe bağlı)", placeholder: "Önceki tam SHA (isteğe bağlı)" });
    const button = h("button", { type: "button", textContent: "Branch öncesi kanıtı oku", disabled: true });
    const output = h("div", { class: "local-evidence-result" });
    let generation = 0, controller = null, hardStale = false;
    const selection = () => evidenceChoice(select, s.selections);
    const target = () => readinessTarget(live.value, env.value, epic.value, sha.value);
    const ready = () => !hardStale && scopeClean() && !!selection() && !!target();
    const invalidate = (message, hard = false) => { hardStale || (hardStale = hard); generation++; controller?.abort(); controller = null; button.disabled = !ready(); output.replaceChildren(h("p", { class: "muted small", role: "status", textContent: hardStale ? "İş kaydı değişiyor veya değişti. Güncel iş kaydını yenile; önceki gözlem kaldırıldı." : message })); };
    const reset = () => invalidate("Kapsamı seç. Canlı Git/Jira salt okunur kontrolü açıkça başlat.");
    select.addEventListener("change", reset);
    for (const input of [live, env, epic, sha])
        input.addEventListener("input", reset);
    button.addEventListener("click", async () => {
        const p = selection(), t = target();
        if (!p || !t || controller || hardStale)
            return;
        if (!scopeClean()) {
            output.replaceChildren(h("p", { class: "error", role: "status", textContent: "Kaydedilmemiş analiz düzenlemesi var. Kaydet veya vazgeç ve iş kaydını yenile." }));
            return;
        }
        const seq = ++generation, c = new AbortController();
        controller = c;
        button.disabled = true;
        const current = () => seq === generation && section.isConnected && section.getClientRects().length > 0 && scopeClean() && !hardStale;
        const fresh = async () => readinessMatches(s, readinessSnapshot(key, await api(`/work/${encodeURIComponent(key)}`, { signal: c.signal })), p);
        output.replaceChildren(h("p", { class: "muted", role: "status", textContent: "Onay, paket bağı, Jira ve Git kanıtları okunuyor…" }));
        try {
            if (!await fresh() || !current())
                throw new Error("stale");
            const result = await api("/workspace", { method: "POST", signal: c.signal, body: JSON.stringify({ action: "workflow_readiness", key, package: p.package, expected_revision: s.revision, expected_draft_digest: s.draft, expected_binding: s.binding, ...t }) });
            if (!current() || !await fresh() || !current())
                throw new Error("stale");
            output.replaceChildren(readinessRender(result, s, p, t));
        }
        catch {
            if (seq === generation && section.isConnected)
                output.replaceChildren(h("p", { class: "error", role: "status", textContent: "Kanıt okunamadı veya kapsam değişti. Ayarları ve güncel onaylı iş kaydını kontrol edip yeniden oku." }));
        }
        finally {
            if (seq === generation) {
                controller = null;
                button.disabled = !ready();
            }
        }
    });
    section.append(h("div", { class: "bar" }, select), h("div", { class: "bar" }, live, env, epic, sha), button, output);
    reset();
    return { element: section, invalidate };
}
