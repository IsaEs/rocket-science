# Radar (`radar.exe`) — İnteraktif TUI (Terminal UI) ve Canlı İzleme Modları Spesifikasyonu

## 1. Amaç ve Hibrit Çalışma Modeli

`radar.exe` yalnızca tek seferlik çıktı basıp sonlanan bir CLI değil, gerektiğinde tam ekran etkileşimli çalışan bir **Terminal Kokpiti (`ratatui` + `crossterm`)** ve **Gömülü Fuzzy Seçici (`nucleo`)** sunar.

### Çalışma Modları
1. **Tam Ekran Kokpit (`radar dash` / `radar watch`):** 7 kurumsal sistemin durumunu tek ekranda canlı (real-time) izleme ve klavye kısayollarıyla aksiyon alma.
2. **Inline Fuzzy Seçici (Eksik Argüman Modu):** Kullanıcı uzun kaynak isimlerini (Pod, PR, Confluence Sayfası) girmeden komut çalıştırdığında (örn. `radar oc logs`) terminalin mevcut satırının altında açılan anlık filtreleme ve önizleme penceresi.
3. **Canlı Log ve Olay Akışı (`radar oc logs -f --tui` / `radar gl tail`):** Gelen log satırlarını gerçek zamanlı vurgulayan, duraklatılabilen (`Space`), aranabilen (`/`) ve hata tekrarlarını gruplayan canlı izleme modu.

---

## 2. Mimari ve Event-Loop Tasarımı (Non-Blocking TUI)

TUI arayüzünün ağ gecikmeleri nedeniyle donmaması (60 FPS akıcılık) için **Actor / Message-Passing** mimarisi kullanılır:

```text
+-------------------------------------------------------------------+
|                     Terminal UI Thread (ratatui)                  |
|   - 60 FPS Render Döngüsü (crossterm EventStream: Tuş / Resize)   |
|   - Sadece bellek içi AppState okur (Asla bloklayıcı I/O yapmaz)  |
+---------------------------------+---------------------------------+
                                  ^
                                  | tokio::sync::mpsc::Receiver<UiEvent>
                                  |
+---------------------------------+---------------------------------+
|                 Background Data Workers (tokio::spawn)            |
|   - Jira Poller (30s)       - OpenShift Pod Watcher (5s)          |
|   - Bitbucket PR Poller (15s) - Graylog Error Streamer (3s)       |
|   - Sonar & Fortify Sync (60s)                                    |
+-------------------------------------------------------------------+
```

* **Sıfır Donma Garantisi:** Hiçbir HTTP isteği veya IPC çağrısı render thread üzerinde çalıştırılmaz. Arka plan worker'ları veriyi çekip ayrıştırdıktan sonra `UiEvent::DataUpdated(PanelId, Payload)` mesajıyla UI state'ini günceller.
* **Terminal Kurtarma Kancası (`Panic Hook`):** Uygulama beklenmedik bir hata alsa dahi `crossterm::terminal::disable_raw_mode()` ve `LeaveAlternateScreen` otomatik tetiklenerek kullanıcının terminali bozuk bırakılmaz.

---

## 3. Tam Ekran Kokpit Yerleşimi (`radar dash`)

