# TED Manual — çevrimdışı kullanım kılavuzu

TED, Radar üzerinden kurumsal veri okur, yerel web panelinde işlerinizi takip
eder, dosya tabanlı görevleri dış ajanlara hazırlar. İşlem örneklerindeki
PROJ, app, URL, alan ID'leri ve yollar hayalidir; kendi değerlerinizle değiştirin.

Bölümler: ted manual kurulum | ayarlar | komutlar | guvenlik
Her komutun gerçek seçenekleri: ted <komut> [alt-komut] --help.
Config dosyasının tamamı: ted manual ayarlar.

## Arayüz seçimi

Ayarlar → Arayüz: Klasik (varsayılan), Deneysel (v0.2) veya Çalışma alanı
(v0.3). V3, işlerin Jira durumuna göre bilgilendirici aşama görünümünü,
engelleri ve ilgili ekran kısayolunu öne çıkarır. Eşleştirilemeyen durumlar
belirsiz gösterilir; Jira durum etiketi test/deploy kanıtı değildir. Jira
ayrıntıları, yerel kanıtlar ve paket ayrıntıları açılır. Test kapsamı mevcut
Jira alt görevleriyle gösterilir; yeni bir test çalıştırıcısı yoktur.
Proje ekranındaki repo/worktree tablosu yalnız mevcut doğrulanmış iş kayıtlarını
kullanır. Araçlar menüsü, Ctrl+K ve alt panel aynı işlevleri korur. V3 bir
sunum seçeneğidir; onayları, sağlayıcı bağlarını, Jira/Git/deploy işlemlerini
ve terminal ömrünü değiştirmez. Klasik arayüze dönmek için sadece tercihi
Klasik yapın; ayar yerel tarayıcı deposunda tutulur.

## kurulum

- Aynı GitHub release'inden ted, radar ve gerekirse pist'i indirin.
  Windows: ted.exe ve radar.exe aynı klasörde veya PATH'te olsun.
  PowerShell'de mevcut dizindeki dosyayı .\ted.exe ile çağırın.
  macOS/Linux'ta yürütme izni gerekebilir (chmod +x).
- Sürümleri denetleyin: ted --version ve radar --version.
- Radar komutunu çalıştıracağınız dizinde radar init veya radar setup;
  ardından radar doctor. Bu teşhis config ve token varlığını kontrol eder,
  bağlantının gerçekten başarılı olduğunu garanti etmez.
- ted.toml çalışılan dizinde, yoksa ted executable yanında aranır.
  ted desktop --config PATH veya ted daemon --config PATH ile açık yol verilebilir. İlk başlatmada
  bulunmazsa gömülü örnek oluşturulur. Var olan dosyada değişiklik
  yapmadan önce kopyasını alın. Bu örnek opt-in bölümler içerse de bazı
  otomatik davranışların varsayılanı açıktır.
- Önce TED'i çalıştırmadan ted config validate ted.toml ile doğrulayın.
  --cwd Radar'ın settings.json arama dizinini belirler; varsayılan ".".
  Test ederken [worklog].auto_send, [deploy].auto, her ortamın auto,
  [pr_gate].enabled ve [update].enabled ayarlarını false yapın;
  saklanan UI tercihlerini de kontrol edin. Kullanıma hazır olduğunda
  ted desktop --config ted.toml --cwd "." kendi masaüstü penceresini açar.
  Sadece ted yazmak veya ted.exe'ye çift tıklamak da aynı modu açar.
  X düğmesi pencereyi gizler, Worklog/deploy/PR izleme arkada devam eder.
  Tepsiden TED'i aç veya TED'den tamamen çık seçilebilir; --hidden yalnız
  tepside başlatır, ted desktop --quit ise tamamen kapatır. Aynı state_dir ile ikinci açılış pencereyi geri getirir.
  Windows'ta Pist gibi WebView2 runtime gerekir.
  ted daemon --config ted.toml --cwd "." eski tarayıcı modunu korur;
  --no-open sadece sunucuyu çalıştırır. Bu mod açıkken desktop'a
  geçmeden önce eski daemon'u durdurun.
- ted update --check yeni release'i kontrol eder. İsterseniz açık terminal
  varken `ted update --prepare` (Ayarlar > Paketi önceden indir) ile yalnız
  son denetlenmiş yayının eksik araçlarını indirebilir ve SHA256 kontrolünden
  geçirebilirsiniz. Bu tek yuvalı, boyutu sınırlı, çalıştırılmayan yerel
  önbellek bir kurulum onayı değildir; kurulum, yeniden başlatma veya terminal
  kapatma yapmaz. Normal kurulumda kaynak, manifest, hedef kimliği, önbellek
  byte'ları ve aday sürümü yeniden doğrulanır ve mevcut masaüstü/host kilidi
  uygulanır. Bozuk ya da eksik önbellek kurulumu yetkilendirmez; normal indirme
  yolu kullanılabilir. Eski yayının önbelleği, beklenmeyen veya kesintili
  hazırlık dosyası üzerine yazılmaz ya da silinmez; yeni bir önceden indirme
  için bunlar elle incelenmelidir. Normal kurulum bu hazırlık dosyasına bağlı değildir.
  Kurulum için açık terminal
  oturumlarını kapatın ve TED'i tepsiden tamamen kapatın; aynı yapılandırmayla
  ted update çalıştırın. Açık veya durumu bilinmeyen masaüstü/hostta kurulum
  ertelenir; hiçbir süreç otomatik kapatılmaz. Aynı yapılandırma için
  masaüstü kilidi ve terminal başlatma kilidi kurulum boyunca tutulur.
  TED/Radar/Pist'in mevcut yapılandırılmış hedefleri paket olarak değerlendirilir:
  tüm hedefler ayrı, bağlantısız ve doğru araç olmalı, bütün hedef kilitleri
  deterministik sırada alınır; tüm seçilen release dosyaları SHA256 ve sürüm
  ile doğrulanıp aynı hedef dizininde exclusive hazırlanmadan ilk değişim yapılmaz.
  Senkron değiştirme hatasında yalnız bu işlemin doğrulanan yedekleri geri konur;
  bilinmeyen dosya üzerine yazılmaz. Kurtarma doğrulanamazsa durum partial
  olur, kurulu sürüm bilinmiyor gösterilir. İlk dosya değişiminden önce state
  dizininde exclusive, boyutu sınırlı ve sync edilmiş `update-bundle-intent.json`
  kaydı yazılır: tam hedef listesi, özgün ve aday SHA/kimlikleri, kurtarma
  dizinleri, kaynak, sürüm ve manifest özeti. Süreç kesilir veya doğrulanmış
  geri alma tamamlanamazsa kayıt korunur; bozuk/eski kayıt da yeni kontrol,
  kurulum ve yeniden denetimden onay üretmeyi engeller. Otomatik kayıt silme,
  yeniden deneme veya kurtarma yoktur. Uzman incelemesiyle tüm hedefler ve
  yedekler doğrulanana kadar güncelleme durur. Mutlak yapılandırılmış Radar
  hedefi kayıp olsa da listeden atılmaz; onaylanan hedef yolları değişirse
  kurulum reddedilir. Onay ayrıca tam yapılandırılmış/kanonik hedef yolları,
  dizin ve dosya kimliği ile mevcut SHA256 kanıtını bağlayan hedef özetini
  içerir. Eski özet bulunmayan kontroller yeniden yapılır; aynı yayın/manifest
  ile başka hedef kontrolü eski onayı geçersiz kılar. UI özet ve hedef
  yollarını gösterir; CLI son kayıtlı kontrolün hedef özetini yazdırır. `ted update --target-digest <özet>`
  önceki kontrolde görülen hedef özetini açıkça onaylar; yalnız `ted update`
  o anki son geçerli kayıtlı kontrolü onaylar. Her iki yol kilit altında
  aynı hedef ve onay kaydını yeniden doğrular.
  Başarılı değişimde özgün
  dosya *.bundle-<rastgele>/previous.exe (platform uzantısı) altında korunur.
  Bu bir güç kesintisine dayanıklı çok dosyalı atomik transaction değildir;
  bağımsız eski sürümler/başka düzenleyiciler veya harici süreçler için ortak
  yaşam boyu lease sağlamaz, aktif terminal politikası değişmemiştir.
  Eski (başlatma kilidini desteklemeyen) hostta açık terminal görünmese
  dahi hostun kendiliğinden sonlanmasını bekleyin. `ted update --status`
  ve `ted_update_status` için `terminal_host.spawn_admission_fenced`
  yalnızca kimliği doğrulanmış mevcut host yanıtındaki kilit desteğidir;
  aktif terminallerle güncelleme yetkisi veya başarılı yükseltme kanıtı
  değildir. Farklı state dizinleri ve eski gizli terminal-host komutları
  bu süreçler arası yerel kilidin kapsamında değildir.


