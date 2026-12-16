# ADR-0004: Yerel önbellek ve veri tazeliği

- **Durum:** Kabul edildi ve uygulandı
- **Tarih:** 2026-12-07

## Bağlam

Radar CLI ve MCP, aynı profil ve hedeflere tekrarlanan salt-okunur istekler
yapabilir. Yerel cache bu tekrarların gecikmesini ve upstream yükünü azaltır;
ancak kurumsal yanıtların hassasiyeti, profil/cluster izolasyonu ve veri
tazeliği korunmalıdır.

## Karar

- Cache, `redb` üzerinde tek yerel veritabanıdır. Değerler `bincode` ile
  serileştirilir, `zstd` ile sıkıştırılır ve istenirse ChaCha20-Poly1305 ile
  şifrelenir. Cache ayarları eksik eski `settings.json` dosyalarında varsayılan
  değerlere sahiptir; varsayılan olarak cache açıktır, disk şifrelemesi kapalıdır.
- Cache dosyası Windows'ta `%LOCALAPPDATA%\\radar\\cache.redb`, Unix'te
  `$XDG_CACHE_HOME/radar/cache.redb` veya `~/.cache/radar/cache.redb` konumundadır.
  Unix dizini `0700`, veritabanı `0600` izinleriyle korunur.
- `redb` aynı dosya için birden fazla açık veritabanı örneğini kabul etmediğinden,
  her işlem yan dosya kilidiyle seri hale getirilir. Kalıcı nesil sayacı, başka bir
  süreç yazma sonrası cache'i temizlerken devam eden eski GET/SWR yanıtının kaydı
  yeniden eklemesini engeller.
- Anahtar, profil, servis ve tam URL'nin SHA-256 özetidir. URL sorgu parametreleri
  cache anahtarını ayırt eder ancak anahtar veya kayıt kaynağı alanında düz
  tutulmaz; kimlik doğrulama header'ları cache'e alınmaz.
- Yalnızca açıkça izin verilen GET endpoint'leri cache'lenir. Graylog aramaları,
  OpenShift pod logları ve yazma/trigger istekleri cache dışıdır. Aktif Jira
  issue'ları, PR/build durumu ve OpenShift pod listeleri 20/45 saniyelik
  operational TTL kullanır. Confluence sayfa içerikleri 15/60 dakikalık TTL
  kullanır. Jira geçiş metadatası ve OpenShift topoloji uçları 6/24 saatlik
  topology TTL kullanır.
- Topology ve content verisi soft TTL sonrasında stale olarak döner ve arka
  planda yenilenir; yanıta `_radar_cache: {"status":"stale"}` eklenir. MCP
  yenilemeyi arka planda sürdürür. Tek komutluk CLI, çıktıyı önce yazar ve
  ardından yenileme görevini bekler. Operational kayıtlar soft TTL'den sonra
  cache miss sayılır. `--fresh` cache okumasını atlar, ağdan okur ve başarılı
  yanıtı cache'e yazar.
- Başarılı Jira yazmaları o profilin Jira kayıtlarını; Confluence sayfa
  yazmaları ilgili sayfayı; OpenShift deployment değişiklikleri ilgili
  namespace pod listesini geçersiz kılar.
- Hard TTL geçince kayıt okunmaz; hiçbir kayıt yedi günden uzun tutulmaz.
  5.000 kayıt veya 100 MiB canlı veri sınırı aşılırsa en eski erişimli kayıtların
  %25'i tahliye edilir. Dosya sınırı aşılırsa veritabanı compact edilir.
- `encrypt_at_rest: true` olduğunda 32 baytlık anahtar yalnızca işletim sistemi
  keyring'inde saklanır. Keyring erişimi başarısız olursa cache açma işlemi hata
  verir; açık metin cache'e sessiz geçiş yapılmaz. Linux derlemesinde DBus
  kaynakları vendored kullanılır; şifreleme için çalışma anında Secret Service
  erişilebilir olmalıdır.
- `radar cache status` dosya/kayıt boyutlarını; `radar cache clear` tüm profillerin
  kayıtlarını gösterir/siler.

## Sonuçlar

- Cache, profil ve tam hedef URL ile ayrıştırılır; aynı profilin farklı
  Graylog/OpenShift hedefleri de birbirinden ayrıdır.
- `--fresh` tüm isteklerde cache okumasını atlar, fakat yalnızca allowlist'teki
  GET sonuçları yenilenerek saklanır.
- Şifreleme etkinleştirilmediği sürece izinler kullanıcı hesabını korur ancak
  disk içeriğini kriptografik olarak gizlemez. Daha sıkı ortamlarda
  `encrypt_at_rest` etkinleştirilmeli ve OS keyring yapılandırılmalıdır.
- CLI süreç ömrü kısa olduğundan stale yanıt terminale yazıldıktan sonra
  yenileme beklenir; MCP'de yanıtı geciktirmeden arka plan yenilemesi yapılır.
- 0,5 ms yanıt süresi garanti edilmez; gerçek p50/p95/p99 ölçümleri ayrıca
  yapılmalıdır.
