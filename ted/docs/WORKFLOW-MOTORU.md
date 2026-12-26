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
Ajanın yazdığı Jira cevabı geri alınamadığı için adımın modu ne olursa olsun
her zaman `draft` olarak kuyruğa girer; onay ekranından gönderilmeden gitmez.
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

## Hafıza: gerçek review reflekslerini taklit
Ajan adımı çalışmadan önce `TASK.md`'ye iki şey eklenir (`review_memory.rs`):
- `<state_dir>/review-memory/checklist.md`: senin yazdığın kontrol listesi (isteğe bağlı)
- son 12 yayınlanan yorum, ajanın yazdığı ve senin gönderdiğin metinle birlikte
Önemli bulgu: PR ekranı taslakları düzenlenince üzerine yazıyordu, yani ajanın
özgün metni kayboluyordu. Artık ajan sonucu kaydedilirken özgün metin
`review-memory/originals/` altına ayrıca yazılır; taslaklar yayınlandığında her
biri `as_is` (aynen), `edited` (düzenlenmiş) veya `added` (sen yazdın) olarak
`feedback.jsonl`'e eklenir. Yayınlanmayan taslaklar kaydedilmez (sonra
yayınlanabilir). Örnekler bu kayıttan gelir; kayıt şimdiden birikmeye başlar.

## Kullanım
```toml
# ted.toml
[workflows]
directory = "workflows"
runner = true        # daemon event/schedule tetikleyicilerini çalıştırır
start_agent = false  # true: [agent] command bekleyen ajan adımı için başlatılır
```
- Yapılandırılmış agent/enqueue_approval akışları için manual trigger tanımlayın ve
  `ted workflow start --config ted.toml --workflow <id> --trigger <ad> --inputs in.json --yes` kullanın.
- `ted workflow resume <run> --config ted.toml --yes`: result.json yazıldıktan sonra,
  aynı yapılandırılmış workflow ve kayıtlı girdilerle devam. Eski dosya temelli
  çalıştırma yalnız read-only CLI trigger örneklerinde kalır.
- [Ortak UI/CLI/MCP lifecycle ve eski CLI geçişi](WORKFLOW-LIFECYCLE.md).
- Onay kuyruğu (UI/CLI/MCP sözleşmesi: [approval-queue-contract.json](approval-queue-contract.json)).
  Daemon: `GET /api/approvals`, `GET /api/approvals/{id}`,
  `POST /api/approvals/{id}/edit|approve|reject`, `GET /api/workflow-runs`.
  CLI örneği (aynı config ve çalışma diziniyle):

  ```powershell
  ted approvals --config ted.toml --cwd . list
  ted approvals --config ted.toml --cwd . show APPROVAL_ID
  # show'daki expected değerini tam olarak kopyala; approval.snapshot alanı değil.
  # İsteğe bağlı yerel edit: patch.json = {"drafts":[{"index":0,"text":"Yeni yorum"}]}
  # Jira için patch.json = {"text":"Yeni Jira yorumu"}
  ted approvals --config ted.toml --cwd . edit APPROVAL_ID --expected TOKEN_FROM_SHOW --patch-file patch.json
  ted approvals --config ted.toml --cwd . show APPROVAL_ID
  # Yeniden gösterilen metni/head'i kontrol edip açıkça onayladıktan sonra:
  ted approvals --config ted.toml --cwd . approve APPROVAL_ID --expected NEW_TOKEN --yes
  ted approvals --config ted.toml --cwd . reject APPROVAL_ID
  ```

  MCP: `ted_approvals_list`, `ted_approvals_show(id)`,
  `ted_approvals_edit(id, expected, text/drafts)`, `ted_approvals_reject(id)`,
  `ted_approvals_approve(id, expected, confirmed)`. Gönderim için
  `confirmed=true` ve **show** çıktısındaki `expected` zorunludur.
  HTTP approve gövdesi de `{"expected":"...","confirmed":true}` olmalıdır.
  Eksik/eski token veya onay gönderim yapmaz. `expected=null` olduğunda
  `blocked_reason` oku; kartı gönderme/düzenleme, gerekirse reddet.
  `--yes`/`confirmed` çağıranın beyanıdır, gerçek insan onayının kriptografik
  kanıtı değildir. Ajan, exact preview'u kişiye gösterip açık onayını almalıdır.
  Her PR yorumu başarılı Radar cevabı sonrası atomik published kaydı ve ayrı
  kart receipt'i ile işaretlenir. Sonraki head/read hatası önceki doğrulanmış
  yorumları belirsiz yapmaz; kısmi kart tekrar gönderilemez.
  Radar subprocess hatası typed, doğrulanmış "yazı gerçekleşmedi" kanıtı
  taşımadığından stderr'deki HTTP 4xx dahil yazı hataları belirsiz kabul edilir.
  Uzak Jira/Bitbucket'ı kontrol edip kartı reddet; otomatik yeniden gönderim yok.
  Bitbucket yorum uç noktası exact head için koşullu yazı desteklemediğinden
  son head kontrolü ile yorum arasında kalan uzak yarış tamamen giderilemez.
  Workflow enqueue kısa lokal kilit çakışmasında en fazla 2 saniye bekler,
  kilit açılmazsa açık hata verir; bekleme sırasında diğer kilidi tutmaz.
