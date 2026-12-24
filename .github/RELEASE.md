# Windows sürüm akışı

1. GitHub Actions → **release** → **Run workflow**: dal olarak `main` ve yeni bir sürüm etiketi seçin. Akış tamamlandığında yalnızca bir **taslak** oluşur; otomatik yayımlama yoktur.
2. Radar, TED ve Pist aynı commit ve etiketle derlenir. Ayrı Windows işi üç gerçek `.exe` için ağ erişimi engellenmiş geçici bir klasörde `--version`, `--help` ve `manual` çalıştırır. Yerleşik kılavuzun içerik ürettiğini de doğrular. Bu girişler uygulama ayarlarını yüklemez veya daemon başlatmaz. TED'in Windows derleme işi ayrıca sahte bir profil ile gerçek WebView2 penceresini, gizleme/yeniden açma ve tek süreçli arka planın tam çıkışta durmasını sınar. Kurumsal entegrasyon ve otomatik güncelleme akışı bu kontrollerden geçmez.
3. Taslak adımı üç dosyanın Windows'ta doğrulanan SHA-256 değerleriyle aynı olduğunu kontrol eder. Hedef commit'i, değişiklik notlarını ve varlıkları gözden geçirin. Gerekirse önce taslakta çalıştırma kontrolü yapın; ancak onaydan sonra **Publish release** seçin. Bu işlem TED'in otomatik güncellemesini tetikleyebilir.

Önceki çalışan sürümün üç `.exe` dosyasını ve `SHA256SUMS` dosyasını saklayın. Taslak oluşturma veya test başarısız olduğunda eski yayına dokunmayın.
