# TED Manual — çevrimdışı kullanım kılavuzu

TED, Radar üzerinden kurumsal veri okur, yerel web panelinde işlerinizi takip
eder, dosya tabanlı görevleri dış ajanlara hazırlar. İşlem örneklerindeki
PROJ, app, URL, alan ID'leri ve yollar hayalidir; kendi değerlerinizle değiştirin.

Bölümler: ted manual kurulum | ayarlar | komutlar | guvenlik
Her komutun gerçek seçenekleri: ted <komut> [alt-komut] --help.
Config dosyasının tamamı: ted manual ayarlar.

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
- ted update --check yeni release'i kontrol eder. Kurulum için açık terminal
  oturumlarını kapatın ve TED'i tepsiden tamamen kapatın; aynı yapılandırmayla
  ted update çalıştırın. Açık veya durumu bilinmeyen masaüstü/hostta kurulum
  ertelenir; hiçbir süreç otomatik kapatılmaz.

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
  TED kendisi model çağırmaz. Çalıştırılan komut sizin yetkinizle çalışır.
- [update] enabled, interval_hours, repo/base/proxy. Güvenilir release
  kaynağı kullanın; değişen sürüm otomatik kurulabilir.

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
TED → Confluence: anahtar/kelime veya CQL ile arama, alanlar, Markdown sayfa içeriği ve ham storage (metin); yerel ayna durum/arama/çekme, graf ve wiki denetimi. Hiçbir otomatik sorgu yoktur. Radar settings.json'daki Confluence profili ve token kullanılır. Ayna yolu için `[confluence] mirror_dir = "C:/work/confluence-mirror"` veya RADAR_MIRROR_DIR; varsayılan yol yok. Alt ağaç çekme isteğe bağlı ve derinlik 1–3; kirli sayfalar korunur. Uzak sürüm kontrolü her ayna sayfası için ayrı çağrı yapar. Push önizlemesi yazmaz; gerçek gönderim için allow_push = true ve açık onay gerekir; önizlenen içerik değişirse veya uzak sürüm ilerlemişse durur. Force/ham blok silme yok. Eski biçim taşıması önizleme ve onayla yerelde yapılır.

MCP (STDIO): `ted mcp --config ted.toml --cwd .` aynı TED config ve typed Confluence işlemlerini sunar. MCP istemcisinde command: ted.exe, args: ["mcp","--config","C:/work/ted.toml","--cwd","C:/work"]. tools/list ile `ted_confluence_*` araçları keşfedilir. UI ve MCP aynı Radar köprüsünü, ayna yolu ve push güvenlik kurallarını kullanır. Diğer Radar araçları `radar mcp` ile erişilebilir. TED MCP ek olarak 28 `ted_workspace_*` aracıyla Günüm, Jira iş bağlamı, yerel oturum ve paket işlemlerini sunar.

### Claude CLI MCP otomatik kurulumu
Ayarlar → Claude CLI · MCP kurulumu → MCP kayıtlarını denetle. TED yalnız ted, radar, pist adlarını ve beklenen sabit yerel native komutu gösterir; diğer kayıtların içeriğini göstermez. Eksik MCP’leri yapılandır ile kullanıcı kapsamına eklemeyi onayla. Proje/yerel çakışmalar ve farklı aynı adlı kayıtlar korunur; özel CLAUDE_CONFIG_DIR veya exclusive yönetilen MCP dosyası varsa otomatik ekleme yapılmaz. TED --config ve --cwd mutlak yollarını, Radar --cwd ile aynı ayar kapsamını kullanır; Pist'e yalnız mevcut PIST_HOME ayar yolu sabitlenir. Kullanıcı ortamı değişmez, token/parola taşınmaz. Kayıt eklemesi Claude CLI’nin yerel mcp add komutuyla (native veya resmi npm kurulumu; güncel paket executable'ı, eski paket Node.js cli.js) yapılır ve kayıt okunarak doğrulanır; sunucu bağlantısı/model çağrısı yoktur. Yeni Claude oturumu aç. CLI: ted claude-mcp --config ted.toml --cwd . preview; ardından ted claude-mcp --config ted.toml --cwd . configure --preview-id <id> --approve. MCP: ted_claude_mcp_preview, ted_claude_mcp_configure(preview_id,confirmed). Onaydan sonra önizleme değişirse yeniden denetle.