## Yeni geliştirme için canlı taban kanıtı

`ted_workspace_package_live_proof` veya aynı JSON ile
`ted workspace --config ted.toml --request proof.json` (HTTP: `POST /api/workspace`, TED oturum tokenı gerekir)
yalnızca güncel onaylı analiz revizyonu ve paket bağ digest'ine bağlı **tek yeni** paket için
salt okunur Git kanıtı verir. Önce `ted_workspace_analysis_get` ve `ted_workspace_work_get` ile
değerleri doğrulayın; aşağıdaki örnekte digest yer tutucudur:

```json
{"action":"package_live_proof","key":"DEMO-1","package":"p1","expected_revision":1,"expected_binding":"<güncel-digest>","live_key":"svc"}
```

MCP aracında `action` alanı kullanılmaz. Paket adı/depo tahmini yok:
`[agent.repos.<tam-servis>]` altında açık mutlak ana klon yolu ve kimlik bilgisi
içermeyen HTTPS origin (veya mutlak yerel Git deposu yolu) olmalı; bu yol
Pist'in tam `[services]` veya `[libs]` girdisinin ana klonuyla eşleşmeli.
Farklı canlı ortam kayıt anahtarı için açık ve origin repo kimliğiyle eşleşen
`[releases.repos]` kaydı zorunludur. Varsayılan proje/ref kullanılmaz.
Canlı seçim `origin/release/...`, `refs/heads/...` veya `refs/tags/...` olabilir;
kısa isim yalnız tek bir uzak branch/tag varsa kabul edilir.

