# Otonom workflow motoru: 5 katmanlı mimari

Hedef: tetiklenen, bağlamı toplayan, kararı veren, taslağı üreten ve yalnızca
kritik noktada onay isteyen tek bir motor. Parçalar bugün ted içinde var
(`workflow.rs` DAG + JSON Pointer bağlama, `review_task.rs` dosya tabanlı ajan
görevi, `prs.rs` DraftStore, `pr_policy.rs`/`pr_gate.rs` kurallar, `daemon.rs`
zamanlayıcılar, `agent_run.rs` ajan başlatıcı); eksik olan bunları tek çatıda
birleştiren bağdır.

Ted'in tasarımı esas alınmıştır. Koda karşı kontrol edilip değişen yerler
"Koda göre düzeltmeler" bölümünde.

## 1. Tetikleyici (Triggers)
Bugün yalnızca `type = "cli"`. Eklenecekler:
- `schedule`: daemon'daki 30 sn'lik `TICK` döngüsüne bağlanır
  (`interval_seconds` veya `at = "08:45"`; mesai dışında çalışmaz).
- `event`: polling + durum farkı (hash). Aynı PR/hata için yalnızca değişince
  tetikler. Kaynaklar: `bitbucket.pr.assigned_or_updated`, `jira.assigned`,
  `graylog.error_spike`, `pist.service_crashed`. Olay `${event.*}` olarak adımlara
  girer.
- `manual` / `webhook`: UI düğmesi ve yerel HTTP isteği. Daemon zaten
  `127.0.0.1:7878` üzerinde yalnızca loopback + `X-Ted-Token` ile kabul eder;
  pist, tokeni `daemon.url` dosyasından okuyup `POST /api/workflow/trigger`
  atar.

## 2. Karar ve politika kapısı (deterministik)
Her olayda ajan çağrılmaz.
1. Salt okunur toplama (radar `ReadRequest` adımları: Jira, PR, diff, build, Sonar).
2. `policy` adımı (`pr_policy.rs` genelleştirilir) şu kararlardan birini verir:
   - `skip`: draft PR, yalnızca versiyon artırımı, kendi PR'ın
   - `auto`: yalnızca dokümantasyon/test değişti ve build yeşil
   - `review`: değişiklik eşiği aşıldı veya `config_file_pattern` eşleşti → ajan
   Kurallar ilk-eşleşen-kazanır, `ted.toml`/politika dosyasında yapılandırılır.
3. `when = "${steps.gate./decision} == 'review'"` koşulu sonraki adımı açar;
   koşul sağlanmazsa adım `skipped` olur.

