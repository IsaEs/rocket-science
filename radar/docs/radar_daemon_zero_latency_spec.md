# Radar (`radar.exe`) — Zero-Latency Mimari: Arka Plan Daemon & Sıcak Bağlantı Havuzu

## 1. Problem Tanımı ve Hedef

Klasik tek-seferlik (one-shot) CLI araçlarında her komut çalıştırıldığında şu maliyetler tekrarlanır:
1. `settings.json` dosyasının okunması ve `ENV:` / OS Keyring gizli anahtarlarının çözülmesi (~2–5 ms).
2. Kurumsal Root CA sertifikalarının yüklenmesi ve 7 farklı Data Center sunucusuyla yeniden **TCP + TLS 1.3 el sıkışması (handshake)** yapılması (~80–250 ms).
3. `redb` önbellek dosyasının açılıp kapatılması (~3–8 ms).

**Zero-Latency Mimari**, bu maliyetleri yalnızca ilk komutta ödeyip sonraki tüm komutları **< 2 ms** yerel IPC gecikmesi ve **0 ms TLS handshake** ile çalıştırmak üzere tasarlanmış bir **Client–Daemon** hibrit modelidir.

---

## 2. Yaşam Döngüsü ve Otomatik Yönetim

Kullanıcı hiçbir zaman manuel olarak bir servis başlatmak veya durdurmak zorunda değildir:

```text
[Kullanıcı: radar oc pods]
        │
        ▼
[1. IPC Bağlantı Denemesi (Timeout: 15ms)]
        │
        ├──► (Daemon Aktif & Hash Eşleşti) ──► Sıcak Bağlantı Havuzundan Çalıştır (< 2ms)
        │
        └──► (Daemon Yok / Eski Sürüm)
                  │
                  ├──► Arka planda müstakil daemon başlat (DETACHED_PROCESS / setsid)
                  └──► Mevcut komutu beklemeden Standalone motorla çalıştır (Sıfır bloklama)
```

* **Idle Timeout (Otomatik Kapanma):** Daemon son komuttan itibaren **15 dakika** boyunca yeni istek almazsa bellekteki tüm token'ları (`zeroize`) siler, `redb` veritabanını güvenle kapatır (`flush`) ve kendini sonlandırır.
* **Binary Sürüm Senkronizasyonu:** İstemci bağlandığında kendi SHA-256 hash'ini gönderir. `radar.exe` güncellenmişse eski daemon yeni bağlantı almayı bırakır, mevcut işlerini bitirip kapanır ve güncel sürüm ayağa kalkar.

---

## 3. Sıcak Bağlantı Havuzu (Warm Connection Pool)

Daemon süreci RAM üzerinde (~3–6 MB ayak izi) 7 kurumsal sistem için kalıcı ve paylaşımlı bir **`reqwest::Client` Havuzu** tutar:

### 3.1. HTTP/2 ve TCP Optimizasyonları
```rust
pub fn build_warm_client(net: &NetworkConfig) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .pool_max_idle_per_host(8)                 // Her Data Center sunucusu için 8 sıcak soket
        .pool_idle_timeout(Duration::from_secs(90)) // Kurumsal LB timeout'undan önce yenile
        .tcp_keepalive(Duration::from_secs(30))     // NAT/Firewall bağlantı düşmesini engelle
        .tcp_nodelay(true)                          // Nagle algoritmasını kapat (küçük paketlerde 40ms kazanç)
        .http2_adaptive_window(true)                // Büyük JSON/Log akışlarında pencere boyutunu büyüt
        .gzip(true)
        .brotli(true)
        .timeout(Duration::from_secs(net.timeout_seconds));

    if net.bypass_proxy {
        builder = builder.no_proxy();
    }

    Ok(builder.build()?)
}
```

### 3.2. Arka Plan Heartbeat & Pre-Warming
* Daemon ayağa kalktığında, `settings.json` içinde `"enabled": true` olan servislere hafif `HEAD` veya sağlık kontrolü istekleri atarak TLS oturum biletlerini (TLS Session Tickets) önceden ısıtır.
* Kullanıcı ilk komutu yazdığında TLS el sıkışması çoktan tamamlanmış durumdadır.

---

## 4. Eşzamanlılık ve Hız Sınırlama (Concurrency & Rate-Limit Koruması)

Daemon aynı anda birden fazla terminal sekmesinden veya `radar diagnose` gibi çoklu komutlardan gelen istekleri yönetirken Data Center sunucularını kilitlememek için **Servis Bazlı Semafor (Semaphore)** kullanır:

* **Servis Başına Eşzamanlı İstek Limiti:** Her kurumsal sistem (Jira, Confluence, Bitbucket, OpenShift, Graylog, SonarQube, Fortify) için ayrı bir `tokio::sync::Semaphore` (varsayılan: **8 eşzamanlı istek**) tanımlanır.
* **Single-Flight (Request Coalescing):** İki farklı terminal veya arka plan yenileme görevi aynı anda birebir aynı cache anahtarını (`prod:jira:search:9f82c1a4`) isterse, daemon dış API'ye **yalnızca 1 HTTP isteği** gönderir; dönen sonucu bekleyen tüm istemcilere aynı anda dağıtır.

---

## 5. Daemon Gözlemlenebilirlik ve Kontrol Komutları

Geliştiricinin arka plan sürecini tam şeffaflıkla denetleyebilmesi için yönetim komutları:

```bash
# Daemon durumunu, PID'sini, aktif sıcak bağlantı sayısını ve RAM kullanımını göster
radar daemon status

# Örnek Çıktı:
# ● Radar Daemon : AKTİF (PID: 18420, Uptime: 42m 10s, RAM: 4.8 MB)
# ├─ IPC Kanalı  : \\.\pipe\radar-daemon-S-1-5-21-...-medium
# ├─ Sıcak Havuz : Jira (2 idle), OpenShift (3 idle), Bitbucket (1 idle)
# └─ Cache Durumu: 142 kayıt (4.2 MB / 100 MB), Hit Oranı: %88.4

# Arka plan sürecini ve RAM'deki token'ları temizleyerek durdur
radar daemon stop

# Daemon'ı yeniden başlat (settings.json veya sertifika değişiklikleri sonrası)
radar daemon restart

# Tek bir komutu daemon'ı atlayarak izole süreçte çalıştır
radar jira search --no-daemon
```