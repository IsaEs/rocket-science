# Ayarlar

Ayarların tamamı tek dosyadadır: `~/.pist/pist.toml` (Windows'ta `%USERPROFILE%\.pist\pist.toml`).
Uygulamada **Ayarlar**'dan düzenlenir; **Kaydet** dosyayı doğrular ve yazar. **Form** görünümünde her
ayar açıklamalı bir kutudadır (servisler ve kütüphaneler eklenip kaldırılabilir); **Dosya** görünümü
ham metindir. Formdan kaydederken dosyadaki yorumlar ve dokunulmayan satırlar korunur.
`PIST_HOME` ortam değişkeni `~/.pist` klasörünün yerini değiştirir.

Yazım [TOML](https://toml.io)'dur. Windows yollarında `/` kullan. En üstteki tek satırlık ayarlar
(`workspace`, `repos` …) ilk `[blok]` başlığından önce yazılmalıdır.

## Örnek

```toml
workspace = "C:/work"
repos = "C:/work/repos"
java = "C:/jdk-25/bin/java.exe"

[versions]
prefix = "release/*"
sort = "newest"

[services.gateway]
port = 8080

[services.shopping]
port = 8081
repo = "C:/work/repos/shopping-service"
jar_dir = "app/target"
build = "mvn -q -DskipTests package"
env = { SPRING_PROFILES_ACTIVE = "test" }

[services.frontend]
port = 5173
run = "npm.cmd run dev -- --port {port} --strictPort"
build = "npm.cmd ci"

[libs.integration]
build = "mvn -q -DskipTests install"
```

## Genel

| Ayar | Zorunlu | Açıklama |
|---|---|---|
| `workspace` | evet | Çalışma klasörü. Feature worktree'leri `<workspace>/.worktrees` altında aranır. |
| `repos` | hayır | Ana klonların klasörü. Yazılmazsa `<workspace>/repos`. **Repoları tara** buraya bakar. |
| `java` | hayır | Servisleri çalıştıran (ve build eden) Java. Yazılmazsa `PATH`'teki `java`. |
| `maven_repo` | hayır | Ortak Maven deposu. Yazılmazsa `~/.m2/repository`. Yalnız kütüphane worktree'si varken kullanılır. |

## `[versions]`: Canlı sürümler listesi

| Ayar | Varsayılan | Açıklama |
|---|---|---|
| `prefix` | yok | Yalnız adı bununla başlayan tag ve branch'ler listelenir. `release/*` ile `release/` aynıdır. `origin/` eki sayılmaz: `release/*`, `origin/release/1.2`'yi de bulur. |
| `sort` | `"newest"` | `"newest"`: yeniden eskiye. `"oldest"`: eskiden yeniye. |

Zaman: branch ve hafif tag için son commit'in, açıklamalı (annotated) tag için tag'in tarihidir.

`prefix` yazılmazsa bütün tag'ler ile `main`, `master`, `develop` ve `release…` branch'leri gelir.
Bir branch hem yerelde hem `origin`'de varsa yalnız `origin/…` gösterilir. Yeni branch'ler için
pencerede **Güncelle (git fetch)**.

### Seçilen canlı sürümler: ortak dosya

Pencerede seçtiğin sürümler `~/.live-versions.toml`'a yazılır (yeri `LIVE_VERSIONS_FILE` ile
değişir). Bu dosyayı radar (`radar live`) ve ted de okur; biri değiştirince diğerleri aynısını görür.
Elle de düzenlenebilir:

```toml
version = 1

[services]
order = "origin/release/PROJ-1_2027"
shopping = "v1.4.2"
```

Eski sürümde seçimler `~/.pist/state.json`'daydı; dosya yoksa ilk açılışta oradan taşınır.

## `[worktree]`: `pist worktree` ve **Worktree aç**

| Ayar | Varsayılan | Açıklama |
|---|---|---|
| `base` | `origin/HEAD` | Yeni branch'in çıkacağı yer, ör. `origin/develop`. Servis veya kütüphanede `base` yazılırsa o geçerlidir. `origin` yoksa repodaki açık hal. |
| `branch` | `feature/{profile}` | Yeni branch'in adı; `{profile}` profil adıyla (Jira anahtarı) değişir. |

Adında profil geçen bir branch zaten varsa (yerelde veya `origin`'de) yeni branch açılmaz, o kullanılır.
Birden fazla varsa hata verir; worktree'yi elle aç.

`fetch origin` başarısız olursa normal mod yereldeki (eski olabilir) ref'lerle devam eder ve sonuçta `warning` yazar.

**Katı mod** (`pist worktree PROJ-1 shop --from refs/heads/release/1.4 --origin-url <url> [--branch ad]`; MCP `worktree` için `from`/`origin_url`/`branch`): fallback yok. `origin` URL'si verilenle birebir aynı olmalı. Başlangıç tam SHA veya tam nitelikli uzak ref (`refs/heads/..`, `refs/tags/..`) olmalı; kısa ad, `origin/HEAD`, `HEAD`, yerel branch ve yerel tag kabul edilmez. Her çağrıda uzak branch/tag'ler `refs/pist-strict/` altına taze çekilir (fetch başarısızsa hata); SHA bu duyurulan ref'lerden erişilebilir olmalı. Yeni branch zaten varsa hata verir. `.worktrees/<profil>/<ad>` varsa: symlink olmayan, bu reponun kayıtlı worktree'si, tam görev branch'inde ve başlangıçtan türemiş olmalı; kirliyse sonuçta `dirty` yazar, dosyalara dokunulmaz. Açtıktan sonra HEAD/branch/kayıt doğrulanır. Hiçbir şey push etmez; tek servisle kullanılır. Katı modda `refs/replace` kapalıdır, `info/grafts` varsa reddedilir ve başlangıç commit'inin gerçek commit nesnesi olduğu doğrulanır. Fetch `origin` adıyla yapılır (URL argüman olarak geçmez, kimlik bilgisi süreç listesine sızmaz) ve fetch sonrası URL yeniden okunup doğrulanan değerle aynı olmadığı sürece reddedilir (URL'nin fetch sırasında sessizce değişmesine karşı tespit, değişmezlik garantisi değil); girdi SHA ise tam bir commit nesnesinin SHA'sı olmalı, annotated tag nesnesi reddedilir; geçici ref'ler çağrıya özel klasörde tutulup bitince silinir. Worktree yolundaki hiçbir ara klasör symlink olamaz, kanonik yol çalışma alanında ve aynı git dizininde kalmalıdır (açmadan önce ve sonra denetlenir). Servis adı açıkça verilmelidir (profil varsayılanı yok). Git çıktısı 8 MiB ile sınırlıdır. Bilinen sınır: zaman aşımı doğrudan git sürecini öldürür, SSH/credential yardımcıları gibi alt süreç ağaçlarını değil. **Ebeveyn profil + alt görev branch'i** (`--branch`): profil ebeveyn hikâyenin anahtarıdır (`.worktrees/<ebeveyn>/<servis>`), branch alt görevinkidir. Katı `worktree` ve `worktree-move` bu eşleşmeyi `.worktrees/<profil>/.branch-<servis>` dosyasına yazar; kayıt iki yerde tutulur (yanında ve reponun ortak git dizinindeki `pist-bindings/` altında): biri silinse de bağlılık sürer, çelişen veya okunamayan kayıt hata verir. Bağlı bir profilde çalıştırma/build öncesi klasörün o reponun kayıtlı worktree'si (symlink/bağımsız klon değil), aynı ortak git dizininde ve fiilen bağlı branch'te olduğu doğrulanır; uyuşmazlık veya eksik klasör hata verir, başka klasöre düşülmez. `pist start <profil> <servis> --expect <servis>=<branch>` (MCP `start` için `expect`) çağıranın (örn. TED paketinin) beklediği branch'i verir: bağlı veya açık legacy kayıtla aynı olmalı; tek başına izin vermez. Her iki branch kaydı da eksikse mevcut klasör/aday çalıştırılmaz; başka branch veya bağımsız klona düşülmez. Eski düzende (alt görev anahtarıyla açılmış) bir worktree otomatik taşınmaz: ebeveyn altında aynı branch'i açmak hata verir ve `pist worktree-move <eski-profil> <yeni-profil> <servis> --branch <ad>` önerir (yalnız CLI; MCP'de bilerek yok: taşıma kullanıcının başlattığı bir adımdır ve araç açıklaması ajanı durdurmaz. Bu, CLI/MCP eşitliğinin kayıtlı istisnasıdır; `--confirm-no-resumable-session` onayı da gerekir). Taşıma yalnız kullanıcı isteğiyle çalışır, Git'in `worktree move` komutunu kullanır; kaynak kayıtlı ve tam o branch'te, hedef boş olmalı; HEAD/index/izlenmeyen dosyalar korunur, kirli worktree taşınır ama sıfırlanmaz. Devam ettirilebilir bir ajan oturumunun kayıtlı cwd'si eski klasörse taşımayı erteleyin (TED oturum kayıtlarını yeniden yazmaz).

Aynı repoda eşzamanlı katı çağrılar işletim sistemi dosya kilidiyle sıraya girer (süreç ölünce kilit düşer); fetch 120 sn ile sınırlıdır. Git çağrılarında yalnız repoyu/config'i yönlendiren `GIT_*` değişkenleri (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_NAMESPACE`, `GIT_CEILING_DIRECTORIES`, `GIT_CONFIG*`) temizlenir; `GIT_SSH*`, `GIT_ASKPASS`, `GIT_SSL_*`, proxy ve `GIT_TERMINAL_PROMPT` korunur.

```toml
[worktree]
base = "origin/develop"
branch = "feature/{profile}"
```

## `[services.<ad>]`

`<ad>` repo klasörünün adıdır (harf, rakam, `-`, `_`, `.`). Noktalı adı tırnakla: `[services."shop.api"]`.

| Ayar | Zorunlu | Açıklama |
|---|---|---|
| `port` | evet | Servisin portu. İki servis aynı portu kullanamaz. Java'ya `-Dserver.port` olarak verilir. |
| `repo` | hayır | Klasör adı servis adından farklıysa veya başka yerdeyse ana klonun yolu. |
| `build` | hayır | Jar üreten komut. Varsayılan `mvn -q -DskipTests package`. |
| `jar_dir` | hayır | Jar'ın oluştuğu klasör (repoya göre). Varsayılan `target`; çok modüllü projede `modül/target`. |
| `java` | hayır | Bu servise özel Java. Build sırasında `JAVA_HOME` da buradan verilir. |
| `env` | hayır | Ortam değişkenleri. Değerde `{port}` servisin portuyla değişir. |
| `vmoptions` | hayır | JVM seçenekleri dosyası (`~/.pist`'e göre). Varsayılan `vm/<ad>.vmoptions`. |
| `run` | hayır | Yazılırsa servis jar değildir (ör. frontend); bu komut çalışır. `{port}` kullanılabilir. |
| `base` | hayır | Bu reponun worktree base'i (ör. `origin/main`); `[worktree] base`'i ezer. |

`run` olan serviste `build`, yalnız `node_modules` yoksa bir kez çalışan hazırlık komutudur.

## `[libs.<ad>]`

Servislerin kullandığı ortak kütüphaneler. Profilde kütüphanenin worktree'si varsa feature
servislerinden önce build edilir (Maven 3.9+ gerekir).

| Ayar | Açıklama |
|---|---|
| `repo` | Ana klonun yolu (varsayılan `<repos>/<ad>`). |
| `build` | Varsayılan `mvn -q -DskipTests install`. |
| `base` | Worktree base'i; `[worktree] base`'i ezer. |

## `[update]`: Otomatik güncelleme

```toml
[update]
auto = true                  # pencere açılınca yeni sürümü arka planda kur (varsayılan açık)
# repo = "sahip/repo"        # varsayılan: bu pist.exe'yi yayınlayan repo
# base = "https://github.com"  # ya da aynı yol düzenini kullanan bir ayna
# proxy = "http://proxy:8080"  # curl için; yoksa HTTPS_PROXY kullanılır
```

Yalnız yayın etiketiyle derlenmiş sürümler kendiliğinden güncellenir; yerel derleme için
`pist update --force`. İndirme Windows ile gelen `curl.exe` ile yapılır.

## `[ted]`: ted'e haber ver

```toml
[ted]
url_file = "C:/work/ted/.ted/daemon.url"   # ted'in durum klasöründeki daemon.url
```

Ayarlıysa bir servis beklenmedik kapandığında pist, yerel ted'e (yalnız 127.0.0.1) `pist.service_crashed`
tetiğini gönderir; ted'de bu adı dinleyen bir iş akışı varsa çalışır. Boş bırakılırsa hiçbir şey gönderilmez.
ted'in `[workflows] runner = true` olması gerekir. Gönderim beklenmez; ted kapalıysa yalnızca stderr'e not düşer.

## Gruplar ve gizlenen servisler

Bunlar `pist.toml`'a yazılmaz; penceredeki **Grupla / gizle** ile ayarlanır ve `~/.pist/state.json`'da durur.

- **Grup** (ör. `essential`, `notification`): Canlı listesinde ayrı bölüm olur; **Grubu başlat** / **Grubu durdur**
  ile topluca çalışır. Bir servis birden çok grupta olabilir.
- **Gizleme**: "Göster" işareti kaldırılan servis listede ve toplu başlatmada yer almaz. `pist.toml`'dan
  silinmez; aynı pencereden geri açılır. Çalışan servis, durdurulabilsin diye görünür kalır.

## Feature profili: worktree'den çalıştırma

1. Pist bağlı worktree'yi profil/servis için doğrular. Her iki branch kaydı da
   eksikse mevcut klasör veya profil adını içeren worktree otomatik çalıştırılmaz.
   Yeni bir klasör açarken Worktree aç mevcut normal base/branch ayarlarını
   kullanır ve Git repo/branch doğrulamasından sonra yeni branch'i bağlar; bu
   el ile profil hazırlığı, katı canlı SHA doğrulaması yerine geçmez.
2. Eski geçerli geleneksel worktree'yi taşımadan bağlamak için (doğru canlı SHA,
   güvenilir origin ve mevcut tam branch ile) katı komut kullanılır:
   `pist worktree PROJ-123 shopping --from <tam-SHA> --origin-url <URL> --branch feature/PROJ-456`.
   HEAD, index ve izlenmeyen dosyalar korunur; yanlış branch/repo reddedilir.
3. Bilerek farklı bir yerde açılmış eski worktree için Ayarlar → Dosya
   kısmına kullanıcı olarak tam profil/servis eşleşmesini yazın:

```toml
[worktree.legacy.PROJ-123.shopping]
path = "C:/work/legacy-shopping"
branch = "feature/PROJ-456"
```

   Yol mutlak olmalı, belirtilen servis veya kütüphanenin ayarlı Git reposuna
   kayıtlı bağlı worktree ve gerçekten o branch'te olmalıdır. Ana klon, bağımsız klon, detached
   HEAD veya sadece profil adını içeren branch kabul edilmez. Bir bağlı kayıt
   ile legacy tanımı aynı anda kullanılamaz; katı bağlama veya taşıma öncesi
   kullanıcı legacy tanımını kaldırmalıdır. Bu ayar tek profil/servis içindir,
   global gevşetme yoktur.
4. Feature servislerini seçip başlatın; aynı doğrulama ortak kütüphanelerin
   build'i için de uygulanır. Eksik/uyuşmayan kayıt UI'da engel olarak görünür;
   CLI/MCP'den verilen beklenen branch yalnızca ek doğrulamadır.
   Kapalı servis doğrudan başlatılamaz; kaynak/branch ve gereken kütüphaneler
   doğrulanmadan çalışan servis durdurulmaz. Build işçisi sıraya girdikten
   sonra yeniden doğrular; ayrı bir Git sürecinin build sırasında dosyaları
   değiştirmesini kilitlemez.

## vmoptions dosyaları

`~/.pist/vm/<servis>.vmoptions`; **Ayarlar** penceresinde JVM servisinin dosyasını seç.
`[services.<ad>] vmoptions` ile verilen yol kullanılır; boşsa varsayılan yol geçerlidir
(`PIST_HOME` ayarlanmışsa onun altında). Dosyanın gerçek yolu ekranda gösterilir.
**Form**: bellek (`-Xms`, `-Xmx`, `-Xss`), sistem özelliği (`-D`), `-XX` parametresi/bayrağı
ve diğer JVM seçeneklerini satır satır değiştir, ekle veya kaldır.
**Dosya**: yorumlar dahil tüm metni düzenle. Form sıralamayı ve dokunmadığın satırları korur.
**Kaydet** sonrası çalışan süreç değişmez; seçenekler servisin sonraki başlatmasında kullanılır.
Dosya dışarıdan değişmişse **Yeniden yükle** ile kontrol et; Pist eski metinle üzerine yazmaz.
Satır başına bir seçenek, `#` ile başlayan satırlar yorumdur:

```text
# bellek
-Xmx1g
-Dspring.profiles.active=test
```

## Eski ayarlar

`nexus`, `nexus_insecure_http`, `artifact` ve `tag` artık kullanılmaz; dosyada kalırsa yok sayılır.

**Seçili worktree'yi kaydetme:** Pist masaüstünde ilgili satırdaki **Worktree doğrula** düğmesi yalnız o profil/servisi inceler. Arka plan durum güncellemesi sırasında satır yeniden çizilse de aynı seçim için doğrulama sürer; profil veya servis kaynağı değişirse eski önizleme geçersiz olur. Gösterilen branch, yol ve repo için bir kez onay verirsen kayıt oluşturulur; code/HEAD/branch değiştirilmez ve süreç kendiliğinden başlatılmaz. Başlat düğmesi normal kontrollerle çalışır. CLI'da `pist worktree-adopt --target PROFIL/SERVIS` yalnız o kaydı listeler; `--only PROFIL/SERVIS=BRANCH --confirm` başka worktree'leri taramaz. TED'in kesin repo/branch/canlı SHA ile katı hazırladığı kayıtlar zaten kullanılır; belirsiz worktree otomatik benimsenmez.

**Kayıtsız worktree'leri toplu kaydetme** (`pist worktree-adopt`; yalnız CLI, MCP'de bilerek yok: `worktree-move` gibi kullanıcının başlattığı bir adımdır ve CLI/MCP eşitliğinin ikinci kayıtlı istisnasıdır). Branch kaydı olmayan her `.worktrees/<profil>/<servis>` klasörünü listeler: profil, servis, yol, gerçekte checkout edilmiş branch, repo (`origin`, kimlik bilgisiz) ve kirli olup olmadığı. Varsayılan hiçbir şey yazmaz. Kaydetmek için seçim ve `--confirm` birlikte gerekir: `pist worktree-adopt --only <profil>/<servis>=<branch> --confirm` (tekrarlanabilir; branch listedekiyle birebir aynı olmalı) veya `--all --code <liste kodu> --confirm` (atlanmayan tüm satırlar; kod, gösterilen listenin kısa özetidir: liste değiştiyse kod uyuşmaz, komut hiçbir şey kaydetmeden yeni listeyi gösterir, böylece yalnız görülmüş liste onaylanır). Listenin sonunda her seferinde şu not yazar: kayıt branch adını bağlar, worktree'nin doğru tabandan başladığını kanıtlamaz. `git status` `--no-optional-locks` ile çalışır (listeleme index dosyasını bile yenilemez). Kayıttan önce HEAD okunabilmeli ve iki kayıt yolu belirlenebilmelidir. Yazdıktan sonra HEAD (önce ve sonra pozitif), branch ve iki kaydın tam içeriği yeniden doğrulanır; herhangi bir hata veya uyuşmazlıkta iki kayıt silinir ve silindikleri okunarak doğrulanır. Silme doğrulanamazsa komut "GERİ ALMA TAMAMLANAMADI" ile kalan/bilinmeyen kayıtların yollarını söyler, başarı iddia etmez. Kayıttan önce her satır yeniden denetlenir: repo'nun kayıtlı ve detached olmayan worktree'si, aynı git dizini, symlink yok, `info/grafts` yok, geçerli branch adı, açık legacy tanımı ve mevcut kayıt yok; anlaşılmayanlar nedeniyle birlikte ATLANIR. Worktree'ye dokunmaz, taşımaz, sıfırlamaz; kayıt sırasında HEAD/branch değişirse kaydı geri alır. Bilinen sınır: ağ gerektiren denetimler (`origin` URL'sinin beklenenle eşleşmesi, başlangıç SHA'sından türeme) yapılmaz; bunlar `pist worktree --from <SHA> --origin-url <URL> --branch <ad>` ile tek tek yapılır. Listede gördüğünüz repo ve branch'i onaylamak kullanıcıya aittir.

`worktree-adopt` yalnız şunu kanıtlar: klasör, pist.toml'da tanımlı bir servis/kütüphanenin kayıtlı worktree'sidir ve şu anda listedeki branch'tedir. Doğrulanmış canlı (live) tabanı ve alt görev niyetini (hangi Jira alt görevinin bu branch olduğunu) kanıtlamaz; bunlar için `pist worktree --from <SHA> --origin-url <URL> --branch <ad>` ve TED paket bağı kullanılır. `--json` çıktısında `changed` yalnız gerçekten kaydedilen varsa true'dur; `failed[]` her hedefi hatasıyla verir, `rollback_incomplete` ve `residue_unknown` kalan/bilinmeyen kayıt olabileceğini ayrıca işaretler. pist.toml'da tanımlı olmayan servis `--only` ile bile kaydedilmez.
