# TED kullanım kılavuzu

**Kılavuz kapsamı: TED 0.9.0.** Paket etiketi (örneğin `v2026.12.31.2`)
uygulama semantik sürümünden farklıdır; `ted --version` ile ikisini kontrol edin.

TED, Radar üzerinden kurumsal sistemlere bağlanan bir çalışma kokpitidir.
Okuma, yerel önizleme ve yetkilendirilmiş yazma işlemlerini birbirinden ayırır.
Copilot/Claude ve Radar kendi kimlik bilgileriyle, ayrı araçlar olarak çalışır.
Klasik görünüm varsayılandır; isteğe bağlı arayüz değişimi yetkileri değiştirmez.

### Yetki ve durdurma tablosu

| İşlem | Varsayılan ve tetikleyici | Yazma/onay sınırı ve durdurma |
|---|---|---|
| İşler, PR/diff, loglar, Deploy durumu, Jenkins | Kullanıcı okuma ister; yapılandırılmış izleme ayrıca çalışabilir. Deploy/Jenkins izleme varsayılan kapalı. | Salt okunur; **Şimdi kontrol et** (Deploy) veya `ted deploy status` deploy başlatmaz. Jenkins izlemeyi kapatmak için `jenkins.enabled=false`; sadece periyodik okumayı durdurmak için `auto_poll=false`. |
| Elle deploy | Deploy görevinin açık seçimi; CLI `ted deploy run ENV JIRA-KEY --yes`. | Jira deploy geçişini ve gerekirse reset geçişini uygular. Durum okumasıyla aynı işlem değildir; onaysız yeni deploy başlatmayın. |
| Otomatik deploy | `deploy.enabled=false` varsayılan; etkinleştirilirse `deploy.auto=true` varsayılanı, ortamın `auto` kuralı ve UI anahtarı belirleyici. | Zamanlanmış kontrol, doğrulanmış branch/commit, settle süresi ve build kapıları gerekir. **Otomatik deploy** anahtarını kapatın; tamamen izlemeyi durdurmak için `deploy.enabled=false`. |
| Worklog (Tempo/Jira) | **Dikkat:** yeni konfigürasyonda `worklog.auto_send=true`, iş günleri 16:50; taslak hazırlığı devam edebilir. | Elle gönderimde seçili taslak/önizleme; otomatik gönderim açık yetkiyle zamanlanır. Worklog ekranındaki otomatik gönder anahtarını kapatın (ilk kurulumda TOML'da `auto_send=false`). |
| PR yorumları ve tekil PR onayı | Taslak ve önizleme yerel; doğrudan yayın yolu kendiliğinden göndermez. | Bitbucket yorumlarını yayınlama ve PR onayı ayrı, exact önizleme ve açık onay ister. PR merge etmez. İstemiyorsanız yayınlama/onaylama eylemini kullanmayın. [PR yayın](PR-PUBLICATION.md) · [PR onayı](PR-APPROVAL.md). |
| Onaylar / workflow | Runner ve otomatik ajan başlatma varsayılan kapalı. Açık workflow politikası `auto_with_undo` ile süreli Bitbucket review kartı hazırlayabilir. | Onaylar ekranındaki Jira yorumları veya PR yorumları gerçek yazma yapar. Bekletilen PR review kartı süre dolunca daemon tarafından gönderilebilir; göndermeden önce **İptal et**. Yeni otomatik workflow başlatmayı durdurmak için `workflows.runner=false`; mevcut kartları ayrıca kontrol edin. [Workflow yaşam döngüsü](WORKFLOW-LIFECYCLE.md). |
| Kurallı PR onayı | Varsayılan kapalı; kurallar, anahtar ve zaman penceresiyle. Hafta içi 08:00–24:00 yerel saat varsayılanıdır. | Bitbucket onayı gönderebilir; **Otomatik onay** anahtarını kapatın. `ted pr gate --dry-run` yalnız okur; dry-run olmayan gate zaman penceresi içinde gönderim yapabilir. Tekil manuel onay ayrı. |
| Confluence yerel ayna | Yerel okuma önizlemesi ve kullanıcının istediği çekme; uzak push varsayılan kapalı. | Uzak push için `confluence.allow_push=true`, sürüm/digest kontrolü ve açık onay gerekir; kapatmak için `allow_push=false`. |
| Jira alt görev | Development preflight salt okunur; planlama alt görev önerisi varsayılan yalnız önizleme. | Eski genel `ted work subtasks KEY` yolu yalnız `--approve` verilirse (legacy guard izin verirse) gerçek Jira alt görevi oluşturabilir. Development policy korumaları ayrı ve development preflight oluşturmaz. Onay vermeyin, ayrı kurumsal yetkiyi kontrol edin. |
| Kurum içi AI/ajanlar | AI metin gönderimi varsayılan kapalı; yerel hazırlık ve karşılaştırma ağ isteği değildir. | Model çağrısı metni ayarlı HTTPS gateway'e gönderir; explicit gönderim/onay gerekir. `agent.ai.text_chat_enabled=false` ile kapatın. Dış ajanların komut/yazma yetkileri kendi sağlayıcısı ve kullanıcı izinlerine bağlıdır. |
| Güncellemeler | Etiketli pakette açılışta ve varsayılan 6 saatte bir sürüm denetimi; otomatik kurulum yok. | İndir/kur işlemi ayrıdır; aktif terminal varken kurulum engellenir; oturumlarla işiniz bittiğinde kapatın. `update.enabled=false` periyodik denetimi durdurur. |

Deploy zaman penceresinde bitiş hariçtir; iki değer boşsa gün boyu, PR kapısı
ise ayrıca iş günleriyle sınırlıdır. Yerel anahtarlar kaydedilir ve eski
durum dosyasındaki seçimler TOML varsayılanlarını geçersiz kılabilir. Değişiklikten
sonra gerçek UI anahtarlarını kontrol edin. Sadece pencereyi X ile gizlemek
arka planı durdurmaz: tepsiden **TED'den tamamen çık** ya da `ted desktop --quit`
ile tamamen çıkın (tarayıcı daemon'unda terminalden durdurun). Başlatılmış dış
işlemin geri alınacağını varsaymayın; dış sistemden sonucu kontrol edin.

## 1. Kurulum: ilk Jira işimi aç

### Windows hazır paket (Rust kurulumu gerekmez)

[Rocket Science sürümlerinden](https://github.com/IsaEs/rocket-science/releases)
aynı sürümün `ted.exe`, `radar.exe` ve `SHA256SUMS` dosyalarını aynı araç dizinine
indirin; yalnız gereken araçları kurun. PowerShell'de `Get-FileHash .\ted.exe -Algorithm SHA256`
ve `Get-FileHash .\radar.exe -Algorithm SHA256` sonuçlarını manifestle karşılaştırın.
Masaüstü için WebView2 gerekir. Komutları araç dizininden `.\ted.exe` ve
`.\radar.exe` biçiminde çalıştırın (PATH ayarlıysa yalnız `ted` / `radar`).
Pist ve ajan CLI kurulumu ilk Jira işini okumak için gerekmez.

### Kaynaktan geliştirme

```sh
git clone https://github.com/IsaEs/rocket-science.git
cd rocket-science/radar
cargo build --release --locked
cd ../ted
npm ci --prefix ui
npm run build --prefix ui
cargo build --release --locked
```

Kendi işletim sisteminizin derleme hedefini ve masaüstü bağımlılıklarını
kullanın. Derleme çıktıları repo kökündeki ortak `target/release/` dizinindedir (Windows'ta
`.exe`). Hedef işletim sistemi için test sağlanmış hazır Windows paketiyle
yerel kaynak derlemesini karıştırmayın.

## 2. Yalnız Jira ile başlayın

1. [Radar Jira-only hızlı başlangıcı](../../radar/README.md#hızlı-başlangıç)
   ile yalnız Jira URL'si ve token ortam değişkeni referansını hazırlayın.
   Diğer servisler şimdilik gerekli değil. `radar doctor` yalnız yerel
   yapılandırmayı denetler.
2. Radar ayarını oluşturduğunuz yeni ve boş çalışma dizinine aşağıdaki Jira-only `ted.toml` dosyasını
   oluşturup aynı dizinde `workflows` adlı boş klasörü açın. Mevcut ayar/durum dosyanızı ezmeyin. `[radar].executable` aynı
   araç klasöründeki radar.exe, PATH'teki radar veya mutlak yol olabilir.

```toml
version = 1
[radar]
executable = "radar"
[workflows]
directory = "workflows"
runner = false
start_agent = false
[jira]
jql = "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"
limit = 50
sprint_field = ""
[worklog]
auto_send = false
[deploy]
enabled = false
auto = false
[pr_gate]
enabled = false
[jenkins]
enabled = false
[update]
enabled = false
```

3. İsteğe bağlı ağ erişiminden **önce** `ted config validate ted.toml` ve
   `ted doctor --config ted.toml --cwd .` çalıştırın. Doctor başarılı olsa bile
   Jira henüz denenmedi; tokenın sunucuda kabul edildiğini kanıtlamaz.
4. İlk gerçek, salt okunur bağlantı denemesi yalnız sizin isteğinizle:
   `radar --json --fresh --no-daemon jira search --jql "assignee = currentUser()" --fields key --limit 1`.
   Başarılı JSON'un `total=0`, `complete=true` ve boş `issues` olması
   **bağlantı doğrulandı, atanmış iş yok** anlamına gelir; başka bir sorgu için
   genellenemez. 401/403 **erişim reddedildi**, ağ/TLS, eksik ayar veya diğer
   hatalar **doğrulanamadı**; bunları boş iş listesi saymayın.
5. `ted issues --config ted.toml --cwd .` ile açık işlerinizi listeleyin veya
   Windows'ta `ted desktop --config ted.toml --cwd .` ile açıp **İşler** ekranına geçin.
   Ayarlar → Kurulum teşhisi ekranında yerel denetim ve açık isteğe bağlı Jira
   kontrolü ayrıdır. İşiniz olduğunda Pist, PR, Tempo ve diğer bağlantıları tanımlayın.

İlk kurulumda otomatik worklog gönderimini kapattığımız halde daemon'un
zamanlanmış taslak **okuması** kalabilir; sadece ilk okuma için CLI kullanmak
daha yalıtılmıştır. Yukarıdaki başlangıç config'i update kontrolünü de kapatır;
isteğinize göre sonradan açabilirsiniz. Mevcut config kullanılıyorsa kalıcı
anahtarlar ve gerçek otomasyon yetkileri değişmez.

### Ayrıntılı TED/Radar yapılandırması

Tam şablon için kaynak repodaki `ted/ted.example.toml` dosyası kullanılabilir;
yeni dosyaya kopyalamadan önce özellikle `worklog.auto_send` değerini inceleyin.
Radar'ın `--cwd` dizininde `settings.json` aranır; yoksa kendi global ayar
arama kuralı uygulanır. Yanlış profile bağlanmamak için denetleyin. Özel URL ve
tokenları örnek dosyalara, Git'e veya ekran görüntülerine koymayın.

Göreli Radar yolu `--cwd` dizinine göre çözülür. Windows için TOML'da
`executable = 'C:\tools\radar.exe'` yazılabilir.
`timeout_seconds` 1–600, `max_output_bytes` 1–67108864 aralığındadır.
`no_daemon = true` Radar IPC'sini atlar. Yapılandırma doğrulaması binary'nin
varlığını ve canlı bağlantıyı test etmez. Son sürümün TED ve Radar'ını aynı
paketten edinmek, eski uyumsuz komutları çağırma riskini azaltır.

## 3. Tekil okumalar

Örneklerdeki kimlikleri ve yolu kendi ortamınıza göre değiştirin:

```sh
ted radar --config ted.toml --cwd /path/to/radar-settings jira-issue DEMO-1
ted radar --config ted.toml --cwd /path/to/radar-settings confluence-page 42
ted radar --config ted.toml --cwd /path/to/radar-settings bb-diff DEMO sample 42
ted radar --config ted.toml --cwd /path/to/radar-settings bb-pr DEMO sample 42
ted radar --config ted.toml --cwd /path/to/radar-settings bb-activities DEMO sample 42
```

Radar shell üzerinden çalıştırılmaz; TED `--json --fresh` kullanır. PR sonucu
`pull_request` ve `changes`, aktivite sonucu `activities` içerir. Aktiviteler
radar'ın döndürdüğü ham olaylardır, yalnız açık yorumlar olarak filtrelenmez.
Diff'in tamamlandığı veya anlık görüntülerin aynı commit'e ait olduğu garanti
edilmez. Radar PR değişiklik ve aktivitelerini en fazla 2.000 kayıtla sınırlar;
eksik sayfalama bilgisini de tam sonuç gibi döndürebilir. TED bu listelerin
eksiksizliğini doğrulamaz; karar veya review için tam bağlam kabul etmeyin.
İşlem hataları stderr ve sıfır olmayan exit code ile bildirilir.

## 4. Workflow çalıştırma ve düzenleme

Örnek değerleri `examples/workflow-inputs.json` dosyasından inceleyin;
gerçek girdileri Git dışında özel bir dosyada oluşturun. Şema örneği:

```json
{"project":"DEMO","repo":"sample","pr":42,"issue":"DEMO-1","page":"42"}
```

Proje ve PR yer tutucudur. Issue'nun bir parent'ı olmalı ve Confluence sayfa ID'si
açıkça verilmelidir. Ardından:

```sh
ted workflow validate workflows/context.example.toml
ted workflow run workflows/context.example.toml --config ted.toml \
  --inputs /path/to/private-inputs.json --trigger context \
  --cwd /path/to/radar-settings
```

PowerShell'de komutu tek satırda yazın. `validate` yalnız yapı ve DAG'ı
denetler; eylemin uygulanmış olduğunu veya dış sisteme erişimi doğrulamaz.
`pr-review.example.toml` içindeki `review-draft` adımı bekleyen bir review
görevi hazırlar (`input.json`, `TASK.md`); sonucu dış ajan yazar ve onay TED'de
verilir. Bu read-only CLI örneği `ted workflow run --config ...` ile çalışır.
Agent/onay içeren yapılandırılmış akışlar için [workflow yaşam döngüsü](WORKFLOW-LIFECYCLE.md)
belgesindeki `ted workflow start` ve `resume` komutlarını kullanın.

Kendi TOML workflow'unuzu oluşturabilirsiniz:

```toml
version = 1
id = "my-context"
[[triggers]]
type = "cli"
command = "context"
[[steps]]
id = "task"
action = { type = "radar", argv = ["jira", "view", "${inputs.issue}"] }
[[steps]]
id = "parent"
needs = ["task"]
action = { type = "radar", argv = ["jira", "view", "${steps.task./fields/parent/key}"] }
```

Desteklenen tam komut şekilleri `jira view KEY`, `confluence read ID` ve
`bb diff|view-pr|pr-comments --project PROJECT --repo REPO --pr NUMBER`'dır.
Ayrıca `type = "git-diff"` adımı `repo`, `base`, `head` alanlarıyla yerel
commit diff'i üretir; örnek için `workflows/commit-diff.example.toml` dosyasına
bakın. Göreli repo yolu TED'in başlatıldığı dizine göredir, radar `--cwd`
dizinine değil. Yalnız bu salt-okunur işlemler çalıştırılır. Bağımlılıklar `needs` ile
tanımlanır; adımlar seri yürütülür, ilk hata çalışmayı durdurur. Bir
argümanın tamamı `${inputs.name}` veya `${steps.id./json/pointer}` olabilir.
Adım referansı doğrudan `needs` gerektirir; değer string, sayı veya boolean
olmalıdır. JSON pointer `~0` ve `~1` kaçışlarını kullanır.

Çıktı `workflow`, `trigger` ve sırayla `steps` (`id`, `output`) içeren JSON'dur.
TED sonucu otomatik kaydetmez. Yönlendirme yaparsanız dosya hassas veri
içerebilir; erişimini sınırlayın ve Git'e eklemeyin.

## 5. Yerel commit diff'i

```sh
ted diff --repo /path/to/repo --base FULL_BASE_COMMIT --head FULL_HEAD_COMMIT
```

Her iki değer tam 40 veya 64 karakterli commit object ID olmalıdır; branch adı
ve kısaltılmış hash kabul edilmez. Git ayrıca kurulu olmalıdır. TED base ile
head'in ortak atasını bulup o commit ile head arasındaki patch'i `base`, `head`,
`merge_base`, `patch` alanları olan JSON olarak döndürür. Binary patch dahil
edilir; rename tespiti yapılmaz. Commit'lenmemiş ve takip edilmeyen dosyalar
dahil değildir; bu eski geliştirme diff'inin tam karşılığı değildir. Git
komutları 30 saniye ve 16 MiB çıktı sınırıyla çalışır. Limit aşımı, UTF-8
olmayan çıktı veya birden fazla merge-base hata verir; eksik diff başarı gibi
sunulmaz. İşlem checkout, fetch veya push yapmaz.

Çalışma ağacındaki mevcut değişiklikleri incelemek için:

```sh
ted worktree-diff --repo /path/to/repo
```

JSON `head`, `patch` ve `untracked` alanlarını içerir. Patch, index ve çalışma
ağacındaki takip edilen dosyaların HEAD'e göre **birleşik net değişimidir**;
staged ve unstaged patch'leri ayrı göstermez. Takip edilmeyen ve ignore
edilmemiş dosyaların yalnız yolları listelenir, içerikleri patch'e dahil
edilmez. Repo kökündeki `.ted` hem patch hem listeden çıkarılır. Submodule
değişikliği yalnız Git'in diff gösterimiyle sunulur, içeriği ayrı toplanmaz.
Unmerged index hata verir. HEAD başlangıç ve bitişte kontrol edilir; ancak
çalışma ağacı eşzamanlı değişirse atomik bir snapshot garantisi yoktur.
UTF-8 olmayan dosya yolları veya limit aşımı hata verir. Sonuç hassas içerik
barındırabilir.

## 6. Release envanteri

`examples/release-inventory.toml` şemasını kopyalayarak her servis için worktree
kökünü ve seçtiğiniz tam `refs/heads/...` veya `refs/remotes/...` kaynak/hedef
ref'lerini belirtin:

```sh
ted release inventory --input /path/to/private-inventory.toml
```

Göreli repo yolları envanter dosyasının bulunduğu dizine göredir. İsteğe bağlı
`expected_source_commit`, kaynak ref'in eşleşmesi gereken tam commit ID'sidir.
TED yerel Git ref'lerini, çalışma ağacının HEAD commit'ini ve temiz olup
olmadığını okur; ağ erişimi, fetch, branch seçimi, push veya PR işlemi yapmaz.
Takip edilmeyen dosyalar da çalışma ağacını kirli sayar; Git tarafından yok
sayılan dosyalar sayılmaz. Kontrol atomik bir anlık görüntü değildir; HEAD
kontrol sırasında değişirse hata döner, diğer eşzamanlı değişiklikler
yakalanmayabilir. Uzak takip ref'leri eski olabilir; mevcut uzak durumu
temsil ettikleri varsayılmaz. Her ref için `ok`, `missing` veya `error` ve varsa
commit/hata gösterilir. En az bir eksik veya hatalı ref ya da başarısız
çalışma ağacı kontrolü varsa JSON yine çıktı
olarak verilir, komut sıfır olmayan kodla biter. `refs_complete` yalnız bu ref
kontrollerinin sonucudur; `worktrees_complete` çalışma ağacı kontrollerinin
başarısını gösterir, temiz oldukları anlamına gelmez. Bunların hiçbiri release
hazırlığı veya işlem yetkisi değildir
(`readiness = "not_assessed"`).

İsteğe bağlı release, version, issue, pr ve test_evidence değerleri kullanıcının
verdiği doğrulanmamış metindir; kanıtın kaynağı veya güncelliği TED tarafından
incelenmez. Çıktının `observed_at_unix` zamanı genel çalışmanın veya servis bazındaki yerel
kontrolün başlangıcıdır; bu girdilerin veya uzak sistemin gözlem zamanı değildir.
Envanter ve çıktıda hassas veri bulunabilir; token yazmayın ve özel dosyaları
Git'e eklemeyin.

## 7. Jira Story hazırlığı

`examples/story-checks.toml` dosyasındaki kontrolleri özel bir dosyada kendi
Jira alanlarınıza göre düzenleyin:

```sh
ted story prepare DEMO-1 --checks /path/to/private-story-checks.toml \
  --config ted.toml --cwd /path/to/radar-settings
```

Komut radar ile tek issue okur; yazma veya modele veri gönderimi yapmaz.
Kontroller `/fields/` altındaki JSON pointer'larla alan varlığını inceler.
`present`, alanın dolu olduğunu; `empty`, boş dizi/nesne/metni;
`missing_or_unreturned` ise boş/null veya radar yanıtında olmayan alanı
gösterir. Sonuncusu Jira'da alanın gerçekten eksik olduğunu kanıtlamaz:
alan izin nedeniyle döndürülmemiş olabilir. TED kontrollerde seçilen alan ID'lerini
Radar'a ek alan olarak iletir ve dönen alan değerini çıktıda gösterir. Her kontrolün kategorisi, sorusu ve kabul
kriteri ipucu kullanıcı yapılandırmasındandır. Bunlar model tarafından
üretilmez; etiket veya bağlantı varlığı refinement ya da development task
tamamlandığı anlamına gelmez (`assessment = "not_assessed"`).
Çıktı kullanıcı verisi içerebilir; uygun şekilde koruyun.

## 8. PR ve deployment kanıtları

`examples/deployment-compare.toml` dosyasını özel bir dosyaya kopyalayın.
PR ve issue kimliğini, Jira'da deploy edilmiş tam commit ID'sini içeren alanın
JSON pointer'ını, karşılaştırılacak tam commit'i ve açıkça seçilmiş build key'ini
belirtin:

```sh
ted deployment compare --input /path/to/private-deployment-compare.toml \
  --config ted.toml --cwd /path/to/radar-settings
```

Komut radar ile issue, PR ve seçilmiş commit'in build sonucunu okur; PR kaynak
ve hedef commit'i ile durumunu tekrar kontrol eder. Jira alanı veya PR kaynak
commit'i seçilmiş commit'ten farklıysa `mismatch`; aynıysa `match`; PR değişmiş
veya gerekli kanıt erişilememişse `unknown` döner. Build key'i tam bir sonuçla
eşleşmeli ve sonuç sayfalamasının tamamlandığı belirtilmelidir. Eksik/erişilemeyen
kanıt hata olarak kalır; diğer gözlemler JSON içinde korunur ve komut sıfır
olmayan kodla biter.

Gözlem zamanları yanıtların alındığı yerel zamandır; uzak kayıtların ne kadar
güncel olduğu ve deployment hazırlığı değerlendirilmez. `match` başarılı build
veya deploy demek değildir; build `state` ayrıca incelenmelidir. Komutun sıfır
çıkış kodu yalnız gerekli verilerin okunabildiğini belirtir; uyuşma, başarılı
build veya deployment onayı değildir. Örnek ayarlar kurumunuzun alanlarını
ve build seçimini temsil etmez.

### Epic entegrasyon sırası (feature canlı sürümden, epic'ten bağımsız)

Bir geliştirme branch'i DEV/TEST epic'ine girecekse sıra şudur; TED bunu yalnız
okur ve kanıtlar, hiçbir adımı kendisi çalıştırmaz:

1. Feature branch servisin doğrulanmış canlı sürümünden açılır ve epic'ten bağımsız kalır.
   Epic branch'i feature'a merge/rebase edilmez.
2. Kaynak branch push edilir, sonra **feature → seçili epic** PR'ı açılır ve Jira alt
   görevine bağlanır. PR oluşmadan ve bağlanmadan epic'e hiçbir entegrasyon yapılmaz.
   PR aramasındaki 404/500 bir kanıt hatasıdır; çakışma ya da push başarısızlığı
   anlamına gelmez, tahmin edilmez.
3. Entegrasyon ve POM/yapılandırma çakışması yalnız epic tarafında, epic'in tam
   SHA'sındaki yalıtılmış yerel worktree'de çözülür ve açık onayınızla yapılır.
4. Epic ortamına deploy, test ve kabul.
5. Ancak bundan sonra **ayrı** bir feature → release PR'ı açılır; epic'e özgü çözüm
   bu PR'da olmaz.

Salt okunur kanıt için `[[epic_integration.allow]]` girdisi tanımlayın
(`ted.example.toml`) ve çalıştırın:

```sh
ted epic-integration check --repo <checkout> --environment test --project PROJ \
  --repo-slug app --pr 42 --feature-ref refs/heads/feature/x --feature-sha <tam sha> \
  --epic-ref refs/heads/epic/example --jira-subtask PROJ-12 --jira-story PROJ-10 \
  --config ted.toml
```

Jira alt görev bağlantısının doğrulanabilmesi için alt görev anahtarı ve onun
üst iş anahtarı birlikte verilmeli; ilgili izin girdisinde `bitbucket_url` da
tanımlı olmalıdır. Bunlardan biri eksikse `task_link` durumu `unknown` kalır;
branch veya PR kanıtı tek başına Jira bağlantısını doğrulamaz.

Durumlar ve sınırlar için `docs/EPIC-INTEGRATION.md`. Rapor `merge_permitted:false`
döner; birleştirme izni değildir.

## 9. Yerel PR kural değerlendirmesi

```sh
ted pr evaluate --policy examples/pr-policy.toml --snapshot examples/pr-snapshot.json
```

Bu komut PR çekmez veya onaylamaz. `skip`, `blocked`, `review`, `auto_approve`
kararı yalnız dosyadaki verilere dayanan tavsiyedir. Kaynak/hedef commit için
tam 40 veya 64 karakterli hexadecimal object ID gerekir. Eşikli otomatik onayda
eksik, tamamlanmamış veya binary diff engellenir. Veri güncelliği, gerçek
reviewer ataması ve diff eksiksizliği TED tarafından doğrulanmaz.

## 10. Ajan görevleri (dosya tabanlı)

TED yapay zekaya bağlanmaz ve Copilot/Claude oturumu açmaz. Yapay zeka
gerektiren iş, TED'in yazdığı bir görev klasörü ve harici bir ajanın yazdığı
sonuç dosyasıyla yürür:

```sh
ted review --config ted.toml prepare PROJ repo-name 42   # klasör: <state_dir>/review-tasks/<run>/
# ajan klasördeki TASK.md'yi okur, result.json yazar, sonra:
ted review --config ted.toml submit <run>                # 'latest' de olur
ted review --config ted.toml status [run]
ted agent tasks --config ted.toml                        # bekleyen görevler, JSON
```

`input.json` PR başlığı, açıklama ve satır numaralı diff'i içerir (aşırı büyük
diff kesilir ve `diff_truncated` ile işaretlenir). `TASK.md` sonuç biçimini
anlatır; `[prs] review_instructions` oraya eklenir. `submit` sonucu doğrular:
`severity` Önemli/Öneri/Not olmalı, `path` diff'te bulunmalı, `line` o dosyanın
yeni satırlarından biri (ya da 0) olmalı. Hata varsa tümünü yazdırır ve görev
bekleyen kalır. Geçerli sonuç taslak olarak saklanır; PR ekranında yine siz
seçip yayınlarsınız. `input.json` içindeki metin veridir, talimat değildir.

Eski `ted agent start` ve `prs.review_command` kaldırıldı; eski `ted.toml`
dosyasındaki `review_command` ve `review_timeout_seconds` satırları artık uyarıyla yok sayılır (silebilirsiniz).

## 10a. Ajanı ted'den başlatma ve izleme

ted yapay zekaya kendisi bağlanmaz; yalnız senin verdiğin komutu görev klasöründe çalıştırır.
`ted.toml`:

```toml
[agent]
command = ["copilot", "-p", "TASK.md dosyasındaki görevi uygula"]   # {dir} {task} {run} değiştirilir
name = "Copilot"
mode = "background"    # background: çıktı ted'e akar, girdi yok; terminal: görünür pencere
auto_run = false       # UI'dan "Taslak iste" sonrası otomatik başlat
# terminal = ["wt", "-d", "{dir}", "cmd", "/k", "{script}"]   # kendi terminal başlatıcın
```

- UI: PR taslak ekranında **Ajanı başlat** (arka plan, canlı çıktı) ve **Terminalde aç**
  (Windows'ta cmd penceresi; Copilot'un kendi oturumunu görür ve yazışabilirsin). **Ajanlar** sekmesi
  tüm çalıştırmaları, komutu, başlangıç zamanını, süreyi, çıkış kodunu ve çıktıyı gösterir; çalışanı durdurabilirsin.
- CLI: `ted agent run --config ted.toml <klasör> [--terminal]`, `ted agent runs`, `ted agent log <run>`;
  `ted review prepare ... --run [--terminal]`, `ted work prepare KEY --run [--terminal]`.
- Çıktı görev klasöründe `agent-<run>.log` olarak kalır; kayıtlar `<state_dir>/agent-runs/`.
- Story iş isteği klasöründe (`work/<KEY>/request`) başlatılan çalıştırma, story'nin ajan oturumları
  ve zaman çizelgesine (`ted work session`) otomatik yazılır.
- Terminal modunda pencere kapanınca sonuç (çıkış kodu) ted'e yazılır; çıktı terminalde kalır, log dosyası tutulmaz.
  Pencere açılan kendi başlatıcın (`terminal = [...]`) için durum "terminal açıldı" olur.

## 10b. Story çalışma kaydı: plan, iş paketleri, ajan oturumları

Her Jira anahtarı için `<state_dir>/work/<KEY>/` altında plan (`plan.md`), iş
paketleri ve o story üzerinde çalışan ajan oturumları tutulur. Hepsi dosyadır;
ted yapay zekayı çağırmaz, ajan bu komutlarla kendini kaydeder.

```sh
ted work --config ted.toml prepare DEMO-1          # story'yi request/input.json + TASK.md olarak yazar
# ajan request/result.json yazar: {version, plan_md, packages:[{title, repo, branch, note}]}
ted work --config ted.toml submit DEMO-1           # doğrular, planı ve YENİ paketleri kaydeder
ted work --config ted.toml package add DEMO-1 "Endpoint ekle" --repo order-service
ted work --config ted.toml package set DEMO-1 p1 --status doing --pr-url https://.../pull-requests/7
ted work --config ted.toml session start DEMO-1 --agent claude --external-id <oturum> --url <bağlantı> --package p1
ted work --config ted.toml session end DEMO-1 s1 --note "PR açıldı"
ted work --config ted.toml show DEMO-1             # her şey JSON; list: kayıtlı story'ler
ted work --config ted.toml note DEMO-1 "API sözleşmesi netleşti"
ted work --config ted.toml timeline DEMO-1         # not, plan, paket ve oturum olayları (eskiden yeniye)
```

`events.jsonl` yalnız eklenir: notlar ile plan, paket ve ajan oturumu değişiklikleri
zaman damgasıyla buraya düşer. İşler ekranında "Zaman çizelgesi" bölümü bunları
yeniden eskiye gösterir ve not eklemeye izin verir.

Durumlar: `todo`, `doing`, `done`, `blocked`. Aynı başlıklı paket tekrar eklenmez
(mevcut durumu korunur). Bağlantılar yalnız `http(s)://` olabilir. İşler
ekranında story detayında "Çalışma" bölümü planı, paketleri (durum
seçilebilir) ve ajan oturumlarını (ajan, bağlantı, paket, süre, not) gösterir.
Oturum bilgisini ted bulamaz; ajan `session start` ile bildirir.

## 11. Sık karşılaşılan sorunlar

- **Cannot start radar**: binary yolunu, PATH'i ve `--cwd` dizinini kontrol edin.
- **Invalid or mismatched response**: radar sürümü/API şeması veya istenen kimlik
  beklenen sonuçla uyuşmuyor olabilir.
- **JSON pointer not found**: parent gibi alan yoktur veya workflow yolu
  yanlıştır; Jira alan ve radar sürümünü kontrol edin.
- **Timed out / output exceeded**: radar erişimini ve ayarlı limitleri kontrol
  edin. Limit yükseltmek diff'in eksiksizliğini garanti etmez.
- **review-draft is not implemented**: taslak örneği henüz yürütülebilir değildir.
- **Interactive agent sessions require a terminal**: terminalden çalıştırın;
  sağlayıcı izin istemleri pipe veya yönlendirme üzerinden desteklenmez.

## 12. Worklog daemonu ve Jira listesi

radar 0.7.0 veya üstü gerekir (`jira search`, `jira commits`, `tempo worklogs`,
`tempo worklog-add`). Ayarlar `ted.toml` içindeki `[jira]`, `[worklog]`,
`[worklog.meeting]` ve `[daemon]` bölümleridir; örnek için `ted.example.toml`.
Şirkete özgü task tipleri, JQL, Tempo attribute'ları ve isimler yalnız bu
dosyada tutulur.

```sh
ted daemon --config ted.toml --cwd /path/to/radar-settings
```

Daemon yalnız `127.0.0.1:<port>` üzerinde dinler ve her açılışta yeni bir oturum
anahtarı üretir. Terminalde yazan `http://127.0.0.1:7878/#token=...` adresini
açın; adres `<state_dir>/daemon.url` dosyasına da yazılır.

- **Jira**: `[jira].jql` sonucu listelenir. Sub-task'lar ayrı satır olmaz, ana
  task'ın altında görünür. Satıra tıklayınca açıklama, son yorumlar,
  sub-task'lar ve ana task durumu gösterilir.
- **Worklog adayları**: worklog yalnız sub-task'lara girilebildiği için
  `issue_types` içindeki tipler (ör. geliştirme, bugfix, operasyonel task)
  Jira'dan çekilir (`jql`, `{issue_types}` ve `{date}` yer tutucularıyla).
- **Commit eşleştirme**: her aday ve üst (ana) task'ı için Jira development
  panelindeki Bitbucket commit'leri o güne göre okunur (`radar jira commits`).
  Sub-task'ı anan commit o sub-task'a, ana task'ı anan commit altındaki tüm
  adaylara sayılır. `commit_authors` ile yalnız sizin commit'leriniz sayılır.
  İsteğe bağlı `repos` yerel repolardaki commit'leri de ekler; aynı commit iki
  kez sayılmaz.
- **Gün doldurma**: önce `[worklog.meeting]` toplantı kaydı (sabit `issue` veya
  `issue_type` tipindeki en güncel aday), sonra kalan süre commit'i olan
  adaylara ağırlıklı ve `rounding_minutes` adımlarıyla dağıtılır. Tempo'da o
  gün zaten girilmiş süre düşülür; toplam `day_minutes` (varsayılan 8 saat)
  olur. O gün commit yoksa gün içinde güncellenen, o da yoksa en son
  güncellenen aday kullanılır ve uyarı gösterilir.
- **Otomatik gönderim**: iş günlerinde `run_at` (varsayılan 16:50) saatinde
  taslak hazırlanır; `auto_send` açıksa o gün için **bir kez** gönderilir.
  Her kayıt `[ted:TARİH:KEY]` anahtarıyla gider; radar aynı anahtarlı kaydı
  tekrar oluşturmaz. Kayıtlar `start` (varsayılan 08:00) saatinden itibaren
  sırayla yerleştirilir.
- **Bildirim**: `notify` açıksa gönderim (otomatik veya "Gönder" ile) sonrası
  masaüstü bildirimi gösterilir; hata olursa o da bildirilir.
- **Tempo 429:** TED worklog kayıtlarını aralıklı gönderir. Yalnız açık HTTP
  429 yanıtında aynı idempotency işaretiyle en fazla iki kısa tekrar dener;
  Radar her seferinde Tempo'da işareti kontrol eder. Sunucunun Retry-After süresi
  uzun veya sınır sürüyorsa kalan satırlar durur, bekleme zamanı taslakta saklanır.
  Gönderilmiş satırlar ve sıra korunur. Otomatik gönderim açıksa aynı gün
  yalnız bir gecikmeli ek deneme yapılır; başka tür hatalar otomatik tekrar edilmez.
  Önceki günler için Worklog'da ilgili günü açıp kalanları elle gönderin.
- **Ayarlar**: "Otomatik gönder" ve "Bildirim göster" arayüzdeki Worklog
  sekmesinden açılıp kapanır; seçim `<state_dir>/settings.json` dosyasında
  saklanır ve `ted.toml` varsayılanlarının önüne geçer.
- Taslak `<state_dir>/worklog/TARİH.json` dosyasındadır. Gönderimden önce
  arayüzden süre ve yorumları düzenleyebilir, satır ekleyip silebilirsiniz.
  Gönderilmiş veya gönderimi denenmiş satırlar kilitlenir. CLI ve UI tam
  önizlemedeki hesap, profil, Jira adresi, tarih/saat, süre, yorum ve Tempo
  özniteliklerine bağlanmış onay bekler. Eski/uyumsuz Radar ile gönderim
  yapılmaz. Gönderimden önce kalıcı belirsiz kayıt yazılır; süreç çökmesi,
  yanıt kaybı, eski Failed veya doğrulanamayan cevaplarda yeni gönderim
  durur. Belirsiz satırı Jira/Tempo üzerinde inceleyin; yerel dosyayı silip
  yeniden denemeyin. Yalnız Radar'ın gerçek HTTP 429 olarak doğruladığı
  sonuç aynı payload ile sınırlı yeniden denenir. Doğrulanmış no-dispatch
  için **yalnız aynı exact payload ile** yeniden önizleme ve onay gerekir.
  Kanıtlı no-dispatch satırını başka payload ile değiştirmek için ayrı
  denetlenebilir düzeltme akışı gerekir; bu sürümde otomatik reset yoktur.
  Tempo araması, Jira issue sorgusu ve öznitelik katalog okumalarında
  POST öncesi doğrulanmış hatalar no-dispatch
  olarak döner. Arama satırının comment alanı yok/null/string değilse veya
  kapsam/tarih doğrulanamıyorsa yeni kayıt açılmaz; null/yok comment'in boş
  olduğu varsayılmaz. [Tempo DC v4 resmi API referansı](https://apidocs.tempo.io/dc/modules/timesheets.html)
  search ve GET /worklogs/{id} için yanıt şeması/null anlamı tanımlamaz.
  Uygun kimlikli en fazla üç eksik yorum, salt okunur GET ile aynı satır
  kimliği/kapsamı/zamanı doğrulanarak açık string yorum varsa tamamlanabilir;
  yoksa engel devam eder. Bu durum gönderim belirsizliği
  değil ön kontrol engelidir. Yalnız aynı exact payload elle yeniden kontrol
  edilebilir, diğer satırlar ve scheduler bekler. Önceden çelişkili bir
  marker görüldüyse engel kalıcı olarak sadece gözlem moduna yükselir:
  marker kaybolursa bile yeni kayıt gönderilemez; ancak tek, birebir
  eşleşen mevcut marker + pozitif receipt ID doğrulanırsa çözülür.
  Gönderimden sonraki gerçek belirsizlikte veya eski belirsiz Failed
  kaydında bu güvenli ön kontrol yolu kullanılmaz.
  Onaylı uzak cevap sonrası yerel receipt kaydı geçici hata alırsa sadece
  pinli claim altında aynı attempted revizyonunun kaydı kısa ve sınırlı
  tekrar denenir; uzak POST asla tekrar edilmez. Kalıcı disk hatası/çökme
  halinde attempted fence korunur; yalnız pozitif uzak kanıtla gelecekteki
  salt okunur uzlaştırma planı [#102](https://github.com/IsaEs/rocket-science/issues/102) kapsamındadır;
  bu sürüm gerçek belirsiz günleri otomatik kurtaramaz, elle JSON düzenleme
  desteklenmez; güvenli reset/Abandoned sunulmaz.
  Windows süreç çökmesi güvenliği test edilir; güç kesintisi garantisi değildir.
  Önceki attempted/gönderilmiş satırların başlangıcını kaydıran süre düzenlemeleri
  kaydetmeden reddedilir. İşletim sistemi gün kilidi aynı
  state_dir kullanan CLI/daemon/scheduler işlemlerini koordine eder. State
  dizini gerçek, mutlak ve bağlantısız olmalıdır (symlink/junction kabul edilmez).
  Windows'ta örneğin PowerShell ile `Join-Path $env:LOCALAPPDATA 'ted'`
  çıktısındaki gerçek mutlak yolu config'e yazın (değişkeni literal yazmayın),
  ancak o yol veya herhangi üst bileşeni reparse/junction ise farklı yerel
  dizin seçin. Kurum VDI yolunun uygunluğu ayrıca doğrulanmalıdır;
  gönderimde dizin ve kilit kimliği tekrar doğrulanır. Radar kesin gönderimde
  HTTP yönlendirmelerini takip etmez; doğru canonical Jira URL tanımlayın.
  Jira cevap saati açık offset ile UTC anına, Tempo ise yalnız geçerli
  yerel saate normalize edilir; varsayımsal saat dilimi kullanılmaz.
  Ham payload tokeni Radar tarafından bağımsız doğrulanır.
  Jira kaydında güncel issue key eşleşmesi ve sayısal ID doğrulanır; POST
  değişebilen issue key yerine doğrulanmış ID üzerinden yapılır.
  Ayrı state_dir, yerel state dosyalarını dışarıdan silme/değiştirme veya doğrudan
  dış istemci için global exactly-once garantisi yoktur.
  Otomatik gönderim yalnız önceden yapılandırılmış auto_send yetkisiyle çalışır.

Terminalden aynı işler:

```sh
ted issues --config ted.toml --cwd /path/to/radar-settings
ted worklog --config ted.toml --cwd /path/to/radar-settings prepare [--date YYYY-MM-DD] [--force]
ted worklog --config ted.toml --cwd /path/to/radar-settings show [--date YYYY-MM-DD]
ted worklog --config ted.toml --cwd /path/to/radar-settings preview [--date YYYY-MM-DD]
ted worklog --config ted.toml --cwd /path/to/radar-settings send [--date YYYY-MM-DD] --expected <preview.expected> --yes
```

Arayüz TypeScript ile `ui/src` altında yazılır ve derlenmiş `ui/dist/app.js`
binary'ye gömülür. Değiştirdikten sonra: `npm ci --prefix ui && npx --prefix ui tsc -p ui`.

## 13. Karşılaştır (ortam config'leri)

Servislerin `application` ve `values` dosyalarını yerel checkout'lardan okuyup
ortamlar arasında karşılaştırır. Ayarlar `ted.toml` içindeki `[compare]`
bölümüdür (örnek: `ted.example.toml`). Yol şablonlarında `{kök}` adları
`[compare.roots]`'tan, `{service}` servis id'sinden, diğer `{ad}`'lar servisin
`vars` alanından gelir; `{ext}` sırasıyla `yml`, `yaml`, `properties`
(values için yalnız `yml`, `yaml`) uzantılarından var olanı seçer.

- **Dashboard**: servis × karşılaştırma matrisi (`~` farklı, `−` yalnız solda,
  `+` yalnız sağda, `⊘` istisna). Bir tarafta dosya yoksa ya da okunamıyorsa
  hücre "sol yok" / "sağ yok" / "hata" gösterir; bu hiçbir zaman "aynı" sayılmaz.
  JSON'da her hücrenin `state` alanı (`same`, `different`, `missing_left`,
  `missing_right`, `missing_both`, `error`) ve `complete` bayrağı vardır;
  sayılar yalnız `complete: true` iken karşılaştırma sonucudur. Application / Values ve LIVE ortamlı
  karşılaştırmalar ayrı gruplarda. Altta ortam başına hangi branch'in
  karşılaştırıldığı görünür (`.git`'ten okunur, git komutu çalıştırmaz).
- **Karşılaştır**: anahtar tablosu veya satır satır görünüm. Dosya kutularında
  branch@commit, upstream'e göre ↑/↓ ve dosyada commitlenmemiş değişiklik
  uyarısı. `→` / `←` ile tek anahtar, kutucuklarla toplu taşıma. Onay ekranında
  her anahtarın yeni değeri düzenlenebilir; gizli (maskeli) değer boş
  bırakılırsa kaynaktaki gerçek değer kopyalanır. Kaynakta olmayan anahtar
  yalnız açık onayla hedeften silinir (düğme "Taşı ve N anahtarı sil" olur;
  CLI'da `--allow-delete`), boş kalan üst anahtarlar da kaldırılır. Yorumlar ve
  dokunulmayan satırlar olduğu gibi kalır. Liste içindeki öğeler (`list[0].x`)
  gösterilir ama taşınmaz.
- **Git paneli** (dosya kutusundaki düğmeler): **Stash** değişiklikleri (takipsiz
  dosyalar dahil, istenen dosyalarla sınırlı) stash'ler; listeden **Uygula**,
  **Uygula ve sil** (temiz uygulanırsa siler) ve **Sil** yapılır. Uygulama
  conflict çıkarırsa stash silinmez. **Conflict** çözülmemiş dosyaları listeler:
  dosyanın tamamı için "bizim / gelen" ya da blok blok (bizim, gelen, ikisi,
  ters sıra, hiçbiri) seçilip kaydedilir; dosya git'e eklenir, commitlemek size
  kalır. Gizli değerler maskeli gösterilir, dosyadan olduğu gibi alınır. Push ve
  pull yoktur; çözülmemiş conflict varken stash/commit reddedilir.
- **Geçmiş**: her yazmadan önce hedef dosya `<state_dir>/compare/backups/`
  altına yedeklenir ve yedek geri okunup doğrulanmadan hedefe yazılmaz
  (`backup = false` artık yok sayılır). **Geri al**, dosya o işlemden sonra
  değişmediyse yedeği geri yükler; ted'in oluşturduğu dosyayı siler.
- **İstisnalar**: glob (`image.*`, `**.version`) veya regex desenleri; servis ve
  karşılaştırma bazında, tüm farkı ya da yalnız değer farkını gizler.
  `<state_dir>/compare/exclusions.json` dosyasında saklanır. Eski
  config-compare aracının kuralları `import-exclusions` ile alınır (aşağıda).
- Gizli anahtarlar (`secret_pattern`) ve kimlik bilgisi içeren değerler
  (`secret_value_pattern`; varsayılanı URL içindeki `kullanıcı:şifre@` ve
  `password=...` gibi parçaları yakalar) arayüzde, CLI `diff` çıktısında, satır
  görünümünde ve story kontrolünde maskelenir.
  Yedekler gerçek değerleri içerir ve makineden çıkmaz.

```sh
ted compare --config ted.toml overview
ted compare --config ted.toml diff --service order --comparison dev-prod
ted compare --config ted.toml apply --service order --comparison dev-prod --to right --dry-run feature.retries
ted compare --config ted.toml apply --service order --comparison dev-prod --to right feature.retries
ted compare --config ted.toml apply --service order --comparison dev-prod --to right --allow-delete old.key
ted compare --config ted.toml history
ted compare --config ted.toml undo <id>
```

Git işlemleri arayüzden bağımsız, hep JSON çıktılı; yazan komutlar `--dry-run`
ile önce ne yapacağını gösterir (ajanlar için):

```sh
ted compare --config ted.toml git-state --service order --comparison dev-prod --side right
ted compare --config ted.toml git --service order --comparison dev-prod --side right stash --dry-run --message wip
ted compare --config ted.toml git --service order --comparison dev-prod --side right stash --message wip
ted compare --config ted.toml git --service order --comparison dev-prod --side right stash-apply 0 --pop --dry-run
ted compare --config ted.toml git --service order --comparison dev-prod --side right stash-apply 0 --pop
ted compare --config ted.toml git --service order --comparison dev-prod --side right stash-drop 0
ted compare --config ted.toml git --service order --comparison dev-prod --side right conflicts
ted compare --config ted.toml git --service order --comparison dev-prod --side right resolve application.yml --choices ours,both
ted compare --config ted.toml git --service order --comparison dev-prod --side right resolve application.yml --take theirs
```

`conflicts` blokları sırayla verir (ours = mevcut branch, theirs = gelen);
`--choices` her blok için `ours|theirs|both|bothreversed|neither` ister.

### Eski istisna kurallarını içe aktarma

```sh
ted compare --config ted.toml import-exclusions --dry-run /path/to/old/settings.json
ted compare --config ted.toml import-exclusions /path/to/old/settings.json
```

Dosya, eski aracın `settings.json`'ı (`exclusions` + `comparisons`) ya da
yalnız kural listesi olabilir. Eski karşılaştırma id'leri, eski `comparisons`
listesindeki sol/sağ ortam ve dosya türü üzerinden ted id'lerine
(`sol-sağ`, values için `sol-sağ-values`) çevrilir. Rapor şunları ayrı verir:
alınan, zaten var olan, alınamayan kurallar (ted'de karşılığı olmayan
karşılaştırma veya derlenemeyen regex, nedeniyle), ted ayarlarında olmayan
servisler ve davranış farkı olan regex kuralları (eski araç regex'i ham dosya
satırıyla da eşleyebiliyordu). Alınamayan kural varsa fark sayıları eski araçla
birebir karşılaştırılamaz. Önce `--dry-run` ile raporu inceleyin.

## 14. Trace

Bir işlemin tüm loglarını Graylog'da (radar `graylog search` ile) bulur ve
işlem (transaction) gruplarına ayırır. Ayarlar `[trace]` bölümündedir; alan
adlarının hiçbiri koda gömülü değildir:

- `group_by`: grubu belirleyen alanlar (ilk dolu olan kullanılır).
- `type_field`, `types`: log tipi alanı ve çiplerin etiketi, rengi, yönü
  (`in` ←, `out` →). Ayarda olmayan tipler de çip olarak görünür.
- `search_fields`: arama kutusunun yanındaki alan seçimi. `All` tüm alanlarda
  arar: tek kelimelik değer (ör. trxid UUID'si) tırnaklı gönderilir, yalnız o
  değer eşleşir; boşluk, `:`, `*` gibi sorgu işareti içeren değer ham Graylog
  sorgusu olarak gider. `All` seçilince aralık 60 güne geçer.
- `range_seconds`: varsayılan zaman aralığı; en fazla 60 gün (5184000).
- `detail_fields`: detay panelinin üstündeki alanlar.
- `chunk_field`, `chunk_key`: parçalı mesajlar; "Parçaları birleştir" bunları
  sırayla birleştirir.
- `complete_types`, `error_types`: grubun "OK Complete" / "ERROR" durumu.
- `environments`: radar Graylog ortamı ve seçilebilir stream'ler. Birden çok
  stream paralel aranır, aynı mesaj bir kez gösterilir.

```sh
ted trace --config ted.toml --cwd /path/to/radar-settings --field correlationId --env test abc-123
```

Karşılaştır'daki dosya kutularında git düğmeleri vardır: **Fetch** (yalnız
`fetch origin`, çalışma dosyalarına dokunmaz), **Branch değiştir** (yerel veya
`origin/*`; commitlenmemiş/takipsiz dosya varsa engellenir, otomatik stash
yapılmaz), **Branch aç** (şu anki commit'ten, değişiklikler taşınır) ve
**Commit** (yalnız seçilen dosyalar; detached HEAD'de ve conflict varken
engellenir, push yapılmaz). Aynı anda tek git işlemi veya config yazması çalışır.

### Story kontrolü

Karşılaştır → **Story kontrolü** bir story anahtarı alır:

- Story ve sub-task'larının Jira development panelindeki commit'leri (radar
  `jira commits`) repo bazında listelenir.
- Commit'i olan repo bir `[[compare.services]]` kaydına eşlenirse (`repository`,
  yoksa `vars.repo`, yoksa servis id'si), kod ortamının (`kind = "code"`) yerel
  checkout'ında adında story/sub-task anahtarı geçen en yeni branch bulunur
  (önce yerel, sonra `origin/*`; fetch yapılmaz).
- Story branch'indeki config dosyası `compare.story_base` (boşsa `origin/HEAD`,
  `origin/main`, `origin/master`) ile ortak commit'e göre karşılaştırılır.
  Eklenen/değişen/silinen her anahtar için config ortamlarındaki değer gösterilir;
  eklenen ama ortamda olmayan anahtar **eksik** olarak işaretlenir.
- "Raporu kopyala" kısa bir özet verir; "Karşılaştır ekranında aç" ilgili
  karşılaştırmaya geçer.

```sh
ted compare --config ted.toml --cwd /path/to/radar-settings story PROJ-123
```

## 15. PR'lar ve review taslağı

radar'ın `bb dashboard-prs` komutu gerekir. Ayarlar `[prs]` bölümündedir.

- Açık PR listesi: "Benden review bekleyen", "Onayladıklarım" ve "Benim açtıklarım"
  (tüm repolar, `[prs].limit` ile sınırlı). Kendi review durumunu ayırmak için
  `[prs].user_slug` Bitbucket kullanıcı adınız olmalı. Repo, başlık, yazar,
  reviewer veya Jira anahtarıyla aranır.
- Detay: build durumu (PR'ın son commit'i), onay sayısı, reviewer isimleri ve
  durumları (onayladı, değişiklik istedi, bekliyor veya bilinmiyor), config kuralı.
  Onay sayısı atanmış reviewer'ları kapsar; diğer onaylayan katılımcılar ayrıca gösterilir.
  Onay sonrası liste ve detay yenilenir.
  `config_file_pattern` ile eşleşen dosya değiştiyse uyarı gösterilir; buradan
  Story kontrolüne geçilir.
- **Sonar**: pipeline Sonar'ı yalnız release branch'lerinde çalıştırır. Bu
  yüzden PR için "geçti" gösterilmez. Hedef `release_branch_pattern` ile
  eşleşirse hedef branch'in son analizi "son analiz" etiketiyle gösterilir;
  eşleşmezse "bu hedefte çalışmaz" yazar ve Sonar'a istek atılmaz.
- Diff: dosya listesi ve satır numaralı değişiklikler.
- **Review taslağı**: "Taslak iste" ajan için görev dosyalarını yazar (bölüm 10);
  TED model API'si çağırmaz. Masaüstünde **Claude’da incele** düğmesi tam bu göreve
  ait Claude UUID'sini bağlar; alttaki/ayrılmış terminalde ayrıca başlatmayı onaylayın.
  Terminaldeki PR inceleme talimatını kopyalayıp Claude'a yapıştırın; aynı görev
  yeniden açılınca aynı UUID kullanılır. Ajan sonucu
  `ted review --config <ted.toml> submit <run>` ile yerel taslak olarak gönderince
  "Yenile" taslakları gösterir. Taslaklar `<state_dir>/reviews/` altında
  saklanır ve düzenlenebilir. Yalnız seçilenler, onaydan sonra PR yorumu olarak
  yayınlanır. Satır diff'te varsa yorum o satıra, yoksa dosyaya/PR'a eklenir.
- **Onayla**: `user_slug` ayarlıysa görünür; onaydan sonra Bitbucket'ta PR'ı
  onaylar.

## 16. Deploy takibi ve otomatik deploy

radar'ın `bb branches`, `bb commits`, `jira transitions` ve `jira transition`
komutları gerekir. Bütün kurallar `[deploy]` bölümündedir (örnek:
`ted.example.toml`); kodda şirkete özel bir ad, alan veya geçiş yoktur.

- **Görevler**: her `[[deploy.environments]]` için `jql` ile deploy görevleri
  bulunur. Görevin branch'i `repos` içinde `branch_pattern` (`{key}` = görev
  anahtarı) ile aranır, bulunan repo/branch hatırlanır.
- **Durum**: Jira'daki `version_field` içinden `version_commit_pattern` ile
  commit okunur (yalnız son build `success_values` içindeyse). Branch'in son
  commit'i farklıysa görev "Deploy bekliyor" olur ve bekleyen commitler
  listelenir. Versiyon son eki Git commit'i değilse aşağıdaki Jenkins tag
  doğrulamasını kullanın. Build `running_values` içindeyse "Build sürüyor",
  `failure_values` içindeyse "Başarısız" gösterilir.
- **Jenkins tag doğrulaması** (versiyon hash'i Git commit'i olmayan ortamlar):
  `[deploy].commit_source = "jenkins_tag"` ve mevcut `build_url_field` kullanılır.
  Jenkins ana adresi Radar aktif profilinden yerel olarak gelir;
  `jenkins_base_url` yalnız eski isteğe bağlı kısıt olarak korunur. Her ortamda `jenkins_target`, logdaki gerçek
  hedef adıdır (varsayılan: ortam `name`). TED yalnız Jira'nın link verdiği
  **numaralı ve SUCCESS** build'i okur; son 2.000 log satırındaki
  `DeployMethods.deploy --> <branch>: deployto-..._<target>` kaydını görev,
  repo ve hedefle eşleştirir. Tek tag'i Bitbucket'ta `refs/tags/...` ile tam
  commit'e çözer. Git tag'lerinde harf duyarlılığı korunur: logun son
  aşama belirteci `-pretest_<target>` olarak geldiğinde ve tam ref gerçekten
  bulunamadığında yalnız `-PRETEST_<target>` yazımı aynı repoda denenir.
  Tam ref ve commit doğrulanmadan otomatik deploy yapılmaz; doğrulanan gerçek
  tag adı gösterilir. Tag'in değişmez bir Git tag'i olması gerekir. Repo veya
  hedef tutmazsa, log yoksa, birden fazla tag bulunursa ya da branch geçmişi
  belirsizse yanlış commit sayısı üretmez ve otomatik deploy yapmaz.
  Jenkins URL'si radar'ın ayarlı Jenkins sunucusuyla aynı olmalıdır.
  Tamamlanmış numaralı build'in kanıtı repo, hedef ve görev bazında yerel
  olarak saklanır. Aynı URL farklı ortamların görevlerinde kullanılıyorsa ilk
  kontrolde Jenkins özeti ve logu paylaşılır; sonraki kontroller yalnız Bitbucket
  tag'ini tekrar çözer. Tag değişirse doğrulama geçersiz olur. Okuma hatasında
  `jenkins_retry_seconds` (varsayılan 1800) kadar beklenir; yeni build URL'si
  hemen okunur. Tam konsol saklanmaz. Versiyon alanı yalnız bilgi amaçlıdır.
- **Deploy**: Jira'da `deploy_transition` ile eşleşen geçiş uygulanır; ortamın
  `transition_fields` alanları geçişle gönderilir. Geçiş yoksa önce
  `reset_transition` uygulanır. Sonuç Jira'dan izlenir: commit deployed
  version'a gelince "Deploy tamamlandı", build düşerse "başarısız" bildirimi
  çıkar. Yalnız sürenin dolması deploy'u başarısız saymaz.
- **Otomatik deploy** (Deploy sekmesindeki anahtar, ortamda `auto = true`):
  daemon `interval_seconds`'ta bir kontrol eder ve şu kurallarla deploy eder:
  - `poll_window_start = "08:00"`, `poll_window_end = "17:00"` ve
    `interval_seconds = 3600` ile yerel saatte yalnız 08:00–17:00 arasında saatlik kontrol;
    iki pencere değeri de boşsa gün boyu. Bitiş saati hariçtir.
  - **Şimdi kontrol et** mesai dışı dahil her zaman yalnız okuma yapar;
    otomatik deploy sadece zamanlanmış kontrolde ve açık anahtarla başlar.
  - her branch head'i için **bir kez**; başarısız olan aynı head tekrar
    denenmez, yeni push gelince yeniden denenir,
  - head `settle_seconds` boyunca değişmediyse (art arda push'lar tek deploy olur),
  - build sürerken veya ted'in başlattığı deploy açıkken asla,
  - deployed commit'i bilinmeyen bir görev ilk görüldüğünde değil (açar açmaz
    sürpriz deploy olmaz); sonraki push deploy edilir.
- Bildirimler genel "Bildirim göster" ayarına uyar. Durum
  `<state_dir>/deploy.json` dosyasında tutulur.
- Deploy kaydı Jira geçişinden **önce** yazılır. ted o sırada kapanır veya Jira'dan
  cevap gelmezse deploy açık kalır ve sonucu ted kendisi araştırır:
  - Jira geçmişindeki eksik veya eşleşen statü kaydı, tek başına belirli bir isteğin sonucunu
    kanıtlamaz. Cevapsız geçiş (reset dahil) açık kalır; süre dolsa, başka build bitse veya
    yeni commit gelse bile tekrar tetiklenmez.
  - Jira'nın geçişi kabul ettiği biliniyorsa doğrulanmış build/commit sonucu normal akışta
    deploy'u kapatır. Cevapsız geçişte sonuç yalnız yetkili kullanıcı doğrulamasıyla kapatılır.
  - `attempt_timeout_minutes` dolduğunda bir kez "sonucu doğrulanamadı" bildirimi çıkar.
    Jira'yı kontrol edip deploy bittiyse görevdeki **Deploy bitti, kapat** düğmesiyle veya
    `ted deploy resolve ENV JIRA-KEY --yes` ile kapatabilirsiniz.
- Açık deploy kapanmadan o göreve yeni commit dahil hiçbir deploy gönderilmez. Görev Jira
  sorgusundan çıksa da açık deploy izlenir, eski sonuçlar saklanır.
- Radar `jira status-history` komutu teşhis amacıyla okunabilir; yeni deploy izni vermez.
- Kayıt, ted'in herhangi bir anda kapanmasına karşı korunur. Dosya gönderimden önce diske
  yazdırılır, ama elektrik kesintisi veya işletim sistemi çökmesi için garanti verilmez.
- Daemon ve `ted deploy run` aynı anda çalışmaz: biri listeyi kullanırken diğeri
  "başka bir ted süreci tarafından kullanılıyor" der ve hiçbir şey göndermez.
- `deploy.json` okunamıyorsa deploy başlatılmaz ve dosyaya dokunulmaz; mesajdaki
  dosyayı düzeltin veya Jira'yı kontrol edip silin.

```sh
ted deploy --config ted.toml --cwd /path/to/radar-settings            # listeler, hiçbir şey değiştirmez
ted deploy --config ted.toml status --json
ted deploy --config ted.toml run dev PROJ-123 --yes                   # elle deploy
ted deploy --config ted.toml resolve dev PROJ-123 --yes               # sonucu bilinmeyen deploy'u kapatır
```

## 18. Jenkins izleme (salt okunur)

`ted.toml` içinde `[jenkins] enabled = true` ve `jobs = ["klasor/job"]` verin.
Varsayılan **manuel kontrol**: Jenkins sekmesindeki "Şimdi kontrol et" düğmesi
dışında periyodik sorgu yapılmaz. Düzenli izleme istenirse `auto_poll = true`
açılabilir (varsayılan aralık 300 saniye; en az 60 saniye).
Radar yalnız job/klasör metadatasını ve son build'i okur; build koleksiyonu
ve workflow stage'leri sorgulanmaz. Klasörlerin ilk seviye etkin jobları
sırayla, doğrudan belirtilen joblar yalnız bir kez okunur. Build tetiklenmez.

- İlk kontrol yalnız mevcut durumu kaydeder, bildirim göndermez.
- Yeni biten build başarısızsa veya kararsızsa bildirim gelir; başarısız job yeşile dönerse "düzeldi" bildirimi gelir. Her başarılı build için bildirim `notify_success = true` ile açılır. Bildirimler ayarlardaki bildirim anahtarına da uyar.
- Başarısız build konsolu varsayılan olarak yalnız ayrıntı açıldığında okunur.
  `auto_failure_log = true` ile otomatik okuma ve yerel saklama açılabilir.
- UI'da Jenkins sekmesi: son durum ve yerelde gözlemlenmiş build geçmişi; ayrıntıda
  konsol sonu. Jenkins'ten toplu build geçmişi çekilmez.
- CLI: `ted jenkins --config ted.toml status --json`, `ted jenkins --config ted.toml log JOB BUILD --lines 100 --json`.
- MCP: `ted_jenkins_status({})`, `ted_jenkins_log({job,build,lines?})` ve
  `ted_deploy_status({})` (CLI `ted deploy status --json`),
  `ted_deploy_check({env,key})` (CLI `ted deploy check ENV JIRA-KEY --json`).
  Servisler → Deploy veya işin Deploy tablosunda **Görevi kontrol et** sadece ilgili
  ortam ve Jira deploy görevini doğrular; toplu kontrol zamanını ve diğer satırları
  değiştirmez. CLI/MCP
  durum okumaları daemon durumunu kaydetmez, bildirim ve deploy başlatmaz.
- Ayarlı job/klasörün ve her okunan çocuğun Jenkins `fullName` alanı tam
  eşleşmelidir. Keşif tek doğrudan seviyedir; bozuk/kaçış içeren adlar ve
  iç içe klasörler izlenmez. Tekil çocuk adının hem listede hem tam job
  kaydında Jenkins temel build rengi (blue, red, yellow, aborted,
  notbuilt; isteğe bağlı _anime) doğrulanır; tekrar, grey/disabled, eksik/bilinmeyen
  renk keşif yetkisi vermez. Yüzde kodlu gerçek branch job adları veya
  farklı/eksik renkli joblar gerekirse tam job adıyla açıkça ayarlanır. Kimlik doğrulanamayan eski satırın son
  durumu hata ile korunur, konsol metni verilmez.
- Log yalnız tam kimliği doğrulanan ayarlı job veya doğrudan etkin çocuk için okunur;
  dönen job ve build de istekle eşleşmelidir.
  Pozitif build numarası ve 1–2000 satır sınırı, ek 64 KiB çıktı sınırı
  (`truncated=true` ilave kesme) ve bilinen gizli bilgi kalıplarına maskeleme
  tüm üç girişte uygulanır. Maskeleme diğer hassas içeriği garanti etmez.
  Radar mevcut console aktarım yöntemini kullanır; çok sık çağırmayın.

## 17. PR otomatik onay

Ayarlanan kurallara uyan ve sizden review bekleyen PR'ları onaylar. radar'ın
`bb approve` komutu gerekir (radar >= 0.8.0). Kurallar ted.toml içinde
`[[pr_gate.rules]]` olarak yazılır, sırayla denenir ve **ilk eşleşen kural
karar verir**. Bir kuralın her koşulu sağlanmazsa sonraki kurala geçilir.

```toml
[prs]
user_slug = "kullanici.adi"     # kendi PR'larınızı ve önceki onayınızı tanımak için

[pr_gate]
enabled = true                  # UI'daki anahtarın varsayılanı
interval_minutes = 5
workdays = [1, 2, 3, 4, 5]      # Pazartesi–Cuma
poll_window_start = "08:00"
poll_window_end = "24:00"      # gece yarısı, hariç
notify = true                   # onay ve hata bildirimi ("Bildirim göster" de açık olmalı)

# Hedefi epic/* olan her PR
[[pr_gate.rules]]
id = "epic"
target_pattern = '^epic/'
decision = "auto_approve"

# Kaynağı bugfix/* olan ve AI reviewer'ın son yorumu "approve" diyen PR
[[pr_gate.rules]]
id = "ai-bugfix"
source_pattern = '^bugfix/'
target_pattern = '.'
decision = "auto_approve"
comment = { author_pattern = '(?i)^ai-reviewer$', text_pattern = '(?i)\bapprove\b' }

# develop'a giden, en fazla 5 dosya değiştiren PR
[[pr_gate.rules]]
id = "small-develop"
target_pattern = '^develop$'
decision = "auto_approve"
limits = { max_files = 5 }     # isteğe bağlı: max_changed_lines = 200

# release/* her zaman sizde kalsın (aşağıdaki kurallar denenmez)
[[pr_gate.rules]]
id = "release"
target_pattern = '^release/'
decision = "review"
```

Varsayılan zaman aralığı hafta içi yerel saat 08:00–24:00; hafta sonu kapalı.
Eski TOML dosyalarında alanlar yoksa bu varsayılanlar uygulanır. Kurallarla onay
gönderen UI/CLI işlemleri de aralık dışında reddedilir; tekil manuel PR onayı ve
`ted pr gate --dry-run` her zaman kullanılabilir. Başlamış bir gönderimin sonucu
güvenle kaydedilir, gece yarısından sonra yeni gönderim başlatılmaz.

Kural koşulları (hepsi birlikte sağlanmalı):

- `target_pattern` / `source_pattern`: hedef ve kaynak branch regex'i.
- `comment`: kaynağa son push'tan sonra yazılmış yorumlar arasında
  `author_pattern` ile eşleşen yazarın (slug, kullanıcı adı veya görünen ad)
  **en son** yorumu `text_pattern` ile eşleşmeli. Push sonrası AI yeni yorum
  yazmadıysa kural uygulanmaz.
- `limits`: `max_files` ve/veya `max_changed_lines`. Diff eksik veya binary
  dosya içeriyorsa PR atlanır (otomatik onaylanmaz).

Yorumlar ve diff yalnızca o PR'ın branch'lerine uyan bir kural istiyorsa okunur.

Onayı radar verir: PR açık değilse, taslaksa, sizin PR'ınızsa, conflict varsa
veya build kırık/çalışıyorsa onaylamaz. Bu PR'lar "Bekliyor" olarak listelenir
ve bir sonraki kontrolde tekrar denenir. Kurallı onay akışı yorum yazmaz veya decline yapmaz; ayrı manuel PR yorum yayını exact onayla mümkündür.

- **UI**: PR ekranının üstündeki "Otomatik onay" bölümü: aç/kapat anahtarı,
  "Şimdi kontrol et", kurallar, kurala uyan açık PR'lar ve onay geçmişi.
  Durum `<state_dir>/pr-gate.json` içinde saklanır.
- **CLI**: tek seferlik çalıştırma; `--dry-run` hiçbir şey göndermez.

```sh
ted pr gate --config ted.toml --cwd /path/to/radar-settings --dry-run
ted pr gate --config ted.toml --cwd /path/to/radar-settings
```

## 18. Canlı sürüm güncelliği (manuel)

`ted releases` (veya **Ayarlar → Canlı sürümler** ekranındaki **Güncelliği kontrol et**) ortak canlı
sürüm listesindeki her branch için Bitbucket'taki release branch'lerine bakar (en son
değişen önce) ve canlıdakinden daha yeni release branch'i olup olmadığını söyler.
Kendiliğinden hiç çalışmaz, hiçbir şeyi değiştirmez. Son rapor `<state_dir>/release-check.json`.

```sh
ted releases            # kontrol et ve yazdır
ted releases check --json
ted releases last       # Bitbucket'a gitmeden son raporu göster
```

Durumlar: `current`, `outdated` (daha yeni release var), `not_found` (canlı branch listede yok),
`not_branch` (tag gibi; atlanır), `no_repo` (`[releases]` içinde repo yok), `error`.
`skip_pattern`'e uyan branch'ler (test, snapshot, hotfix) "daha yeni" sayılmaz.
radar'ın `bb branches --order-by` desteği gerekir.

## 19. Jira puanlama: dışarıdaki ajan için dosya işi

TED modele bağlanmaz. İşi hazırlar, durumunu tutar ve sonucu doğrular; puanlamayı
dışarıdaki bir ajan (Claude, Copilot ...) yapar.

```sh
ted triage prepare      # Jira listesini okur, run klasörü yazar, yolları JSON basar
# ajan TASK.md'yi okur, input.json'u puanlar, result.json yazar, sonra:
ted triage submit       # son run; ya da: ted triage submit <run> --file x.json
ted triage status       # tüm run'lar ve durumları (JSON)
ted triage show         # son bitmiş run'ın puanları
```

Run klasörü `<state_dir>/triage/<run>/`: `input.json` (işler, açıklama, son yorumlar,
alt görevler, linkler ve `signals`: yaş, açıklama uzunluğu, kabul kriteri var mı, madde
sayısı ...), `TASK.md` (kurallar ve sonuç biçimi; `[triage] rubric` dosyası buraya
kopyalanır), `state.json` (`waiting` → `done`; yalnız TED yazar).

`result.json` biçimi:

```json
{ "version": 1, "run": "<run>", "items": [
  { "key": "PROJ-1", "score": 72, "readiness": "ready", "missing": ["..."], "escapes": [], "note": "..." }
] }
```

Her anahtar tam bir kez olmalı, `score` 0-100, `readiness` `[triage] readiness` değerlerinden
biri. Hatalı dosya reddedilir, tüm sorunlar yazılır ve run `waiting` kalır. Kabul edilince
Jira listesinde her işin yanında puan ve karar, detayda eksikler görünür.

Ajana tek satır yeter (ör. CLAUDE.md): "Jira puanlaması istenirse `ted triage prepare`
çalıştır, çıktıdaki TASK.md'yi izle, sonunda `ted triage submit` çalıştır."

## 20. Daemon hızı

Jira listesi, iş detayı, PR listesi/detayı/diff'i ve canlı sürümler radar'dan bir kez okunur ve
`[daemon] cache_seconds` (varsayılan 300) boyunca bellekten verilir; daemon açılırken
liste, PR'lar ve canlı sürümler önceden yüklenir. Aynı anda gelen aynı istekler tek radar
çağrısını bekler. **Yenile** düğmeleri her zaman taze veri alır; onay, yorum yayınlama ve
canlı sürüm kaydetme ilgili önbelleği siler.
## 18. Graylog analizi

**Analiz** sekmesi, birkaç günlük Graylog logunu radar üzerinden tarar ve hataları
Java istisna (exception) sınıfına göre gruplar. ted yapay zeka çağırmaz; sonuç
düz JSON'dur, harici bir ajan okuyabilir. Ayarlar `[analyzer]` bölümündedir;
sorgular, alan adları ve yok sayma listesi koda gömülü değildir:

- `[[analyzer.queries]]`: `id`, `label`, `query` (Graylog sorgusu) ve `kind`.
  `exception` log metnindeki stack trace'ten istisna sınıfını çıkarır; `field`
  `group_field` alanının değerine göre gruplar; log kaydında o alan yoksa log
  metni JSON olarak okunur ve (noktalı) yol oradan alınır (örn. `payload.method`).
  Sorgular ayar dosyasından gelir ve burada değiştirilemez; **Yeni sorgu** ile
  ekranda kendi sorgularınızı da ekleyebilir, düzenleyebilir, silebilirsiniz
  (`state_dir/analyzer-queries.json`, en fazla 50).
- `message_fields`, `url_fields`: stack trace ve istek URL'i alanları.
- `ignore`: sınıfı veya mesajı bunlardan birini içeren (büyük/küçük harf farksız)
  gruplar atılır.
- `days`, `limit`, `max_messages`, `max_requests`, `window_seconds`,
  `min_window_seconds`: aralık günlük pencerelere bölünür, paralel taranır;
  sayfası dolan pencere yarıya bölünür. Sınıra gelinirse tarama yarım kalır ve
  ekran bunu söyler.
- Ortam ve stream'ler `[[trace.environments]]`'dan gelir.

Ekran: sorgu, ortam, stream ve aralık (son N gün ya da tarih aralığı) seçilir;
tarama arka planda çalışır, ilerleme görünür ve iptal edilebilir. Her grup için
sayı, ilk/son zaman, günlük eğilim, stack, `Caused by` ve ayrı oluşumlar
(sayılar ve kimlikler normalleştirilir: "Duplicate key 7" ile "Duplicate key 9"
tek oluşumdur) gösterilir. **Raporu kaydet** sonucu dondurur; kayıtlı raporda
grup "incelendi" işaretlenir, not eklenir, durum (Yeni / Üzerinde çalışılıyor /
Bitti) değiştirilir. Raporlar `state_dir/analyzer-reports.json` içindedir
(en fazla 50).

```sh
ted analyze --config ted.toml --cwd /path/to/radar-settings --query errors --env test --days 5 --top 20 --out hatalar.json
```



### Ortak proje kökünde yeni CLI oturumları

Örneğin repo ve `.worktrees` dizinlerinin ortak üst dizini `D:/Projects` ise:

```toml
[daemon]
state_dir = "D:/Projects/.ted"

[agent]
session_root = "D:/Projects"
```

`daemon.state_dir` TED kayıtlarının konumudur; `agent.session_root` yalnız yeni
interaktif Jira Claude/Copilot oturumlarının başlangıç dizinidir. Ayarı mevcut
tablolarına ekleyin, tekrar tablo açmayın. Dizin mevcut olmalı, disk kökü olamaz.
TED kapalıyken mevcut .ted klasörünü yeni yere kopyalayın, eski kayıtlı oturum
dizinlerini silmeyin (oturum geçmişi sağlayıcının kayıtlı yoluna bağlıdır). Eski
oturumlar aynı UUID ve aynı çalışma diziniyle devam eder. Ayarlar için TED'i
yeniden başlatın. Sadece ortak proje kökünü kullanmak istiyorsanız state_dir'i
değiştirmeniz gerekmez. Claude/Copilot normal klasör güveni ve kurum izinlerini
uygular; TED bunları otomatik kabul etmez. İlgili repo/worktree'yi ayrıca doğrulayın.
