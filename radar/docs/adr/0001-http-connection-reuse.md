# ADR-0001: HTTP bağlantılarının yeniden kullanımı ve içerik sıkıştırma

- **Durum:** Kabul edildi
- **Tarih:** 2026-12-07

## Bağlam

Radar, entegrasyon isteklerini `RadarHttp` içindeki `reqwest::Client` ile yapıyor.
Tek bir CLI komutunda istemci yeniden kullanılıyor; MCP ise her `tools/call`
işleminde ayarları yükleyip yeni HTTP istemcisi oluşturuyor. Bu nedenle MCP
oturumu boyunca aynı upstream'e yapılan çağrılar bağlantı havuzunu tutarlı
biçimde paylaşamıyor. TLS maliyeti ve büyük API yanıtlarının aktarım boyutu
ölçülmedi.

## Karar

- MCP sunucusu yaşam süresi boyunca tek `RadarHttp`/`reqwest::Client` örneği
  paylaşılacak. CLI komut başına tek istemci kullanmaya devam edecek.
- İstemci builder'ında HTTP keep-alive havuzu `pool_max_idle_per_host(10)` ve
  `tcp_nodelay(true)` ile açıkça yapılandırılacak.
- HTTP/2 için ayrı bir `hyper::Client` eklenmeyecek. TLS ALPN ve upstream
  desteği varsa reqwest'in mevcut istemcisi HTTP/2'yi müzakere edebilir; bunun
  için reqwest `http2` özelliği etkinleştirilir.
- `reqwest` gzip ve brotli yanıt çözümleme özellikleri açılacak; dağıtım binary
  boyutu ve CPU maliyeti ölçülecek. zstd ancak gerçek upstream desteği ve ölçüm
  gerekçelendirirse eklenecek.

## Sonuçlar

- MCP çağrıları aynı istemciyi paylaştığında bağlantı tekrar kullanımı mümkün
  olur; havuz, sunucunun desteklediği protokolü veya performans kazanımını garanti
  etmez.
- Sıkıştırılmış yanıtların şeffaf çözülmesi istemci yapılandırmasına bağlıdır.
  Testlerde içerik eşdeğerliği, `Content-Encoding` desteği ve binary boyutu
  doğrulanmalıdır.
- Proxy, TLS doğrulama ve timeout davranışları mevcut `NetworkConfig` ayarlarına
  uygun kalmalıdır.

## Kapsam dışı

Ölçüm yapılmadan HTTP/2 zorlamak, çoklu bağlantı havuzu eklemek veya HTTP/2
uygulamasını doğrudan Hyper'a taşımak.

## Uygulama durumu

- MCP bağlamı HTTP istemcisini bir kez oluşturup sonraki tool çağrılarında
  paylaşıyor; test aynı `Arc<RadarHttp>` örneğinin kullanıldığını doğruluyor.
- 210 loopback HTTP isteği tek TCP bağlantısında tamamlanıyor; 32 farklı
  upstream'e yapılan eşzamanlı isteklerde genel concurrency sınırı ayrıca
  16'yı geçmiyor.
- Gzip ve Brotli yanıtı testlerinde hem `Accept-Encoding` ilanı hem gövdenin
  doğru çözülmesi doğrulandı. Düz yanıtlar mevcut HTTP testleriyle kapsanıyor.
  Gerçek TLS/ALPN staging ölçümü henüz yok.
- Release binary boyutu, önceki reqwest özellikleriyle 3,472,608 byte; P1
  bağlantı/sıkıştırma özellikleriyle de 3,472,608 byte ölçüldü. P2/P3 kodunu
  içeren son binary 3,477,680 byte. CPU maliyeti gerçek DC yanıtı olmadan
  ölçülmedi.
