# TED: genel mimari ve geçiş planı

## Amaç ve sınırlar

TED, farklı çalışma akışlarını kullanıcı adına otomatikleştirmeye yönelik,
genel amaçlı bir Rust CLI ve orkestrasyon çekirdeğidir. Kalıcı daemon ve web
arayüzü isteğe bağlı çalışma biçimleridir. Bu belge hedef mimariyi anlatır;
uygulanmış yetenekler için [README](../README.md) esas alınmalıdır.

- **TED:** workflow, tetikleyici, durum, onay, diff ve ajan orkestrasyonu.
- **Radar:** dış sistemlere erişim ve aksiyonlar için ayrı araç; TED doğrudan
  sisteme özel API istemcileri içermemelidir.
- **Copilot ve Claude:** ajan görevlerinin çalıştırılması; TED kendi model
  motorunu yazmak yerine sağlayıcıların kendi agent/skill mekanizmalarını ve
  CLI adapterlerini kullanmalıdır.
- **Dış yapılandırma:** workflow ve JS extension yapılandırmaları yeniden
  derleme gerektirmeden eklenebilir ve düzenlenebilir olmalıdır. Agent ve skill
  tanımları TED projesi tarafından sahiplenilmez veya yönetilmez.

TED'in dağıtım hedefi tek binary'dir: Windows'ta `ted.exe`. Radar ve
Copilot/Claude CLI'ları ayrı, kullanıcı tarafından sağlanan araçlardır.
Dağıtım için eski projeye bağımlılık olmayacaktır; geçiş analizleri uygulama
bağımlılığı değildir. Hiçbir mevcut klasörün silinmesi bu hedefin önkoşulu
değildir.

Çekirdek ve örnekleri belirli bir kurum, kullanıcı veya çalışma alanına
bağlanmamalıdır. Şirkete özel URL, repo/branch adı, issue anahtarı, kimlik,
iş kuralı, prompt, veri ve credential yalnız ayrı, özel yapılandırmalarda
tutulmalıdır. Test fixture'ları ve örnekler sentetik olmalıdır. Bu kural
belgeler, loglar ve yayınlanacak artefaktlar için de geçerlidir; yayın öncesi
ayrı bir içerik ve gizli bilgi kontrolü yapılmalıdır.

## Hedef mimari

```text
ted/
  src/
    cli/             komutlar
    daemon/          isteğe bağlı zamanlayıcı, kuyruk ve recovery
    web/             isteğe bağlı yerel sunucu ve extension sınırı
    workflow/        şema, doğrulama, DAG ve executor
    radar_bridge/    süreç ve türlenmiş adaptörler
    review/          bağlam, diff, bulgular ve taslak
    git/             yerel repo ve merge-base
    state/           kalıcı çalışma, onay ve audit
    agent_provider/  Copilot ve Claude CLI adapterleri
  tests/
```

Bu ağaç hedefi gösterir; mevcut iskelet bu modüllerin tamamını içermez. CLI,
workflow'u doğrudan veya isteğe bağlı daemon üzerinden başlatabilir. Daemon ve
web arayüzü aynı workflow, durum ve onay sözleşmesini kullanmalıdır.
Zamanlanmış işler daemon veya harici bir zamanlayıcıyla tetiklenebilir. Git
hook açık opt-in; webhook ise ayrıca yapılandırılmış, doğrulanmış alıcı
gerektirir. Çalışma ve onay state'i CLI süreç ömründen bağımsız olmalıdır.
Daemon ve periyodik model çağrıları varsayılan olarak kapalıdır; otomatik
çalışma limitleri ve model bütçesi kullanıcı tarafından görünür ve
yapılandırılabilir olmalıdır.

### Radar ve ajan adapterleri

İlk gerçek radar adapteri `tokio::process::Command`, argüman dizisi, `--json`,
kontrollü cwd/env, timeout, çıktı sınırı, exit-code/stderr kontrolü ve türlenmiş
JSON doğrulaması kullanmalıdır. Performans, IPC tercih edilmeden önce
ölçülmelidir. Radar'ın iç IPC protokolü, kararlı bir entegrasyon sözleşmesi
olduğu doğrulanmadan doğrudan kullanılmamalıdır.

