# Pist GPUI beta (ön sürüm)

Bu, Pist'in GPUI pencereli **beta** sürümüdür. Normal sürüm değildir: GitHub'da "Latest" olarak işaretlenmez,
`pist update`, `ted update` ve `radar update` bu sürümü **almaz** ve bu exe kendini güncellemez
(güncelleme adresi ve sürüm etiketi gömülmemiştir; arka plan güncellemesi etiketsiz derlemede çalışmaz, bu betada `pist update` komutu da kapalıdır ve açık bir mesajla durur). Mevcut Tauri tabanlı Pist'in yerine geçmez.

## Yan yana deneme

* Beta kendi ev klasörünü kullanır: `PIST_HOME` verilmemişse `%USERPROFILE%\.pist-gpui-beta`. İlk açılışta
  yalnız mevcut `.pist\pist.toml` ayar dosyası (varsa, hedef yoksa) oraya kopyalanır; durum, kilit ve komut
  dosyaları paylaşılmaz. Böylece mevcut Pist'in dosyalarına ve komut sunucusuna karışmaz.
* Canlı sürüm dosyası TED, Radar ve Pist arasında ortaktır (`%USERPROFILE%\.live-versions.toml`). Beta ona
  **yazmaz**: `LIVE_VERSIONS_FILE` verilmemişse betanın klasöründeki `.live-versions.toml` kullanılır
  (ilk açılışta ortak dosyanın kopyasıyla başlar). Beta'da seçtiğiniz canlı sürümler TED'e ve mevcut Pist'e yansımaz.
* `PIST_HOME` elle verilirse onu kullanır; mevcut Pist ile aynı klasörü vermeyin.
* Aynı beta klasörü için ikinci bir beta penceresi açılmaz. İki farklı pencere aynı servisleri ve portları
  kullanmaya çalışırsa çakışır: mevcut Pist ile beta'yı aynı servisler için aynı anda çalıştırmayın.
* Beta'yı mevcut `pist.exe`'nin üstüne kopyalamayın; ayrı bir klasörde tutun.

## Sınırlar (denenmedi)

* Görünümün mevcut arayüzle karşılaştırılması yapılmadı.
* Türkçe klavye (IME dahil) elle denenmedi; yalnızca başsız birim testleri var.
* Kare süreleri ölçülmedi. Pist Tauri ile GPUI karşılaştırması [#241](https://github.com/IsaEs/rocket-science/pull/241) raporundadır ve görünür oturum ölçümü bekliyor.
* Pencere testi düzgün kapatmayı (pencereyi kapatıp çıkış) ve gerçek bir MCP `tools/call` çağrısını kapsamaz; takip kaydı: [#262](https://github.com/IsaEs/rocket-science/issues/262).
* Pencere açıkken CLI ve MCP testi (servis başlat/durum/durdur, MCP başlatma ve araç listesi) CI'de barındırılan Windows masaüstü oturumunda gerçek pencereyle koşar; gerçek masaüstünde elle denenmedi.
* GPU (DirectX 11) gerekir. Windows dışında desteklenmez.

## Bu sürümde kapatılan inceleme maddeleri

* "Portu boşalt" düğmesi bu betada **gizli** (süreç kimliği başlangıç zamanına bağlanıp sonuç doğrulanana
  kadar). Port doluysa servis başlamaz ve uyarı görünür.
* Kaydet ve yeniden başlat aynı sırada çalışır; durum değişikliğinden önce başlayan yoklama sonucu atılır.
* Başlat, yeniden başlat ve toplu başlat da aynı sıradan geçer, bekleyen bir kayıttan önce eski kaynakla çalışmaz.
* Kendi ev klasörü ve tek pencere kilidi (yukarıda); klasör kurulamazsa normal klasöre dönülmez, hata verilir. Komut sunucusu kapanırken geç gelen istek artık reddedilir.
* Yayımlanan exe, aynı commit üzerinde test edilip derlenen exe'dir; commit ve SHA256 sürüm notunun sonundadır.