### Günüm ve Claude çalışma alanı
Günüm: en fazla üç odak, son kayıtlar, önbellekten deploy ve elle review/build yenileme. İşler içinde Claude oturumlarını gör, aynı UUID ile mevcut yerel oturumu devam ettir. Windows'ta yalnız açık onaylı Devam et, terminal açar; eksik dizin için eski UUID ve doğru klasörle bağlama yap. macOS/Linux'ta komut/dizin gösterilir. İlk work.json mutasyonu orijinal dosyayı work.pre-workspace.json olarak saklar; eski oturumlar, plan, timeline ve agent-runs silinmez. Claude MCP'den ted_workspace_session_attach(key,cwd,external_id), ted_workspace_work_context(key,include_dev), ted_workspace_session_checkpoint(key,external_id,summary,next_action). Güncel gerçek UUID kullan; ortam değişkeni id'si /clear veya ID'siz resume sonrası güncel olmayabilir. TED model çağırmaz; otomatik ajan başlatma anahtarı eski config uyumluluğu için korunur ancak UI yeni ajan başlatmaz. Eski açık CLI iş akışı ve kayıtlar korunur.

### Copilot CLI yönetimi
Jira işinde Claude CLI veya Copilot CLI seç, yeni oturumu hazırla ve TED terminalinde açıkça başlat. Tam Copilot UUID ile mevcut oturum aynı cwd'de --resume=UUID; yeni oturum --session-id UUID. Native veya resmi npm Node loader seçilir; TED MCP hesabı, izin, güven, sandbox veya kurumsal politikaları değiştirmez. MCP: ted_workspace_session_prepare(key,provider,cwd?), ted_workspace_session_retry(key,id,external_id,confirmed), ted_workspace_resume_info(key,id), ted_workspace_resume(key,id,confirmed). Copilot için checkpoint sağlayıcısı ve tam UUID açıkça verilir.

### Analiz → Development
İlgili Jira işinde ayrı analiz alt görevi yoksa bile Analizi başlat; tek mevcut geçerli oturum dizini varsa kullanılır, yoksa config tabanlı standart iş klasörü (<state_dir>/work/<KEY>/request) otomatik oluşturulur. Farklı mutlak dizin seçimi isteğe bağlıdır. Sağlayıcıyı seç; ilk analiz terminali açıkça başlatıldığında sohbet sabit analiz yönergesiyle otomatik başlar. Mevcut oturumda tekrar gönderilmez; eski kayda manuel kopyalama seçeneği vardır. Adım adım görünüm veya tüm alanlar ile kullanıcı taslağı olgunlaştırabilir. Ajanın yetkili TED MCP erişimi varsa analysis_get ve analysis_save ile güncel revizyonu okuyup amaç, iş kuralları/gereksinimler, varsayımlar, kabul kriterleri, açık sorular ve karar/risk metinlerini kaydeder; yoksa birlikte hazırlanan sonucu formdan kaydet. MCP revizyonları yerelde otomatik görünür; kaydedilmemiş insan düzenlemesi korunur. Analizi yenile de kullanılabilir. Amaç, gereksinimler ve kabul kriterleri gerekli; çözülmemiş açık sorular gerekçeli ve açık kabul ister. Kaydedilen revizyonu insan olarak onayla → Development’a geç. Arayüzde aynı sağlayıcıda varsayılan aynı analiz oturumudur; özgün kayıt, UUID ve doğrulanan dizin korunur. Yeni development oturumu seçilebilir; farklı sağlayıcıda ayrı UUID zorunludur. Onaylı özeti göster/kopyala ve özgün ya da ayrı terminale kendin gönder. Analiz değişirse onay bayatlar; aynı analiz oturumu yine analiz için kullanılabilir, development yönergesi yeni onaya kadar verilmez. Seçilen hedef/sağlayıcı yeniden onayda korunur. Aynı oturum seçimi canlı process/sohbet geçmişi veya tek yazıcı kanıtı değildir. Çalışan terminal, eski plan/not ve Jira durumları değişmez. TED doğrudan model API çağırmaz; yalnız açık ilk Jira oturumu başlatmasında sabit yönerge verilir; onaylı development özeti ve handoff metni elle gönderilir. Jira geçişi veya alt görev oluşturmaz. MCP: ted_workspace_analysis_get(key), ted_workspace_analysis_start(key,cwd?,provider?), ted_workspace_analysis_save(key,expected_revision,draft), ted_workspace_analysis_approve(key,expected_revision,confirmed,accept_questions?,question_reason?,provider?,mode?,expected_same_session?), ted_workspace_analysis_retry(key,id,external_id,confirmed). mode: same_session (açık seçim) veya new_session; API üzerinden mode belirtilmezse mevcut seçim korunur, ilk onayda ayrı oturum kullanılır; ayrı seçenekte UUID'ler ayrı, çalışma dizini aynıdır; aynı seçenekte yeni kayıt veya terminal oluşturulmaz. Aynı oturumda `analysis_get.same_session_candidate.binding` hedefini kullanıcıya gösterip `expected_same_session` alanına fingerprint ver; fingerprint insan onayı kanıtı değildir. Ajan approval çağıramaz: HTTP/MCP/CLI onay istekleri reddedilir. Windows TED masaüstünde tam güncel taslağı ve native varsayılan Hayır onay penceresindeki digest/hedefi kişi doğrular. `ted work analysis get|start|save|retry` yerel CLI parity; approve her zaman reddedilir. Paket bağları ve oturum seçimi korumaları bağımsız kalır.

