# Radar — Kurumsal Data Center CLI & MCP Orkestrasyon Platformu (Detaylı Proje Planı)

## 1. Vizyon ve Temel Prensipler

**Radar**, kurumsal yazılım geliştirme ve operasyon yaşam döngüsündeki 7 kritik sistemi (**Jira, Confluence, Bitbucket, OpenShift, Graylog, SonarQube, Fortify**) tek bir taşınabilir çalıştırılabilir dosya (`radar.exe`) altında birleştiren **Rust tabanlı** bir geliştirici deneyim (DevEx) ve ajan orkestrasyon aracıdır.

### Temel Tasarım İlkeleri
* **Zero-Dependency Single Binary (`one.exe`):** Hedef makinede Python, Node.js, JVM, OpenSSL veya `oc.exe` gibi harici araçların kurulu olmasını gerektirmez. `rustls-tls-native-roots` ile işletim sisteminin güvenilir kök sertifikalarını (Kurumsal Root CA) doğrudan kullanır.
* **Single Config (`settings.json`):** Tüm URL, profil ve token yapılandırması tek bir JSON dosyasından yönetilir. `ENV:DEGISKEN_ADI` sözdizimi ile gizli anahtarların dosyaya açık metin olarak yazılması engellenir.
* **Dual-Mode (İnsan + AI Ajan):**
  * **CLI Modu:** Hızlı tablo/metin çıktıları ve `--json` bayrağı ile makine tarafından ayrıştırılabilir deterministik çıktı.
  * **MCP Server Modu (`radar mcp`):** STDIO üzerinden Model Context Protocol (JSON-RPC 2.0) sunarak tüm kurumsal sistemleri AI kodlama ajanlarına doğrudan **Tool** olarak açar.
* **Paralel Korelasyon:** Tek bir komutla birden fazla sistemden eşzamanlı (`tokio::join!`) veri toplayarak bağlamsal analiz üretir.

> Performans/ölçeklenebilirlik kararları ve bunların gerekçeleri `docs/adr/`
> altında tutulur. İyileştirmeler ölçümle önceliklendirilir; varsayılan davranış
> yalnızca benchmark ve geriye uyumluluk doğrulamasından sonra değiştirilir.

---

## 2. Sistem Mimarisi

```text
+-------------------------------------------------------------------+
|                           radar.exe                               |
|                                                                   |
|  +-----------------------+       +-----------------------------+  |
|  |   CLI Interface       |       |   MCP Server (STDIO)        |  |
|  |   (clap derive)       |       |   (JSON-RPC / Tool Schema)  |  |
|  +-----------+-----------+       +--------------+--------------+  |
|              |                                  |                 |
|              +----------------+-----------------+                 |
|                               |                                   |
|                               v                                   |
|  +-------------------------------------------------------------+  |
|  |              Core Orchestration & Diagnostics               |  |
|  |        (Cross-System Correlation / tokio::join!)            |  |
|  +----+-------+--------+--------+--------+---------+--------+--+  |
|       |       |        |        |        |         |        |     |
|       v       v        v        v        v         v        v     |
|    [Jira] [Confl.] [Bitbkt] [OpenSh] [Graylog] [Sonar] [Fortify]  |
|       |       |        |        |        |         |        |     |
|       +-------+--------+--------+--------+---------+--------+     |
|                               |                                   |
|                               v                                   |
|  +-------------------------------------------------------------+  |
|  |     Enterprise HTTP Client (reqwest + rustls + no_proxy)    |  |
|  +-------------------------------------------------------------+  |
+-------------------------------------------------------------------+
                                |
                                v
                  [ Corporate Data Center Network ]
```

---

## 3. Data Center Entegrasyon Spesifikasyonları

### 3.1. Jira Data Center
* **Base Endpoint:** `{url}/rest/api/2`
* **Auth:** `Authorization: Bearer {token}` (Personal Access Token)
* **Temel Komutlar:**
  * `radar jira search --jql "..."` -> Issue arama
  * `radar jira view <KEY>` -> Issue detay, yorumlar ve alt görevler
  * `radar jira comment <KEY> --text "..."` -> Yorum ekleme
  * `radar jira transition <KEY> --to "In Progress"` -> Statü güncelleme

### 3.2. Confluence Data Center
* **Base Endpoint:** `{url}/rest/api/content`
* **Auth:** `Authorization: Bearer {token}`
* **Özel İşlem:** Data Center API'si sayfa gövdesini `body.storage.value` altında XHTML olarak döner. HTML etiketleri ve `<ac:structured-macro>` blokları temizlenerek hafif Markdown çıktısına dönüştürülür.
* **Temel Komutlar:**
  * `radar confluence search --cql "..."`
  * `radar confluence read <PAGE_ID>`