Copilot/Claude komutları ve desteklenen yetenekleri gerçek CLI sürümleriyle
doğrulanmalıdır. TED kendi agent veya skill kayıt sistemini geliştirmez;
sağlayıcının kendi keşif ve yapılandırma davranışını kullanır. Sağlayıcı
seçimi ve desteklenen seçenekler dış yapılandırmayla belirlenmelidir.
Girdilere, yetkilere, dış sistem yazmalarına ve model sağlayıcılarına hangi
verilerin gönderilebileceğine ilişkin policy uygulanmalıdır. Dış tanımlar
güvenilir kod sayılmamalı ve kullanıcı onaylarını gevşetememelidir.

### Web ve JavaScript extension'ları

Web sunucusu isteğe bağlı olmalı ve varsayılan olarak yerel erişimle
sınırlandırılmalıdır. Extension manifesti ve API'si sürümlü ve dışarıdan
güncellenebilir olmalıdır. İstemci ekran kodu ve sunucu tarafı eklenti
yetenekleri ayrı güven sınırlarıdır: izinler, kimlik doğrulama, origin,
dosya/ağ erişimi, güncelleme ve hata izolasyonu açıkça tanımlanmalıdır.

Tarayıcıdaki JS extension'ları web arayüzünde yüklenebilir; sunucu tarafında
JS çalıştırmak ayrı bir runtime ve güvenlik tasarımı gerektirir. Tek TED
binary'si hedefini bozmadan nasıl destekleneceği henüz kararlaştırılmamış veya
uygulanmamıştır; Node'ın ayrıca dağıtılması varsayılmamalıdır.

## Workflow tasarımı

