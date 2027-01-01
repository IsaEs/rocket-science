# Radar (`radar` / `radar.exe`)

[Türkçe](README.md) · [English](README.en.md)

[![CI](https://github.com/IsaEs/radar/actions/workflows/ci.yml/badge.svg)](https://github.com/IsaEs/radar/actions/workflows/ci.yml)
[![Release](https://github.com/IsaEs/radar/actions/workflows/release.yml/badge.svg)](https://github.com/IsaEs/radar/actions/workflows/release.yml)

Kurumsal Data Center ortamları (**Jira, Tempo, Confluence, Bitbucket, OpenShift, Graylog, SonarQube, Fortify, Jenkins, Postgres, Couchbase**) için tek binary olarak çalışan **Rust CLI ve MCP (Model Context Protocol) Sunucusu**.

**Bölümler:** [Hızlı Başlangıç](#hızlı-başlangıç) · [CLI Kullanım Örnekleri](#cli-kullanım-örnekleri) · [Veritabanı](#veritabanı-radar-db) · [Worklog ve Tempo](#worklog-ve-tempo) · [Canlıya çıkış kapısı](#canlıya-çıkış-kapısı-radar-release-check) · [Yerel cache](#yerel-cache) · [Graylog ve OpenShift bağlantıları](#graylog-ortamları-ve-openshift-clusterları) · [MCP Sunucusu](#mcp-sunucu-modu-radar-mcp) · [Test ve Doğrulama](#test-ve-doğrulama)

## Hızlı Başlangıç

### Windows paketiyle ilk Jira işi

[Rocket Science Windows sürümünden](https://github.com/IsaEs/rocket-science/releases)
`radar.exe` ve `SHA256SUMS` indirin; PowerShell'de
`Get-FileHash .\radar.exe -Algorithm SHA256` ile eşleştirin.
Rust veya diğer servislerin tokenları gerekmez.

İlk bağlantı için **yeni** bir dizinde yalnız aşağıdaki `settings.json` dosyasını
oluşturun. Var olan ayarları ezmeyin; onları değiştirmek istiyorsanız
önce doğru profil ve yolun kullanıldığını kontrol edin.

```json
{
  "active_profile": "default",
  "network": {
    "accept_invalid_certs": false,
    "timeout_seconds": 10,
    "bypass_proxy": true
  },
  "profiles": {
    "default": {
      "jira": {
        "url": "https://jira.example.invalid",
        "token": "ENV:RADAR_JIRA_TOKEN"
      }
    }
  }
}
```

URL'yi kurumunuzun **yetkili** Jira adresiyle değiştirin; tokenı Windows kullanıcı
ortam değişkenine `RADAR_JIRA_TOKEN` adıyla tanımlayın (yeni süreç bu değişkeni
görmeli). Gerçek tokenı ayar dosyasına, komut satırına veya Git'e koymayın.
Kurumunuz başka bir ağ/proxy politikası gerektiriyorsa mevcut kurumsal ayarları
kullanın; TLS doğrulamasını kapatmayın.

```powershell
radar --version
radar --json doctor
# Kullanıcı isterse taze, salt-okunur, en fazla 1 sonuç:
radar --json --fresh --no-daemon jira search --jql "assignee = currentUser()" --fields key --limit 1
```

PATH ayarlı değilse `settings.json` bulunduğu dizinde kalıp binary’nin tam
yolunu kullanın (ör. PowerShell’de `& 'C:\tools\radar.exe' --json doctor`). Doctor yalnız
yerel konfigürasyonu ve kimlik bilgisi referansını kontrol eder, ağa bağlanmaz.
Canlı sorgu yapmadıysanız bağlantı **henüz denenmedi**.
Başarılı sorgunun `total=0`, `complete=true`, boş `issues` alanları
atanmış iş olmadığını gösterir; 401/403 erişim reddi, diğer hata/timeout veya
eksik yanıt doğrulanamamış durumdur (boş liste değildir).
Başarılı okumadan sonra [TED ilk iş akışına](../ted/docs/KULLANIM.md#2-yalnız-jira-ile-başlayın)
geçin. Bitbucket, Confluence, Jenkins, Tempo, OpenShift, Graylog, SonarQube,
Fortify ve veritabanları ancak gerektiğinde kurulur.

### Kaynaktan geliştirme

```bash
git clone https://github.com/IsaEs/rocket-science.git
cd rocket-science/radar
cargo build --release --locked
../target/release/radar --version
../target/release/radar doctor
```

Windows'ta derlenen dosya `..\target\release\radar.exe` olur.
Tam şablon gerektiğinde derlenmiş/kurulu aracı çalıştırarak
`radar init` (veya `radar init --global`) komutuyla yeni yapılandırma oluşturun.
Diğer servisleri yalnız kullanılacağı zaman yapılandırın. Parola ve tokenlar
her hizmetin belgelenmiş ortam değişkeni/anahtarlık referansıyla sağlanır;
örneğin `ENV:` veya `KEYRING:` (bkz. [Veritabanı](#veritabanı-radar-db)).

Linux ve Windows derlemeleri varsayılan olarak `mimalloc` kullanır. Sistem
allocator'ına dönmek için `cargo build --release --no-default-features`
kullanılabilir. Yalnızca derlemenin yapıldığı makinede çalıştırılacak binary
için `cargo build-native` ile CPU'ya özgü optimizasyonlar etkinleştirilebilir.
Bu binary farklı işlemcilerde çalışmayabilir; dağıtılacak sürümler için standart
`cargo build --release` kullanın.

Linux'ta normal servis komutları güvenli yerel daemon üzerinden çalışır; ilk
çağrı daemon'ı başlatırken komutu mevcut süreçte çalıştırır. macOS Unix-socket
code path'i eklendi, CI doğrulaması bekliyor. `--no-daemon` tek çağrı için IPC'yi
atlar. MCP ve Windows komutları standalone çalışır. Daemon'ı yönetmek için
`radar daemon status|stop` kullanın.

## CLI Kullanım Örnekleri

İlk kurulumda `radar setup` sihirbazı servis URL'lerini, Graylog ortamlarını,
OpenShift cluster'larını ve varsayılan reviewer listesini sorar. Token girişleri
ekranda gösterilmez; işletim sisteminin keyring'ine kaydedilir. `--global`
ayarları `~/.radar/settings.json` altına yazar; varsayılan konum çalışma
dizinindeki `settings.json` dosyasıdır. `--force` mevcut dosyanın tamamını,
diğer profiller dahil, yeni yapılandırmayla değiştirir. Sonucu `radar doctor`
ile doğrulayabilirsiniz.

Tüm komutlar global `--json` (deterministik JSON çıktı), `--profile <NAME>` ve
`--fresh` (cache okumalarını atlayıp ağdan güncel yanıt alma) bayraklarını destekler.
`--json` ile çalışan komut çalışırken hata verirse (geçersiz argüman hariç) stderr'in son satırı
`{"radar_error":{"message":"...","http_status":404}}` biçimindedir; sunucudan HTTP
hatası gelmediyse `http_status` `null` olur. Bu satıra göre karar veren araç
`RADAR_ERROR_NONCE` ortam değişkenine her çağrıda rastgele bir değer koymalı ve yalnız aynı
değeri `nonce` alanında taşıyan satıra güvenmelidir. Örnekler:

```bash
# Jira Data Center
radar jira search --jql "project = PROJ AND status != Done" --limit 10
radar jira view PROJ-123
radar jira view PROJ-123 --extra-fields customfield_12345,customfield_67890
radar jira comment PROJ-123 --text "Loglar incelendi"
radar jira transition PROJ-123 --to "In Progress"
radar jira transition PROJ-123 --transition-id 21 --fields '{"resolution":{"name":"Done"}}'
radar jira create -p PROJ -s "Yeni görev" --issue-type Task --priority High
radar jira update PROJ-123 --priority High --labels triage,ready
radar jira assign PROJ-123 --username ada
radar jira transitions PROJ-123
radar jira status-history PROJ-123    # geçiş gerçekten oldu mu?
radar jira subtasks PROJ-123
radar jira editmeta PROJ-123
radar jira editmeta PROJ-123 --search customfield
radar jira create -p PROJ -s "Yeni görev" --description-file description.txt
radar jira priorities
radar jira user ada
radar jira search --jql "project = PROJ" --fields key,summary,status
radar jira search --jql "project = PROJ" --start 100 --limit 100        # sayfalama (startAt)
radar jira search --jql "project = PROJ" --all                           # tüm sonuçlar (en fazla 5000)
radar jira create -p PROJ -s "Yeni görev" --issue-type Story --fields '{"customfield_10010": {"value": "Ekip A"}}' --dry-run
radar jira update PROJ-123 --fields-file alanlar.json --dry-run
radar jira worklogs PROJ-123 --from 2026-12-15 --to 2026-12-15
radar jira commits PROJ-123 --from 2026-12-15 --to 2026-12-15   # Jira development panelindeki Bitbucket commit'leri
radar jira prs PROJ-123   # Jira development panelindeki PR'lar (açık, merge edilmiş, reddedilmiş)
radar jira worklog-add PROJ-123 --date 2026-12-15 --start 09:30 --utc-offset +03:00 --time 1h30m --comment "Analiz" --dry-run

# Tempo Timesheets (Jira bağlantısı ve token'ı kullanılır)
radar tempo worklogs --from 2026-12-15
radar tempo worklog-add PROJ-123 --date 2026-12-15 --time 90m --comment "Kod inceleme" --attr _Account_=ACC-1 --idempotency-key "[auto:2026-12-15:1]" --dry-run
# Girilmiş kaydı düzeltme/silme (id: `jira worklogs` / `tempo worklogs` çıktısından)
radar jira worklog-update PROJ-123 10042 --time 2h --comment "Düzeltildi" --dry-run
radar jira worklog-delete PROJ-123 10042 --dry-run
radar tempo worklog-update 55123 --time 2h --comment "Düzeltildi" --dry-run
radar tempo worklog-delete 55123 --dry-run
radar tempo attributes

# Confluence Data Center (XHTML -> Markdown dönüşümlü)
radar confluence search --cql 'text ~ "payment" AND space = "ARCH"'
radar confluence read 4242
radar confluence read 4242 --storage --json
radar confluence spaces --limit 50
radar confluence space OPS
radar confluence create-page --space OPS --title "Runbook" --content '<p>İçerik</p>'
radar confluence update-page 4242 --content '<p>Güncel içerik</p>'
radar confluence update-page 4242 --storage-file page.xml

# Confluence yerel aynası (markdown; ajanlar dosyayla çalışır)
radar confluence pull 4242 --mirror ~/confluence-mirror      # sayfa + alt ağaç
radar confluence sync --mirror ~/confluence-mirror           # tüm kaynakları yenile; taşınanı izler, sileneni _stale/ altına alır
radar confluence status --mirror ~/confluence-mirror --remote
radar confluence find "timeout" --mirror ~/confluence-mirror
radar confluence show 4242 --mirror ~/confluence-mirror          # yerel sayfa: meta, alt sayfalar, Markdown
radar confluence diff 4242 --mirror ~/confluence-mirror          # page.md ile son çekilen sürüm arasındaki fark (ağ yok)
radar confluence push 4242 --mirror ~/confluence-mirror --dry-run
radar confluence push 4242 --mirror ~/confluence-mirror      # sürüm kontrollü gönderim
radar confluence migrate --mirror ~/confluence-mirror        # eski biçimdeki aynayı taşı (--apply ile uygula)
radar confluence graph build --mirror ~/confluence-mirror
radar confluence graph neighbors 4242 --depth 2 --mirror ~/confluence-mirror
radar confluence wiki init --mirror ~/confluence-mirror      # _wiki iskeleti + ajan kuralları
radar confluence wiki lint --mirror ~/confluence-mirror      # kaynak/sürüm/bağlantı denetimi

# Bitbucket Data Center
radar bb prs --project CORE --repo payment-service --state OPEN
radar bb dashboard-prs --role reviewer
radar bb commits --project CORE --repo payment-service --ref main --limit 25
radar bb branches --project CORE --repo payment-service --filter feature
radar bb branches --project CORE --repo payment-service --filter release --order-by modification   # en son değişen önce
radar bb diff --project CORE --repo payment-service --pr 7 --path src/main.rs --context-lines 15 --format compact
radar bb view-pr --project CORE --repo payment-service --pr 7
radar bb pr-comments --project CORE --repo payment-service --pr 7
radar bb pr-comments --project CORE --repo payment-service --pr 7 --complete
radar bb create-pr --project CORE --repo payment-service --from-ref feature/PROJ-123 --to-ref main --title "PROJ-123: update" --dry-run
radar bb create-pr --project CORE --repo payment-service --from-ref feature/PROJ-123 --to-ref main --title "PROJ-123: update" --draft
radar bb comment-pr --project CORE --repo payment-service --pr 7 --text "Burayı gözden geçirin" --path src/main.rs --line 42 --line-type ADDED --dry-run
radar bb comment-pr --project CORE --repo payment-service --pr 7 --text-file comment.txt --path src/main.rs --line 42 --line-type CONTEXT --file-type FROM --diff-type RANGE --from-hash abc --to-hash def --dry-run
radar bb review-status --project CORE --repo payment-service --pr 7 --user-slug ada --status APPROVED --dry-run
radar bb approve --project CORE --repo payment-service --pr 7 --dry-run
radar bb decline --project CORE --repo payment-service --pr 7 --comment "Kapsam dışı" --dry-run
radar bb builds abc123def
radar bb builds abc123def --all

# OpenShift / Kubernetes REST API
radar oc pods -n prod-core
radar oc logs payment-service-7b9d -n prod-core --tail 100
radar oc rollout-restart payment-service -n prod-core
radar oc pods --cluster test

# Graylog, SonarQube ve Fortify SSC
radar graylog search --query "level:ERROR AND service:payment" --range 900
radar graylog search --query "level:ERROR" --from 2026-12-08T00:00:00.000Z --to 2026-12-08T01:00:00.000Z --fields timestamp,message
radar graylog search --query "level:ERROR" --stream-id stream-id
radar graylog search --graylog-environment test --query "level:ERROR"
radar graylog streams
radar bb browse -p PROJ -r repo src/main --ref release/1.0
radar bb raw -p PROJ -r repo pom.xml --ref release/1.0
radar bb search "FooService" -p PROJ
radar graylog exceptions --since 1h --min-level error --top 20 --grep timeout
radar oc exceptions orders-api billing-api -n my-ns --tail 500 --top 10
radar sonar status --project payment-service
radar sonar status --project payment-service --branch release/2027-01
radar fortify issues --project 88 --severity critical_high

# Jenkins (settings.json: url, username, API token)
radar jenkins job --job team/payment-service
radar jenkins build --job team/payment-service/main
radar jenkins log --job team/payment-service/main --build lastFailedBuild --lines 200

# Veritabanı (settings.json: databases; varsayılan salt okunur)
radar db list
radar db query "select id, name from users limit 10"
radar db --db sessions query "SELECT * FROM `app` LIMIT 5"

# Çapraz Sistem Korelasyonu (tokio::join! ile paralel)
radar diagnose PROJ-123 --project CORE --repo payment-service --sonar-project payment-service --json
radar service-health payment-service -n prod-core --fortify-version 88
radar service-health payment-service --cluster test --graylog-environment test
radar trace 7f3c9e2a-41b8 -n prod-core --pod-filter order --range 1800

# Canlıya çıkış kapısı (GO: çıkış 0, NO-GO: çıkış 2)
radar release-check --project CORE --repo payment-service --pr 7 --sonar-project payment-service --fortify-version 88
radar release-check --project CORE --repo payment-service --pr 7 --issue PROJ-123 --min-approvals 1 --strict --json

# Cache yönetimi
radar cache status
radar cache clear
```

`jira create --dry-run` (MCP: `jira_create`, `dry_run: true`) yalnızca okuma yapar. `check.metadata_complete: true` ancak tek ve tam Jira oluşturma ekranı doğrulandığında döner. `field_names`, `required_fields`, issue type kimliği ve `subtask` alanı mevcut ekranın kanıtıdır; eksik, boş, belirsiz veya sayfalı metadata `checked: false`/`ok: false` verir. Zorunlu değer kontrolü yalnızca alanın dolu olmasını sınar, geçerli seçenek veya Jira yazma izni/başarı garantisi değildir. Kurumsal Content Type alanı Jira metadata'da görünüyorsa adı/kimliğiyle listelenir; Jira'da zorunlu olduğu belirtiliyorsa boş değeri reddedilir. Gerçek oluşturma davranışı değişmedi.

`jira search` sonucu `total`, `returned`, `complete`, `next_start` ve `error`
alanlarını içerir. `complete: true` yalnız sorgunun kalan sonucu yoksa ve hiçbir
sayfa hata vermediyse döner. İlk sayfadan sonra bir sayfa hata verirse okunan
sonuçlar `error` ile basılır ve komut 3 koduyla çıkar; metin modunda eksik
sonuçlar stderr'e uyarı olarak yazılır.

`jira create` / `jira update` için `--fields` (veya `--fields-file`) Jira
`fields` nesnesine ek alanlar ekler (custom field'lar dahil); diğer seçeneklerle
aynı alan iki kez verilirse hata döner. `--dry-run` hiçbir şey yazmaz: gönderilecek
gövdeyi ve bir alan kontrolünü (`check`) döndürür. Create'te kontrol, proje +
issue tipinin oluşturma ekranına göre eksik zorunlu alanları
(`missing_required`) ve ekranda olmayan alanları (`unknown_fields`) listeler;
update'te issue'nun editmeta'sına göre düzenlenemeyen alanları listeler. Boş
açıklama ve etiket artık gönderilmez.

## Veritabanı (`radar db`)

Postgres ve Couchbase için **varsayılan salt okunur** sorgu. `settings.json` profilinde adlandırılmış bağlantılar tanımlanır:

```json
"databases": {
  "orders": { "kind": "postgres", "host": "db.company.local", "port": 5432, "database": "orders",
              "username": "readonly_user", "token": "ENV:RADAR_DB_ORDERS", "tls": "prefer" },
  "sessions": { "kind": "couchbase", "url": "https://cb.company.local:18093",
                "username": "readonly_user", "token": "ENV:RADAR_CB_PASSWORD" }
},
"default_database": "orders"
```

```bash
radar db list                                   # ağ yok, parola yok
radar db query "select id, name from users limit 10"
radar --profile test db --db sessions query "SELECT * FROM `app` LIMIT 5"
```

- Postgres: tek SQL ifadesi; salt okunur işlemde (`BEGIN READ ONLY`) yalnızca SELECT/WITH/VALUES/TABLE/EXPLAIN/SHOW. Satır sınırı gerçek bir cursor ile uygulanır. Değerler metin olarak (string) döner. `tls`: `prefer` (varsayılan), `require`, `disable`; `network.accept_invalid_certs` TLS doğrulamasını da kapatır.
- Couchbase: Query servisine (8093/18093) HTTP ile bağlanır, ek istemci kütüphanesi yoktur. Okuma `GET /query/service` ile yapılır; Couchbase bunu salt okunur zorlar.
- `max_rows` (varsayılan 1000) ve `timeout_seconds` (varsayılan 30) bağlantı başına ayarlanır; `--limit` bunu aşamaz.
- **Yazma kapalıdır.** Açmak için bağlantıya `"allow_write": true` ekleyin ve `radar db exec "..."` (MCP: `db_execute`) kullanın. Ayar yalnızca `settings.json` içinden açılır; MCP üzerinden bir ajan açamaz.
- Asıl güvence veritabanında **yalnızca okuma yetkisi olan bir kullanıcıdır**; radar'ın kontrolü ikinci katmandır. Sorgu sonuçları canlı veri içerir ve MCP ile bir AI'ya gidebilir.

## Trace (`radar trace`)

`radar trace <ID>` bir correlation/trace id'yi Graylog'da (`"<ID>"` tam eşleşme,
`--range` saniye) ve OpenShift namespace'indeki çalışan pod'ların son `--tail`
satırında aynı anda arar. Sonuçlar zamana göre tek akışta birleşir; aynı
kaynaktan art arda gelen aynı satır `[xN]` olarak sıkıştırılır. `--pod-filter`
pod adına göre daraltır (ada göre kararlı sırayla en fazla 40 pod seçilir,
fazlası raporda belirtilir), `--skip-pods` yalnız Graylog'u arar. Bir kaynak
hata verirse diğerinin sonucu yine gösterilir. MCP'de `radar_trace` aracı aynı
parametreleri alır.

- `oc logs` / MCP `oc_logs` ve timestamp'li pod okumaları, statik token veya
  OAuth kullanılırken aynı **4 MiB** açılmış yanıt ve UTF-8 metin bayt sınırına
  sahiptir. Chunked/sıkıştırılmış yanıt da gerçek okunan baytlarla sınanır.
  Sınırı aşan veya yarım kalan yanıt kısmi başarı sayılmaz; açık hata döner,
  `--tail` azaltılabilir. Mevcut UTF-8 replacement davranışı korunur.
  Loglar cache'e alınmaz; HTTP hata gövdeleri okumaya/çıktıya dahil edilmez.
  HTTP 401/403 durumu korunur, statik 429 okuma retry politikası ve OAuth
  401 token yenileme/403'te yeniden giriş yapmama kuralı değişmez.
- Trace için canlı pod listesi cache dışı ve 8 MiB açılmış/UTF-8 yanıt ile
  sınırlıdır; liste sınırı aşılırsa pod kaynağı hata verir. Trace OpenShift
  aşaması (liste dahil) 45 saniye; tek pod 15 saniye ile
  sınırlıdır (daha kısa network timeout yine geçerli). Her trace için en
  çok 4 eşzamanlı log isteği, max 40 pod; boşalan istek yuvası beklemeden
  doldurulur, sonuçlar pod adına göre birleştirilir. Pod başına en çok 2.000 eşleşme ve 1 MiB, toplam
  pod olayları en çok 10.000 eşleşme ve 6 MiB JSON event baytı. Bu sınırı
  aşan pod'un eşleşmeleri tam kanıt olmadığından bütünüyle reddedilir;
  diğer pod'ların ve Graylog'un sonucu korunur.
- `openshift.status: ok` listeleme başarılı ve rapor üretilmiş demektir;
  hiçbir hata olmadığını garanti etmez. `complete: false`,
  `partial_reasons` ve `failed_pods[].reason/attempted` kontrol edilmeli.
  `pods_scanned` istek başlatılanları sayar; `pods_selected`,
  `pods_attempted`, `pods_succeeded`, `pods_unattempted` ayrı görünür.
  `truncated` 40 pod seçimi sınırını ifade eder. Bekleme bütçesi dolunca
  başlanmayan pod'lar da `failed_pods` içinde `attempted: false` görünür.
  Liste kısmi veya bir satır geçersizse eksik kanıt belirtilir.
- `oc exceptions` aynı canlı liste/istek/zaman ve pod sayısı sınırlarını
  kullanır. Önceden olduğu gibi servis öneki eşleşen pod'ları (Running
  olmayan dahil) gruplar. Pod başına 2.000 eşleşen satır/1 MiB; toplam
  10.000 satır/6 MiB kabul edilir. Bir pod sınırı aşarsa o pod'un tüm
  kayıtları reddedilir ve neden açıkça raporlanır. Gruplama sayıları/örnekleri
  korunur, pod adı sırasıyla deterministiktir; JSON `complete`, `partial_reasons`,
  `failed_pods[]` ve `pods_*` kapsam sayıları eklenir. Kısmi sıfır sonuç
  terminalde exception olmadığının doğrulanmadığını belirtir. Bu komut
  mevcut CLI yüzeyidir; bu değişiklik yeni MCP aracı eklemez.
  Tam eşleşme yok iddiası ancak ilgili kaynak kanıtı tamamlandıysa yapılabilir.
  Graylog kendi ayrı arama semantiği ve sınırlarıyla çalışır.

## Worklog ve Tempo

`radar jira worklog-add` Jira'nın kendi worklog API'sine yazar ve kalan tahmini
değiştirmez (`adjustEstimate=leave`). `--start` ve `--utc-offset` birlikte
`started` alanını oluşturur; UTC farkı verilmezse `+00:00` kullanılır.
`radar jira worklogs` tüm kayıtları getirir, `--from`/`--to` ile güne göre süzer.

Tempo Timesheets kuruluysa `radar tempo` komutları ayrı ayar istemez; profildeki
`jira` adresi ve token'ı kullanılır. Uçlar: `POST /rest/tempo-timesheets/4/worklogs`,
`POST /rest/tempo-timesheets/4/worklogs/search` ve `GET /rest/tempo-core/1/work-attribute`.

- `worker` verilmezse token sahibi (`/rest/api/2/myself` anahtarı) kullanılır.
- `--start` Jira sunucusunun saat dilimindeki yerel saattir (varsayılan `09:00`).
- `--attr anahtar=değer` tekrarlanabilir; anahtar `radar tempo attributes`
  listesinde yoksa istek gönderilmeden hata döner. Kurumunuza özgü öznitelik
  anahtarları ve değerleri koda gömülmez, komutu çağıran araç verir.
- `--idempotency-key` yorumun sonuna eklenir. Aynı gün, aynı issue ve aynı
  kişide bu işareti taşıyan bir kayıt varsa yeni kayıt yazılmaz ve
  `"skipped": true` döner; otomatik akışlarda güvenli tekrar deneme sağlar.
- `--dry-run` yalnızca okuma isteklerini (kullanıcı, issue, öznitelik ve
  idempotency kontrolü) yapar, yazacağı payload'u gösterir.

## Canlıya çıkış kapısı (`radar release-check`)

`radar release-check` bir Bitbucket PR'ının canlıya çıkışa hazır olup
olmadığına karar verir ve CI/CD adımı olarak doğrudan kullanılabilir: `GO` için
`0`, `NO-GO` için `2` koduyla çıkar (diğer hatalar `1`). Kontroller paralel
çalışır ve her zaman canlı veri okur (cache atlanır):

| Kontrol | Geçme koşulu |
| --- | --- |
| Jira | Issue `jira_statuses` içindeki bir statüde. Anahtar `--issue` ile, yoksa PR başlığından, o da yoksa kaynak branch adından alınır. |
| Bitbucket | PR açık ve taslak değil, en az `min_pr_approvals` onayı var, `NEEDS_WORK` veren reviewer yok ve merge conflict yok. |
| SonarQube | `--sonar-project` Quality Gate durumu `OK`. |
| Fortify | `--fortify-version` Critical bulgu sayısı en fazla `max_fortify_critical`; High yalnızca `max_fortify_high` tanımlıysa denetlenir. |

Kapı "fail closed" çalışır: servis hatası `NO-GO` sayılır. Servisi
yapılandırılmamış veya `--sonar-project` / `--fortify-version` verilmemiş
kontroller atlandı olarak raporlanır ve `--strict` kullanılmadıkça kapıyı
kapatmaz. Kurallar aktif profilin `release_gate` alanından okunur
(`settings.example.json`'a bakın) ve çağrı başına `--min-approvals`,
`--jira-status`, `--max-fortify-critical` ve `--max-fortify-high` ile ezilebilir.
`radar_release_check` MCP aracı aynı parametreleri alır ve `verdict`,
`blocking`, `skipped` ile kontrol ayrıntılarını döner.

## Log yükü parçalama (`radar payload`)

Log mesajındaki XML/JSON'u AI'a bütün olarak vermek yerine önce haritasını, sonra istenen alanı verin. Ayrıştırıcı mesajın içinde yükü kendisi bulur ("response: <...>" gibi önekler serbest; JSON içinde string olarak gömülü XML/JSON da açılır).

```bash
radar --json graylog search "correlationId:abc" | radar payload join - --index 0 > mesaj.txt   # parçalı mesajı birleştir
radar payload outline mesaj.txt            # yapı haritası: Offer ×48 (hepsi aynı yapıda), ⚠ hata alanları
radar payload get mesaj.txt 'Error/Code'   # alan çek; Offer[3]/Price, **/Code, Offer/@id, a.b[0].c
radar payload get mesaj.txt 'Offer' --offset 20 --limit 20   # sayfa sayfa
```

- MCP'de aynı akış: `graylog_payloads` arar, birleştirir, mesajı `~/.radar/payloads` altında 24 saat saklar ve yalnız tutamaç + harita döner; içerik `payload_get {handle, path}` ile alınır (`payload store` / `@tutamaç` CLI karşılığı).
- Yollar 0'dan indekslenir; bulunamazsa en yakın adlar önerilir.
- Maskeleme ayardan kapatılabilir: `graylog_chunks.mask` (varsayılan açık) ve Graylog ortamı başına `mask_environments` (örn. `{"test": false}`). Kapalıyken alanlar AI'a maskesiz gider; ayar yalnız settings.json'dan değişir, MCP'den değil. CLI'da `--no-mask` tek seferlik kapatır.
- Kart numarası (Luhn) ve `passport`, `surname`, `email` gibi alan adları varsayılan maskelenir (`--no-mask`, `--mask-keys`, ayarda `mask_keys`).
- Parça birleştirme ayarı profilde `graylog_chunks` altındadır (`chunk_field`, `chunk_key`, `message_fields`); bayraklarla ezilir. Eksik parça numaraları uyarı olarak yazılır.
- Hiçbir şema/servis adı kodda yoktur; hepsi yol ve ayarla verilir. Ayrı bir AI çağrısı yapılmaz.

## Canlı sürümler (`radar live`)

Hangi servisin canlıda hangi tag/branch'ten çalıştığını tutar. Dosya pist ve ted ile ortaktır:
`~/.live-versions.toml` (yeri `LIVE_VERSIONS_FILE` ile değişir). pist'te **Canlı sürümler**'den
seçilen sürüm buraya yazılır; radar ve ted aynısını görür. settings.json gerekmez.

```bash
radar live                                        # listeyi göster
radar live set order origin/release/PROJ-1_2027   # yaz
radar live unset order                            # çıkar
radar live path                                   # dosyanın yeri
```

```toml
version = 1

[services]
order = "origin/release/PROJ-1_2027"
shopping = "v1.4.2"
```

MCP'de `radar_live_versions` aynı listeyi döner.

## Yetenekler (`radar capabilities`)

```bash
radar capabilities
```

Bu radar sürümünün tüm CLI komutlarını ve MCP araçlarını JSON olarak verir:
`schema: "radar.capabilities"`, `schema_version` (şekil uyumsuz değişirse
artar), `radar_version`, çıkış kodları ve her komut için `access` (`read`,
`write`, `local`), `dry_run` desteği ve seçenek adları. settings.json
gerektirmez. ted gibi araçlar bir komutu çalıştırmadan önce var olduğunu ve
yalnız okuduğunu buradan doğrular. Yeni komut ekleyen her değişiklik onu
`src/capabilities.rs` içinde sınıflandırmak zorundadır (test bunu denetler).

## Yerel cache

Cache varsayılan olarak açıktır; eski `settings.json` dosyalarında da varsayılan
ayarlarla çalışır. `settings.json` içindeki `cache.enabled` ile kapatılabilir,
hassas içeriklerin diskte korunması için `cache.encrypt_at_rest` açılabilir (OS
keyring gerektirir). Yalnızca izin verilen salt-okunur API yanıtları saklanır;
profiller/URL'ler ayrıdır, Graylog aramaları ve OpenShift pod logları cache dışıdır.
Topology ve Confluence içeriği stale-while-revalidate kullanır; stale yanıtlar JSON
çıktısında `_radar_cache.status = "stale"` ile işaretlenir. Ayrıntılar için
[ADR-0004](docs/adr/0004-local-cache-and-freshness.md).

## Graylog ortamları ve OpenShift cluster'ları

Her profil içinde `graylog_environments` ve `openshift_clusters` altında adlandırılmış
bağlantılar tanımlanabilir; örnek için `settings.example.json` dosyasına bakın. Her
bağlantının kendi URL ve token'ı, her cluster'ın ayrıca kendi `default_namespace` değeri
vardır. Örnekteki test bağlantıları için `RADAR_GRAYLOG_TEST_TOKEN` ve
`RADAR_OCP_TEST_TOKEN` da tanımlanmalıdır.

`graylog_default_environment` ve `openshift_default_cluster` varsayılan adları belirler.
Eski tekli `graylog` ve `openshift` yapılandırmaları kullanılmaya devam edilebilir:
varsayılan ad yoksa önce eski bağlantı, o da yoksa tek adlandırılmış bağlantı kullanılır.
Birden fazla bağlantı için varsayılan veya açık seçim gereklidir; bilinmeyen adlar hata
üretir. `--graylog-environment` ve `--cluster` seçimi varsayılanları geçersiz kılar;
`doctor` tüm bağlantıları ayrı ayrı denetler.

### OpenShift kullanıcı adı / parola (otomatik token yenileme)

Statik token seçeneği değişmedi. OpenShift OAuth sunucusunun HTTP Basic challenge
desteklediği cluster'larda `radar setup` içinde OpenShift için `password` seçilerek
kullanıcı adı ve parola girilebilir. Parola gizli terminal girdisiyle işletim sisteminin
kimlik bilgisi kasasında tutulur. Mevcut ayarı manuel düzenlerken örnek:

```json
{
  "api_url": "https://api.example.invalid:6443",
  "username": "my.user",
  "default_namespace": "team",
  "openshift_oauth": {
    "authorize_url": "https://oauth.example.invalid/oauth/authorize",
    "password_ref": "ENV:RADAR_OCP_PASSWORD"
  }
}
```

`openshift_oauth` kullanılırsa eski `token` alanı kaldırılmalı. Parola yalnızca
`ENV:` veya sihirbazın ürettiği `KEYRING:` referansından alınır; doğrudan
settings.json'a, komut satırına veya hata çıktısına yazılmaz. OAuth URL'sini
cluster yöneticisinden doğrulayın: API ve OAuth bağlantılarında HTTPS sertifika
kontrolü zorunludur; `accept_invalid_certs` bu modda uygulanmaz. Yönlendirmeler
izlenmez. Etkileşimli SSO/MFA gerektiren kimlik sağlayıcıları bu modla çalışmaz;
bu durumlarda statik token seçeneği kullanılmalıdır.

İlk girişte OpenShift OAuth sunucusundan token alınır; token, profil/cluster API
adresi/OAuth adresi/kullanıcı/parola referansına göre işletim sistemi kimlik
bilgisi kasasında saklanır (Windows dahil). Aynı token sonraki CLI çağrılarında,
TED ekranında ve eşzamanlı isteklerde tekrar kullanılır. API 401 döndürürse
okuma isteği için yeni token alınıp bir kez tekrar denenir; 403 için parola
yenilemesi yoktur. Yazma istekleri otomatik tekrar gönderilmez. Başarısız
kimlik doğrulama sonrasında 90 saniye bekleme uygulanır; keyring erişilemezse
işlem güvenli biçimde hata verir. Yerel doctor bağlantı ayarını kontrol eder,
gerçek OAuth girişini veya rol yetkilerini doğrulamaz. Kurumun parola/SSO ve
otomasyon politikalarına uyulmalıdır.

Resmi OpenShift referansı:
[Understanding authentication](https://docs.redhat.com/en/documentation/openshift_container_platform/4.15/html/authentication_and_authorization/understanding-authentication).

MCP'de `graylog_search` / `graylog_streams` için `graylog_environment`, `oc_*` araçları için `cluster`,
`radar_diagnose` ve `radar_service_health` için her iki alan kullanılabilir. MCP
sunucusu bu seçimlerle başlatılırsa (`radar mcp --cluster test
--graylog-environment test`) bunlar varsayılan olur; araç parametreleri onları geçersiz
kılar.

## Hata günlüğü

Başarısız komutlar ve panikler radar, ted ve pist için ortak bir klasöre yazılır: `~/.ted-tools/logs/<araç>-YYYY-MM-DD.jsonl` (`TED_TOOLS_LOG_DIR` ile değişir). Her satır bir JSON nesnesidir: `time`, `tool`, `version`, `kind`, `command`, `error` (hata zinciri). Token, parola, Authorization/Cookie değerleri ve URL içindeki kullanıcı:parola yazılmadan önce `***` ile maskelenir. 7 günden eski dosyalar silinir. Paylaşmak için `ted support bundle` hepsini tek zip yapar (ted Ayarlar ekranındaki "Destek paketi oluştur" düğmesi de aynısını yapar).

## Güncelleme (`radar update`)

Yayın etiketiyle derlenmiş radar (`radar --version` çıktısında `(v...)` görünür) en son
GitHub yayınını bulur, dosyayı indirir, yayında `SHA256SUMS` varsa özeti doğrular ve
çalışan `radar.exe`'nin yerine koyar. Çalışan süreçler eski sürümle biter; arka plandaki
daemon durdurulur ve bir sonraki komutta yeni sürümle açılır.

```bash
radar update --check    # yalnız yeni sürüm var mı
radar update            # indir ve kur
radar update --force    # yerel (etiketsiz) derlemeyi de değiştir
radar update --repo sahip/repo --base https://github.example.com --proxy http://proxy:8080
```

Varsayılan kaynak, bu sürümü üreten repodur (derlemede `UPDATE_REPO`, etiket
`RELEASE_TAG`). `RADAR_UPDATE_REPO` / `RADAR_UPDATE_BASE` ortam değişkenleri de
kullanılabilir. İndirme `curl` ile yapılır (Windows 10 ve sonrasında hazır gelir). ted
yanındaki radar'ı kendisi de günceller.

## MCP Sunucu Modu (`radar mcp`)

Claude gibi MCP istemcilerinin varsayılan çalışma dizinini değiştirmesinden
bağımsız olmak için `radar mcp --cwd "C:/work/tools"` kullanılabilir. Mevcut
mutlak dizinde `settings.json` aranır, yoksa Radar her zamanki kullanıcı
ayarına düşer. Bu seçenek sunucu başlangıcında çalışma dizinini sabitler;
verilmezse eski davranış korunur.

`radar mcp` komutu STDIO üzerinden JSON-RPC 2.0 tabanlı Model Context Protocol sunucusu başlatır ve 65 aracı (`jira_*`, `tempo_*`, `confluence_*`, `bitbucket_*`, `oc_*`, `graylog_search`, `graylog_streams`, `graylog_payloads`, `payload_outline`, `payload_get`, `sonar_status`, `fortify_issues`, `jenkins_job`, `jenkins_build`, `jenkins_log`, `radar_diagnose`, `radar_service_health`, `radar_release_check`, `radar_trace`, `radar_live_versions`, `db_list`, `db_query`, `db_execute`) dışarı açar.

Commit ve branch listeleme sayfalıdır; `--start` ve `--limit` ile sonraki
sayfalar alınır. Yanıtta Bitbucket `values` ve sayfalama alanları korunur;
her commit veya branch için bulunan Jira anahtarları `jira_keys` alanındadır.
`--description-file`, `--storage-file`/`--content-file` ve `--text-file`
yolları komutu çalıştıran istemcinin çalışma dizinine göre çözülür.

Bitbucket PR reviewer varsayılanı aktif profilin `bitbucket_default_reviewers`
alanında dizi olarak tanımlanır (örn. `["ada", "reviewer2"]`). Sıralama:
`--reviewers` > settings.json > geriye uyumlu `BITBUCKET_DEFAULT_REVIEWERS`
ortam değişkeni. Bunlar boşsa etkileşimli CLI reviewer adlarını ister; stdin
terminal değilse `--reviewers` veya ayar ister. MCP çağrısında da ayar yoksa
`reviewers` parametresi verilmelidir. Yeni Bitbucket PR/comment/review yazma
işlemlerinde `--dry-run` API'ye yazmadan payload önizler. Review durumunu
değiştirmek için kullanıcı `--user-slug` ile açıkça seçilir.

`radar bb approve` (MCP: `bitbucket_approve_pr`) onaydan önce ön kontrol
yapar: PR `OPEN` ve taslak değil, PR'ın yazarı siz değilsiniz, merge conflict
yok ve son commit'te `FAILED` ya da `INPROGRESS` build yok. Build durumunun
olmaması, açık görevler veya reviewer olmamak yalnızca uyarıdır. Bir kontrol
başarısızsa onay gönderilmez, rapor gerekçeleri listeler ve CLI `2` çıkış
koduyla döner; `--force` yine de onaylar. `--user-slug` verilmezse token
sahibi kullanılır. `radar bb decline` (MCP: `bitbucket_decline_pr`) açık PR'ı
güncel versiyonuyla reddeder; `--comment` verilirse önce gerekçeyi PR'a yorum
olarak ekler.

Draft PR için CLI'da `--draft`, MCP'de `bitbucket_create_pr` aracına
`"draft": true` kullanılır. Bitbucket Data Center 8.18 veya üzeri gereklidir;
gerçek oluşturmadan önce sunucu sürümü kontrol edilir. Sunucu yanıtı draft
durumunu doğrulamazsa tekrar denemeden önce oluşan PR kontrol edilmelidir.

```json
{
  "profiles": {
    "default": {
      "bitbucket_default_reviewers": ["ada", "reviewer2"]
    }
  }
}
```

Liste boş bırakılırsa CLI kullanıcıya reviewer adlarını sorar.
`--reviewers ada,reviewer2` ile varsayılanlar tek komut için geçersiz kılınır.

Eski köprü CLI yeteneklerinin kapsamı, mevcut Radar farkları ve henüz kontratı
bulunmayan yardımcı işlemler için [parity analizine](docs/LEGACY_BRIDGE_PARITY.md)
bakın.

Örnek MCP istemci yapılandırması:

```json
{
  "mcpServers": {
    "radar": {
      "command": "/path/to/radar",
      "args": ["mcp"]
    }
  }
}
```

## Test ve Doğrulama

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```
