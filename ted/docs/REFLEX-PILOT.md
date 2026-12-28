# Reflex v2.8.4: yerel, sentetik ve opsiyonel aday ölçümü

**Karar: aday olarak güçlü; TED'e şu anda entegre etmeyin.** 20.000 dosyalık
sentetik corpus'ta sıcak, tam literal yol araması Git path-only referansından
yaklaşık 3,4–4,8 kat hızlı. 2.000 dosyada anlamlı üstünlük yok. Index kaynak
içeriğini depoluyor, 20.000 dosyada ~113 MiB ek disk ve foreground ilk index
~297 MiB maksimum RSS ölçüldü; 100 MiB hipotezini karşılamıyor. Kullanıcı hız
önceliği açısından bu gerçek bir tradeoff. Windows/VDI, izinli index policy
ve bakım değerlendirmesi bitmeden zorunlu EXE, kalıcı cache ya da adapter yok.

## Kaynak ve doğrulama

- Resmi [v2.8.4 GitHub release](https://github.com/reflex-search/reflex/releases/tag/v2.8.4),
  yayımlanma 17 Aralık 2026, exact kaynak
  [d5808f9d9d1a6835185dd7bd1a63d33b2835b7bd](https://github.com/reflex-search/reflex/tree/d5808f9d9d1a6835185dd7bd1a63d33b2835b7bd).
  [MIT LICENSE](https://github.com/reflex-search/reflex/blob/d5808f9d9d1a6835185dd7bd1a63d33b2835b7bd/LICENSE)
  ve [arayüz README](https://github.com/reflex-search/reflex/blob/d5808f9d9d1a6835185dd7bd1a63d33b2835b7bd/README.md)
  salt okunur incelendi.
- Yalnız resmi Mac ARM64 raw release asset
  [rfx-search-aarch64-apple-darwin](https://github.com/reflex-search/reflex/releases/download/v2.8.4/rfx-search-aarch64-apple-darwin)
  (41.840.672 byte) dış diskte özel scratch'e indirildi. [GitHub release API](https://api.github.com/repos/reflex-search/reflex/releases/tags/v2.8.4)
  digest ve indirilen binary SHA256 birbirine eşit:
  `0040ae4381ecb81d770a25208698daa1a06b180ff73135f16757655a0cdce527`.
  `file` Mach-O arm64, sandbox'ta `rfx --version` 2.8.4. Ad-hoc linker
  imzası görüldü; bağımsız yayıncı imzası veya transitive dependency audit
  değildir. Windows asset mevcut ve API digest sağlıyor, fakat indirilmedi
  veya çalıştırılmadı.
- TED source: [#122](https://github.com/IsaEs/rocket-science/pull/122), exact
  `15f9327a595315931df37e810a16289f8f0ed8b1` fixture exporter. Her source
  dosyanın **tam baytları ve yol seti**, oracle query/path seti ve git metadata
  yolu tekrar doğrulandı. İşletim sonrası değiştirdiğimiz tek sentetik
  kaynak restore edilip bütün corpus yeniden doğrulandı. Şirket workspace,
  hesap, credential veya gerçek repo indexlenmedi.
- Host: Apple M4 ARM64, 16 GiB, macOS 15.8.5, Apple Git 2.50.1 (Git-155),
  Python 3.13.7. Başka geliştirme/CI süreçleri de vardı; mutlak SLA veya
  izole Windows performansı değil. Ölçümlerin fail/pass timing gate'i yok.

## İzolasyon

Script sürümü ve SHA kontrolü yapar; indirme veya kurulum yapmaz. Yalnız
yeni, kullanıcıya özel dış disk scratch ve belirli `oracle.json` ile çalışır.
Yol seti, 2.000/20.000 tracked Java dosyasının sentetik kaynakları
ve oracle içeriği tekrar hesaplanır; fazladan dosya, symlink, farklı
git metadata scope, önceki index reddedilir.

macOS `sandbox-exec` default-deny profili: sadece exact rfx binary ve
Xcode git executable, gerekli OS/dyld bootstrap okuma, doğrulanmış
sentetik fixture root read-only; sadece o fixture'ın `.reflex` ve ayrı
HOME/TMPDIR yazılabilir. Network default-deny. CLI'ya host token ve env
geçmez, Git global/system config izole edilir. İki corpus için ayrı
profile; aynı operator'ın başka gerçek worktree'sine erişim yok.
Test executable izinleri yalnız sentetik denial probe profilinin parçası.
Gerçek pilot profilinde bu araçlar yok.

Her iki corpus'ta isolation probe **PASS**: içeride sentetik dosyayı okuma,
scratch dışı sentetik dosya okuma/yazma reddi, fixture kaynak yazma reddi,
kendi yerel loopback listener'ımıza bağlantı reddi. Bu, belirtilen
macOS deneyi için gözlem; sandbox-exec eski bir platform aracı,
genel Windows güvenlik sınırı veya kusursuz üçüncü parti runtime
izolasyonu garantisi değil. System bootstrap ve file metadata izinleri
vardır. AI/ask/pulse/MCP, remote mesh, gerçek repo veya kullanıcı ana
konfigürasyonu denenmedi. Kullanıcı cihazında global kurulum yapılmadı.

## Ölçüm, 27 Aralık 2026

Yeni index (OS dosya cache'i temizlenmedi), ayrı foreground index ölçümü ve
tüm detached symbol pass tamamlanmasını bekleme. Ardından aynı corpus'ta
her senaryo/limit 3 warm-up + 20 ölçüm. Tam Reflex JSON sonuçlarında ve
Git `grep -F -l -z` kontrollerinde AB/BA sıra dönüşümlü, oracle full path
seti her çağrıda birebir. Regex, whole-identifier semantiği veya
parse edilmiş AST araması değil: **case-sensitive `--contains`**.

Raw [reflex-paired-reference.json](../experiments/code-intelligence/reflex-paired-reference.json)
SHA256 `3f7acf209986afe1361c3fef4e8629a284c14829874f85cde46cb1d02ca4297d`.
Ölçülen script SHA256
`9617925cf4b0f20c32a977454f38de4351237437439515ca0389c606f03d6e2f`.
Tam raw sample, reported/approx/expected total, stale kanıtı orada.
Duvar saati (Python monotonic/perf-counter) subprocess + sandbox wrapper
+ stdout/stderr capture dahil, JSON parse ve oracle assertion ölçüm
dışı; throughput/sürekli daemon sorgusu ile aynı şey değil. RSS
macOS `time -l` direct command maksimum resident set size; user/system
CPU, process-tree peak ve detached worker RSS **ölçülmedi**.
Index boyutu unique logical file bytes (hard link çift sayılmaz), fiziksel
disk blokları değil; kaynak corpus ve git metadata hariç.

| Corpus | İlk index | Foreground index max RSS | Index başlangıcından symbol pass tamamlanana kadar | Ek index |
|---|---:|---:|---:|---:|
| 2.000 | 259,8 ms | 98,3 MiB | 439,7 ms (2.000 işlenen, 0 failure) | 11,29 MiB |
| 20.000 | 1.349,5 ms | 296,9 MiB | 2.450,3 ms (20.000 işlenen, 0 failure) | 112,76 MiB |

| Corpus / query | Tam dosya sonucu | Reflex complete P95 | Reflex ilk 50 P95 | Git complete *paths-only* P95 |
|---|---:|---:|---:|---:|
| 2.000 rare | 10 | 48,36 ms | 48,38 ms | 44,16 ms |
| 2.000 common | 2.000 | 48,25 ms | 48,31 ms | 48,45 ms |
| 2.000 miss | 0 | 48,36 ms | 48,42 ms | 37,15 ms |
| 20.000 rare | 100 | 90,89 ms | 90,75 ms | 307,31 ms |
| 20.000 common | 20.000 | 90,93 ms | 90,81 ms | 435,23 ms |
| 20.000 miss | 0 | 91,10 ms | 91,05 ms | 309,25 ms |

20.000 complete common JSON direct command max RSS **89,1 MiB**;
Git path-only **9,42 MiB**. İlk 50 Reflex common max RSS ~19,2 MiB.
Tam path seti semantiği eşdeğer; çıktı formatı eşdeğer değil (Reflex
JSON satır/preview, Git yalnız yol). O nedenle tablo, bu process-level
synthetic workload'un seçeneğe ilişkin ölçümü; TED'in security-checked
typed result/dirty snapshot/revision/CLI/MCP latency'sinin eşiti değil.
TED kendi parser, secret maskeleme ve permission/worktree invariantlarını
korur.

**Tamlık farkı:** 20.000 common `--limit 50` 50 unique oracle yolu,
`has_more=true`, `total=null`, `total_is_exact=false`,
`approx_total=20000`. İlk sayfa yaklaşık sayıyı tam sayım
kanıtı yapmaz. 20.000 rare ilk50 de tam değildir (100 oracle yolu, 50
dönüş). Full `--limit 20001` her complete query'de exact total ve
`has_more=false`. Testler duplicate, oracle dışı yol, eksik pagination,
approximate complete ve eski snapshot yanlışlığını reddeder.

**Dirty edit:** her iki corpus'ta önce marker miss/fresh; sentetik kaynak
değişince `--no-update` eski sonuç miss verdi ama `status=stale`,
`can_trust_results=false` işaretledi. Normal sorgu güncelleyip tek doğru
marker yolunu verdi; dosya restore sonrası fresh miss. 20.000 dosyada
normal edit query 151,0 ms, restore 144,2 ms; 2.000 için 208,0 ve 152,4 ms.
Stale rapordaki `complete=true` yalnız eski oracle'a birebir anlamına
gelir, current evidence değildir.

## Tekrarlama

Bu komutlar yalnız izole, yetkili Apple Silicon developer ortamı içindir;
her zaman yeni özel scratch (0700), gerçek repo dışında. #122
[export yönergesi](CODE-INTELLIGENCE-PILOT.md) ile 2.000 ve 20.000 ayrı
oracle/fixture üretin. Scratch'e resmi binary'yi indirip yukarıdaki
SHA256 ile doğrulayın; çalıştırmak için global PATH'e eklemeyin.
Script ayrıca tekrar doğruluyor. `TMPDIR` export sırasında dış diskte
o scratch'e yönlendirilmeli; başka insanların workspace'leri dahil edilmez.
Index önceki koşudan kalmışsa script reddeder; yeni fixture üretin.

```sh
python3 -m unittest discover -s ted/experiments/code-intelligence -p 'test_*.py' -v
python3 ted/experiments/code-intelligence/reflex_pilot.py \
  --scratch /isolated/private/reflex-pilot \
  --binary /isolated/private/reflex-pilot/bin/rfx \
  --oracle /isolated/private/reflex-pilot/export2k/RETAINED/oracle.json \
  --oracle /isolated/private/reflex-pilot/export20k/RETAINED/oracle.json \
  --out /isolated/private/reflex-pilot/results.json
```

Bu pilot script kullanıcı ürününe girmez. Sentetik fixture, binary ve
oluşan index çalışma alanındaki geliştirici scratch'te kalır; PR'da binary,
index veya kaynak corpus yok, yalnız script, test ve toplu raw numeric
evidence var. Pilot sonrasında yalnız bu kapsamlı scratch kaldırılabilir;
kullanıcı worktree temizliği veya OS kurulumuna dokunulmaz.

## Sonraki kabul (üretim adapter'ı değil)

Windows 11 x64/VDI'da aynı oracle, aynı-run AB/BA, cold+warm, defender ve
gerçek process tree RAM/CPU, disk bütçesi, stale detection, nofollow path
kontrolü, optional binary hash/license provenance ve izole index sınırı.
Reflex index tüm izinli içeriğin bir kopyasını taşır. TED'in varsayılan
salt okunur/disk'e kaynak kopyası bırakmama kuralını değiştirmek başka
bir tasarım/izin kararı. `contains` ve complete/partial/stale ayrımının
kanıtı, TED revalidation ve redaksiyonuna ek olmalı, yerine geçmemeli.
Aynı repo ama farklı worktree/HEAD/dirty state cache key ayrımı ve izin/version
policy çözülmeden kullanıcıya zorunlu veya otomatik index yok. Küçük repo
için mevcut arama korunmalı; büyük corpus'ta opsiyonel adayın ölçülebilir
kazancı var, ancak cold RAM/disk ve arka plan maliyetleri bilinçli
değerlendirilmeli.
