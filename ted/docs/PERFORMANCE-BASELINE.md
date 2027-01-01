# Rocket Science performans başlangıç ölçümü

Amaç: Hızlı CLI/MCP, açılışta beklemeyen TED ve büyük iş listelerinde donmayan
arayüz. Windows gerçek hedef platformdur; Mac ölçümü yalnızca ilk referanstır.
İşlevsel smoke/CI başarısı bir gecikme garantisi değildir.

## Tekrarlama

Release binary'lerini derleyip ölçümleri **seri** çalıştırın (aynı anda derleme yok).
Sadece sentetik veriler; kurumsal bağlantı, gerçek token veya VDI gerekmiyor.

```powershell
cargo build --profile release-radar --locked --manifest-path radar/Cargo.toml
cargo build --release --locked --manifest-path ted/Cargo.toml
npm ci --prefix ted/ui/tests
npm exec --prefix ted/ui/tests -- playwright install chromium
node ted/ui/tests/performance-baseline.cjs
python .github/scripts/performance-baseline.py --radar target/release-radar/radar.exe --ted target/release/ted.exe
```

GitHub Actions içindeki **Performance baseline** workflow'u temiz Windows runner'da
JSON artefaktları üretir. Baseline veya arama benchmark dosyaları değişen PR'larda otomatik çalışır;
main'e girdikten sonra manuel olarak da başlatılabilir. Python 3.11+ gereklidir. Unix'te daemon socket'i
özel XDG runtime dizininde tutulur; Windows pipe kullanıcıya özeldir. Windows
kişisel bilgisayarda IPC ölçümü atlanır. `--isolated-windows-ipc` yalnızca temiz,
ayrı bir runner hesabında, mevcut Radar daemon yokken kullanılmalıdır. Var olan
daemon'ı değiştirmeyin. Script yalnız kendi fixture sürecini durdurur.

Hot-cache koşullarında her warm-up/ölçüm öncesi aynı transport üzerinden
ayrı bir fresh prime yapılır: prime tam 1 fixture upstream isteği,
ölçülen cache-hit tam 0 istek yapmalıdır. Prime süresi ölçüme dahil değildir;
ölçüm dışı aralıklardaki fazladan istekler de toplam assertion ile reddedilir.
Jira issue cache'in Operational TTL'i 20 saniyedir. Bu ayrım, yavaş CI'da
uzun bir ölçüm batch'inin meşru TTL expiry'sini cache regresyonu sanmayı
önler; Radar'ın TTL/depolama davranışı değişmez. Fresh senaryo ayrı kalır.
30 örnek + 3 warm-up ve JSON metrik şeması aynı. Aşağıdaki eski başlangıç
tablosu toplu cache-hit yöntemiyle ölçüldü; hot-cache karşılaştırmalarında
yeni yöntemle tekrar baseline alın.

## İlk ölçüm: 26 Aralık 2026, main fe65a17

Mac ARM64, macOS 15.8.5; release Radar/TED, sıcak işletim sistemi dosya cache'i,
40,198 B sentetik Jira issue JSON ve 50 işlik Jira search fixture, loopback HTTP. Her binary ölçüm 3 warm-up + 30
örnek. Süreler uçtan uca (JSON doğrulama ve IPC/stdio dahil). Başlangıç ölçümü
için işletim sistemi cache zorla boşaltılmadı.

| Senaryo | p50 | p95 |
| --- | ---: | ---: |
| Radar CLI doğrudan süreç, fresh | 153.36 ms | 158.86 ms |
| Radar CLI doğrudan süreç, cache hit | 153.06 ms | 157.31 ms |
| Radar CLI Unix IPC, fresh | 89.90 ms | 95.70 ms |
| Radar CLI Unix IPC, cache hit | 90.14 ms | 92.90 ms |
| Radar MCP açılış + initialize + çıkış | 5.83 ms | 6.33 ms |
| Radar MCP tools/list (oturum açık) | 0.42 ms | 0.48 ms |
| Radar MCP jira_view fresh (oturum açık) | 45.32 ms | 48.99 ms |
| Radar MCP jira_view cache hit (oturum açık) | 44.97 ms | 48.22 ms |
| TED HTTP daemon process → yetkili /api/status | 8.97 ms | 9.20 ms |
| TED MCP açılış + initialize + çıkış | 8.00 ms | 8.73 ms |
| TED MCP tools/list (oturum açık) | 0.36 ms | 0.45 ms |
| TED CLI issues (50 issue, Radar IPC, fresh) | 94.90 ms | 98.96 ms |
| TED MCP workspace_issues (50 issue, Radar IPC, fresh) | 86.94 ms | 90.09 ms |

