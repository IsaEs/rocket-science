# Gerçek yerel gözlem (TED → Ayarlar → Performans)

- **30 sn yerel ölçüm başlat** düğmesi, TED'in mevcut loopback daemon sürecinden
  en çok 16 örnek alır. Pencere içindeki diğer ekranlara geçip normal işinizi
  yapabilir, sonra ölçüm paneline dönebilirsiniz. Süre dolduğunda, hata/zaman
  aşımında, durdurulduğunda veya belge kapatıldığında örnekleme biter.
- CPU, aynı doğrulanmış işlem örneğinin artan CPU zamanının monoton duvar saati
  farkına oranıdır: tek mantıksal çekirdek %100. İlk/eksik/değişen kimlikli
  örnekler arasında oran bilinmiyor. Bellek o sürecin RSS/Windows Working Set
  değeridir; private/commit veya toplam makine belleği değildir.
- Zamanlayıcı geç kalması tarayıcının zamanlayıcı gözlemidir; VDI/işletim sistemi
  planlaması ve görünürlük etkileyebilir. Girdi, açılış veya iş listesi gecikmesi
  ölçmez. WebView, terminaller ve diğer süreçlerin kaynaklarını hesaplamaz.
- İçe aktarılan CI A/B raporu farklı bir kanıt kaynağı ve paneldir. Yerel örnekler
  sürüm kıyaslaması, gerçek tepe veya bellek kaçağı sonucu vermez.
- Uygulama bir iş yükü veya benchmark başlatmaz. Veriler yalnız aynı pencerenin
  belleğinde tutulur; uzak bağlantı, dosya yazma veya dışarı gönderme yoktur.
  Salt okunur HTTP gözlemi mevcut token/loopback denetimlerinden geçer ve çağıran
  tarafından PID veya hedef seçilemez. Arka planda sunucu örnekleyicisi yoktur.

Gerçek Windows/VDI'da kullanıcı kabulü gereklidir. Bu ilk ölçüm, WebView ve
terminal süreçlerini de kapsayan native süreç ağacı/etkileşim ölçümü değildir.

## UI / CLI / MCP kapsam istisnası

Bu ekran bir iş kuralı veya genel kaynak sorgulama aracı değil, açıkça
başlatılmış **interaktif UI gözlemidir**. HTTP örneğinin kapsamı çağrıyı
yanıtlayan daemon'un kendi işlemidir; zamanlayıcı gecikmesi ise çağrıyı yapan
aynı tarayıcı belgesine aittir. Ayrı bir `ted workspace` CLI veya stdio MCP
sürecinde `std::process::id()` kullanmak başka bir işlemi ölçer ve
aynı kanıt değildir.

Mevcut loopback HTTP GET `/api/performance/sample` yalnız zaten yetkili
TED oturumu tarafından erişilebilir; yeni CLI/MCP adı, hedef PID veya token
taşıma yolu eklenmedi. CLI/MCP işleyicisine UI oturum token'ını otomatik
okutmak, mevcut workspace okuma yetkisini daemon oturumu yetkisine
dönüştürür. Bu, sırf eşit arayüz sağlamak için yapılmamalıdır. Uzak ajanlara
token veya kullanıcı bilgisinin aktarılması da önerilmez. Bu nedenle
işletim sözleşmesindeki business-operation parity kapsamında yanlış bir
CLI/MCP eşlemesi yapılmaz. İçe aktarılan CI raporu hâlâ mevcut ayrı CLI
adapter'ının çıktısıdır. İleride aynı daemon'a farklı istemcilerden canlı
ölçüm gerekirse açık, ayrı ve gözden geçirilmiş yetkilendirme sözleşmesi
gerekir; tarayıcı gözlemleri yine GUI'ye özgü kalır.
