# Code Intelligence ve Structural Diff: opsiyonel araç seçimi

Karar: TED'in mevcut doğrulanmış SearchText/SearchSymbols/Impact,
Structural Diff ve PR Review Summary API'leri varsayılan olarak korunur.
Bu PR yeni bir runtime EXE, index daemon, depolanan kaynak cache'i, dependency
veya otomatik rewrite eklemiyor. Açık bulunan dar işlev: aynı dosya içinde
olası tekil, kesin bayt eşleşmeli callable ad değişimlerini, kesin rename
iddiası veya orijinal silme/ekleme satırlarının gizlenmesi olmadan göstermek.

## Aynı sentetik corpus, karşılaştırma protokolü

Mevcut `project_search_perf.rs` fixture'ı 500/2.000/20.000 tracked Java dosyası
üretir. Aynı fixture builder'ı kullanan `git grep -F -l -z` referansı harici
index olmadan tüm eşleşen **dosya yollarını** doğrular. Bu ayrı bir developer
ölçümüdür; Git'in tam yol listesi, TED'in ilk 50 satır eşleşmesi, sınırlı
snapshot doğrulaması ve partial taraması birbiri yerine geçmez.

```sh
# Scratch dış diske ayarlanabilir; release profile ile rapor üret.
cargo test --release --manifest-path ted/Cargo.toml --test project_search_perf report_search_text_timings -- --ignored --nocapture --test-threads=1
cargo test --release --manifest-path ted/Cargo.toml --test project_search_perf report_search_symbols_timings -- --ignored --nocapture --test-threads=1
cargo test --release --manifest-path ted/Cargo.toml --test project_search_perf report_git_search_pilot -- --ignored --nocapture --test-threads=1
```

`TED_GIT_PILOT_OUT=path.json` referans raporunu saklar. İlk çağrı, fixture
hazırlanır hazırlanmaz ölçülür; OS cache boşaltılmaz, "cold disk" değildir.
3 warmup ve 20 örnekten P50/P95/max ayrı raporlanır. Git path referansı
her sonuçta tam expected-path setini karşılaştırır. Normal test ayrıca
dirty marker eklendiğinde göründüğünü, kaldırıldığında kaybolduğunu doğrular.
Git'in oluşturduğu repo metadata'sı ve worktree zaten fixture'ın parçasıdır;
ek arama indeksi yoktur. Süre ölçümleri rapor-only, process-tree RSS ölçülmez
ve null yazılır; farklı machine/runner sayıları regresyon kıyası değildir.

### İlk yerel referans (27 Aralık 2026)

Mac ARM64, debug test wrapper, 20 örnek/senaryo; bütün örnekler tam yol
oracle'ına eşit. Aynı anda başka derlemeler de çalıştığından CI hedefi değil,
yalnız referanstır:

| Dosya | Rare P95 | Common P95 | Miss P95 |
|---:|---:|---:|---:|
| 500 | 11,7 ms | 12,6 ms | 11,3 ms |
| 2.000 | 35,5 ms | 29,1 ms | 49,3 ms |
| 20.000 | 569,4 ms | 437,8 ms | 442,2 ms |

20.000 tam miss 0 eşleşme, rare 100, common 20.000 yol döndürdü.
Git'in güvenlik ve çıktı semantiği TED'den daha dardır; bu sayı yeni
uygulama backend'i için otomatik seçim kararı değildir.

Opsiyonel aracı karşılaştırmak için **yalnız sentetik** fixture'ı bilinçli
olarak dışa aktar:

```sh
TED_PILOT_EXPORT_FILES=2000 cargo test --release --manifest-path ted/Cargo.toml --test project_search_perf export_code_intelligence_pilot_fixture -- --ignored --nocapture --test-threads=1
```