Radar daemon açılışı tek örnek 81.09 ms, son RSS 44.5 MiB. TED headless daemon
başlangıç RSS örneklerinin en yükseği 12.3 MiB. İlk 30 örnekli koşuda Radar RSS 38.5 MiB idi (iş yükü TED issues senaryosu olmadan). Bunlar native WebView2, terminal veya
bütün process tree belleği değil. İşlem süresi boyunca tepe RSS garantisi de değil.

Browser: gerçek dağıtılan `ted/ui/dist/app.js`, Chromium 158.0.8127.18,
1280×820, yeni browser context / senaryo, 2 warm-up + 20 örnek; tüm HTTP
yanıtları fixture. "İlk görünüm" navigasyon ve DOM hazır olma + rAF;
handler senkron event süresi. rAF gerçek OS ekran sunum zamanı değildir.

| Senaryo | p50 | p95 |
| --- | ---: | ---: |
| Günüm, hazır local overview | 49.0 ms | 54.0 ms |
| İşler: 500 satır ilk görünüm | 24.1 ms | 25.1 ms |
| İşler: 2.000 satır ilk görünüm | 48.0 ms | 58.2 ms |
| İşler: 2.000 satır cache'den görünüm | 33.0 ms | 43.3 ms |
| 2.000 satır arama filtresi handler | 5.8 ms | 6.1 ms |
| 2.000 satırda filtre temizleme handler | 6.1 ms | 8.9 ms |
| Output: 500 satır açılış | 25.2 ms | 37.0 ms |
| Output: 500 satır kanal filtre handler | 4.2 ms | 4.5 ms |

Ayrı Radar response parsing baseline:
[`radar/docs/performance/P0_BASELINE.md`](../../radar/docs/performance/P0_BASELINE.md).

## Öncelikli riskler ve sonraki deneyler (ölçmeden optimize etmeyin)

- `ted/src/radar_bridge.rs:443-459`: her Radar çağrısında child process,
  `--fresh` ve stdout JSON. `radar/src/ipc.rs:104-117,370`: her CLI IPC
  handshake sırasında binary SHA sürüm doğrulaması için tüm executable okunur.
  MCP açık oturum örneği daha hızlı. Güvenlik doğrulamasını kaldırmadan
  batch, uzun yaşayan güvenli bağlantı ve client reuse alternatiflerini ölçün.
  Cache hit ağ çağrısını sıfırlıyor, fakat process/init maliyetini kaldırmıyor.
- `ted/src/deploy.rs:1089-1141`: environment ve task gözlemleri seri await.
  1/10/30 task, 50/300ms gecikme fixture'larıyla toplam süre ve upstream çağrı
  sayısını ölçün. Yalnız salt okuma ve konfigüre, küçük concurrency sınırı;
  doğrulama/onay/merge/transition yazma sırası değişmemeli. #83 aynı build
  okumalarının tek refresh içinde ortak kullanımına katkı sağlıyor.
- `ted/src/read_cache.rs:21-60`: TTL kontrolü var, expired key/slot için
  periyodik eviction veya kapasite yok. Uzun ömürlü daemon'da 10 bin yeni key
  ile RSS, slot sayısı ve çağrı sınırı izle; büyüme doğrulanırsa bounded LRU/TTL.
