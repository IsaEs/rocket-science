# Radar — Antigravity Geliştirme Aktarım (Handoff) Dokümanı

> **Bu doküman nedir?**  
> Google Antigravity ortamında `radar` projesini kaldığı yerden sıfır bağlam kaybıyla devam ettirmek için hazırlanmış master aktarım dosyasıdır. Projeyi açtığında Antigravity ajanına ilk komut olarak bu dosyayı (`docs/ANTIGRAVITY_HANDOFF.md`) ve mimari planı (`docs/ARCHITECTURE_PLAN.md`) okumasını söyle.

---

## 1. Proje Özeti ve Hedef

* **Proje Adı:** `radar` (`radar.exe`)
* **Dil & Mimari:** Rust (2021 Edition), tamamen statik derlenen **tek çalıştırılabilir dosya (Single-Binary / `one.exe`)** yaklaşımı.
* **Çalışma Ortamı:** Kurumsal **Data Center (On-Premise)** sürümü (Cloud değil). Self-signed / internal CA sertifikalı şirket içi ağ.
* **Yapılandırma:** Sadece tek bir `settings.json` dosyası (`./settings.json` veya `~/.radar/settings.json`) + `ENV:VAR_NAME` destekli gizli anahtar yönetimi.
* **İki Temel Tüketim Modu:**
  1. **CLI Modu:** Terminalden doğrudan kullanım (`radar jira search`, `radar oc logs`, `radar diagnose PROJ-123`) ve `--json` bayrağıyla deterministik çıktı.
  2. **MCP Server Modu:** `radar mcp` komutuyla STDIO üzerinden JSON-RPC / MCP (Model Context Protocol) sunucusu olarak ayağa kalkıp tüm 7 kurumsal sistemi AI ajanlarına (Antigravity, Claude, VS Code vb.) **Tool** olarak sunmak.

---

## 2. Hedeflenen 7 Kurumsal Sistem (Data Center)

| Sistem | API Versiyonu | Auth Mekanizması | Kritik Notlar |
| :--- | :--- | :--- | :--- |
| **Jira DC** | `/rest/api/2/...` | `Authorization: Bearer <PAT>` | Cloud v3/ADF yok; düz metin veya Jira Wiki Markup kullanılır. |
| **Confluence DC** | `/rest/api/content` (v1) | `Authorization: Bearer <PAT>` | İçerikler XHTML Storage Format (`<ac:structured-macro>`) döner; Markdown'a dönüştürülmeli. |
| **Bitbucket DC** | `/rest/api/1.0/projects/{key}/repos/{slug}/...` | `Authorization: Bearer <PAT>` | Cloud `/2.0/` yapısından farklıdır (`projects` + `repos` hiyerarşisi). |
| **OpenShift** | Kubernetes / OpenShift REST API (`:6443`) | `Authorization: Bearer <OCP_TOKEN>` | Ağır `oc.exe` bağımlılığı olmadan doğrudan REST API üzerinden Pod/Deployment/Log yönetimi. |
| **Graylog** | `/api/search/universal/relative` vb. | `Basic Auth (<TOKEN>:token)` | Kullanıcı adı yerine API token, şifre yerine sabit `"token"` kelimesi gönderilir. |
| **SonarQube Server** | `/api/qualitygates/...`, `/api/issues/...` | `Authorization: Bearer <SONAR_TOKEN>` | Proje bazlı Quality Gate ve zafiyet metrikleri. |
| **Fortify SSC** | `/api/v1/...` | `Authorization: FortifyToken <TOKEN>` | Header prefix'i `Bearer` değil, özel `FortifyToken` formatındadır. |

---

## 3. Mevcut Durum (Tamamlananlar)

* Mimari tasarım ve 6 haftalık yol haritası (`docs/ARCHITECTURE_PLAN.md`) oluşturuldu.
* **Faz 1 — Çekirdek Altyapı:** `Cargo.toml`, `src/config.rs` (`settings.json`, `--profile`, `ENV:` çözümleyici), `src/client.rs` (`RadarHttp`, `no_proxy`, `rustls-tls-native-roots`, `normalize_api_base`), `src/tools/mod.rs` (`ServiceTool` trait'i).
* **Faz 2 — Atlassian DC:** `src/tools/jira.rs` (`search`, `view`, `comment`, `transition`), `src/tools/confluence.rs` (`search`, `read` + `xhtml_to_markdown`), `src/tools/bitbucket.rs` (`prs`, `diff`, `builds`).
* **Faz 3 — Operasyon & Güvenlik:** `src/tools/openshift.rs` (`pods`, `logs`, `rollout-restart`), `src/tools/graylog.rs` (`search`), `src/tools/sonarqube.rs` (`status`), `src/tools/fortify.rs` (`issues`).
* **Faz 4 — Korelasyon, MCP Server & Testler:** `src/correlation.rs` (`diagnose`, `service-health`), `src/mcp.rs` (`radar mcp` STDIO JSON-RPC 2.0 sunucusu, 17 araç), `src/main.rs` tam CLI arayüzü ve `src/e2e_tests.rs` dahil 12 birim/entegrasyon testi.

---

## 4. Sıradaki Adımlar (Canlı Ortam Doğrulaması)

1. Kurum içi gerçek `settings.json` ve ortam değişkenleri ile canlı Data Center uç noktalarına karşı duman testi yap.
2. Gerekirse Windows dağıtımı için `cargo build --release` (Windows makinede veya `x86_64-pc-windows-gnu` hedefiyle) ile `radar.exe` üret.
3. Kurumsal geri bildirimlere göre ek alt komut veya yeni MCP araç şemaları ekle.

---

## 5. Antigravity İlk Başlangıç Promptu (Kopyala-Yapıştır)

> *"Bu workspace'teki `docs/ANTIGRAVITY_HANDOFF.md` ve `docs/ARCHITECTURE_PLAN.md` dosyalarını oku. Proje adı `radar` ve hedefimiz kurumsal Data Center ortamları için tek binary (`radar.exe`) olarak çalışan bir CLI + MCP sunucusu geliştirmek. Önce mevcut `Cargo.toml` ve `src/` altındaki kodları `cargo check` ile doğrula, ardından `src/tools/mod.rs` içinde ortak `ServiceTool` trait'ini tanımlayıp `src/tools/bitbucket.rs` ve `src/tools/confluence.rs` modüllerini Data Center REST API standartlarına göre yaz."*