- Agent adımı `<state_dir>/runs/<id>/steps/<adım>.d/{input.json,TASK.md,result.json}`
  kullanır; geçersiz sonuç `result.rejected.json` + `REJECTED.txt` olarak ayrılır.

## Durum
Yapıldı: run deposu ve idempotensi, `event`/`schedule`/`manual` tipleri ve
`${event.*}`, `when`, `extract`, `policy`, `agent`, `enqueue_approval`,
onay kuyruğu, **Onaylar** ekranı (UI), daemon çalıştırıcı
(`bitbucket.pr.assigned_or_updated` ve `schedule`), yerel tetik ucu
(`POST /api/workflow/trigger {trigger, inputs}`, token ister; pist veya UI
`pist.service_crashed` gibi bir adı bununla tetikler), CLI ve API, hafıza kaydı.

Modlar:
- `draft` (varsayılan): sen gönderene kadar bekler.
- `auto_with_undo`: `hold_seconds` (varsayılan 300, 30-3600) sonra runner kendisi
  gönderir; o zamana kadar Onaylar ekranından **İptal et**. Geri alma komutu
  olmayan eylemler (onay, worklog, Jira yorumu) için "gönder, sonra geri al"
  yerine "beklet, sonra gönder" kullanılır. Yalnızca runner açıkken gönderir.
- `auto_safe`: ayrı bir mod değil; yalnızca yerel/salt okunur adımlar
  (okuma, `extract`, `policy`, `agent` hazırlığı) zaten onaysız çalışır.

Eklendi (ikinci tur):
- `policy` adımı `pr = "${steps.pr./pull_request}"` (+ `diff`, `comments`) ile ted.toml'daki
  `[pr_gate]` kurallarını kullanır (aynı ilk-eşleşen-kazanır kurallar). Çıktı
  `skip | auto | review | blocked`.
- Ajanın `jira_reply_draft`'ı `jira_issue = "${steps.issue./match}"` verilince ayrı bir
  `jira_comment` onayı olur (Onaylar ekranında görünür, `radar jira comment` ile gider).
- Olay kaynakları `jira.assigned` (trigger `query` = JQL) ve `graylog.error_spike`
  (`query`, `threshold`, `range_seconds`, `environment`, `stream_id`). Varsayılan kapalı:
  `[workflows] event_sources` listesine eklenmeden yoklanmaz.
- pist: `pist.toml`'a `[ted] url_file = ".../daemon.url"` yazılırsa servis beklenmedik
  kapanınca ted'e `pist.service_crashed` tetiği gider (yalnız 127.0.0.1, token ile).
  Workflow tarafında `[[triggers]] type = "event" source = "pist.service_crashed"`.