- `ted/ui/src/app.ts:336-369,404`: her filtrede bütün görünen DOM satırları
  yeniden oluşturuluyor; 2.000 fixture hızlı, 5.000+ satır ve Windows WebView2
  stress'te ölç. Gerekirse debounce/virtual list; filtre semantiği korunmalı.
- `ted/ui/src/output-panel.ts:41-70` ve backend
  `ted/src/output.rs:9-10`: history ve active sınırları, unchanged snapshot'ta
  DOM reuse var. 500 geçmiş + 256 active, aktif log akışı, panel aç/kapat
  ve terminal detach/redock soak testleri eklenmeli.
- #82 history/diff, #83 Jenkins status, #84 approval safety açık PR'ları
  bu ölçümde yok. Merge sonrası aynı fixture ile yeniden ölçüm gerekli.

## Windows hedefleri (öneri, henüz SLA değil)

Önce aynı Windows runner sınıfında 5-10 tekrar ile referans kurun.
Aşağıdaki kabul hedeflerini gerçek gözleme göre revize edin:

| Senaryo | Geçici hedef |
| --- | --- |
| Soğuk process + WebView2 ilk kullanılabilir Günüm | p95 < 1.5 s |
| Sıcak lokal ekran değişimi / komut paleti | p95 < 100 ms |
| 2.000 iş filtreleme, editor/terminal input | p95 < 50 ms, task > 50 ms sayısı izlenir |
| Warm CLI loopback / MCP tek read | p95 < 250 ms / < 100 ms |
| Idle CPU (TED+WebView2+Radar) | 60 sn process-tree ölçümünde ortalama < %2 (tek çekirdek normalize) |
| Bellek | 30 dk 500 işlem soak'ta steady state sonrası büyüme < %15; ilk Windows RSS ile mutlak budget belirlenir |
| Ağ ve doğruluk | hidden panel 0 çağrı; fresh read beklenen sayıda; aynı cache hit 0 upstream; onay/yan etkiler değişmez |

CI başlangıçta p50/p95/min/max ve request-count raporlar, fonksiyonel invariant
bozulursa hata verir. İstikrarlı baseline sonrası aynı runner/asset için aday
ve main'i seri, değişen sıra (A/B, B/A) ile çalıştırın. Örneğin iki tekrarda
p95 > %20 **ve** anlamlı mutlak fark (UI +20 ms, CLI +30 ms) regresyonu
engelleyebilir. Bunlar ilk eşikler; ölçüm gürültüsü yüksekse gate değil rapor.
Mutlak Windows budget'ları gerçek baseline olmadan zorunlu kılmayın.

Eksik: gerçek OS paint/present ölçümü, 8 saat idle, large PR diff/5000+ file tree, 10/50 eşzamanlı
MCP ve 50/300ms gecikmeli loopback, Jenkins/Bitbucket servis latency
modeli (kurumsal erişim varsaymadan), kontrollü VDI staging. Kesin network,
TLS, proxy, Windows endpoint security/AV maliyetini bu Mac fixture ölçümü
temsil etmez. Canlı sistem testleri ayrı ve salt okunur, yetkilendirilmiş
ortamda yapılmalıdır.

## Native Windows WebView2 / process tree (report-only)

Mevcut native desktop smoke harness'ı ayrı bir performans kipinde çalışır:
her gözlem yeni TED process'i, benzersiz WebView2 profili ve yalnız yerel
fixture Radar/Claude ile yapılır. Asıl desktop binary, daemon ve ConPTY
kullanılır; paket içinde yeni bir debug/benchmark yolu veya bağımlılık yoktur.
CDP yalnız geçici localhost fixture portunda; normal config ve token kullanılmaz.
500/2000 Jira satırı özellikle normal Jira list limitini aşan **stress fixture**;
gerçek Jira limitini/depolamasını veya sunucu performansını temsil etmez.

Ayrı **Native Windows performance** workflow'u (native-performance.yml) yalnız
kendi workflow/native harness dosyaları değiştiğinde veya manuel dispatch
ile çalışır. Normal UI, daemon ve SearchText PR'ları ikinci referans derlemesi
ve ABBA'dan geçmez. Ortak fixture veya runtime değişikliklerini native
ölçmek için gerektiğinde bu workflow'u ayrıca dispatch edin.

