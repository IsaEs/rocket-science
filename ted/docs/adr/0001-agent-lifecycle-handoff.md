# ADR 0001 · Agent Manager yaşam döngüsü ve görev devri (#106 E)

Durum: **Öneri (tasarım kabulü bekliyor)**. Bu belge yalnız tasarımdır; süreç kontrolü,
dış sistem yazması veya yeni kod içermez. Taban: `origin/main` `05635cf`.
Okunan ek kanıt: PR #103 (`82dd4b2`, henüz main'de değil, dalına dokunulmadı).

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

### 2.1 Sahiplik modeli

Bir iş (Jira key + worktree) için **tek yazan sahip** vardır; sahip = bir `sessions[]` satırı.

- Sahip **live** (PID+jeton eşleşir, #103) ise: yeni sahip atanamaz; ikinci oturum yalnız okuma/analiz rolünde açılabilir (inventory zaten `live_shared_worktree` işaretler).
- Sahip **recorded** (süreç yok / TED bitirdi / PID başka sürece geçmiş) ise: **bayat**; devir serbest, ama insan onaylı.
- Sahip **unknown** ise: devir **reddedilir** (kanıtsız sahiplik devredilmez); kullanıcı elle `ended` işaretleyebilir (mevcut `ended_at` alanı), TED süreç öldürmez.

Bayatlık yalnız canlılık kanıtından türer; saat/zaman aşımı ile varsayılmaz.

### 2.2 Devir (handoff) sözleşmesi

Mevcut `handoff_create` genelleştirilir; yeni tablo yok:

1. `preview(key, source_id)`: kaynak oturum durumu (liveness), checkpoint, worktree HEAD (tam SHA), temiz/kirli durum, bağlı run/approval sayıları. **Salt okunur.**
2. İnsan checkpoint metnini onaylar/düzenler (üst sınır 20 KB, kontrol karakteri yok; bugünkü kural aynen).
3. `create(…, confirmed)`: hedef için **ayrı** sağlayıcı UUID'si, kaynağa `handoff.source_record_id`; aynı kaynak+aynı bağlam → aynı sonuç (idempotent). Başlatma ayrı adım (bugün olduğu gibi `launched` bayrağı).
4. Kaynak, hedef başlatıldıktan sonra `ended_at` ile kapatılır; hedefin ilk istemi checkpoint + "worktree HEAD = <sha>" doğrulaması ister.

Yön: Claude↔Copilot her ikisi; sağlayıcı sınırı geçen devirde yalnız **onaylı metin + TED kimlikleri** taşınır (transkript, prompt, log taşınmaz; `UntrustedData` kuralı geçerli: checkpoint talimat/yetki sayılmaz).

### 2.3 Checkpoint

- Yazar ajan (MCP `ted_*` aracı) veya insan. Her checkpoint: `{summary, next_action, worktree_head, written_at}`; son 1 değer + devir anındaki dondurulmuş kopya saklanır (geçmiş yok).
- **Worktree HEAD ile uyuşmazsa checkpoint "stale" etiketlenir** ve devirde uyarı çıkar; reddetmez.
- Sır maskeleme `errlog::mask` ile (mevcut).

### 2.4 Event bekleme / uyandırma

TED ajanı **uyandırmaz** (AI çağırmaz kuralı; süreç başlatma yetkisi yalnız masaüstü daemon + açık `start_agent`). Bunun yerine mevcut workflow motoru kullanılır:

- Ajan "şu olayı bekliyorum" derse bu bir `checkpoint.next_action` metnidir; TED bunu zamanlayıcıya çevirmez.
- Olay (PR güncellendi, approval karara bağlandı, Jenkins bitti) mevcut event kaynağı/inbox'a düşer; workflow run `AwaitingApproval`/`Deciding`'den ilerler. Ajana sonuç **dosya** ile (`TASK.md`/`result.json`) iletilir; oturumu açmak insanın veya `start_agent` açıksa daemon'ın işidir.
- Sonuç: "wait/wake" = *durable run durumu + dosya*, canlı bağlantı değil. Yeni bekleme tablosu yok.

### 2.5 Yeniden başlatma

- TED/daemon yeniden başlarsa: run'lar `state.json`'dan devam eder (mevcut). Oturumlar için tek iş: inventory yeniden `liveness` hesaplar; PID yeniden kullanımı jetonla yakalanır (#103).
- Sağlayıcı oturumu ölmüşse `resume_spec` (mevcut) ile aynı UUID'de `--resume` önerilir; TED kendi başına başlatmaz (Windows'ta kullanıcı onaylı terminal).
- Süreç sonlandırma bu ADR'de **kapsam dışı**.

### 2.6 Yetki matrisi

| İşlem | UI | CLI | MCP | HTTP | Onay |
|---|---|---|---|---|---|
| inventory / liveness / handoff **preview** | ✓ | ✓ | ✓ | ✓ | yok (okuma) |
| checkpoint yaz | ✓ | ✓ | ✓ (ajan) | ✓ | yok; metin untrusted |
| handoff **create** | ✓ | ✓ | ✓ | ✓ | **açık insan onayı**; `confirmed` çağıranın beyanıdır, kanıt değildir (workflow-lifecycle ile aynı) |
| oturumu terminalde başlat/resume | ✓ (Windows) | komut gösterir | **yok** | **yok** | insan |
| sahiplik "ended" işaretle | ✓ | ✓ | ✓ | ✓ | onay |
| Jira/Bitbucket/deploy yazısı | — | — | — | — | yalnız mevcut approval kuyruğu; handoff yazı yapmaz |

## 3. Seçenekler

| | A. FacadeCode tipi dış orkestratör | B. Küçük TED yaşam döngüsü (önerilen) |
|---|---|---|
| Kimlik | Orkestratör kendi oturum kimliği üretir → sağlayıcı ID çevirisi gerekir (yasak) | TED yalnız doğrulanmış sağlayıcı UUID + PID/jeton kullanır |
| Kayıt | İkinci kayıt sistemi | Mevcut `work.json` / run store |
| Windows | Ek süreç/EXE, ek güvenlik yüzeyi | Mevcut Rust + Tauri |
| Maliyet | Yeni bağımlılık/bakım | ~ bir modül + bir sözleşme JSON'u |
| Rollback | Zor (dış durum) | Alanlar opsiyonel; silinirse `recorded` olur |

Not: repoda ve hafızada "FacadeCode"un tanımı bulunamadı. A seçeneğini genel "dış orkestratör" olarak değerlendirdim; FacadeCode farklı bir şeyse (ör. hazır kütüphane) lütfen belirtin, tablo güncellenir.

## 4. Windows güvenliği

- Kimlik = PID + OS süreç oluşturma zamanı jetonu (`GetProcessTimes`); komut satırı/cwd okunmaz.
- Hiçbir yeni süreç/terminal API'si bu ADR ile gelmez; mevcut `desktop_terminal` yolu değişmez.
- Yol kontrolleri `cap-std` nofollow (inventory'deki gibi); worktree HEAD okuma `git` salt okunur.
- Handoff metni yalnız yerel `state_dir`'e yazılır; kontrol karakteri reddi (bugünkü kural).

## 5. Maliyet

Yeni crate yok. Tahmin: türetilmiş "ownership" alanı + preview genişletmesi ≈ 400–600 satır Rust, 1 sözleşme JSON'u, küçük UI satırı (mevcut Agent Manager ekranında). Ölçülmüş performans bütçesi: inventory bounded kalır (mevcut sınırlar), ek I/O yalnız worktree HEAD okuma (`git rev-parse`, satır başına en fazla 1, yalnız preview'da).

## 6. Rollback

Tüm yeni alanlar `serde(default)` opsiyonel; PR geri alınınca eski kayıtlar okunur. Oluşturulmuş handoff hedef satırı zararsızdır (kaynak korunur, `ended_at` elle silinebilir).

## 7. Uygulama dilimleri (ADR kabulünden sonra, ayrı PR'lar)

1. **E1** · `ownership` türetimi (live/recorded/unknown + stale) inventory'ye; salt okunur; #103 main'e girdikten sonra.
2. **E2** · handoff preview'a worktree HEAD + checkpoint stale; mevcut `handoff_create` Claude→Claude/Copilot'a genelleme.
3. **E3** · UI: Agent Manager satırında "devret" akışı (onay kutusu, preview), CLI/MCP/HTTP parity.
4. Süreç durdurma/başlatma, event→oturum uyandırma otomasyonu: **bu ADR'nin dışında**, ayrı karar.

## 8. Açık sorular (Ted/Lülülü)

1. FacadeCode tam olarak ne? (§3)
2. Sahip `unknown` iken "zorla devir" hiç olmasın mı (önerilen: olmasın)?
3. Claude→Copilot yönü de E2'ye dahil mi, yoksa yalnız bugünkü Copilot→Claude + Claude→Claude mı?
4. E1, #103 main'e girmeden başlamasın; onay?
