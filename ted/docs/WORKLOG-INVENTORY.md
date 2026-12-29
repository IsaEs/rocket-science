# Worklog: salt okunur yerel kayıt envanteri (#102, #139 ilk adım)

| CLI | MCP | Yetkilendirilmiş yerel HTTP |
| --- | --- | --- |
| `ted worklog --config ted.toml inventory --date 2026-12-15` | `ted_worklog_inventory({"date":"2026-12-15"})` | GET `/api/worklog/2026-12-15/inventory` |

Üç yol aynı Rust işlevini kullanır. Bu **yalnız kaydedilmiş yerel taslak** ve
makbuz sınıflarıdır. Radar çağrısı, Jira/Tempo sorgusu, yeni makbuz, onay,
gönderim, düzeltme veya yeniden gönderim izni üretmez. API'nin `evidence`
alanı bu sınırı açıkça belirtir. `revision` yerel taslağın mevcut doğrulanmış
görünümünün digest'idir; onay kanıtı değildir. `full_day_blocked`, mevcut
taslakta belirsiz/engelli satır olup olmadığını gösterir; false değeri yeni
bir gönderim izni değildir.

Satırlar yalnız Jira anahtarı, dakika, yerel durum, bilinen makbuz sağlayıcı/
sonuç/engelleme etiketleri, varsa kanonik pozitif sayısal makbuz ID'si ve
inceleme önerisi içerir. Serbest metin, yorum, actor/site/profile, payload,
token, tanı, hata ve not dökülmez. Opaque legacy makbuz sınıfları
`unknown_legacy`, kayıt olmayan legacy failure ise mevcut iş kuralı uyarınca
`uncertain` görünür. Sent durumundaki makbuz bile uzak kayıt kanıtı değildir.
Başarısız kayıt, düzeltme veya yeniden deneme yetkisi vermez.

Mevcut taslak/makbuz doğrulaması yeniden kullanılır; dosya ve tarih geçersizse
çıktı vermek yerine hata döner. Tek-link normal dosya, symlink/reparse
korumalı yol, en çok 16 MiB girdi, 1000 satır ve 128 bayt Jira anahtarı.
Sınırları aşan veya okunamayan veri kısmi "temiz" sonuç vermez.
Hata çıktısı ham ayrıntı ve yerel yol içermez. Okuma günlük claim almaz
ve kaydedilmiş dosyayı değiştirmez.

Bu ilk adım, #139'un uzak pozitif kanıt ve yerel değişiklik tarafını
#157/native desktop insan onayı doğrulamasından ayırır. Henüz reconciliation,
correction veya replay işlemi eklenmedi. Eski send davranışı değişmedi.
