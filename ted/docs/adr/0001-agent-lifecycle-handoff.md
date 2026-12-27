# ADR 0001 · Agent Manager yaşam döngüsü ve görev devri (#106 E)

Durum: **Öneri (tasarım kabulü bekliyor)**. Bu belge yalnız tasarımdır; süreç kontrolü,
dış sistem yazması veya yeni kod içermez. Taban: `origin/main` `0f9f019` (#100/#103/#104 PR #105 ile main'de; canlılık kanıtı `agent_live` mevcut).

## 1. Bağlam

TED bugün şunlara sahip (main'de):

| Parça | Kayıt | Not |
|---|---|---|
| Work session (`work.rs`, `workspace.rs`) | `work.json` içinde `sessions[]`: `id`, `external_id` (sağlayıcı UUID), `cwd`, `checkpoint`, `next_action`, `ended_at`, `handoff`, `analysis_session` | Konuşma metni sağlayıcıda; TED yalnız kimlik + küçük checkpoint tutar |
| Copilot → Claude handoff | `handoff_preview` / `handoff_create` (açık onay, 20 KB bağlam, kaynak kayıt başına tek hedef, ayrı UUID, tam cwd) | Yalnız bu yön ve yalnız insan onaylı bağlam |
| Workflow Runner (`workflow_run.rs`) | `runs/<id>/state.json` + `events.jsonl`; durumlar Triggered…Done/Failed/Skipped/Abandoned; fingerprint'li resume; `abandon` | Ajan adımı dosya tabanlı (`TASK.md` / `result.json`) |
| Approval kuyruğu | snapshot parmak izi, `sending` claim, bayat head/metin → sıfır yazı | Dış yazının tek kapısı |
| Legacy launcher (`agent_run.rs`) | `agent-runs/<id>.json`, PID/log | Canlılık kanıtı yok |
| Agent inventory (`agent_inventory.rs`) | Salt okunur, bounded; "kayıt ≠ canlılık" | #103 canlılık kanıtını (`agent-live/<uuid>.json`: PID + OS süreç oluşturma jetonu) ekler: `live / recorded / unknown` |

Eksik olan: bir görevin **bir ajandan diğerine devri**, **checkpoint'in yaşam döngüsü**, **olay bekleme/uyandırma**, **yeniden başlatma** ve **sahiplik bayatlaması** için tek, açık kurallar.

## 2. Karar

**Yeni kayıt sistemi yok. Sağlayıcı oturum ID'leri birbirine çevrilmez.** Yaşam döngüsü, mevcut üç kaydın üzerine ince bir *türetilmiş görünüm* olarak kurulur; yeni yazılan tek şey mevcut `sessions[]` satırındaki küçük alanlar ve (gerektiğinde) workflow event'leridir.

### 2.1 Sahiplik ≠ canlılık

Sahiplik, TED'in **yönettiği** işlemler için bir *lease* kaydıdır; canlılık (#103) ayrı bir kanıttır. İkisi karıştırılmaz.

- **Yönetilen** oturum: TED'in başlattığı, `agent-live` kanıtı olan satır. Yalnız bunlar için "tek yazan sahip" iddiası yapılır.
- **Kontrol dışı / harici**: TED dışından başlatılmış CLI, eski kayıt, kanıtı olmayan satır. OS düzeyinde yazma yasağı getirilemez; bunlar **unknown** sayılır ve "tek yazan" iddiasına girmez.
- `recorded` "süreç kesin öldü" demek değildir; "TED'in doğrulayabildiği süreç kanıtı yok" demektir. Bu yüzden:
  - `live`: devir yok (kaynak önce güvenli bırakılmalı, bkz. 2.2).
  - `recorded` (TED bitirdi / süreç yok kanıtlı): devir mümkün, insan onaylı.
  - `recorded` (kanıtsız) ve `unknown`: **otomatik veya zorla devir yok.** Yeni oturum yalnız **ayrı worktree** ile açılabilir.
- **`ended_at` elle yazmak OS exit kanıtı değildir**; sahiplik veya devir kararında kanıt olarak kullanılmaz (önceki taslaktaki istisna kaldırıldı).
- İkinci oturumun "salt okunur rol"ü TED tarafından zorlanamadığı sürece **vaat edilmez**; paralel çalışma için ayrı worktree önerilir.
- TED harici süreci durdurmaz; durdurma izni bu ADR'de yoktur.

### 2.2 Devir: atomik, onay-bağlı sözleşme

Hedef oluşturulması/başlatılması kaynağı `ended` yapmaz. Sıra:

1. **Preview** (salt okunur, güvenilir kanıtla ayrıştırılmış): exact repo/worktree, kaynak ve hedef için immutable kimlik (TED kayıt id + sağlayıcı UUID), worktree tam HEAD SHA, dirty parmak izi (hash), checkpoint revision/hash, kaynak liveness kanıtı.
2. **Onay snapshot'ı**: yukarıdaki alanların hash'i. `confirmed=true` yalnız çağıranın beyanıdır ve tek başına yetmez; approval kuyruğundaki gibi **exact snapshot** eşleşmeli. SHA/dirty/checkpoint değiştiyse onay kullanılamaz: **sıfır yazı**, yeni preview + açık yeniden onay.
3. **Cross-process claim** (`state_dir` kilidi, workflow'daki gibi): aynı kaynak + aynı immutable onay en fazla **bir** hedef üretir; eşzamanlı iki create'ten biri mevcut sonucu döndürür.
4. **Kaynak sahipliğinin bırakılması**: aynı worktree devri yalnız (a) kaynağın **gerçek OS exit** kanıtı veya (b) güvenilir quiescence kanıtı ile mümkündür. TED lease'ini bırakmak yalnız TED'in **enforce ettiği** kayıt/işlem yazma yetkisini bırakır; native PTY'de canlı bir CLI worktree'ye doğrudan dosya yazabildiği sürece aynı worktree devri için **yetmez** → ayrı worktree. Lease release, doğrulanmış actor + registration + owner generation ister; keyfi CLI/MCP çağrısı lease sahibi adına release yapamaz (çağıranın kimliği lease'in kayıtlı actor/registration'ıyla eşleşmeli). Harici/unknown kaynak için sahiplik bırakılmış sayılmaz.
5. **Owner generation** artışı tek atomik adımda: `owner_generation: N → N+1`, hedef `prepared`.
6. Hedef durumları: `prepared → waiting → active`, ya da `failed` / `unknown`. Hedef başlamadı diye kaynak geri alınmaz; generation değişmişse eski yazıcı (stale owner) kayıtlara yazamaz (generation uyuşmazlığı = ret).

Parçalı yazım (kayıtlar arası): yazım sırası hedef satır → generation; yarım kalan `prepared` hedef eski oturum sahipliğini etkilemez, recovery'de "orphan prepared" olarak listelenir, otomatik silinmez veya başlatılmaz.

Zorunlu fixture senaryoları (E2 kabul koşulu): iki eşzamanlı create; launch failure/crash; stale owner yazımı; stale approval (HEAD/dirty/checkpoint değişimi); yarım commit sonrası recovery; rollback; unknown/kanıtsız kaynakta ret.

Yön: önce mevcut **Copilot→Claude** ve **aynı sağlayıcı** senaryoları. Ters yön yalnız sağlayıcı capability kontrolü + ayrı sağlayıcı oturumu + ayrı testle eklenir. Taşınan: onaylı metin + TED kimlikleri; transkript/prompt/log taşınmaz.

### 2.3 Checkpoint ve parmak izi

- Yazar ajan (MCP `ted_*` aracı) veya insan. Şema: `{summary, next_action, checkpoint_revision, content_hash, worktree_head (tam SHA), dirty_fingerprint, written_at}`; son 1 değer + devir anındaki dondurulmuş kopya saklanır (geçmiş yok).
- **`dirty_fingerprint`**: yalnız `git status` metni **yetmez**. Sınırlı, exact içerik parmak izi: değişen/izlenmeyen dosya listesi (yol + mod) + her dosyanın bayt hash'i, dosya sayısı/bayt/süre bütçesiyle. Fixture: *status aynı, bayt değişti* → parmak izi değişir. Parse hatası, bütçe aşımı veya okunamayan yol → parmak izi `unknown` → **onay yok**.
- HEAD/dirty parmak izi checkpoint'tekiyle uyuşmazsa checkpoint **stale**dir: yeni preview + açık yeniden onay; eski onay kullanılamaz.
- **Onay anı**: parmak izi, owner generation ve kaynak kanıtı claim (`state_dir` kilidi) **altında** yeniden doğrulanır; **launch/resume öncesinde** de yeniden doğrulanır, HEAD/dirty/owner kanıtı değiştiyse yeni preview gerekir.
- Checkpoint untrusted veridir; limit ve maskeleme (`errlog::mask`) uygulanır; döküm/prompt otomatik taşınmaz.

### 2.4 Event bekleme / uyandırma

TED ajanı **uyandırmaz** (AI çağırmaz kuralı; süreç başlatma yetkisi yalnız masaüstü daemon + açık `start_agent`). Bunun yerine mevcut workflow motoru kullanılır:

- Ajan "şu olayı bekliyorum" derse bu bir `checkpoint.next_action` metnidir; TED bunu zamanlayıcıya çevirmez.
- Olay (PR güncellendi, approval karara bağlandı, Jenkins bitti) mevcut event kaynağı/inbox'a düşer; workflow run `AwaitingApproval`/`Deciding`'den ilerler. Ajana sonuç **dosya** ile (`TASK.md`/`result.json`) iletilir; oturumu açmak insanın veya `start_agent` açıksa daemon'ın işidir.
- Sonuç: "wait/wake" = *durable run durumu + dosya*, canlı bağlantı değil. Yeni bekleme tablosu yok.

### 2.5 Yeniden başlatma

- TED/daemon yeniden başlarsa: run'lar `state.json`'dan devam eder (mevcut). Oturumlar için tek iş: inventory yeniden `liveness` hesaplar; PID yeniden kullanımı jetonla yakalanır (#103).
- Sağlayıcı oturumu ölmüşse `resume_spec` (mevcut) ile aynı UUID'de `--resume` önerilir; TED kendi başına başlatmaz (Windows'ta kullanıcı onaylı terminal). Resume/launch, kayıtlı **owner generation** ve **exact onay snapshot'ı** ile eşleşmeden reddedilir (§2.3: HEAD/dirty/owner değiştiyse yeni preview).
- Süreç sonlandırma bu ADR'de **kapsam dışı**.

### 2.6 Yetki matrisi

| İşlem | UI | CLI | MCP | HTTP | Onay |
|---|---|---|---|---|---|
| inventory / liveness / handoff **preview** | ✓ | ✓ | ✓ | ✓ | yok (okuma) |
| checkpoint yaz | ✓ | ✓ | ✓ (ajan) | ✓ | yok; metin untrusted |
| handoff **create** | ✓ | ✓ | ✓ | ✓ | **exact snapshot onayı** (§2.2); `confirmed` yalnız beyandır, kanıt değildir |
| oturumu terminalde başlat/resume | ✓ (Windows) | komut gösterir | **yok** | **yok** | insan |
| sahiplik lease'ini bırak (yalnız yönetilen oturum) | ✓ | ✓ | ✓ | ✓ | onay; `ended_at` elle yazmak kanıt sayılmaz |
| Jira/Bitbucket/deploy yazısı | — | — | — | — | yalnız mevcut approval kuyruğu; handoff yazı yapmaz |

## 3. Seçenekler

Karar: **B (küçük TED lifecycle)**. FacadeCode (https://github.com/y5ez3g/facadecode; MIT, Rust agent collaboration framework/IDE paneli, CLI'ları ayrı PTY'de çalıştırır, kontrol MCP + SSH mesh) yalnız fikir/ölçüme bağlı **opsiyonel adapter** adayı. Yeni zorunlu EXE ve uzak ajan kontrolü yok.

| | A. FacadeCode tipi dış runtime (adapter) | B. Küçük TED yaşam döngüsü (seçili) |
|---|---|---|
| Kimlik | Runtime'ın kendi yönetim kimliği olur; sağlayıcı UUID'ye **opak eşleme** mümkün (çeviri zorunlu değil) ama eşleme tablosu yeni kayıt demektir | TED yalnız doğrulanmış sağlayıcı UUID + PID/jeton |
| Yetki sınırı | Adapter, MCP üzerinden süreç/PTY kontrolü verirse TED approval ve snapshot sınırını **aşabilir**; her kontrol çağrısı TED approval'ına bağlanmalı | Mevcut approval/snapshot |
| Windows | Native PTY (ConPTY) davranışı doğrulanmadı; ek EXE/daemon | Mevcut Rust + Tauri |
| Ağ/uzak | SSH mesh ek saldırı yüzeyi; bu ADR'de **kapalı** | Yok |
| Maliyet/bakım | Yeni bağımlılık, README'deki indirme/RAM rakamları kendi beyanı, doğrulanmadı | ~400–600 satır Rust |
| Rollback | Dış durum, zor | Opsiyonel alanlar, kolay |

**Sınırlama:** FacadeCode deposu bu oturumun GitHub kapsamında değil; yukarıdaki A sütunu Ted'in verdiği tanıma dayanır, gerçek kod/doküman karşılaştırması **yapılmadı**. Erişim verilirse (lisans, bakım, ConPTY, adapter yüzeyi, byte/RAM ölçümü) ayrı bir ek olarak tamamlanır.

## 4. Windows güvenliği

- Kimlik = PID + OS süreç oluşturma zamanı jetonu (`GetProcessTimes`); komut satırı/cwd okunmaz.
- Hiçbir yeni süreç/terminal API'si bu ADR ile gelmez; mevcut `desktop_terminal` yolu değişmez.
- Yol kontrolleri `cap-std` nofollow (inventory'deki gibi); worktree HEAD okuma `git` salt okunur.
- Handoff metni yalnız yerel `state_dir`'e yazılır; kontrol karakteri reddi (bugünkü kural).

## 5. Maliyet

Yeni crate yok. Tahmin: türetilmiş "ownership" alanı + preview genişletmesi ≈ 400–600 satır Rust, 1 sözleşme JSON'u, küçük UI satırı (mevcut Agent Manager ekranında). Ölçülmüş performans bütçesi: inventory bounded kalır (mevcut sınırlar), ek I/O yalnız worktree HEAD okuma (`git rev-parse`, satır başına en fazla 1, yalnız preview'da).

## 6. Rollback

- **E1** (salt okunur türetim): PR geri alınır, kalıcı veri yok.
- **E2 sonrası** (kalıcı alanlar, owner generation): geri alma otomatik değildir. `serde(default)` ile eski okuyucu alanları yok sayar ama **eski yazıcı güvenli olmaz** (generation'ı bilmez). Rollback = açık recovery/migration: generation **düşürülmez**, yeni hedef otomatik başlatılmaz, stale sahip geri yetkilendirilmez; yarım `prepared` hedefler listelenir, elle ve onaylı kapatılır. Kaynak oturum kaydı korunur. E2 PR'ı bu migration'ı ve fixture'ını içermelidir.

## 7. Uygulama dilimleri (ADR kabulünden sonra, ayrı PR'lar)

1. **E1** · salt okunur ownership kanıtı (yönetilen / kontrol dışı ayrımı, `recorded` kanıtlı vs kanıtsız); #103 main'e girdikten sonra.
2. **E2** · insan onaylı devir işlemi (§2.2, snapshot onayı, generation, fixture seti). Mutation kodu; ayrı açık kullanıcı onayı olmadan başlamaz.
3. **E3** · UI/CLI/MCP/HTTP parity.
4. Süreç durdurma/başlatma, event→oturum uyandırma, FacadeCode adapter: **bu ADR'nin dışında**.

Bu ADR'nin kabulü süreç başlat/durdur veya şirket sistemi yazması için onay değildir.

## 8. Kalan kararlar (revizyondan sonra İsa'ya)

1. FacadeCode gerçek repo karşılaştırması için erişim verilsin mi?
2. Ters yön (Claude→Copilot) E2'ye mi, sonraya mı? (öneri: sonra)
3. E2 başlamadan önce ayrı açık mutation onayı (öneri: evet).
