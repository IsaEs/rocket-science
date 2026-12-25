# Otonom workflow motoru: 5 katmanlı mimari (taslak)

Hedef: tetiklenen, bağlamı toplayan, kararı veren, taslağı üreten ve yalnızca
kritik noktada onay isteyen tek bir motor. Parçalar bugün ted içinde var
(workflow.rs, review_task.rs, prs.rs DraftStore, daemon.rs zamanlayıcıları);
eksik olan, hepsini tek bir iş akışı çatısı altında birleştiren bağdır.

Temel kural: **ted modeli kendisi çağırmaz.** Karar/taslak üretimi `[agent]`
başlatıcısıyla harici ajana (claude CLI) verilir; ted durumu, doğrulamayı ve
onay kapısını tutar. Yan etkili her adım (yazma) onay kapısından geçer.

## Katmanlar

### 1. Tetikleyici (Trigger)
Ne zaman başlar? Bugün yalnızca `cli`. Eklenecekler:
- `schedule` (cron benzeri, daemon zamanlayıcısı; mevcut `scheduler`/`gate_loop`
  deseni, 08:00-17:00 sınırına saygılı)
- `event` (yoklama tabanlı: yeni PR atandı, Jira durumu değişti, deploy bitti;
  daemon'daki jenkins_watcher/deployer desenindeki gibi `since` imleci tutar)
- `manual` (UI düğmesi)
Her tetik bir **run** üretir; aynı olay için tekrar tetiği önlemek için
`dedupe_key` (ör. `pr:PROJ/repo/42@<head>`) kullanılır.

### 2. Bağlam (Context)
Salt okunur adımlar DAG olarak çalışır (bugünkü `workflow.rs`): `radar` okuma
eylemleri, `git-diff`, JSON Pointer ile çıktı bağlama. Ek: sonuçları run
klasörüne `context/` altında dosya olarak yazmak (boyut sınırı + kırpma
bayrağı), böylece ajan ve insan aynı kanıtı görür. Bu katman yan etkisizdir;
radar `capabilities` ile salt okunur olduğu doğrulanır.

### 3. Karar (Decide)
İki tür adım, ikisi de tipli ve denetlenebilir:
- **Kural** (deterministik): `pr_gate`/`pr_policy` benzeri ilk-eşleşen-kazanır
  kuralları; çıktı `{route: auto|draft|ask|skip, reason}`.
- **Ajan** (`agent` eylemi): TASK.md + input.json hazırlanır, `[agent]` ile
  claude başlatılır, ajan `result.json` yazar; ted şemayı doğrular
  (`review_task::check_result` deseni). Geçersizse run `waiting`te kalır.
Karar çıktısı yalnızca `route` ve gerekçe taşır; sonraki adımlar bu rotaya göre
dallanır (`when = "${steps.decide.route} == draft"` tipi basit koşul).

### 4. Taslak (Draft)
Ajan sonucu doğrudan yan etki yapmaz; `DraftStore` taslağı olur (PR yorumu,
Jira yorumu, worklog satırı, deploy isteği). Taslak her zaman geri alınabilir,
düzenlenebilir ve kaynağını (run id, ajan oturumu) taşır.

### 5. Onay ve Eylem (Gate + Act)
Tek yazma kapısı. Her eylem bir **risk sınıfı** taşır:
- `safe` (otomatik): etiket/yorum taslağı kaydı, bildirim
- `confirm` (insan onayı): PR yorumu yayını, approve, Jira yorumu, deploy
- `never`: merge, decline, prod değişikliği (motor bunları hiç yapmaz)
Onay UI kartı/bildirim ve `ted workflow approve <run>` ile verilir. Otomatik
onay yalnızca kullanıcının tanımladığı `[pr_gate]` benzeri kurallarla olur.
Her eylem `--dry-run` destekler; yürütme idempotenttir (aynı run iki kez
yayınlamaz).

## Dikey kesit: Run durum makinesi
`triggered → collecting → deciding → drafting → awaiting_approval → acting →
done` (+ `failed`, `skipped`). Durum `<state_dir>/runs/<id>/state.json` ve
`events.jsonl` içinde; daemon yeniden başlasa da devam eder. Her geçiş olay
günlüğüne yazılır (kim, ne zaman, neden), böylece "ajan neden böyle yaptı"
sorusu cevaplanır.

## Güvenlik ilkeleri
1. Yazma yalnızca katman 5'ten; katman 2-4 salt okunur/taslak.
2. Adım başına zaman aşımı, run başına bütçe (ajan çağrısı sayısı) sınırı.
3. Aynı kaynak için tek aktif run (kilit); başarısızlıkta otomatik tekrar yok,
   yalnızca sınırlı geri çekilmeyle bir deneme.
4. Gizli bilgi workflow dosyasında tutulmaz (env adı referansı).
5. Her şey genel kalır: servis/host/proje anahtarı yapılandırılabilir.

## Mevcut koddan yeniden kullanım
| Katman | Hazır parça |
|---|---|
| Tetikleyici | daemon `scheduler`, `gate_loop`, `jenkins_watcher` |
| Bağlam | workflow.rs DAG, radar_bridge, git_diff |
| Karar | pr_policy/pr_gate kuralları, review_task `check_result` |
| Taslak | prs `DraftStore`, review_task/triage/work run klasörleri |
| Onay/Eylem | prs `publish`/`approve`, MCP `confirmed` bayrağı |

## Uygulama sırası (öneri)
1. Run deposu + durum makinesi (`runs/`), mevcut `workflow run` bunu yazar.
2. `agent` eylemi: review_task'taki prepare/submit akışını genel hale getir.
3. `when` koşulu + `route` kararı.
4. Onay kapısı ve risk sınıfları; `publish`/`approve` eylemleri.
5. `schedule`/`event` tetikleyicileri (daemon) + UI kartı.
İlk uçtan uca örnek: "PR atandı → diff+Jira bağlamı → ajan review taslağı →
onay → yorum yayını" (review-draft işi bu yolun ilk parçası).