Windows CI'da iki corpus için sırayla A/B/B/A (aynı runner, iki örnek/etiket)
çalışır. A PR'ın tam base SHA'sından derlenen TED, B aday build'idir.
Native workflow dispatch'te reference_sha boşsa aynı aday iki etikette ölçülerek
tekrarlanabilirlik/gürültü gözlenir; verilirse tam 40 haneli commit için
referans derlenir. Eski reference commit, güncel native harness'ın beklediği
Jira liste/alan şekli, DOM selector'ları veya terminal/dock sözleşmelerini
desteklemiyorsa karşılaştırma işlevsel uyumsuzlukta durur; bu bir gecikme
regresyonu değildir. Uyumlu bir reference seçin veya boş bırakarak tek binary
tekrarlanabilirliğini ölçün. İki tekrar istatistiksel anlamlılık veya kalıcı eşik
için yeterli değildir. Her test için standart kısa 10 sn idle / 15 sn
soak kullanılır; extended_native_soak seçilirse adayda ayrıca 60 saniye idle
ve 30 dakika gerçek terminal + UI soak ölçülür.

Artefakt adı windows-native-perf, dizini native-perf-results/ (normal
windows-perf-baseline artefaktından ayrıdır).

- native-01-A.json, native-02-B.json, native-03-B.json, native-04-A.json
  (500); native-05-A.json, native-06-B.json, native-07-B.json, native-08-A.json
  (2000): zaman damgaları, ham örnekler,
  p50/p95/raw latency, toplam gerçek fixture eylem sayısı. İlk kullanılabilir
  native görünüm process başlangıcından DOM ve iki rAF gözlemine kadar;
  gerçek OS present/ekran zamanı veya soğuk disk cache değildir. UI liste/filtre
  süreleri WebView2 içinde monotonic clock/rAF ile; terminal/dock hareketleri
  CDP round-trip ve 50 ms readiness poll içeren gözlem süresidir.
  Native pencerenin ilk gözlemi ayrıca raporlanır (örnekleme çözünürlüğü).
- native-report.json: aynı process kimliği (PID + creation time) çiftleri
  ile elle hesaplanan sampled CPU, bir logical core ve tüm makineye göre
  normalize, idle/soak ayrı. Sonlandırılan/kısa yaşayan process'lerin
  örneklenemeyen CPU'su dahil değil: **alt sınır**, tam accounting değil.
  Process-tree toplamı sadece fixture TED ve gözlenen descendants;
  isimle tüm makinedeki WebView2/Radar'ı toplamıyoruz.
- Working set toplamı paylaşılan sayfaları birden çok sayabilir; private
  bytes committed private memory'dir, fiziksel RAM değil. Tepe örneklenen
  değerdir, anlık maksimum garantisi yoktur. İlk/son %20 pencere median
  farkı soak büyümesini ve gözlem maliyeti p95'in yanı sıra sample count,
  ölçülmüş süre ve görülen process exit sayısı raporlar.
- native-comparison-context.json: kaynak commit, iki binary SHA256,
  runner OS/architecture. Native rapor her corpus için iki run p95'ini,
  spread ve B-A farkını, ayrıca idle/soak CPU, RAM ve eylem/sn farkını
  raporlar. Timing/CPU/RAM için gate yok; yalnız
  eksik/bozuk native kanıt, yanlış satır sayısı, terminal veya UI işlev
  invarianti hata sayılır.

Kendi Windows şirket/VDI ortamınızda çalıştırmayın. Temiz izole test
makinesinde (Node 22, Rust, PowerShell 7 ve mevcut WebView2 runtime):

~~~powershell
pwsh -NoProfile -File .github/scripts/smoke-windows-ted-desktop.ps1 -Exe target/release/ted.exe -PerformanceResult native.json -IssueCount 2000 -IdleSeconds 60 -SoakSeconds 1800
~~~

