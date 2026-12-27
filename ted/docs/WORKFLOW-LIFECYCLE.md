# Yapılandırılmış workflow: ortak yaşam döngüsü

UI, CLI ve MCP aynı yapılandırılmış workflow kataloğunu ve denetimli Runner
işlemlerini kullanır. Dosya yolu veya generic shell komutu bir MCP girdisi
değildir. Aktif ayarda [workflows] runner = true gerekir; kapalıyken liste ve
durum okumaları mümkündür ama başlatma/devam ettirme reddedilir.

CLI örnekleri (sentetik workflow/trigger kimliklerini kendi ayarınızla değiştirin):

    ted workflow triggers --config ted.toml
    ted workflow list --config ted.toml
    ted workflow status <run-id> --config ted.toml
    ted workflow start --config ted.toml --workflow pr-twin --trigger ui.review --inputs in.json --yes
    ted workflow resume <run-id> --config ted.toml --yes
    ted workflow abandon <run-id> --config ted.toml --yes

MCP: ted_workflow_triggers/list/status/start/resume/abandon. Start tam workflow ID'si,
manual trigger, JSON girdileri ve kullanıcının açık onayı (confirmed) ister.
`confirmed` / `--yes` çağıranın beyanıdır; insan onayını kanıtlamaz. Ajan
başlatmadan veya devam ettirmeden önce kişiden açık onay almalıdır.
Aynı adı taşıyan birden fazla manual trigger yalnız seçilen workflow'u çalıştırır;
workflow ID'si katalogda iki kez tanımlanmışsa ikisi de reddedilir. Kimliksiz
HTTP istekleri yalnız yapılandırılmış event aboneliklerine iletilir (Pist
olayları gibi); manual/cron/CLI trigger fan-out yoktur. Tekrar start aynı idempotency key için
mevcut run'ı döndürür, kendiliğinden devam ettirmez.

CLI/MCP agent işi için kalıcı run ve TASK.md hazırlayabilir; durum deciding ise
ajanın sonucu bekleniyor, iş tamamlanmış değildir. Otomatik provider süreci
yalnız yetkili masaüstü daemon'ının [workflows] start_agent ayarıyla başlatılır.
Daemon kapalıysa ajan görevi elle tamamlanabilir, sonra onaylı resume yapılabilir.
Onay adımları aynı kalıcı kuyruğa yazılır: manuel start/resume hiçbir onay
göndermez; açık auto_with_undo yapılandırması varsa mevcut daemon politikası
sonraki zamanında çalışabilir. Workflow'u başlatmadan önce bu politikayı
inceleyin. Approval queue ve exact preview kuralları ayrıdır.

Daemon tick, event işleme/start/resume/abandon aynı state_dir üzerinde süreçler
arası kilitle sıralanır. Meşgulse manuel çağrı açık busy hatası verir.
Pist HTTP event teslimi ayrı kısa bir yerel inbox kilidiyle kalıcı kuyruğa
yazılır ve **202 queued** döner; bu workflow'un tamamlandığı anlamına gelmez.
Aynı canonical JSON event kimliği tekrar gelirse aynı receipt döner.
Daemon tick yavaş olsa veya yeniden başlasa da kabul edilmiş pending kayıt
saklanır. Kabul anındaki workflow kimlikleri, revision ve dedupe key sabittir;
tanım değişmişse blocked receipt oluşur, yeni tanım otomatik çalışmaz.
Halihazırda Failed/Abandoned dahil aynı key'e ait bir run varsa yeniden
çalıştırılmaz. Hata veya belirsiz dış yazı tekrar gönderilmez.
Inbox en fazla 128 pending, kayıt başına 128 KiB, 20 hedef ve toplam 8192
pending/receipt kimliği tutar. Kapasite dolu, daemon kapalı veya inbox kilidi
2 saniyede açılamazsa event kabul edilmez; kayıpsız taşıma garantisi yoktur.
Receipt kimlikleri sessizce silinmez (silmek dedupe kanıtını kaldırır).
`<state_dir>/workflow-events/{pending,receipts}/<event-id>.json` kayıtları ve
Output hata kanalı inceleme içindir. Run yeni oluşturulurken workflow dosyası, aynı
dizindeki çözülen prompt_template metni ve review/policy config fingerprint'i
saklanır. Tüm orijinal JSON girdilerinin de hash'i korunur. Aynı run yalnız kayıtlı girdileriyle, aynı tanım değiştirilmemişse
resume edilir. Başka workflow dosyası, değişmiş tanım, farklı review/policy ayarı
veya kimliği belirsiz legacy bekleyen run güvenli şekilde reddedilir. Eski
run/approval dosyaları silinmez ve status/list ile incelenebilir.

## Güvenli recovery

Stale veya legacy unbound **Deciding** run için önce dış ajanı durdurup
Jira/Bitbucket'ta yaptığı olası bağımsız işleri kontrol edin; abandon provider
sürecini sonlandırmaz, TED dışındaki ajan davranışını kanıtlayamaz.
`workflow abandon <run-id> --config ted.toml --yes` /
`ted_workflow_abandon(run, confirmed=true)` /
`POST /api/workflow-runs/{id}/abandon {"confirmed":true}` yalnız eski tanımda
kalmış pre-action run'ı kapatır. Aynı runner ve approval claim altında olay
geçmişi pre-action ise, bağlı (pending, sent, rejected veya uncertain dahil)
hiçbir approval yoksa ve bilinen TED ajanı running değilse `abandoned` final
durumuna geçer. Dosyalar ve geç gelen sonuçlar saklanır, eski run tekrar
işlenmez. Sonra aynı key için ayrı, açık onaylı **manual start** yeni run
oluşturabilir. Event/schedule tetikleri bu key'i otomatik tekrar açmaz.
Geçmiş/approval kaydı bozuk veya mevcut run sonradan dış yazı yapmış olabilir
ise recovery reddedilir; uzaktan mutabakat gerekir.

## Önceki CLI kullanımının sınırı

- workflow validate <dosya> ve read-only CLI trigger içeren standalone workflow
  run <dosya> (ör. context.example.toml) eskisi gibi çalışır.
- Agent/enqueue_approval içeren doğrudan dosya tabanlı workflow run artık
  configured runner kapalıyken veya ayrı dosyadan kalıcı run başlatmak için
  kullanılamaz. Dosyayı ayarlı workflow dizinine koyun, manual trigger tanımlayın,
  runner ayarını açın ve yukarıdaki start komutunu kullanın.
- Eski resume <run> <dosya> sözdiziminde dosya yalnız birebir kayıtlı configured
  dosyayı tanımlıyorsa kabul edilir ve --yes gerekir. Önceki sürümden kalan
  tanım fingerprint'i olmayan bekleyen run otomatik olarak yeni bir tanıma
  bağlanmaz. Orijinal input/result/approval kayıtlarını inceleyip yalnız
  yukarıdaki güvenli abandon şartlarını sağlıyorsa ayrı manual start yapın.
- Yeni MCP/CLI üzerinde otomatik agent launch ya da keyfi event gönderimi
  yapılmaz. Kullanıcının manuel trigger, run ve approval kapsamı ayrıdır.

İlk operasyon manifesti: contracts/workflow-lifecycle.json. Gerçek üç giriş
noktasını geçici sentetik Radar/Jira/Bitbucket fixture üzerinden sınayan
workflow_parity integration testleri, negatif durumlarda sıfır dış yazı ve
tekil run/approval kanıtı sağlar.
