# TED

`ted`, `radar` ve Copilot/Claude ajanları için tasarlanan yapılandırılabilir bir
Rust CLI orkestratörüdür. Dış sistem entegrasyonlarını `radar` üstlenir; ajan
yürütmesi Copilot veya Claude'un kendi agent ve skill mekanizmaları üzerinden
yapılacaktır. TED'e özgü agent veya skill dizinleri oluşturulmaz; workflow ve
diğer davranışlar dış yapılandırmayla düzenlenir.

Hedef dağıtım tek TED binary'sidir: Windows'ta `ted.exe`. Radar ve seçilen ajan
CLI'ı ayrı araçlardır; TED bunları binary içine gömme iddiasında değildir.

`ted` CLI olarak kullanılabilir; isteğe bağlı kalıcı daemon ve JavaScript
eklentileriyle genişletilebilir bir web arayüzü hedeflenmektedir. Çekirdek,
şirketlerden ve belirli çalışma alanlarından bağımsız tutulur.
Özel yerel `ted.toml`, `.ted/` ve `.env` dosyaları Git dışında tutulur; bu,
başka yollardaki gizli bilgilerin otomatik korunacağını garanti etmez.

## Hızlı başlangıç

Windows hazır paketinden ilk Jira işinizi okumak için yalnız TED, Radar ve
yetkili Jira ayarlarına ihtiyacınız var. [Jira-only kurulum](docs/KULLANIM.md#1-kurulum-ilk-jira-işimi-aç)
ile başlayın; [yetki ve durdurma tablosu](docs/KULLANIM.md#yetki-ve-durdurma-tablosu)
otomatik gönderim ve dış sisteme yazma davranışlarını açıklar. Yerel doctor
canlı Jira erişimini kanıtlamaz. Pist ve ajan kurulumu daha sonra yapılabilir.

## Özellikler

Bu belgedeki PR ayrıntısı, aktivite, diff, release envanteri, Story hazırlığı ve
deployment karşılaştırması komutları v0.2.0 ve sonrasındadır; worklog daemon'u,
`ted issues` ve `ted worklog` v0.3.0 ile gelir (radar 0.7.0 gerekir).

Bu sürüm TOML konfigürasyonu ve workflow yapısını doğrular, yerel bir PR anlık
görüntüsünü yapılandırılabilir kurallarla değerlendirir ve radar üzerinden
salt-okunur Jira issue, Confluence sayfası, Bitbucket PR ayrıntıları,
aktiviteleri ve diff verisini alabilir.
CLI workflow'ları bu radar işlemlerini bağımlılık sırasıyla çalıştırabilir.
Copilot veya Claude'un kendi interaktif terminal oturumuna geçiş desteklenir.
`ted diff` yerel Git commit'leri arasında merge-base üzerinden salt-okunur
patch oluşturur; çalışma ağacı ve takip edilmeyen dosyalar dahil edilmez.
`ted worktree-diff` HEAD'e göre staged/unstaged değişiklikleri gösterir ve
takip edilmeyen dosyaların yalnız yollarını listeler.
`ted release inventory`, açıkça seçilen yerel branch ref'lerini ve worktree
durumunu kontrol eder;
release veya test kanıtını doğrulamaz ve işlem yapmaz.
`ted story prepare`, radar ile tek Jira issue okur ve yapılandırılabilir alan
kontrolü ile kullanıcı tarafından tanımlanmış soruları gösterir.
`ted deployment compare`, seçilen commit için Jira, PR ve build kanıtlarını
karşılaştırır; deployment başarısını veya verilerin güncelliğini belirlemez.
`ted deploy` ve daemon'daki Deploy sekmesi deploy görevlerini izler (deploy edilen
commit ↔ branch head, bekleyen commitler, build) ve isterseniz yeni push'ları
otomatik deploy eder; tüm kurallar `[deploy]` ile ayarlanır. Ayrıntı:
[docs/KULLANIM.md](docs/KULLANIM.md#16-deploy-takibi-ve-otomatik-deploy).
Arayüzü açmanın en kısa yolu `ted.exe`'yi komutsuz çalıştırmaktır (çift tıklama
dahil): Pist gibi kendi Tauri masaüstü penceresi ve sistem tepsisi açılır.
Pencerenin X düğmesi yalnızca pencereyi gizler; mevcut Worklog, deploy ve PR
izleme ayarları arka planda işlemeye devam eder. Tepsi simgesine tıklamak
pencereyi geri getirir; **TED'den tamamen çık** sunucuyu da durdurur.
Aynı state diziniyle ikinci başlatma mevcut pencereyi açar; ikinci scheduler
başlatılmaz. Komutla: `ted desktop --config ted.toml`,
`ted desktop --hidden` (yalnız tepside), `ted desktop --quit` (tam çıkış). Tarayıcı modu eskisi gibi
`ted daemon` (`--no-open` ile yalnız yerel sunucu). Eski tarayıcı daemon'u
çalışıyorsa masaüstüne geçmeden önce onu durdurun. Windows'ta Pist gibi WebView2
runtime'ı gerekir. `--config` verilmezse önce `./ted.toml`, sonra exe'nin yanındaki
`ted.toml` kullanılır; yoksa örnekten oluşturulur. `radar.executable = "radar"`
gibi yalın bir ad önce ted.exe ile aynı klasörde (`radar.exe` veya
`radar-windows-x86_64.exe`) aranır, sonra PATH'te.

**Confluence.** Doküman araması, CQL, space, ID ile Markdown/ham storage okuma;
yerel ayna çekme, durum, arama, taşıma önizlemesi, graf ve wiki denetimleri.
Varsayılan yalnız istek üzerine çalışır. Ayna yolu `[confluence].mirror_dir`
(veya `RADAR_MIRROR_DIR`); uzak yazma varsayılan kapalıdır. Push için
`allow_push = true`, birebir önizleme SHA-256 doğrulaması, sürüm kontrolü ve
açık onay zorunludur. Yerel kirli dosyalar çekme sırasında ezilmez.
Windows aynı config ile MCP: `ted.exe mcp --config ted.toml --cwd .`.
19 `ted_confluence_*` + 26 `ted_workspace_*` aracı UI ile ortak kod kullanır. Compare git işlemleri için 4 `ted_compare_git_*` aracı (durum, conflict görünümü, önizleme, onaylı uygulama; yalnız stash ve conflict çözümü, `confirmed=true` gerekir, push/checkout/commit yok). PR için `ted_pr_list/detail/diff/drafts/publish_preview/approve_preview` (okuma), `ted_pr_publish` (exact preview token + confirmed) ve `ted_pr_approve` (exact preview token + confirmed; merge yok) ile pod için `ted_pods_list/logs/exceptions` araçları; aynı işlemler CLI'da `ted pr list|show|diff|drafts|publish-preview|publish|approve-preview|approve` ve `ted pods list|logs|exceptions` (yazanlar `--yes` ister; [exact yayın önizlemesi](docs/PR-PUBLICATION.md), [exact PR onayı](docs/PR-APPROVAL.md)).
Deploy ve Jenkins salt okunur araçları: `ted_deploy_status({})`, `ted_deploy_check({env,key})`, `ted_jenkins_status({})`
ve `ted_jenkins_log({job,build,lines?})`. Bunlar CLI'daki `ted deploy status --json`,
`ted deploy check <env> <key> --json`,
`ted jenkins status --json` ve `ted jenkins log <job> <build> --lines 100 --json`
ile aynı yapılandırılmış veriyi döndürür. Durum sorguları anlık gözlemdir;
hata/son doğrulama zamanını kontrol edin. Servisler → Deploy ve ilgili işin
Deploy tablosunda Görevi kontrol et yalnız seçilen görevi yeniler; diğer
satırları veya toplu kontrol zamanını değiştirmez. Görev kontrolü en fazla 30 saniye
sürer; daemon meşgulse en fazla 2 saniye sırada bekler. Son kanıt okunamazsa
eski/doğrulanmamış gösterilir; etkin deploy denemesini ve bildirimi toplu kontrol
sonuçlandırır. CLI/MCP daemon durumunu kaydetmez,
bildirim veya deploy başlatmaz. Jenkins logu yalnız izlenen job veya doğrulanan
doğrudan etkin klasör çocuğu ve sayısal build için, job metadata'sındaki tam
`fullName` eşleşmesi doğrulandıktan sonra okunur. Klasör keşfinde bozuk/kaçış
içeren/tekrarlanan adlar veya iç içe klasörler izlenmez. Keşfedilen çocuğun
liste ve tam job kaydında Jenkins temel build rengi (blue/red/yellow/
aborted/notbuilt, isteğe bağlı _anime) açık olmalıdır; eski grey/disabled renkleri yetki vermez. Yüzde kodlu branch
adları veya farklı/eksik renkli joblar gerekiyorsa tam job adıyla açıkça
ayarlanır. Log 1–2000 satır / 64 KiB ile
sınırlı ve bilinen gizli bilgi kalıpları maskelenerek döner. Maskelenmemiş
başka hassas veriler barındırabilir. `truncated=true` TED'in ilave kestiğini gösterir.
[İşlem sözleşmesi](docs/contracts/deploy-jenkins-read.json).
Radar'ın diğer MCP araçları korunur; kalan eski TED ekranlarının MCP adaptasyonu
aşamalı genişletilir.

**Claude MCP kurulumu.** Ayarlar → Claude CLI · MCP kurulumu → MCP kayıtlarını
denetle. TED, Radar ve Pist'in kendi yerel native executable yollarını, sabit STDIO
argümanlarını ve kullanılacak ayar/dizinleri gösterir. Eksik kullanıcı kapsamı
kayıtlarını inceleyip `Eksik MCP’leri yapılandır` ile açıkça onayla. TED yalnız
`claude mcp add --scope user --transport stdio NAME -- PROGRAM ARGS` üzerinden
eksik kayıtları ekler ve beklenen kaydı yerelde doğrular; hiçbir MCP sunucusunu
başlatmaz veya sağlık/bağlantı kontrolü yapmaz. Farklı aynı adlı kayıtlar, tespit
edilen geçerli yerel/proje kayıtları ve diğer sunucular silinmez/değişmez.
Gösterilen `PIST_HOME` yalnız Pist MCP sürecine sabitlenen mevcut ayar yoludur;
sistem/kullanıcı ortam değişkeni değiştirilmez. Radar `mcp --cwd` ile TED'in
özgün Radar ayar kapsamını kullanır. TED kendi mutlak `--config` ve `--cwd`
yoluyla başlar. Token veya parola config'e kopyalanmaz. Kullanıcı kapsamı
kişisel tüm projelerde kullanılabilir; proje/kurum politikası üstün gelebilir.
Özel `CLAUDE_CONFIG_DIR`, yönetilen özel MCP dosyası veya okunamayan/çakışan
kayıt varsa otomatik ekleme kapalı/ilgili kayıt atlanır. Yeni Claude oturumu aç
veya normal şekilde yeniden başlat. Ayar kaydı doğrulaması, canlı bağlantı
başarısı anlamına gelmez. Claude CLI native veya Windows resmi npm kurulumu desteklenir. Npm shim’i çalıştırmak yerine paket içindeki native executable veya klasik Node.js cli.js doğrudan kullanılır; shell, npm paket indirme veya serbest komut çalıştırma yoktur.
TED CLI: `ted claude-mcp --config ted.toml --cwd . preview`, ardından dönen
`preview_id` ile `ted claude-mcp --config ted.toml --cwd . configure --preview-id <id> --approve`.
MCP üzerinden aynı iki sabit araç `ted_claude_mcp_preview` ve
`ted_claude_mcp_configure(preview_id,confirmed)` bulunur; açık kullanıcı onayı
zorunludur. Kaynak: [Claude Code MCP kurulumu](https://code.claude.com/docs/en/mcp).

**Çalışma kokpiti.** Günüm, İşler, Servisler ve Ayarlar üst gezinmesi;
bütün eski ekranlar alt gezinmede kalır. Günüm'de üç manuel odak işi, son sekiz
Jira oturumu ve deploy önbelleği, isteğe bağlı review/build kontrolü vardır. Açılışta spekülatif Jira/PR/canlı sürüm ve
git sorguları yapılmaz; açıkça yapılandırılmış zamanlayıcılar korunur.
TED artık PR taslağı isteyince otomatik ajan başlatmaz; eski açıkça çağrılan
CLI ve geçmiş kayıtlar Ayarlar → Eski çalışma kayıtları altında korunur.

**CLI oturumları.** Claude ve Copilot sohbetleri kendi sağlayıcı geçmişlerinde kalır.
TED'in eski `work/<KEY>/work.json`, plan ve timeline dosyaları aynı yerde ve
aynı şemayla okunur; ilk yerel değişiklikten önce orijinal work.json
`work.pre-workspace.json` adıyla tek seferlik yedeklenir. Okuma sırasında
migration veya silme yapılmaz. Eski `agent-runs` değişmeden kalır.
`Devam et` yalnız bilinen yerel Claude UUID ve orijinal dizin ile
`claude --resume <uuid>` çağırır. TED masaüstünde aynı pencerenin altına sabitlenmiş sekmeli terminal
paneli açılır: seçilen Jira işi ve orijinal dizin gösterilir; başlatmayı panelde
kullanıcı onaylar. Panelin üst sınırını sürükleyerek veya ok tuşlarını kullanarak yüksekliğini değiştirin; büyüt/gizle düğmeleriyle çalışma alanını düzenleyin. ↗ ayrı pencere düğmesi mevcut terminal panelini aynı oturumlarla bağımsız bir pencereye taşır; ↙ ile veya o pencerenin X düğmesiyle TED'e geri sabitleyebilirsiniz. Sekmeler, canlı süreçler, bekleyen oturum seçimi ve ekrandaki terminal geçmişi korunur. Üstteki Claude Terminal düğmesi paneli tekrar açar. Aynı UUID başka bir
Claude uygulamasında açıksa önce orada normal çıkış yapın. Sekmeler aynı
Claude UUID ile tekrar açılır, panel kapatılınca
gizlenir ve çalışan oturumlar kalır. Aktif terminali kapatmak Claude sürecini
durdurur, sohbeti veya TED kayıtlarını silmez. **Kalıcı terminal hostu:** yeni terminaller, kullanıcıya özel küçük bir arka plan sürecinde
(`ted terminal-host`, aynı `ted` ikilisinin `<state>/terminal-host/` altındaki kopyası; ek EXE yok)
çalışır. Tasarımın hedefi pencereyi kapatıp açınca ya da TED'i güncelleyip yeniden başlatınca
aynı süreçlerin (aynı PID) ve çıktının korunmasıdır; gerçek iki sürümlü Windows geçişi henüz doğrulanmış değildir.
Windows ortamının mevcut job'ı bağımsız başlatmaya izin vermezse host normal biçimde aynı job içinde başlar;
`survives_app_exit=false` kaydı tutulur ve terminaller TED ile birlikte kapanabilir. Job politikası değiştirilmez.
Host açık Kapat işlemiyle sonlandırılır, hiç terminal ve
istemci kalmayınca 2 dakika sonra kendiliğinden çıkar. Bağlantı yerel Windows named pipe veya
Unix socket ve `host.json` içindeki rastgele jetonla kurulur. Host uyumsuz, yanıt vermiyor veya
kimliği okunamıyorsa otomatik olarak ikinci bir uygulama içi terminal başlatılmaz; işlem ertelenir.
Kapatma sonucu belirsizse oturum kaydı ve geçmiş korunur. İşletim sistemi yeniden başlayınca süreçler
kalmaz. Eski, uygulama içindeki terminaller olduğu gibi çalışır ve uygulamayla birlikte kapanır.
`TED_TERMINAL_HOST=0` yalnız host bulunmadığında açıkça yerel mod seçer;
`ted terminal-host status --state-dir <dir>` / `stop [--force]` durumu gösterir veya durdurur.
Otomatik güncelleme artık yalnız yeni sürümü duyurur; CLI'da önce `ted update --check`,
sonra `ted update` ile açıkça kurulur. Ayarlarda görülen yayın etiketi, kaynak parmak izi
ve SHA256SUMS dosyasının SHA-256 özeti kurulum isteğine birlikte bağlanır. Kurulum öncesi
manifest bir kez yeniden okunur; aynı etikette içerik değişmişse tekrar kontrol/onay gerekir.
TED, Radar ve Pist için tek değişmez manifestteki platforma uygun tek dosya doğrulanır;
seçilen dosya indirilemezse başka dosyaya geçilmez. Diskteki sürümle çalışan TED ayrı gösterilir;
diğer çalışan süreçlerin sürümü bilinmiyorsa böyle belirtilir. Bu içerik bağı bir insan
onayı kanıtı veya imza değildir; yerel erişim sınırları ve Windows/terminal koruma yayın
testleri ayrıca gereklidir.
Güncelleme yalnız `https://` kaynaktan, yayındaki `SHA256SUMS` ile doğrulanarak kurulur. **Bilinen sınır:** yayınlar imzalı değildir; doğrulama aynı yayın kaynağına güvenir (kaynak ele geçirilirse dosya ve özet birlikte değişebilir). İmza ayrı bir iş olarak bekliyor. İndirme boyut ve süre sınırlıdır, curl kullanıcı ayarlarını (`-q`) okumaz, yönlendirmeler yalnız https olabilir; yönlendirilen son sunucu ayrıca sabitlenmemiştir. Aynı hedef için tek güncelleme çalışır (`<ad>.update-lock` işletim sistemi kilidi).
Sürüm kontrolü, hazırlanan dosya, değiştirme, geri alma ve kendi hazırlık dosyasının temizlenmesi
bu kilit altındadır. Önceki güncellemelerin kime ait olduğu doğrulanamayan `.old` / `.new`
dosyaları otomatik silinmez; eski sürüm benzersiz bir yedek adında tutulur.

**İlk güvenli güncelleme geçişi:** Ayarlardan yayın kontrolü yapılabilir. Kurulum için açık terminal oturumlarını kapatın, TED'i tepsiden tamamen kapatın ve aynı yapılandırmayla `ted update --check`, ardından `ted update` çalıştırın. Aynı state_dir kullanan masaüstü kilidi kuruluma baştan sona tutulur; eski sayım dosyasındaki sıfır değerine güvenilmez. Açık veya durumunun doğrulanamadığı terminal hostu varsa uyumlu protokol bile kuruluma izin vermez. Yeni masaüstü açılışı eski çalışan masaüstünü otomatik kapatmaz. Bu, başka state_dir kullanan süreçlere veya dışarıdan değiştirilen state klasörüne yönelik genel bir sahiplik garantisi değildir.

**Terminal hostu bilinen sınırları:** host kimliği kayıtlı pid ve uç noktaya dayanır (işletim sistemi başlangıç zamanı parmak izi yok); gelecekteki açık masaüstünde güncelleme için terminal başlatma/kaydetme ile ortak canlı sahiplik yetkisi henüz yok; Windows host klasörü izinlerinin doğrulanması ve pipe yazma/flush süre sınırları ayrı işlerdir. Metaveri klasörü veya kilidi dışarıdan silinirse süreç kimliğinin bağımsız doğrulaması yoktur. İki sürümlü gerçek Windows GUI geçişi henüz uçtan uca denenmedi; bunlar çözülmeden terminal koruma garantisi veya yayına hazır sayılmaz.
Windows ConPTY ve Unix PTY,
xterm.js ile yerelde çalışır. Aynı pencereyi paylaşan ayrı güvenilir webview yalnız terminale özel IPC kullanır; yeni HTTP/MCP shell veya terminal girdi API'si yoktur. Windows çift tıklamada OS konsolu kısa süre gösterebilir; TED masaüstü komutu yapılandırma ve daemon başlangıcından önce kendi konsolunu gizler ve ayırır, mevcut CLI terminalini etkilemez.
Windows'ta Claude CLI native veya npm kurulumunu ve PATH'i kontrol edin.
Dizini olmayan eski kayıt için aynı UUID ile orijinal klasörü bağlayın.
Tarayıcı/CLI'de mevcut harici terminal davranışı korunur. TED masaüstünde Bitbucket, Jira ve diğer HTTP(S) dış bağlantıları sistemin varsayılan web tarayıcısında açılır; TED oturum anahtarı veya panel bağlantısı harici tarayıcıya aktarılmaz.
TED process/run ID'si ile Claude session UUID farklı alanlarda saklanır.
Claude MCP'de `ted_workspace_session_attach` (key, cwd, external_id)
ile mevcut session'ı kaydeder, `ted_workspace_work_context` ile Jira+yerel
bağlamı (isteğe bağlı PR'lar) alır, `ted_workspace_session_checkpoint` ile
özeti ve sonraki adımı bırakır. Aynı UUID'nin tekrar bağlanması yeni satır
açmaz. `CLAUDE_CODE_SESSION_ID` yeni Claude sürümlerinde kullanılır; /clear
veya ID'siz --continue sonrası güncel UUID açıkça verilmelidir. Tam sohbeti,
token veya şirket verisini başka yere kopyalamayın; kurumun Claude/MCP
politikası geçerlidir. Worklog zamanlayıcı kayıtları bu oturumlarla karıştırılmaz.

**Agent Manager (ilk salt okunur dilim).** Ayarlar → Agent Manager, araç
sağlayıcısından bağımsız kaydedilmiş Jira oturumları, PR inceleme görevleri,
eski çalıştırıcı kayıtları ve ayrı workflow bağlamını gösterir. Gerçek sağlayıcı
UUID'si yalnız geçerli kayıtlı kimlikten, rol yalnız mevcut analiz/development
veya review metadata'sından gelir; repo/branch/dizin kayıtlı bağlamdır, worktree
doğrulaması veya canlı süreç kanıtı değildir. Checkpoint, sonraki adım, paket,
Jira alt görev, analiz revizyon onayı ve yerel review sonucu (yayın onayı
değil) mevcut olduğunda gösterilir. Canlı durum yalnız TED'in kendi başlattığı native oturumlar için
doğrulanır (aşağıda); kaynak örneği yalnız doğrulanmış, çakışmasız PID için alınır; küresel UUID tekilliği ve
tanımlanmamış roller bilinmiyor. Workflow kaydı tek başına bir ajan değildir.

Aynı salt okunur sözleşme `ted agent inventory --config ted.toml --issue DEMO-1`
ve MCP `ted_agent_inventory({issue?,kind?,state?,limit?})` ile kullanılabilir.
`state`: live, recorded, unknown. **Canlı durum kanıtı:** masaüstü terminali
bir Claude/Copilot süreci başlatınca `<state_dir>/agent-live/<uuid>.json`
dosyasına sağlayıcı, kayıt, iş, worktree, PID ve işletim sisteminin verdiği süreç
oluşturma jetonunu yazar. Okuma sırasında işletim sistemi yeniden sorulur;
yalnız PID **ve** jeton ile sağlayıcı/kayıt/iş/worktree/UUID eşleşirse `live`.
Süreç çıkmış, TED kapatmış, PID başka sürece geçmiş veya kanıt yoksa
`recorded`; kanıt okunamıyor, eşleşmiyor, aynı süreç iki oturuma bağlıysa ya da kanıt
klasörü tam taranamıyorsa (1024 dosya sınırı) `unknown`. Çakışma ve ortak
worktree tespiti sayfa/filtreden bağımsızdır: gösterilen satırlara değil kanıt
klasörünün tamamına bakılır. Durum klasörünün kendisi link olamaz (üst dizinler işletim sistemi yoluyla bir kez çözülür ve güvenilir kabul edilir); bağlantılı/okunamayan kanıt klasörü `unknown`, yalnız gerçekten yoksa `recorded`. Süreç kimliği: Linux boot id + başlangıç tick'i,
macOS çekirdek proc_pidinfo mikro-saniye başlangıcı (harici komut yok), Windows
oluşturma zamanı + sıfır süreli bekleme; doğrulanamayan her şey `unknown`. Aynı worktree'de birden fazla canlı
oturum `live_shared_worktree` ile işaretlenir. Süreç başlatma/durdurma, bellek,
comutan satırı veya çıktı okuma yoktur.
`kind`: workspace_session, review_task, legacy_run, workflow_context;
limit varsayılan 100, en fazla 300. Filtre yalnız kaydın gerçek Jira bağını
kullanır; PR/workflow için Jira anahtarı tahmin edilmez. Her kaynak bağımsız
tarama, kayıt, bayt ve satır bütçesine sahiptir: en fazla 8192 ad taranır,
1024 kayıt seçilir, 8 MiB metadata okunur ve 750 gözlemlenen kayıt tutulur.
Zaman damgalı run id'leri yeni→eski seçilir; kapsama sınırları ve
`latest_records_complete=false` en yeni kayıtların tümünün garanti
edilemediğini açıkça belirtir. Yerel metadata dışına çıkılmaz; prompt,
transcript, raw command, dosya içeriği veya log okunmaz. Ajan tarafından
yazılan checkpoint/sonraki adım `untrusted_data` alanında, bilinen gizli bilgi
kalıpları maskelenerek yalnız veri olarak döner; talimat veya işlem onayı değildir. Bu ilk dilim hiçbir terminal seçimi/başlatma/devam etme eylemi sunmaz:
filtreli veya sınırlı envanter UUID'nin küresel tekilliğini doğrulayamaz.
Mevcut Jira/PR native terminal akışı ve açık kullanıcı onayı değişmez.
Eski çalışma geçmişi aynı ekrandan
erişilebilir. Bu sürüm yeni runtime, dış provider keşfi, canlı süreç izleme,
otomatik görev başlatma veya resource ölçümü getirmez.
[İşlem sözleşmesi](docs/contracts/agent-inventory.json).

**Claude + Copilot CLI yönetimi.** İşler → Jira işi → Claude ve Copilot oturumları: sağlayıcıyı seçip yeni oturum hazırla, ardından TED alt terminalinde açıkça başlat. Mevcut Copilot kaydı tam UUID ve özgün dizinle devam eder; yeni kayıt kendi UUID'sini alır. Windows'ta native PATH veya resmi npm @github/copilot paketi içindeki Node.js npm-loader.js doğrudan kullanılır; .cmd, shell interpolasyonu, otomatik güven/izin açma ve kurumsal MCP politikasını değiştirme yoktur. Copilot kendi hesabı ve izinlerine bağlıdır. MCP: ted_workspace_session_prepare(key,provider,cwd?), ted_workspace_session_retry(key,id,external_id,confirmed), ted_workspace_resume_info(key,id), ted_workspace_resume(key,id,confirmed), ted_workspace_session_checkpoint(key,provider?,external_id?,summary,next_action); Copilot checkpoint'te tam ID açıkça verilir. Eksik/legacy opaque ID kayıtları aktarım için korunur, tahmini oturum açılmaz.

**Analiz → Development.** İşler → herhangi bir Jira işi → Analiz ve development.
Ayrı Jira analiz işi/alt görev gerekmez. Tek mevcut geçerli oturum dizini varsa TED onu kullanır; yoksa yapılandırılmış state dizinindeki standart Jira iş klasörünü (work/<KEY>/request) oluşturur. Farklı bir dizin seçmek isteğe bağlıdır.
`Analizi başlat` ile seçili sağlayıcı için yeni UUID hazırlanır; TED terminalindeki ilk açık onaylı başlatma, analiz görüşmesini başlatan sabit yerel yönergeyi tek argüman olarak verir. Devam eden oturumda tekrar göndermez. Eski oturuma manuel yönergeyi göster/kopyala seçeneği korunur. Adım adım çalışma ekranında alanları insan doldurabilir; izinli MCP ile ajan da her anlamlı cevaptan sonra taslağı kaydedebilir. TED yerel revizyonu otomatik yeniler, kaydedilmemiş insan düzenlemesini ezmez. MCP varsa
`ted_workspace_analysis_get` ve `ted_workspace_analysis_save` ile yapılandırılmış
taslağı kaydeder; `Analizi yenile` ile gör ve gerekirse düzenle. MCP yoksa Claude'un
özetini elle kaydet. Amaç, gereksinimler ve kabul kriterleri zorunlu; varsayımlar,
açık sorular, karar/risk alanları ihtiyaca göre doldurulur. Bir açık soru kaldıysa
çöz veya gerekçesiyle açıkça kabul et. Kaydedilmiş tam revizyonu inceleyip onayla,
`Development’a geç` ile arayüzde aynı sağlayıcıda varsayılan özgün analiz oturumunda
devam etmektir; isteğe bağlı ayrı development UUID hazırlanabilir, farklı
sağlayıcıda ayrı oturum zorunludur. Analiz kaydı ve eski iş kayıtları korunur.
Onaylı özeti göster, kopyala ve seçilen özgün/ayrı terminale kendin yapıştır.
Aynı oturum seçimi yeni terminal açmaz ve sohbet geçmişi/tek yazıcı kanıtı değildir.
İlk açık başlatma `--session-id`, daha sonra `--resume` ile aynı UUID'yi kullanır;
ilk açılış hiç konuşma oluşturmadıysa kapalı terminalden tekrar hazırlama mümkündür.
Analiz düzenlenirse eski onay geçersiz olur: development yönergesi kapanır,
ayrı development kaydının yeniden başlatılması bloke edilir; özgün analiz kaydı
analiz için kullanılabilir. Çalışan süreç durdurulmaz; yeniden onay aynı seçilmiş
hedefi kullanır. Önceki onaylı özet yeni onaya kadar saklanır. İş planı,
mevcut oturumlar ve eski timeline girdileri korunur; yalnız yeni yerel analiz
olayları eklenir. Jira veri/akışları değiştirilmez. TED otomatik
doğrudan model API çağırmaz; yalnız onaylı ilk analiz CLI açılışında sabit yönerge ile başlar. Jira geçişi veya alt görev oluşturmaz.
Development prompt'u sabit başlangıç kuralları içerir: microservis başına bir development alt görevi (eksikler için salt okunur `ted work development-preflight` planı; bu sürüm development child oluşturmaz), servisin tam canlı sürüm kaydı ve açık origin seçimi. Gerçekten yeni iş için `ted_workspace_package_live_proof` (veya aynı typed `ted workspace` isteği) güncel onaylı revizyon/digest, TED/Pist ana klon eşleşmesi, iki uzak ref gözlemi ve yerel ref/commit kanıtı ister. Klondan tahmin edilen origin, eski ref veya ham SHA fallback değildir. Yerel ref eskise yetkili fetch için kullanıcıya sor, kanıtı tekrar al; ilan edilmeyen/gizli uzak branch'lerin yokluğu kanıtlanmaz. Kanıt tek başına worktree hazırlama/deploy yetkisi değildir. Ayrı açık kullanıcı onayı ve hemen önce güncel kanıt doğrulandıktan sonra yalnız sabit commit SHA'sı ve tam origin ile katı Pist komutu (`pist worktree <ÜST-KEY> <servis> --from <SHA> --origin-url <url> --branch <paketteki branch>`); paket branch'i exact digest/child/repo + açık onay korumalı `ted work package set` ve ayrı paket incelemesi gerektirir. Mevcut worktree/yerel değişiklikler korunur. Yalnız planlama paketleri development hedefi değildir; yalnız [services] altındaki tek servis `pist start <ÜST-KEY> <servis> --expect <servis>=<tam-paket-branch>` ile çalıştırılabilir (yalnız [libs] girdisi doğrudan çalıştırılmaz). TED komut örneği üretir, Pist süreci başlatmaz; eski digest, belirsizlik ve yetki eksikliğinde dur. Bu ayrı yerel araçlar arasındaki prompt/ajan sözleşmesidir, atomik onay kanıtı veya typed TED→Pist execution bridge değildir.
MCP işlemleri: `ted_workspace_analysis_get(key)`, `ted_workspace_analysis_start(key,cwd?,provider?)`,
`ted_workspace_analysis_save(key,expected_revision,draft)`,
`ted_workspace_analysis_approve(key,expected_revision,confirmed,accept_questions?,question_reason?,provider?,mode?,expected_same_session?)`,
`ted_workspace_analysis_retry(key,id,external_id,confirmed)`. Eski revizyon üzerinden
yazma reddedilir. Kaydedilmiş analizi yalnız Windows TED masaüstünde yerel, varsayılan Hayır olan onay penceresiyle onaylayabilirsin; HTTP/MCP/CLI approval istekleri her zaman reddedilir. Onay tek kullanımlı, amaç/revizyon/taslak SHA256/paket bağ digest'i/sağlayıcı/mod/özgün ve kanonik oturum hedefine bağlıdır. Proof sayfaya veya HTTP'ye dönmez. Yeni işlem: `ted work analysis get|start|save|retry` (yerel yapılandırılmış işlemler, native process başlatmaz); `approve` uyumluluk için vardır ama reddedilir. `ted workspace --config ... --request ...` sınırlı typed read ve `--yes` ile yalnız session prepare kabul eder; gerçek insan onayı değildir. `same_session` açık seçim, aynı sağlayıcı ve tam güncel fingerprint; `new_session` farklı sağlayıcıda zorunlu. Eski ayrı development kaydı değişmez. Paket bağları eksik veya değişmişse ayrı inceleme guard'ı korunur, analiz onayı bunu temizlemez. Aynı-oturum onayı `same_session_approval` alanında, eski `approval` alanı boş kalacak şekilde saklanır. Böylece eski TED sürümü aynı oturum onayını ayrı development onayı olarak algılamaz. Eski sürümle yazma yeni alanı düşürebilir; güncel sürüme dönünce yeniden inceleme gerekir, analiz taslağı ve özgün oturum kaydı korunur.

**Copilot → Claude aktarımı.** İşler → ilgili Jira işi → Claude ve Copilot oturumları.
Mevcut Copilot kaydı TED'den başlatıldıysa karttaki ID ve dizin korunur;
diğer oturumlarda Copilot'un kendi ID'sini ve özgün yerel dizinini bağlayın.
Eksik kimlikli eski kartı açıp `Bu Copilot kaydını tamamla` ile aynı kaydı
doldurabilirsiniz; bilinen ID/dizin ve eski notlar değiştirilmez.
`Claude’a aktar` → `Yerel özeti hazırla`: öneri yalnız yerel TED bağlamından
üretilir, hiçbir Copilot sohbet dosyası taranmaz. Copilot'tan isteyeceğiniz kısa
özetle yapılan işleri, kararları, testleri ve sıradaki adımı tamamlayın; gizli
bilgi ve bütün sohbet geçmişini eklemeyin. Metni kontrol edip onaylayarak yeni
Claude kaydı oluşturun. TED farklı, rasgele bir Claude UUID'si ayırır; Copilot
ID'si sadece kaynak bağlantısıdır. Aynı kayıt için çift aktarım oluşturulmaz.
`Aktarım metnini kopyala` → `Claude’da aç` → terminalde açıkça başlat → özeti
kendiniz yapıştırıp gönderin. TED otomatik prompt göndermez, metni komut satırı
argümanına koymaz. İlk terminal açılışı `claude --session-id <yeni-uuid>`, sonraki
açılışlar aynı dizinde `claude --resume <yeni-uuid>` çalıştırır. Açılış damgası
sadece sürecin başladığını gösterir; Claude'un konuşmayı kaydettiğini doğrulamaz.
İlk başlatma hata verdiyse, konuşma hiç oluşmadıysa ve terminal kapalıysa
`İlk açılışı yeniden hazırla` ile aynı ayrılmış UUID'yi tekrar kullanabilirsiniz.
Harici terminalde gerçek Claude oturumunu açtıysanız aynı UUID'yi bağlayarak
normal resume yapabilirsiniz. Copilot orijinal kaydı ve geçmişi silinmez.
MCP'de `ted_workspace_copilot_attach` (isteğe bağlı eski TED `record_id`), `ted_workspace_handoff_preview`,
`ted_workspace_handoff_create` ve `ted_workspace_handoff_retry` aynı yerel
işlemleri sunar; oluşturma/yeniden hazırlama kullanıcı onayı gerektirir.

**Copilot aktarım güncelliği:** Masaüstü `handoff_preview.expected_preview` özetini `handoff_create` isteğinde geri gönderir. Kaynak/analiz/paket/dizin değiştiyse kayıt oluşturulmaz. Eski CLI/MCP/HTTP çağrılarda alan isteğe bağlıdır; yokluğu aynı güncellik kanıtı değildir. Bu yalnız yerel metadata kontrolüdür, sahiplik veya otomatik çalıştırma yetkisi değildir.

[Claude CLI seçenekleri](https://code.claude.com/docs/en/cli-reference).
Kurumunuzun Claude/Copilot veri paylaşım politikasına uygun hareket edin.

**Sabah işi.** İşler ekranındaki **Sabah işi** bölümünü açınca Jira ve Bitbucket
salt okunur olarak sorgulanır, Jenkins için daemon önbelleği kullanılır. Her
satır son doğrulamayı, engeli, sonraki adımı ve kaynağı gösterir. Güncel olmayan
ya da okunamayan kaynak, boş sonuç olarak gösterilmez. `ted morning` aynı
özeti JSON ve Markdown dosyası olarak kaydetmeye devam eder.

**Kurulum teşhisi.** TED arayüzünde **Ayarlar → Kurulum teşhisi**, TED, Radar ve
Pist sürümlerini, yerel ayar dosyalarını ve Radar profili için eksik alanları
gösterir. Yerel kontrol uzak sistemlere bağlanmaz. **Jira ve Jenkins bağlantısını
dene** düğmesi açıkça istendiğinde Jira'yı ve (yapılandırıldıysa) ilk izlenen
Jenkins işini salt okunur olarak kontrol eder. Yanıt içeriği, adres ve token
değerleri ekranda gösterilmez.

**Otomatik güncelleme.** Yayından gelen `ted.exe` (`ted --version` çıktısında
`(v...)` görünür) daemon açıldıktan kısa süre sonra ve `[update] interval_hours`
(varsayılan 6) saatte bir en son GitHub yayınına bakar. Yeni sürüm varsa
`ted.exe`'yi ve yanındaki `radar.exe` / `pist.exe`'yi indirir, yayında
`SHA256SUMS` varsa özetleri doğrular, dosyaları değiştirir, bildirim gösterir ve
sürmekte olan worklog/git işlemi bitince aynı modda yeniden başlatır; masaüstü
penceresinin görünür/gizli durumu korunur, tarayıcı sekmesi aynı token'la devam eder. Elle: `ted update` (`--check` yalnız bakar,
`--force` yerel derlemeyi de değiştirir). Varsayılan kaynak bu sürümü yayınlayan
repodur; `[update]` ile kapatılabilir, repo/ayna/proxy değiştirilebilir. İndirme
Windows ile gelen `curl.exe` ile yapılır.

`ted daemon`, yalnız `127.0.0.1` üzerinde çalışan yerel bir arayüz açar: basit
Jira listesi (yalnız ana task'lar; son liste önbellekten anında açılır, durumlar
arkadan güncellenir; tıklayınca detay, ana task durumu ve işe bağlı PR'lar ile her
PR'ın dosya farkı, `radar >= 0.9` gerekir: `radar jira prs`) ve günlük worklog. Her iş günü `run_at` (varsayılan 16:50) saatinde ayarlı task
tiplerindeki sub-task'lar Jira'dan çekilir, o günün Bitbucket commit'leriyle
eşleştirilir, toplantı kaydı eklenir ve gün (varsayılan 8 saat) tam doldurulur.
Otomatik gönderim ve bildirim arayüzden açılıp kapanabilir; her kayıt
`[ted:TARİH:KEY]` anahtarıyla tekrar girilmeden gönderilir. Ayrıntı:
[docs/KULLANIM.md](docs/KULLANIM.md#12-worklog-daemonu-ve-jira-listesi).
JavaScript eklenti host'u, otomatik ajan bağlam aktarımı, review ve worklog
dışındaki yazma işlemleri **henüz uygulanmadı**. Doğrulama, radar komutlarının
varlığını veya güvenliğini kontrol etmez; yalnızca yapı ve bağımlılıkları
kontrol eder.

```sh
cargo test
cargo run -- config validate ted.example.toml
cargo run -- workflow validate workflows/pr-review.example.toml
cargo run -- workflow run workflows/context.example.toml --config ted.toml --inputs examples/workflow-inputs.json --trigger context --cwd /path/to/radar-settings
cargo run -- mock-radar --fixture tests/fixtures/radar-diff.json -- bb diff
cargo run -- pr evaluate --policy examples/pr-policy.toml --snapshot examples/pr-snapshot.json
cargo run -- diff --repo /path/to/repo --base FULL_BASE_COMMIT --head FULL_HEAD_COMMIT
cargo run -- worktree-diff --repo /path/to/repo
cargo run -- release inventory --input examples/release-inventory.toml
cargo run -- story prepare DEMO-1 --checks examples/story-checks.toml --config ted.toml --cwd /path/to/radar-settings
cargo run -- deployment compare --input examples/deployment-compare.toml --config ted.toml --cwd /path/to/radar-settings
# Configured radar executable and radar settings are required:
cargo run -- radar --config ted.toml --cwd /path/to/radar-settings jira-issue DEMO-1
cargo run -- radar --config ted.toml --cwd /path/to/radar-settings confluence-page 42
cargo run -- radar --config ted.toml --cwd /path/to/radar-settings bb-diff DEMO sample 42
cargo run -- radar --config ted.toml --cwd /path/to/radar-settings bb-pr DEMO sample 42
cargo run -- radar --config ted.toml --cwd /path/to/radar-settings bb-activities DEMO sample 42
# Worklog daemon + Jira list (requires radar >= 0.7.0):
cargo run -- daemon --config ted.toml --cwd /path/to/radar-settings
# Self-update of ted + radar/pist next to it (release builds):
cargo run -- update --check
cargo run -- issues --config ted.toml --cwd /path/to/radar-settings
cargo run -- worklog --config ted.toml --cwd /path/to/radar-settings prepare --date 2026-12-15
cargo run -- worklog --config ted.toml inventory --date 2026-12-15
cargo run -- worklog --config ted.toml --cwd /path/to/radar-settings preview --date 2026-12-15
cargo run -- worklog --config ted.toml --cwd /path/to/radar-settings send --date 2026-12-15 --expected <preview.expected> --yes
# Automatic PR approval by [[pr_gate.rules]] (needs radar with `bb approve`):
cargo run -- pr gate --config ted.toml --cwd /path/to/radar-settings --dry-run
# Live versions (service -> tag/branch), shared with pist via radar `live` (needs radar with `radar live`):
cargo run -- live --config ted.toml --cwd /path/to/radar-settings
cargo run -- live --config ted.toml --cwd /path/to/radar-settings set order origin/release/DEMO-1
# Config comparison between environments ([compare]) and Graylog trace ([trace]):
cargo run -- compare --config ted.toml overview
cargo run -- compare --config ted.toml diff --service order --comparison dev-prod
cargo run -- trace --config ted.toml --cwd /path/to/radar-settings --field correlationId abc-123
# Manual live-versions freshness check and file-based Jira triage for an outside agent:
cargo run -- releases check
cargo run -- triage prepare     # then the agent writes result.json; `ted triage submit`
# Interactive terminal only; consent is required on each start:
cargo run -- agent start --provider copilot --cwd /path/to/workspace --approve-data
# Graylog analyzer ([analyzer]): scan days of logs, group errors by exception class.
cargo run -- analyze --config ted.toml --cwd /path/to/radar-settings --days 3 --top 20
# File-based PR review for an outside agent (TED calls no model):
cargo run -- review --config ted.toml prepare PROJ repo-name 42
cargo run -- review --config ted.toml submit latest
cargo run -- agent tasks --config ted.toml
```

İsteğe bağlı gerçek radar sözleşme testi, yalnızca yerel sahte HTTP sunucusu ve
geçici sentetik ayarlar kullanır. Önce radar'ı güncel kaynak kodundan derleyin:

```sh
TED_TEST_RADAR_BIN=/absolute/path/to/radar cargo test --test radar_bridge -- --ignored
```

`config validate`, radar executable'ının veya workflow dizininin varlığını
kontrol etmez. `mock-radar`, argümanlara bakarak bir işlem gerçekleştirmez;
verilen JSON dosyasını döndürür ve hiçbir süreç başlatmaz.

Yapılandırılmış workflow işlemleri UI, CLI ve MCP'de ortaktır.
[Workflow yaşam döngüsü ve geçiş](docs/WORKFLOW-LIFECYCLE.md).
Standalone `workflow run`, sadece CLI trigger ve kalıcı agent/approval adımı
olmayan akışlarda yerel `git-diff` ve radar adımlarını sırayla çalıştırır.
`jira view`, `confluence read`, `bb diff`, `bb view-pr` ve `bb pr-comments`
yanıtı doğrulanan tipli adımlardır. Diğer radar komutları (ör.
`["jira", "search", "--jql", "${inputs.jql}", "--all"]`) yalnız
`radar capabilities` (bu komutu içeren radar, şema sürümü 1) onları `read` olarak
listeliyorsa ve kullanılan her `--seçenek` o komutta varsa çalışır; yazan
komutlar, bilinmeyen seçenekler, `--profile` gibi genel bayraklar ve `-` ile
başlayan referans değerleri reddedilir. Komut sözcükleri sabit olmalıdır.
Desteklenmeyen adımlar ilk komut çalışmadan önce reddedilir (yalnız
`radar capabilities` okunur). Girdiler JSON nesnesidir.
Argümanın tamamı `${inputs.issue}` veya `${steps.task./fields/parent/key}`
şeklinde bir referans olabilir. Adım referansları `needs` içinde doğrudan
bağımlılık gerektirir; değer string, sayı veya boolean olmalıdır. Eksik değer
veya adım hatası çalışmayı durdurur. Sonuç JSON'u tüm adım çıktılarını içerir;
hassas veri içerebileceğinden stdout'u uygun şekilde koruyun. İşlem otomatik
yeniden denenmez veya kalıcı olarak kaydedilmez. `pr-review.example.toml`
içindeki `review-draft` adımı PR için bir review görevi (`input.json` + `TASK.md`)
hazırlar; CLI trigger için standalone `ted workflow run --config`, manual trigger
için yapılandırılmış `ted workflow start` kullanılır. Taslakları dış ajan
yazar, TED'de onaylanmadan hiçbir şey gönderilmez.
Çalışan örnek, issue'nun parent alanını kullanır ve Confluence sayfa ID'sini
ayrı girdi olarak ister; link keşfi veya kullanıcıya soru sorma henüz yoktur.
Parent adımı, `jira view` yanıtında `fields.parent` döndüren bir radar
derlemesi gerektirir. Bu radar değişikliği henüz yayımlanmış bir sürümde
bulunmuyor; mevcut radar sürümlerinde örnek eksik parent hatasıyla durabilir.
PR ve aktivite adımları ayrıca bu komutları destekleyen güncel radar derlemesi
gerektirir. Aktiviteler filtrelenmez: çözülmüş yorumlar ve diğer olaylar da
dönebilir; sonuç bir review veya otomatik onay değildir.
Radar sayfalama sınırı ve eksik sayfa yanıtları nedeniyle PR değişikliklerinin
ve aktivitelerin eksiksizliği bu aşamada doğrulanmaz.

TED doğrudan bir model API'si çağırmaz. Yapay zekâ gerektiren işler dosya tabanlıdır:
`ted review --config ted.toml prepare <proje> <repo> <pr>` bir çalışma klasörüne
`input.json` (PR ve satır numaralı diff) ile `TASK.md` yazar. TED masaüstünde
PR ekranında **Taslak iste → Claude’da incele → Yeni Claude oturumunu başlat**
ile bu kesin review görevi için ayrı bir UUID'ye sahip yerel Claude Code
oturumu alttaki veya ayrılmış terminalde açılır. Aynı görevi tekrar açmak
aynı UUID ile devam eder; eski Jira/Copilot oturumlarına dokunulmaz.
Terminaldeki **PR inceleme talimatı** açılır; kopyalayıp Claude’a yapıştırın.
TED talimatı veya PR içeriğini otomatik olarak modele göndermez.
Ajan yalnızca yerel `result.json` yazıp
`ted review --config ted.toml submit <run>` çalıştırır (terminal talimatı
gerçek yürütülebilir dosya ve config yolunu gösterir). TED sonucu diff'e
karşı doğrular; taslaklar ancak insanın seçimi ve ayrı onayıyla Bitbucket'a
yayınlanır. Yeni oturumun kaydı `review-tasks/<run>/claude-session.json`
içinde UUID ve görev kimliği olarak korunur; sohbet Claude'da kalır.
Bekleyen görevler: `ted agent tasks`. MCP `ted_review_session_info(id)` ve
`ted_review_session_prepare(id, confirmed)` yalnız yerel bağlama bilgisini
okur/hazırlar; Claude başlatmaz ve yayınlama yapmaz.

`radar` komutu radar'ı shell kullanmadan `--json --fresh` ile başlatır;
`--cwd` radar'ın kendi `settings.json` aramasını belirler. TED konfigürasyonu
ve radar ayarları farklı dosyalardır. `radar.executable` için PATH'teki ad veya
mutlak yol kullanın; göreli yollar radar'ın çalışma dizinine göre çözülür.
`timeout_seconds`, `max_output_bytes` ve `no_daemon` TED yapılandırmasındadır.
Geçersiz kimlikler, hatalı JSON, uyumsuz sonuç, aşırı çıktı ve süreç hataları
açıkça hata olarak döner. Ham diff içeriğinin eksiksizliği bu komut tarafından
garanti edilmez; review veya otomatik onay için ek kontroller gereklidir.

`pr evaluate` yalnız verilen JSON anlık görüntüsünü değerlendirir; PR çekmez,
ajan çalıştırmaz, onay veya yorum göndermez. Kurallar sıralıdır; eşikler
aşılırsa sonraki kurala geçilir. Eşikli otomatik onay için eksik veya binary
diff `blocked` sonucudur. Sonuçta kaynak/hedef commit kimlikleri bulunur;
anlık görüntü güncelliği ve reviewer kimliği bu komut tarafından doğrulanmaz.
Örnek kurallar gerçek bir kuruluşun politikası değildir.

Mimari analiz, uyumluluk açıkları ve geçiş planı:
[docs/ANALIZ.md](docs/ANALIZ.md).

Kurulum, Windows/macOS/Linux komutları, workflow yazımı ve sorun giderme:
[Kullanım kılavuzu](docs/KULLANIM.md).

## Hata günlüğü

Başarısız komutlar ve panikler radar, ted ve pist için ortak bir klasöre yazılır: `~/.ted-tools/logs/<araç>-YYYY-MM-DD.jsonl` (`TED_TOOLS_LOG_DIR` ile değişir). Her satır bir JSON nesnesidir: `time`, `tool`, `version`, `kind`, `command`, `error` (hata zinciri). Token, parola, Authorization/Cookie değerleri ve URL içindeki kullanıcı:parola yazılmadan önce `***` ile maskelenir. 7 günden eski dosyalar silinir. Paylaşmak için `ted support bundle` hepsini tek zip yapar (ted Ayarlar ekranındaki "Destek paketi oluştur" düğmesi de aynısını yapar).

### Explorer: aynı işlemler CLI ve MCP'de

UI, CLI ve MCP aynı Jira anahtarı / alt görev doğrulamasını ve yerel worktree
seçimini kullanır. Kesin Jira issue detayındaki alt görevler (ve mevcut kayıtlı
iş paketi eşlemeleri) kapsamı belirler. Jira erişilemezse yalnız yerel anahtar /
paket kanıtı kabul edilir. Explorer okuma çağrıları kısa süreli süreç içi cache
kullanabilir; onaylı dosya kaydı alt görev kanıtını yeniden kontrol eder.
Her dosya kaydı beklenen içerik revizyonu ve süreçler arası kilitle korunur.

Örnekler:

    ted project --config ted.toml --key EXAMPLE-12 list
    ted project --config ted.toml --key EXAMPLE-12 read --tree <tree-id> --path src/App.java
    ted project --config ted.toml --key EXAMPLE-12 baselines --tree <tree-id>
    ted project --config ted.toml --key EXAMPLE-12 history --tree <tree-id> --baseline <live-key>
    ted project --config ted.toml --key EXAMPLE-12 save --tree <tree-id> --path src/App.java --expected-revision <revision> --content-file approved.txt --approve

Save yalnız kullanıcının incelediği tam dosya, metin ve revizyon için; hiçbir
komut ref/başka repo değiştirmez, commit veya push yapmaz. Genel shell veya
arbitrary Git passthrough yoktur. Yerel editor penceresi açmak UI sunum
istisnasıdır. MCP karşılıkları ted_project_* araçlarıdır.
İlk operasyon kontratı docs/contracts/project-operations.json dosyasında,
gerçek CLI --help/MCP tools/list kontrolü project_contract testinde,
HTTP/CLI/MCP seçimi ve dosya güvenliği project_http testinde yer alır.
Yeni project operasyonları için manifest, typed adapter ve negatif regresyon
testi birlikte güncellenir.

### Paket branch bağını güncelleme (yerel, açık onay)

`ted work show KEY` ve `ted_workspace_work_get` güncel `package_binding_digest` ile
paketin kayıtlı `id`, `repo`, `subtask` ve `branch` değerlerini gösterir. Önce bunları
ve yeni tam branch adını kullanıcı incelemelidir. Tek servise ait kayıtlı, benzersiz alt
görev gerekir; aynı serviste/alt görevde birden çok paket varsa işlem durur. Boş branch
ilk kez bağlanabilir, ancak alt görev kayıtlı değilse önce mevcut paket/alt görev akışı
ile bu kimliği netleştirin. Branch adı kayıtlı alt görev anahtarını tam token olarak içermelidir (örn. DEMO-11, DEMO-112 değil); bu yalnız yerel ad politikasıdır, Jira/Git kimlik kanıtı değildir. Bu işlem Jira'dan canlı alt görev onayı almaz.

```sh
ted work package set DEMO-1 p1 --branch feature/DEMO-11 --expected-binding <digest> --expected-subtask DEMO-11 --expected-repo svc --confirm-binding
ted work show DEMO-1
ted work package review DEMO-1 --expected-binding <new-digest> --confirm-binding
```

Aynı alanlar MCP `ted_workspace_package_set` ve auth HTTP
`POST /api/work/KEY/packages/ID` veya `POST /api/workspace` (`action: package_set`)
üzerinden geçerlidir. `expected_binding`, `expected_subtask`, `expected_repo`,
`confirm_binding: true` alanlarını ayrı branch işleminde gönderin. Durum/not/PR URL
güncellemeleri eski şekilde kullanılabilir; bağ revizyonunu değiştirmez. Paket ekleme, plan gönderiminde yeni paket ve Jira alt görev makbuzu da bağ revizyonunu artırır; mevcut analiz onayından sonra bu değişiklikler yeniden inceleme gerektirir. Önceki onaysız planlama akışı korunur. Her development paketi için servis, benzersiz kayıtlı alt görev ve eşleşen branch tamamlanmadan development açılamaz. Repo, branch ve alt görev alanlarının üçü de tam boş olan paket yalnız planlama kaydıdır; ayrı development hedefi değildir, Jira alt görevi oluşturulamaz, branch bağlanamaz, hedef oturum açılamaz. Karışık/eksik kimlikler planlama sayılmaz. `planning_only_packages` listesi CLI/MCP/HTTP okuma çıktılarında bu kimlikleri belirtir. Plan maddeleri exact incelemede görünür fakat tam development paketlerinin yeniden onaylanmasını engellemez. Değişen bağ
önceki analiz onayını saklar fakat yeni development yönergesi/açılışı engellenir.
Güncel onaylı analiz ve tüm paket bağları tekrar incelendikten sonra
`ted_workspace_package_review` veya auth HTTP workspace `package_review` işlemi
aynı digest ve `confirm_binding:true` ile engeli kaldırır. UI'daki İş planı ve paketler
bölümünde aynı işlemler vardır. Digest eş zamanlı/stale düzenlemeyi önler; onay bayrağı
tek başına insan kimliğinin veya Jira child bağının kriptografik kanıtı değildir.

**Eksik eski kayıtların durumu:** development işi için kayıtlı repo var ve henüz alt görev
oluşturulmamışsa aşağıdaki salt okunur preflight ile doğrulayın. Legacy `subtasks --approve`
yeni development child oluşturmak için kullanılmaz. Bu sürüm local child bağını değiştirmez. Daha
önce Jira'da oluşturulmuş ama TED'de kayıtlı olmayan alt görevi tahmin etmeyin veya
yeniden oluşturmayın. Development kimliği kısmen dolu ancak repo eksik, mevcut child bağlantısı kayıtlı değil ya da
aynı serviste birden çok paket varsa bu sürümün güvenli bir eşleme/düzeltme işlemi yoktur.
Geliştirme bloke kalır; kullanıcının doğrulanmış paket/child eşlemesini ayrı bir destekli
işlemle kaydetme geliştirmesi gerekir. `work.json` dosyasını elle değiştirmeyin.

### Sınırlı Trace / Analyzer özet erişimi (CLI, MCP ve HTTP)

Varsayılan kapalı. Yalnız yerel yönetici kendi `ted.toml` dosyasında bir
ortama `mcp_summary = true` ekleyip açık `graylog_environment` ve stream
listesi tanımlarsa yeni salt okunur özet işlemleri etkinleşir. Radar'ın
varsayılan ortamına veya tüm stream'lere düşülmez. Boş stream seçimi sadece
bu ortamın izin verilen stream'lerinin tamamı anlamına gelir.

```sh
ted log-inspect --config ted.toml trace-config
ted log-inspect --config ted.toml --cwd . trace-search --env test --field correlationId --stream stream-id --range 900 TEST_ID
ted log-inspect --config ted.toml analyzer-config
ted log-inspect --config ted.toml --cwd . analyzer-run --env test --query errors --stream stream-id --days 1
```

MCP: `ted_trace_config`, `ted_trace_search`, `ted_analyzer_config`,
`ted_analyzer_run`. Aynı dört işlem yerel kimlik doğrulamalı HTTP
`POST /api/log-inspect/{trace-config|trace-search|analyzer-config|analyzer-run}`
uçlarından çağrılır (MCP ile aynı JSON argümanları, mevcut Host, Origin ve
`X-Ted-Token` koşulları). Metadata için boş `{}` kullanılır.

Özetlerde yalnız izinli ortam/stream ve alan/sorgu kimlikleri, sayılar,
kırpılma/kısmi sonuç bayrakları bulunur. Mesaj, ham Graylog sorgusu, hata
metni, frame, grup anahtarı, URL veya saklanan ham rapor/not aktarılmaz.
Mevcut yerel `ted trace`, `ted analyze` ve masaüstü ayrıntılı ekranları
değişmez; özet işlemleri aynı çekirdeği daha düşük bütçe ve iptal
sınırlarıyla çağırır. Sonuçlar eksik olabileceğinden `partial` dikkate
alınmalıdır. En çok 16 stream, 32 Analyzer isteği, 1.000 Analyzer mesajı,
1 MiB Radar yanıtı ve 30 saniye uzak işlem süresi; arama/analiz bir
masaüstü job veya rapor oluşturmaz. Query store 512 KiB sınırlı,
düzenli ve tek bağlantılı dosya olmalı; hatalı/kırık kayıtlar reddedilir.
Geçmiş Analyzer raporları yalnız ortam adına dayanarak ajan okumasına açılmaz.
Yeni ayrıntılı tarama kaydında kesin kaynak, stream, sorgu ve pencere
kanıtı doğrulanırsa yalnız yerel toplu rapor metadatası listelenebilir/okunabilir:
`ted log-inspect analyzer-report-inventory --env NAME`,
`ted log-inspect analyzer-report-summary --env NAME --id ID` veya eşleşen
MCP/HTTP işlemleri. Açık `mcp_summary=true` ortam ayarı, güncel kaynak/sorgu
eşleşmesi ve kayıt bütünlüğü zorunludur. Eski/kapsamı değişmiş kayıtlar yok
sayılır; ham rapor/grup/not, endpoint/credential veya yeni Graylog sorgusu yoktur.
[Saklanan rapor kanıtının sınırları](docs/SAVED-REPORT-EVIDENCE.md). Düzenleme,
silme, çalışma dizini/session ve diğer P0 mutasyonları kapsam dışındadır.

Yerel Worklog makbuz tanısı: `ted worklog inventory --date YYYY-MM-DD`, MCP `ted_worklog_inventory` ve auth HTTP `GET /api/worklog/{date}/inventory`. Uzak doğrulama/gönderim/onay yok; [sınırlar](docs/WORKLOG-INVENTORY.md).

### Development alt görevleri için salt okunur preflight

Yalnız kullanıcı tarafından doğrulanmış kurumsal eşlemelerle yapılandırın. Aşağıdaki
değerler **sentetik örneklerdir**, varsayılanı kapalıdır:

```toml
[releases.repos]
alpha-app = "BT/alpha"

[jira.development]
enabled = true
site = "https://jira.example.invalid/rest/api/2"
project = "DEMO"
issue_type = "Development Task"
issue_type_id = "101"
parent_types = ["Story", "Bug"]
# Optional exact site-specific IDs for every listed parent type (synthetic):
parent_type_ids = { Story = "1", Bug = "2" }
service_field = "customfield_12345"
content_type_field = "customfield_12346"

[jira.development.services.alpha-app]
repo = "BT/alpha"
service_value = { id = "10" }
content_type_id = "20"
# Diğer zorunlu alanlar yalnız doğrulanmış tür/option değerleriyle:
additional_fields = { customfield_12347 = false }
```

Önce TED'deki onaylı analiz ve tam Pist servis/kütüphane anahtarını taşıyan yerel paketi inceleyin. Work paketindeki `repo` alanı **Pist anahtarıdır** (örneğin `alpha-app`); `[jira.development.services.alpha-app].repo` ile `[releases.repos].alpha-app` ise açıkça eşleşen uzak `BT/alpha` kimliğidir. Slug, büyük/küçük harf veya depo adından tahmin yapılmaz. Plan ayrı `service` (Pist anahtarı) ve `repo` (uzak depo) verir.
`ted work show KEY` veya `ted_workspace_work_get` güncel analiz revizyonunu,
`draft_digest` ve `package_binding_digest` değerlerini sağlar. Açıkça seçilen
servisler için:

```sh
ted work --config ted.toml development-preflight DEMO-1 --service alpha-app \
  --expected-revision 2 --expected-draft-digest <digest> --expected-binding <digest>
```

MCP `ted_workspace_development_preflight`, auth HTTP `POST /api/workspace`
(`action: "development_preflight"`) aynı `key, services, expected_revision,
expected_draft_digest, expected_binding, require_complete_scope?` girişini ve aynı salt okunur planı
kullanır. Jira site/actor, parent/child ID ilişkisi, özgün servis/Content Type
ve eksik child için güncel create metadata doğrulanır. Radar'ın varlık kontrolüne
ek olarak seçilen option ID'nin izinli/etkin olduğuna dair sınırlı tür kanıtı
gerekir; desteklenmeyen veya eksik şema/option bilgisi engeldir. Tam Jira create
geçerliliği, atomik envanter veya dağıtık benzersizlik ispatı değildir.
`reuse_existing_child` var olan kesin child bilgisini, `missing_child_preview_only`
ise gönderilmeyen create body ve metadata kararını döndürür. Her zaman
`apply_supported:false` ve `write_authorized:false`; lokal bağlama, Git, deploy,
Jira POST ve otomatik apply yok. Çakışmada veya belirsiz eşlemede durur.

Bir preflight en fazla 16 açık servis/kütüphane seçimini kabul eder. `scope_coverage`
yalnız yerel kayıtta bulunan servis paketlerinin kapsamını gösterir; analiz
metninden başka etkilenen servis çıkarmaz. Seçilmemiş servisleri ve servis kimliği
olmayan planning-only paket sayısını ayrı belirtir. Tüm kayıtlı kapsamı istediğinde
`--require-complete-scope` (JSON/MCP: `require_complete_scope: true`) ekle;
eksik seçim veya unresolved planning-only paket varsa Radar çağrılmadan durur.
Jira envanterinde yerel planda karşılığı olmayan Development Task servisleri
`unrepresented_jira_development_services` ile raporlanır; strict kapsam bu
eşlemeleri açıklığa kavuşturmadan create metadata aşamasına geçmez.
Varsayılan false ile tek servis planı geriye uyumludur, ama kapsamı eksikse
`complete_recorded_scope:false` olarak işaretlenir. Bu bir Jira oluşturma izni değildir.

`parent_type_ids` isteğe bağlıdır; verilirse `parent_types` listesinin tamamına
benzersiz gerçek Jira ID eşlemesi şarttır. Aynı isim fakat farklı ID reddedilir.
Eski isim-temelli konfigurasyonda `parent_type_id_verified:false` açıkça görülür;
doğrulanmış ID eşlemesi varsayılmaz.
Geçerli bir plan digest'i yazma izni/insan onayı değildir. Legacy CLI ile
Development Task oluşturma, yapılandırılmış proje için de toplu generic subtask
oluşturma kapalıdır; güvenli insan onayı ve makbuzla reconcile/apply ayrı iş.


### Yerel kurulum teşhisi (CLI / MCP / HTTP)
`ted doctor [--config ted.toml] [--cwd .]`, MCP `ted_doctor_local` (argüman yok)
ve auth HTTP `GET /api/doctor/summary` Settings'teki yerel kontrolün aynı
sabit teşhislerinden (Radar/Pist `--version`, Radar
`--json --no-daemon doctor`) yararlanır. Uzak Jira/Jenkins bağlantı probe'u,
kurulum, config oluşturma/yazma, yetki veya deployment kanıtı yoktur. Yerel
doctor mevcut config dosyasını yalnızca 1 MiB sınırında doğrular; geçersiz,
kayıp, linkli veya fazla büyük dosyada Radar çalıştırılmaz. Açık daemon/MCP
başlangıçtan sonra değişen Radar executable veya workflow dizinini kendiliğinden
benimsemez: `changed` ve `not_checked` döner, hiçbir child probe başlatmaz.
Çıktı sabit araç/config durumları, sayısal sürümler (varsa doğrulanmış tarih biçimli release etiketi) ve hizmet/durum adetleriyle
sınırlı; URL, raw stderr/config, profil/instance etiketleri, özel release tag'leri
ve credential detayları yoktur. Desktop'a özel mevcut instance etiketleri
`/api/doctor` ekranında kalır; agent özetinde açıkça redacted. Başarısız,
oversize veya çelişkili Radar doctor cevabı `unavailable`, çalıştırılmayan
teşhis `not_checked` olarak görünür. Başarılı JSON dönmesi servisin gerçekten
erişilebilir olduğunu kanıtlamaz; bağlantı testi ayrı kullanıcı eylemidir.
