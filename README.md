# rocket-science

Günlük geliştirme işlerini CLI temelli, yapay zekâ destekli ve hızlı bir akışa çeviren araçlar.
Her araç kendi klasöründe, ayrı bir Rust projesi olarak durur.

| Klasör | Ne yapar |
| --- | --- |
| [`radar/`](radar/) | Jira, Tempo, Confluence, Bitbucket, OpenShift, Graylog, SonarQube, Fortify ve Jenkins için tek binary CLI + MCP sunucusu. |
| [`ted/`](ted/) | radar üzerinden çalışan orkestratör: worklog, PR'lar, karşılaştırma, trace ekranları ve iş akışları. |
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

## Build

Her araç için ayrı bir GitHub Actions workflow'u vardır (`.github/workflows/radar.yml`,
`ted.yml`, `pist.yml`). Bir workflow yalnız kendi klasöründe değişiklik olduğunda çalışır;
Actions sekmesinden **Run workflow** ile elle de tetiklenebilir. Çıktı, Windows x86_64
binary'si olarak workflow artifact'ına yüklenir.

Yerelde:

```sh
cd radar && cargo build --release --locked
```

## Release

Actions sekmesinde **release** workflow'u bir tag ile (ör. `v2026.12.16`) elle başlatılır.
Üç aracı Windows için derler ve exe'leri tek bir GitHub release'e yükler.
