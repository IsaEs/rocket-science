# Radar Manual — çevrimdışı kullanım kılavuzu

Radar, kurumsal Jira/Tempo, Bitbucket, Confluence, Graylog, Jenkins,
OpenShift, SonarQube ve Fortify verilerini CLI ve MCP ile sunar.
Örneklerdeki PROJ, app ve test ortam adları hayalidir.

Bölümler: radar manual kurulum | ayarlar | komutlar | guvenlik.
Her komutun gerçek seçenekleri: radar <komut> [alt-komut] --help.
Tam örnek settings.json: radar manual ayarlar.
Makine-okunur kılavuz: radar --json manual. Bu komutlar ağ, ayar,
token veya daemon gerektirmez.

## kurulum

- TED ile aynı release'ten Radar binary'sini kullanın. Windows'ta radar.exe;
  kurduğunuz klasörü PATH'e ekleyin veya PowerShell'de .\radar.exe kullanın.
  macOS/Linux chmod +x gerekebilir. radar --version ile sürümü kontrol edin.
- radar init: çalışılan dizine örnek settings.json oluşturur.
  radar init --global: ~/.radar/settings.json (%USERPROFILE%\.radar).
  --force var olan ayarı değiştirir; yedek almadan kullanmayın.
- Alternatif: radar setup [--global] ile etkileşimli profil/ortam ayarları.
  Sihirbaz tokenı terminalde gizleyerek OS keyring'de saklar; ENV
  kullanmak isterseniz settings.json token referansını elle düzenleyin.
- radar doctor veya radar --profile default --json doctor ile config ve
  token durumlarını (değerleri yazmadan) inceleyin. Graylog/OpenShift için
  her named instance ayrı görünür. doctor canlı ağ bağlantısı testi değildir.
- Düşük kapsamlı bir okuma ile doğru konumu doğrulayın, örneğin
  radar jira search --limit 1. --profile açıkça belirlenmezse active_profile
  kullanılır; yanlış profile bağlanmamak için önce ayarı kontrol edin.
- radar daemon start/status/stop yerel IPC yönetimidir; --no-daemon
  tek komutu doğrudan başlatır. radar mcp STDIO sunucusunu başlatır.
- radar update --check release kontrolü yapar; radar update binary'yi
  değiştirebilir. Güvenilir yayın kaynağını kullanın.

## ayarlar

settings.json: önce komutun cwd dizinindeki settings.json, yoksa
%USERPROFILE%\.radar\settings.json (HOME fallback) kullanılır.
TED'de --cwd bu dizini belirtir. Tam şablon aşağıdaki komutla gelir:
radar manual ayarlar. Yalnız kullandığınız servisleri tanımlayabilirsiniz.

- active_profile: default seçilecek profil. profiles sözlüğündeki
  profil adları --profile ile seçilebilir.
- network.accept_invalid_certs=false: TLS doğrulaması açık kalsın;
  timeout_seconds (örnekte 30), bypass_proxy (örnekte true).
- cache.enabled=true; encrypt_at_rest=false varsayılan. Cache veri
  içerebilir; depolama güvenliğini göz önünde bulundurun. --fresh cache
  okumalarını atlar ama başarılı yanıtları cache'e yazar; sürekli
  kullanmayın. radar cache status, radar cache clear tüm yerel profillere
  etki eder.
- Servisler: jira, confluence, bitbucket, sonarqube, fortify ve jenkins
  bağlantılarında url, token. Jenkins username da gerektirir (Basic auth).
  Tempo Jira ayarını kullanır. Kendi servisinize ait doğru API URL'sini
  kullanın (Fortify SSC URL, Graylog API URL, OpenShift api_url).
- Token alanı: "ENV:RADAR_JIRA_TOKEN" gibi ortam referansı veya
  "KEYRING:hesap" gibi OS keyring referansı. Plaintext token kabul
  edilse de Git'e/config'e gerçek token yazmak yerine güvenli referans
  kullanın. Radar'ı başlatan proses ENV değerini görmeli; IDE/masaüstü
  uygulaması terminalin .bashrc dosyasını okumayabilir.
- graylog_environments: ortama göre URL/token kaydı, seçimi
  graylog_default_environment ile yapın; --graylog-environment test
  yalnız komut için ezer. openshift_clusters benzer biçimde api_url,
  token, default_namespace tutar. openshift_default_cluster ile varsayılanı,
  --cluster test ile komut başına ortamı seçin. Namespace -n ile ezilebilir.
  Tek legacy graylog/openshift kaydı da desteklenir; çoklu kayıtta
  belirsiz seçim hata verir. OpenShift statik token süresi dolduğunda
  yeni token sağlayın; token alanı parola değildir. Otomatik yenileme için
  HTTPS OAuth password modu ayrı alanlarla kullanılabilir.
