# ADR-0003: Ölçüme dayalı yanıt ayrıştırma ve XHTML dönüşümü

- **Durum:** Kabul edildi
- **Tarih:** 2026-12-07

## Bağlam

HTTP katmanı yanıtları önce `String` olarak okuyor, JSON yanıtlarını da genel
`serde_json::Value` ağacına ayrıştırıyor. Confluence XHTML içeriği özel bir
tarayıcı ile Markdown'a çevriliyor. Büyük yanıtların ağ, gövde okuma, ayrıştırma
ve dönüştürme sürelerine etkisi henüz ölçülmedi.

## Karar

- Önce gerçekçi büyük Jira, Confluence, Graylog ve OpenShift yanıtlarıyla
  yanıt boyutu, gövde okuma zamanı, parse süresi ve tepe bellek kullanımı için
  benchmark tabanı oluşturulacak.
- `Value` yerine dar Deserialize struct'ları yalnızca profil ölçümünde anlamlı
  bellek veya gecikme kazanımı gösteren yollar için kullanılacak. Araçların
  dışarı verdiği JSON şekli geriye uyumlu kalacak.
- Confluence dönüştürücüsü mevcut XHTML, macro, CDATA, bağlantı ve whitespace
  testleri için davranış eşdeğerliği sağlanmadan değiştirilmeyecek.
- Streaming parser/rewriter ancak gövdeyi tümüyle belleğe almamak ölçülebilir
  fayda sağladığında seçilecek. `quick-xml` ve `lol_html` arasında tercih
  benchmark, XHTML uyumluluğu ve bakım maliyetine göre yapılacak.

## Sonuçlar

- Seçici ayrıştırma her endpoint için ayrı veri tipleri ve bakım yükü ekleyebilir;
  tüm API modellerini bir kerede dönüştürmeyeceğiz.
- `serde_json::Value` ile mevcut esnek çıktı korunur; yüksek hacimli yollar
  belirlenene kadar varsayılan olarak kullanılmaya devam eder.
- “Sıfır allocation” veya sabit yüzde performans kazanımı hedef/garanti değildir.
  Değişiklikler aynı fixture'lar ve ölçüm koşullarıyla karşılaştırılır.

## Uygulama durumu

P0 fixture'ında mevcut Confluence XHTML dönüştürücüsü 500 bölüm için yaklaşık
4.10–4.13 ms p50 ölçüldü. `collapse_whitespace` içindeki ara `Vec<String>` ve
satır kopyaları tek bir ön-ayrılmış `String` üzerinde bir geçişle değiştirildi;
çıktı parity testi eklendi. Aynı harness'teki dört sonraki koşuda p50 3.86–3.92
ms, p95 4.05–4.11 ms oldu (yaklaşık %5 daha düşük p50; paylaşımlı ortamda kesin
garanti değildir). JSON için dar struct'lara geçiş veya yeni XML bağımlılığı
ölçülebilir ek fayda kanıtlanmadığı için yapılmadı.
