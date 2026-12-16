# Radar (`radar.exe`) — Çapraz Sistem Akıllı Komutlar (Cross-System Workflows) Spesifikasyonu

## 1. Vizyon: Tekil Sorgulardan Orkestrasyona

7 kurumsal sistemi tek bir binary altında toplamanın asıl mühendislik değeri; geliştiricinin normalde 5 farklı tarayıcı sekmesi açarak 10 dakikada yaptığı bağlam toplama ve doğrulama işlerini **tek bir komutla 1 saniyenin altında** gerçekleştirmesidir.

Tüm workflow komutları **`tokio::task::JoinSet` / `FuturesUnordered`** kullanarak ilgili sistemlere paralel istek atar ve sonuçları **geldiği anda (streaming progress)** ekrana işler.

---

## 2. Çekirdek Workflow Komutları

### 2.1. `radar diagnose <ISSUE_KEY>` (Uçtan Uca Görev ve Olay Teşhisi)
Bir Jira kaydı (`CORE-1452`) verildiğinde, o işle ilgili tüm yaşam döngüsünü 5 sistemden paralel olarak tarar ve tek bir sağlık kartında birleştirir.

* **Paralel Veri Toplama Akışı:**
  1. **Jira DC:** Issue özeti, statüsü, atanan kişi ve bağlı bileşen/etiketleri çeker.
  2. **Bitbucket DC:** Branch adında veya commit mesajında `<ISSUE_KEY>` geçen açık/merge edilmiş PR'ları, reviewer onaylarını ve CI build durumunu bulur.
  3. **SonarQube Server:** PR'daki hedef repo/branch için Quality Gate sonucunu ve yeni kod kapsamını (coverage) sorgular.
  4. **Fortify SSC:** İlgili uygulama versiyonunda yeni açılmış `Critical` / `High` güvenlik bulgularını kontrol eder.
  5. **Graylog & OpenShift:** İlgili servisin OpenShift pod sağlığını ve Graylog'daki son 1 saatlik hata sayısını getirir.

* **Örnek Terminal Çıktısı:**
  ```text
  ===================================================================================
  DIAGNOSE: CORE-1452 — Ödeme Geçidi Timeout İyileştirmesi
  ===================================================================================
  [JIRA]       Statü: In Progress  | Atanan: ahmet.yilmaz | Öncelik: High
  [BITBUCKET]  PR #412 (feat/CORE-1452-retry) -> Onay: 2/2 [OK] | Build: SUCCESS [OK]
  [SONARQUBE]  Quality Gate: PASSED | Yeni Coverage: %88.5 | Bugs: 0
  [FORTIFY]    Güvenlik Taraması: TEMİZ (0 Critical, 0 High)
  [OPENSHIFT]  Podlar (prod): 3/3 Running (0 Restart)
  [GRAYLOG]    Son 1 Saat Hata: 2 adet (Son hata: 42 dk önce)
  -----------------------------------------------------------------------------------
  GENEL DURUM: [READY FOR RELEASE] Tüm kalite, güvenlik ve operasyon kontrolleri geçti.
  ===================================================================================
  ```

---

### 2.2. `radar release-check --project <PROJ> --repo <REPO> --pr <PR_ID>` (Canlıya Geçiş Kapısı)
Bir Pull Request'in canlı ortama (Production) çıkmaya hazır olup olmadığını kurumsal kurallara göre denetleyen ve CI/CD pipeline'larında (`Exit Code 0` / `Exit Code 2`) doğrudan kullanılabilen otomatik kapı kontrolüdür.

* **Denetim Kuralları (`settings.json` üzerinden özelleştirilebilir):**
  1. **Jira Kuralı:** PR başlığındaki Jira kaydı `Approved` veya `Ready for Release` statüsünde mi?
  2. **Bitbucket Kuralı:** En az 2 reviewer onayı var mı ve hedef branch ile merge conflict yok mu?
  3. **SonarQube Kuralı:** Quality Gate durumu `OK` mi?
  4. **Fortify Kuralı:** `Critical` zafiyet sayısı `0` mı?
