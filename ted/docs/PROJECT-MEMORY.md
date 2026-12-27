# Yerel proje belleği · kayıt kanıtı

**İşler → seçili Jira işi → Oturumlar → Proje belleği → Yerel kanıt özetini oku.** Bu kart yalnız tıklanınca veri okur; önceki görünümü yeni onay veya canlı süreç olarak kabul etmez.

Aynı salt okunur veri CLI ve MCP'de:

```sh
ted work --config ted.toml memory DEMO-123 --limit 30
```

- MCP: `ted_workspace_project_memory({"key":"DEMO-123","limit":30})`
- Authenticated local HTTP: POST `/api/workspace`,
  `{"action":"project_memory","key":"DEMO-123","limit":30}`

## Ne gösterir?

- Tam olarak belirtilen Jira işinin yerel `work.json` kaydının SHA-256 özeti (Git SHA değildir), plan güncelleme zamanı; analiz taslağının ve kayıtlı onayın revizyonları, güncel onay durumu (mevcut `AnalysisState::ready`), varsa açık sorular.
- Paket ID ve kayıtlı durum, ilişkilendirilmiş geçerli alt görev anahtarı ve PR bağlantısının kaydedilmiş olup olmadığı. Oturum ID, kayıtlı sağlayıcı/rol, kayıtlı zamanlar, checkpoint/sıradaki adımın mevcut olup olmadığı; işlem canlılığı veya PID kanıtı **yok**.
- `events.jsonl` dosyasının son bölümündeki olayların kayıt türü, zamanı ve bayt konumu; okunan pencerenin SHA-256 özeti. Ekleme sırasına göre en yeniden eskiye; saatler olayların kaydedilmiş zamanıdır. Olayın kendisi bir karar/yetkilendirme değildir.

## Sınırlar

- Limit varsayılan 30, 1–100; her paket/oturum/olay listesinin ayrı limiti. İş kaydı 4 MiB ile, olay dosyası son 256 KiB ve sınır kontrolü için bir ek baytla sınırlı. Başlangıçtaki parçalı ve sonunda tamamlanmamış JSONL satırları içerik olarak yorumlanmaz.
- `state` değeri her kaynakta `recorded|missing|unavailable|oversized|changed|invalid`. `partial` ve kaynak alanları sınır, geçersiz/bilinmeyen kayıt, satır atlama veya eksik geçmişi gösterir. Eksik kaynak boş/doğrulanmış iş anlamına gelmez. Her okuma kendi dosya kimliği/boyutu/zamanı üzerinden doğrulanır; kaynaklar arası atomik işlem değildir.
- Serbest metin tamamen **çıkarılır**: taslak/onay gerekçesi, not/plan, checkpoint metni, PR URL, çalışma dizini ve sağlayıcı dış oturum ID'si dönmez; anahtar kelime redaksiyonu tüm sırları bulamaz. Gerektiğinde açık yetkili mevcut iş/analiz ekranı kullanılabilir. Yeni hafıza dosyası, cache, agent geçmişi taraması, dış ağ çağrısı, yetki/iş değişikliği veya yeni retention yoktur. Bağlantılı dosyalar/dizinler okunmaz.
- Mevcut iş akışının onay otoritesi korunur; bu özet hiçbir şekilde process ownership, liveness, branch HEAD, deploy veya gerçek PR durumu kanıtı değildir.

Kanıt: `cargo test --locked --test project_memory` gerçek CLI/STDIO MCP/authenticated HTTP, eski onay, bağlanmış dosya, sınırlı olay okuma, başka Jira işi ve gizli metin fixture'larını sınar. `node tests/work-timeline-smoke.cjs` gerçek UI varlıklarında manuel özet ve hata sonrası eski verinin kaldırılmasını, timeline dar/geniş mobil düzenini sınar.
