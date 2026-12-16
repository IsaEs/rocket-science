# ADR-0005: Hedge istekleri

- **Durum:** Şimdilik uygulanmayacak
- **Tarih:** 2026-12-07

## Bağlam

Belirli bir gecikme eşiğini aşan okuma isteği için aynı isteğin ikinci kopyasını
başka bir bağlantıdan göndermek tail latency'yi azaltabilir. Radar'ın kurumsal
upstream'lerinde her kopya ek yük oluşturur; rate-limit, bağlantı havuzu ve
sunucu kapasitesi hakkında ölçüm yoktur.

## Karar

400 ms gibi sabit eşikle hedge istekleri eklenmeyecek. Önce bağlantı yeniden
kullanımı, timeout ve upstream latency ölçülecek. Hedge ancak tekrarlanan
tail-latency sorunu gösterilirse; yalnızca idempotent ve güvenli GET istekleri
için, gecikme dağılımına dayalı eşik ve toplam ek trafik bütçesiyle yeniden
değerlendirilebilir. İlk yanıt alındığında kaybeden istek iptal edilmelidir.

## Sonuçlar

- Gecikme iyileşmesi karşılığında upstream istek adedi artabilir; rate-limit
  ve kapasite etkisi kabul edilmeden etkinleştirilmez.
- Yorum, transition, rollout restart veya başka yan etkili isteklerde hedge
  yapılmaz.
- Bu karar ölçüm olmadan spekülatif yük eklenmesini önler; gerekli telemetri
  oluşursa yeni karar kaydıyla yeniden açılabilir.