```text
+-----------------------------------------------------------------------------------+
| RADAR COCKPIT  [Profil: PROD]  [NS: odeme-sistemleri]         [Son Sync: 2s önce] |
+-----------------------------------------+-----------------------------------------+
| [1] JIRA: Aktif Sprint İşlerim          | [2] BITBUCKET: Açık PR & Build Durumu   |
| > CORE-1452 [In Progress] Timeout Fix   | > #412 feat/retry-policy   [BUILD: OK]  |
|   CORE-1458 [Code Review] Kafka Retry   |   #409 fix/null-guard      [BUILD: FAIL]|
|   CORE-1461 [To Do]       Cache Policy  |   #405 chore/bump-deps     [PENDING]    |
+-----------------------------------------+-----------------------------------------+
| [3] OPENSHIFT PODS (3/3 Sağlıklı)       | [4] SONARQUBE & FORTIFY QUALITY GATE    |
| * payment-api-6b8f9-k9x2p  1/1 Running  | Sonar Gate : PASSED (Coverage: 84.2%)   |
| * payment-api-6b8f9-m4n1z  1/1 Running  | Fortify SSC: 0 Critical, 1 High (v2.4)  |
| * payment-worker-9a2c1-p1  1/1 Running  | Son Tarama : Bugün 11:40                |
+-----------------------------------------+-----------------------------------------+
| [5] GRAYLOG CANLI HATA AKIŞI (service:payment-api AND level:ERROR)                |
| 14:22:01.402 [x14] UpstreamReadTimeoutException: bank-gateway did not respond     |
| 14:21:58.110 [x3]  CircuitBreakerOpenException: Fallback triggered for /v1/pay    |
+-----------------------------------------------------------------------------------+
| [1-5] Panel Seç  [j/k] Gezin  [Enter] Detay/Log  [r] Yenile  [p] Profil  [q] Çık  |
+-----------------------------------------------------------------------------------+
```

### Klavye Kısayolları (Vim-Style + Standart)
* `1` – `5` veya `Tab`: Paneller arası anında odak geçişi.
* `j` / `k` veya `↓` / `↑`: Liste içinde satır seçimi.
* `Enter`: Seçili öğeye göre bağlamsal aksiyon açar:
  * **Jira satırında:** Issue açıklaması ve yorumları modal pencerede açar.
  * **Bitbucket PR satırında:** PR diff özetini ve başarısız build adımını gösterir.
  * **OpenShift Pod satırında:** Doğrudan ilgili pod'un canlı log akışını (`tail -f`) tam ekran açar.
* `r`: Seçili paneli önbelleği atlayarak (`--fresh`) anında yeniler.
* `p`: Aktif profili (`prod` / `uat` / `test`) değiştiren açılır menüyü getirir.
* `/`: Aktif panel içinde anlık metin filtreleme başlatır.
* `q` veya `Esc`: Modalı kapatır veya kokpitten çıkar.

---

## 4. Gömülü Fuzzy Finder Seçici (`nucleo` Entegrasyonu)

Kullanıcı zorunlu parametre vermeden komut çalıştırdığında devreye giren hızlı seçim arayüzü:

```bash
radar oc logs        # Pod adı verilmedi -> Fuzzy Pod Seçici açılır
radar jira view      # Issue key verilmedi -> Açık işlerim içinde Fuzzy Seçici açılır
radar conf read      # Sayfa ID verilmedi -> Son sayfalar içinde Fuzzy Seçici açılır
```

* **Çalışma Prensibi:**
  1. Veri önce `redb` önbelleğinden veya daemon'dan **< 2 ms** içinde çekilir.
  2. `nucleo` motoru (multi-threaded fuzzy matcher) kullanıcının yazdığı her karakterde 50.000+ satırı **< 1 ms** içinde sıralar.
  3. Sağ taraftaki **Canlı Önizleme (Preview Pane)**, imlecin üzerinde durduğu pod'un son 15 log satırını veya PR özetini asenkron olarak gösterir.
  4. `Enter` basıldığında TUI kapanır ve seçilen parametreyle standart CLI çıktısı basılır (veya canlı log akışı başlar).

---

## 5. Kullanılacak Rust Crate'ler

* **`ratatui` (v0.29+):** Layout, tablo, blok, scrollbar ve modal widget'ları.
* **`crossterm` (`event-stream`):** Asenkron klavye, fare ve terminal boyut değişikliği olayları.
* **`nucleo`:** Helix editörünün yüksek performanslı gömülü fuzzy arama motoru.
* **`ansi-to-tui`:** OpenShift/Graylog loglarından gelen ham ANSI renk kodlarını `ratatui::text::Text` yapısına kayıpsız dönüştürmek için.