# ADR-0006: Allocator, CPU hedefi ve yerel daemon

- **Durum:** Allocator/native build ve Linux daemon execution dilimi uygulandı; macOS CI doğrulaması, Windows IPC ve performans ölçümü bekliyor
- **Tarih:** 2026-12-07

## Bağlam

Çok sayıda JSON nesnesi ayırma maliyetini artırabilir. Tekrarlanan CLI
çağrılarında ise yeni süreç ve yeni TLS bağlantıları gecikmeye katkıda bulunur.
Dağıtılan çalıştırılabilir dosyalar farklı işlemcilerde ve birden fazla
kullanıcılı makinelerde çalışabilmelidir.

## Kararlar

- Linux ve Windows üzerinde varsayılan allocator `mimalloc`'tur. Diğer hedeflerde
  sistem allocator'ı korunur; `--no-default-features` tüm hedeflerde sistem
  allocator'ını seçer. Gerçek kazanç ve bellek maliyeti iş yüküne bağlıdır.
- `cargo build-native`, yalnızca yerel kullanım için `target-cpu=native`
  etkinleştirir. Standart build ve release workflow'ları bu seçeneği kullanmaz:
  aynı mimaride farklı CPU'larda illegal-instruction hatasına yol açabilir.
  Bu ayar tek başına `simd-json` kullanmaz veya belirli bir hızlanmayı garanti
  etmez.
- Linux daemon IPC'si uygulanmıştır; macOS için `LOCAL_PEERCRED` code path'i
  eklenmiş ancak bu Linux ortamında Apple toolchain olmadığı için cross-target
  build doğrulanamamıştır. Her iki Unix yolunda özel socket izinleri,
  kernel peer-credential doğrulaması, 16 MiB bincode frame,
  protokol/binary SHA-256 handshake, süreç kilidi, idle shutdown ve manuel
  `daemon start/status/stop` bulunur.
- Desteklenen servis komutları daemon'a aktarılır; ilk çağrı daemon'ı başlatırken
  standalone çalışır. İstekler argv/cwd ve seçili profilin `ENV:` token
  referanslarını taşır. Stdout/stderr akışı, çıkış kodu, Ctrl+C iptali ve ortak
  HTTP client havuzu Linux/macOS executor'ında kullanılır. Token'lar
  `Zeroizing<String>` ile tutulur. `--no-daemon` standalone yolu sunar.
- Windows named-pipe DACL, remote-client reddi ve istemci kimliği doğrulaması
  henüz uygulanmadığından Windows'ta komutlar standalone çalışır. macOS CI,
  Linux/macOS davranış eşdeğerliği ve gerçek ağ üzerinden cold/warm p50/p95/p99
  ölçümleri ayrıca doğrulanmalıdır. Ayrıntılar
  [`IPC_AND_ISOLATION_SPEC.md`](../IPC_AND_ISOLATION_SPEC.md) içindedir.
- Sıfır soğuk başlangıç ya da milisaniye altı yanıt garanti edilmez.

## Yerel ölçüm

Linux x86_64 üzerinde mevcut sentetik P0 fixture'ında tek çalışmada sistem
allocator / mimalloc sırasıyla Graylog JSON p50 426,799 / 283,147 ns,
OpenShift JSON p50 775,511 / 521,529 ns, süreç VmHWM 9,072 / 20,648 KiB
ölçüldü. Bunlar izole allocator maliyeti veya üretim garantisi değildir;
paylaşımlı ortamda koşullar değişebilir, tepe bellek tüm test sürecini kapsar.
Tekrarlama:

```bash
cargo test --release --locked --no-default-features performance_baseline_response_processing -- --ignored --nocapture
cargo test --release --locked performance_baseline_response_processing -- --ignored --nocapture
```