* **Çıkış Kodları:**
  * `Exit 0`: Tüm kontroller başarılı (`GO`).
  * `Exit 2`: En az bir kalite/güvenlik kapısı başarısız (`NO-GO`).

---

### 2.3. `radar trace <CORRELATION_ID_OR_QUERY>` (Dağıtık Hata ve Log Korelasyonu)

> Durum (v0.7.0): Graylog + OpenShift birleşik zaman çizelgesi ve tekrar sıkıştırma uygulandı. "Olası kök neden ipucu" (Jira bug / Bitbucket commit) henüz yok.
Bir müşteri şikayeti veya alarm anında verilen `correlationId` / `traceId` değerini hem **OpenShift canlı pod loglarında** hem de **Graylog arşivinde** aynı anda arar ve zaman damgasına göre birleştirilmiş tek bir olay zaman çizelgesi (timeline) çıkarır.

* **Akıllı Özellikler:**
  * Birden fazla mikroservis pod'undan gelen satırları `timestamp` sırasına göre birleştirir (`Merge-Sort`).
  * Tekrarlayan stack trace satırlarını otomatik sıkıştırır (`[x18] java.net.SocketTimeoutException`).
  * İlgili hata mesajını içeren açık bir Jira bug'ı veya son 24 saatte atılmış bir Bitbucket commit'i varsa raporun altına **"Olası Kök Neden İpucu"** olarak ekler.

---

### 2.4. `radar service-health <SERVICE_NAME>` (Mikroservis 360° Sağlık Özeti)
Tek bir servis adı (`payment-service`) verildiğinde operasyon ve kod sağlığını tek ekranda özetler:
* **OpenShift:** Aktif deployment versiyonu, replica sayısı, CPU/Memory kullanımı ve son pod event'leri.
* **Graylog:** Son 15 dakikadaki `ERROR` / `WARN` oranı ve en sık tekrarlayan 3 hata mesajı.
* **Bitbucket:** `main` / `master` branch üzerindeki son 3 commit ve kimlerin deploy aldığı.
* **Confluence:** İlgili servisin tanımlı Runbook / Mimari doküman linki.

---

## 3. Hata Toleransı (Partial Failure Handling)

Çapraz sistem komutlarında 7 sistemden 1 tanesi (örneğin Fortify SSC bakım modunda) yanıt vermezse tüm komut çökmemelidir:
* **Graceful Degradation:** Yanıt veren 6 sistemin verisi eksiksiz gösterilir; erişilemeyen sistem kendi satırında `[UNAVAILABLE: Timeout 5s]` olarak işaretlenir ve genel özet buna göre kullanıcıyı uyarır.
* **Bireysel Zaman Aşımı:** Her alt çağrı kendi zaman aşımı bütçesine (`5s`) sahiptir; yavaş tek bir sunucu diğer 6 sistemin sonucunu geciktiremez.

---

## 4. `settings.json` Workflow Yapılandırması

Kurum içi isimlendirme standartlarını (Jira issue key regex'i, SonarQube proje anahtarı eşleşmesi vb.) eşleştirmek için merkezi kural tanımı:

```json
{
  "workflows": {
    "jira_key_regex": "[A-Z]{2,10}-\\d+",
    "release_gate": {
      "min_pr_approvals": 2,
      "require_sonar_pass": true,
      "max_fortify_critical": 0,
      "max_fortify_high": 0
    },
    "service_mapping": {
      "payment-service": {
        "bitbucket_project": "CORE",
        "bitbucket_repo": "payment-service",
        "sonar_key": "com.kurum:payment-service",
        "fortify_app_id": 1042,
        "ocp_namespace": "odeme-sistemleri-prod",
        "graylog_service_tag": "payment-service"
      }
    }
  }
}
```