Bu ölçümler **yerel sentetik yük**, Windows native runtime ve süreç ağacının
tekrarlanabilir gözlemidir; şirket proxy/TLS, endpoint güvenlik yazılımı,
gerçek Pod/Jenkins/Bitbucket veya VDI latency kanıtı değildir. Root
process dışına kaçan veya örnekler arasında yaşayan child process'
görülmeyebilir; kısa Radar çağrılarının CPU payı düşük görünebilir.

## `project search-text` (report-only)

Salt okunur literal arama indekssizdir; her çağrıda doğrulanmış worktree'deki
Java/Rust/TS dosyalarını okur. Sentetik 500 / 2000 / 20000 dosya (≈2 KiB, 20.000 dosyada ≈36 MiB; 48 MiB üstü derlemler tasarım gereği `bytes` ile kesilir)
ölçümü:

```powershell
cargo test --release --manifest-path ted/Cargo.toml --test project_search_perf -- --ignored --nocapture
# TED_SEARCH_PERF_OUT=sonuc.json ile JSON da yazılır
```

Hedefler (kapı değil, ölçümle revize edilir): 20.000 dosyada p95 <= 800 ms,
ek RAM <= 100 MiB. Hedef yalnız **tamamlanmış** taramalar (`complete` bölümü)
için geçerlidir; sonuç limitine ulaşıp erken duran (`limit_reached`) ve süre/bayt
sınırında kesilen ya da ilgili dosyası atlanan (`cut_short`) çalıştırmalar ayrı
raporlanır, çünkü kısmi bir cevabın hızlı olması hızlı arama sayılmaz. V2 raporu
her örnekte açık `complete:true` bayrağını, sentetik match kimliğini/sayısını ve
tam tarama kapsamını doğrular; `timed_out` / `other_incomplete` alt kategorileri
ve ham örnek kanıtları verir. `cut_short` bu iki alt kategorinin toplamıdır.
Fixture sonuç doğrulaması zaman ölçümüne dahil değildir; test process RSS
report/oracle tahsisini de içerebilir. V1/V2 bellek rakamlarını doğrudan
kıyaslamayın. "miss" senaryosu tam tarama için önemli bir ölçümdür.
[29 Aralık ölçüm kanıtı ve regresyon planı](PERFORMANCE-EVIDENCE-POLICY.md).
Ayrıntı ve sınırlar: `docs/SEARCH-TEXT.md`.

İlk Linux ölçümü (bulut, sıcak cache, dev makine değil): 20.000 dosya / 54 MiB
"miss" tamamlanmış taramada p95 ≈ 190 ms, ek RSS < 3 MiB (bu ölçüm tek-adım
doğrulama öncesidir; yeni sayılar CI artefaktındadır). Windows sayıları CI'daki
**Performance baseline** workflow'unun `search-text.json` artefaktındadır;
Defender'lı gerçek makinede ayrıca ölçülmelidir.

## `project search-symbols` (report-only)

Aynı sentetik corpus (500 / 2000 / 20000 Java dosyası; her dosyada bir sınıf ve
bir metot), aynı ölçüm düzeni. Kapı yoktur. Çalıştırma:

```powershell
cargo test --release --manifest-path ted/Cargo.toml --test project_search_perf report_search_symbols_timings -- --ignored --nocapture --test-threads=1
# TED_SYMBOL_PERF_OUT=sonuc.json ile JSON da yazılır
```

Linux bulut ölçümü ve yorum: `docs/SEARCH-SYMBOLS.md`. Windows sayıları CI
artefaktı `search-symbols.json` içindedir.

### Kısmi performans kanıtı

Windows workflow süre bütçesi 65 dk (Git path pilotu en fazla 15 dk). UI/binary/search-text/search-symbols tamamlanınca `windows-perf-baseline-core` ayrı checkpoint yüklenir. Bu artifact Git path pilotunun tamamlandığı veya performans eşiğinin karşılandığı anlamına gelmez. Tam rapor yalnız tüm adımlar geçince `windows-perf-baseline` olarak yüklenir. Test korpusu ve ölçüm kuralları değişmez.
