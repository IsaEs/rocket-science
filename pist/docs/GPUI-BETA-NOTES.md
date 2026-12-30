# Pist GPUI beta (ön sürüm)

Bu, Pist'in GPUI pencereli **beta** sürümüdür. Normal sürüm değildir: GitHub'da "Latest" olarak işaretlenmez,
`pist update`, `ted update` ve `radar update` bu sürümü **almaz** ve bu exe kendini güncellemez
(güncelleme adresi ve sürüm etiketi gömülmemiştir). Mevcut Tauri tabanlı Pist'in yerine geçmez.

## Yan yana deneme

* Ayar ve durum dosyaları `PIST_HOME` klasöründedir (varsayılan `%USERPROFILE%\.pist`). Beta'yı
  mevcut Pist'ten ayrı denemek için ayrı bir klasör kullanın: önce `.pist` klasörünü kopyalayın, sonra
  `set PIST_HOME=%USERPROFILE%\.pist-gpui-beta` ve `pist-gpui-beta-windows-x86_64.exe` çalıştırılır.
* Aynı `PIST_HOME` için ikinci bir GPUI penceresi açılmaz (uyarı verir). Ama iki farklı pencere aynı
  servisleri ve portları kullanmaya çalışırsa çakışır: ikisini aynı anda çalıştırmayın.
* Beta'yı mevcut `pist.exe`'nin üstüne kopyalamayın; ayrı bir klasörde tutun.

## Sınırlar (denenmedi)

* Görünümün mevcut arayüzle karşılaştırılması yapılmadı.
* Türkçe klavye (IME dahil) elle denenmedi; yalnızca başsız birim testleri var.
* Kare süreleri ölçülmedi. Pist Tauri ile GPUI karşılaştırması [#241](https://github.com/IsaEs/rocket-science/pull/241) raporundadır ve görünür oturum ölçümü bekliyor.
* Pencere içi CLI/MCP testi barındırılan Windows oturumunda bilgilendirme amaçlı çalıştırıldı; gerçek masaüstünde elle denenmedi.
* GPU (DirectX 11) gerekir. Windows dışında desteklenmez.

## Bu sürümde kapatılan inceleme maddeleri

* "Portu boşalt": yalnız onaylanan PID'ler kapatılır (alt süreçlere dokunulmaz), onaylanan port ve liste
  değiştiyse işlem yapılmaz, port boşalmadıysa servis başlatılmaz.
* Kaydet ve yeniden başlat aynı sırada çalışır; kayıt sürerken yoklama değişikliği ezmez.
* Aynı `PIST_HOME` için tek pencere.
