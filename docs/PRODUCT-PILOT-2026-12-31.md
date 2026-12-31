# Rocket Science · 31.2 ürün iyileştirme pilotu

Kaynak: 31 Aralık 2026 ürün incelemesi, v2026.12.31.2 (`d1af1423045b5d3308d25eabe85f9ec81c66e647`). Kullanıcı 31 Aralık 15:28 TSİ önerilerin uygulanmasını istedi. Hedef, daha fazla özellik değil, daha az zihinsel yük ve doğru karar. Klasik TED varsayılan; V3 isteğe bağlı, V2 korunur. Pist GPUI ayrı beta; TED ve Radar mevcut mimaride.

## Teslim ve kabul

| Öncelik | Değişiklik | Kabul kanıtı |
|---|---|---|
| P0 | Günüm karar sinyalleri | 0, 8, 9, 25 satır, son kaynak erişilemez; toplam ve erişilebilir satır sayısı eşit; genişletme yeni istek yapmaz; gizli kaynak sayısı görünür. |
| P0 | Kullanım kılavuzu | Gerçek Cargo sürümü, varsayılanlar, dış sistem yazma yetkileri ve tetikleyici/durdurma ayrımı; eski doküman sürüm kontrolü. |
| P0 | Pist çalışan kod kimliği | Temiz/kirli yerel klon, seçili tag+SHA, feature dal+SHA, eksik kimlik unknown; sonradan seçimi değiştirmek çalışan etiketini değiştirmez. |
| P1 | V3 engel yönlendirmesi | Tüm engelli, karma durum, bilinmeyen paket; doğru pakete navigasyon, yeni işlem veya Jira durum değişikliği yok. |
| P1 | Jira-first ilk kullanım | Windows hazır paket ve kaynak ayrı; asgari ayarlar, local doctor ve isteğe bağlı salt okunur kontrol; erişim yok, boş liste ve denenmedi ayrıdır. |
| P1 | TED/Pist bağlamı | İki servisli sentetik iş; yanlış dal, eksik kayıt ve bayat kanıt eşleşmiş görünmez. `--expect` ve açık onay korunur; otomatik çalıştırma yok. |

## Önerilen gerçek kullanım pilotu (henüz yapılmadı)

Gönüllü kullanıcılar, uygun kurum onayı ve kendi iş ortamlarında; gerçek Jira/Jenkins verisi, prompt, token, oturum geçmişi veya ekran kaydı toplanmaz. Bir test kişisi bile bir işlemin yetkisini yahut çalışan kod kimliğini yanlış yorumlarsa ilgili akış tekrar düzenlenir. Başarı hedefleri pilot hipotezidir, ölçülmüş sonuç değildir. Kişilerin performansını değil, ürün akışının kullanımını ölçün.

1. **Kurulum:** Hazır Jira erişimi ve indirilen Windows paketiyle beş yeni geliştirici. Başlangıçtan ilk atanmış işi veya doğrulanmış boş iş listesini görünceye kadar süre ve yardım gerekip gerekmediği. Hedef ≥4/5, ≤5 dakika, yardım olmadan.
2. **İşe dönüş:** Beş yeni + beş deneyimli geliştiriciye eşdeğer farklı sentetik işler, klasik ve V3 sırası dönüşümlü. Başlangıçtan doğru engeli ve sonraki adımı bulmaya kadar süre; hedef ≥9/10, ≤60 saniye; medyan süre mevcut sürüme göre ≥%25 azalma. Gerçek çalışma durumuna geçilmez.
3. **Güven:** Aynı on gönüllüden yerel kirli klon, doğrulanmış seçili sürüm ve feature çalıştırma kimliklerini yorumlamalarını, ayrıca okumayla deploy başlatmayı ayırmalarını isteyin. Hedef 10/10. Gerçek deploy başlatılmadan gösterim/provizyon edilmiş fixture kullanılır.
4. **Tekrar kullanım:** İkinci haftada isteğe bağlı anonim günlük: farklı üç iş gününde TED'e tekrar dönme. Önerilen hedef ≥6/10. Hatırlatma yok. Gönüllü günlük yalnız süre, görev sonucu ve yardım ihtiyacı içerir.

| anonim pilot kodu | sürüm / varyant | senaryo | süre (sn) | sonuç (doğru/yanlış/eksik) | yardım (evet/hayır) |
|---|---|---|---:|---|---|
| | | | | | |

Sentetik teknik testler gerçek VDI deneyimi, kurumsal erişim veya kullanıcı kazanımı kanıtı değildir. İlk üç P0 bulgu ve güven ölçütü kapanmadan geniş dağıtım kararı verilmemeli; yeni entegrasyonlardan önce mevcut iş akışı iyileştirilmelidir. Otomatik telemetri veya yeni dış veri gönderimi bu çalışmanın parçası değildir.