[PR review örneği](../workflows/pr-review.example.toml) çalıştırılabilir:
`review-draft` adımı onaya tabi bir review görevi hazırlar, ajan çağırmaz.
[Bağlam workflow'u](../workflows/context.example.toml) CLI ile çalıştırılabilir;
mevcut executor yalnız Jira issue, Confluence sayfası, Bitbucket PR ayrıntısı,
aktiviteleri ve diff okur ve yerel commit diff'i üretebilir; adım çıktılarından
doğrudan bağımlılıklara JSON pointer ile değer aktarır.

Hedef şema; sürümlü ID, tipli girdi, CLI/daemon/harici tetikleyiciler, açık
bağımlılıklar ve hata politikaları, shell'siz radar komutları, sağlayıcıya
özgü yapılandırma seçenekleri ve yapılandırılmış çıktıları içermelidir. TED
kendi agent/skill şema veya katalogunu dayatmamalıdır. Workflow policy'si
global yetki veya onay sınırını gevşetememelidir. Cron için timezone ve
missed-run, webhook için imza ve dedup tanımlanmalıdır.

Review örneğinde proje/repo/PR kimliği açık olmalı; sabit commit SHA, kaynak,
zaman, eksik veri ve truncation kaydedilmelidir. `git2` yerel salt-okunur
işlem adayıdır; Git CLI parity ve platform/auth testleri olmadan tüm
fetch/checkout davranışı değiştirilmemelidir. Sabit girdili bağlam toplama
deterministik tasarlanabilir; model çıktısı için aynı garanti verilmez.

## Önceliklendirilmiş uygulama planı

Öncelikler, kullanıcı tarafından sağlanan sınırlı yerel oturum analiziyle
güncellendi. Geçmişte raporlanan sonuçlar ayrıca doğrulanmış canlı sistem
durumu değildir; bu örneklerden iş sıklığı, tasarruf veya hata nedeni
çıkarılmaz. Aşağıdakiler hedeflerdir, uygulanmış özellik iddiası değildir.
Mevcut CLI ve kısıtları için [README](../README.md) geçerlidir.

1. **Release ve branch envanteri:** çoklu repo/servis için salt-okunur
   hazırlık ve önizleme. Her kayıt kaynak repo ve commit, seçilmiş hedef branch
   ve release, önerilen sürüm, worktree, ilgili iş/PR ve test kanıtını;
   kaynağını, zamanını ve `ok`/`missing`/`error` durumunu taşımalı. Eksik
   veya erişilemeyen veriler açıkça gösterilmeli; hedef, eski branch veya
   sürüm geçmişe bakılarak seçilmemeli. Kullanıcı seçimini doğruladıktan sonra
   branch, commit, push ve draft PR gibi yan etkiler ayrı aksiyonlar olarak
   önizlenip açık izin/onay sınırlarıyla yürütülmeli. Bir işlem için verilen
   onay başka işlem veya gelecekteki oturum için genel yetki değildir.
2. **Jira ve Story hazırlığı:** radar üzerinden veri topla; mevcut alt görev,
   refinement kanıtı ve development task durumlarını ayrı göster. Eksik
   alanları, soruları ve kabul kriterlerini yapılandırılabilir şablonla
   taslakla; release tabanını tahmin etme. Story güncellemesi ve task açılması
   için kesin kullanıcı onayını, hedef ve içeriği doğruladıktan sonra al.
   Model sağlayıcısına bağlam göndermeden her çalışma için ayrıca açık onay
   gerekir. Bu onaylar veri gönderimi ile dış sistem yazmasını birbirine
   karıştırmaz.
3. **PR ve deployment kanıt karşılaştırması:** karşılaştırılan tam commit
   kimlikleri, PR durumu, deployment kanıtı, build sonucu, kaynak ve gözlem
   zamanını birlikte sun. Kanıt eksik, erişilemez, eski veya uyuşmazsa bunu
   açıkça bildir; başarı veya deploy tamamlandı sayma. Review taslağı,
   yorumların tek tek onayla yayınlanması ve yetkili reviewer durumu
   güncellemeleri ayrı aşamalardır; commit veya atama değişikliğinde önceki
   karar geçersizdir. Diff ve yorum sayfalamasının eksiksizliği
   doğrulanmadan otomatik review/onay yapılmaz.
4. **İsteğe bağlı gözlemci:** yalnız oturum ve prompt olay sayılarıyla kapsama
   ve tekrar eğilimlerini gözlemleme hedefi. Ham prompt, sohbet, tool çıktısı
   ve credential saklanmaz; sayıların kendisi niyet, başarı, iş kategorisi,
   maliyet veya tasarruf kanıtı sayılmaz. Erişim yalnız kullanıcının açıkça
   izin verdiği kaynaklarla sınırlı olmalı; bulut erişimi varsayılmamalı.
   Etkinleştirme, gösterim ve saklama politikası uygulanmadan önce
   netleştirilmeli; geçmiş analizi yalnız kullanıcı talebiyle yapılmalı.

### Ortak güven ve yürütme sınırları

- Salt-okunur envanter, kullanıcı açıkça istediğinde ve gerçek yetki ile hedef
  doğrulandığında ayrıca yetkilendirilmiş push veya PR işlemini kategorik
  olarak engellemez. Yazma işlemleri önizleme ve aksiyona uygun onaydan ayrı
  düşünülemez; yetki aşımı veya politika engeli başka yöntemle aşılmaz.
- Kimlik doğrulama/yetki hatası, desteklenmeyen CLI yeteneği, politika veya
  izin engeli, eksik veri ve geçersiz yapılandırma farklı nedenlerle raporlanır.
  Token değerleri saklanmaz; belirsiz yazma sonucu otomatik yeniden gönderilmez.
- Workflow ve örnekler kurumdan bağımsızdır; repo eşleştirmeleri, branch
  kuralları, sürüm politikaları, Jira alanları ve promptlar özel dış
  yapılandırmadadır. Agent ve skill tanımları sağlayıcılara aittir; TED
  bünyesinde yeni bir agent veya skill kataloğu oluşturulmaz.
- Uygulamalar sırayla sentetik fixture ve yerel mock testleriyle, platform
  CI'da ve ayrıca onaylanırsa gerçek entegrasyonla doğrulanır. Birim test,
  mock, canlı entegrasyon ve gerçek işlem sonuçları ayrı raporlanır; canlı
  çalışma yapılmadıysa yapılmış gibi gösterilmez.

### Bağımlılıklar ve sonraki fazlar

- Radar yetenekleri ve JSON sözleşmeleri öncelikli akışlar için yeniden
  eşleştirilmeli; sayfalama, truncation, draft PR ve parent alanı gibi
  eksikler doğrulanmadan parity iddiasında bulunulmamalı.
- Kalıcı durum/onay/audit, ajan izinleri ve geri alma/idempotency sözleşmesi
  yan etkili otomasyondan önce geliştirilmelidir. Eksik alanlar, deployment
  geçişleri, sürüm kuralları, bütçe, saklama ve JS extension güven sınırları
  kullanıcıyla netleştirilmelidir.
- İsteğe bağlı daemon ve yerel web/JS extension aşamaları korunur; öncelikli
  CLI akışlarına, güvenli state ve onay altyapısına dayanırlar. Kademeli
  geçişte parity testleri, açık state sahipliği, platform CI, rollback ve
  state migration gerekir. Performans hedefleri ölçülen baseline sonrasında
  belirlenir.
