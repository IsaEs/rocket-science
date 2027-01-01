# Rocket Science: ortak Rust workspace ve Windows dağıtımı

Bu çalışma Hangar'a geçiş değildir. TED, Radar ve klasik Pist üç bağımsız süreç/EXE, üç CLI/MCP sözleşmesi ve mevcut konfigürasyonlarıyla kalır. Pist GPUI ayrı beta workspace ve kendi Cargo.lock dosyasını kullanmaya devam eder; stable pakete eklenmez.

## Derleme

Repo kökünden:

```sh
cargo build -p radar --release --locked
cargo build -p ted --release --locked
cargo build -p pist --release --locked
cargo test --workspace --locked
```

| Araç | Profil | Çıktı (Windows) |
| --- | --- | --- |
| Radar | release | target/release/radar.exe |
| TED | release | target/release/ted.exe |
| Pist | release | target/release/pist.exe |

Ürün sahibi 1 Ocak'ta EXE boyutunun kritik olmadığını belirtti. Üç araç Cargo'nun standart release profilini kullanır; Radar'ın önceki boyut odaklı ayarları ve Pist'in özel LTO/strip ayarları kaldırıldı. Boyut, çalışma hızı ve derleme süresi değişimi performans raporunda ölçülecek; daha hızlı olduğu henüz kanıtlanmadı. Debug çıktıları repo kökündeki target/debug içinde birleşir. Bir paketin alt klasöründen aynı komutlar çalışabilir. CARGO_TARGET_DIR özel bir yol olarak ayarlanmışsa çıktı o kökte olur. Kök lockfile tek çözüm olduğu için daha önce farklı sürümler kullanılan ortak bağımlılıklar birleşir; bağımsız eski lockfile'ların sürüm kümesi dışına yeni registry sürümü eklenmemiştir. Gerçek Windows koşuları ve performans karşılaştırması gereklidir.

## Dağıtım

Release workflow aynı üç ayrı Windows EXE'yi ve önceki sürümün SHA256SUMS biçimini korur. Smoke doğrulaması geçen bu dört dosyayı değiştirmeden rocket-science-windows-x86_64.zip içine koyar; ZIP içeriğini açarak hashleri yeniden karşılaştırır. Tek indirme isteyen kullanıcı ZIP'i çıkarabilir; tekil EXE'ler mevcut updater ve eski kurulumlar için release varlığı olmaya devam eder. Bu bir kurulum yöneticisi ya da çalışan programı değiştiren updater değildir. Elle güncellerken TED/terminal oturumlarını ve ilgili araçları kapatın. Mevcut ayar/durum dosyaları otomatik taşınmaz veya silinmez.

## Sınırlar ve kabul

- Varsayılan TED UI, CLI/MCP protokolleri, program isimleri, updater varlık isimleri ve sürüm tag'i korunur.
- Kök Cargo değişiklikleri TED/Radar/Pist ve birleşik test workflow'larını tetikler; GPUI ayrı tutulur. Eski sürümün kaynaklarını CI'da iç içe checkout eden native performance ve terminal upgrade referansları kök workspace dışında bırakılır, kendi manifest/lockfile ile derlenir.
- Windows CI, ses modeli, gerçek Radar+TED sentetik koşuları, native smoke, üç EXE hash ve ZIP içerik doğrulaması yapılmadan kararlı paket kabul edilmez.
- Tek executable/işlem, yeni AI veya browser test motoru, native ONNX modeli ve Hangar marka geçişi bu kapsamın dışındadır.
- Performans iyileşmesi vaat edilmez; aynı makinede önce/sonra derleme süresi, dosya boyutu, startup, RAM ve CPU ölçülür; gerekli durumda profiller/versiyonlar yeniden değerlendirilir.