### Copilot → Claude aktarımı
İlgili Jira işi altında mevcut Copilot kaydını kullanın veya Copilot'un kendi ID'si ve özgün yerel çalışma diziniyle bağlayın. Claude’a aktar → Yerel özeti hazırla → metni (gerekirse Copilot'tan alınan kısa özetle) düzenle ve kontrol et → Yeni Claude kaydı oluştur. TED ayrı bir Claude UUID'si üretir; Copilot ID'si resume UUID'si değildir. Onaylanan metin yerelde saklanır, otomatik olarak Claude'a aktarılmaz. Metni yerel panoya kopyalayıp Claude terminaline kendiniz yapıştırıp gönderin. Bu taslakta yalnız TED'in yerel terminalinden bekleyen (pending) hedefin --session-id ile ilk açılışı desteklenir. Harici açılış, attach, ikinci açılış ve resume bilinçli olarak kapalıdır. Süreç, exact claim token ve doğrulanmış yeni native PID kanıtı olmadan live sayılmaz. Eski Copilot kaydı silinmez. TED sohbet dosyalarını okumaz; gizli bilgi eklemeyin ve kurum politikanızı izleyin. MCP karşılıkları: ted_workspace_copilot_attach(key,external_id,cwd,record_id?); Eski kaydın eksik ID/dizini varsa Claude’a aktar formundan aynı kaydı tamamlayın; mevcut ID/dizin ve notlar korunur. ted_workspace_handoff_preview(key,source_id,context?); ted_workspace_handoff_create(key,source_id,context,confirmed,approval); ted_workspace_handoff_retry(key,id,external_id,confirmed). Handoff preview yereldir, create ve retry süreç başlatmaz. Onay, önizlemenin `approval.token` değerine bağlıdır: nihai metin (context verilince), depo/dal, hedef niyeti ve kaynak anlık görüntüsü (kaynak kayıt/UUID/dizin, tam HEAD SHA, depo kökü, staged index girdileri, değişen dosyaların bayt hash'i, checkpoint hash'i, owner generation, kaynak sahiplik kanıtı). Create aynı kilit altında yeniden hesaplar; herhangi bir değişiklikte (başka metin dahil), anlık görüntü doğrulanamıyorsa (Git değil, birleştirilmemiş indeks, bütçe/zaman aşımı), kaynak doğrulanmış canlıysa veya aynı dizinde başka yönetilen oturum canlıysa (ya da kanıt dizini doğrulanamıyorsa) hiçbir şey yazılmaz. Kanıtsız eski kaynak devredilebilir (Ted'in kararı 2026-12-27) ama ekran harici yazıcının dışlanamadığını yazar; `confirmed` çağıranın beyanıdır, insan onayı kanıtı değildir.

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

Copilot → Claude aktarımı (CLI, UI/HTTP/MCP ile aynı kapılar; hiçbir süreç başlatmaz):
  ted agent handoff preview --config ted.toml --issue EXAMPLE-12 --source s1 --context-file reviewed.txt
  ted agent handoff create --config ted.toml --issue EXAMPLE-12 --source s1 --context-file reviewed.txt --approval TOKEN_FROM_PREVIEW --yes
  ted agent handoff resume-info --config ted.toml --issue EXAMPLE-12 --id s2
Onay belirteci tam metne, depo/dala ve kaynak anlık görüntüsüne bağlıdır; metin veya
çalışma dizini değişirse create hiçbir şey yazmaz. resume-info, ilk açılıştan önce
kaynağın onaylanan durumda olduğunu yeniden doğrular.
  ted agent handoff recovery --config ted.toml --issue EXAMPLE-12 --expected-generation 1
  MCP: ted_workspace_handoff_recovery(key,expected_generation?)
  HTTP: authenticated workspace request {"action":"handoff_recovery","key":"EXAMPLE-12","expected_generation":1}
Recovery yalnız okuma yapar; owner generation, epoch, yedek durumu, yerel kayıt kimliği
ve sınırlı checkpoint/başlatma/çıkış gözlemlerini gösterir. UUID, yol, context,
approval/claim veya rollback digest döndürmez. Başka checkout claim'lerini
doğrulamaz, rezervasyon veya başlatma/yazma yetkisi vermez.
  ted agent handoff rollback-plan --config ted.toml --issue EXAMPLE-12
  ted agent handoff rollback --config ted.toml --issue EXAMPLE-12 --expected-generation 1 --expected-digest <rollback-plan digest> --yes
rollback-plan salt okunurdur; v2 digest mevcut work, ilk yedek ve epoch değerine bağlıdır. Eski digest değerleri geçersizdir; yeni plan alınmalıdır. rollback, ilk aktarımdan önceki work.json baytlarını geri
yükler; mevcut dosya work.post-handoff-<generation>-<özet>.json olarak saklanır; plan okunduktan sonra kayıt değiştiyse (özet uyuşmazsa) geri alma reddedilir. Başlamış bir hedefin çıkışı doğrulanmadıkça geri alma da reddedilir (kayıttaki ended_at ajanın kendi beyanıdır, kanıt değildir; yalnız işletim sisteminin doğruladığı çıkış sayılır), hiçbir şey
üzerine yazılmaz ve aktarımdan sonra yazılanlar geri yüklenen kayıtta yer almaz.
Sıradan Jira oturumu açılırken Git checkout kimliği çözümlenemiyorsa (.git girdisi var, Git hata/zaman aşımı veya değişen yol) başlatma reddedilir. Git olmayan mutlak dizin ancak etkin handoff rezervasyonlarının doğrulanmış checkout'larıyla ayrık olduğu gözlemlenirse kullanılabilir; kaybolan/çözümlenemeyen rezervasyon, ortak üst dizin veya bilinmeyen çalışma dizini başlatmayı engeller. Bu kabul kontrolü süreç ömrü boyunca kalıcı lease değildir.
Windows harici CLI açılışı (TED dışı terminal): TED'in kendi gönderdiği her harici başlatma denemesi için process spawn öncesi state root altındaki handoff-external-attempts dizinine exclusive, nofollow ve file-sync ile belirsiz deneme kaydı yazılır. Exact tekrar aynı kaydı korur; başarısız açılış, süreç sonlandırma, kayıt kapatma veya wrapper çıkışı bunu temizlemez. Bir deneme aynı/örtüşen Git checkout veya Git olmayan üst dizine aitse (ya da kayıt/dizin kimliği artık doğrulanamıyorsa), E2 create/native resume/rollback reddedilir. Tersi de geçerlidir: etkin handoff rezervasyonu ile aynı veya üst/alt checkout kapsamı, farklı Git kökü olsa bile, yeni harici deneme kaydı oluşmadan reddedilir. Doğrulanan ayrık checkout ve normal harici açılışlar kullanılabilir; bu duplicate ordinary launch önleyici değildir. 128 kayıt veya bozuk/bağlantılı/bilinmeyen kayıt sınırında durur; otomatik silme, clear/restore API veya gerçek exit kanıtı yoktur. Elle inceleme gerekli; kayıt silmeye yönelik onaysız bir prosedür yoktur. Aynı state root içindeki E2 ve external dispatch kabulü ortak OS lock altında seri hale gelir. Bu yalnız TED aracılığıyla yapılan harici denemenin kaydedilmiş scope'u için süreç-crash sonrası ihtiyatlı gözlemdir; güç kesintisi/directory flush, host üzerinden belirsiz açılış, başka state root, harici bağımsız süreç veya kalıcı yazıcı lease kanıtı değildir. Eski TED sürümleri bu yeni deneme kayıtlarını ve ortak kabul kilidini bilmez; aktif handoff olmasa bile deneme kaydı varken eski sürüme dönmeyin. Eski sürümle uyumluluk/koruma garantisi ve otomatik temizleme yoktur.

Rollback yalnız tek aktarım generation ve kaynak/check-out kimliği doğrulanmış, aktarım öncesi sıradan oturum listesi birebir değişmemiş durumda değerlendirilir. Aktarım sonrası eklenen, silinen veya değişen sıradan oturumları geri alma silmez/geri sarmaz: işlem arşiv, epoch veya work.json yazmadan reddedilir. Ayrı checkout veya birden fazla aktarım için geniş transaction/manual reconciliation gerekir. Planın ordinary_session_scope_matches alanı ve recovery görünümünün ordinary_session_scope ve source_ownership_observation alanları yalnız gözlemdir; kaynak canlı veya kanıtı çatışmalıysa kilitli geri alma reddedilir. Bozuk/tükenmiş epoch veya farklı generation-zero yedek üzerinden devam reddedilir. Rollback arşivi ve ilk yedek açılmış nofollow issue dizini içinde exclusive oluşturulur; epoch/work değişimleri aynı dizinde rastgele, create-new/nofollow geçici dosyalar üzerinden tek dosyalı atomik rename ve kimlik doğrulamasıyla yapılır. Eski .tmp adları kullanılmaz/silinmez; bağlantılı hedefler reddedilir. Arşiv sonrası hata veya epoch ilerledikten sonraki hata kısmi recovery durumudur: kayıtları incelemeden tekrar denemeyin, epoch geri alınmaz. Bu korumalar crash sonrası çok dosyalı geri almayı atomik yapmaz; directory flush garantisi, kalıcı lease/transaction, aynı kullanıcı tarafından yapılan eşzamanlı path değiştirme ve native Windows kanıtı hâlâ ayrı açık işlerdir.
Eski bir sürüm owner generation alanını bilmez ve yeniden yazarken siler; aktarımdan
sonra eski sürüme dönmeyin, önce rollback-plan'a bakın.
Bu tamamlayıcı taslakta resume-info aktarım hedefi için yalnız yerel meta veri gösterir (harici argv yoktur); CLI/MCP/HTTP harici aktarım açılışı ve attach kapalıdır. Native resume (yalnız TED terminali): Live hedefin kendi native açılışında kaydedilen exact süreç işletim sisteminde çıkmış doğrulanırsa yeni fenced claim ile `--resume UUID` açılır, yeni PID kanıtı eskisinin yerine geçer (eski kanıt, TED terminalinin normal çıkışta yazdığı `ended_at` ile de olsa, kayıtlı exact süreç olmalı ve OS'ça yok doğrulanmalı); süreç açıldıktan sonra kanıt yazımı veya tamamlama başarısız olursa kayıt `starting` kalır (belirsiz süreç varsayılır) ve temizleme #146'daki insan onayını bekler; çıkış doğrulanmamış/eski kayıtlı Live ve Interrupted hedef resume edilmez. Oturumlar ekranında başlatılmış hedefin düğmesi "Claude’da devam et" olur; reddedilirse hata metni ve durumun düz anlatımı (çalışıyor olabilir, çıkış doğrulanmadı, başlatma sürüyor) birlikte gösterilir. Handoff hedefi terminal host açık olsa bile her zaman TED'in kendi sürecinde (in-process) açılır, çünkü claim ve exact süreç kanıtı TED'in sahip olduğu child'a bağlıdır; bu terminal TED kapanınca yaşamaz. Oturumlar ekranı aktarım kartında bunu da yazar. Bir Claude oturumu birden çok işe bağlanabilir ve sıradan resume eskisi gibidir; ama aktarım söz konusuysa UUID tek sahiplidir, iki yönde: aktarım hedefi başka işte kayıtlı UUID'yle açılamaz/devam edemez, aktarımın sahip olduğu UUID başka işe bağlanamaz veya orada devam ettirilemez. Handoff'u host üzerinden açmak (claim ve kanıtı host yoluna taşımak) sıradaki açık iştir. Spawn sonrası başarısız resume'da claim yalnız OS exact child'ın çıktığını doğrularsa (arka planda, kilit tutmadan) live'a döner. Normal aktarım dışı oturumların başlatıcıları korunur. İlk native açılış doğrulanmış checkout kilidi altında pending → starting claim alır; claim'in exact token'ını taşıyan yeni native PID/işlem kimliği kaydedilip tekrar doğrulanmadan live tamamlanmaz. Kayıt/başlatma hatası veya PID kanıtı yoksa Starting tutulur; eski PID çıkışı buna yetmez. Starting rollback koşulsuz reddedilir. Live/Interrupted ve kanıtsız eski kayıtlar, yalnız o tamamlanmış native claim'in exact OS çıkışı doğrulanırsa rollback veya checkout bırakmaya elverişlidir; rollback aynı tek checkout kilidinde başka işin claim'i olmadığını da doğrular (çoklu checkout rollback ertelendi); resume yine kapalıdır. Kanıtsız pending/ended-before-start hedef bırakılabilir. UUID karşılaştırmaları sağlayıcı için büyük/küçük harfe duyarsızdır; çakışan kayıtlar ve okunamayan/bozuk/sınırı aşan sahiplik kayıtları yeni aktarım başlatmayı (create, ilk açılış, rollback) durdurur: hata dosya adını verir ve JSON'u onarın veya yedekten geri alın der. Sıradan (handoff'suz) işler bozuk ilgisiz bir kayıttan etkilenmez. `clear-start` salt okunur kanıt planıdır; gerçek ortak insan onayı ve tüm başlatma yollarında kalıcı checkout lease'i ayrı iş olarak kalır. İlk native açılış, onay sırasında oluşturulan tam v2 token’ı aynı issue/checkout kilitleri altında yeniden hesaplar: aynı HEAD’e işaret etse bile farklı Git dalı, değişmiş checkpoint/bağlam, sahiplik kanıtı, depo/servis bilgisi, kaynak veya hedef kayıt kimliği ya da farklı dizine çözümlenen alias kabul edilmez. Kaydedilen özgün çalışma dizini launch niyetinin parçasıdır; aynı kanonik dizine işaret eden başka bir yazımla yapılan geçerli Copilot bağlaması mevcut kaydı değiştirmez. Yeni token ayrı `approved_snapshot_v2` alanında saklanır; önceki eksik kanıtlı pending kayıtlar otomatik dönüştürülmez ve eski token alanı boş bırakılır (önceki E2b okuyucusu yeni pending kaydı açamaz). Native terminal seçiminin v2 onayı ve yeni hedef UUID’sine bağlı kimliği yalnız bellekte tutulur, kilit altındaki claim sırasında eşleştirilir; rollback sonrası aynı kayıt ID’si yeniden oluşsa bile eski seçim başlatılmaz. Uygulama yeniden açıldığında eski bir pending sekme yeniden seçilmelidir. Bu yerel kanıt kullanıcı kimliğinin doğrulanması değildir ve claim sonrasında harici dosya sistemi değişimini engellemez. Bu dal tamamlanmış genel sahiplik protokolü değildir ve taslak kalmalıdır.  Index'te assume-unchanged veya
skip-worktree girdisi varsa anlık görüntü alınamaz (fail-closed).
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
