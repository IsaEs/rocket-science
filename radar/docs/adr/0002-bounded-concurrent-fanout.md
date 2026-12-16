# ADR-0002: Korelasyonlarda sınırlı eşzamanlı fan-out

- **Durum:** Kabul edildi
- **Tarih:** 2026-12-07

## Bağlam

`diagnose` ve `service-health` sabit sayıda servis çağrısını `tokio::join!` ile
paralel çalıştırıyor. Bu yaklaşım mevcut fan-out için basit ve uygundur; ancak
çok sayıda namespace, servis veya cluster sorgusu eklendiğinde upstream yükü
kontrolsüz artabilir. CLI ve MCP şu anda korelasyon raporunu çağrılar bittikten
sonra döndürüyor.

## Karar

- Dinamik iş listelerinde `FuturesUnordered` ile tamamlanan çağrılar toplanacak;
  yeni iş türü spawned task gerektirirse `JoinSet` ayrıca değerlendirilecek.
  İki mekanizma varsayılan olarak birlikte kullanılmayacak.
- Eşzamanlı upstream çağrılarına başlangıç üst sınırı 16 olacak ve semaphore
  ile uygulanacak. Sınırın global, istek başına veya host başına olması; ayrıca
  adil servis dağıtımı benchmark ve kullanım senaryolarıyla belirlenecek.
- İlk uygulanmış sınır `RadarHttp` başına global 16 istektir. Çok sayıda dinamik
  hedef eklendiğinde host başına limit/adillik ayrıca gözden geçirilir.
- Az sayıda sabit servise yapılan mevcut çağrılarda `tokio::join!` kullanılmaya
  devam edebilir; soyutlama yalnızca gerçek dinamik fan-out için eklenecek.
- Sonuçlar tamamlanma sırasından bağımsız, mevcut servis anahtarlarıyla aynı
  deterministik rapor biçiminde birleştirilecek. Bir servis hatası diğer
  servislerin sonuçlarını düşürmeyecek.
- İlk sürümde kullanıcıya kısmi/akışlı CLI çıktısı verilmeyecek. MCP tarafında
  da ilerleme bildirimi ancak protokol semantiği, istemci desteği ve iptal
  davranışı tanımlanırsa eklenecek.

## Sonuçlar

- Üst sınır eşzamanlılığı kontrol eder, fakat servislerin kendi rate-limit
  kurallarını otomatik olarak bilmez; 16 değeri ölçümle ayarlanmalıdır.
- Akışlı toplama daha erken iç sonuç üretebilir; mevcut JSON raporunun erken
  basılacağı anlamına gelmez.
- İptal, timeout ve hata durumları her işin sonucu olarak raporlanmalı; semaphore
  permit'leri RAII ile bırakılmalıdır.

## Doğrulama

Testlerde concurrency üst sınırı, kısmi upstream hataları, tamamlanma sırasının
kararlı JSON anahtarlarına etkisizliği ve iptal sonrası permit serbest kalması
kontrol edilir.

## Uygulama durumu

`RadarHttp::send_text` semaphore permit'ini istek ve gövde okuma süresince tutar.
32 farklı loopback upstream ile testte gözlenen eşzamanlı iş 16 ile sınırlıdır.
Mevcut korelasyonlar sabit servis sayısı kullandığından `tokio::join!` korunur;
`FuturesUnordered`/streaming fan-out ancak hedefler çalışma anında dinamik hale
gelirse eklenir.
