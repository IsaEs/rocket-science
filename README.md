# rocket-science

Günlük geliştirme işlerini CLI temelli, yapay zekâ destekli ve hızlı bir akışa çeviren araçlar.
Her araç kendi klasöründe, ortak Cargo workspace içinde ayrı Rust paketi olarak durur.

| Klasör | Ne yapar |
| --- | --- |
| [`radar/`](radar/) | Jira, Tempo, Confluence, Bitbucket, OpenShift, Graylog, SonarQube, Fortify, Jenkins, Postgres ve Couchbase (varsayılan salt okunur) için tek binary CLI + MCP sunucusu. |
| [`ted/`](ted/) | radar üzerinden çalışan orkestratör: worklog, PR'lar, Confluence, karşılaştırma, trace ekranları ve iş akışları; TED MCP girişi. |
| [`pist/`](pist/) | Java mikroservislerini Docker olmadan yerelde çalıştırır, logları ve hataları toplar. |

Şirkete özgü hiçbir değer (host, proje anahtarı, servis adı, alan id'si) koda gömülü değildir;
hepsi her aracın kendi ayar dosyasından okunur. Ayrıntılar her klasörün README'sinde.

## Kullanım kılavuzları (çevrimdışı)

Her binary kendi yardım ve kullanım kılavuzunu içerir; ayrıca bir dosya indirmek
veya ağa bağlanmak gerekmez.

```sh
ted --help
ted manual
radar --help
radar manual
pist --help
pist manual
```

Alt komutların seçenekleri için `<araç> <komut> --help` kullanın; yalnız ayarları
okumak için örneğin `ted manual ayarlar`. Diğer bölümler: `kurulum`,
`komutlar` ve `guvenlik`. TED web arayüzünde
**Ayarlar** bölümünde config alanlarının açıklamalarını, örneklerini ve kullanım
notlarını bulabilirsiniz. Şirket ayarlarını, token'ları veya parolaları örnek
dosyalara ya da destek mesajlarına kopyalamayın.

## TED ve MCP sözleşmesi

Windows önceliklidir. TED ekranlarındaki yeni işlevler yalnız arayüzde kalmamalı:
iş mantığı tipli ortak çekirdekte, hem kullanıcı arayüzü hem MCP için erişilebilir olmalıdır.
Okuma/yazma ayrımı, açık onay, yapılandırma, sınırlar, hata davranışı ve testler iki
giriş noktasında aynı kalır. Radar'ın mevcut MCP araçlarını yeniden icat etmeyin.
`ted mcp --config ted.toml --cwd .` ile başlayan TED MCP adaptörü bu sürümde
Confluence işlemleri, Jira iş bağlamı, odak listesi, Claude oturum bağlantısı,
checkpoint ve yerel iş paketlerini sunar; diğer TED ekranları için MCP kapsamı
aşamalı genişletilecektir. TED'in varsayılan kokpit görünümü model başlatmaz.

## Build

Üç klasik araç ortak Cargo workspace ve kökteki tek Cargo.lock dosyasını kullanır. Pist GPUI ayrı workspace/lockfile olarak kalır. Her araç için ayrı bir GitHub Actions workflow'u vardır (`.github/workflows/radar.yml`,
`ted.yml`, `pist.yml`). Bir workflow kendi klasörü veya ortak workspace manifest/lockfile değiştiğinde çalışır;
Actions sekmesinden **Run workflow** ile elle de tetiklenebilir. Çıktı, Windows x86_64
binary'si olarak workflow artifact'ına yüklenir.

Yerelde:

```sh
cargo build -p radar --profile release-radar --locked
cargo build -p ted --release --locked
cargo build -p pist --profile release-pist --locked
```

## Release

Actions sekmesinde **release** workflow'u bir tag ile (ör. `v2026.12.16`) elle başlatılır.
Üç aracı Windows için derler, açılış ve SHA256 doğrulaması sonrasında tek GitHub draft release'e yükler. Bir defada indirmek için `rocket-science-windows-x86_64.zip` (üç EXE ve aynı SHA256SUMS) kullanılır. Mevcut tekil EXE varlıkları ve güncelleme protokolü korunur. ZIP'i çıkarmadan/elle güncellemeden önce TED ve terminalleri kapatın. Dosya yapısı ve derleme profilleri: [Rust workspace](docs/RUST-WORKSPACE.md).