Eklendi (üçüncü tur):
- Onaylar ekranında **Düzenle**: bekleyen bir PR incelemesinin taslak yorumları (metin değiştir
  / sil) ya da Jira yorumunun metni gönderilmeden önce düzenlenir
  (`POST /api/approvals/{id}/edit`). Gönderilmiş taslaklara dokunulmaz; son taslak silinemez
  (onu **Reddet** ile bırak). Düzenlenen metin hafızaya "düzenlendi" olarak girer.
- Onaylar ekranının üstünde **Elle başlat**: `type = "manual"` tetikleyicisi olan
  workflow'lar için düğme + girdi JSON'u (`GET /api/workflow/triggers`,
  `POST /api/workflow/trigger`).
- Gönderim radar'a ulaşamazsa (ör. PR diff okunamadı) onay kartı **Hata** olarak kalır ve
  hata metni kartta görünür. Sadece dışarıya yazmaya hiç başlanmadığı kesin
  ise ve yeniden okunan önizleme hâlâ geçerliyse yeni açık onayla gönderilebilir.

Güvenlik düzeltmeleri (review sonrası):
- Her onay kartı gönderilecek şeyin parmak izini saklar (v2: kart kimliği,
  hedef, PR head'i, sıralı taslaklar ve yayın durumları, ya da Jira issue + metin
  ve gönderim modu). CLI/UI/MCP aynı `show` önizlemesini ve 64 haneli
  `expected` parmak izini kullanır. Gönderim yalnız o parmak izi hâlâ aynıysa olur;
  taslaklar başka yerden değiştiyse ya da kullanıcının gördüğü parmak izi eskiyse **hiçbir
  şey yazılmaz**. Düzenleme yeni parmak izi üretir; otomatik bekleyen kart
  düzenlenince `draft` olur ve yeniden açık onay ister. Eski 32 haneli,
  geçerli mühürlü kartlar yalnız manuel yeni preview ile kullanılabilir; artık
  otomatik gönderilmez. Mühürsüz ya da dışarıdan değiştirilmiş kart reddedilip
  yeni inceleme hazırlanmalıdır.
- Gönderim önce kartı kalıcı olarak `sending` durumuna alır (tek seferde bir gönderim /
  düzenleme / reddetme). Gönderirken PR'ın güncel commit'i kartın head'inden farklıysa
  `Hata` olur, başka yorum yazılmaz. Her yorumdan önce yeni head denetimi
  yapılır; Bitbucket yorum endpoint'i atomik head precondition sunmadığı için
  remote head'in kontrol ile yazma arasındaki değişimi tamamen engellenemez.
  Belirsiz write/network/timeout sonucunda **hiçbir yüzey bu kartı yeniden göndermez**.
  İlk hatada kalan yorumlar durur. Bitbucket/Jira'da uzlaşma yap, kartı reddet
  ve yalnız gerçekten eksik kalanlar için yeni inceleme/yorum taslağı hazırla.
  Başka yerden değiştirilmiş taslaklar eski kartla yeniden mühürlenemez.
- Bir run'ın birden fazla kartı varsa run ancak hepsi bitince `Done` (en az biri gitti) ya da
  `Skipped` (hepsi reddedildi) olur.
- "Elle başlat" seçilen workflow'u adıyla gönderir; yalnız o çalışır. pist/olay tetiklerinde
  aynı ada bakan tüm workflow'lar çalışmaya devam eder.
- pist'in tetik isteği ted'in kontrolünü geçmek için loopback `Origin` başlığı da yollar
  (kontrol gevşetilmedi). Graylog olayı mesaj metnini artık hiç saklamaz (kesmek maskeleme
  değildir); yalnız sorgu, sayı ve pencere.
- Agent bekleyen bir run devam ederken de `review-draft` adımı için aynı bağlam kullanılır.

Henüz yok: `auto_with_undo` olmayan eylemler için başka mod, başka olay kaynakları.