İki güncel uzak ref gözleminin her biri görev branch'inin uzak sunucu tarafından
ilan edilmediğini de doğrular (gizli veya erişilemeyen ref'lerin yokluğunu kanıtlamaz).
Yerel origin-tracking ref/tag nesnesi, commit türü/annotated
tag hedefi ile eşleşmelidir. Yerel ref eski veya nesne eksikse, yetkili fetch'i
kullanıcıya sorun ve yeniden doğrulayın; bu araç fetch yapmaz. HEAD, ham SHA,
belirsiz ad, yanlış origin, eski revizyon, mevcut görev branch/worktree veya legacy
tanımında durur. HTTPS uzak okumada Git kullanıcı ayarı/credential helper/askpass/etkileşimli
giriş çalıştırılmaz; bağlantı politikası gerektiriyorsa kanıt üretilmez. SSH ve URL
helper transport bu ilk dar kapsamda yoktur. Dönen SHA yalnız anlık kanıttır;
worktree açma, başlatma veya deploy yetkisi değildir. Strict Pist hazırlığı ayrıca
açık kullanıcı onayı ve kendi güncel denetimini gerektirir. Mevcut çalışmalar korunur.

## ayarlar

TED ayar dosyası TOML, version = 1. Windows yollarında C:/tools/radar.exe
veya tek tırnaklı TOML dizeleri kullanın. Canlı token/parola TED config'ine
yazılmaz; Radar settings.json içinde ENV: veya KEYRING: referansları tanımlanır.
Mevcut [blok] içine alanları ekleyin, aynı tabloyu tekrar açmayın.
OpenShift için kurumunuzun izin verdiği oturum açma/token yöntemini kullanın;
mevcut çalışan kullanıcı adı/parola ayarını değiştirmek gerekmez.
Ayrı statik token seçeneği kullanıldığında (örneğin SSO/MFA gerektiren cluster'da),
Radar settings.json içine, aktif profilin
openshift_clusters altındaki doğru cluster kaydına `api_url`,
`default_namespace` ve `token: "ENV:RADAR_OCP_TEST_TOKEN"` ekleyin;
parola giriş modu (`openshift_oauth`) aynı kayıtta olmamalı.
Yalnız OAuth Basic challenge destekleyen ve kurum tarafından izin verilen
cluster'larda otomatik token yenileme için username ve
openshift_oauth.authorize_url / password_ref alanlarını tanımlayın, statik
token alanını kaldırın. OAuth girişinde HTTP 403 varsa bu bir pod logu
hatası değil; cluster yöneticisiyle giriş yöntemini doğrulayın. API 403 ise
rol/yetkiyi doğrulayın. Örnek ve kısıtlar: radar manual ayarlar.
TED'i ENV değişkenini görecek şekilde yeniden başlatın; TED config'e parola
veya token yazmayın.

Pod erişimini aynı Radar profili ve varsayılan cluster ile salt okunur komutlarla
kontrol edin (`test`, `app-test`, `app-pod`, `app` örnektir):
    radar --json --fresh --cluster test oc pods -n app-test
    radar --json --fresh --cluster test oc logs app-pod -n app-test --tail 100 --container app
TED Pod logları Radar'ın varsayılan cluster'ını kullanır. Panelde namespace
uygulayın, pod'u ve gerekiyorsa container'ı seçin. Tek normal container otomatik
seçilir; init/ephemeral seçenekleri ayrı ve isteğe bağlıdır. Log isteği hata
verirse canlı takip durur, Logu yenile düğmesiyle tekrar deneyebilirsiniz.
Kısmi pod listesi, atlanan kayıtları açıkça bildirir. Aynı container seçimini
`ted pods logs --config ted.toml --namespace app-test --container app app-pod`
ve MCP `ted_pods_logs` aracının `container` alanı ile de kullanabilirsiniz.

- [radar] executable (Radar yolu), timeout_seconds, max_output_bytes,
  no_daemon (IPC atlama); [workflows] directory (workflow dosyaları).
- [daemon] port (7878), state_dir (.ted), cache_seconds (300);
  cache süresi UI okumalarını etkiler; Yenile yeni veri isteyebilir.
- [jira] jql ve limit iş listesi, sprint_field kurumunuzdaki Jira alanı.
- [worklog] backend tempo/jira; run_at (16:50 yerel saat), workdays
  (1–7, Pazartesi=1), day_minutes (480), start, rounding_minutes,
  jql, issue_types, commit_authors ve repos. Meeting bölümünde dakika=0
  toplantıyı kapatır; issue veya issue_type ile hedef seçilir;
  [worklog.attributes] Tempo öznitelikleri. auto_send ve notify
  zamanlanmış gönderimi ve bildirimi kontrol eder. 429 görülürse
  yeniden gönderim için kalan satırlar bekletilir.
- [prs] user_slug kendi Bitbucket kullanıcı adınız, onay ve Onayladıklarım
  filtreleri için; boşsa kimlik eşlemesi/onay kullanımı sınırlı olabilir.
  release_branch_pattern Sonar'ın gerçekten koştuğu hedefi tanımlar;
  sonar_project şablonunda {repo}/{project} değişkenleri, sonar_branch
  isteğe bağlıdır. diff_hide_pattern test dosyalarını varsayılan görünümden
  gizler; review_instructions ajana niteliği belli görev hazırlamak için.
  [pr_gate] enabled (false), interval_minutes ve sıralı rules: koşulu
  eşleşen ilk kural review veya auto_approve kararını verir.
- [trace] Graylog alan ve stream eşlemesi; environments[].graylog_environment
  Radar profilindeki ortam adına karşılık gelir. [analyzer] days, queries,
  max_requests ve max_messages log taramasının aralığını/yükünü sınırlar.
- [compare] roots, environments, comparisons, services config dosyalarının
  konumunu ve hangi ortamların karşılaştırıldığını belirler. mask_secrets
  yalnız görüntülemeyi korur; apply yazmadan önce backup alır.
- [releases] Bitbucket servis/repo eşlemeleri, filter, branch_pattern,
  skip_pattern, show_newer. Manuel güncellik kontrolü; ortak live listesi
  gerçek deployment kanıtı değildir.
- [triage] jql, limit, rubric ve readiness dış ajan için Jira skorlamasını;
  [release_notes] key_pattern commit içinden Jira anahtarını belirler.
  [agent] command argüman dizisi, mode (background/terminal), name,
  auto_run, terminal; session_root (opsiyonel tam proje kökü, yalnız yeni interaktif Jira oturumları); [agent.ai] ile model ve token_env referansı.
  Agent komutu sizin yetkinizle çalışır. Metin sohbeti ayrıca
  text_chat_enabled=true ve her çağrıda --send gerektirir.
- [update] enabled, interval_hours, auto_prepare, auto_install, repo/base/proxy.
  Güvenilir release kaynağı kullanın. auto_prepare yeni sürümü arka planda indirip
  doğrular, auto_install hazırlanmış sürümü yalnız Hangar boştayken (açık terminal,
  çalışan işlem ve belirsiz host durumu yokken) kurup yeniden açar. Otomatik kapatma, kapanma anında masaüstünün kendi penceresine sorduğu
  anlık soruya bağlıdır: Dosyalar ekranında her zaman, diğer bilinen ekranlarda ise yalnız
  yazılıp gönderilmemiş metin, kaydedilmemiş dosya, açık pencere veya seçilmiş ama
  kaydedilmemiş bir form yokken kapanır. Ayarlar ekranında temiz ayar taslağı ve açıkça
  onaylanmış elle güncelleme gerekir. Emin olunamayan her durumda ertelenir ve sonraki
  denetimde yeniden denenir; tarayıcıdan gelen raporlar yeterli değildir.
  Güncelleme yarım kalır veya doğrulanamazsa Hangar yeniden açılmaz; durum çubuğu bunu
  gösterir ve ayrıntı Ayarlar > Güncellemeler'dedir. İkisi de
  varsayılan olarak kapalıdır. Ayarlar > Güncellemeler'den elle de güncellenir.

### Deploy: sürüm etiketi Git commit değilse

Varsayılan commit_source = "version_hash"; Jira version_field içindeki
version_commit_pattern'in ilk grubu gerçek Git SHA olduğunda kullanılır.
Sürümdeki hash artifact kimliği ise bu modu kullanmayın. Var olan [deploy]
bölümünü aşağıdaki alanlarla düzenleyin (diğer gerekli alanları koruyun):

    enabled = true
    auto = false
    commit_source = "jenkins_tag"
    jenkins_base_url = ""   # otomatik Radar aktif profili
    build_url_field = "customfield_10003"
    jenkins_retry_seconds = 1800

Form görünümünde Commit kaynağı grubundaki seçimler Kaydet/Doğrula ile birlikte uygulanır; ayrı uygulama düğmesi yoktur.

Her mevcut [[deploy.environments]] kaydında name, JQL, auto ile kendi hedefi:

    name = "dev"
    jenkins_target = "app-dev"
    auto = false

jenkins_target, console log'daki <target> değerinin birebir karşılığıdır;
verilmezse name kullanılır. build_url_field Jira'da gerçek numaralı build
URL'sini içermeli. Jenkins ana adresi boşsa Radar aktif profilinden ağ çağrısı veya token çözümleme olmadan alınır. Önceki açık jenkins_base_url kısıtı desteklenir.
Radar Jenkins hesabı ve Bitbucket erişimi de gerekli. TED yalnız eşleşen
başarılı numaralı build'in DeployMethods.deploy satırından hedef, issue,
repo ve deployto-..._<target> tag bilgisini doğrular, tag'i Bitbucket
refs/tags/... ile gerçek kaynak commit'e çözer. Kanıt yoksa veya çelişkiliyse
sürüm hash'ine geri dönülmez. Branch karşılaştırması doğrulanamıyorsa otomatik
deploy engellenir. Başarılı build kanıtı saklanır; başarısız okuma varsayılan
1800 saniye ertelenir. Yeni numaralı build URL'si yeni kanıttır.

Diğer deploy alanları: repos PROJECT/repo listesi; branch_pattern
{key} içeren branch regex'i; service_pattern Jira özeti (ilk grup servis),
version_field, build_status_field, success_values/running_values/failure_values;
deploy_transition ve reset_transition Jira statü geçiş regex'leri;
poll_window_start / poll_window_end (HH:MM yerel saat, ikisi de boşsa gün boyu)
zamanlanmış kontrolü sınırlar; interval_seconds=3600 saatliktir, manuel kontrol her zaman salt okunurdur;
transition_fields ortamda gönderilecek Jira alanları; interval_seconds=300,
settle_seconds=120, attempt_timeout_minutes=60. Otomatik deploy'u açmadan
önce status ve UI'daki doğrulanmış kanıtı gerçek ortamda kontrol edin.

### Jenkins yükü

[jenkins].enabled ekranı/izlemeyi etkinleştirir; enabled=true iken jobs boş olamaz. auto_poll=false varsayılan,
auto_failure_log=false varsayılan; manuel kontrol/log okuma yapılır.
interval_seconds=300 (auto_poll için en az 60) ancak auto_poll=true iken etkilidir. jobs tam job
yolları veya doğrudan klasör altı; keep_builds yerelde görülen geçmiş adedi,
log_lines istenen son satır. notify_failure/recovery/success bildirimleri.
Geniş geçmiş listesi istenmez. DİKKAT: [deploy] etkin ve jenkins_tag modunda
deploy izleyicisi ayrı çalışır; Jenkins ekranının auto_poll=false olması
deploy'un yeni build kanıtı okumalarını kapatmaz.
CLI/MCP durum okumaları izlenen kapsamı anlık kontrol eder, daemon durumunu
kaydetmez, bildirim ve deploy başlatmaz. Servisler → Deploy veya ilgili işin
Deploy tablosunda Görevi kontrol et yalnız seçilen ortam/Jira deploy görevini doğrular;
toplu kontrol zamanını değiştirmez. Görev kontrolünün toplam süresi 30 saniye,
daemon sıra bekleme süresi 2 saniye ile sınırlıdır. Doğrulama hatası deploy
başarısızlığı değildir; etkin denemeleri toplu kontrol sonuçlandırır. CLI: ted deploy check ORTAM JIRA-KEY --json.
MCP: ted_deploy_check(env,key), ted_deploy_status,
ted_jenkins_status ve ted_jenkins_log(job,build,lines?). Log yalnız ayarlı
job veya doğrulanmış doğrudan etkin çocuk, pozitif build numarası ve
1–2000 satır için geçerli. Job metadata'sındaki tam fullName ve konsol
cevabındaki job/build kimliği doğrulanır. Klasörler tek seviye genişler,
bozuk/kaçış içeren veya tekrarlanan çocuklar alınmaz. Keşfedilen job için
hem listede hem tam job kaydında Jenkins temel build rengi (blue/red/yellow/
aborted/notbuilt, isteğe bağlı _anime) gerekir; grey/disabled, eksik veya
bilinmeyen renk keşif yetkisi vermez. Yüzde kodlu branch veya farklı/eksik
renkli job adı gerekiyorsa tam job adıyla açıkça ayarlanır. Kimliği doğrulanamayan eski satırın
durumu hata ile korunur, konsol metni verilmez. Son 64 KiB ile sınırlı, bilinen gizli bilgi
kalıpları maskeli; başka hassas bilgi kalabilir. JSON truncated=true
TED'in ilave kestiğini belirtir. Radar'ın mevcut console indirme yöntemi
değişmez; çıktı/satır sınırları tüm ağ transferini sınırlama garantisi değildir.

### Confluence
TED → Dokümanlar: ayna yapılandırıldıysa **Sayfa ağacı** yerel olarak açılır; metin arama, ayna durum satırları ve yerel arama sonuçları ağdan sayfa okumaz. Sayfa / Markdown / Fark görünümleri yerel dosya içeriği ve son çekilen baseline'a dayanır. Kısmi sonuç veya okunamayan içerik temiz/güncel gösterilmez; sürüm son çekilen sürümdür, canlı doğrulama değildir. Markdown metni ve HTML/makro işaretleri çalıştırılmaz. **Uzak arama** ayrı bir açık işlem (CQL/Space/Sayfa ID) olarak kalır. Ayna yolu için `[confluence] mirror_dir = "C:/work/confluence-mirror"` veya RADAR_MIRROR_DIR; varsayılan yol yok. Radar'ın Confluence profili/token'ı yalnız uzak işlemlerde gerekir. Alt ağaç çekme isteğe bağlı ve derinlik 1–3; kirli sayfalar korunur. Uzak sürüm kontrolü her ayna sayfası için ayrı çağrı yapar. Push önizlemesi yazmaz; gerçek gönderim için allow_push = true ve açık onay gerekir; önizlenen içerik değişirse veya uzak sürüm ilerlemişse durur. Force/ham blok silme yok. Eski biçim taşıması önizleme ve onayla yerelde yapılır.

MCP (STDIO): `ted mcp --config ted.toml --cwd .` aynı TED config ve typed Confluence işlemlerini sunar; örneğin uzak CQL/read. **Yerel ajan alıntısı varsayılan kapalıdır.** Açmak için TED'de `[confluence] allow_local_agent_reads = true` ve kesin mutlak `mirror_dir` tanımlayın. Radar settings.json seçili profilinde `confluence_local: {"enabled":true,"root":"C:/work/confluence-mirror"}` aynı mutlak kökü göstermeli. Sonra açıkça `ted mcp --config ted.toml --cwd C:/work --allow-local-mirror C:/work/confluence-mirror` ile başlatın. Bu süreç bir Radar MCP çocuğunu başlangıçta sabitler; kök/child hatasında yeni köke otomatik bağlanmaz. `ted_confluence_local_search(term,limit)` (1–50) ve `ted_confluence_local_page(page_id,start_line,line_count)` (1–100 satır) yalnızca bu onaylı başlangıçta listelenir; eski `ted_confluence_find` adı artık aynı sınırlı aramayı kullanır ve onaysız çalışmaz. Bu yerel ajan araçlarında tam Markdown/storage veya arbitrary path açılmaz. Mevcut graph/wiki, status ve diğer uzak/yazma işlemleri ayrı kurallarını korur; bu ekleme onların kapsamını genişletmez.

CLI / HTTP: `ted confluence --config ted.toml --cwd C:/work status|find|show|diff` yalnız yerel okuma (tam içerik, masaüstü kullanıcı kapsamı). Aynı TED/Radar opt-in ile `ted confluence --config ted.toml --cwd C:/work local-search "ödeme" --limit 20` ve `... local-page 42 --start-line 1 --line-count 40` onaylı kökten sınırlı alıntı verir. UI'da **AI alıntısı (yerel)** yalnız izin açıkken görünür; alıntıyı açıkça kopyalayabilirsiniz, otomatik ajan/gönderim yok. Her CLI/HTTP işleminde Radar kökü yeniden doğrular, STDIO MCP süreç boyunca sabitler; alıntıların güncelliği sayfa ID/son çekilen sürüm/güncel içerik SHA/line ile değerlendirilir. Kısmi çıktılar etiketlidir. Okuma sorunu (issue_count > 0) veya hesaplanamayan büyük fark varsa CLI JSON kanıtını yazıp nonzero döner; MCP okuma sorununda isError=true ile kanıt döndürür. Normal sayfalama/alıntı sınırı ayrıca complete=false ile gösterilir. Uzak bağlantı gerekmez. TED MCP ayrıca diğer yerel çalışma araçlarını sunar.

### Claude CLI MCP otomatik kurulumu
Ayarlar → Claude CLI · MCP kurulumu → MCP kayıtlarını denetle. TED yalnız ted, radar, pist adlarını ve beklenen sabit yerel native komutu gösterir; diğer kayıtların içeriğini göstermez. Eksik MCP’leri yapılandır ile kullanıcı kapsamına eklemeyi onayla. Proje/yerel çakışmalar ve farklı aynı adlı kayıtlar korunur; özel CLAUDE_CONFIG_DIR veya exclusive yönetilen MCP dosyası varsa otomatik ekleme yapılmaz. TED --config ve --cwd mutlak yollarını, Radar --cwd ile aynı ayar kapsamını kullanır; Pist'e yalnız mevcut PIST_HOME ayar yolu sabitlenir. Kullanıcı ortamı değişmez, token/parola taşınmaz. Kayıt eklemesi Claude CLI’nin yerel mcp add komutuyla (native veya resmi npm kurulumu; güncel paket executable'ı, eski paket Node.js cli.js) yapılır ve kayıt okunarak doğrulanır; sunucu bağlantısı/model çağrısı yoktur. Yeni Claude oturumu aç. CLI: ted claude-mcp --config ted.toml --cwd . preview; ardından ted claude-mcp --config ted.toml --cwd . configure --preview-id <id> --approve. MCP: ted_claude_mcp_preview, ted_claude_mcp_configure(preview_id,confirmed). Onaydan sonra önizleme değişirse yeniden denetle.

### Günüm ve Claude çalışma alanı
Günüm: en fazla üç odak, son kayıtlar, önbellekten deploy ve elle review/build yenileme. İşler içinde Claude oturumlarını gör, aynı UUID ile mevcut yerel oturumu devam ettir. Windows'ta yalnız açık onaylı Devam et, terminal açar; eksik dizin için eski UUID ve doğru klasörle bağlama yap. macOS/Linux'ta komut/dizin gösterilir. İlk work.json mutasyonu orijinal dosyayı work.pre-workspace.json olarak saklar; eski oturumlar, plan, timeline ve agent-runs silinmez. Claude MCP'den ted_workspace_session_attach(key,cwd,external_id), ted_workspace_work_context(key,include_dev), ted_workspace_session_checkpoint(key,external_id,summary,next_action). Güncel gerçek UUID kullan; ortam değişkeni id'si /clear veya ID'siz resume sonrası güncel olmayabilir. TED model çağırmaz; otomatik ajan başlatma anahtarı eski config uyumluluğu için korunur ancak UI yeni ajan başlatmaz. Eski açık CLI iş akışı ve kayıtlar korunur.

### Copilot CLI yönetimi
Jira işinde Claude CLI veya Copilot CLI seç, yeni oturumu hazırla ve TED terminalinde açıkça başlat. Tam Copilot UUID ile mevcut oturum aynı cwd'de --resume=UUID; yeni oturum --session-id UUID. Native veya resmi npm Node loader seçilir; TED MCP hesabı, izin, güven, sandbox veya kurumsal politikaları değiştirmez. MCP: ted_workspace_session_prepare(key,provider,cwd?), ted_workspace_session_retry(key,id,external_id,confirmed), ted_workspace_resume_info(key,id), ted_workspace_resume(key,id,confirmed). Copilot için checkpoint sağlayıcısı ve tam UUID açıkça verilir.

### Analiz → Development
İlgili Jira işinde ayrı analiz alt görevi yoksa bile Analizi başlat; tek mevcut geçerli oturum dizini varsa kullanılır, yoksa config tabanlı standart iş klasörü (<state_dir>/work/<KEY>/request) otomatik oluşturulur. Farklı mutlak dizin seçimi isteğe bağlıdır. Sağlayıcıyı seç; ilk analiz terminali açıkça başlatıldığında sohbet sabit analiz yönergesiyle otomatik başlar. Mevcut oturumda tekrar gönderilmez; eski kayda manuel kopyalama seçeneği vardır. Adım adım görünüm veya tüm alanlar ile kullanıcı taslağı olgunlaştırabilir. Ajanın yetkili TED MCP erişimi varsa analysis_get ve analysis_save ile güncel revizyonu okuyup amaç, iş kuralları/gereksinimler, varsayımlar, kabul kriterleri, açık sorular ve karar/risk metinlerini kaydeder; yoksa birlikte hazırlanan sonucu formdan kaydet. MCP revizyonları yerelde otomatik görünür; kaydedilmemiş insan düzenlemesi korunur. Analizi yenile de kullanılabilir. Amaç, gereksinimler ve kabul kriterleri gerekli; çözülmemiş açık sorular gerekçeli ve açık kabul ister. Henüz development hedefi seçilmemiş işte kaydedilen revizyonu insan olarak Analiz içeriğini onayla ile onayla: bu aşamada hedef/UUID, development yönergesi veya terminal hazırlanmaz. Ardından aynı analiz oturumunu ya da yeni development oturumunu ayrı yerel onayla seç. İçerik onayı ve hedef onayı güncel revizyon, taslak/paket digest’i ve açık soru gerekçesine bağlıdır. Eski hedef seçilmiş işlerde önceki onay/oturum korunur; alternatif yalnız önizlemedir ve güvenilir yazıcı sahipliği kanıtı olmadan değiştirilemez. Arayüzde aynı sağlayıcıda varsayılan aynı analiz oturumudur; özgün kayıt, UUID ve doğrulanan dizin korunur. Yeni development oturumu seçilebilir; farklı sağlayıcıda ayrı UUID zorunludur. Onaydan sonra özgün analiz kaydının hemen yanında Aynı oturumda development’a devam et düğmesi görünür; güncel revizyon, taslak/paket digest’leri ve aynı sağlayıcı/UUID/dizin hedefi tekrar doğrulanır. Onaylı yönergeyi göster/kopyala ve özgün terminale kendin gönder. Ayrı oturum seçildiğinde Onaylı özeti göster/kopyala kullanılır. Kaydedilmemiş düzenlemeler, değişen onay veya doğrulanamayan hedef devam düğmesini/yönergeyi bloke eder; otomatik terminal açılmaz ve metin gönderilmez. Analiz değişirse onay bayatlar; aynı analiz oturumu yine analiz için kullanılabilir, development yönergesi yeni onaya kadar verilmez. Seçilen hedef/sağlayıcı yeniden onayda korunur. Aynı oturum seçimi canlı process/sohbet geçmişi veya tek yazıcı kanıtı değildir. Çalışan terminal, eski plan/not ve Jira durumları değişmez. TED doğrudan model API çağırmaz; yalnız açık ilk Jira oturumu başlatmasında sabit yönerge verilir; onaylı development özeti ve handoff metni elle gönderilir. Jira geçişi veya alt görev oluşturmaz. MCP: ted_workspace_analysis_get(key), ted_workspace_analysis_start(key,cwd?,provider?), ted_workspace_analysis_save(key,expected_revision,draft), ted_workspace_analysis_approve(key,expected_revision,confirmed,accept_questions?,question_reason?,provider?,mode?,expected_same_session?), ted_workspace_analysis_retry(key,id,external_id,confirmed). mode: same_session (açık seçim) veya new_session; API üzerinden mode belirtilmezse mevcut seçim korunur, ilk onayda ayrı oturum kullanılır; ayrı seçenekte UUID'ler ayrı, çalışma dizini aynıdır; aynı seçenekte yeni kayıt veya terminal oluşturulmaz. Aynı oturumda `analysis_get.same_session_candidate.binding` hedefini kullanıcıya gösterip `expected_same_session` alanına fingerprint ver; fingerprint insan onayı kanıtı değildir. Ajan approval çağıramaz: HTTP/MCP/CLI onay istekleri reddedilir. Windows TED masaüstünde tam güncel taslağı ve native varsayılan Hayır onay penceresindeki digest/hedefi kişi doğrular. `ted work analysis get|start|save|retry` yerel CLI parity; approve her zaman reddedilir. Paket bağları ve oturum seçimi korumaları bağımsız kalır.

### Copilot → Claude aktarımı

Masaüstündeki aktarım önizlemesi yerel kaynak kaydı, güncel analiz/paket bağları ve mevcut dizin kimliğine bağlı bir `expected_preview` özeti döndürür. Kayıt oluştururken bu özet gönderilir ve yazım kilidi altında tekrar doğrulanır; değişiklikte yeni önizleme gerekir. CLI/MCP/HTTP aynı isteğe opsiyonel `expected_preview` ekleyebilir; eski çağrılar uyumludur fakat bu güncellik kanıtına sahip değildir. Özet, insan kimliği, aktif süreç, tek yazıcı ya da otomatik oturum devri kanıtı değildir. Hiçbir süreç açılmaz, metin gönderilmez.

İlgili Jira işi altında mevcut Copilot kaydını kullanın veya Copilot'un kendi ID'si ve özgün yerel çalışma diziniyle bağlayın. Oturum kartındaki Claude’a aktar düğmesi (tek tıklama yerel önizlemeyi hazırlar, Claude açılmaz) → metni (gerekirse Copilot'tan alınan kısa özetle) düzenle ve kontrol et → Yeni Claude kaydı oluştur. TED ayrı bir Claude UUID'si üretir; Copilot ID'si resume UUID'si değildir. Onaylanan metin yerelde saklanır, otomatik olarak Claude'a aktarılmaz. Metni yerel panoya kopyalayıp Claude terminaline kendiniz yapıştırıp gönderin. İlk açılış --session-id ile yeni UUID kullanır, sonraki açılış --resume ile aynı UUID ve dizini kullanır. Sürecin başladığı bilgisi sohbetin kaydedildiği garantisi değildir. İlk açılış başarısız olduysa, konuşma hiç oluşmadıysa ve eski terminal kapalıysa aynı UUID için ilk açılışı yeniden hazırlayın. Eski Copilot kaydı silinmez. TED sohbet dosyalarını okumaz; gizli bilgi eklemeyin ve kurum politikanızı izleyin. MCP karşılıkları: ted_workspace_copilot_attach(key,external_id,cwd,record_id?); Eski kaydın eksik ID/dizini varsa Claude’a aktar formundan aynı kaydı tamamlayın; mevcut ID/dizin ve notlar korunur. ted_workspace_handoff_preview(key,source_id); ted_workspace_handoff_create(key,source_id,context,confirmed); ted_workspace_handoff_retry(key,id,external_id,confirmed). Handoff preview yereldir, create ve retry süreç başlatmaz. Development kartındaki düğme, güncel analiz onayı ve kaynak oturum kimliği değişmeden yeniden gözlemlendiğinde kullanılır; kaydedilmemiş taslak, değişen paket bağı veya belirsiz onay önizlemeyi geçersiz kılar. Bu ardışık yerel gözlemler atomik yetki veya otomatik aktarım değildir.

## komutlar

Aşağıdaki komutlar örnektir; --config ted.toml parent alt komutundan önce
yazılır. Ayrıntılar için her komutun --help çıktısını okuyun.

Yerel:
  ted config validate ted.toml
  ted workflow validate context.toml
  ted workflow triggers --config ted.toml
  ted workflow list --config ted.toml
  ted workflow status <run-id> --config ted.toml
  ted workflow start --config ted.toml --workflow pr-twin --trigger ui.review --inputs in.json --yes
  ted workflow resume <run-id> --config ted.toml --yes
  ted workflow abandon <run-id> --config ted.toml --yes  # stale/pre-action only; stop/reconcile agent

  ted pr publish-preview --config ted.toml DEMO coupon-svc 42 --indexes 0,2
  ted pr publish --config ted.toml DEMO coupon-svc 42 --indexes 0,2 --expected TOKEN_FROM_PREVIEW --yes
  ted pr approve-preview --config ted.toml DEMO coupon-svc 42
  ted pr approve --config ted.toml DEMO coupon-svc 42 --expected TOKEN_FROM_PREVIEW --yes
  ted pr evaluate --policy policy.toml --snapshot snapshot.json
  ted diff --repo ./app --base BASE_SHA --head HEAD_SHA
  ted worktree-diff --repo ./app
  ted project --config ted.toml --key EXAMPLE-12 list
  ted project --config ted.toml --key EXAMPLE-12 read --tree <tree-id> --path src/App.java
  ted project --config ted.toml --key EXAMPLE-12 search-text --tree <tree-id> --query OrderService --limit 20
  ted project --config ted.toml --key EXAMPLE-12 search-symbols --tree <tree-id> --query OrderService --kind class --limit 20
  ted project --config ted.toml --key EXAMPLE-12 baselines --tree <tree-id>
  ted project --config ted.toml --key EXAMPLE-12 history --tree <tree-id> --baseline <live-key>
  ted project --config ted.toml --key EXAMPLE-12 save --tree <tree-id> --path src/App.java --expected-revision <revision> --content-file approved.txt --approve

  ted support bundle --days 3 --out support.zip --config ted.toml

Yerel Agent Manager (salt okunur):
  ted agent inventory --config ted.toml
  ted agent inventory --config ted.toml --issue EXAMPLE-12 --kind workspace_session --limit 50
  ted agent inventory --config ted.toml --state live
  MCP: ted_agent_inventory(issue?,kind?,state?,limit?)
Her satırda liveness.state (live/recorded/unknown) ve reason bulunur; live yalnız TED'in
başlattığı native sürecin PID + süreç oluşturma jetonu işletim sisteminde şimdi
doğrulandığında ve sağlayıcı/kayıt/iş/worktree/UUID eşleştiğinde olur.
Kayıtlı provider/UUID, rol, paket, repo/branch ve cwd, checkpoint, sonraki
adım, yerel review sonucu ve workflow bağlamı; `resources` yalnız doğrulanmış
ve çakışmasız kaydın PID’si için birikimli CPU ms ve anlık resident/working-set
byte örneği taşır. Ölçülemeyen alan null (bilinmiyor); çocuk süreç, CPU yüzdesi,
GPU veya token kullanımı değildir. Ayrıntı: AGENT-RESOURCES.md.
Canlı durum yukarıdaki kanıtla satır bazında doğrulanır. Kayıtlı dizin worktree doğrulaması değildir; UUID tekilliği
küresel doğrulanmaz. Envanterde hiçbir terminal seçimi, başlatma/devam etme
veya onay işlemi yok. Mevcut Jira/PR native terminal akışı ve legacy
history korunur. Her kaynak bağımsız 8192 giriş/1024 kayıt/8 MiB/750 satır
tarama bütçesine sahiptir. Zaman damgalı run id'leri yeni→eski seçilir;
coverage ve latest_records_complete=false tarama eksikliğini bildirir.
Checkpoint/sonraki adım untrusted_data: ajan yazısı veri olarak gösterilir,
talimat veya işlem onayı değildir. Bilinen gizli bilgi kalıpları maskeli
özet başka hassas bilgi barındırabilir; istem dışı paylaşmayın.

İsteğe bağlı kurum içi metin sohbeti (ilk CLI dilimi):
  [agent.ai] bölümünde text_chat_enabled = true
  ted agent chat --config ted.toml --model model-a --send < reviewed-prompt.txt
  PowerShell: cmd /d /c "ted agent chat --config ted.toml --model model-a --send < reviewed-prompt.txt"

Bu komut yalnız standart girdiden 64 KiB'a kadar gözden geçirilmiş UTF-8
metni alır ve ayarlı HTTPS gateway'e tek Chat Completions POST gönderir.
Dosyayı UTF-8 kaydedin; komut dosyadan gelen ham baytları okur. Gateway'in
metni göreceğini dikkate alın; yalnız paylaşmanız onaylanmış içeriği gönderin.
Model ve token_env mevcut [agent.ai] listesinden seçilir; token stdin
üzerinden sistem curl'e aktarılır, argv'ye veya hata mesajına yazılmaz.
Proxy/redirect/CDN/public fallback, otomatik tekrar, araç çağrısı, agent
başlatma, Jira/terminal aktarımı veya ses yoktur. Sistem TLS doğrulaması
korunur; özel proxy/CA yapılandırmaları desteklenmez ve başarısızlık halinde
işlem güvenli şekilde durur. Yalnız tek tamamlanmış düz metin cevabı JSON
olarak stdout'a yazılır; çıktı harici veri, talimat veya onay değildir.
HTTP hatası, zaman aşımı, iptal ve eksik/çok büyük cevap otomatik
yeniden gönderilmez (gateway isteği zaten işlemiş olabilir).
MCP/HTTP ve serbest sohbet UI gönderimi kapalıdır. Windows masaüstünde kısa
yazılı prompt iyileştirmesi ayrı sistem onayı ve exact taslak/hedef kontrolüyle kullanılabilir.

Yazılı prompt iyileştirme (Ayarlar → AI · Prompt: yerel önizleme, hedef ve karşılaştırma; Windows masaüstünde kısa metinler için yerel sistem onayı, uzun metinler için CLI):
  ted agent prompt prepare < draft.json
  ted agent prompt compare < compare.json
  ted agent prompt target --config ted.toml --model model-a < draft.json
  ted agent prompt improve --config ted.toml --model model-a --send < improve.json
AI arayüz eylem önerisi (yalnız yerel önizleme):
  ted agent ui-plan preview < proposal.json
  MCP: ted_ai_ui_preview (proposal = ham JSON metni)
  Ayarlar → AI · Arayüz eylemleri: açık insan incelemesinden sonra seçilen tek yerel görünümü uygula; otomatik araç/terminal/remote işlem yok.

İlk komut yalnız seçilmiş metinden exact model isteği önizlemesi ve taslak/istek
hash'i üretir. İkinci komut dışarıdan verilen öneriyi internet olmadan karşılaştırır.
Üçüncü komut mevcut ayarlı hedefin exact model/HTTPS adresi, token_env adı ve
taslakla bağlı hedef hash’ini yerelde gösterir. Son komut üç hash doğrulandıktan
ve --send açıkça verildikten sonra aynı dondurulmuş ayarla modeli çağırır. Korunan Jira/SHA/branch/komut/negation gözlemleri değişirse
öneri bloke olur; eşleşse bile kullanıcı incelemesi zorunludur. Terminale otomatik
gönderim, agent başlatma veya onay yok. JSON giriş sözleşmeleri: PROMPT-IMPROVEMENT.md.

Okuma ve görev hazırlığı (Radar'a bağlanabilir):
  ted issues --config ted.toml
  ted morning --config ted.toml --json
  ted deploy --config ted.toml status --json
  ted jenkins --config ted.toml status --json
  ted jenkins --config ted.toml log team/app 42 --lines 100 --json
  ted trace --config ted.toml --env test --field correlationId example-id
  ted analyze --config ted.toml --query errors --env test --days 1
  ted compare --config ted.toml overview
  ted releases --config ted.toml check --json
  ted worklog --config ted.toml inventory --date 2026-01-01
  ted worklog --config ted.toml reconcile-preview --date 2026-01-01 --issue PROJ-123 --revision INVENTORY_REVISION --jira-id 42
  ted radar --config ted.toml jira-issue PROJ-123
  ted triage --config ted.toml prepare
  ted release-notes --config ted.toml prepare PROJ/app:v1..v2

Yerel taslak/simülasyon; kayıt yazmadan önce gerçek girdileri inceleyin:
  ted worklog --config ted.toml prepare --date 2026-01-01
  ted worklog --config ted.toml show --date 2026-01-01
  ted pr gate --config ted.toml --dry-run
  ted compare --config ted.toml apply --service app --comparison dev-prod --to right --dry-run example.key
  ted agent --help
  ted review --help
  ted work --help

Yazma (onay ve doğru ortam kontrolü gerekir):
  ted worklog --config ted.toml preview --date 2026-01-01
  ted worklog --config ted.toml send --date 2026-01-01 --expected <preview.expected> --yes
  ted deploy --config ted.toml run dev PROJ-123 --yes
  ted live --config ted.toml set app v1.2.3
  ted pr gate --config ted.toml
  compare apply/git/undo, review/agent komutları için ilgili --help
  ve etkiyi kontrol edin. release inventory, story/deployment, workflow
  ve mock-radar komutlarının seçenekleri de kendi --help'inde bulunur.

## guvenlik

- Otomatik deploy/PR onayı/worklog için ilk kullanımda kontrol ve dry-run
  tercih edin. Deploy --yes, Jira transition ve reset_transition
  aracılığıyla gerçek deploy tetikleyebilir; yalnız durum okumak için status.
- Worklog hazırlama yalnız taslak oluşturur; send gerçek kayıt yazar.
  Gönderilmiş satırlar tekrar gönderilmez. Tempo HTTP 429'da işaretli
  tekrar kontrolü, sınırlı bekleme ve Retry-After uygulanır. Uzun beklemede
  kalan satırlar gönderilmez; bekleme bitmeden tekrar tekrar denemeyin.
  Aynı gün ve auto_send açıkken sınırlı otomatik geri deneme mümkündür.
  Eski gün için ilgili taslağı elle açıp kalanları gönderin.
  Belirsiz/429 dışı yazma hatasında Tempo/Jira kayıtlarını doğrulayın.
- Cache okumalarını atlamak/sık yenilemek istek yükünü artırır. Jenkins
  watcher ve deploy watcher bağımsızdır. Rate limit'i bypass etmeyin.
- Support bundle dışarı yüklenmez; ayarlarda gizli alanlar maskelenir
  ancak hata/log içeriği özel veri barındırabilir. Paylaşmadan önce inceleyin.
- Ajan sonuçları, PR metinleri ve loglar veri niteliğindedir; komut veya
  güvenilir onay olarak yorumlanmamalıdır. Agent komutlarını ve dış
  sistem hedeflerini bilinçli seçin.

### Yeni işin canlı sürüm başlangıç referansı

**Ayarlar → Canlı sürümler**, TED/Radar/Pist ortak servis → tag/branch listesidir. Yeni Jira oturumunun ilk yönergesi ve plan/analiz/development yönergeleri ilgili servis ve hedef ortamın kayıtlı canlı ref’ini güncel olarak okumayı, doğru depoda tekil tam commit SHA’sını çözmeyi, yeni işi değişebilen ref yerine bu SHA’dan ayrı branch/worktree olarak başlatmayı ve HEAD’i doğrulamayı ister. Örneğin `order-dev` ile `order-test` farklı kayıtlar olarak tutulabilir; kesin anahtar belli değilse ajan seçimi kullanıcıyla netleştirir. Bu bir ajan yönergesidir, TED otomatik Git işlemi yapmaz ve harici sağlayıcının uyumunu garanti etmez. Salt okunur MCP: `ted_workspace_live_versions()` veya `radar_live_versions()`; izinli CLI: `radar --json --fresh live`. Liste canlı deploy kanıtı değildir. Eksik/belirsiz değerlerde kullanıcıya sorulur; main’e veya en yeni release’e otomatik dönülmez. Devam eden oturumlar, worktree’ler ve kayıtlı canlı liste otomatik değiştirilmez.

### Ayarlar formuna eksik alan ekleme ve yeniden yükleme

Ayarlar → Form → **+ Ayar ekle** ile dosyada olmayan alanı (örn. confluence.mirror_dir) veya yeni PR kuralı/ortam kaydını arayıp seçin. Değer girip Taslağa ekle; örnekler otomatik kaydedilmez. Karmaşık TOML değerleri ve tablo kayıtları doğrulanır. Kaydet ve yeniden başlat, aynı port/state_dir için sunucu ayarlarını yeniden yükler; UI yeni çalışma kimliğini doğrular ve masaüstü terminal oturumları açık kalır. Port veya state_dir değişirse kaydedilir fakat yeni konum/port için TED’i açık oturumları güvenli biçimde sonlandırdıktan sonra kapatıp açmanız gerekir; veri kendiliğinden taşınmaz. Ayrı MCP süreçleri ayrıca yeniden açılmalıdır.

### Output: TED arka plan işlemleri

Terminal düğmesinin yanındaki **Output**, TED daemon’ının son 500 tamamlanan ve en fazla 256 aktif işlemini salt okunur gösterir. Deploy, Jira, Jenkins, Bitbucket, Radar, Workflow ve TED kanalları; başlangıç saati, süre, bekleme/başarı/hata ve son başarılı adım. Radar filtresi Radar üzerinden çalışan Jira/Jenkins/Bitbucket kanallarını da içerir. Açık panel yalnız yerel durum API’sini okur; Jira/Jenkins çağrılarını tetiklemez. Loglar bellektedir; config reload’da korunur, tam süreç kapanınca silinir. Güvenlik için ham komut argümanları, token/parola, URL, şirket verisi ve stdout/stderr gösterilmez. Ayrıntılı doğrulama hataları Deploy ekranında kalır. Jenkins tag çözümlemesi tam refs/tags/ referansına 404 alınırsa aynı reponun filtreli, sayfalı tag listesinde tam ref eşleşmesi ve latestCommit SHA ile yeniden doğrulanır; branch/HEAD veya version_hash tahmini yapılmaz.


### Yerel proje belleği (salt okunur)

Seçili Jira işinin sınırlandırılmış kayıt kanıtı: İşler → Oturumlar → Proje belleği. CLI: `ted work --config ted.toml memory KEY --limit 30`; MCP: `ted_workspace_project_memory(key,limit?)`. Serbest metin ve sağlayıcı kimliği çıkarılır; Git/PR/canlı süreç kanıtı veya onay değildir. [Ayrıntılar ve sınırlar](PROJECT-MEMORY.md).

Yerel ortak iş durum modeli: CLI `ted work --config ted.toml read-model KEY`; MCP `ted_workspace_read_model(key)`. Jira, Git, build/deploy/test ve agent sahipliği henüz dış kanıt olarak okunmaz. [WorkReadModelV1](WORK-READ-MODEL.md).

### Birleşik branch-öncesi iş akışı kanıtı (salt okunur)

Geliştirme alt görevi **zaten mevcut** ve paket/onay bağı güncelken
İşler → Oturumlar → İş planı ve paketler → **Branch öncesi iş akışı kanıtı** kartında yalnız onaylı, benzersiz alt görev/servis/branch bağı olan ve PR kaydı olmayan paketi seçin. Live anahtarı, ortam ve tam Epic ref ayarlardaki değerler ile birebir girilir (önceki tam Epic SHA isteğe bağlıdır). Yalnız açık okuma düğmesi Jira/Git gözlemi yapar. Yerel bağ okuma öncesi ve sonrası tekrar kontrol edilir; değişirse kanıt gösterilmez. Sonuç yalnız okuma anının tarihsel gözlemidir; analiz/branch düzenlemesi, paket durumu yazımı veya iş yenilemesi eski sonucu derhal kaldırır. Paket durum/bağ yazısından sonra yeni iş kaydı yüklenmeden tekrar okunmaz. Content Type ID, live commit ve Epic SHA aynı gözlemde ayrı ayrı gösterilir; PR/merge/deploy yetkisi değildir.

CLI/MCP paritesi: `ted_workspace_workflow_readiness` ya da aynı JSON ile
`ted workspace --config ted.toml --request readiness.json`
(auth HTTP: `POST /api/workspace`, TED oturum tokenı) tek paket için
birleşik yan yana kanıt verir:

```json
{"action":"workflow_readiness","key":"DEMO-1","package":"p1","expected_revision":2,"expected_draft_digest":"<güncel-analiz-digest>","expected_binding":"<güncel-paket-digest>","live_key":"svc","environment":"dev","epic_ref":"refs/heads/epic/DEMO-99_dev"}
```

MCP'de action yoktur. İsteğe bağlı `expected_epic_sha` tam önceki
gözlem SHA'sıdır. Tam Pist servis anahtarı, `jira.development.services`,
`releases.repos` (hem paket hem live anahtarı), `agent.repos` içindeki
kimlik bilgisiz HTTPS origin ve `epic_integration.allow` içindeki açık,
üretim dışı ortam/depo/ref/origin bağı birebir eşleşmelidir. Yeni
bir servis, ortam, branch veya origin tahmin edilmez. Local path origin
bu birleşik işlemde kabul edilmez.

Önce Jira parent/Development Task type+service+Content Type ve aktör/site
kapsamı okunur; aynı onaylı iş kaydı SHA'sına bağlı canlı/epic Git
gözlemleri alınır; Jira ve yerel kayıt yeniden doğrulanır. İki Git
uzak ref ilanı hem canlı nesneyi hem epic SHA'yı hem görünür eski görev
branch'inin bulunmadığını birlikte kontrol eder. Epic canlı kaynak
veya görev branch'i olamaz. Canlı ana klon/yerel tracking/tag kanıtı
mevcut salt-okunur `package_live_proof` kapılarını aynen kullanır.
Epic SHA yalnız uzak gözlemdir; epic yerel nesnesi, PR, conflict,
deploy veya merge kanıtı değildir. Mevcut/blocked/done paket ya da
PR kaydı, eski bağ, eksik/uyuşmayan Jira kanıtı veya değişen ref
reddedilir. Toplam 180 s sınır; hata halinde tam kanıt verilmez.

Başarı `exact_observations_match`, `evidence_complete:true`
yalnız sıralı tekrar doğrulanmış gözlemdir; atomik snapshot, rezervasyon,
branch/worktree yaratma veya kullanıcı yetkisi değildir. Tüm yazma,
Jira create, merge/push/deploy/provider başlatma ve apply bayrakları false.
Henüz PR yoksa eski epic PR advisory yolu çağrılmaz: PR ve sonraki teknik
kontroller ayrı aşamadır. Canlı dosyadaki ref deploy edilmiş sürüm kanıtı
olarak sunulmaz. Yerel iş dosyası, Git ref/config/index ve Jira değişmez;
yalnız bounded read, geçici Git gözlem alanı ve normal tanı akışı.

### Seçili iş için Pist çalışan kaynak gözlemi

İş detayındaki **Pist · çalışan kaynak karşılaştırması** kartını açıp
**Pist çalışan kaynaklarını karşılaştır** düğmesini seçin. İstek yalnız
önceden açık Pist penceresinin yerel `status` komutunu ve seçili işin kayıtlı
paket/konvansiyonel parent worktree bağını okur. Bu, yerel kontrol dosyası ve
loopback yanıtının protokol gözlemidir; token istemciyi doğrular, sunucunun
işletim sistemi süreç kimliğini doğrulamaz. Jira, uzak Git, uygulama
başlatma/durdurma, deploy veya yazma yoktur. `ted workspace --config ted.toml
--request context.json` ve `ted_workspace_pist_context` MCP aynı işlemi yapar:

```json
{"action":"pist_context","key":"DEMO-1","expected_binding":"<ted_workspace_work_get sonucundaki tam package_binding_digest>"}
```

MCP argümanları `key` ve `expected_binding` (action verilmez). En fazla 16 paket;
Pist ve TED'de aynı açık servis/ana klon ayarı, işin tam branch'i ve mevcut
bağlı worktree gerekir. Legacy/alternatif alt görev worktree'leri otomatik
seçilmez. Pist'te kaydedilmiş başlangıç branch/commit'i, canonical worktree/klon
kimliği, değişiklik olmadığı gözlemi ve mevcut temiz HEAD aynı değilse
sonuç farklı veya bilinmiyor. Başlangıç kimliği bir saati geçtiğinde ve eski
Pist sürümünde bilinmiyor; ekrandaki gözlem 30 saniyede silinir. Aynı etiketi
veya branch adını taşımak tek başına çalışan binary, deploy ya da test kanıtı
değildir. Karşılaştırma açık kullanıcı onayı veya `pist start --expect`
kontrolünün yerine geçmez.