- bitbucket_default_reviewers: PR oluşturma varsayılan reviewer listesi.
  release_gate.min_pr_approvals (2), jira_statuses, require_sonar_pass,
  max_fortify_critical (0) ve max_fortify_high (null = kontrol yok).
  release-check için kurumsal kurallarınızı tanımlayın.

Örnek OpenShift ortam kaydı (profil içindeki openshift_clusters altında):
    "test": {
      "api_url": "https://api.example.invalid:6443",
      "token": "ENV:RADAR_OCP_TEST_TOKEN",
      "default_namespace": "app-test"
    }

Otomatik token yenileme örneği (aynı cluster kaydında token alanını kaldırın):
    "test": {
      "api_url": "https://api.example.invalid:6443",
      "username": "my.user",
      "default_namespace": "app-test",
      "openshift_oauth": {
        "authorize_url": "https://oauth.example.invalid/oauth/authorize",
        "password_ref": "ENV:RADAR_OCP_TEST_PASSWORD"
      }
    }
- authorize_url cluster yöneticisinden doğrulanmış HTTPS OAuth adresidir;
  parola yalnız ENV: veya KEYRING: referansından alınır. TED'i bu ortam
  değişkenini görecek şekilde yeniden başlatın. Alternatif radar setup ile
  password modunu ve gizli parola girdisini seçin.
- HTTPS sertifika doğrulaması zorunlu, redirect takip edilmez; Basic
  challenge desteklenmelidir. Etkileşimli SSO/MFA için statik token seçin.
- Token OS keyring'de cluster bazlı saklanır. 401 alan okuma bir kez
  yenilenir, 403 veya yazma çağrısı otomatik tekrar edilmez. Başarısız
  giriş 90 saniye bekletilir. radar doctor kimlik girişini canlı test etmez.

## komutlar

Genel seçenekler: --json (makine-okunur), --profile, --fresh,
--no-daemon, --graylog-environment, --cluster. Ağa bağlanan komutlar
aşağıda örneklenir. Komut listesi için radar --help; alt komut ayrıntıları
örn. radar jira search --help; read/write/local listesi radar capabilities.

Yerel teşhis:
  radar --json doctor
  radar capabilities
  radar cache status
  radar daemon status
  radar live path
  radar live list

Jira ve Bitbucket:
  radar jira search --jql "assignee = currentUser()" --limit 20
  radar jira view PROJ-123 --extra-fields customfield_10003
  radar jira transitions PROJ-123
  radar jira status-history PROJ-123
  radar bb dashboard-prs --role REVIEWER --state OPEN
  radar bb view-pr --project PROJ --repo app --pr 42
  radar bb diff --project PROJ --repo app --pr 42
  radar bb commits --project PROJ --repo app --ref refs/tags/v1.2.3 --limit 1
  radar bb branches --project PROJ --repo app --order-by modification --limit 10

Jenkins (read-only; kesin numaralı build için hafif sorgu):
  radar --json jenkins endpoint  # Aktif profilin ana adresi; ağ ve token çözümlemesi yok
  radar jenkins job --job team/app
  radar jenkins build --job team/app --build 42 --summary
  radar jenkins log --job team/app --build 42 --lines 100
TED'in jenkins_tag deploy modu için exact build ve logdan hedefe göre tag
okunur; Bitbucket refs/tags/... gerçek source commit'e çözülür. Commit
sorgusu 404 verirse aynı reponun filtreli, sayfalı tag listesinde tam ref
eşleşmesi aranır; latestCommit tam SHA olarak tekrar commit geçmişinde
doğrulanır. Benzer tag, branch veya tag nesnesinin hash'i kabul edilmez.
Sürüm son ekinin gerçekten Git hash olduğu varsayılmamalıdır.

OpenShift / Graylog:
  radar --cluster test oc pods -n app-test
  radar --cluster test oc logs app-pod -n app-test --tail 100
  radar --graylog-environment test graylog streams
  radar --graylog-environment test graylog search --query "level:3" --range 3600 --limit 50
  radar trace example-id --skip-pods --range 900

Pod loglarında 4 MiB açılmış/UTF-8 metin sınırı vardır; sınır aşılırsa
başarı yerine hata döner, --tail azaltılabilir. Statik/OAuth log akışı
aynı sınırı kullanır; cache ve 401/403 yetki sınırı korunur. Trace pod
için canlı pod listesi cache dışı ve 8 MiB sınırlıdır. Tarama en çok 40 pod,
4 eşzamanlı istek (boşalan yuva beklemeden doldurulur), 15 sn/pod ve
liste dahil 45 sn toplam bütçe ile çalışır. Pod başına 2.000 eşleşme/1 MiB, toplam
10.000 eşleşme/6 MiB JSON event bütçesi aşılırsa ilgili pod hatalıdır;
kısmi sonuçta openshift.complete=false, partial_reasons ve failed_pods
alanlarını okuyun. Başlanmamış pod attempted=false olarak listelenir.
`oc exceptions` aynı süre, liste ve pod sayısı sınırlarını kullanır;
servis öneki eşleşen pod'larda 2.000 satır/1 MiB pod başına, toplam
10.000 satır/6 MiB exception girdisi sınırıdır. Aşan pod bütünüyle reddedilir.
Kapsam alanları JSON çıktısında, kısmi kanıt uyarısı terminalde de görünür.