### 3.3. Bitbucket Data Center
* **Base Endpoint:** `{url}/rest/api/1.0`
* **Auth:** `Authorization: Bearer {token}`
* **Temel Komutlar:**
  * `radar bb prs --project <PROJ> --repo <REPO>` -> Açık PR listesi
  * `radar bb diff --project <PROJ> --repo <REPO> --pr <ID>` -> PR diff içeriği
  * `radar bb builds <COMMIT_HASH>` -> CI/CD build statüsü

### 3.4. OpenShift (Kubernetes REST API)
* **Base Endpoint:** `{api_url}/api/v1` ve `{api_url}/apis/apps/v1`
* **Auth:** `Authorization: Bearer {token}`
* **Temel Komutlar:**
  * `radar oc pods -n <NAMESPACE>` -> Pod listesi, restart sayısı ve sağlık durumu
  * `radar oc logs <POD_NAME> -n <NAMESPACE> --tail 100` -> Son log satırları
  * `radar oc rollout-restart <DEPLOYMENT> -n <NAMESPACE>` -> Sıfır kesintili restart

### 3.5. Graylog
* **Base Endpoint:** `{url}/api`
* **Auth:** HTTP Basic Auth (`username = {token}`, `password = "token"`)
* **Temel Komutlar:**
  * `radar graylog search --query "level:ERROR AND service:payment" --range 900`

### 3.6. SonarQube Server
* **Base Endpoint:** `{url}/api`
* **Auth:** `Authorization: Bearer {token}`
* **Temel Komutlar:**
  * `radar sonar status --project <PROJECT_KEY>` -> Quality Gate durumu (`OK` / `ERROR`), bug, vulnerability ve code smell metrikleri

### 3.7. Fortify Software Security Center (SSC)
* **Base Endpoint:** `{url}/api/v1`
* **Auth:** `Authorization: FortifyToken {token}`
* **Temel Komutlar:**
  * `radar fortify issues --project <APP_VERSION_ID>` -> Critical ve High seviye statik kod analizi bulguları

---

## 4. `settings.json` Tam Şema

```json
{
  "active_profile": "default",
  "network": {
    "accept_invalid_certs": false,
    "timeout_seconds": 30,
    "bypass_proxy": true
  },
  "cache": {
    "enabled": true,
    "encrypt_at_rest": false
  },
  "profiles": {
    "default": {
      "jira": {
        "url": "https://jira.company.local",
        "token": "ENV:RADAR_JIRA_TOKEN"
      },
      "confluence": {
        "url": "https://confluence.company.local",
        "token": "ENV:RADAR_CONFLUENCE_TOKEN"
      },
      "bitbucket": {
        "url": "https://bitbucket.company.local",
        "token": "ENV:RADAR_BB_TOKEN"
      },
      "sonarqube": {
        "url": "https://sonar.company.local",
        "token": "ENV:RADAR_SONAR_TOKEN"
      },
      "fortify": {
        "url": "https://fortify.company.local/ssc",
        "token": "ENV:RADAR_FORTIFY_TOKEN"
      },
      "graylog": {
        "url": "https://graylog.company.local/api",
        "token": "ENV:RADAR_GRAYLOG_TOKEN"
      },
      "openshift": {
        "api_url": "https://api.ocp.company.local:6443",
        "token": "ENV:RADAR_OCP_TOKEN",
        "default_namespace": "prod-core"
      }
    }
  }
}
```

---

## 5. 6 Haftalık Uygulama Yol Haritası

* **Hafta 1 — Çekirdek Altyapı:** `Cargo.toml`, `settings.json` parser, `ENV:` secret çözümleyici, kurumsal SSL/Proxy HTTP istemcisi ve Jira DC MVP.
* **Hafta 2 — Atlassian DC Paketi:** Confluence DC (XHTML -> Markdown) ve Bitbucket DC (PR, diff, build status) modülleri.
* **Hafta 3 — Operasyonel Gözlemlenebilirlik:** OpenShift REST istemcisi (pods, logs, rollout) ve Graylog arama modülü.
* **Hafta 4 — Kod Kalitesi ve Güvenlik:** SonarQube Server ve Fortify SSC modülleri.
* **Hafta 5 — Korelasyon Motoru:** `radar diagnose <ISSUE_KEY>` ve `radar service-health <SERVICE_NAME>` gibi çoklu sistem birleştirici komutlar.
* **Hafta 6 — MCP Server & Dağıtım:** `radar mcp` STDIO JSON-RPC sunucusu, JSON Schema tool tanımları ve `cargo build --release` (`strip + lto`) ile tek `.exe` paketleme.

## 6. Performans ve Ölçeklenebilirlik Yol Haritası

Bu iş paketi mevcut altı haftalık MVP yol haritasından sonradır. Takvim tahmini
değil; her aşama öncekinin ölçümlerini kullanır. İlgili mimari kararlar
[ADR dizininde](adr/README.md) kayıtlıdır.