## 3. Ajan adımı (headless)
`action = { type = "agent", ... }`: önceki adım çıktıları (jira, diff,
confluence, geçmiş review'lar) bir bağlam paketi olarak run klasörüne yazılır
(`input.json` + şablondan üretilmiş `TASK.md`, bugünkü `review_task` deseni).
Mevcut `[agent]` başlatıcısı ajanı arka planda çalıştırır; ajan sabit şemada
`result.json` yazar, ted şemayı doğrular (geçersizse run `waiting`te kalır).
Şema (örnek `pr_findings`):
```json
{ "summary": "...", "risk_level": "low|medium|high",
  "findings": [{ "file": "...", "line": 42, "severity": "warn", "comment": "..." }],
  "suggested_action": "comment_only|approve|none", "jira_reply_draft": "..." }
```
Güvenlik: PR/Jira metni güvenilmeyen girdidir. Ajan **yazma yetkisiz**
çalışır (yalnızca run klasörünü okur, `result.json` yazar; radar/ted yazma
komutları ve MCP yazma araçları verilmez). Dış dünyaya yazan tek yer katman 4.

İdempotensi: anahtar `(workflow_id, entity_id, source_sha)`; aynı anahtar için
başarılı veya atlanmış bir run varsa ikinci kez çalışmaz. Yalnızca `failed`
olan run yeniden denenebilir.

## 4. Güvenlik sınırı: onay kuyruğu (human-in-the-loop)
Dış dünyaya yazan her eylem (`WriteRequest`: Bitbucket yorumu, PR onayı, Jira
geçişi, worklog) üç moddan biriyle işaretlenir:

| Mod | Davranış | Örnek |
|---|---|---|
| `draft` (varsayılan) | Çıktı `<state_dir>/queue/` içine yazılır, bildirim gider. UI'da Gönder/Düzenle/Sil denmeden hiçbir şey yazılmaz. | PR review yorumları, Jira açıklaması, riskli geçişler |
| `auto_with_undo` | Eylem yapılır, bildirimle 5 dk geri alma sunulur. **Yalnızca gerçekten geri alınabilen eylemlerde** (bkz. aşağı). | PR yorumu etiketi, geri alınabilir Jira geçişi |
| `auto_safe` | Sessiz, yerel/salt okunur. | pist worktree hazırlama, sabah özeti |

Kullanıcının zaten yapılandırdığı kurallar modun yerine geçer: `[pr_gate]`
kuralı eşleşirse approve, `[deploy]` kuralları uygunsa deploy ve worklog
`auto_send` aynen otomatik çalışmaya devam eder (workflow bunları çağırırsa
mevcut kuralları kullanır). Kuralı olmayan eylem `draft` kalır.
Merge ve decline motorda yoktur.

## 5. Uçtan uca örnek: `pr-twin-review`
Bkz. `ted/docs/examples/pr-twin.toml`. Akış: PR olayı → pr/diff/jira okuma →
`policy` kapısı → (`review` ise) `agent` → `enqueue_approval`. Hiçbir adım dış
sisteme yazmaz; yorumlar kuyruğa düşer, bildirim gelir, sen onaylarsın.

## İki tasarımın karşılaştırması ve seçilenler
Ben (A) ve Ted (B) tasarımlarının güçlü/zayıf yanları ve birleşik tasarımdaki karar:

| Konu | A (benim ilk taslak) | B (Ted) | Karar |
|---|---|---|---|
| Tetikleyici | schedule/event/manual, `dedupe_key` | Aynı + somut kaynaklar, diff/hash, pist webhook | B'nin kaynakları + A'nın tek `dedupe_key` modeli; webhook token ister |
| Karar | kural veya ajan, `route` | `policy` kapısı: skip/auto/review, `when` koşulu | B: ajan yalnızca `review`'da; kural motoru ilk-eşleşen-kazanır (pr_gate ile aynı) |
| Ajan | dosya tabanlı, ted modeli çağırmaz | headless, JSON şema, `claude -p` | İkisi: dosya tabanlı run klasörü + headless başlatıcı + şema doğrulama, ajan yazma yetkisiz (B'de eksikti) |
| Onay | safe/confirm/never sınıfı | draft/auto_with_undo/auto_safe | B'nin 3 modu (daha sezgisel); A'dan `never` (merge/decline) ve "kullanıcı kuralı onayın yerini tutar" korunur |
| Geri alma | yoktu | 5 dk undo | B, ama yalnızca radar'da geri alma komutu olan eylemlerde (`bb comment-pr` ↔ `delete-pr-comment`); approve/worklog/Jira yorumu geri alınamaz |
| İdempotensi | aktif run başına | (workflow, entity, commit sha) | B'nin anahtarı; yalnızca `failed` yeniden denenir |
| Durum | run durum makinesi, olay günlüğü | `.ted/runs`, `.ted/queue` | A'nın makinesi + B'nin kuyruğu; ikisi de mevcut `state_dir` altında |
| Somut örnek | yoktu | `pr-twin.toml` | B; `extract` adımı eklendi (view-pr'da `issue_key` yok) |

## Run deposu
`<state_dir>/runs/<id>/{state.json,events.jsonl}` (ted'in diğer durum
klasörleriyle aynı yerde, `.ted/` kullanılmaz). Durumlar: `triggered →
collecting → deciding → drafting → awaiting_approval → acting → done`
(+ `failed`, `skipped`). Kuyruk: `<state_dir>/queue/<id>.json`.

## Koda göre düzeltmeler
- `agent.rs` yok; ajan başlatıcı `agent_run.rs` ve `[agent] command` (ör.
  `["claude","-p","..."]`) üzerinden çalışır, interaktif terminal veya arka plan.
  `prs.review_command` PR #15'te kaldırıldı; yerine `review_task` dosya akışı
  var, workflow `agent` adımı bunu genelleştirir.
- `view-pr` çıktısında `issue_key` alanı yok; ted anahtarı PR başlığı/dal
  adından yapılandırılabilir regex ile çıkarır (`prs::item`). Örnekte bunun için
  `extract` adımı var.
- radar komutları gerçek adlarıyla: `bb view-pr|diff --project --repo --pr`,
  `jira view KEY`; yazma: `bb comment-pr`, `bb approve`, `jira comment`,
  `jira transition`, `jira worklog-add`, `tempo worklog-add`.
- `auto_with_undo` yalnızca geri alma komutu olanlarda geçerli:
  `bb comment-pr` ↔ `bb delete-pr-comment`, Jira geçişi ↔ ters geçiş.
  `bb approve`, `jira comment`, `worklog-add` için radar'da geri alma yok;
  bunlar `draft` veya (kural varsa) kural otomasyonu olur.
- Run/kuyruk `.ted/` yerine mevcut `state_dir` altında.
- Webhook: daemon token ister; pist tokeni `daemon.url`'den alır.

## Uygulama sırası
1. Run deposu + idempotensi anahtarı (`workflow_run.rs`) ✔ bu dalda
2. `${event.*}` bağlama, `when` koşulu, `extract` ve `policy` adımları
3. `agent` adımı (review_task genelleştirme) + `enqueue_approval` ve kuyruk
4. Onay UI'ı/bildirim, `auto_with_undo` (geri alınabilir eylemler)
5. `schedule`/`event`/`webhook` tetikleyicileri (daemon)
