# Architecture Decision Records

Bu dizin Radar mimarisine ilişkin kararları ve gerekçelerini kaydeder. ADR'ler
numaralandırılır ve geçmiş kararları silmek yerine yeni ADR veya ek kararlarla
güncellenir.

| ADR | Karar | Durum |
| --- | --- | --- |
| [0001](0001-http-connection-reuse.md) | Paylaşılan HTTP istemcisi, bağlantı havuzu ve sıkıştırma | Uygulandı |
| [0002](0002-bounded-concurrent-fanout.md) | Sınırlı eşzamanlı korelasyon ve sonuç toplama | Kısmi; dinamik fan-out bekliyor |
| [0003](0003-measured-response-processing.md) | Ölçüme dayalı seçici ayrıştırma ve XHTML dönüşümü | Ölçüme dayalı iyileştirme uygulandı |
| [0004](0004-local-cache-and-freshness.md) | Yerel önbellek ve veri tazeliği politikası | Uygulandı |
| [0005](0005-hedged-requests.md) | Hedge istekleri | Şimdilik uygulanmayacak |
| [0006](0006-build-and-daemon-optimizations.md) | Allocator, CPU hedefi ve daemon | Allocator/CPU uygulandı; Linux daemon lifecycle kısmi uygulandı |
| [0007](0007-legacy-bridge-parity.md) | Eski köprü CLI yeteneklerini Radar CLI/MCP'e taşıma | Uygulandı; cross-platform CI ve canlı uyumluluk bekliyor |

Kararların uygulanma sırası ve tamamlanma ölçütleri için
[performans iyileştirme yol haritasına](../ARCHITECTURE_PLAN.md#6-performans-ve-ölçeklenebilirlik-yol-haritası)
bakın.