Windows PowerShell: önce `$env:TED_PILOT_EXPORT_FILES="2000"` atayın, sonra
aynı cargo komutunu çalıştırın. Gerekirse `TMPDIR` / `TEMP` / `TMP`
onaylı scratch volume'a yönlendirilsin. Terminalin yazdığı retained
dizinde `oracle.json` ve `workspace/.worktrees/DEMO-12/service` bulunur;
`structural/` dizini Java ve TS önce/sonra örnekleri içerir. Yalnız bu
dizinin synthetic kaynaklarını işleyin; ev/repo root, gerçek Jira/API,
credential veya kullanıcı worktree'si yok. Pilot sonrası o retained
synthetic dizini kaldırın.

## Araç başına değerlendirme

| Aday | Ölçülecek katkı | Kabul veya durdurma |
|---|---|---|
| Reflex | Tam literal rare/common/miss; ilk index, sıcak sorgu, dirty marker değişikliği; disk/RSS | Tam dosya yolu oracle'ı (substring semantiği); eski index veya farklı repo yanlış kanıt üretmemeli. Üçüncü parti index'i synthetic dışına yazdırma. |
| fff | Aynı corpus içinde dosya yolu keşfi ve varsa tam literal arama | Dosya adı/fuzzy arama, sembol/substring doğruluğu yerine kullanılmaz. Eksik semantik kapsamı ayrı raporla. |
| ast-grep | Aynı Java/TS örneğinde parser query ve kesin konum | Regex/text eşleşmesi ile AST semantiğini karıştırma; desteklenmeyen/parse hatasını açık ver; kaynak rewrite kapalı. |
| Difftastic | Structural fixture'da insan tarafından görülen syntax diff, değişen whitespace/literal | Bu aday CLI insan diff'i; TED typed rename/impact/commit kanıtı yerine otomatik hüküm olarak kullanılmamalı. |
| sem | Aynı immutable before/after fixture'da function/class değişimi ve ilişkili adaylar | Yerel-only; cloud/telemetry kapalı doğrulanamıyorsa çalıştırma. Kesin Git SHA/konum ve eksik dil durumunu kanıtlamalı. |

Bu araçlar bu PR'nin validation ortamında kurulu değil; sürüm, lisans,
platform ve SHA256 doğrulaması yapılmadan indirilmedi/koşturulmadı.
Bir aday onaylanırsa sabit sürüm ve tam binary kaynağını kaydet; önce
kullanıcının/kurumun izinli synthetic pilot'ında çalıştır. Her adayın
çıktısından izinli göreli dosya yollarını normalize et, duplicate ve path
escape kabul etme, `oracle.json` expected-path seti ile birebir karşılaştır.
Aynı corpus/runner'da hazırlık+ilk çağrı, 3 warmup, 20 sıcak ölçüm, tam scan
ve erken kesilmiş sonuçları ayrı raporla. Dirty marker ile ekle/sil ve
yeniden sorgula; süreç ağacının peak RSS/CPU ve ek disk boyutu ayrı ölçülür.
Parser fixture sonuçları declaration düzeyinde elle/fixture oracle'ı ile
kıyaslanır; whitespace, parse error, ambiguity, stale SHA testleri de mevcut
TED testlerinde var. Bağımlılığı ancak doğruluk, ölçülmüş hız ve Windows/VDI
bakım maliyeti birlikte kazanıyorsa ayrı incelemeyle ekle.

### #122 sonrasındaki bağımsız aday ölçümü

[Reflex v2.8.4 gerçek sentetik pilot raporu](REFLEX-PILOT.md):
resmi Mac ARM64 binary + SHA256, izole sandbox, 2.000/20.000 exact path
oracle, first-50 ve complete ayrı, dirty stale/auto-update doğrulandı.
20.000 sıcak complete P95 yaklaşık 91 ms; aynı koşu Git path-only
307–435 ms. Foreground cold index yaklaşık 297 MiB maksimum RSS,
unique index ~113 MiB. Windows/VDI, process-tree RSS ve kalıcı index
policy açık; zorunlu dependency/EXE veya gerçek repo indexleme yok.