| Aşama | Proje ve kapsam | Tamamlanma ölçütü |
| --- | --- | --- |
| P0 | **Performans tabanı:** Temsili fixture'larla p50/p95 gecikme, yanıt boyutu, gövde okuma/JSON parse/XHTML dönüşüm süresi ve tepe bellek kullanımı kaydedilir. Yerel baseline tamamlandı; [P0 ölçüm notu](performance/P0_BASELINE.md). | Tekrarlanabilir release komutu ve fixture'lar gerçek kurumsal veriye/token'a bağlı değildir. Staging ölçümü isteğe bağlı takip doğrulamasıdır. |
| P1 | **HTTP istemci yaşam döngüsü:** MCP süresince tek `RadarHttp` paylaşılır; `pool_max_idle_per_host(10)`, TCP_NODELAY, HTTP/2 ve gzip/brotli desteği etkinleştirilir. | Tamamlandı: MCP istemci örneği tekrar kullanımı, 210 loopback isteğinde tek TCP bağlantısı, gzip/Brotli açılımı ve release binary boyutu doğrulandı. TLS/ALPN staging karşılaştırması isteğe bağlı takip ölçümüdür. Bkz. ADR-0001. |
| P2 | **Sınırlı eşzamanlı HTTP:** `RadarHttp` başına semaphore ile 16 eşzamanlı upstream isteği sınırlandırılır. | Tamamlandı: 32 ayrı loopback upstream testi eşzamanlılığı 16 ile doğrular. Korelasyonlarda `tokio::join!` korunur; mevcut servis sayısı sabit olduğu için dinamik `FuturesUnordered`/streaming bu aşamada eklenmez. Bkz. ADR-0002. |
| P3 | **Yüksek hacimli yanıt işleme:** P0 sonuçlarına göre ölçülebilir darboğazlarda düşük riskli ayrıştırma iyileştirmeleri yapılır. | Kısmi: Confluence whitespace normalizasyonu ara satır tahsislerini kaldırdı; 500 bölüm fixture'ında p50 yaklaşık %5 iyileşti ve parity testi eklendi. JSON alanlarını daraltma/streaming XML parser için ek kazanım kanıtı yok. Bkz. ADR-0003. |
| P4 | **Güvenli yerel cache:** Allowlist edilmiş salt-okunur endpoint'ler için profillere göre izole `redb` cache, kademeli TTL/SWR, `--fresh`, yazma sonrası invalidation ve `radar cache status/clear` komutları. | Uygulandı: ADR-0004'teki endpoint allowlist'i, TTL/7 günlük hard limit, 100 MiB/5.000 kayıt tahliyesi, Unix izinleri ve isteğe bağlı OS-keyring şifrelemesi. Otomatik stale yanıtlar işaretlenir; CLI çıktı sonrası yenilemeyi tamamlar. |
| P5 | **Tail latency araştırması:** Telemetri yeterliyse gecikme dağılımları ve retry/hedge ek yükü staging'de değerlendirilir. | Hedge uygulanmayacak; ölçülmüş P95/P99 sorunu ve upstream trafik bütçesi yok. Bkz. ADR-0005. |
| P6 | **Allocator ve CPU hedefi:** Linux/Windows için mimalloc ve yerel kullanıma özel native build. | Uygulandı: sistem allocator'ına dönüş ve dağıtım binary'lerinde taşınabilir CPU hedefi korunur. Ölçüm/sınırlar için ADR-0006. |
| P7 | **Yerel daemon ve IPC:** Sıcak bağlantı havuzunun CLI çağrıları arasında paylaşılması. | Linux'ta güvenli Unix socket, peer credential doğrulaması, sınırlı frame, binary handshake, otomatik başlatma, streamed command forwarding, cancellation ve paylaşılan HTTP client havuzu uygulandı. macOS peer credential yolu eklendi ancak CI doğrulaması bekliyor; Windows named-pipe güvenliği, platformlar arası eşdeğerlik ve gerçek ağ performans ölçümleri açık. Bkz. [IPC spec](IPC_AND_ISOLATION_SPEC.md) ve ADR-0006. |
| P8 | **Legacy bridge parity:** Jira issue yönetimi; Confluence page/space işlemleri; Bitbucket PR inceleme/yazma; Graylog mutlak zaman, alan seçimi ve stream listeleme. | CLI/MCP ve yerel mock testleri uygulandı; `cargo test --locked --all-targets` (49 geçti, 1 yoksayıldı) ve `cargo clippy --locked --all-targets -- -D warnings` başarılı. Cross-platform CI ve canlı uyumluluk açık. Kapsam ve kontrat boşlukları [parity analizinde](LEGACY_BRIDGE_PARITY.md), karar ADR-0007'de. |

**Ölçüm ilkeleri:** Performans kazanımları önceden yüzdeyle garanti edilmez.
Benchmark değişiklikleri aynı makine/fixture/yük koşullarında karşılaştırır.
Üretim URL'leri, token'lar veya hassas yanıt gövdeleri benchmark çıktısına
yazılmaz. Her aşama ilgili ADR'deki riskleri ve mevcut CLI/MCP sözleşmesini
doğrulamadan tamamlanmış sayılmaz.