Diğer:
  radar confluence --help
  radar sonar --help
  radar fortify --help
  radar diagnose PROJ-123
  radar service-health app --range 900
  radar release-check --project PROJ --repo app --pr 42 --strict
  radar tempo worklogs --from 2026-01-01 --to 2026-01-01
  radar tempo attributes
  radar tempo worklog-add PROJ-123 --date 2026-01-01 --time 30m --dry-run
  radar db list
  radar db query "select 1"          # Postgres/Couchbase, salt okunur varsayılan

MCP istemcisinde executable + ["mcp"] komutu STDIO ile çalışır.
Her araç için gerçek read/write sınıfı capabilities çıktısında bulunur.

## guvenlik

- Jira comment/transition/create/update/assign/worklog-add, Tempo
  worklog-add, Bitbucket create-pr/approve/decline/comment-pr/
  delete-pr-comment, OpenShift rollout-restart, Confluence create-page/
  update-page/push/migrate ve live set/unset yazma işlemleridir.
  Komutun --help çıktısı ve hedef profil/ortamı kontrol edin.
  Confluence pull yerel mirror yazabilir. Cache clear yerel veri siler.
- Tempo worklog-add --dry-run ile önizle; --idempotency-key aynı gün ve
  issue'da var olan işareti kontrol eder. Yazma sonucu belirsizse gerçek
  kaydı doğrulamadan tekrar yazma. Radar genel HTTP yazma isteklerini
  otomatik tekrar etmez.
- 429 Too Many Requests: Radar GET/HEAD için sınırlı backoff uygular,
  uygun Retry-After bilgisini gözetir; uzun beklemede hatayı çağırana
  aktarır. İstekleri hızlandırmayın; küçük limit ve zaman aralıkları seçin.
  --fresh'i yalnız güncel bilgi gerektiğinde kullanın. Jenkins folder/job
  sorgusunu sürekli tekrarlamak yerine exact numbered build --summary
  ve ilgili kısa logu isteyin.
- release-check exit 0 = GO, 2 = NO-GO. Sayfalı okuma yarım kalırsa
  exit 3 ile eksik sonuç belirtilebilir. JSON'da complete/next_start
  alanlarını ve exit code'u kontrol edin; eksik veriyle karar vermeyin.
- doctor token değerini göstermez, ancak işe özel log ve JSON çıktılarında
  hassas veri olabilir. Dışarı paylaşmadan önce inceleyin.

### MCP çalışma dizini
`radar mcp --cwd "C:/work/tools"` mevcut mutlak çalışma dizinini sabitler. Bu dizindeki settings.json önceliklidir; yoksa olağan kullanıcı ayar yolu kullanılır. Sunucu yalnız STDIO olarak çalışır; --cwd verilmezse eski davranış değişmez.

### TED exact approval protocol

TED invokes `radar --json --fresh bb approve --project P --repo svc --pr 42
--user-slug me --exact-mode manual --expected-source FULL_SHA
--expected-target FULL_SHA --expected-from feature/x --expected-to main`
(with `--dry-run` for the read-only preview). `automatic` retains checked
build/merge policy; manual exposes those checks as facts, but both require
the authenticated token owner, assigned reviewer, open non-draft PR,
other author and exact revisions. No `--force` for exact mode. The final
fresh PR read precedes the nonconditional participant PUT. `dispatched`
and `revision_verified` distinguish a verified write receipt and available
lastReviewedCommit evidence from observation. Ordinary Radar callers
without exact mode retain their existing contract.

Exact modda build sonuçları bütün sayfaları doğrulanmadan otomatik
onay gönderilmez (en fazla 20 sayfa / 2.000 kayıt; eksik sayfa veya
bilinmeyen durum fail-closed). TED koşullu otomatik review için
`radar --json --fresh bb pr-comments --project P --repo svc --pr 42 --complete`
tam ve güncel faaliyet kanıtı döndürür; eksik sayfalarda hata verir.
Eski `pr-comments`/normal Radar approve çağrılarının davranışı değişmez.

Exact automatic approval requires a nonempty complete all-SUCCESSFUL
build list. It re-reads merge and complete build facts just before the
final exact PR GET and denies any changed/failed/unknown fact. Exact
manual review still shows missing build facts without imposing the
automatic restriction. A Radar-provable pre-PUT read/check error is
an identity-bound `dispatched=false` report, not a write failure;
post-PUT/process/response ambiguity is never treated as no dispatch.
