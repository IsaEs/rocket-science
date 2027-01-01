# P0: Yanıt işleme benchmark başlangıç ölçümü

- **Durum:** Yerel fixture baseline tamamlandı; staging ölçümü isteğe bağlı
- **Tarih:** 2026-12-07

## Tekrarlama

Gerçek kurumsal sistemlere veya token'lara ihtiyaç olmadan, release build ile
çalıştırın:

```bash
cargo test --profile release-radar performance_baseline_response_processing -- --ignored --nocapture
```

Fixture'lar benchmark içinde deterministik üretilir: 500 Graylog mesajı, 500
OpenShift pod kaydı ve 500 Confluence XHTML bölümü. HTTP aşaması aynı Graylog
fixture'ını loopback HTTP/1.1 sunucusundan reqwest ile tekrar okur. 10 warm-up
isteği sonrasında 200 HTTP örneği; JSON ve XHTML işlemleri için 100 warm-up
sonrasında 1000 örnek alınır. Her örnek için p50/p95 ve fixture byte sayısı
yazdırılır.

## İlk ölçüm

Ortam: Linux x86_64, Intel Xeon Platinum 8573C, 2 görünür CPU, rustc 1.100.1,
release profili. P1 öncesinde aynı ortamda yapılan üç çalışmanın gözlenen
aralıkları (üçüncü çalışmanın süreç belleği ayrıca ölçüldü):

| İşlem | Fixture | p50 | p95 |
| --- | ---: | ---: | ---: |
| Loopback HTTP gövde okuma | 67,154 B | 51.8–75.4 µs | 54.5–95.5 µs |
| Graylog JSON parse, 500 mesaj | 67,154 B | 427–429 µs | 453–482 µs |
| OpenShift JSON parse, 500 pod | 79,003 B | 777–821 µs | 954–1,046 µs |
| Confluence XHTML → Markdown, 500 bölüm | 96,670 B | 4.10–4.13 ms | 4.26–4.47 ms |

Benchmark sürecinin Linux `/proc/self/status` içindeki `VmHWM` değeri 8,004 KiB
olarak kaydedildi. Bu değer test sürecinin tepe RSS'idir; Cargo derleyicisini
kapsamaz ancak Rust test harness'i ve fixture'ları da içerdiğinden tek bir
işlemin allocation maliyeti olarak yorumlanmamalıdır.

## Yorum ve sınırlar

- Loopback HTTP ölçümü gerçek kurumsal ağ, TLS el sıkışması, proxy veya HTTP/2
  davranışını temsil etmez; yalnızca yerel yanıt gövdesini alma maliyetine
  başlangıç referansı sağlar.
- Fixture'lar sentetik ve kararlıdır; sonuçlar staging ortamındaki büyük/küçük
  gerçekçi yanıt ölçümlerinin yerine geçmez.
- Ölçümler paylaşımlı CI/çalışma ortamında alındığından karşılaştırma aralığı
  olarak değerlendirilmelidir; yüzde performans garantisi değildir.
- Cache ve gerçek upstream latency ölçümü bu benchmark'ın kapsamında değildir.
- Kurumsal DC staging erişimi bu baseline için yapılandırılmadı. Staging
  latency/yanıt boyutu ölçümü P1 öncesi zorunlu değildir; gerçek TLS,
  sıkıştırma ve bağlantı davranışını karşılaştırmak için sonraki bir doğrulama
  olarak eklenebilir.

Kod: `src/e2e_tests.rs`, `performance_baseline_response_processing`.
